use serde::{Deserialize, Serialize};

/// A hole this long is the PC having slept, not a hiccup. What came before is
/// let go instead of being filled up to now.
pub const LONG_GAP_NS: i64 = 5_000_000_000;

/// In 128 bits, because 64 run out after a few days of sound.
pub fn frames_to_ns(frames: i64, rate: u32) -> i64 {
    (i128::from(frames) * 1_000_000_000 / i128::from(rate)) as i64
}

pub fn ns_to_frames(ns: i64, rate: u32) -> i64 {
    (i128::from(ns) * i128::from(rate) / 1_000_000_000) as i64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Timestamp(pub i64);

impl Timestamp {
    pub const fn from_nanos(ns: i64) -> Self {
        Self(ns)
    }

    pub const fn as_nanos(self) -> i64 {
        self.0
    }

    pub fn as_millis(self) -> f64 {
        self.0 as f64 / 1_000_000.0
    }

    pub fn as_secs_f64(self) -> f64 {
        self.0 as f64 / 1_000_000_000.0
    }
}

impl std::ops::Sub for Timestamp {
    type Output = i64;
    fn sub(self, rhs: Self) -> i64 {
        self.0 - rhs.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_month_of_sound_still_converts_both_ways() {
        const DAY: i64 = 24 * 3600;
        for days in [1, 3, 5, 30] {
            let frames = days * DAY * 48_000;
            let ns = days * DAY * 1_000_000_000;
            assert_eq!(frames_to_ns(frames, 48_000), ns);
            assert_eq!(ns_to_frames(ns, 48_000), frames);
        }
    }
}
