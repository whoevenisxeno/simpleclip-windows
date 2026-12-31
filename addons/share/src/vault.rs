//! Talking to a vault server (see vault/server.py).

use crate::media::Tag;
use crate::safe;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PREFIX: &str = "SCV1-";
/// The vault server released with this version of the add-on.
pub const SERVER_VERSION: &str = "1.9.0";
/// The first server that can update itself.
const FIRST_SELF_UPDATING: (u32, u32, u32) = (1, 6, 0);
/// Small enough to pass through proxies with request size limits.
const CHUNK: usize = 8 * 1024 * 1024;
/// The size of each piece when several go at once.
const PIECE: usize = 4 * 1024 * 1024;
/// A download asks for the file in parts of this size, several at once.
const GET_PIECE: u64 = 8 * 1024 * 1024;
const GET_AT_ONCE: u64 = 4;

/// How long an address on the home network is believed without asking it to
/// prove itself again. This PC may have moved to another network since.
const PROOF_LASTS: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 5 });
/// How long a piece is tried again after the connection is lost.
const KEEP_TRYING: Duration = Duration::from_secs(90);
/// Older vaults hold on to a lost connection for a minute.
const OLD_VAULT_LETS_GO: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 65 });
/// What the vault says while an earlier try of the same piece is not over.
const STILL_ARRIVING: &str = "that piece is still arriving";

/// Waits, but not past being told to stop.
fn pause(time: Duration, halt: &AtomicBool) {
    let end = Instant::now() + time;
    while Instant::now() < end && !halt.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A piece on its way out, counting what has gone so progress moves smoothly,
/// and stopping part way when asked to.
struct Counted<'a> {
    data: &'a [u8],
    at: usize,
    sent: &'a AtomicU64,
    halt: &'a AtomicBool,
}

impl Read for Counted<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.halt.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("stopped"));
        }
        let n = out.len().min(256 * 1024).min(self.data.len() - self.at);
        out[..n].copy_from_slice(&self.data[self.at..self.at + n]);
        self.at += n;
        self.sent.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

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
    pub version: String,
    pub features: Vec<String>,
    /// Whether you may add files that are not clips or pictures.
    pub other_files: bool,
    /// The vault-wide choice, which only an admin is told.
    pub other_files_setting: Option<bool>,
    /// The vault's web page. None when it is off or the vault doesn't know it.
    pub web: Option<Web>,
    /// Lets an app tell this vault from another machine at a home address.
    pub id: String,
    /// Addresses on the vault's own network that skip the tunnel.
    pub lan: Vec<String>,
}

/// How you can sign in on the vault's web page.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Web {
    pub password: bool,
    pub sessions: usize,
}

fn version_numbers(v: &str) -> Option<(u32, u32, u32)> {
    let mut parts = v.split('.').map(|p| p.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

impl Info {
    /// Whether this vault knows about files that are not clips.
    pub fn knows_files(&self) -> bool {
        self.features.iter().any(|f| f == "files")
    }

    /// What its owner can do about being behind.
    pub fn how_to_update(&self) -> &'static str {
        if version_numbers(&self.version).is_some_and(|v| v >= FIRST_SELF_UPDATING) {
            "It updates overnight if automatic updates are on."
        } else {
            "Run the vault's deploy.sh once more to update it. After that it can update itself."
        }
    }

    /// The server's version, when it is older than the one we came with. A vault
    /// too old to say counts as older.
    pub fn behind(&self) -> Option<&str> {
        match (
            version_numbers(&self.version),
            version_numbers(SERVER_VERSION),
        ) {
            (Some(theirs), Some(ours)) if theirs >= ours => None,
            (Some(_), _) => Some(&self.version),
            (None, _) => Some("an older version"),
        }
    }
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

/// Where other files live in a vault, apart from the clips. A folder with
/// this name at the top of Shared or My folder holds all of them, and the
/// Clips page never shows it.
pub const FILES_DIR: &str = "Other files";

/// Whether a path inside a root is in the other-files tree.
pub fn in_files(inside: &str) -> bool {
    inside == FILES_DIR
        || inside
            .strip_prefix(FILES_DIR)
            .is_some_and(|r| r.starts_with('/'))
}

/// The same for a full path such as `shared/Other files/maps`.
pub fn full_in_files(full: &str) -> bool {
    full.split_once('/')
        .is_some_and(|(_, inside)| in_files(inside))
}

/// A path inside the other-files tree, without the folder that holds it.
pub fn files_rel(inside: &str) -> &str {
    inside
        .strip_prefix(FILES_DIR)
        .map_or(inside, |r| r.trim_start_matches('/'))
}

/// The path inside the root for a place in the other-files tree.
pub fn files_path(rel: &str) -> String {
    if rel.is_empty() {
        FILES_DIR.to_string()
    } else {
        format!("{FILES_DIR}/{rel}")
    }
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
    /// A file that is not a clip or a picture. Worked out here, not trusted.
    #[serde(skip)]
    pub other: bool,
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

impl Meta {
    /// Drops what you wrote. The game and date stay, so clips still sort.
    pub fn keep_private(&mut self) {
        self.note.clear();
        self.tags.clear();
    }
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
    e.other = !e.dir && !safe::is_clip_name(&e.name);
    if e.other && !safe::is_media_name(&e.name) {
        e.thumb = false;
    }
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
    /// An address on the home network that has proved it is this vault. Used
    /// instead of the tunnel while it answers, which is far faster.
    lan: Arc<Mutex<Option<Lan>>>,
}

#[derive(Clone)]
struct Lan {
    base: String,
    id: String,
    proved: Instant,
}

/// An address the vault offers for the home network, if it is one: plain
/// `http://` with a private IP and a port, and nothing else.
fn lan_address(url: &str) -> Option<String> {
    let rest = url.strip_prefix("http://")?;
    let (host, port) = rest.rsplit_once(':')?;
    let ip: std::net::Ipv4Addr = host.parse().ok()?;
    let port: u16 = port.parse().ok().filter(|p| *p != 0)?;
    (ip.is_private() || ip.is_loopback()).then(|| format!("http://{ip}:{port}"))
}

/// What a vault at a home address must answer to show it knows the vault id.
fn proof_of(id: &str, nonce: &str) -> String {
    safe::hex(&Sha256::digest(format!("{id}:{nonce}").as_bytes()))
}

/// Writes at a place in the file without moving a shared position.
fn write_all_at(file: &std::fs::File, mut buf: &[u8], mut at: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_write(file, buf, at)?;
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::write_at(file, buf, at)?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        buf = &buf[n..];
        at += n as u64;
    }
    Ok(())
}

/// Copies exactly `len` bytes of a download into the file at `at`.
fn copy_into(
    mut body: impl Read,
    file: &std::fs::File,
    mut at: u64,
    len: u64,
    got: &AtomicU64,
    stop: &AtomicBool,
) -> Result<(), String> {
    let mut buf = vec![0u8; 256 * 1024];
    let mut left = len;
    while left > 0 {
        if stop.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let want = left.min(buf.len() as u64) as usize;
        let n = body
            .read(&mut buf[..want])
            .map_err(|_| "the download was cut off".to_string())?;
        if n == 0 {
            return Err("the download was cut off".into());
        }
        write_all_at(file, &buf[..n], at).map_err(|e| format!("couldn't save: {e}"))?;
        at += n as u64;
        left -= n as u64;
        got.fetch_add(n as u64, Ordering::Relaxed);
    }
    Ok(())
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
            .max_idle_connections_per_host(6)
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
            lan: Arc::new(Mutex::new(None)),
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Whether calls are going over the home network instead of the tunnel.
    pub fn on_lan(&self) -> bool {
        self.lan.lock().is_ok_and(|l| l.is_some())
    }

    fn set_lan(&self, to: Option<Lan>) {
        if let Ok(mut lan) = self.lan.lock() {
            *lan = to;
        }
    }

    /// Where the next call goes. The key travels readable on a home network, so
    /// an address there has to have proved itself just now.
    fn base(&self) -> String {
        let Some(lan) = self.lan.lock().ok().and_then(|l| l.clone()) else {
            return self.url.clone();
        };
        if lan.proved.elapsed() > PROOF_LASTS {
            self.try_lan(&lan.id, std::slice::from_ref(&lan.base));
            if !self.on_lan() {
                return self.url.clone();
            }
        }
        lan.base
    }

    fn request(&self, method: &str, path: &str) -> ureq::Request {
        let base = self.base();
        self.agent
            .request(method, &format!("{base}{path}"))
            .set("Authorization", &format!("Bearer {}", self.token))
    }

    /// Whether a machine at this address is the vault: it has to answer a fresh
    /// question with something only the vault could work out. Nothing secret
    /// is sent before that.
    fn vouches(&self, base: &str, id: &str) -> bool {
        #[derive(Deserialize)]
        struct Proof {
            proof: String,
        }
        let nonce = format!("{:016x}{:016x}", safe::random_u64(), safe::random_u64());
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_millis(700))
            .timeout_read(Duration::from_secs(2))
            .user_agent("SimpleClip-share")
            .build();
        agent
            .get(&format!("{base}/v1/hello?nonce={nonce}"))
            .call()
            .ok()
            .filter(|r| r.status() == 200)
            .and_then(|r| r.into_json::<Proof>().ok())
            .is_some_and(|p| p.proof == proof_of(id, &nonce))
    }

    /// Switches to the vault's address on the home network when it is there,
    /// and back to the tunnel when it is not.
    pub fn try_lan(&self, id: &str, offered: &[String]) {
        let known = id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
        let found = known
            .then(|| {
                offered
                    .iter()
                    .take(3)
                    .filter_map(|u| lan_address(u))
                    .find(|u| self.vouches(u, id))
            })
            .flatten();
        self.set_lan(found.map(|base| Lan {
            base,
            id: id.to_string(),
            proved: Instant::now(),
        }));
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

    /// Admin only: lets members add files that are not clips or pictures.
    pub fn set_other_files(&self, allowed: bool) -> Result<(), String> {
        self.post(
            "/v1/settings",
            serde_json::json!({ "other_files": allowed }),
        )
        .map(|_| ())
    }

    /// Your password for the vault's web page. None takes it away.
    pub fn set_web_password(&self, password: Option<&str>) -> Result<(), String> {
        self.post(
            "/v1/web/password",
            serde_json::json!({ "password": password }),
        )
        .map(|_| ())
    }

    /// Signs you out of the vault's web page in every browser.
    pub fn sign_out_web(&self) -> Result<(), String> {
        self.post("/v1/web/signout", serde_json::json!({}))
            .map(|_| ())
    }

    /// Tells the other members we are sharing, with our invite code. It lapses
    /// unless repeated.
    pub fn say_sharing(&self, code: &str) -> Result<(), String> {
        let body = serde_json::json!({ "code": code });
        Self::ok(self.request("PUT", "/v1/sharing").send_json(body)).map(|_| ())
    }

    pub fn stop_sharing(&self) -> Result<(), String> {
        Self::ok(self.request("DELETE", "/v1/sharing").call()).map(|_| ())
    }

    /// Other members sharing now: their vault name and invite code.
    pub fn who_is_sharing(&self) -> Result<Vec<(String, String)>, String> {
        #[derive(Deserialize)]
        struct One {
            user: String,
            code: String,
        }
        #[derive(Deserialize)]
        struct All {
            friends: Vec<One>,
        }
        let all: All = Self::json(self.request("GET", "/v1/sharing").call())?;
        Ok(all
            .friends
            .into_iter()
            .take(100)
            .map(|f| {
                (
                    safe::clean_text(&f.user, 40),
                    f.code.chars().take(700).collect(),
                )
            })
            .collect())
    }

    pub fn info(&self) -> Result<Info, String> {
        let first = Self::json(self.request("GET", "/v1/info").call());
        let mut i: Info = match first {
            // The home network went out of reach, so go back to the tunnel.
            Err(_) if self.on_lan() => {
                self.set_lan(None);
                Self::json(self.request("GET", "/v1/info").call())?
            }
            other => other?,
        };
        i.name = safe::clean_text(&i.name, 60);
        i.user = safe::clean_text(&i.user, 40);
        i.role = safe::clean_text(&i.role, 10);
        i.version = safe::clean_text(&i.version, 20);
        i.id = safe::clean_text(&i.id, 40);
        i.lan.truncate(3);
        self.try_lan(&i.id, &i.lan);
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

    /// Makes every folder on the way to `full`, leaving the ones that exist.
    pub fn ensure_dirs(&self, full: &str) -> Result<(), String> {
        let mut path = String::new();
        for (i, part) in full.split('/').enumerate() {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            // The first part is Shared or My folder, which are always there.
            if i == 0 {
                continue;
            }
            match self.mkdir(&path) {
                Ok(()) => {}
                Err(e) if e.contains("taken") => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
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

    /// Sends the file's pieces, telling `step` how many bytes have left so far.
    fn send_pieces(
        &self,
        file: &Path,
        id: &str,
        size: u64,
        (workers, piece): (u64, u64),
        stop: &AtomicBool,
        step: &mut dyn FnMut(u64, u64),
    ) -> Result<(), String> {
        let read = |e: std::io::Error| format!("couldn't read the file: {e}");
        let next = AtomicU64::new(0);
        let sent = AtomicU64::new(0);
        let halt = AtomicBool::new(false);
        let failed: Mutex<Option<String>> = Mutex::new(None);
        let work = || -> Result<(), String> {
            let mut source = std::fs::File::open(file).map_err(read)?;
            let mut buf = Vec::new();
            loop {
                let at = next.fetch_add(piece, Ordering::SeqCst);
                if at >= size || halt.load(Ordering::SeqCst) {
                    return Ok(());
                }
                buf.resize(piece.min(size - at) as usize, 0);
                source.seek(SeekFrom::Start(at)).map_err(read)?;
                source.read_exact(&mut buf).map_err(read)?;
                self.send_piece(&format!("/v1/upload/{id}?offset={at}"), &buf, &sent, &halt)?;
            }
        };
        step(0, size);
        std::thread::scope(|scope| {
            let running: Vec<_> = (0..workers)
                .map(|_| {
                    scope.spawn(|| {
                        if let Err(e) = work() {
                            if let Ok(mut first) = failed.lock() {
                                first.get_or_insert(e);
                            }
                            halt.store(true, Ordering::SeqCst);
                        }
                    })
                })
                .collect();
            while running.iter().any(|w| !w.is_finished()) {
                if stop.load(Ordering::Relaxed) {
                    halt.store(true, Ordering::SeqCst);
                }
                step(sent.load(Ordering::Relaxed).min(size), size);
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        if stop.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        match failed.into_inner().ok().flatten() {
            Some(e) => Err(e),
            None => {
                step(size, size);
                Ok(())
            }
        }
    }

    fn send_piece(
        &self,
        path: &str,
        data: &[u8],
        sent: &AtomicU64,
        halt: &AtomicBool,
    ) -> Result<(), String> {
        let size = data.len() as u64;
        let mut tries = 0;
        // When the connection was first and last lost.
        let mut lost: Option<(Instant, Instant)> = None;
        loop {
            let mut body = Counted {
                data,
                at: 0,
                sent,
                halt,
            };
            let res = self
                .request("PUT", path)
                .set("Content-Length", &size.to_string())
                .send(&mut body);
            let went = body.at as u64;
            let halted = halt.load(Ordering::SeqCst);
            match (res, lost) {
                // A proxy in front of the vault answers with these when it loses it.
                (
                    Err(ureq::Error::Transport(_) | ureq::Error::Status(502..=504 | 520..=530, _)),
                    _,
                ) if !halted && lost.is_none_or(|(first, _)| first.elapsed() < KEEP_TRYING) => {
                    let now = Instant::now();
                    lost = Some((lost.map_or(now, |(first, _)| first), now));
                }
                (Err(e @ ureq::Error::Status(409, _)), Some((first, last))) if !halted => {
                    let why = explain(e);
                    if why == STILL_ARRIVING {
                        if first.elapsed() >= KEEP_TRYING {
                            return Err(why);
                        }
                    } else if last.elapsed() < OLD_VAULT_LETS_GO {
                        // An older vault says the same when the piece is there and
                        // when its first try still hangs on, so ask again once
                        // that one is sure to be over.
                        sent.fetch_sub(went, Ordering::Relaxed);
                        pause(OLD_VAULT_LETS_GO - last.elapsed(), halt);
                        continue;
                    } else {
                        // The earlier try arrived and only its answer got lost.
                        sent.fetch_add(size - went, Ordering::Relaxed);
                        return Ok(());
                    }
                }
                (other, _) => return Self::ok(other).map(|_| ()),
            }
            sent.fetch_sub(went, Ordering::Relaxed);
            tries += 1;
            pause(Duration::from_secs(tries.min(5)), halt);
        }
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
            .unwrap_or_default();
        self.upload_as(file, name, folder, meta, stop, step)
    }

    /// `upload`, under another name.
    pub fn upload_as(
        &self,
        file: &Path,
        name: &str,
        folder: &str,
        meta: &Meta,
        stop: &AtomicBool,
        step: &mut dyn FnMut(u64, u64),
    ) -> Result<String, String> {
        let name = safe::clean_upload_name(name).ok_or("that file name cannot be used")?;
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
        // A newer vault takes several pieces at once, which keeps the line busy
        // while it answers each. An older one takes them one by one, in order.
        let at_once = started["pieces"].as_u64().unwrap_or(1).clamp(1, 4);
        let (workers, piece) = if at_once > 1 {
            (at_once.min(4), PIECE)
        } else {
            (1, CHUNK)
        };
        let mut send = || -> Result<String, String> {
            self.send_pieces(file, &id, size, (workers, piece as u64), stop, step)?;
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

    /// Brings a download in as several parts at once, each written where it
    /// belongs. The first part has already been asked for.
    fn fetch_pieces(
        &self,
        url: &str,
        first: ureq::Response,
        file: &std::fs::File,
        size: u64,
        stop: &AtomicBool,
        step: &mut dyn FnMut(u64, u64),
    ) -> Result<(), String> {
        file.set_len(size)
            .map_err(|e| format!("couldn't save: {e}"))?;
        let got = AtomicU64::new(0);
        let head = size.min(GET_PIECE);
        copy_into(first.into_reader().take(head), file, 0, head, &got, stop)?;
        step(got.load(Ordering::Relaxed), size);
        let pieces = size.div_ceil(GET_PIECE);
        let next = AtomicU64::new(1);
        let failed: Mutex<Option<String>> = Mutex::new(None);
        let workers = pieces.saturating_sub(1).min(GET_AT_ONCE) as usize;
        let alive = AtomicUsize::new(workers);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        if stop.load(Ordering::Relaxed) || failed.lock().is_ok_and(|f| f.is_some())
                        {
                            break;
                        }
                        let n = next.fetch_add(1, Ordering::SeqCst);
                        if n >= pieces {
                            break;
                        }
                        let (start, end) = (n * GET_PIECE, ((n + 1) * GET_PIECE).min(size) - 1);
                        let one = self
                            .request("GET", url)
                            .set("Range", &format!("bytes={start}-{end}"))
                            .call()
                            .map_err(explain)
                            .and_then(|res| {
                                if res.status() != 206 {
                                    return Err("the vault did not send the part asked for".into());
                                }
                                copy_into(
                                    res.into_reader().take(end - start + 1),
                                    file,
                                    start,
                                    end - start + 1,
                                    &got,
                                    stop,
                                )
                            });
                        if let Err(e) = one {
                            if let Ok(mut f) = failed.lock() {
                                f.get_or_insert(e);
                            }
                            break;
                        }
                    }
                    alive.fetch_sub(1, Ordering::SeqCst);
                });
            }
            while alive.load(Ordering::SeqCst) > 0 {
                step(got.load(Ordering::Relaxed), size);
                std::thread::sleep(Duration::from_millis(60));
            }
        });
        if let Some(e) = failed.into_inner().ok().flatten() {
            return Err(e);
        }
        if stop.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        step(size, size);
        Ok(())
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
            .and_then(safe::clean_upload_name)
            .ok_or("that file name cannot be used")?;
        let url = format!("/v1/file?path={}", encode(path));
        // Ask for the first part only. A vault that takes parts and names the
        // whole file lets the rest come in at the same time. An older one sends
        // no checksum with a part, so the whole file is asked for instead.
        // On the home network one stream already fills the line, so parts would
        // only add a second pass to check the file.
        let mut ask = self.request("GET", &url);
        if !self.on_lan() {
            ask = ask.set("Range", &format!("bytes=0-{}", GET_PIECE - 1));
        }
        let first = ask.call().map_err(explain)?;
        let (res, parallel) = if first.status() == 206 && first.header("X-SHA256").is_some() {
            (first, true)
        } else if first.status() == 206 {
            drop(first);
            (Self::ok(self.request("GET", &url).call())?, false)
        } else {
            (Self::ok(Ok(first))?, false)
        };
        let size: u64 = res
            .header(if parallel { "X-Size" } else { "Content-Length" })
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
                .read(true)
                .write(true)
                .create_new(true)
                .open(&part)
                .map_err(write)?;
            let (done, digest) = if parallel {
                self.fetch_pieces(&url, res, &out, size, stop, step)?;
                let mut hash = Sha256::new();
                out.seek(SeekFrom::Start(0)).map_err(write)?;
                let mut buf = vec![0u8; 1024 * 1024];
                let mut done = 0u64;
                loop {
                    let n = out.read(&mut buf).map_err(write)?;
                    if n == 0 {
                        break;
                    }
                    hash.update(&buf[..n]);
                    done += n as u64;
                }
                (done, safe::hex(&hash.finalize()))
            } else {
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
                (done, safe::hex(&hash.finalize()))
            };
            drop(out);
            if done != size || digest != want {
                return Err("the download arrived damaged".into());
            }
            if safe::is_clip_name(&name) && !safe::looks_like_media(&part, &name) {
                return Err("it is not really a video or picture, so it was deleted".into());
            }
            let to = safe::settle(&part, into, &name).map_err(write)?;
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
    use std::io::{BufRead, BufReader};

    /// Sends one piece to a stand-in vault that gives these answers in turn.
    /// None takes the piece and lets the connection drop.
    fn piece_against(answers: &'static [Option<(u16, &str)>]) -> (Result<(), String>, u64) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let vault = std::thread::spawn(move || {
            for answer in answers {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                reader.read_exact(&mut [0; 1000]).unwrap();
                if let Some((status, why)) = answer {
                    let body = format!(r#"{{"error":"{why}"}}"#);
                    write!(
                        socket,
                        "HTTP/1.1 {status} x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                }
            }
        });
        let client = Client::new(&url, "token-token-token-token").unwrap();
        let sent = AtomicU64::new(0);
        let halt = AtomicBool::new(false);
        let got = client.send_piece("/v1/upload/x?offset=0", &[7; 1000], &sent, &halt);
        vault.join().unwrap();
        (got, sent.into_inner())
    }

    #[test]
    fn a_piece_is_tried_again_until_the_vault_is_sure_to_have_it() {
        const WRONG: &str = "wrong place in the upload";
        // The answer got lost, and the vault says it has the piece.
        assert_eq!(piece_against(&[None, Some((200, ""))]), (Ok(()), 1000));
        // The first try still hangs on, then the vault lets go of it.
        let held = &[None, Some((409, STILL_ARRIVING)), Some((200, ""))];
        assert_eq!(piece_against(held), (Ok(()), 1000));
        // An older vault held on to it as well, but could not say so.
        let old = &[None, Some((409, WRONG)), Some((200, ""))];
        assert_eq!(piece_against(old), (Ok(()), 1000));
        // It says it again once nothing can hang on: the piece is there.
        let there = &[None, Some((409, WRONG)), Some((409, WRONG))];
        assert_eq!(piece_against(there), (Ok(()), 1000));
        // Without a lost connection it is a real refusal.
        assert_eq!(piece_against(&[Some((409, WRONG))]).0, Err(WRONG.into()));
    }

    /// After a move to another network, any machine may have that address.
    #[test]
    fn the_key_only_goes_to_a_home_address_that_still_proves_itself() {
        let id = "ab".repeat(16);
        let serve = |proofs: usize| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let keys = Arc::new(AtomicUsize::new(0));
            let (seen, id) = (keys.clone(), id.clone());
            std::thread::spawn(move || {
                let mut left = proofs;
                for mut socket in listener.incoming().flatten() {
                    let mut reader = BufReader::new(socket.try_clone().unwrap());
                    let (mut head, mut line) = (String::new(), String::new());
                    while reader.read_line(&mut line).unwrap_or(0) > 2 {
                        head += &std::mem::take(&mut line);
                    }
                    if head.contains("Bearer ") {
                        seen.fetch_add(1, Ordering::SeqCst);
                    }
                    let mut body = "{}".to_string();
                    if let Some(at) = head.find("nonce=").filter(|_| left > 0) {
                        left -= 1;
                        let proof = proof_of(&id, &head[at + 6..at + 38]);
                        body = format!(r#"{{"proof":"{proof}"}}"#);
                    }
                    let _ = write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            (url, keys)
        };
        let (tunnel, through_tunnel) = serve(0);
        let (home, at_home) = serve(2);
        let client = Client::new(&tunnel, "token-token-token-token").unwrap();
        client.try_lan(&id, &[home]);
        assert!(client.on_lan());
        client.stop_sharing().unwrap();
        assert_eq!(at_home.load(Ordering::SeqCst), 1);
        client.stop_sharing().unwrap();
        assert_eq!(at_home.load(Ordering::SeqCst), 1, "a stranger got the key");
        assert_eq!(through_tunnel.load(Ordering::SeqCst), 1);
        assert!(!client.on_lan());
    }

    #[test]
    fn other_files_have_a_tree_of_their_own() {
        assert!(in_files("Other files") && in_files("Other files/maps/a.zip"));
        assert!(!in_files("Other files2") && !in_files("clips/Other files") && !in_files(""));
        assert!(full_in_files("shared/Other files/x") && !full_in_files("shared/best"));
        assert!(!full_in_files("shared") && !full_in_files("mine/Other filesx"));
        assert_eq!(files_rel("Other files/maps/a.zip"), "maps/a.zip");
        assert_eq!(files_rel("Other files"), "");
        assert_eq!(files_path(""), "Other files");
        assert_eq!(files_path("maps"), "Other files/maps");
    }

    #[test]
    fn a_picture_not_named_by_simpleclip_is_just_a_file() {
        let entry = |name: &str| {
            let mut e = Entry {
                name: name.into(),
                thumb: true,
                sha: "a".repeat(64),
                ..Default::default()
            };
            tidy(&mut e);
            e
        };
        let screenshot = entry("sc-valorant-20261127.png");
        assert!(!screenshot.other && screenshot.thumb);
        assert!(!entry("my ace.mp4").other);
        // A holiday photo is a file, but it keeps the vault's preview.
        let photo = entry("holiday.jpg");
        assert!(photo.other && photo.thumb);
        let doc = entry("notes.pdf");
        assert!(doc.other && !doc.thumb);
    }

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
    fn an_older_vault_is_noticed() {
        let with = |v: &str| Info {
            version: v.into(),
            ..Info::default()
        };
        assert_eq!(with(SERVER_VERSION).behind(), None);
        assert_eq!(with("99.0.0").behind(), None);
        assert_eq!(with("1.5.0").behind(), Some("1.5.0"));
        assert_eq!(with("").behind(), Some("an older version"));
        assert!(with("1.5.0").how_to_update().contains("deploy.sh"));
        assert!(with("1.6.0").how_to_update().contains("overnight"));
        let server = include_str!("../vault/server.py");
        assert!(server.contains(&format!("\nVERSION = \"{SERVER_VERSION}\"")));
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
