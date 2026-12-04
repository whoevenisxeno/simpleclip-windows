//! What Clip sharing keeps on this PC. It all lives in one folder, apart from
//! SimpleClip's own settings, so removing the add-on removes everything.

use crate::safe;
use crate::wire::{self, Keys};
use serde::{Deserialize, Serialize};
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

pub fn load() -> Settings {
    let mut s: Settings = std::fs::read_to_string(file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if s.name.is_empty() {
        s.name = "Player".into();
    }
    s
}

pub fn save(s: &Settings) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(dir())?;
        let tmp = dir().join("settings.json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(s).unwrap_or_default())?;
        std::fs::rename(tmp, file())
    };
    write().map_err(|e| format!("couldn't save your sharing settings: {e}"))
}

/// This PC's long-term identity, made once. Friends recognise you by it.
pub fn identity() -> Result<Keys, String> {
    let path = dir().join("identity.key");
    let stored = std::fs::read(&path)
        .ok()
        .and_then(|b| unprotect(&b))
        .filter(|b| b.len() == 64);
    if let Some(b) = stored {
        return Ok(Keys {
            public: b[32..].try_into().map_err(|_| "bad identity file")?,
            private: b[..32].to_vec(),
        });
    }
    let keys = wire::generate_keys();
    let mut plain = keys.private.clone();
    plain.extend_from_slice(&keys.public);
    let sealed = protect(&plain).ok_or("Windows couldn't encrypt your sharing key")?;
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    std::fs::write(path, sealed).map_err(|e| format!("couldn't save your sharing key: {e}"))?;
    Ok(keys)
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
