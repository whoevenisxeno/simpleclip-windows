#![cfg_attr(windows, windows_subsystem = "windows")]

mod front;
#[allow(dead_code)]
#[path = "../../../crates/scd/src/gamelist.rs"]
mod gamelist;
#[path = "../../../crates/scd/src/games.rs"]
mod games;
mod hear;
#[allow(dead_code)]
#[path = "../../../crates/sc-keys/src/parent.rs"]
mod parent;
#[allow(dead_code)]
#[path = "../../../crates/sc-keys/src/place.rs"]
mod place;
mod work;

use hear::Ears;
use sc_core::config::Config;
use sc_core::store;
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use work::{Job, Known, Library, Problem, Problems, Transcript};

const LOOK: Duration = Duration::from_secs(5);
const TELL: Duration = Duration::from_secs(3);
const CALM: Duration = Duration::from_secs(60);
const LONGEST_SECS: f64 = 600.0;

fn config() -> Config {
    Config::default_path()
        .and_then(|p| Config::load(&p))
        .unwrap_or_default()
}

fn transcripts() -> Option<PathBuf> {
    Some(sc_core::paths::dirs()?.data_local_dir().join("transcripts"))
}

fn library(config: &Config) -> Option<Library> {
    Some(Library::new(config, transcripts()?))
}

enum Outcome {
    Written,
    Interrupted,
    TooLong,
}

fn write_down(job: &Job, ears: &Ears, stop: impl Fn() -> bool) -> Result<Outcome, String> {
    let info = sc_ffmpeg::media_info(&job.clip).map_err(|e| e.to_string())?;
    if info.duration > LONGEST_SECS {
        return Ok(Outcome::TooLong);
    }
    let samples = hear::sound(&job.clip, info.audio_streams)?;
    let Some(lines) = ears.listen(&samples, stop) else {
        return Ok(Outcome::Interrupted);
    };
    let text: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    let transcript = Transcript {
        clip: job.clip.to_string_lossy().replace('\\', "/"),
        bytes: job.bytes,
        seconds: (info.duration * 10.0).round() / 10.0,
        model: work::MODEL.into(),
        text: text.join(" "),
        lines,
    };
    work::write(&job.out, &transcript).map_err(|e| e.to_string())?;
    Ok(Outcome::Written)
}

fn attempt(job: &Job, ears: &Ears, problems: &mut Problems, file: &Path, extra: &[String]) {
    let before = problems.get(&job.clip).cloned();
    let tries = before
        .as_ref()
        .filter(|p| p.bytes == job.bytes)
        .map_or(1, |p| p.tries + 1);
    let mut note = |tries: u32, error: String| {
        let bytes = job.bytes;
        problems.insert(
            job.clip.clone(),
            Problem {
                bytes,
                tries,
                error,
            },
        );
        let _ = work::write(file, problems);
    };
    note(tries, "stopped halfway".into());
    match write_down(job, ears, || front::game(extra)) {
        Ok(Outcome::TooLong) => return note(work::TRIES, "longer than 10 minutes".into()),
        Err(e) => return note(tries, e),
        Ok(Outcome::Written) => problems.remove(&job.clip),
        Ok(Outcome::Interrupted) => match before {
            Some(p) => problems.insert(job.clip.clone(), p),
            None => problems.remove(&job.clip),
        },
    };
    let _ = work::write(file, problems);
}

fn lowest_priority() {
    use windows::Win32::System::Threading::{
        GetCurrentProcess, SetPriorityClass, IDLE_PRIORITY_CLASS,
    };
    unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), IDLE_PRIORITY_CLASS);
    }
}

/// Changes whenever SimpleClip saves a clip.
fn last_save(dir: &Path) -> Option<SystemTime> {
    let file = dir.parent()?.join(store::SAVES);
    std::fs::metadata(file).ok()?.modified().ok()
}

/// The whole library is looked through once a minute, or right after a save.
struct Looks {
    next: Instant,
    save: Option<SystemTime>,
}

impl Looks {
    fn due(&mut self, now: Instant, save: Option<SystemTime>) -> bool {
        if now < self.next && save == self.save {
            return false;
        }
        self.save = save;
        true
    }
}

fn run(dir: PathBuf, parent: Option<u32>) {
    lowest_priority();
    let line = Arc::new(Mutex::new("Starting".to_string()));
    let (shown, folder) = (line.clone(), dir.clone());
    std::thread::spawn(move || loop {
        if parent.is_some_and(|p| !parent::alive(p)) {
            std::process::exit(0);
        }
        let now = shown.lock().map(|l| l.clone()).unwrap_or_default();
        let _ = store::write_status(&folder, &now);
        std::thread::sleep(TELL);
    });
    let say = |text: String| {
        if let Ok(mut l) = line.lock() {
            *l = text;
        }
    };

    let file = dir.join("problems.json");
    let mut problems: Problems = std::fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut ears: Option<Ears> = None;
    let mut sizes: HashMap<PathBuf, u64> = HashMap::new();
    let mut known = Known::default();
    let mut busy = Instant::now();
    let mut looks = Looks {
        next: Instant::now(),
        save: None,
    };
    loop {
        let config = config();
        let extra = &config.general.extra_games;
        if front::game(extra) {
            busy = Instant::now();
            looks.next = busy;
            ears = None;
            say("Paused while you play".into());
        }
        let jobs = match library(&config) {
            Some(l) if busy.elapsed() >= CALM && looks.due(Instant::now(), last_save(&dir)) => {
                l.forget_deleted(&mut known);
                l.pending(&problems, &mut known)
            }
            _ => {
                std::thread::sleep(LOOK);
                continue;
            }
        };
        let ready = jobs.iter().find(|j| sizes.get(&j.clip) == Some(&j.bytes));
        let Some(job) = ready else {
            // A clip is only taken once its size stays the same between looks.
            looks.next = Instant::now() + if jobs.is_empty() { CALM } else { LOOK };
            if jobs.is_empty() {
                ears = None;
                let skipped = problems
                    .iter()
                    .filter(|(clip, p)| p.tries >= work::TRIES && clip.exists())
                    .count();
                say(match skipped {
                    0 => "Every clip is written down".into(),
                    n => format!("Every clip is written down, {n} skipped"),
                });
            }
            sizes = jobs.into_iter().map(|j| (j.clip, j.bytes)).collect();
            std::thread::sleep(LOOK);
            continue;
        };
        say(match jobs.len() {
            1 => "1 clip left".into(),
            n => format!("{n} clips left"),
        });
        if ears.is_none() {
            match Ears::load(&dir.join("model")) {
                Ok(e) => ears = Some(e),
                Err(e) => {
                    say(format!("Can't start: {e}"));
                    std::thread::sleep(CALM);
                    continue;
                }
            }
        }
        if let Some(e) = &ears {
            attempt(job, e, &mut problems, &file, extra);
            // One that failed may be in use: it has to settle before the next try.
            sizes.remove(&job.clip);
        }
    }
}

fn copy(clip: Option<PathBuf>) -> serde_json::Value {
    let found = clip
        .and_then(|c| library(&config())?.transcript_of(&c))
        .and_then(|p| work::read(&p));
    match found {
        None => json!({"error": "This clip has no transcript yet"}),
        Some(t) if t.text.is_empty() => json!({"toast": "Nobody speaks in this clip"}),
        Some(t) => match clipboard_win::set_clipboard_string(&t.text) {
            Ok(()) => json!({"toast": "Transcript copied"}),
            Err(_) => json!({"error": "The clipboard is busy, try again"}),
        },
    }
}

fn main() {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let value = |flag: &str| args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone());
    if args.iter().any(|a| a == "--uninstall") {
        let _ = transcripts().map(std::fs::remove_dir_all);
        return;
    }
    if value("--button").is_some() {
        println!("{}", copy(value("--clip").map(PathBuf::from)));
        return;
    }
    if let Some(dir) = value("--dir") {
        run(dir.into(), value("--parent").and_then(|p| p.parse().ok()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_is_looked_through_when_it_is_time_or_after_a_save() {
        let now = Instant::now();
        let saved = |secs| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        let mut looks = Looks {
            next: now + CALM,
            save: saved(1),
        };
        assert!(!looks.due(now, saved(1)));
        assert!(looks.due(now, saved(2)));
        assert!(!looks.due(now, saved(2)));
        assert!(looks.due(now + CALM, saved(2)));
    }

    #[test]
    #[ignore = "needs SC_TEST_CLIP and SC_TEST_MODEL"]
    fn a_real_clip_from_start_to_finish() {
        let clip = PathBuf::from(std::env::var_os("SC_TEST_CLIP").unwrap());
        let model = PathBuf::from(std::env::var_os("SC_TEST_MODEL").unwrap());
        let out = std::env::temp_dir().join(format!("sc-transcribe-real-{}", std::process::id()));
        let mut config = Config::default();
        config.save.directory = clip.parent().map(Path::to_path_buf);
        let library = Library::new(&config, out.clone());
        let ears = Ears::load(&model).unwrap();
        let mine = |l: &Library| {
            l.pending(&Problems::new(), &mut Known::default())
                .into_iter()
                .find(|j| j.clip == clip)
        };

        let job = mine(&library).unwrap();
        assert!(matches!(
            write_down(&job, &ears, || true),
            Ok(Outcome::Interrupted)
        ));
        assert!(matches!(
            write_down(&job, &ears, || false),
            Ok(Outcome::Written)
        ));
        assert!(mine(&library).is_none());
        let t = work::read(&job.out).unwrap();
        assert!(!t.lines.is_empty());
        let mut last = 0.0;
        for (at, word) in t.lines.iter().flat_map(|l| &l.words) {
            assert!(*at >= last && *at <= t.seconds + 1.0, "{word} at {at}");
            last = *at;
        }
        if let Some(keep) = std::env::var_os("SC_TEST_KEEP") {
            std::fs::copy(&job.out, keep).unwrap();
        }
        let _ = std::fs::remove_dir_all(&out);
    }
}
