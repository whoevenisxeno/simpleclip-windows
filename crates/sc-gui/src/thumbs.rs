use crate::daemon;
use sc_core::ipc::{Request, Response};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const WIDTH: u32 = 480;
const MAX_TEXTURES: usize = 36;
const MAX_IN_FLIGHT: usize = 3;
const MAX_TRIES: u8 = 6;
const NOW_AND_THEN: Duration = Duration::from_secs(300);

enum State {
    Loading,
    Ready(egui::TextureHandle),
    Failed { at: Instant, tries: u8 },
}

/// The picture, or whether it is worth trying again.
type Done = (PathBuf, Result<egui::ColorImage, bool>);

pub struct Thumbs {
    map: HashMap<PathBuf, State>,
    tries: HashMap<PathBuf, u8>,
    tx: crossbeam_channel::Sender<Done>,
    rx: crossbeam_channel::Receiver<Done>,
    in_flight: usize,
    pub ctx: egui::Context,
    /// Nothing is loaded while the window is minimised.
    pub asleep: bool,
    frame: u64,
    used: HashMap<PathBuf, u64>,
}

fn backoff(tries: u8) -> Duration {
    Duration::from_millis((1500u64 << tries.saturating_sub(1).min(4)).min(20_000))
}

impl Thumbs {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Self {
            map: HashMap::new(),
            tries: HashMap::new(),
            tx,
            rx,
            in_flight: 0,
            ctx,
            asleep: false,
            frame: 0,
            used: HashMap::new(),
        }
    }

    pub fn poll(&mut self) {
        self.frame += 1;
        if self.frame & 127 == 0 {
            self.trim_to(MAX_TEXTURES);
        }
        while let Ok((path, img)) = self.rx.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            // Forgotten while it was loading: the picture may be of what it was before.
            if !matches!(self.map.get(&path), Some(State::Loading)) {
                continue;
            }
            let state = match img {
                Ok(img) => {
                    self.tries.remove(&path);
                    State::Ready(self.ctx.load_texture(
                        path.display().to_string(),
                        img,
                        egui::TextureOptions::LINEAR,
                    ))
                }
                Err(again) => {
                    let tries = match again {
                        true => self.tries.get(&path).copied().unwrap_or(0) + 1,
                        false => MAX_TRIES,
                    };
                    self.tries.insert(path.clone(), tries);
                    State::Failed {
                        at: Instant::now(),
                        tries,
                    }
                }
            };
            self.map.insert(path, state);
        }
    }

    pub fn get(&mut self, path: &Path, is_image: bool) -> Option<&egui::TextureHandle> {
        if self.asleep {
            return None;
        }
        self.used.insert(path.to_path_buf(), self.frame);
        let start = match self.map.get(path) {
            None => true,
            Some(State::Loading) | Some(State::Ready(_)) => false,
            Some(State::Failed { at, tries }) => {
                let gave_up = *tries >= MAX_TRIES;
                let wait = if gave_up {
                    NOW_AND_THEN
                } else {
                    backoff(*tries)
                };
                let left = wait.saturating_sub(at.elapsed());
                // One that never worked is not worth waking the window for.
                if !left.is_zero() && !gave_up {
                    self.ctx.request_repaint_after(left);
                }
                left.is_zero()
            }
        };
        // Each one that finishes wakes the window, which then starts the next.
        if start && self.in_flight < MAX_IN_FLIGHT {
            self.in_flight += 1;
            self.map.insert(path.to_path_buf(), State::Loading);
            let (tx, ctx, p) = (self.tx.clone(), self.ctx.clone(), path.to_path_buf());
            std::thread::spawn(move || {
                let img = std::panic::catch_unwind(|| load(&p, is_image)).unwrap_or(None);
                let _ = tx.send((p.clone(), img.ok_or_else(|| p.exists())));
                ctx.request_repaint();
            });
        }
        match self.map.get(path) {
            Some(State::Ready(t)) => Some(t),
            _ => None,
        }
    }

    /// Whether a picture on screen right now is still to come.
    pub fn pending(&self) -> bool {
        self.map
            .iter()
            .filter(|(p, _)| self.used.get(*p) == Some(&self.frame))
            .any(|(_, s)| match s {
                State::Loading => true,
                State::Failed { tries, .. } => *tries < MAX_TRIES,
                State::Ready(_) => false,
            })
    }

    pub fn stats(&self) -> (usize, usize, usize) {
        let mut s = (0, 0, 0);
        for st in self.map.values() {
            match st {
                State::Ready(_) => s.0 += 1,
                State::Failed { tries, .. } if *tries >= MAX_TRIES => s.1 += 1,
                _ => s.2 += 1,
            }
        }
        s
    }

    pub fn gave_up(&self, path: &Path) -> bool {
        matches!(self.map.get(path), Some(State::Failed { tries, .. }) if *tries >= MAX_TRIES)
    }

    pub fn retry_failed(&mut self) {
        let failed: Vec<PathBuf> = self
            .map
            .iter()
            .filter(|(_, s)| matches!(s, State::Failed { .. }))
            .map(|(p, _)| p.clone())
            .collect();
        for p in failed {
            self.map.remove(&p);
            self.tries.remove(&p);
        }
    }

    pub fn trim_to(&mut self, keep: usize) {
        let mut ready: Vec<(u64, PathBuf)> = self
            .map
            .iter()
            .filter(|(_, s)| matches!(s, State::Ready(_)))
            .map(|(p, _)| (self.used.get(p).copied().unwrap_or(0), p.clone()))
            .collect();
        if ready.len() <= keep {
            return;
        }
        ready.sort();
        let drop = ready.len() - keep;
        for (_, p) in ready.into_iter().take(drop) {
            self.map.remove(&p);
            self.used.remove(&p);
        }
    }

    pub fn forget(&mut self, path: &Path) {
        self.map.remove(path);
        self.used.remove(path);
        self.tries.remove(path);
    }
}

fn load(path: &Path, is_image: bool) -> Option<egui::ColorImage> {
    if is_image {
        return read_png(path);
    }
    for attempt in 0..3 {
        if !path.exists() {
            return None;
        }
        if let Ok(Response::Thumbnail { path }) = daemon::request(Request::Thumbnail {
            path: path.to_path_buf(),
            width: WIDTH,
        }) {
            if let Some(img) = read_png(&path) {
                return Some(img);
            }
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(400));
        }
    }
    None
}

fn read_png(path: &Path) -> Option<egui::ColorImage> {
    decode_png(&std::fs::read(path).ok()?, WIDTH as usize)
}

/// Any kind of PNG, made smaller in whole steps while it is wider than `width`.
pub fn decode_png(bytes: &[u8], width: usize) -> Option<egui::ColorImage> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width as usize, info.height as usize);
    let step = (w / width).max(1);
    let (tw, th) = ((w / step).max(1), (h / step).max(1));
    let samples = info.color_type.samples();
    let mut rgba = Vec::with_capacity(tw * th * 4);
    for y in 0..th {
        for x in 0..tw {
            let i = ((y * step) * w + x * step) * samples;
            rgba.extend(match buf[i..i + samples] {
                [g] => [g, g, g, 255],
                [g, a] => [g, g, g, a],
                [r, g, b] => [r, g, b, 255],
                [r, g, b, a] => [r, g, b, a],
                _ => return None,
            });
        }
    }
    Some(egui::ColorImage::from_rgba_unmultiplied([tw, th], &rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_back_off_and_cap() {
        assert!(backoff(1) < backoff(2));
        assert!(backoff(5) <= Duration::from_secs(20));
        assert_eq!(backoff(6), backoff(5));
    }

    fn png_of(kind: png::ColorType, w: u32, h: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut enc = png::Encoder::new(&mut bytes, w, h);
        enc.set_color(kind);
        enc.set_depth(png::BitDepth::Eight);
        if kind == png::ColorType::Indexed {
            enc.set_palette(vec![10u8, 20, 30]);
        }
        let data = vec![0u8; w as usize * h as usize * kind.samples()];
        enc.write_header().unwrap().write_image_data(&data).unwrap();
        bytes
    }

    #[test]
    fn every_kind_of_png_has_a_preview() {
        use png::ColorType::*;
        for kind in [Rgb, Rgba, Grayscale, GrayscaleAlpha, Indexed] {
            let img = decode_png(&png_of(kind, 1000, 10), 480).unwrap();
            assert_eq!(img.size, [500, 5], "{kind:?}");
        }
        assert_eq!(decode_png(&png_of(Rgb, 5000, 1), 480).unwrap().size[1], 1);
    }

    fn settle(t: &mut Thumbs) {
        for _ in 0..200 {
            t.poll();
            if t.in_flight == 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("still loading");
    }

    #[test]
    fn a_file_that_is_gone_is_not_waited_for() {
        let mut t = Thumbs::new(egui::Context::default());
        let gone = Path::new("no-such-clip.mp4");
        t.get(gone, false);
        assert!(t.pending());
        settle(&mut t);
        assert!(t.gave_up(gone) && !t.pending());
        let ctx = t.ctx.clone();
        let mut next = Duration::ZERO;
        for _ in 0..4 {
            let out = ctx.run(Default::default(), |_| {
                t.get(gone, false);
            });
            next = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        assert!(next > Duration::from_secs(60), "{next:?}");
    }

    #[test]
    fn only_pictures_on_screen_are_waited_for() {
        let mut t = Thumbs::new(egui::Context::default());
        let bad = std::env::temp_dir().join(format!("sc-thumb-{}.png", std::process::id()));
        std::fs::write(&bad, b"not a picture").unwrap();
        t.get(&bad, true);
        settle(&mut t);
        t.get(&bad, true);
        assert!(t.pending());
        t.poll();
        assert!(!t.pending());
        std::fs::remove_file(bad).unwrap();
    }

    #[test]
    fn a_picture_forgotten_while_loading_stays_forgotten() {
        let mut t = Thumbs::new(egui::Context::default());
        let shot = std::env::temp_dir().join(format!("sc-forget-{}.png", std::process::id()));
        std::fs::write(&shot, png_of(png::ColorType::Rgb, 4, 4)).unwrap();
        t.get(&shot, true);
        t.forget(&shot);
        settle(&mut t);
        assert_eq!(t.stats(), (0, 0, 0));
        t.get(&shot, true);
        settle(&mut t);
        assert_eq!(t.stats(), (1, 0, 0));
        std::fs::remove_file(shot).unwrap();
    }
}
