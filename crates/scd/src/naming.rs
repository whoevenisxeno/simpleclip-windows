use sc_core::config::{Config, FolderPolicy};
use std::path::PathBuf;

pub fn clip_path(cfg: &Config, app: Option<&str>) -> PathBuf {
    media_path(cfg, app, "mp4")
}

pub fn screenshot_path(cfg: &Config, app: Option<&str>) -> PathBuf {
    media_path(cfg, app, "png")
}

fn media_path(cfg: &Config, app: Option<&str>, ext: &str) -> PathBuf {
    let base = cfg.save.resolve_dir();

    let (y, mo, d, h, mi, s) = now();
    let dir = match cfg.save.folder_policy {
        FolderPolicy::Flat => base,
        FolderPolicy::PerDay => base.join(format!("{y:04}-{mo:02}-{d:02}")),
        FolderPolicy::PerApp => base.join(app.unwrap_or("unknown")),
    };

    let time = format!("{h:02}{mi:02}{s:02}");
    let name = cfg
        .save
        .filename_template
        .replace("{date}", &format!("{y:04}{mo:02}{d:02}"))
        .replace("{time}", &time)
        .replace("{app}", app.unwrap_or(""));
    let name = clean(&name);
    let path = dir.join(format!("{name}.{ext}"));
    if !path.exists() {
        return path;
    }
    let timed = path.with_file_name(format!("{name}-{time}.{ext}"));
    if !timed.exists() {
        return timed;
    }
    (2u32..)
        .map(|n| path.with_file_name(format!("{name}-{time}-{n}.{ext}")))
        .find(|p| !p.exists())
        .unwrap_or(timed)
}

fn clean(s: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in s.chars() {
        let c = if ch.is_ascii_alphanumeric() || ch == '_' {
            ch
        } else {
            '-'
        };
        if c == '-' {
            if prev_dash {
                continue;
            }
            prev_dash = true;
        } else {
            prev_dash = false;
        }
        out.push(c);
    }
    out.trim_matches(&['-', '_'][..]).to_string()
}

pub fn foreground_app() -> Option<String> {
    let exe = crate::win::foreground_exe()?;
    let stem = exe.file_stem()?.to_str()?.to_ascii_lowercase();
    if matches!(stem.as_str(), "explorer" | "scd" | "sc-gui" | "searchhost") {
        return None;
    }
    let app = clean(&stem);
    (!app.is_empty()).then_some(app)
}

fn now() -> (i64, u32, u32, u32, u32, u32) {
    let t = crate::win::local_time();
    (
        t.0 as i64, t.1 as u32, t.2 as u32, t.3 as u32, t.4 as u32, t.5 as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_second_saves_get_distinct_names() {
        let dir = std::env::temp_dir().join(format!("sc-naming-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = Config::default();
        cfg.save.directory = Some(dir.clone());
        cfg.save.folder_policy = FolderPolicy::Flat;
        std::fs::create_dir_all(&dir).unwrap();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..6 {
            let p = media_path(&cfg, Some("game"), "mp4");
            assert!(seen.insert(p.clone()), "reused {}", p.display());
            std::fs::write(&p, b"x").unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
