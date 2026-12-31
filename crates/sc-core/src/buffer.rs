use crate::encode::EncodedPacket;
use crate::time::{Timestamp, LONG_GAP_NS};
use std::collections::VecDeque;

pub struct PacketRing {
    packets: VecDeque<EncodedPacket>,
    bytes: usize,
    max_bytes: usize,
    window_ns: Option<i64>,
}

impl PacketRing {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            packets: VecDeque::new(),
            bytes: 0,
            max_bytes,
            window_ns: None,
        }
    }

    /// A ring that also lets go of anything older than the last `secs` seconds,
    /// however few bytes that took.
    pub fn lasting(max_bytes: usize, secs: u64) -> Self {
        Self {
            window_ns: Some(secs as i64 * 1_000_000_000),
            ..Self::new(max_bytes)
        }
    }

    pub fn clear(&mut self) {
        self.packets.clear();
        self.bytes = 0;
    }

    pub fn len(&self) -> usize {
        self.packets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// How much of its window the ring holds, from 0 to 1. Measured in time
    /// where there is a window, because a quiet screen takes very few bytes.
    pub fn fill(&self) -> f32 {
        let (held, most) = match self.window_ns {
            Some(window) => (self.span_ns() as f32, window as f32),
            None => (self.bytes as f32, self.max_bytes as f32),
        };
        if most <= 0.0 {
            return 0.0;
        }
        (held / most).clamp(0.0, 1.0)
    }

    fn span_ns(&self) -> i64 {
        match (self.packets.front(), self.packets.back()) {
            (Some(a), Some(b)) => b.timestamp.as_nanos() - a.timestamp.as_nanos(),
            _ => 0,
        }
    }
}

impl PacketRing {
    pub fn push(&mut self, packet: EncodedPacket) {
        // Joined to what came before a long gap, the last picture from then
        // would stand still for all of it.
        let gap = self.latest().map_or(0, |last| packet.timestamp - last);
        if self.window_ns.is_some() && packet.keyframe && gap > LONG_GAP_NS {
            self.clear();
        }
        // Video can only be played from a keyframe, so one has to lead.
        if self.window_ns.is_some() && self.packets.is_empty() && !packet.keyframe {
            return;
        }
        self.bytes += packet.data.len();
        self.packets.push_back(packet);
        self.evict();
    }

    fn evict(&mut self) {
        loop {
            let over = self.bytes > self.max_bytes;
            if !over && self.window_ns.is_none() {
                break;
            }
            let second_gop = self
                .packets
                .iter()
                .enumerate()
                .skip(1)
                .find(|(_, p)| p.keyframe)
                .map(|(i, _)| i);
            let Some(cut) = second_gop else { break };
            // The first group can go once the next one alone covers the window.
            let stale = match (self.window_ns, self.latest()) {
                (Some(window), Some(latest)) => {
                    latest.as_nanos() - self.packets[cut].timestamp.as_nanos() >= window
                }
                _ => false,
            };
            if !over && !stale {
                break;
            }
            for _ in 0..cut {
                let p = self.packets.pop_front().unwrap();
                self.bytes -= p.data.len();
            }
        }
    }

    pub fn latest(&self) -> Option<Timestamp> {
        self.packets.back().map(|p| p.timestamp)
    }
}

impl PacketRing {
    pub fn snapshot(&self, secs: u32) -> Vec<EncodedPacket> {
        let Some(latest) = self.latest() else {
            return Vec::new();
        };
        let window_start = latest.as_nanos() - (secs as i64) * 1_000_000_000;
        let mut start_idx = 0;
        for (i, p) in self.packets.iter().enumerate() {
            if p.keyframe && p.timestamp.as_nanos() <= window_start {
                start_idx = i;
            }
            if p.timestamp.as_nanos() > window_start {
                break;
            }
        }
        self.packets.iter().skip(start_idx).cloned().collect()
    }

    pub fn snapshot_since(&self, since: i64) -> Vec<EncodedPacket> {
        self.packets
            .iter()
            .filter(|p| p.timestamp.as_nanos() >= since)
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(ts_ms: i64, key: bool, size: usize) -> EncodedPacket {
        EncodedPacket {
            timestamp: Timestamp::from_nanos(ts_ms * 1_000_000),
            duration: 16,
            keyframe: key,
            data: vec![0u8; size].into(),
        }
    }

    #[test]
    fn front_is_always_keyframe_after_eviction() {
        let mut ring = PacketRing::new(300);
        for i in 0..40 {
            ring.push(pkt(i * 100, i % 4 == 0, 100));
        }
        assert!(!ring.is_empty());
        assert!(ring.packets.front().unwrap().keyframe);
        assert!(ring.bytes() <= 300 + 4 * 100);
    }

    #[test]
    fn a_ring_with_a_window_measures_time_and_drops_what_is_older() {
        let mut ring = PacketRing::lasting(1_000_000, 2);
        for i in 0..=10 {
            ring.push(pkt(i * 100, i % 5 == 0, 10));
        }
        assert!((ring.fill() - 0.5).abs() < 0.01, "{}", ring.fill());
        for i in 11..200 {
            ring.push(pkt(i * 100, i % 5 == 0, 10));
        }
        assert_eq!(ring.fill(), 1.0);
        assert!(ring.len() <= 26, "{}", ring.len());
        assert!(ring.packets.front().unwrap().keyframe);
        let snap = ring.snapshot(2);
        let covered = snap.last().unwrap().timestamp.as_nanos() - snap[0].timestamp.as_nanos();
        assert!(covered >= 2_000_000_000);
    }

    #[test]
    fn a_save_after_the_pc_slept_holds_nothing_from_before() {
        let hour = 3_600_000;
        let mut ring = PacketRing::lasting(1_000_000, 30);
        for i in 0..20 {
            ring.push(pkt(i * 500, i % 4 == 0, 10));
        }
        ring.push(pkt(8 * hour, true, 10));
        ring.push(pkt(8 * hour + 500, false, 10));
        let clip = ring.snapshot(30);
        assert_eq!(clip.len(), 2);
        assert_eq!(
            clip[0].timestamp,
            Timestamp::from_nanos(8 * hour * 1_000_000)
        );
    }

    #[test]
    fn a_still_screen_is_not_a_gap() {
        let mut ring = PacketRing::lasting(1_000_000, 30);
        for i in 0..40 {
            ring.push(pkt(i * 500, i % 8 == 0, 10));
        }
        assert_eq!(ring.len(), 40);
    }

    #[test]
    fn a_cleared_video_ring_waits_for_a_keyframe() {
        let mut ring = PacketRing::lasting(1_000, 2);
        ring.push(pkt(0, true, 10));
        ring.clear();
        ring.push(pkt(100, false, 10));
        assert!(ring.is_empty());
        ring.push(pkt(200, true, 10));
        assert_eq!(ring.len(), 1);
    }

    #[test]
    fn snapshot_starts_on_keyframe() {
        let mut ring = PacketRing::new(1_000_000);
        for i in 0..40 {
            ring.push(pkt(i * 100, i % 4 == 0, 10));
        }
        let snap = ring.snapshot(1);
        assert!(!snap.is_empty());
        assert!(snap.first().unwrap().keyframe);
    }
}
