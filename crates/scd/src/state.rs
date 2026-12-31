use crate::pipeline::Pipeline;
use crate::watchdog::Watchdog;
use sc_core::capture::CaptureState;
use sc_core::config::Config;
use sc_core::ipc::StatusReport;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

/// How long quitting waits for clips still being written.
const LAST_SAVES: Duration = Duration::from_secs(20);

/// No two of these locks are ever held together: whoever needs the settings
/// and the pipeline copies the settings first.
#[derive(Clone)]
pub struct Daemon {
    pub config: Arc<RwLock<Config>>,
    pipeline: Arc<Mutex<Option<Pipeline>>>,
    running: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    waiting: Arc<AtomicBool>,
    problem: Arc<Mutex<Option<String>>>,
    watchdog: Arc<OnceLock<std::thread::Thread>>,
    saves: Arc<Saves>,
}

#[derive(Default)]
struct Saves {
    open: Mutex<usize>,
    done: Condvar,
    /// One clip is written at a time, so that each gets a name of its own.
    writing: Mutex<()>,
}

struct Saving<'a>(&'a Saves);

impl Saves {
    fn begin(&self) -> Saving<'_> {
        *self.open.lock().unwrap() += 1;
        Saving(self)
    }

    /// False if some were still going when time ran out.
    fn wait(&self, most: Duration) -> bool {
        let open = self.open.lock().unwrap();
        let wait = self.done.wait_timeout_while(open, most, |n| *n > 0);
        !wait.unwrap().1.timed_out()
    }
}

impl Drop for Saving<'_> {
    fn drop(&mut self) {
        *self.0.open.lock().unwrap() -= 1;
        self.0.done.notify_all();
    }
}

impl Daemon {
    pub fn new(config: Config) -> Self {
        // Resting from the start, until a game is seen.
        let waiting = Arc::new(AtomicBool::new(config.general.games_only));
        Self {
            waiting,
            config: Arc::new(RwLock::new(config)),
            pipeline: Arc::default(),
            running: Arc::default(),
            paused: Arc::default(),
            problem: Arc::default(),
            watchdog: Arc::default(),
            saves: Arc::default(),
        }
    }

    pub fn apply_config(&self, new: Config) {
        crate::win::set_autostart(new.general.autostart);
        crate::popup::configure(&new.general);
        *self.config.write().unwrap() = new;
        if let Some(t) = self.watchdog.get() {
            t.unpark();
        }
    }

    /// Starts the one thread that ever starts or stops recording.
    pub fn keep_recording(&self) -> std::io::Result<()> {
        let d = self.clone();
        let thread = std::thread::Builder::new()
            .name("sc-watchdog".into())
            .spawn(move || d.watch())?;
        let _ = self.watchdog.set(thread.thread().clone());
        Ok(())
    }

    fn watch(&self) {
        let mut dog = Watchdog::default();
        loop {
            let cfg = self.config.read().unwrap().clone();
            let vitals = self.pipeline.lock().unwrap().as_ref().map(|p| {
                p.set_volumes(cfg.audio.desktop_volume, cfg.audio.mic_volume);
                p.set_sync_offset_ms(cfg.audio.sync_offset_ms);
                p.vitals()
            });
            if dog.start_due(&cfg, vitals.as_ref(), Instant::now()) {
                if vitals.is_some() {
                    let why = dog
                        .problem()
                        .unwrap_or("the settings or the screen changed");
                    tracing::info!(why, "recording starts over");
                }
                self.stop();
                let error = self.start(&cfg).err().map(|e| format!("{e:#}"));
                match &error {
                    Some(error) => tracing::error!(error, "capture failed to start"),
                    None => tracing::info!("capture pipeline started"),
                }
                dog.attempted(cfg, error, Instant::now());
            }
            *self.problem.lock().unwrap() = dog.problem().map(str::to_string);
            std::thread::park_timeout(crate::watchdog::EVERY);
        }
    }

    fn start(&self, cfg: &Config) -> anyhow::Result<()> {
        let p = Pipeline::start(cfg)?;
        let mut slot = self.pipeline.lock().unwrap();
        // Read with the lock held, as pausing sets them.
        p.set_idle(self.waiting());
        p.set_paused(self.paused.load(Ordering::Relaxed));
        *slot = Some(p);
        self.running.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
        // Dropped after the lock is let go, since stopping takes a moment.
        let old = self.pipeline.lock().unwrap().take();
        drop(old);
    }

    /// Lets clips being written finish before the program goes away.
    pub fn finish_saves(&self) {
        if !self.saves.wait(LAST_SAVES) {
            tracing::warn!("quitting with a clip still being written");
        }
    }

    fn not_running(&self) -> String {
        let problem = self.problem.lock().unwrap().clone();
        problem.unwrap_or_else(|| "SimpleClip is not recording right now".into())
    }

    pub fn save_clip(&self, last_secs: Option<u32>) -> Result<(PathBuf, f64), String> {
        if self.capture_state() == CaptureState::Paused {
            return Err("recording is paused".into());
        }
        let _saving = self.saves.begin();
        let started = Instant::now();
        let ended = std::time::SystemTime::now();
        let cfg = self.config.read().unwrap().clone();
        let app = crate::naming::foreground_app();
        let secs = last_secs.unwrap_or(cfg.buffer.replay_duration_secs);
        let clip = self.pipeline.lock().unwrap().as_ref().map(|p| p.clip(secs));
        let clip = clip.ok_or_else(|| self.not_running())?.map_err(|e| {
            if self.waiting() {
                "nothing is recorded yet: SimpleClip is waiting for a game".to_string()
            } else {
                format!("{e:#}")
            }
        })?;
        let (path, dur, elsewhere) = {
            let _turn = self.saves.writing.lock().unwrap();
            write_somewhere(&cfg, app.as_deref(), |path| clip.write(path))?
        };
        note_save(&path, ended, dur);
        crate::notify::clip_saved(
            &crate::notify::SavedClip {
                path: &path,
                secs: dur,
                app: app.as_deref(),
                encoder: clip.encoder,
                width: clip.width,
                height: clip.height,
                fps: cfg.capture.target_fps,
                took: started.elapsed(),
                elsewhere,
            },
            &cfg,
        );
        Ok((path, dur))
    }

    fn frame(&self) -> Result<sc_core::capture::VideoFrame, String> {
        let frame = self.pipeline.lock().unwrap().as_ref().map(Pipeline::frame);
        frame
            .ok_or_else(|| self.not_running())?
            .map_err(|e| format!("{e:#}"))
    }

    pub fn screenshot(&self) -> Result<PathBuf, String> {
        let frame = self.frame()?;
        let cfg = self.config.read().unwrap().clone();
        let app = crate::naming::foreground_app();
        let path = crate::naming::screenshot_path(&cfg, app.as_deref());
        crate::pipeline::write_png(&frame, &path).map_err(|e| format!("{e:#}"))?;
        crate::notify::screenshot_saved(&path, frame.width, frame.height, &cfg);
        Ok(path)
    }

    pub fn grab_region(&self, region: [f32; 4]) -> Result<(u32, u32, Vec<u8>, Vec<u8>), String> {
        crate::pipeline::crop(&self.frame()?, region).map_err(|e| format!("{e:#}"))
    }

    pub fn set_paused(&self, paused: bool) {
        {
            let pipeline = self.pipeline.lock().unwrap();
            self.paused.store(paused, Ordering::Relaxed);
            if let Some(p) = pipeline.as_ref() {
                p.set_paused(paused);
            }
        }
        if paused {
            crate::notify::buffering_paused(&self.config.read().unwrap());
        }
    }

    pub fn waiting(&self) -> bool {
        self.waiting.load(Ordering::Relaxed)
    }

    pub fn set_waiting(&self, waiting: bool, game: Option<&str>) {
        {
            let pipeline = self.pipeline.lock().unwrap();
            if self.waiting.swap(waiting, Ordering::Relaxed) == waiting {
                return;
            }
            if let Some(p) = pipeline.as_ref() {
                p.set_idle(waiting);
            }
        }
        match game {
            Some(game) => tracing::info!(game, "a game is open; recording"),
            None if waiting => tracing::info!("no game is open; resting"),
            None => tracing::info!("recording all the time again"),
        }
    }

    pub fn capture_state(&self) -> CaptureState {
        if self.paused.load(Ordering::Relaxed) {
            CaptureState::Paused
        } else if self.running.load(Ordering::Relaxed) {
            CaptureState::Active
        } else {
            CaptureState::Stopped
        }
    }

    pub fn status_report(&self) -> StatusReport {
        let buffer_secs = self.config.read().unwrap().buffer.replay_duration_secs;
        let held = self.pipeline.lock().unwrap().as_ref().map(|p| {
            let monitor = sc_core::capture::MonitorInfo {
                id: "captured".into(),
                name: "captured display".into(),
                width: p.width,
                height: p.height,
                refresh_mhz: 0,
                primary: true,
                x: 0,
                y: 0,
            };
            (p.buffer_fill(), p.encoder, monitor)
        });
        let (buffer_fill, encoder, monitor) = match held {
            Some((fill, encoder, monitor)) => (fill, Some(encoder), Some(monitor)),
            None => (0.0, None, None),
        };
        StatusReport {
            state: self.capture_state(),
            recording: false,
            buffer_secs,
            buffer_fill,
            monitor,
            encoder,
            drift_ms: 0.0,
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
            waiting: self.waiting(),
            problem: self.problem.lock().unwrap().clone(),
        }
    }
}

/// The same settings, saving to the folder used when none is chosen.
pub fn usual_folder(cfg: &Config) -> Config {
    let mut usual = cfg.clone();
    usual.save.directory = None;
    usual
}

/// Writes a clip to the chosen folder or, if that fails (an unplugged or full
/// drive), to the usual one. Also says whether it had to.
fn write_somewhere(
    cfg: &Config,
    app: Option<&str>,
    write: impl Fn(&Path) -> anyhow::Result<f64>,
) -> Result<(PathBuf, f64, bool), String> {
    let path = crate::naming::clip_path(cfg, app);
    let error = match write(&path) {
        Ok(secs) => return Ok((path, secs, false)),
        Err(e) => format!("{e:#}"),
    };
    if cfg.save.directory.is_none() {
        return Err(error);
    }
    tracing::warn!(
        error,
        "the clip folder can't be used; saving to the usual one"
    );
    let path = crate::naming::clip_path(&usual_folder(cfg), app);
    match write(&path) {
        Ok(secs) => Ok((path, secs, true)),
        Err(_) => Err(error),
    }
}

fn note_save(path: &std::path::Path, ended: std::time::SystemTime, secs: f64) {
    let Some(root) = sc_core::store::root() else {
        return;
    };
    let end_ms = ended
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let saved = sc_core::store::Saved {
        path: path.to_path_buf(),
        start_ms: end_ms.saturating_sub((secs.max(0.0) * 1000.0) as u64),
        end_ms,
    };
    if let Err(e) = sc_core::store::note_save(&root, saved) {
        tracing::warn!(error = %e, "could not note the save for add-ons");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pausing_outlives_a_recorder_that_stops() {
        let d = Daemon::new(Config::default());
        assert_eq!(d.capture_state(), CaptureState::Stopped);
        d.running.store(true, Ordering::Relaxed);
        assert_eq!(d.capture_state(), CaptureState::Active);
        d.paused.store(true, Ordering::Relaxed);
        d.stop();
        assert_eq!(d.capture_state(), CaptureState::Paused);
        d.set_paused(false);
        assert_eq!(d.capture_state(), CaptureState::Stopped);
    }

    #[test]
    fn a_clip_folder_that_is_gone_does_not_lose_the_clip() {
        std::env::set_var("SC_HOME", std::env::temp_dir().join("sc-no-such-home"));
        let mut cfg = Config::default();
        let gone = PathBuf::from("gone-drive");
        cfg.save.directory = Some(gone.clone());
        let write = |path: &Path| {
            anyhow::ensure!(!path.starts_with(&gone), "no such drive");
            Ok(12.0)
        };
        let (path, secs, elsewhere) = write_somewhere(&cfg, None, write).unwrap();
        assert!(path.starts_with(usual_folder(&cfg).save.resolve_dir()));
        assert!(elsewhere && secs == 12.0);
        let error = write_somewhere(&cfg, None, |_| anyhow::bail!("full")).unwrap_err();
        assert_eq!(error, "full");
        cfg.save.directory = None;
        assert!(!write_somewhere(&cfg, None, |_| Ok(1.0)).unwrap().2);
    }

    #[test]
    fn quitting_waits_for_a_save_but_not_for_ever() {
        let saves = Arc::new(Saves::default());
        assert!(saves.wait(Duration::ZERO));
        let saving = saves.begin();
        assert!(!saves.wait(Duration::from_millis(20)));
        let other = saves.clone();
        let quit = std::thread::spawn(move || other.wait(Duration::from_secs(10)));
        drop(saving);
        assert!(quit.join().unwrap());
    }
}
