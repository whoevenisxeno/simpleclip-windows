//! What Clip sharing keeps on this PC. It all lives in one folder, apart from
//! SimpleClip's own settings, so removing the add-on removes everything.

use crate::safe;
use crate::wire::{self, Keys};
use serde::{Deserialize, Serialize};
use std::io::{ErrorKind, Write};
use std::path::PathBuf;

/// Raise this when the safety notice changes enough to be accepted again.
pub const TERMS: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Friend {
    pub name: String,
    pub key: String,
}

impl Friend {
    pub fn key_bytes(&self) -> Option<[u8; 32]> {
        safe::unhex(&self.key)?.try_into().ok()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultAccount {
    pub url: String,
    /// The vault token, encrypted for this Windows account.
    pub secret: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Small,
    #[default]
    Balanced,
    High,
}

/// How sharing behaves. All of it is changed on the Setup tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Make clips smaller before uploading them to a vault.
    pub compress: bool,
    pub quality: Quality,
    /// The most frames a second a compressed upload keeps. 0 keeps them all.
    pub max_fps: u32,
    /// Send bookmarks and descriptions along with clips.
    pub send_details: bool,
    /// Clicking a vault clip watches it. Otherwise it opens its details.
    pub click_watches: bool,
    pub autoplay: bool,
    /// Load the whole clip while watching, not only what is coming up.
    pub load_all: bool,
    pub volume: f32,
    /// Say when a friend wants to connect or to send a clip and you aren't
    /// looking: a popup over whatever you're doing, and a sound.
    pub notify_popup: bool,
    pub notify_sound: bool,
    /// While sharing, give other members of your vault your invite code, so
    /// they can join without it being sent to them.
    pub show_on_vault: bool,
    /// How you last invited someone, for going online again in one click.
    pub last_way: Option<crate::invite::Way>,
    /// Sharing turns off after this long with nobody connected.
    pub close_after_min: u32,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            compress: true,
            quality: Quality::default(),
            max_fps: 0,
            send_details: true,
            click_watches: true,
            autoplay: true,
            load_all: true,
            volume: 1.0,
            notify_popup: true,
            notify_sound: true,
            show_on_vault: false,
            last_way: None,
            close_after_min: 120,
        }
    }
}

impl Prefs {
    pub fn fps_limit(&self) -> Option<u32> {
        (self.max_fps > 0).then_some(self.max_fps)
    }

    /// Never longer than the router rule lasts.
    pub fn close_after(&self) -> std::time::Duration {
        let minutes = self.close_after_min.clamp(5, crate::net::LEASE_SECS / 60);
        std::time::Duration::from_secs(u64::from(minutes) * 60)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub prefs: Prefs,
    /// Friends you have connected with, newest first.
    pub known: Vec<crate::known::Known>,
    /// How fast this PC has uploaded and compressed, for time estimates.
    pub rates: crate::speed::Rates,
    pub name: String,
    pub terms: u32,
    pub download_dir: Option<PathBuf>,
    pub clips_dirs: Vec<PathBuf>,
    pub port: u16,
    pub friends: Vec<Friend>,
    pub blocked: Vec<Friend>,
    pub vault: Option<VaultAccount>,
    /// Vault clips already on this PC, by checksum.
    pub downloads: std::collections::BTreeMap<String, PathBuf>,
    /// A router port we opened and still have to close.
    pub mapped_port: Option<u16>,
}

impl Settings {
    pub fn port(&self) -> u16 {
        if self.port == 0 {
            crate::invite::DEFAULT_PORT
        } else {
            self.port
        }
    }

    pub fn download_dir(&self) -> PathBuf {
        if let Some(d) = &self.download_dir {
            return d.clone();
        }
        let clips = self.clips_dirs.first().cloned().unwrap_or_else(|| {
            let home = std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_default();
            home.join("Videos").join("SimpleClip")
        });
        clips.join("Shared with me")
    }

    pub fn policy(&self) -> crate::p2p::Policy {
        let keys = |list: &[Friend]| list.iter().filter_map(Friend::key_bytes).collect();
        crate::p2p::Policy {
            name: safe::clean_text(&self.name, 40),
            download_dir: self.download_dir(),
            trusted: keys(&self.friends),
            blocked: keys(&self.blocked),
            keep_details: !self.prefs.send_details,
        }
    }
}

/// SimpleClip's own roaming folder, which a test copy moves with `SC_HOME`.
pub fn app_roaming() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("SC_HOME") {
        return Some(PathBuf::from(home).join("roaming").join("SimpleClip"));
    }
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("SimpleClip"))
}

pub fn dir() -> PathBuf {
    if let Some(p) = std::env::var_os("SC_SHARE_DATA") {
        return PathBuf::from(p);
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("SimpleClip")
        .join("data")
        .join("share-data")
}

fn file() -> PathBuf {
    dir().join("settings.json")
}

/// The settings, new ones only when there are none yet. A file that can't be
/// read is an error, so nobody saves over the friends and vault in it.
pub fn load() -> Result<Settings, String> {
    let mut s: Settings = match std::fs::read(file()) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == ErrorKind::NotFound => Settings::default(),
        Err(e) => return Err(e.to_string()),
    };
    if s.name.is_empty() {
        s.name = "Player".into();
    }
    Ok(s)
}

/// Keeps a damaged file under another name. An error means it is still in
/// place, and must not be written over.
pub fn set_aside(name: &str) -> Result<PathBuf, String> {
    safe::settle(&dir().join(name), &dir(), &format!("{name}.bad"))
        .map_err(|e| format!("{name} can't be read or moved out of the way: {e}"))
}

/// The settings to start with, and what to tell the user if the old ones were
/// lost.
pub fn load_or_reset() -> Result<(Settings, Option<String>), String> {
    let why = match load() {
        Ok(s) => return Ok((s, None)),
        Err(why) => why,
    };
    let kept = set_aside("settings.json")?;
    Ok((
        load()?,
        Some(format!(
            "Your sharing settings couldn't be read ({why}), so they start over: friends, blocks and \
             the vault have to be added again. The old file is kept as {}",
            kept.display()
        )),
    ))
}

pub fn save(s: &Settings) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(dir())?;
        let tmp = dir().join("settings.json.tmp");
        let mut out = std::fs::File::create(&tmp)?;
        out.write_all(serde_json::to_string_pretty(s)?.as_bytes())?;
        // On the disk before it takes the old one's place, or a power cut
        // could leave neither.
        out.sync_all()?;
        drop(out);
        std::fs::rename(tmp, file())
    };
    write().map_err(|e| format!("couldn't save your sharing settings: {e}"))
}

/// This PC's long-term identity, made once. Friends recognise you by it. With
/// it comes what to tell the user if the old one was lost.
pub fn identity() -> Result<(Keys, Option<String>), String> {
    let path = dir().join("identity.key");
    let mut lost = None;
    match std::fs::read(&path) {
        Ok(sealed) => {
            if let Some(b) = unprotect(&sealed).filter(|b| b.len() == 64) {
                let keys = Keys {
                    public: b[32..].try_into().map_err(|_| "bad identity file")?,
                    private: b[..32].to_vec(),
                };
                return Ok((keys, None));
            }
            let kept = set_aside("identity.key")?;
            lost = Some(format!(
                "Windows couldn't unlock your sharing identity, so this PC has a new one. Your friends will \
                 be asked about you as if you were new. The old file is kept as {}",
                kept.display()
            ));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(format!("your sharing key can't be read: {e}")),
    }
    let keys = wire::generate_keys();
    let mut plain = keys.private.clone();
    plain.extend_from_slice(&keys.public);
    let sealed = protect(&plain).ok_or("Windows couldn't encrypt your sharing key")?;
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    std::fs::write(path, sealed).map_err(|e| format!("couldn't save your sharing key: {e}"))?;
    Ok((keys, lost))
}

/// Deletes every trace of the add-on's own data. Clips are never touched.
pub fn wipe() -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn dpapi(input: &[u8], seal: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let source = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(input.len()).ok()?,
        pbData: input.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if seal {
            CryptProtectData(
                &source,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &source,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
        .ok()?;
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData.cast())));
        Some(bytes)
    }
}

/// Encrypts so only this Windows user account can read it back.
pub fn protect(plain: &[u8]) -> Option<Vec<u8>> {
    dpapi(plain, true)
}

pub fn unprotect(sealed: &[u8]) -> Option<Vec<u8>> {
    dpapi(sealed, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_encrypted_and_come_back() {
        let sealed = protect(b"vault token").unwrap();
        assert!(!sealed.windows(11).any(|w| w == b"vault token"));
        assert_eq!(unprotect(&sealed).unwrap(), b"vault token");
        assert_eq!(unprotect(b"junk"), None);
    }

    /// The only test that touches the data folder, since it moves it.
    #[test]
    fn a_damaged_file_is_kept_and_never_saved_over() {
        let folder = std::env::temp_dir().join(format!("sc-share-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::env::set_var("SC_SHARE_DATA", &folder);
        let (fresh, said) = load_or_reset().unwrap();
        assert!(
            fresh.name == "Player" && said.is_none(),
            "nothing there yet is no loss"
        );
        let (mine, said) = identity().unwrap();
        assert!(said.is_none());
        let (again, said) = identity().unwrap();
        assert!(again.public == mine.public && said.is_none());

        save(&Settings {
            name: "ann".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(load_or_reset().unwrap().0.name, "ann");
        for bad in [&b"{\"name\":\"ann\",\"blo"[..], b"", b"\xff\xfe"] {
            std::fs::write(file(), bad).unwrap();
            assert!(load().is_err());
            let (fresh, said) = load_or_reset().unwrap();
            assert!(fresh.name == "Player" && said.is_some());
        }
        std::fs::write(folder.join("identity.key"), b"junk").unwrap();
        let (new, said) = identity().unwrap();
        assert!(new.public != mine.public && said.is_some());
        let mut kept: Vec<Vec<u8>> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|f| f.extension().is_some_and(|e| e == "bad"))
            .map(|f| std::fs::read(f).unwrap())
            .collect();
        kept.sort();
        assert_eq!(
            kept,
            [&b""[..], b"junk", b"{\"name\":\"ann\",\"blo", b"\xff\xfe"]
        );

        // Held open by another program: it is not damaged, so nothing moves.
        save(&Settings::default()).unwrap();
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(file())
            .unwrap();
        assert!(load_or_reset().is_err());
        drop(held);
        assert!(load().is_ok());
        std::env::remove_var("SC_SHARE_DATA");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn settings_from_before_get_the_new_defaults() {
        let old: Settings = serde_json::from_str(r#"{"name":"ann","port":5000}"#).unwrap();
        assert_eq!(old.prefs, Prefs::default());
        assert!(old.prefs.compress && !old.policy().keep_details);
        let some: Settings =
            serde_json::from_str(r#"{"prefs":{"compress":false,"close_after_min":9999}}"#).unwrap();
        assert!(!some.prefs.compress && some.prefs.autoplay);
        assert_eq!(some.prefs.close_after().as_secs(), 7200);
    }

    #[test]
    fn downloads_go_inside_the_clips_folder_by_default() {
        let s = Settings {
            clips_dirs: vec![PathBuf::from(r"D:\Clips")],
            ..Default::default()
        };
        assert_eq!(s.download_dir(), PathBuf::from(r"D:\Clips\Shared with me"));
    }
}
