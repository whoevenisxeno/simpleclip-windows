//! SimpleClip's buttons run a short-lived copy of the add-on. It leaves a note
//! here for the window, and there is only ever one window.

use crate::data;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    pub action: String,
    /// The clips the button was pressed on.
    pub picked: Vec<PathBuf>,
    pub clips: Vec<PathBuf>,
}

fn folder() -> PathBuf {
    data::dir().join("inbox")
}

pub fn post(r: &Request) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(folder())?;
        let name = format!("{:016x}", crate::safe::random_u64());
        let tmp = folder().join(format!("{name}.tmp"));
        std::fs::write(&tmp, serde_json::to_string(r).unwrap_or_default())?;
        std::fs::rename(tmp, folder().join(format!("{name}.json")))
    };
    write().map_err(|e| e.to_string())
}

pub fn take() -> Vec<Request> {
    let Ok(entries) = std::fs::read_dir(folder()) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| {
            let text = std::fs::read_to_string(&p).ok();
            std::fs::remove_file(&p).ok()?;
            serde_json::from_str(&text?).ok()
        })
        .collect()
}

/// Held for as long as the window is open. None means another window has it.
pub fn claim_window() -> Option<File> {
    std::fs::create_dir_all(data::dir()).ok()?;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(data::dir().join("window.lock"))
        .ok()
}

pub fn window_open() -> bool {
    claim_window().is_none()
}
