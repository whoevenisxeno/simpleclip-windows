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
        FolderPolicy::PerApp => base.join(safe_name(app.unwrap_or("unknown"))),
    };

    let time = format!("{h:02}{mi:02}{s:02}");
    let name = cfg
        .save
        .filename_template
        .replace("{date}", &format!("{y:04}{mo:02}{d:02}"))
        .replace("{time}", &time)
        .replace("{app}", app.unwrap_or(""));
    let name = safe_name(&name);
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

/// Leaves room for what is added to it: `-235959-2`, `-trim2`, `.mp4.scpart`.
const LONGEST: usize = 100;

/// `clean`, made into something Windows will take as a file name.
fn safe_name(s: &str) -> String {
    let name: String = clean(s).chars().take(LONGEST).collect();
    let name = name.trim_end_matches(['-', '_']);
    if name.is_empty() {
        return "clip".into();
    }
    let upper = name.to_ascii_uppercase();
    let port = |p| {
        upper
            .strip_prefix(p)
            .is_some_and(|n: &str| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
    };
    if matches!(&upper[..], "CON" | "PRN" | "AUX" | "NUL") || port("COM") || port("LPT") {
        return format!("clip-{name}");
    }
    name.to_string()
}

/// Letters and digits of any script, with the marks some of them are written with.
fn belongs(c: char) -> bool {
    c.is_alphanumeric()
        || c == '_'
        || (('\u{300}'..='\u{1fff}').contains(&c) && !c.is_whitespace() && !c.is_control())
}

fn clean(s: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in s.chars() {
        let c = if belongs(ch) { ch } else { '-' };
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
    let stem = exe.file_stem()?.to_str()?.to_lowercase();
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

    fn named(template: &str, app: Option<&str>) -> String {
        let mut cfg = Config::default();
        cfg.save.directory = Some("Z:/none".into());
        cfg.save.filename_template = template.into();
        let path = media_path(&cfg, app, "mp4");
        path.file_name().unwrap().to_str().unwrap().to_string()
    }

    #[test]
    fn a_name_with_nothing_left_in_it_falls_back_to_clip() {
        assert_eq!(named("{app}", None), "clip.mp4");
        assert_eq!(named(" -_- ", None), "clip.mp4");
        assert_eq!(named("***", Some("x")), "clip.mp4");
        assert_eq!(named("", Some("x")), "clip.mp4");
        assert_eq!(named("sc-{app}", Some("apex")), "sc-apex.mp4");
    }

    #[test]
    fn letters_of_any_script_are_kept_and_symbols_are_not() {
        assert_eq!(named("клип {app}", Some("原神")), "клип-原神.mp4");
        assert_eq!(named("città/è:più", None), "città-è-più.mp4");
        assert_eq!(named("खेल วิดีโอที่", None), "खेल-วิดีโอที่.mp4");
        assert_eq!(named("a\u{202e}b\u{3000}c\u{2122}", None), "a-b-c.mp4");
    }

    #[test]
    fn names_windows_keeps_for_itself_are_changed() {
        for bad in ["con", "NUL", "aux", "prn", "com1", "LPT9"] {
            assert_eq!(named("{app}", Some(bad)), format!("clip-{bad}.mp4"));
        }
        assert_eq!(named("{app}", Some("com10")), "com10.mp4");
        assert_eq!(named("{app}", Some("console")), "console.mp4");
        let mut cfg = Config::default();
        cfg.save.directory = Some("Z:/none".into());
        cfg.save.folder_policy = FolderPolicy::PerApp;
        let path = media_path(&cfg, Some("aux"), "mp4");
        assert_eq!(path.parent().unwrap().file_name().unwrap(), "clip-aux");
    }

    #[test]
    fn a_very_long_name_can_still_be_written() {
        let dir = std::env::temp_dir().join(format!("sc-naming-long-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for letter in ["a", "原", "𝒜"] {
            let name = named(&letter.repeat(400), None);
            let stem = name.strip_suffix(".mp4").unwrap();
            std::fs::write(dir.join(format!("{stem}-235959-12-trim2.mp4.scpart")), b"x").unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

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
