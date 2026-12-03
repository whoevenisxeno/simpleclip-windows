//! Where SimpleClip keeps its files.
//!
//! With `SC_HOME` set, everything lives under that folder instead, so a test
//! copy cannot touch the real settings, library or clips. A test copy also
//! leaves the "start with Windows" entry alone (see `sandboxed`).

use std::path::PathBuf;

pub struct Dirs {
    config: PathBuf,
    data: PathBuf,
    local: PathBuf,
}

impl Dirs {
    pub fn config_dir(&self) -> &std::path::Path {
        &self.config
    }

    pub fn data_dir(&self) -> &std::path::Path {
        &self.data
    }

    pub fn data_local_dir(&self) -> &std::path::Path {
        &self.local
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("SC_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn sandboxed() -> bool {
    home().is_some()
}

/// Laid out like %APPDATA% and %LOCALAPPDATA%, which add-ons read directly.
fn under(home: PathBuf) -> Dirs {
    let roaming = home.join("roaming").join("SimpleClip");
    Dirs {
        config: roaming.join("config"),
        data: roaming.join("data"),
        local: home.join("local").join("SimpleClip").join("data"),
    }
}

pub fn dirs() -> Option<Dirs> {
    if let Some(home) = home() {
        return Some(under(home));
    }
    directories::ProjectDirs::from("", "", "SimpleClip").map(|d| Dirs {
        config: d.config_dir().to_path_buf(),
        data: d.data_dir().to_path_buf(),
        local: d.data_local_dir().to_path_buf(),
    })
}

pub fn videos() -> Option<PathBuf> {
    if let Some(home) = home() {
        return Some(home.join("videos"));
    }
    directories::UserDirs::new().and_then(|d| d.video_dir().map(PathBuf::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_home_holds_everything() {
        let d = under(PathBuf::from("x"));
        for p in [d.config_dir(), d.data_dir(), d.data_local_dir()] {
            assert!(p.starts_with("x"), "{p:?}");
        }
    }
}
