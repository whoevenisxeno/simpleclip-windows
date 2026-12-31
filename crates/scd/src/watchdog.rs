//! Decides when recording has to be started, or started over: at first, when a
//! setting it depends on changed, and when no picture is arriving any more.

use sc_core::config::Config;
use std::time::{Duration, Instant};

pub const EVERY: Duration = Duration::from_secs(2);
const FIRST_WAIT: Duration = Duration::from_secs(5);
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// Running this long without trouble makes the next restart immediate again.
const SETTLED: Duration = Duration::from_secs(60);
/// Looks in a row without a new packet. Even a still screen gives two a second.
const STRIKES: u32 = 3;
/// Looks in a row that must find the screen bigger than what is recorded, since
/// starting over costs the footage held.
const OUTGROWN: u32 = 30;

/// What one look at the running recorder finds.
#[derive(Clone, Copy, Default)]
pub struct Vitals {
    /// Video packets made since it started.
    pub packets: u64,
    /// Paused, or waiting for a game.
    pub resting: bool,
    /// Why nothing more can come from it, if that is known.
    pub lost: Option<&'static str>,
    /// Another monitor stood in for the chosen one, which is back.
    pub chosen_is_back: bool,
    pub outgrown: bool,
}

pub struct Watchdog {
    tried: Option<Config>,
    wait: Duration,
    not_before: Option<Instant>,
    looked: Option<Instant>,
    packets: u64,
    strikes: u32,
    outgrown: u32,
    problem: Option<String>,
}

impl Default for Watchdog {
    fn default() -> Self {
        Self {
            tried: None,
            wait: FIRST_WAIT,
            not_before: None,
            looked: None,
            packets: 0,
            strikes: 0,
            outgrown: 0,
            problem: None,
        }
    }
}

fn same_recording(a: &Config, b: &Config) -> bool {
    a.capture == b.capture
        && a.audio.same_capture_as(&b.audio)
        && a.buffer == b.buffer
        && a.encode == b.encode
}

impl Watchdog {
    /// Whether to start recording now with `cfg`, the newest settings.
    /// `vitals` is `None` while nothing is running.
    pub fn start_due(&mut self, cfg: &Config, vitals: Option<&Vitals>, now: Instant) -> bool {
        if self.tried.as_ref().is_none_or(|t| !same_recording(t, cfg)) {
            self.wait = FIRST_WAIT;
            return true;
        }
        let down = vitals.is_none_or(|v| self.is_down(v, now));
        let since = self.not_before.map_or(Duration::MAX, |at| {
            now.checked_duration_since(at).unwrap_or_default()
        });
        if !down && since >= SETTLED {
            self.wait = FIRST_WAIT;
        }
        down && !since.is_zero()
    }

    pub fn attempted(&mut self, cfg: Config, error: Option<String>, now: Instant) {
        if let Some(e) = error {
            self.problem = Some(format!("Recording couldn't start: {e}"));
        }
        self.tried = Some(cfg);
        self.not_before = Some(now + self.wait);
        self.wait = (self.wait * 2).min(LONGEST_WAIT);
        self.looked = Some(now);
        (self.packets, self.strikes, self.outgrown) = (0, 0, 0);
    }

    /// Why nothing is being recorded, in words for the user.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    fn is_down(&mut self, v: &Vitals, now: Instant) -> bool {
        if let Some(why) = v.lost {
            self.problem = Some(why.into());
            return true;
        }
        if v.chosen_is_back {
            return true;
        }
        if v.resting || v.packets != self.packets {
            self.packets = v.packets;
            self.strikes = 0;
            self.problem = None;
        }
        // Looks are counted instead of time, which jumps when the PC wakes up.
        if self.looked.is_none_or(|at| now >= at + EVERY) {
            self.looked = Some(now);
            self.strikes += u32::from(!v.resting);
            self.outgrown = if v.outgrown { self.outgrown + 1 } else { 0 };
        }
        if self.strikes > STRIKES {
            self.problem = Some("No picture is arriving from the screen".into());
            return true;
        }
        self.outgrown >= OUTGROWN
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Run {
        dog: Watchdog,
        cfg: Config,
        now: Instant,
        packets: u64,
    }

    impl Run {
        fn started() -> Self {
            let mut r = Self {
                dog: Watchdog::default(),
                cfg: Config::default(),
                now: Instant::now(),
                packets: 0,
            };
            assert!(r.dog.start_due(&r.cfg, None, r.now));
            r.dog.attempted(r.cfg.clone(), None, r.now);
            r
        }

        fn look(&mut self, v: Vitals) -> bool {
            self.now += EVERY;
            self.dog.start_due(&self.cfg, Some(&v), self.now)
        }

        fn healthy(&mut self) -> bool {
            self.packets += 100;
            self.look(Vitals {
                packets: self.packets,
                ..Default::default()
            })
        }

        /// Seconds until it asks for a start while nothing is running.
        fn until_retry(&mut self) -> u64 {
            let from = self.now;
            while !self.dog.start_due(&self.cfg, None, self.now) {
                self.now += Duration::from_secs(1);
            }
            (self.now - from).as_secs()
        }
    }

    #[test]
    fn a_failed_start_is_tried_again_and_again_with_longer_waits() {
        let mut r = Run::started();
        let mut waits = Vec::new();
        for _ in 0..4 {
            r.dog
                .attempted(r.cfg.clone(), Some("no monitor".into()), r.now);
            waits.push(r.until_retry());
        }
        assert_eq!(waits, [11, 21, 31, 31]);
        assert!(r.dog.problem().unwrap().contains("no monitor"));
    }

    #[test]
    fn the_newest_settings_win_even_when_they_change_during_a_start() {
        let mut r = Run::started();
        let first = r.cfg.clone();
        r.cfg.capture.target_fps = 30;
        assert!(r.dog.start_due(&r.cfg, Some(&Vitals::default()), r.now));
        let used = r.cfg.clone();
        r.cfg.capture.target_fps = 144;
        r.dog.attempted(used, None, r.now);
        assert!(r.dog.start_due(&r.cfg, Some(&Vitals::default()), r.now));
        r.dog.attempted(r.cfg.clone(), None, r.now);
        assert!(!r.dog.start_due(&r.cfg, Some(&Vitals::default()), r.now));
        assert_ne!(first, r.cfg);
    }

    #[test]
    fn a_setting_that_does_not_touch_recording_leaves_it_alone() {
        let mut r = Run::started();
        r.cfg.general.save_sound = !r.cfg.general.save_sound;
        r.cfg.audio.mic_volume = 40;
        assert!(!r.healthy());
    }

    #[test]
    fn a_recorder_that_goes_quiet_is_started_over() {
        let mut r = Run::started();
        for _ in 0..10 {
            assert!(!r.healthy());
        }
        let stuck = Vitals {
            packets: r.packets,
            ..Default::default()
        };
        let looks = (1..20).find(|_| r.look(stuck)).unwrap();
        assert!((3..=4).contains(&looks), "{looks}");
        assert!(r.dog.problem().is_some());
        r.dog.attempted(r.cfg.clone(), None, r.now);
        assert!(r.dog.problem().is_some(), "not cured until pictures arrive");
        r.packets = 0;
        assert!(!r.healthy());
        assert!(r.dog.problem().is_none());
    }

    #[test]
    fn one_that_keeps_dying_is_not_restarted_in_a_tight_loop() {
        let mut r = Run::started();
        let gone = Vitals {
            lost: Some("gone"),
            ..Default::default()
        };
        let mut starts = 0;
        for _ in 0..60 {
            if r.look(gone) {
                r.dog.attempted(r.cfg.clone(), None, r.now);
                starts += 1;
            }
        }
        assert!((4..=6).contains(&starts), "{starts}");
        for _ in 0..60 {
            assert!(!r.healthy());
        }
        assert!(r.look(gone), "at once after a long good run");
    }

    #[test]
    fn resting_or_waking_from_sleep_is_not_a_fault() {
        let mut r = Run::started();
        for _ in 0..50 {
            assert!(!r.look(Vitals {
                resting: true,
                ..Default::default()
            }));
        }
        assert!(!r.healthy());
        r.now += Duration::from_secs(8 * 3600);
        assert!(!r.look(Vitals {
            packets: r.packets,
            ..Default::default()
        }));
        assert!(!r.healthy());
        assert!(r.dog.problem().is_none());
    }

    #[test]
    fn a_bigger_screen_is_taken_up_only_when_it_stays() {
        let mut r = Run::started();
        for i in 0..200 {
            r.packets += 100;
            let restart = r.look(Vitals {
                packets: r.packets,
                outgrown: i % 20 != 0,
                ..Default::default()
            });
            assert!(!restart);
        }
        let looks = (1..100).find(|_| {
            r.packets += 100;
            let packets = r.packets;
            r.look(Vitals {
                packets,
                outgrown: true,
                ..Default::default()
            })
        });
        assert!(looks.is_some_and(|n| n > 5));
        assert!(r.dog.problem().is_none());
    }
}
