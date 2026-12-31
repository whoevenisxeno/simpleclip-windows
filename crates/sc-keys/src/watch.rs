use sc_core::store::{self, Saved};
use sc_keys::burn::{self, Outcome};
use sc_keys::settings::{self, Settings};
use sc_keys::tape;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const LOOK: Duration = Duration::from_millis(500);
const SHOW_FOR: Duration = Duration::from_secs(12);
const NO_WINDOW: u32 = 0x0800_0000;
const BELOW_NORMAL: u32 = 0x0000_4000;

static NOTE: Mutex<Option<(String, Option<Instant>)>> = Mutex::new(None);

fn say(line: &str, keep: bool) {
    let until = (!keep).then(|| Instant::now() + SHOW_FOR);
    if let Ok(mut n) = NOTE.lock() {
        *n = Some((line.to_string(), until));
    }
}

pub fn note() -> Option<String> {
    let mut n = NOTE.lock().ok()?;
    match n.as_ref() {
        Some((line, None)) => Some(line.clone()),
        Some((line, Some(until))) if Instant::now() < *until => Some(line.clone()),
        _ => {
            *n = None;
            None
        }
    }
}

/// The saves that were not in the list before. Their times can't tell: two at
/// once may be listed in either order, and the clock can be set back.
fn fresh(list: Vec<Saved>, seen: &mut Vec<Saved>) -> Vec<Saved> {
    if list.is_empty() {
        return list;
    }
    let new = list.iter().filter(|s| !seen.contains(s)).cloned().collect();
    *seen = list;
    new
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "the clip".into())
}

/// The keys go through a pipe, so that they are never on the disk.
fn helper(
    dir: &Path,
    clip: &Path,
    (start, secs): (f64, f64),
    events: &[tape::Event],
) -> Result<Outcome, String> {
    use std::os::windows::process::CommandExt;
    let failed = |e: std::io::Error| format!("the helper could not start: {e}");
    let exe = std::env::current_exe().map_err(failed)?;
    let mut child = std::process::Command::new(exe)
        .arg("--dir")
        .arg(dir)
        .arg("--burn")
        .arg(clip)
        .arg("--start")
        .arg(format!("{start:.4}"))
        .arg("--secs")
        .arg(format!("{secs:.4}"))
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .creation_flags(NO_WINDOW | BELOW_NORMAL)
        .spawn()
        .map_err(failed)?;
    let work = burn::work_dir(dir, child.id());
    if let Some(mut pipe) = child.stdin.take() {
        let _ = pipe.write_all(tape::encode(events).as_bytes());
    }
    let out = child.wait_with_output();
    let _ = std::fs::remove_dir_all(&work);
    let out = out.map_err(|e| e.to_string())?;
    burn::read_report(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .last()
            .unwrap_or_default(),
    )
}

fn handle(dir: &Path, saved: &Saved) {
    let s = Settings::read(&settings::manifest(), &store::read_settings(dir));
    if !s.enabled || !saved.path.exists() {
        return;
    }
    let start = saved.start_ms as f64 / 1000.0;
    let end = saved.end_ms as f64 / 1000.0;
    let events = tape::recorded(start, end);
    if !tape::pressed_during(&events, start, end) {
        tracing::info!("no keys pressed during the clip, left as it is");
        return;
    }
    say("Adding your keys to the clip", true);
    let took = Instant::now();
    let name = name_of(&saved.path);
    match helper(dir, &saved.path, (start, end - start), &events) {
        Ok(Outcome::Added) => {
            tracing::info!(secs = took.elapsed().as_secs_f32(), "keys added");
            say(&format!("Added your keys to {name}"), false);
        }
        Ok(Outcome::Beside(p)) => {
            tracing::info!("the clip was open or edited, saved a copy with keys");
            say(
                &format!("Left {name} as it is, saved {} with your keys", name_of(&p)),
                false,
            );
        }
        Ok(Outcome::Quiet) => {
            if let Ok(mut n) = NOTE.lock() {
                *n = None;
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "could not add the keys");
            say(&format!("Could not add your keys to {name}: {e}"), false);
        }
    }
}

pub fn spawn(dir: PathBuf) {
    let Some(root) = dir.parent().map(Path::to_path_buf) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("clips".into())
        .spawn(move || {
            let mut seen = store::read_saves(&root);
            let clips: Vec<PathBuf> = seen.iter().map(|s| s.path.clone()).collect();
            burn::tidy(&dir, &clips, crate::parent::alive);
            loop {
                std::thread::sleep(LOOK);
                tape::forget_old();
                for saved in fresh(store::read_saves(&root), &mut seen) {
                    handle(&dir, &saved);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(end_ms: u64) -> Saved {
        Saved {
            path: PathBuf::from(format!("{end_ms}.mp4")),
            start_ms: end_ms.saturating_sub(30_000),
            end_ms,
        }
    }

    #[test]
    fn every_clip_is_picked_up_once_whatever_its_time_says() {
        let mut seen = vec![saved(5_000)];
        let mut look = |list: &[u64]| -> Vec<u64> {
            let list = list.iter().map(|t| saved(*t)).collect();
            fresh(list, &mut seen).iter().map(|s| s.end_ms).collect()
        };
        assert_eq!(look(&[5_000, 9_000]), [9_000]);
        assert_eq!(look(&[5_000, 9_000, 8_900]), [8_900], "saved at once");
        assert_eq!(look(&[9_000, 8_900, 100]), [100], "the clock went back");
        assert!(look(&[]).is_empty(), "the list could not be read");
        assert!(look(&[9_000, 8_900, 100]).is_empty());
    }

    #[test]
    fn notes_last_a_while_and_busy_ones_stay() {
        say("Adding your keys to the clip", true);
        assert_eq!(note().as_deref(), Some("Adding your keys to the clip"));
        say("Added", false);
        assert_eq!(note().as_deref(), Some("Added"));
        *NOTE.lock().unwrap() = Some(("old".into(), Some(Instant::now())));
        assert_eq!(note(), None);
    }
}
