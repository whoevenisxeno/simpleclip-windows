//! Clip lengths for the badge on thumbnails, read one at a time off the UI
//! thread and remembered while the app runs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

const RETRY_AFTER: Duration = Duration::from_secs(20);

#[derive(Clone, Copy)]
enum Length {
    Reading,
    Secs(f64),
    Failed(Instant),
}

/// Keyed by when the file was written too, so a replaced clip is read again.
type Key = (PathBuf, SystemTime);
type Known = Mutex<HashMap<Key, Length>>;

fn known() -> &'static Known {
    static KNOWN: OnceLock<Known> = OnceLock::new();
    KNOWN.get_or_init(Default::default)
}

fn queue() -> &'static crossbeam_channel::Sender<(Key, egui::Context)> {
    static QUEUE: OnceLock<crossbeam_channel::Sender<(Key, egui::Context)>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<(Key, egui::Context)>();
        std::thread::spawn(move || {
            for (key, ctx) in rx {
                let got = match secs(&key.0) {
                    Some(s) => Length::Secs(s),
                    None => Length::Failed(Instant::now()),
                };
                if let Ok(mut k) = known().lock() {
                    k.insert(key, got);
                }
                ctx.request_repaint();
            }
        });
        tx
    })
}

/// How long a clip runs, or nothing when it doesn't open.
pub fn secs(path: &Path) -> Option<f64> {
    sc_ffmpeg::media_info(path)
        .ok()
        .map(|m| m.duration)
        .filter(|s| s.is_finite() && *s > 0.0)
}

pub fn label(secs: f64) -> String {
    let s = secs.round().max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn due(have: Option<&Length>) -> bool {
    match have {
        None => true,
        Some(Length::Failed(at)) => at.elapsed() >= RETRY_AFTER,
        Some(_) => false,
    }
}

/// The length of a clip, once it has been read.
pub fn of(ctx: &egui::Context, path: &Path, modified: SystemTime) -> Option<String> {
    let key = (path.to_path_buf(), modified);
    let mut k = known().lock().ok()?;
    if due(k.get(&key)) {
        k.insert(key.clone(), Length::Reading);
        let _ = queue().send((key, ctx.clone()));
        return None;
    }
    match k.get(&key) {
        Some(Length::Secs(s)) => Some(label(*s)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_read_like_a_clock() {
        assert_eq!(label(45.2), "0:45");
        assert_eq!(label(125.0), "2:05");
        assert_eq!(label(3661.0), "1:01:01");
    }

    #[test]
    fn a_failed_read_is_tried_again_later() {
        assert!(!due(Some(&Length::Failed(Instant::now()))));
        if let Some(past) = Instant::now().checked_sub(RETRY_AFTER) {
            assert!(due(Some(&Length::Failed(past))));
        }
    }

    #[test]
    fn a_replaced_clip_shows_its_new_length() {
        let dir = std::env::temp_dir().join(format!("sc-lengths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("a.mp4");
        let ctx = egui::Context::default();
        let read = |secs: u32, at: SystemTime| {
            assert!(sc_ffmpeg::sample::make_clip(&clip, secs, 160, 90, false));
            for _ in 0..200 {
                if let Some(text) = of(&ctx, &clip, at) {
                    return text;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("never read");
        };
        let first = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
        assert_eq!(read(4, first), "0:04");
        assert_eq!(read(2, first + Duration::from_secs(1)), "0:02");
        let _ = std::fs::remove_dir_all(dir);
    }
}
