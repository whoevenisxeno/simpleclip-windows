//! Talking to a vault server (see vault/server.py).

use crate::media::Tag;
use crate::safe;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const PREFIX: &str = "SCV1-";
/// Small enough to pass through proxies with request size limits.
const CHUNK: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
struct RawKey {
    u: String,
    t: String,
}

/// Plain HTTP would show the key to anyone on the path, so it is only
/// allowed for addresses that stay on a private network.
pub fn check_url(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    let (secure, rest) = match url.split_once("://") {
        Some(("https", r)) => (true, r),
        Some(("http", r)) => (false, r),
        _ => return Err("a vault address starts with https://".into()),
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty()
        || rest.contains(['@', '?', '#', '\\'])
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("that vault address is not valid".into());
    }
    if !secure {
        let host = match authority.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or_default(),
            None => authority.split(':').next().unwrap_or_default(),
        };
        let private = host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<IpAddr>()
                .is_ok_and(crate::net::is_home_address);
        if !private {
            return Err(
                "this vault is not using HTTPS, so your key would be sent in the open".into(),
            );
        }
    }
    Ok(url.to_string())
}

/// Splits a pasted vault key into its address and token.
pub fn parse_key(text: &str) -> Result<(String, String), String> {
    let wrong = || "that is not a vault key. It starts with SCV1-".to_string();
    let compact: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '`')
        .collect();
    let raw = URL_SAFE_NO_PAD
        .decode(
            compact
                .strip_prefix(PREFIX)
                .ok_or_else(wrong)?
                .trim_end_matches('='),
        )
        .map_err(|_| wrong())?;
    let key: RawKey = serde_json::from_slice(&raw).map_err(|_| wrong())?;
    let token_ok = (16..=200).contains(&key.t.len())
        && key
            .t
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !token_ok {
        return Err(wrong());
    }
    Ok((check_url(&key.u)?, key.t))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Info {
    pub name: String,
    pub user: String,
    pub role: String,
    pub quota: u64,
    pub used: u64,
    pub user_quota: u64,
    pub user_used: u64,
    pub max_file: u64,
    pub trash_days: u64,
}

/// What a clip carries with it into the vault.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<Tag>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub game: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub taken: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub name: String,
    /// The path inside the folder asked for, when listing a whole tree.
    pub path: String,
    pub dir: bool,
    pub owner: String,
    pub size: u64,
    pub added: u64,
    /// The checksum of the file, which also names its preview.
    pub sha: String,
    pub thumb: bool,
    pub meta: Meta,
    pub can_change: bool,
}

/// Names from the server are not trusted with our screen or our disk. One
/// that would change when cleaned is left out.
fn usable(e: &Entry) -> bool {
    let plain = |part: &str| {
        !part.is_empty()
            && part != ".."
            && part != "."
            && safe::clean_text(part, 120) == part
            && !part.contains('\\')
    };
    plain(&e.name) && !e.name.contains('/') && (e.path.is_empty() || e.path.split('/').all(plain))
}

/// Notes and bookmarks are written by other people, so they are cleaned
/// before they reach the screen or SimpleClip.
pub fn tidy_meta(meta: &mut Meta) {
    meta.game = safe::clean_text(&meta.game, 60);
    meta.note = meta
        .note
        .chars()
        .filter(|c| *c == '\n' || *c == ' ' || !safe::clean_text(&c.to_string(), 1).is_empty())
        .take(2000)
        .collect();
    meta.tags.truncate(8);
    for t in &mut meta.tags {
        t.name = safe::clean_text(&t.name, 30);
    }
    meta.tags.retain(|t| !t.name.is_empty());
}

/// Everything shown on screen that someone else wrote.
fn tidy(e: &mut Entry) {
    e.owner = safe::clean_text(&e.owner, 40);
    tidy_meta(&mut e.meta);
    if !(e.sha.len() == 64 && e.sha.bytes().all(|b| b.is_ascii_hexdigit())) {
        e.sha.clear();
        e.thumb = false;
    }
}

#[derive(Clone)]
pub struct Client {
    url: String,
    token: String,
    agent: ureq::Agent,
}

fn explain(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, res) => res
            .into_json::<serde_json::Value>()
            .ok()
            .and_then(|v| v.get("error")?.as_str().map(|s| safe::clean_text(s, 160)))
            .unwrap_or_else(|| format!("the vault answered with error {code}")),
        ureq::Error::Transport(t) => format!("couldn't reach the vault ({:?})", t.kind()),
    }
}

fn encode(path: &str) -> String {
    path.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

impl Client {
    pub fn new(url: &str, token: &str) -> Result<Self, String> {
        let agent = ureq::AgentBuilder::new()
            // A redirect could carry the key somewhere else.
            .redirects(0)
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(60))
            .timeout_write(Duration::from_secs(120))
            .user_agent("SimpleClip-share")
            .build();
        Ok(Self {
            url: check_url(url)?,
            token: token.to_string(),
            agent,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    fn request(&self, method: &str, path: &str) -> ureq::Request {
        self.agent
            .request(method, &format!("{}{path}", self.url))
            .set("Authorization", &format!("Bearer {}", self.token))
    }

    fn ok(res: Result<ureq::Response, ureq::Error>) -> Result<ureq::Response, String> {
        let res = res.map_err(explain)?;
        if res.status() == 200 {
            Ok(res)
        } else {
            Err("the vault address redirects somewhere else, so nothing was sent on".into())
        }
    }

    fn json<T: serde::de::DeserializeOwned>(
        res: Result<ureq::Response, ureq::Error>,
    ) -> Result<T, String> {
        Self::ok(res)?
            .into_json()
            .map_err(|_| "the vault sent an answer that makes no sense".into())
    }

    fn post(&self, path: &str, body: serde_json::Value) -> Result<serde_json::Value, String> {
        Self::json(self.request("POST", path).send_json(body))
    }

    pub fn info(&self) -> Result<Info, String> {
        let mut i: Info = Self::json(self.request("GET", "/v1/info").call())?;
        i.name = safe::clean_text(&i.name, 60);
        i.user = safe::clean_text(&i.user, 40);
        i.role = safe::clean_text(&i.role, 10);
        Ok(i)
    }

    fn entries(&self, route: &str, folder: &str) -> Result<Vec<Entry>, String> {
        #[derive(Deserialize)]
        struct List {
            entries: Vec<Entry>,
        }
        let path = format!("/v1/{route}?path={}", encode(folder));
        let mut list: List = Self::json(self.request("GET", &path).call())?;
        list.entries.retain(usable);
        list.entries.iter_mut().for_each(tidy);
        Ok(list.entries)
    }

    /// What is directly inside a folder.
    pub fn list(&self, folder: &str) -> Result<Vec<Entry>, String> {
        let mut list = self.entries("list", folder)?;
        list.sort_by_key(|e| (!e.dir, e.name.to_lowercase()));
        Ok(list)
    }

    /// Everything below a folder, each with its `path` inside it.
    pub fn all(&self, folder: &str) -> Result<Vec<Entry>, String> {
        let mut list = self.entries("all", folder)?;
        list.retain(|e| !e.path.is_empty());
        Ok(list)
    }

    pub fn set_meta(&self, path: &str, meta: &Meta) -> Result<(), String> {
        self.post(
            "/v1/meta",
            serde_json::json!({ "path": path, "meta": meta }),
        )
        .map(|_| ())
    }

    pub fn move_to(&self, path: &str, folder: &str) -> Result<(), String> {
        self.post(
            "/v1/move",
            serde_json::json!({ "path": path, "folder": folder }),
        )
        .map(|_| ())
    }

    /// A copy of your own, so you can keep or change someone else's clip.
    pub fn copy_to(&self, path: &str, folder: &str) -> Result<(), String> {
        self.post(
            "/v1/copy",
            serde_json::json!({ "path": path, "folder": folder }),
        )
        .map(|_| ())
    }

    /// Part of a clip, for watching it without downloading it all.
    pub fn part(&self, path: &str, start: u64, end: Option<u64>) -> Result<ureq::Response, String> {
        let range = match end {
            Some(end) => format!("bytes={start}-{end}"),
            None => format!("bytes={start}-"),
        };
        let res = self
            .request("GET", &format!("/v1/file?path={}", encode(path)))
            .set("Range", &range)
            .call()
            .map_err(explain)?;
        if res.status() == 206 {
            Ok(res)
        } else {
            Err("this vault can't stream yet. Its server needs updating".into())
        }
    }

    pub fn thumb(&self, path: &str) -> Result<Vec<u8>, String> {
        let res = Self::ok(
            self.request("GET", &format!("/v1/thumb?path={}", encode(path)))
                .call(),
        )?;
        let mut out = Vec::new();
        res.into_reader()
            .take(600 * 1024)
            .read_to_end(&mut out)
            .map_err(|_| "the preview was cut off".to_string())?;
        Ok(out)
    }

    pub fn put_thumb(&self, path: &str, picture: &[u8]) -> Result<(), String> {
        let res = self
            .request("PUT", &format!("/v1/thumb?path={}", encode(path)))
            .send_bytes(picture);
        Self::ok(res).map(|_| ())
    }

    pub fn mkdir(&self, path: &str) -> Result<(), String> {
        self.post("/v1/mkdir", serde_json::json!({ "path": path }))
            .map(|_| ())
    }

    pub fn rename(&self, path: &str, name: &str) -> Result<(), String> {
        self.post(
            "/v1/rename",
            serde_json::json!({ "path": path, "name": name }),
        )
        .map(|_| ())
    }

    pub fn delete(&self, path: &str) -> Result<(), String> {
        self.post("/v1/delete", serde_json::json!({ "path": path }))
            .map(|_| ())
    }

    /// Returns the name the vault saved it under.
    pub fn upload(
        &self,
        file: &Path,
        folder: &str,
        meta: &Meta,
        stop: &AtomicBool,
        step: &mut dyn FnMut(u64, u64),
    ) -> Result<String, String> {
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(safe::clean_name)
            .ok_or("only clips and screenshots can be uploaded")?;
        let read = |e: std::io::Error| format!("couldn't read the file: {e}");
        let mut source = std::fs::File::open(file).map_err(read)?;
        let mut buf = vec![0u8; CHUNK];
        let mut hash = Sha256::new();
        let mut size = 0u64;
        loop {
            let n = source.read(&mut buf).map_err(read)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            size += n as u64;
            if stop.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
        }
        let started = self.post(
            "/v1/upload",
            serde_json::json!({
                "folder": folder, "name": name, "size": size,
                "sha256": safe::hex(&hash.finalize()),
                "meta": meta,
            }),
        )?;
        let id = started["id"]
            .as_str()
            .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("the vault did not start the upload")?
            .to_string();
        let mut send = || -> Result<String, String> {
            source.rewind().map_err(read)?;
            let mut done = 0u64;
            step(0, size);
            while done < size {
                if stop.load(Ordering::Relaxed) {
                    return Err("cancelled".into());
                }
                let want = (size - done).min(CHUNK as u64) as usize;
                source.read_exact(&mut buf[..want]).map_err(read)?;
                let path = format!("/v1/upload/{id}?offset={done}");
                let mut tries = 0;
                loop {
                    let res = self.request("PUT", &path).send_bytes(&buf[..want]);
                    match res {
                        Err(ureq::Error::Transport(_)) if tries < 3 => {
                            tries += 1;
                            std::thread::sleep(Duration::from_secs(tries));
                        }
                        // The earlier try arrived and only its answer got lost.
                        Err(ureq::Error::Status(409, _)) if tries > 0 => break,
                        other => {
                            Self::ok(other)?;
                            break;
                        }
                    }
                }
                done += want as u64;
                step(done, size);
            }
            let saved = self.post(&format!("/v1/upload/{id}/finish"), serde_json::json!({}))?;
            Ok(safe::clean_text(
                saved["name"].as_str().unwrap_or_default(),
                120,
            ))
        };
        let out = send();
        if out.is_err() {
            let _ = self.request("DELETE", &format!("/v1/upload/{id}")).call();
        }
        out
    }

    pub fn download(
        &self,
        path: &str,
        into: &Path,
        stop: &AtomicBool,
        step: &mut dyn FnMut(u64, u64),
    ) -> Result<PathBuf, String> {
        let name = path
            .rsplit('/')
            .next()
            .and_then(safe::clean_name)
            .ok_or("that is not a clip")?;
        let res = Self::ok(
            self.request("GET", &format!("/v1/file?path={}", encode(path)))
                .call(),
        )?;
        let size: u64 = res
            .header("Content-Length")
            // Some proxies drop the length, so the vault repeats it.
            .or_else(|| res.header("X-Size"))
            .and_then(|v| v.parse().ok())
            .filter(|s| *s <= safe::MAX_FILE)
            .ok_or("the vault did not say how big the clip is")?;
        let want = res
            .header("X-SHA256")
            .unwrap_or_default()
            .to_ascii_lowercase();
        safe::prepare_dir(into, size)?;
        let part = into.join(format!("{name}.{:016x}.part", safe::random_u64()));
        let get = || -> Result<PathBuf, String> {
            let write = |e: std::io::Error| format!("couldn't save: {e}");
            let mut out = std::fs::File::options()
                .write(true)
                .create_new(true)
                .open(&part)
                .map_err(write)?;
            let mut body = res.into_reader().take(size);
            let mut buf = vec![0u8; 256 * 1024];
            let mut hash = Sha256::new();
            let mut done = 0u64;
            loop {
                if stop.load(Ordering::Relaxed) {
                    return Err("cancelled".into());
                }
                let n = body
                    .read(&mut buf)
                    .map_err(|_| "the download was cut off".to_string())?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).map_err(write)?;
                hash.update(&buf[..n]);
                done += n as u64;
                step(done, size);
            }
            out.flush().map_err(write)?;
            drop(out);
            if done != size || safe::hex(&hash.finalize()) != want {
                return Err("the download arrived damaged".into());
            }
            if !safe::looks_like_media(&part, &name) {
                return Err("it is not really a video or picture, so it was deleted".into());
            }
            let to = safe::free_path(into, &name);
            std::fs::rename(&part, &to).map_err(write)?;
            safe::mark_from_internet(&to);
            Ok(to)
        };
        let out = get();
        if out.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_is_only_for_private_networks() {
        assert!(check_url("https://vault.example.com/").is_ok());
        assert!(check_url("http://192.168.1.20:8787").is_ok());
        assert!(check_url("http://localhost:8787").is_ok());
        assert!(check_url("http://[::1]:8787").is_ok());
        for bad in [
            "http://vault.example.com",
            "http://8.8.8.8:8787",
            "http://192.168.1.1.evil.example",
            "http://192.168.1.1@evil.example",
            "https://user@evil.example",
            "ftp://10.0.0.1",
            "vault.example.com",
            "https://",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn vault_keys_are_read_and_bad_ones_refused() {
        let make = |json: &str| format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(json));
        let good = make(r#"{"u":"https://v.example.com","t":"abcdefghijklmnop_-12"}"#);
        assert_eq!(
            parse_key(&format!(" {good}\n")).unwrap(),
            (
                "https://v.example.com".into(),
                "abcdefghijklmnop_-12".into()
            )
        );
        assert!(parse_key(&make(
            r#"{"u":"http://example.com","t":"abcdefghijklmnop"}"#
        ))
        .is_err());
        assert!(parse_key(&make(r#"{"u":"https://x.io","t":"short"}"#)).is_err());
        assert!(parse_key(&make(
            r#"{"u":"https://x.io","t":"abc\r\nInjected: 1 abcdefgh"}"#
        ))
        .is_err());
        assert!(parse_key("hello").is_err());
    }
}
