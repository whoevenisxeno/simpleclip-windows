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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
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
        }
    }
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
    fn downloads_go_inside_the_clips_folder_by_default() {
        let s = Settings {
            clips_dirs: vec![PathBuf::from(r"D:\Clips")],
            ..Default::default()
        };
        assert_eq!(s.download_dir(), PathBuf::from(r"D:\Clips\Shared with me"));
    }
}
