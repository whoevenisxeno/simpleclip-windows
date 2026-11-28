//! One compression running on its own thread. It can start before its turn to
//! upload, and is stopped if it is no longer wanted.

use crate::data::Quality;
use crate::shrink;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

type Made = Result<Option<shrink::Copy>, String>;

pub struct Squeeze {
    /// How far along, in thousandths.
    part: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    made: Receiver<Made>,
}

impl Squeeze {
    pub fn start(file: PathBuf, (quality, fps): (Quality, Option<u32>)) -> Self {
        let part = Arc::new(AtomicU32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (send, made) = mpsc::channel();
        let (progress, stopped) = (part.clone(), stop.clone());
        std::thread::spawn(move || {
            let result = shrink::shrink(&file, quality, fps, &mut |done| {
                progress.store((done * 1000.0) as u32, Ordering::Relaxed);
                !stopped.load(Ordering::Relaxed)
            });
            // If nobody is waiting, the copy is dropped, which deletes it.
            let _ = send.send(result);
        });
        Self { part, stop, made }
    }

    /// Waits for it, passing on progress, until done or `cancel` is set.
    pub fn wait(self, cancel: &AtomicBool, step: &mut dyn FnMut(u32)) -> Made {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            step(self.part.load(Ordering::Relaxed));
            match self.made.recv_timeout(Duration::from_millis(150)) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("the compressor stopped unexpectedly".into())
                }
            }
        }
    }
}

impl Drop for Squeeze {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
