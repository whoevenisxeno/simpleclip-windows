//! Copied from SimpleClip (crates/sc-gui/src/player.rs): its playback engine,
//! so watching here behaves like watching there. It is given an address on
//! this PC instead of a file when the clip is in a vault.
#![allow(dead_code)]

use crate::look::theme::pal_ui;
use crate::look::widgets;
use crossbeam_channel::{Receiver, TryRecvError};
use egui::{pos2, vec2, Rect, Rounding, Sense, Ui};
use rodio::{OutputStream, OutputStreamHandle, Sink, Source};
use sc_ffmpeg::{MediaInfo, Stretcher, VideoFrame, AUDIO_RATE};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_WIDTH: u32 = 960;
/// From handing a sample to Windows until it is heard: two 10 ms buffers of
/// ours and about as much inside Windows.
const AUDIO_LAG: f64 = 0.04;
/// No sample asked for in this long means the sound device is gone.
const DEVICE_GONE: Duration = Duration::from_millis(700);

#[derive(Clone, Copy, Default, PartialEq)]
pub struct View {
    pub turn: u16,
    pub flip_h: bool,
    pub flip_v: bool,
    pub dim: f32,
}

fn audio_plan(secs: f64, shift: f64) -> (f64, usize) {
    let from = secs - shift;
    if from >= 0.0 {
        (from, 0)
    } else {
        (0.0, (-from * AUDIO_RATE as f64) as usize * 2)
    }
}

/// cpal keeps one COM object for the whole run, but COM unloads the code behind
/// it when the thread that made it ends. The next use then crashed.
fn keep_com() {
    static KEEP: std::sync::Once = std::sync::Once::new();
    KEEP.call_once(|| {
        let _ = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() };
    });
}

struct Track {
    rx: Receiver<Vec<f32>>,
    buf: Vec<f32>,
    i: usize,
    ended: bool,
}

impl Track {
    /// False while its next sample is still being loaded.
    fn ready(&mut self) -> bool {
        while !self.ended && self.i >= self.buf.len() {
            match self.rx.try_recv() {
                Ok(chunk) => {
                    self.buf = chunk;
                    self.i = 0;
                }
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => self.ended = true,
            }
        }
        true
    }
}

/// The speed the preview's sound is playing at, shared with the audio thread.
#[derive(Clone)]
struct Speed(Arc<AtomicU64>);

impl Speed {
    fn new(rate: f64) -> Self {
        Self(Arc::new(AtomicU64::new(rate.to_bits())))
    }
    fn set(&self, rate: f64) {
        self.0.store(rate.to_bits(), Ordering::Relaxed);
    }
    fn get(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// What the player and the audio thread tell each other.
#[derive(Clone, Default)]
struct Link {
    /// Set once there is a picture, so both start together.
    go: Arc<AtomicBool>,
    /// Samples of the file played. Silence while loading is not counted, or
    /// the sound would stay behind the picture by that much.
    played: Arc<AtomicU64>,
    /// Samples the sound device asked for, silence included.
    pulled: Arc<AtomicU64>,
    done: Arc<AtomicBool>,
}

enum Next {
    Frame([f32; 2]),
    Loading,
    End,
}

struct Mix {
    /// Silence, in samples, still to go in front of the sound.
    lead: usize,
    tracks: Vec<Track>,
    speed: Speed,
    stretch: Stretcher,
    out: Vec<f32>,
    at: usize,
    /// Samples of the file that each sample in `out` stands for.
    step: f64,
    owed: f64,
    ended: bool,
    /// Frames of silence added behind the end.
    padding: f64,
    link: Link,
}

impl Mix {
    fn new(lead: usize, tracks: Vec<Track>, speed: Speed, link: Link) -> Self {
        Self {
            lead,
            tracks,
            speed,
            stretch: Stretcher::default(),
            out: Vec::new(),
            at: 0,
            step: 1.0,
            owed: 0.0,
            ended: false,
            padding: 0.0,
            link,
        }
    }

    /// The next left and right sample of the file, every track added together.
    fn source(&mut self) -> Next {
        if self.lead > 0 {
            self.lead = self.lead.saturating_sub(2);
            return Next::Frame([0.0; 2]);
        }
        // All of them or none, or the tracks would drift apart.
        if !self.tracks.iter_mut().all(Track::ready) {
            return Next::Loading;
        }
        if self.tracks.iter().all(|t| t.ended) {
            return Next::End;
        }
        let mut sum = [0.0f32; 2];
        for t in self.tracks.iter_mut().filter(|t| !t.ended) {
            for (n, s) in sum.iter_mut().enumerate() {
                *s += t.buf.get(t.i + n).copied().unwrap_or(0.0);
            }
            t.i += 2;
        }
        Next::Frame(sum.map(|s| s.clamp(-1.0, 1.0)))
    }

    /// Makes the next piece of output, keeping the pitch whatever the speed.
    fn refill(&mut self) -> bool {
        let speed = self.speed.get();
        loop {
            if self.ended && self.stretch.left() - self.padding < 0.5 {
                return false;
            }
            if let Some((mut piece, frames)) = self.stretch.pull(speed) {
                if self.ended {
                    // Only as much as the real sound covers, not the padding.
                    let real = (self.stretch.left() - self.padding + frames).max(0.0);
                    if real < frames {
                        piece.truncate((real / speed).round() as usize * 2);
                    }
                }
                if piece.is_empty() {
                    return false;
                }
                self.out = piece;
                self.at = 0;
                self.step = speed;
                return true;
            }
            let mut more = Vec::with_capacity(self.stretch.wanted() * 2);
            let mut loading = !self.link.go.load(Ordering::Relaxed);
            while !loading && !self.ended && more.len() < self.stretch.wanted() * 2 {
                match self.source() {
                    Next::Frame(both) => more.extend(both),
                    Next::Loading => loading = true,
                    Next::End => self.ended = true,
                }
            }
            self.stretch.push(&more);
            if loading {
                // A moment of silence that stands for nothing in the file.
                self.out = vec![0.0; 64];
                self.at = 0;
                self.step = 0.0;
                return true;
            }
            if self.ended {
                self.pad();
            }
        }
    }

    /// Silence behind the end, so the last of the sound can be worked through.
    fn pad(&mut self) {
        let short = self.stretch.wanted() * 2;
        if short > 0 {
            let before = self.stretch.left();
            self.stretch.push(&vec![0.0; short]);
            self.padding += self.stretch.left() - before;
        }
    }
}

impl Iterator for Mix {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.at >= self.out.len() && !self.refill() {
            self.link.done.store(true, Ordering::Relaxed);
            return None;
        }
        let v = self.out[self.at];
        self.at += 1;
        self.owed += self.step;
        let whole = self.owed.floor();
        self.owed -= whole;
        self.link.played.fetch_add(whole as u64, Ordering::Relaxed);
        self.link.pulled.fetch_add(1, Ordering::Relaxed);
        Some(v.clamp(-1.0, 1.0))
    }
}

impl Source for Mix {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        2
    }
    fn sample_rate(&self) -> u32 {
        AUDIO_RATE
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

struct Run {
    stop: Arc<AtomicBool>,
    video: Receiver<VideoFrame>,
    sink: Option<Sink>,
    speed: Speed,
    link: Link,
    from: f64,
    shown: u32,
    last_pulled: u64,
    last_change: Instant,
    /// The sound device went away and the picture went on without it.
    alone: bool,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(s) = self.sink.take() {
            s.stop();
        }
    }
}

pub struct Player {
    path: PathBuf,
    info: Result<MediaInfo, String>,
    failed: Option<String>,
    pos: f64,
    playing: bool,
    gain: f32,
    run: Option<Run>,
    pending: Option<VideoFrame>,
    tex: Option<egui::TextureHandle>,
    last_tick: Instant,
    want_still: bool,
    out: Option<(OutputStream, OutputStreamHandle)>,
    segments: Vec<(f64, f64, f64)>,
    rate: f64,
    audio_shift: f64,
    want_shift: f64,
    shift_since: Option<Instant>,
}

impl Player {
    pub fn open_paused(path: &Path, at: f64) -> Self {
        let info = sc_ffmpeg::media_info(path).map_err(|e| e.to_string());
        Self::with_info(path, info, at)
    }

    pub fn set_segments(&mut self, segments: Vec<(f64, f64, f64)>) {
        self.segments = segments;
    }

    pub fn rate(&self) -> f64 {
        self.rate
    }

    pub fn set_audio_shift(&mut self, secs: f64) {
        if (secs - self.want_shift).abs() > 1e-6 {
            self.want_shift = secs;
            self.shift_since = Some(Instant::now());
        }
    }

    fn apply_shift(&mut self, ctx: &egui::Context) {
        let Some(since) = self.shift_since else {
            return;
        };
        if since.elapsed() < Duration::from_millis(140) {
            ctx.request_repaint_after(Duration::from_millis(40));
            return;
        }
        self.shift_since = None;
        if (self.want_shift - self.audio_shift).abs() > 1e-6 {
            self.audio_shift = self.want_shift;
            let play = self.playing;
            self.start_at(self.pos, play);
        }
    }

    fn speed_at(&self, t: f64) -> f64 {
        self.segments
            .iter()
            .find(|s| t >= s.0 && t < s.1 - 0.02)
            .map(|s| s.2)
            .unwrap_or(1.0)
    }

    fn set_rate(&mut self, rate: f64) {
        self.rate = rate;
        if let Some(r) = &self.run {
            r.speed.set(rate);
        }
    }

    pub fn set_gain(&mut self, gain: f32) {
        self.gain = gain.clamp(0.0, 2.0);
        if let Some(s) = self.run.as_ref().and_then(|r| r.sink.as_ref()) {
            s.set_volume(self.gain);
        }
    }

    /// `info` is read beforehand on another thread, because over a network it
    /// takes a moment.
    pub fn with_info(path: &Path, info: Result<MediaInfo, String>, at: f64) -> Self {
        let mut p = Self {
            path: path.to_path_buf(),
            info,
            failed: None,
            pos: 0.0,
            playing: false,
            gain: 1.0,
            run: None,
            pending: None,
            tex: None,
            last_tick: Instant::now(),
            want_still: false,
            out: None,
            segments: Vec::new(),
            rate: 1.0,
            audio_shift: 0.0,
            want_shift: 0.0,
            shift_since: None,
        };
        if p.info.is_ok() {
            p.start_at(at, false);
        }
        p
    }

    pub fn duration(&self) -> f64 {
        self.info.as_ref().map(|i| i.duration).unwrap_or(0.0)
    }

    pub fn size(&self) -> (u32, u32) {
        self.info
            .as_ref()
            .map(|i| (i.width, i.height))
            .unwrap_or((16, 9))
    }

    pub fn position(&self) -> f64 {
        self.pos
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Played to the end, so playing again starts over.
    pub fn ended(&self) -> bool {
        !self.playing && self.duration() > 0.0 && self.pos >= self.duration()
    }

    pub fn seek(&mut self, secs: f64) {
        let play = self.playing;
        self.start_at(secs, play);
    }

    fn start_at(&mut self, secs: f64, play: bool) {
        self.run = None;
        self.pending = None;
        self.failed = None;
        let secs = secs.clamp(0.0, (self.duration() - 0.05).max(0.0));
        self.pos = secs;
        self.rate = self.speed_at(secs);
        self.playing = play;
        self.want_still = !play;
        self.last_tick = Instant::now();

        let stop = Arc::new(AtomicBool::new(false));
        let video = sc_ffmpeg::spawn_video(&self.path, secs, MAX_WIDTH, stop.clone());
        let link = Link::default();
        let tracks = self.info.as_ref().map(|i| i.audio_streams).unwrap_or(0);
        let (audio_from, lead) = audio_plan(secs, self.audio_shift);
        let mut sink = None;
        let speed = Speed::new(self.rate);
        if tracks > 0 {
            if self.out.is_none() {
                keep_com();
                self.out = OutputStream::try_default().ok();
            }
            if let Some((_, handle)) = &self.out {
                if let Ok(s) = Sink::try_new(handle) {
                    if !play {
                        s.pause();
                    }
                    s.set_volume(self.gain);
                    let tracks = (0..tracks)
                        .map(|n| Track {
                            rx: sc_ffmpeg::spawn_audio(&self.path, audio_from, n, stop.clone()),
                            buf: Vec::new(),
                            i: 0,
                            ended: false,
                        })
                        .collect();
                    s.append(Mix::new(lead, tracks, speed.clone(), link.clone()));
                    sink = Some(s);
                }
            }
        }
        if sink.is_none() {
            link.done.store(true, Ordering::Relaxed);
        }
        self.run = Some(Run {
            stop,
            video,
            sink,
            speed,
            link,
            from: secs,
            shown: 0,
            last_pulled: 0,
            last_change: Instant::now(),
            alone: false,
        });
    }

    pub fn pause(&mut self) {
        self.playing = false;
        if let Some(s) = self.run.as_ref().and_then(|r| r.sink.as_ref()) {
            s.pause();
        }
    }

    fn resume(&mut self) {
        if self.run.is_none() || self.failed.is_some() || self.ended() {
            let from = if self.ended() { 0.0 } else { self.pos };
            self.start_at(from, true);
            return;
        }
        self.playing = true;
        self.want_still = false;
        self.last_tick = Instant::now();
        if let Some(r) = self.run.as_mut() {
            r.last_change = Instant::now();
            if let Some(s) = r.sink.as_ref() {
                s.play();
            }
        }
    }

    pub fn toggle(&mut self) {
        if self.playing {
            self.pause();
        } else {
            self.resume();
        }
    }

    fn tick(&mut self, ctx: &egui::Context) {
        self.apply_shift(ctx);
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64().min(0.25);
        self.last_tick = now;
        let looping = !self.segments.is_empty();
        if self.playing && looping {
            let inside = self
                .segments
                .iter()
                .any(|s| self.pos >= s.0 && self.pos < s.1 - 0.02);
            if !inside {
                let to = self
                    .segments
                    .iter()
                    .map(|s| s.0)
                    .find(|s| *s > self.pos)
                    .unwrap_or(self.segments[0].0);
                self.start_at(to, true);
            }
        }
        let want = self.speed_at(self.pos);
        if (want - self.rate).abs() > 1e-6 {
            self.set_rate(want);
        }
        let Some(run) = self.run.as_mut() else {
            return;
        };

        if self.playing && run.link.go.load(Ordering::Relaxed) {
            let pulled = run.link.pulled.load(Ordering::Relaxed);
            if pulled != run.last_pulled {
                run.last_pulled = pulled;
                run.last_change = now;
            }
            let gone = now.duration_since(run.last_change) > DEVICE_GONE;
            if gone || run.link.done.load(Ordering::Relaxed) {
                run.alone |= gone;
                self.pos += dt * self.rate;
            } else {
                let played = run.link.played.load(Ordering::Relaxed);
                let heard = run.from + played as f64 / (2.0 * AUDIO_RATE as f64) - AUDIO_LAG;
                if run.alone {
                    // The device is back, with the sound where it left off.
                    self.start_at(self.pos, true);
                    return ctx.request_repaint();
                }
                self.pos = self.pos.max(heard);
            }
        }

        let mut show: Option<VideoFrame> = None;
        let mut closed = false;
        loop {
            let next = match self.pending.take() {
                Some(f) => f,
                None => match run.video.try_recv() {
                    Ok(f) => f,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        closed = true;
                        break;
                    }
                },
            };
            if self.want_still || next.pts <= self.pos + 0.004 {
                self.want_still = false;
                show = Some(next);
            } else {
                self.pending = Some(next);
                break;
            }
        }
        if let Some(f) = show {
            run.shown += 1;
            let img = egui::ColorImage::from_rgba_unmultiplied(
                [f.width as usize, f.height as usize],
                &f.rgba,
            );
            match &mut self.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => {
                    self.tex = Some(ctx.load_texture("player", img, egui::TextureOptions::LINEAR))
                }
            }
        }
        if (run.shown > 0 || closed || self.pending.is_some())
            && !run.link.go.swap(true, Ordering::Relaxed)
        {
            run.last_change = now;
        }
        if closed && self.pending.is_none() {
            if run.shown == 0 {
                self.failed = Some("this clip could not be decoded".into());
                self.pause();
            } else if self.playing
                && !looping
                && (run.link.done.load(Ordering::Relaxed) || self.pos >= self.duration())
            {
                // The last picture stays until the sound is over too.
                self.pos = self.duration();
                self.pause();
            }
        }
        if self.playing || self.want_still {
            ctx.request_repaint();
        }
    }

    pub fn frame(
        &mut self,
        ui: &mut Ui,
        view: View,
        tallest: f32,
    ) -> Option<(Rect, egui::Response)> {
        let p = pal_ui(ui);
        if let Err(e) = &self.info {
            widgets::notice(ui, p.red, &format!("Couldn’t open this clip: {e}"));
            return None;
        }
        self.tick(ui.ctx());

        let (iw, ih) = self.size();
        let (iw, ih) = if view.turn % 180 == 90 {
            (ih as f32, iw as f32)
        } else {
            (iw.max(1) as f32, ih.max(1) as f32)
        };
        let avail = ui.available_width();
        let w = avail.min(tallest * iw / ih);
        let size = vec2(w, (w * ih / iw).round());
        let pad = ((avail - w) / 2.0).max(0.0);
        let mut out = None;
        ui.horizontal(|ui| {
            ui.add_space(pad);
            let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
            self.paint(ui, rect, view);
            out = Some((rect, resp));
        });
        out
    }

    fn paint(&self, ui: &Ui, rect: Rect, view: View) {
        let p = pal_ui(ui);
        ui.painter()
            .rect_filled(rect, Rounding::same(10.0), egui::Color32::BLACK);
        let Some(tex) = &self.tex else {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                self.failed.as_deref().unwrap_or("Loading\u{2026}"),
                egui::FontId::new(12.0, egui::FontFamily::Proportional),
                p.text_3,
            );
            return;
        };
        let swapped = view.turn % 180 == 90;
        let upright = if swapped {
            Rect::from_center_size(rect.center(), vec2(rect.height(), rect.width()))
        } else {
            rect
        };
        let (u0, u1) = if view.flip_h { (1.0, 0.0) } else { (0.0, 1.0) };
        let (v0, v1) = if view.flip_v { (1.0, 0.0) } else { (0.0, 1.0) };
        let mut img = egui::Image::new(egui::load::SizedTexture::new(tex.id(), upright.size()))
            .fit_to_exact_size(upright.size())
            .uv(Rect::from_min_max(pos2(u0, v0), pos2(u1, v1)));
        if view.turn == 0 {
            img = img.rounding(Rounding::same(10.0));
        } else {
            img = img.rotate((view.turn as f32).to_radians(), vec2(0.5, 0.5));
        }
        img.paint_at(ui, upright);
        if view.dim > 0.004 {
            ui.painter().rect_filled(
                rect,
                Rounding::same(10.0),
                egui::Color32::from_black_alpha((view.dim.clamp(0.0, 1.0) * 255.0).round() as u8),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a PC with no sound device nothing else keeps COM going in between.
    #[test]
    fn the_sound_device_outlives_the_thread_that_first_asked_for_it() {
        use rodio::cpal::traits::HostTrait;
        for _ in 0..2 {
            std::thread::spawn(|| {
                keep_com();
                let _ = rodio::cpal::default_host().default_output_device();
            })
            .join()
            .unwrap();
        }
    }
}
