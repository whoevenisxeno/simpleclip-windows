use sc_core::config::Config;
use std::path::PathBuf;
use std::time::SystemTime;

pub fn path() -> PathBuf {
    Config::default_path().unwrap_or_else(|_| PathBuf::from("simpleclip-config.toml"))
}

pub fn load() -> Config {
    Config::load_or_recover(&path())
}

pub fn save(cfg: &Config) -> Result<(), String> {
    cfg.validate().map_err(|e| e.to_string())?;
    cfg.save(&path()).map_err(|e| e.to_string())
}

/// The settings file, and when it was last read or written by this window.
pub struct File {
    path: PathBuf,
    seen: Option<SystemTime>,
}

impl File {
    pub fn new(path: PathBuf) -> Self {
        let seen = modified(&path);
        Self { path, seen }
    }

    pub fn save(&mut self, cfg: &Config) -> Result<(), String> {
        cfg.validate().map_err(|e| e.to_string())?;
        cfg.save(&self.path).map_err(|e| e.to_string())?;
        self.seen = modified(&self.path);
        Ok(())
    }

    /// The settings, when something else changed them, such as the tray icon.
    pub fn changed(&mut self) -> Option<Config> {
        let now = modified(&self.path);
        if now.is_none() || now == self.seen {
            return None;
        }
        let cfg = Config::load(&self.path).ok()?;
        self.seen = now;
        Some(cfg)
    }
}

fn modified(path: &std::path::Path) -> Option<SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}
