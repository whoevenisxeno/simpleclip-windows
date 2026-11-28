//! What an add-on can ask SimpleClip to do. It drops a small JSON file in the
//! `host` folder inside its own folder, and the app does it while it is open.
//! New add-ons build on these without the app changing. See docs/ADDONS.md.

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const FOLDER: &str = "host";
/// Requests left over from while the app was closed are dropped.
const STALE: Duration = Duration::from_secs(30);
const PER_LOOK: usize = 20;
const MAX_SIZE: u64 = 4096;
const MAX_TEXT: usize = 200;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Ask {
    /// A message at the bottom of the window.
    Toast {
        text: String,
        #[serde(default)]
        warn: bool,
    },
    /// Plays a clip in SimpleClip.
    Play { path: PathBuf },
    /// Looks for new clips.
    Rescan,
    /// Opens the add-on's own page.
    OpenPage,
}

fn media(path: &Path) -> bool {
    let known = ["mp4", "mkv", "mov", "webm", "png", "jpg", "jpeg"];
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| known.iter().any(|m| e.eq_ignore_ascii_case(m)))
}

pub fn parse(text: &str) -> Option<Ask> {
    match serde_json::from_str::<Ask>(text).ok()? {
        Ask::Toast { text, warn } => {
            let text: String = text
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_TEXT)
                .collect();
            (!text.trim().is_empty()).then_some(Ask::Toast { text, warn })
        }
        Ask::Play { path } => (media(&path) && path.is_file()).then_some(Ask::Play { path }),
        other => Some(other),
    }
}

/// Takes what is waiting for one add-on. Every file is removed once read, and
/// requests this version does not know are ignored.
pub fn take(addon_dir: &Path) -> Vec<Ask> {
    let Ok(entries) = std::fs::read_dir(addon_dir.join(FOLDER)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    files
        .into_iter()
        .take(PER_LOOK)
        .filter_map(|p| {
            let meta = std::fs::metadata(&p).ok()?;
            let fresh = meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_none_or(|age| age < STALE);
            let text = (fresh && meta.len() <= MAX_SIZE)
                .then(|| std::fs::read_to_string(&p).ok())
                .flatten();
            std::fs::remove_file(&p).ok()?;
            parse(&text?)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_requests_are_read_once_and_others_are_ignored() {
        let dir = std::env::temp_dir().join(format!("sc-hostapi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(FOLDER)).unwrap();
        let put = |name: &str, text: &str| {
            std::fs::write(dir.join(FOLDER).join(name), text).unwrap();
        };
        put("1.json", r#"{"do":"toast","text":"hi\u0007"}"#);
        put("2.json", r#"{"do":"rescan"}"#);
        put("3.json", r#"{"do":"something-from-the-future","x":1}"#);
        put(
            "4.json",
            r#"{"do":"play","path":"C:/Windows/System32/cmd.exe"}"#,
        );
        put("5.json", "nonsense");
        put("6.tmp", r#"{"do":"rescan"}"#);
        let hi = Ask::Toast {
            text: "hi".into(),
            warn: false,
        };
        assert_eq!(take(&dir), vec![hi, Ask::Rescan]);
        assert!(take(&dir).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn long_messages_are_cut_and_empty_ones_dropped() {
        let long = format!(r#"{{"do":"toast","text":"{}"}}"#, "a".repeat(900));
        assert!(matches!(parse(&long), Some(Ask::Toast { text, .. }) if text.len() == MAX_TEXT));
        assert_eq!(parse(r#"{"do":"toast","text":"  "}"#), None);
        assert_eq!(parse(r#"{"do":"open-page"}"#), Some(Ask::OpenPage));
    }
}
