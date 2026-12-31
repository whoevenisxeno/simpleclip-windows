//! What an add-on can ask SimpleClip to do. It drops a small JSON file in the
//! `host` folder inside its own folder, and the app does it while it is open.
//! New add-ons build on these without the app changing. See docs/ADDONS.md.

use sc_core::store;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const FOLDER: &str = "host";
/// Requests left over from while the app was closed are dropped.
const STALE: Duration = Duration::from_secs(30);
const PER_LOOK: usize = 20;
const MAX_SIZE: u64 = 16 * 1024;
const MAX_NOTE: usize = 2000;
const MAX_TAGS: usize = 8;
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
    /// Opens a clip in the editor.
    Edit { path: PathBuf },
    /// Opens a clip's details, with everything that can be done to it.
    Details { path: PathBuf },
    /// Opens "Compress for Discord" for a clip.
    Compress { path: PathBuf },
    /// Gives a clip the add-on brought in its note and bookmarks.
    Annotate {
        path: PathBuf,
        #[serde(default)]
        note: String,
        #[serde(default)]
        tags: Vec<Tag>,
        /// The game it belongs to, when the file's name doesn't say.
        #[serde(default)]
        game: String,
        /// Where it came from, in words, shown with the clip.
        #[serde(default)]
        from: String,
    },
    /// Opens the add-on's own page.
    OpenPage,
    /// Returns to the screen the person was on before the page opened.
    Back,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Tag {
    pub name: String,
    pub color: [u8; 3],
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
        Ask::Annotate {
            path,
            note,
            mut tags,
            game,
            from,
        } => {
            let game: String = game.chars().filter(|c| !c.is_control()).take(60).collect();
            let from: String = from
                .chars()
                .filter(|c| {
                    !c.is_control()
                        && !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
                })
                .take(90)
                .collect();
            tags.truncate(MAX_TAGS);
            for tag in &mut tags {
                tag.name = tag
                    .name
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(30)
                    .collect();
            }
            tags.retain(|t| !t.name.trim().is_empty());
            let note = note.chars().take(MAX_NOTE).collect();
            (media(&path) && path.is_file()).then_some(Ask::Annotate {
                path,
                note,
                tags,
                game,
                from,
            })
        }
        ask => {
            let usable = match &ask {
                Ask::Play { path }
                | Ask::Edit { path }
                | Ask::Details { path }
                | Ask::Compress { path } => media(path) && path.is_file(),
                _ => true,
            };
            usable.then_some(ask)
        }
    }
}

/// Takes what is waiting for one add-on. Every file is removed once read, and
/// requests this version does not know are ignored.
const WATCH_EVERY: Duration = Duration::from_millis(700);

/// Wakes the window when an add-on wants something or its badge changed, so
/// that the window can sleep until then.
#[derive(Default)]
pub struct Watch {
    folders: Option<Arc<Mutex<Vec<PathBuf>>>>,
}

impl Watch {
    pub fn set(&mut self, dirs: Vec<PathBuf>, ctx: &egui::Context) {
        if let Some(folders) = &self.folders {
            *folders.lock().unwrap_or_else(|e| e.into_inner()) = dirs;
            return;
        }
        if dirs.is_empty() {
            return;
        }
        let folders = Arc::new(Mutex::new(dirs));
        let (seen, ctx) = (Arc::downgrade(&folders), ctx.clone());
        self.folders = Some(folders);
        std::thread::spawn(move || {
            let (mut told, mut rounds) = (Vec::new(), 0);
            while let Some(folders) = seen.upgrade() {
                let dirs = folders.lock().unwrap_or_else(|e| e.into_inner()).clone();
                drop(folders);
                let lines = badges(&dirs);
                if lines != told {
                    // The window reads badges now and then, so one nudge can
                    // come too early.
                    (told, rounds) = (lines, 3);
                }
                if rounds > 0 || asked(&dirs, store::root().as_deref()) {
                    rounds = (rounds - 1).max(0);
                    ctx.request_repaint();
                }
                std::thread::sleep(WATCH_EVERY);
            }
        });
    }
}

fn badges(dirs: &[PathBuf]) -> Vec<Option<String>> {
    dirs.iter()
        .map(|d| {
            let s = store::read_status(d)?;
            (sc_core::addon::now_secs().saturating_sub(s.updated) <= 8).then_some(s.line)
        })
        .collect()
}

fn asked(dirs: &[PathBuf], root: Option<&Path>) -> bool {
    let holds = |dir: PathBuf| {
        std::fs::read_dir(dir).is_ok_and(|mut all| {
            all.any(|e| e.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "json")))
        })
    };
    dirs.iter().any(|d| holds(d.join(FOLDER)))
        || root.is_some_and(|r| holds(r.join(store::CLIP_TAGS)))
}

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
    fn a_sleeping_window_is_woken_by_an_add_on() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = std::env::temp_dir().join(format!("sc-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(FOLDER)).unwrap();
        let woken = Arc::new(AtomicUsize::new(0));
        let (ctx, count) = (egui::Context::default(), woken.clone());
        ctx.set_request_repaint_callback(move |_| {
            count.fetch_add(1, Ordering::Relaxed);
        });
        let mut watch = Watch::default();
        watch.set(vec![dir.clone()], &ctx);
        let wait = |more: Duration| {
            for _ in 0..3 {
                let _ = ctx.run(Default::default(), |_| {});
            }
            let before = woken.load(Ordering::Relaxed);
            std::thread::sleep(more);
            woken.load(Ordering::Relaxed) - before
        };
        let woken_since = |before: usize| {
            (0..100).any(|_| {
                std::thread::sleep(WATCH_EVERY / 4);
                woken.load(Ordering::Relaxed) > before
            })
        };
        wait(WATCH_EVERY * 4);
        assert_eq!(wait(WATCH_EVERY * 2), 0);
        let ask = dir.join(FOLDER).join("1.json");
        let before = woken.load(Ordering::Relaxed);
        std::fs::write(&ask, "{}").unwrap();
        assert!(woken_since(before));
        std::fs::remove_file(&ask).unwrap();
        wait(WATCH_EVERY * 2);
        let before = woken.load(Ordering::Relaxed);
        store::write_status(&dir, "3 new").unwrap();
        assert!(woken_since(before));
        drop(watch);
        let _ = std::fs::remove_dir_all(&dir);
    }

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
        assert_eq!(parse(r#"{"do":"back"}"#), Some(Ask::Back));
        for what in ["edit", "details", "compress", "annotate"] {
            let program = format!(r#"{{"do":"{what}","path":"C:/Windows/System32/cmd.exe"}}"#);
            assert_eq!(parse(&program), None, "{what}");
        }
    }
}
