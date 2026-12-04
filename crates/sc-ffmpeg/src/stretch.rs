const WINDOW: usize = 1920;
const HOP: usize = WINDOW / 2;
const SEARCH: isize = 480;
const DECIMATE: usize = 4;

fn hann() -> Vec<f32> {
    (0..WINDOW)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / WINDOW as f32).cos())
        .collect()
}

fn sample(input: &[f32], frame: isize, ch: usize) -> f32 {
    if frame < 0 {
        return 0.0;
    }
    input.get(frame as usize * 2 + ch).copied().unwrap_or(0.0)
}

fn resample(input: &[f32], speed: f64) -> Vec<f32> {
    let frames = input.len() / 2;
    let out_frames = (frames as f64 / speed).floor() as usize;
    let mut out = Vec::with_capacity(out_frames * 2);
    for i in 0..out_frames {
        let pos = i as f64 * speed;
        let a = pos.floor() as isize;
        let f = (pos - a as f64) as f32;
        for ch in 0..2 {
            let x0 = sample(input, a, ch);
            let x1 = sample(input, a + 1, ch);
            out.push(x0 + (x1 - x0) * f);
        }
    }
    out
}

fn best_start(dec: &[f32], target: isize, nominal: isize, limit: isize) -> isize {
    let span = WINDOW / DECIMATE;
    let at = |i: isize| -> f32 {
        if i < 0 {
            0.0
        } else {
            dec.get(i as usize).copied().unwrap_or(0.0)
        }
    };
    let t0 = target / DECIMATE as isize;
    let mut best = nominal;
    let mut best_score = f32::MIN;
    let mut d = -SEARCH;
    while d <= SEARCH {
        let c = nominal + d;
        if c >= 0 && c <= limit {
            let c0 = c / DECIMATE as isize;
            let (mut dot, mut energy) = (0.0f32, 1e-6f32);
            for j in 0..span as isize {
                let v = at(c0 + j);
                dot += at(t0 + j) * v;
                energy += v * v;
            }
            let score = dot / energy.sqrt();
            if score > best_score {
                best_score = score;
                best = c;
            }
        }
        d += DECIMATE as isize;
    }
    best
}

pub fn stretch(input: &[f32], speed: f64) -> Vec<f32> {
    let frames = input.len() / 2;
    if (speed - 1.0).abs() < 1e-3 || frames == 0 {
        return input.to_vec();
    }
    if frames < WINDOW * 3 {
        return resample(input, speed);
    }
    let dec: Vec<f32> = (0..frames / DECIMATE)
        .map(|j| {
            let i = j * DECIMATE;
            (input[i * 2] + input[i * 2 + 1]) * 0.5
        })
        .collect();
    let win = hann();
    let out_frames = (frames as f64 / speed).ceil() as usize;
    let chunks = out_frames.div_ceil(HOP) + 1;
    let mut out = vec![0.0f32; (chunks * HOP + WINDOW) * 2];
    let limit = frames as isize - WINDOW as isize;
    let advance = HOP as f64 * speed;
    let mut prev: isize = 0;
    for k in 0..chunks {
        let nominal = ((k as f64 * advance).round() as isize).clamp(0, limit.max(0));
        let start = if k == 0 {
            nominal
        } else {
            best_start(&dec, prev + HOP as isize, nominal, limit)
        };
        prev = start;
        let base = k * HOP;
        for i in 0..WINDOW {
            let w = win[i];
            let src = start + i as isize;
            out[(base + i) * 2] += sample(input, src, 0) * w;
            out[(base + i) * 2 + 1] += sample(input, src, 1) * w;
        }
    }
    out.truncate(out_frames * 2);
    out
}

/// [`stretch`] for sound that is still arriving, such as a preview whose speed
/// can change while it plays. At normal speed it hands back what it was given.
#[derive(Default)]
pub struct Stretcher {
    input: Vec<f32>,
    dec: Vec<f32>,
    /// Where the next piece should nominally start, in frames of `input`.
    nominal: f64,
    prev: isize,
    /// The fading end of the last piece, still to be added to the next.
    tail: Vec<f32>,
}

impl Stretcher {
    /// Frames of `input` needed before [`Stretcher::pull`] can give anything.
    pub fn wanted(&self) -> usize {
        let nominal = self.nominal.round() as isize + SEARCH;
        let follow = self.prev + HOP as isize;
        let need = nominal.max(follow).max(0) as usize + WINDOW;
        need.saturating_sub(self.input.len() / 2)
    }

    /// Takes interleaved stereo samples.
    pub fn push(&mut self, samples: &[f32]) {
        self.input.extend_from_slice(samples);
        for j in self.dec.len()..self.input.len() / 2 / DECIMATE {
            let i = j * DECIMATE;
            self.dec
                .push((self.input[i * 2] + self.input[i * 2 + 1]) * 0.5);
        }
    }

    /// The next short piece of sound at `speed`, and how many frames of input
    /// it stands for. `None` until enough has been pushed.
    pub fn pull(&mut self, speed: f64) -> Option<(Vec<f32>, f64)> {
        if self.wanted() > 0 {
            return None;
        }
        let win = hann();
        let nominal = self.nominal.round() as isize;
        let first = self.tail.is_empty();
        let start = if first {
            nominal
        } else {
            let limit = (self.input.len() / 2 - WINDOW) as isize;
            best_start(&self.dec, self.prev + HOP as isize, nominal, limit)
        };
        let at = |i: usize, ch: usize| sample(&self.input, start + i as isize, ch);
        let mut out = Vec::with_capacity(HOP * 2);
        for (i, w) in win.iter().enumerate().take(HOP) {
            for ch in 0..2 {
                // The very first piece has nothing before it to blend with.
                let before = if first {
                    at(i, ch) * (1.0 - w)
                } else {
                    self.tail[i * 2 + ch]
                };
                out.push(before + at(i, ch) * w);
            }
        }
        let mut tail = Vec::with_capacity(HOP * 2);
        for (i, w) in win.iter().enumerate().skip(HOP) {
            tail.extend([at(i, 0) * w, at(i, 1) * w]);
        }
        self.tail = tail;
        let advance = HOP as f64 * speed;
        self.prev = start;
        self.nominal += advance;
        self.forget();
        Some((out, advance))
    }

    /// Drops input that no later piece can reach.
    fn forget(&mut self) {
        let behind = (self.nominal.round() as isize - SEARCH).min(self.prev + HOP as isize);
        let cut = (behind.max(0) as usize).min(self.input.len() / 2) / DECIMATE * DECIMATE;
        self.input.drain(..cut * 2);
        self.dec.drain(..cut / DECIMATE);
        self.nominal -= cut as f64;
        self.prev -= cut as isize;
    }

    /// Frames pushed that have not been given out yet.
    pub fn left(&self) -> f64 {
        (self.input.len() / 2) as f64 - self.nominal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, secs: f32) -> Vec<f32> {
        let n = (48_000.0 * secs) as usize;
        (0..n)
            .flat_map(|i| {
                let v = (2.0 * std::f32::consts::PI * freq * i as f32 / 48_000.0).sin() * 0.5;
                [v, v]
            })
            .collect()
    }

    fn crossings(buf: &[f32]) -> usize {
        buf.as_chunks::<2>()
            .0
            .iter()
            .map(|f| f[0])
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
            .count()
    }

    #[test]
    fn unchanged_speed_returns_the_same_audio() {
        let a = tone(440.0, 0.5);
        assert_eq!(stretch(&a, 1.0), a);
    }

    #[test]
    fn faster_audio_is_shorter_and_slower_audio_is_longer() {
        let a = tone(440.0, 2.0);
        let fast = stretch(&a, 2.0);
        let slow = stretch(&a, 0.5);
        let n = a.len() as f64;
        assert!((fast.len() as f64 - n / 2.0).abs() < 8.0);
        assert!((slow.len() as f64 - n * 2.0).abs() < 8.0);
    }

    #[test]
    fn the_pitch_survives_a_speed_change() {
        let a = tone(440.0, 2.0);
        let rate = |buf: &[f32]| crossings(buf) as f64 / (buf.len() as f64 / 2.0 / 48_000.0);
        let base = rate(&a);
        for speed in [0.5, 1.5, 2.0] {
            let got = rate(&stretch(&a, speed));
            assert!(
                (got - base).abs() / base < 0.06,
                "speed {speed}: {got} vs {base}"
            );
        }
    }

    #[test]
    fn a_stretched_tone_keeps_its_loudness() {
        let a = tone(440.0, 2.0);
        let out = stretch(&a, 1.5);
        let mid = &out[out.len() / 4..out.len() * 3 / 4];
        let peak = mid.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.4 && peak < 0.6, "peak {peak}");
    }

    /// Feeds `input` through a [`Stretcher`] in small pieces.
    fn live(input: &[f32], speed: impl Fn(usize) -> f64) -> (Vec<f32>, f64) {
        let mut s = Stretcher::default();
        let (mut out, mut used) = (Vec::new(), 0.0);
        let mut chunks = input.chunks(700);
        loop {
            if let Some((piece, frames)) = s.pull(speed(out.len() / 2)) {
                out.extend(piece);
                used += frames;
            } else if let Some(c) = chunks.next() {
                s.push(c);
            } else {
                return (out, used);
            }
        }
    }

    #[test]
    fn live_sound_at_normal_speed_is_untouched() {
        let a = tone(440.0, 1.0);
        let (out, _) = live(&a, |_| 1.0);
        assert!(out.len() > a.len() * 9 / 10);
        let off = out
            .iter()
            .zip(&a)
            .fold(0.0f32, |m, (x, y)| m.max((x - y).abs()));
        assert!(off < 1e-4, "{off}");
    }

    #[test]
    fn live_sound_keeps_its_pitch_at_every_speed() {
        let a = tone(440.0, 3.0);
        let rate = |buf: &[f32]| crossings(buf) as f64 / (buf.len() as f64 / 2.0 / 48_000.0);
        let base = rate(&a);
        for speed in [0.25, 0.5, 1.5, 2.0, 4.0] {
            let (out, used) = live(&a, |_| speed);
            let got = rate(&out);
            assert!(
                (got - base).abs() / base < 0.06,
                "speed {speed}: {got} vs {base}"
            );
            let ratio = used / (out.len() as f64 / 2.0);
            assert!((ratio - speed).abs() < 1e-6);
            assert!(used > a.len() as f64 / 2.0 * 0.85, "{used}");
        }
    }

    #[test]
    fn live_speed_can_change_while_playing() {
        let a = tone(440.0, 3.0);
        let (out, _) = live(&a, |done| match done {
            0..24_000 => 1.0,
            24_000..48_000 => 3.0,
            _ => 0.5,
        });
        let loudest_step = out
            .as_chunks::<2>()
            .0
            .windows(2)
            .fold(0.0f32, |m, w| m.max((w[1][0] - w[0][0]).abs()));
        assert!(loudest_step < 0.08, "a click: {loudest_step}");
    }

    #[test]
    fn short_clips_fall_back_to_resampling() {
        let a = tone(440.0, 0.05);
        let out = stretch(&a, 2.0);
        assert!((out.len() as f64 - a.len() as f64 / 2.0).abs() < 4.0);
    }
}
