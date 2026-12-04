//! Clip lengths for the badge on thumbnails, read one at a time off the UI
//! thread and remembered while the app runs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

type Known = Mutex<HashMap<PathBuf, Option<f64>>>;

fn known() -> &'static Known {
    static KNOWN: OnceLock<Known> = OnceLock::new();
    KNOWN.get_or_init(Default::default)
}

fn queue() -> &'static crossbeam_channel::Sender<(PathBuf, egui::Context)> {
    static QUEUE: OnceLock<crossbeam_channel::Sender<(PathBuf, egui::Context)>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<(PathBuf, egui::Context)>();
        std::thread::spawn(move || {
            for (path, ctx) in rx {
                let secs = read(&path);
                if let Ok(mut k) = known().lock() {
                    k.insert(path, secs);
                }
                ctx.request_repaint();
            }
        });
        tx
    })
}

fn read(path: &Path) -> Option<f64> {
    #[cfg(windows)]
    {
        sc_ffmpeg::source_facts(path).ok().map(|s| s.secs)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

pub fn label(secs: f64) -> String {
    let s = secs.round().max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The length of a clip, once it has been read.
pub fn of(ctx: &egui::Context, path: &Path) -> Option<String> {
    let mut k = known().lock().ok()?;
    match k.get(path) {
        Some(secs) => secs.map(label),
        None => {
            k.insert(path.to_path_buf(), None);
            let _ = queue().send((path.to_path_buf(), ctx.clone()));
            None
        }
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
}
