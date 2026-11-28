//! How fast things are going, how long is left, and a guess before starting.

use crate::data::Quality;
use sc_ffmpeg::Source;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The speed now is judged over this long, so it follows changes without
/// jumping about.
const LOOK_BACK: Duration = Duration::from_secs(6);
const AT_LEAST: Duration = Duration::from_millis(1200);

/// Watches a count go up.
#[derive(Default)]
pub struct Meter {
    seen: VecDeque<(Instant, u64)>,
}

impl Meter {
    pub fn add(&mut self, now: Instant, done: u64) {
        // A count that goes back is a new job.
        if self.seen.back().is_some_and(|(_, last)| done < *last) {
            self.seen.clear();
        }
        self.seen.push_back((now, done));
        while self.seen.len() > 2
            && self
                .seen
                .get(1)
                .is_some_and(|(t, _)| now.duration_since(*t) >= LOOK_BACK)
        {
            self.seen.pop_front();
        }
    }

    /// Per second, once there is enough to go on.
    pub fn rate(&self) -> Option<f64> {
        let (first, from) = *self.seen.front()?;
        let (last, to) = *self.seen.back()?;
        let span = last.duration_since(first);
        (span >= AT_LEAST).then(|| (to - from) as f64 / span.as_secs_f64())
    }

    /// Seconds until `total` at the present speed.
    pub fn left(&self, total: u64) -> Option<f64> {
        let (_, done) = *self.seen.back()?;
        let rate = self.rate().filter(|r| *r > 0.0)?;
        Some(total.saturating_sub(done) as f64 / rate)
    }
}

pub fn time_text(secs: f64) -> String {
    let s = secs.max(1.0).round() as u64;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min {:02} s", s / 60, s % 60),
        _ => format!("{} h {:02} min", s / 3600, s % 3600 / 60),
    }
}

/// What this PC has managed before, for guessing ahead. 0 is not yet known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rates {
    /// Bytes a second to the vault.
    pub upload: f64,
    /// Seconds of 1080p video compressed in a second.
    pub squeeze: f64,
}

/// What an ordinary gaming PC does, until this one has been measured.
const SQUEEZE_GUESS: f64 = 3.0;

fn blend(old: f64, new: f64) -> f64 {
    if !new.is_finite() || new <= 0.0 {
        old
    } else if old <= 0.0 {
        new
    } else {
        old * 0.5 + new * 0.5
    }
}

impl Rates {
    pub fn learn_upload(&mut self, bytes: u64, secs: f64) {
        // Tiny files say more about the delay than the speed.
        if bytes >= 2_000_000 && secs >= 1.0 {
            self.upload = blend(self.upload, bytes as f64 / secs);
        }
    }

    pub fn learn_squeeze(&mut self, clip_secs: f64, took: f64) {
        if clip_secs >= 5.0 && took >= 0.5 {
            self.squeeze = blend(self.squeeze, clip_secs / took);
        }
    }

    fn squeeze_secs(&self, clip_secs: f64) -> f64 {
        let rate = if self.squeeze > 0.0 {
            self.squeeze
        } else {
            SQUEEZE_GUESS
        };
        clip_secs / rate
    }
}

/// What one file is expected to cost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Guess {
    pub before: u64,
    pub after: u64,
    pub squeeze_secs: f64,
}

/// `source` is None for pictures and for files that can't be read.
pub fn guess(
    bytes: u64,
    source: Option<&Source>,
    how: Option<(Quality, Option<u32>)>,
    rates: &Rates,
) -> Guess {
    let plan = match (source, how) {
        (Some(s), Some((quality, fps))) => crate::shrink::plan(s, quality, fps).map(|p| (s, p)),
        _ => None,
    };
    match plan {
        Some((source, plan)) => {
            // The compressor lands a little under the size it is given.
            let after = u64::from(plan.target_mb) * 950_000;
            Guess {
                before: bytes,
                after: after.min(bytes),
                squeeze_secs: rates.squeeze_secs(source.secs),
            }
        }
        None => Guess {
            before: bytes,
            after: bytes,
            squeeze_secs: 0.0,
        },
    }
}

/// Time for the lot. While one clip uploads the next is compressed, so the
/// slower of the two sets the pace. None until the upload speed is known.
pub fn total_secs(guesses: &[Guess], rates: &Rates) -> Option<f64> {
    if rates.upload <= 0.0 {
        return None;
    }
    let (mut compressed, mut uploaded) = (0.0f64, 0.0f64);
    for g in guesses {
        compressed += g.squeeze_secs;
        // A clip can't start uploading before it is compressed.
        uploaded = uploaded.max(compressed) + g.after as f64 / rates.upload;
    }
    Some(uploaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speed_follows_the_last_few_seconds() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut m = Meter::default();
        m.add(at(0), 0);
        m.add(at(500), 500);
        assert_eq!(m.rate(), None, "too soon to say");
        for i in 1..=20u64 {
            m.add(at(i * 1000), i * 1000);
        }
        assert!((m.rate().unwrap() - 1000.0).abs() < 1.0);
        // It slows to a tenth, and soon the figure says so.
        for i in 1..=10u64 {
            m.add(at(20_000 + i * 1000), 20_000 + i * 100);
        }
        assert!((m.rate().unwrap() - 100.0).abs() < 1.0);
        assert!((m.left(31_000).unwrap() - 100.0).abs() < 1.5);
        m.add(at(31_000), 5);
        assert_eq!(m.rate(), None);
    }

    #[test]
    fn times_read_naturally() {
        assert_eq!(time_text(0.2), "1 s");
        assert_eq!(time_text(59.0), "59 s");
        assert_eq!(time_text(65.0), "1 min 05 s");
        assert_eq!(time_text(3725.0), "1 h 02 min");
    }

    #[test]
    fn a_guess_counts_compressing_and_uploading_side_by_side() {
        let source = Source {
            width: 1920,
            height: 1080,
            fps: 60,
            secs: 46.0,
            has_audio: true,
            bytes: 54_000_000,
        };
        let rates = Rates {
            upload: 2_000_000.0,
            squeeze: 4.0,
        };
        let g = guess(
            54_000_000,
            Some(&source),
            Some((Quality::Balanced, None)),
            &rates,
        );
        assert!((28_000_000..=33_000_000).contains(&g.after), "{}", g.after);
        let one = total_secs(&[g], &rates).unwrap();
        assert!((one - (11.5 + g.after as f64 / 2e6)).abs() < 0.1);
        let three = total_secs(&[g, g, g], &rates).unwrap();
        assert!(three < one * 3.0 - 20.0, "{three} {one}");
        let plain = guess(54_000_000, Some(&source), None, &rates);
        assert_eq!((plain.after, plain.squeeze_secs), (54_000_000, 0.0));
        assert_eq!(total_secs(&[g], &Rates::default()), None);
    }

    #[test]
    fn what_this_pc_manages_is_learned_from_real_runs() {
        let mut r = Rates::default();
        r.learn_upload(100, 0.1);
        assert_eq!(r.upload, 0.0);
        r.learn_upload(10_000_000, 5.0);
        assert_eq!(r.upload, 2_000_000.0);
        r.learn_upload(10_000_000, 10.0);
        assert_eq!(r.upload, 1_500_000.0);
        r.learn_squeeze(40.0, 10.0);
        assert_eq!(r.squeeze, 4.0);
    }
}
