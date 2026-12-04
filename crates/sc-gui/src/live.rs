//! The live picture of the recorded screen on Home.
//!
//! Grabbing the screen takes a few milliseconds, so it happens on its own
//! thread, and only while something is asking for pictures.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use sc_core::capture::MonitorInfo;

/// Between pictures while the window is in use, and while it only sits open.
const FAST: Duration = Duration::from_millis(33);
const SLOW: Duration = Duration::from_millis(100);
/// How long the thread carries on after the last request.
const LINGER: Duration = Duration::from_millis(600);

/// The screen the recorder is set to: the chosen one, or else the main one.
pub fn recorded<'a>(monitors: &'a [MonitorInfo], chosen: &str) -> Option<&'a MonitorInfo> {
    monitors
        .iter()
        .find(|m| m.id == chosen.trim())
        .or_else(|| monitors.iter().find(|m| m.primary))
}

#[derive(Clone, Copy, PartialEq)]
struct Want {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    out_w: i32,
    every: Duration,
}

#[derive(Default)]
struct Shared {
    want: Option<Want>,
    asked: Option<Instant>,
    running: bool,
    fresh: Option<egui::ColorImage>,
}

fn shared() -> &'static Mutex<Shared> {
    static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();
    SHARED.get_or_init(Default::default)
}

fn run(ctx: egui::Context) {
    loop {
        let started = Instant::now();
        let want = {
            let Ok(mut s) = shared().lock() else { return };
            match (s.want, s.asked) {
                (Some(w), Some(at)) if at.elapsed() < LINGER => w,
                _ => {
                    s.running = false;
                    return;
                }
            }
        };
        let img = crate::screenshot::capture_region(want.x, want.y, want.w, want.h, want.out_w);
        if let (Some(img), Ok(mut s)) = (img, shared().lock()) {
            s.fresh = Some(img);
            ctx.request_repaint();
        }
        std::thread::sleep(want.every.saturating_sub(started.elapsed()));
    }
}

/// The latest picture of `m`, about `out_w` pixels wide. Keep calling this for
/// as long as the picture is on screen.
pub fn picture(ctx: &egui::Context, m: &MonitorInfo, out_w: i32) -> Option<egui::TextureHandle> {
    let focused = ctx.input(|i| i.viewport().focused) != Some(false);
    let want = Want {
        x: m.x,
        y: m.y,
        w: m.width as i32,
        h: m.height as i32,
        out_w,
        every: if focused { FAST } else { SLOW },
    };
    let id = egui::Id::new(("sc-live", m.x, m.y, m.width, m.height));
    let fresh = {
        let mut s = shared().lock().ok()?;
        // A picture of the screen asked for before is no use for this one.
        if s.want.is_some_and(|w| (w.x, w.y) != (want.x, want.y)) {
            s.fresh = None;
        }
        s.want = Some(want);
        s.asked = Some(Instant::now());
        if !s.running {
            s.running = true;
            let ctx = ctx.clone();
            std::thread::spawn(move || run(ctx));
        }
        s.fresh.take()
    };
    let old = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id));
    let tex = match (old, fresh) {
        (Some(mut tex), Some(img)) => {
            tex.set(img, egui::TextureOptions::LINEAR);
            Some(tex)
        }
        (None, Some(img)) => {
            let tex = ctx.load_texture("sc-live", img, egui::TextureOptions::LINEAR);
            ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
            Some(tex)
        }
        (old, None) => old,
    };
    // Covers a first picture that is slow to arrive.
    ctx.request_repaint_after(LINGER / 2);
    tex
}

/// The last picture taken of `m`, without asking for a new one.
pub fn last(ctx: &egui::Context, m: &MonitorInfo) -> Option<egui::TextureHandle> {
    let id = egui::Id::new(("sc-live", m.x, m.y, m.width, m.height));
    ctx.data(|d| d.get_temp::<egui::TextureHandle>(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(id: &str, primary: bool, x: i32) -> MonitorInfo {
        MonitorInfo {
            id: id.into(),
            name: id.into(),
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
            primary,
            x,
            y: 0,
        }
    }

    #[test]
    fn the_chosen_screen_is_shown_and_otherwise_the_main_one() {
        let all = [monitor("1", false, -1920), monitor("2", true, 0)];
        assert_eq!(recorded(&all, "1").unwrap().id, "1");
        assert_eq!(recorded(&all, "").unwrap().id, "2");
        assert_eq!(recorded(&all, "9").unwrap().id, "2");
        assert!(recorded(&[], "1").is_none());
    }

    /// Needs a real desktop; prints the rate with `--nocapture`.
    #[test]
    #[ignore]
    fn pictures_keep_coming() {
        let ctx = egui::Context::default();
        let m = monitor("1", true, 0);
        let started = Instant::now();
        let mut got = 0;
        while started.elapsed() < Duration::from_secs(2) {
            let _ = picture(&ctx, &m, 400);
            std::thread::sleep(Duration::from_millis(5));
            if shared().lock().unwrap().fresh.is_some() {
                got += 1;
                let _ = picture(&ctx, &m, 400);
            }
        }
        println!("{got} pictures in 2 s");
        assert!(got >= 10, "{got}");
    }
}
