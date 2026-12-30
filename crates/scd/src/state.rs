use sc_core::capture::CaptureState;
use sc_core::config::Config;
use sc_core::encode::EncoderKind;
use sc_core::ipc::StatusReport;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

#[derive(Clone)]
pub struct Daemon {
    pub config: Arc<RwLock<Config>>,
    state: Arc<Mutex<CaptureState>>,
    pipeline: Arc<Mutex<Option<crate::pipeline::Pipeline>>>,
    waiting: Arc<AtomicBool>,
}

impl Daemon {
    pub fn new(config: Config) -> Self {
        // Resting from the start, until a game is seen.
        let waiting = Arc::new(AtomicBool::new(config.general.games_only));
        Self {
            waiting,
            config: Arc::new(RwLock::new(config)),
            state: Arc::new(Mutex::new(CaptureState::Stopped)),
            pipeline: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_config(&self, config: Config) {
        crate::popup::configure(&config.general);
        *self.config.write().unwrap() = config;
    }

    pub fn apply_config(&self, new: Config) {
        let needs_restart = {
            let old = self.config.read().unwrap();
            old.capture != new.capture
                || !old.audio.same_capture_as(&new.audio)
                || old.buffer != new.buffer
                || old.encode != new.encode
        };
        crate::win::set_autostart(new.general.autostart);
        if let Some(p) = self.pipeline.lock().unwrap().as_ref() {
            p.set_volumes(new.audio.desktop_volume, new.audio.mic_volume);
            p.set_sync_offset_ms(new.audio.sync_offset_ms);
        }
        self.set_config(new);
        if needs_restart && self.pipeline.lock().unwrap().is_some() {
            tracing::info!("capture settings changed; restarting pipeline");
            let d = self.clone();
            std::thread::spawn(move || {
                d.stop_capture();
                d.start_capture();
            });
        }
    }
}

impl Daemon {
    pub fn start_capture(&self) -> bool {
        let cfg = self.config.read().unwrap().clone();
        match crate::pipeline::Pipeline::start(&cfg) {
            Ok(p) => {
                p.set_idle(self.waiting());
                *self.pipeline.lock().unwrap() = Some(p);
                self.set_state(CaptureState::Active);
                tracing::info!("capture pipeline started");
                true
            }
            Err(e) => {
                tracing::error!(error = format!("{e:#}"), "capture failed to start");
                false
            }
        }
    }

    pub fn stop_capture(&self) {
        *self.pipeline.lock().unwrap() = None;
        self.set_state(CaptureState::Stopped);
    }

    pub fn save_clip(&self, last_secs: Option<u32>) -> Result<(PathBuf, f64), String> {
        if self.capture_state() == CaptureState::Paused {
            return Err("buffering is paused".into());
        }
        let guard = self.pipeline.lock().unwrap();
        let p = guard.as_ref().ok_or("capture is not running")?;
        let cfg = self.config.read().unwrap();
        let secs = last_secs.unwrap_or(cfg.buffer.replay_duration_secs);
        let app = crate::naming::foreground_app();
        let path = crate::naming::clip_path(&cfg, app.as_deref());
        let started = std::time::Instant::now();
        let ended = std::time::SystemTime::now();
        let dur = p.save(secs, &path).map_err(|e| {
            if self.waiting() {
                "nothing is recorded yet: SimpleClip is waiting for a game".to_string()
            } else {
                format!("{e:#}")
            }
        })?;
        note_save(&path, ended, dur);
        crate::notify::clip_saved(
            &crate::notify::SavedClip {
                path: &path,
                secs: dur,
                app: app.as_deref(),
                encoder: p.encoder,
                width: p.width,
                height: p.height,
                fps: cfg.capture.target_fps,
                took: started.elapsed(),
            },
            &cfg,
        );
        Ok((path, dur))
    }

    pub fn screenshot(&self) -> Result<PathBuf, String> {
        let guard = self.pipeline.lock().unwrap();
        let p = guard.as_ref().ok_or("capture is not running")?;
        let cfg = self.config.read().unwrap();
        let app = crate::naming::foreground_app();
        let path = crate::naming::screenshot_path(&cfg, app.as_deref());
        p.screenshot(&path).map_err(|e| format!("{e:#}"))?;
        crate::notify::screenshot_saved(&path, p.width, p.height, &cfg);
        Ok(path)
    }

    pub fn grab_region(&self, region: [f32; 4]) -> Result<(u32, u32, Vec<u8>, Vec<u8>), String> {
        let guard = self.pipeline.lock().unwrap();
        let p = guard.as_ref().ok_or("capture is not running")?;
        p.grab(region).map_err(|e| format!("{e:#}"))
    }

    pub fn set_paused(&self, paused: bool) {
        let applied = match self.pipeline.lock().unwrap().as_ref() {
            Some(p) => {
                p.set_paused(paused);
                true
            }
            None => false,
        };
        if applied {
            self.set_state(if paused {
                CaptureState::Paused
            } else {
                CaptureState::Active
            });
            if paused {
                crate::notify::buffering_paused(&self.config.read().unwrap());
            }
        }
    }

    pub fn waiting(&self) -> bool {
        self.waiting.load(Ordering::Relaxed)
    }

    pub fn set_waiting(&self, waiting: bool, game: Option<&str>) {
        if self.waiting.swap(waiting, Ordering::Relaxed) == waiting {
            return;
        }
        match game {
            Some(game) => tracing::info!(game, "a game is open; recording"),
            None if waiting => tracing::info!("no game is open; resting"),
            None => tracing::info!("recording all the time again"),
        }
        if let Some(p) = self.pipeline.lock().unwrap().as_ref() {
            p.set_idle(waiting);
        }
    }

    pub fn capture_state(&self) -> CaptureState {
        *self.state.lock().unwrap()
    }
}

impl Daemon {
    pub fn status_report(&self) -> StatusReport {
        let cfg = self.config.read().unwrap();
        let (fill, encoder, monitor) = self.capture_info();
        StatusReport {
            state: self.capture_state(),
            recording: false,
            buffer_secs: cfg.buffer.replay_duration_secs,
            buffer_fill: fill,
            monitor,
            encoder,
            drift_ms: 0.0,
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
            waiting: self.waiting(),
        }
    }

    fn capture_info(
        &self,
    ) -> (
        f32,
        Option<EncoderKind>,
        Option<sc_core::capture::MonitorInfo>,
    ) {
        if let Some(p) = self.pipeline.lock().unwrap().as_ref() {
            let mon = sc_core::capture::MonitorInfo {
                id: "captured".into(),
                name: "captured display".into(),
                width: p.width,
                height: p.height,
                refresh_mhz: 0,
                primary: true,
                x: 0,
                y: 0,
            };
            return (p.buffer_fill(), Some(p.encoder), Some(mon));
        }
        (0.0, None, None)
    }

    pub fn set_state(&self, state: CaptureState) {
        *self.state.lock().unwrap() = state;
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
