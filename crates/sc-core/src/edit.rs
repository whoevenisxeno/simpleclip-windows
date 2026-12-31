pub const MIN_SEGMENT: f64 = 0.1;
pub const MIN_CROP: f64 = 0.08;
pub const SPEED_MIN: f64 = 0.25;
pub const SPEED_MAX: f64 = 4.0;
pub const VOLUME_MAX: f32 = 2.0;
pub const FADE_MAX: f64 = 5.0;
pub const AUDIO_SHIFT_MAX: f64 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub speed: f64,
    pub volume: f32,
}

impl Segment {
    pub fn new(start: f64, end: f64) -> Self {
        Self {
            start,
            end,
            speed: 1.0,
            volume: 1.0,
        }
    }

    pub fn len(&self) -> f64 {
        self.end - self.start
    }

    pub fn out_len(&self) -> f64 {
        self.len() / self.speed.clamp(SPEED_MIN, SPEED_MAX)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Crop {
    pub fn full() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        }
    }

    pub fn is_full(&self) -> bool {
        self.x <= 0.0005 && self.y <= 0.0005 && self.w >= 0.999 && self.h >= 0.999
    }

    pub fn clamped(self) -> Self {
        let w = self.w.clamp(MIN_CROP, 1.0);
        let h = self.h.clamp(MIN_CROP, 1.0);
        Self {
            x: self.x.clamp(0.0, 1.0 - w),
            y: self.y.clamp(0.0, 1.0 - h),
            w,
            h,
        }
    }

    pub fn with_ratio(frame_w: f64, frame_h: f64, ratio: f64) -> Self {
        let frame = frame_w / frame_h.max(1.0);
        let (w, h) = if ratio >= frame {
            (1.0, frame / ratio)
        } else {
            (ratio / frame, 1.0)
        };
        Self {
            x: (1.0 - w) / 2.0,
            y: (1.0 - h) / 2.0,
            w,
            h,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub const CAPTION_SIZE_MIN: f32 = 0.025;
pub const CAPTION_SIZE_MAX: f32 = 0.2;
pub const CAPTION_MAX_CHARS: usize = 200;

/// Text drawn over the picture between two moments of the original clip.
/// `x` and `y` are the centre of the text as a fraction of the saved picture,
/// `size` is the text height as a fraction of the picture height.
#[derive(Clone, Debug, PartialEq)]
pub struct Caption {
    pub text: String,
    pub start: f64,
    pub end: f64,
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub color: [u8; 3],
    pub boxed: bool,
}

impl Caption {
    pub fn new(start: f64, end: f64) -> Self {
        Self {
            text: "Your text".into(),
            start,
            end,
            x: 0.5,
            y: 0.88,
            size: 0.06,
            color: [255, 255, 255],
            boxed: true,
        }
    }

    pub fn shown_at(&self, t: f64) -> bool {
        t >= self.start && t < self.end && !self.text.trim().is_empty()
    }

    fn clamped(mut self, duration: f64) -> Self {
        self.text = self.text.chars().take(CAPTION_MAX_CHARS).collect();
        self.start = self.start.clamp(0.0, duration);
        self.end = self.end.clamp(self.start, duration);
        self.x = self.x.clamp(0.0, 1.0);
        self.y = self.y.clamp(0.0, 1.0);
        self.size = self.size.clamp(CAPTION_SIZE_MIN, CAPTION_SIZE_MAX);
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub segments: Vec<Segment>,
    pub volume: f32,
    pub audio_shift: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    pub crop: Option<Crop>,
    pub turn: u16,
    pub flip_h: bool,
    pub flip_v: bool,
    pub overlay: Option<std::sync::Arc<Overlay>>,
    pub captions: Vec<Caption>,
    pub scale_height: Option<u32>,
}

impl Default for Plan {
    fn default() -> Self {
        Self::whole(0.0)
    }
}

impl Plan {
    pub fn whole(duration: f64) -> Self {
        Self {
            segments: vec![Segment::new(0.0, duration.max(MIN_SEGMENT))],
            volume: 1.0,
            audio_shift: 0.0,
            fade_in: 0.0,
            fade_out: 0.0,
            crop: None,
            turn: 0,
            flip_h: false,
            flip_v: false,
            overlay: None,
            captions: Vec::new(),
            scale_height: None,
        }
    }

    pub fn kept_secs(&self) -> f64 {
        self.segments.iter().map(Segment::len).sum()
    }

    pub fn output_secs(&self) -> f64 {
        self.segments.iter().map(Segment::out_len).sum()
    }

    pub fn speed_at(&self, t: f64) -> f64 {
        self.segment_at(t)
            .map(|i| self.segments[i].speed.clamp(SPEED_MIN, SPEED_MAX))
            .unwrap_or(1.0)
    }

    pub fn set_speed(&mut self, index: usize, speed: f64) {
        if let Some(s) = self.segments.get_mut(index) {
            s.speed = speed.clamp(SPEED_MIN, SPEED_MAX);
        }
    }

    pub fn set_all_speeds(&mut self, speed: f64) {
        for i in 0..self.segments.len() {
            self.set_speed(i, speed);
        }
    }

    pub fn has_audio_shift(&self) -> bool {
        self.audio_shift.abs() > 1e-6
    }

    pub fn has_piece_volume(&self) -> bool {
        self.segments.iter().any(|s| (s.volume - 1.0).abs() > 1e-6)
    }

    pub fn set_piece_volume(&mut self, index: usize, volume: f32) {
        if let Some(s) = self.segments.get_mut(index) {
            s.volume = volume.clamp(0.0, VOLUME_MAX);
        }
    }

    /// Drops everything before `t`. False when `t` is outside the kept pieces.
    pub fn keep_from(&mut self, t: f64) -> bool {
        let Some(i) = self.segment_at(t) else {
            return false;
        };
        if t - self.segments[i].start >= MIN_SEGMENT {
            self.segments[i].start = t;
        }
        self.segments.drain(..i);
        true
    }

    /// Drops everything after `t`. False when `t` is outside the kept pieces.
    pub fn keep_until(&mut self, t: f64) -> bool {
        let Some(i) = self.segment_at(t) else {
            return false;
        };
        if self.segments[i].end - t >= MIN_SEGMENT {
            self.segments[i].end = t;
        }
        self.segments.truncate(i + 1);
        true
    }

    /// Removes the source interval from `a` to `b` from every piece, splitting where needed.
    /// The last remaining piece is never removed. Returns how many seconds were cut.
    pub fn remove_range(&mut self, a: f64, b: f64) -> f64 {
        if b - a <= 0.0 {
            return 0.0;
        }
        let mut cut = 0.0;
        let mut out: Vec<Segment> = Vec::new();
        for s in &self.segments {
            let (lo, hi) = (a.max(s.start), b.min(s.end));
            if hi - lo <= 0.0 {
                out.push(*s);
                continue;
            }
            cut += hi - lo;
            if lo - s.start >= MIN_SEGMENT {
                out.push(Segment { end: lo, ..*s });
            }
            if s.end - hi >= MIN_SEGMENT {
                out.push(Segment { start: hi, ..*s });
            }
        }
        if out.is_empty() {
            return 0.0;
        }
        self.segments = out;
        cut
    }

    pub fn has_speed_change(&self) -> bool {
        self.segments.iter().any(|s| (s.speed - 1.0).abs() > 1e-6)
    }

    pub fn bounds(&self) -> (f64, f64) {
        match (self.segments.first(), self.segments.last()) {
            (Some(a), Some(b)) => (a.start, b.end),
            _ => (0.0, 0.0),
        }
    }

    pub fn segment_at(&self, t: f64) -> Option<usize> {
        self.segments.iter().position(|s| t >= s.start && t < s.end)
    }

    pub fn next_start(&self, t: f64) -> Option<f64> {
        self.segments
            .iter()
            .map(|s| s.start)
            .find(|start| *start > t)
    }

    pub fn split(&mut self, at: f64) -> Option<usize> {
        let i = self.segment_at(at)?;
        let s = self.segments[i];
        if at - s.start < MIN_SEGMENT || s.end - at < MIN_SEGMENT {
            return None;
        }
        self.segments[i].end = at;
        self.segments.insert(
            i + 1,
            Segment {
                start: at,
                end: s.end,
                speed: s.speed,
                volume: s.volume,
            },
        );
        Some(i + 1)
    }

    pub fn remove(&mut self, index: usize) -> bool {
        if self.segments.len() < 2 || index >= self.segments.len() {
            return false;
        }
        self.segments.remove(index);
        true
    }

    pub fn move_edge(&mut self, index: usize, start_edge: bool, value: f64, duration: f64) {
        let Some(seg) = self.segments.get(index).copied() else {
            return;
        };
        let floor = if index == 0 {
            0.0
        } else {
            self.segments[index - 1].end
        };
        let ceil = self
            .segments
            .get(index + 1)
            .map(|s| s.start)
            .unwrap_or(duration);
        if start_edge {
            self.segments[index].start = value.clamp(floor, seg.end - MIN_SEGMENT);
        } else {
            self.segments[index].end = value.clamp(seg.start + MIN_SEGMENT, ceil);
        }
    }

    pub fn clamp_to(&mut self, duration: f64) {
        for s in &mut self.segments {
            s.start = s.start.clamp(0.0, duration);
            s.end = s.end.clamp(0.0, duration);
            s.speed = s.speed.clamp(SPEED_MIN, SPEED_MAX);
            s.volume = s.volume.clamp(0.0, VOLUME_MAX);
        }
        self.segments.retain(|s| s.len() >= MIN_SEGMENT * 0.5);
        self.segments.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut merged: Vec<Segment> = Vec::new();
        for mut s in self.segments.drain(..) {
            match merged.last_mut() {
                Some(last)
                    if s.start <= last.end + 1e-6
                        && (s.speed - last.speed).abs() < 1e-9
                        && (s.volume - last.volume).abs() < 1e-6 =>
                {
                    last.end = last.end.max(s.end)
                }
                Some(last) => {
                    s.start = s.start.max(last.end);
                    if s.len() >= MIN_SEGMENT * 0.5 {
                        merged.push(s);
                    }
                }
                None => merged.push(s),
            }
        }
        if merged.is_empty() {
            merged.push(Segment::new(0.0, duration.max(MIN_SEGMENT)));
        }
        self.segments = merged;
        self.volume = self.volume.clamp(0.0, VOLUME_MAX);
        self.audio_shift = self.audio_shift.clamp(-AUDIO_SHIFT_MAX, AUDIO_SHIFT_MAX);
        self.fade_in = self.fade_in.clamp(0.0, FADE_MAX);
        self.fade_out = self.fade_out.clamp(0.0, FADE_MAX);
        self.turn %= 360;
        let captions = std::mem::take(&mut self.captions);
        self.captions = captions
            .into_iter()
            .map(|c| c.clamped(duration))
            .filter(|c| c.end - c.start >= 0.05)
            .collect();
        self.crop = self.crop.map(Crop::clamped).filter(|c| !c.is_full());
    }

    pub fn output_time(&self, t: f64) -> Option<f64> {
        let i = self.segment_at(t)?;
        let before: f64 = self.segments[..i].iter().map(Segment::out_len).sum();
        let seg = &self.segments[i];
        Some(before + (t - seg.start) / seg.speed.clamp(SPEED_MIN, SPEED_MAX))
    }

    pub fn is_plain_cut(&self) -> bool {
        self.segments.len() == 1
            && !self.has_speed_change()
            && !self.has_piece_volume()
            && self.captions.is_empty()
            && self.scale_height.is_none()
            && (self.volume - 1.0).abs() < 1e-6
            && !self.has_audio_shift()
            && self.fade_in <= 0.0
            && self.fade_out <= 0.0
            && !self.changes_picture()
    }

    pub fn changes_picture(&self) -> bool {
        self.crop.is_some() || self.turn != 0 || self.flip_h || self.flip_v
    }

    pub fn needs_pixels(&self) -> bool {
        self.changes_picture()
            || self.fade_in > 0.0
            || self.fade_out > 0.0
            || self.overlay.is_some()
    }

    pub fn oriented(&self, w: u32, h: u32) -> (u32, u32) {
        if self.turn % 180 == 90 {
            (h, w)
        } else {
            (w, h)
        }
    }

    pub fn crop_pixels(&self, w: u32, h: u32) -> (u32, u32, u32, u32) {
        let (ow, oh) = self.oriented(w, h);
        let Some(c) = self.crop else {
            return (0, 0, ow & !1, oh & !1);
        };
        let c = c.clamped();
        let even = |v: f64| (v.round() as u32) & !1;
        let cw = even(c.w * ow as f64).max(2).min(ow & !1);
        let ch = even(c.h * oh as f64).max(2).min(oh & !1);
        let x = even(c.x * ow as f64).min(ow.saturating_sub(cw));
        let y = even(c.y * oh as f64).min(oh.saturating_sub(ch));
        (x, y, cw, ch)
    }

    pub fn output_size(&self, w: u32, h: u32) -> (u32, u32) {
        let (_, _, cw, ch) = self.crop_pixels(w, h);
        match self.scale_height {
            Some(target) if target >= 2 && target < ch => {
                let nh = (target & !1).max(2);
                let nw = ((cw as f64 * nh as f64 / ch as f64).round() as u32 & !1).max(2);
                (nw, nh)
            }
            _ => (cw, ch),
        }
    }

    pub fn fade_gain(&self, out_t: f64, out_total: f64) -> f32 {
        let mut g = 1.0f64;
        if self.fade_in > 0.0 {
            g = g.min(out_t / self.fade_in);
        }
        if self.fade_out > 0.0 {
            g = g.min((out_total - out_t) / self.fade_out);
        }
        g.clamp(0.0, 1.0) as f32
    }
}

pub fn orient(
    src: &[u8],
    w: usize,
    h: usize,
    turn: u16,
    flip_h: bool,
    flip_v: bool,
) -> (Vec<u8>, usize, usize) {
    let (dw, dh) = if turn % 180 == 90 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        for x in 0..dw {
            let (mut sx, mut sy) = match turn % 360 {
                90 => (y, h - 1 - x),
                180 => (w - 1 - x, h - 1 - y),
                270 => (w - 1 - y, x),
                _ => (x, y),
            };
            if flip_h {
                sx = w - 1 - sx;
            }
            if flip_v {
                sy = h - 1 - sy;
            }
            let s = (sy * w + sx) * 4;
            let d = (y * dw + x) * 4;
            out[d..d + 4].copy_from_slice(&src[s..s + 4]);
        }
    }
    (out, dw, dh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Plan {
        Plan::whole(10.0)
    }

    #[test]
    fn a_whole_clip_is_a_plain_cut() {
        let p = plan();
        assert!(p.is_plain_cut());
        assert_eq!(p.output_secs(), 10.0);
    }

    #[test]
    fn splitting_makes_two_pieces_that_still_add_up() {
        let mut p = plan();
        assert_eq!(p.split(4.0), Some(1));
        assert_eq!(p.segments.len(), 2);
        assert_eq!(p.kept_secs(), 10.0);
        assert!(!p.is_plain_cut());
    }

    #[test]
    fn a_split_too_close_to_an_edge_is_refused() {
        let mut p = plan();
        assert_eq!(p.split(0.05), None);
        assert_eq!(p.split(9.98), None);
        assert_eq!(p.segments.len(), 1);
    }

    #[test]
    fn removing_a_piece_leaves_a_gap_and_shortens_the_output() {
        let mut p = plan();
        p.split(3.0);
        p.split(6.0);
        assert!(p.remove(1));
        assert_eq!(p.kept_secs(), 7.0);
        assert_eq!(p.segment_at(4.0), None);
        assert_eq!(p.next_start(4.0), Some(6.0));
    }

    #[test]
    fn the_last_piece_cannot_be_removed() {
        let mut p = plan();
        assert!(!p.remove(0));
    }

    #[test]
    fn output_time_skips_the_cuts_and_follows_the_speed() {
        let mut p = plan();
        p.split(3.0);
        p.split(6.0);
        p.remove(1);
        assert_eq!(p.output_time(1.0), Some(1.0));
        assert_eq!(p.output_time(4.0), None);
        assert_eq!(p.output_time(7.0), Some(4.0));
        p.set_all_speeds(2.0);
        assert_eq!(p.output_time(7.0), Some(2.0));
        assert_eq!(p.output_secs(), 3.5);
    }

    #[test]
    fn each_piece_has_its_own_speed() {
        let mut p = plan();
        p.split(4.0);
        p.split(6.0);
        p.set_speed(1, 0.5);
        assert!(p.has_speed_change());
        assert!(!p.is_plain_cut());
        assert_eq!(p.speed_at(2.0), 1.0);
        assert_eq!(p.speed_at(5.0), 0.5);
        assert_eq!(p.speed_at(8.0), 1.0);
        assert_eq!(p.speed_at(12.0), 1.0);
        assert_eq!(p.output_secs(), 4.0 + 4.0 + 4.0);
        assert_eq!(p.output_time(4.0), Some(4.0));
        assert_eq!(p.output_time(5.0), Some(6.0));
        assert_eq!(p.output_time(6.0), Some(8.0));
        assert_eq!(p.output_time(9.0), Some(11.0));
    }

    #[test]
    fn moving_the_sound_makes_it_a_real_edit_within_limits() {
        let mut p = plan();
        assert!(!p.has_audio_shift());
        p.audio_shift = 0.25;
        assert!(p.has_audio_shift());
        assert!(!p.is_plain_cut());
        p.audio_shift = 9.0;
        p.clamp_to(10.0);
        assert_eq!(p.audio_shift, AUDIO_SHIFT_MAX);
        p.audio_shift = -9.0;
        p.clamp_to(10.0);
        assert_eq!(p.audio_shift, -AUDIO_SHIFT_MAX);
    }

    #[test]
    fn a_split_piece_keeps_its_speed_and_speeds_stay_in_range() {
        let mut p = plan();
        p.set_speed(0, 2.0);
        p.split(5.0);
        assert_eq!(p.segments[0].speed, 2.0);
        assert_eq!(p.segments[1].speed, 2.0);
        p.set_speed(1, 99.0);
        assert_eq!(p.segments[1].speed, SPEED_MAX);
        p.set_speed(1, 0.0);
        assert_eq!(p.segments[1].speed, SPEED_MIN);
        p.set_speed(7, 3.0);
        assert_eq!(p.segments.len(), 2);
    }

    #[test]
    fn touching_pieces_with_the_same_speed_merge_but_different_speeds_stay_apart() {
        let mut p = plan();
        p.split(5.0);
        p.clamp_to(10.0);
        assert_eq!(p.segments.len(), 1);
        p.split(5.0);
        p.set_speed(1, 2.0);
        p.clamp_to(10.0);
        assert_eq!(p.segments.len(), 2);
        assert_eq!(p.segments[1].speed, 2.0);
    }

    #[test]
    fn dragging_an_edge_stops_at_the_neighbour() {
        let mut p = plan();
        p.split(5.0);
        p.move_edge(0, false, 9.0, 10.0);
        assert_eq!(p.segments[0].end, 5.0);
        p.move_edge(1, true, 1.0, 10.0);
        assert_eq!(p.segments[1].start, 5.0);
        p.move_edge(1, false, 9.0, 10.0);
        assert_eq!(p.segments[1].end, 9.0);
        p.move_edge(1, true, 8.95, 10.0);
        assert!((p.segments[1].start - 8.9).abs() < 1e-9);
    }

    #[test]
    fn clamping_merges_overlaps_and_keeps_something() {
        let mut p = plan();
        p.segments = vec![
            Segment::new(5.0, 8.0),
            Segment::new(1.0, 6.0),
            Segment::new(12.0, 14.0),
        ];
        p.clamp_to(10.0);
        assert_eq!(p.segments, vec![Segment::new(1.0, 8.0)]);
        p.segments.clear();
        p.clamp_to(10.0);
        assert_eq!(p.segments.len(), 1);
    }

    #[test]
    fn ratio_crops_are_centred_and_fit_the_frame() {
        let c = Crop::with_ratio(1920.0, 1080.0, 1.0);
        assert!((c.w - 0.5625).abs() < 1e-9 && c.h == 1.0);
        assert!((c.x - 0.21875).abs() < 1e-9);
        let c = Crop::with_ratio(1920.0, 1080.0, 9.0 / 16.0);
        assert!((c.w - 0.31640625).abs() < 1e-9);
        let c = Crop::with_ratio(1000.0, 1000.0, 2.0);
        assert!((c.h - 0.5).abs() < 1e-9 && c.w == 1.0);
    }

    #[test]
    fn crop_pixels_are_even_and_inside_the_picture() {
        let mut p = plan();
        p.crop = Some(Crop {
            x: 0.1,
            y: 0.1,
            w: 0.5,
            h: 0.5,
        });
        let (x, y, w, h) = p.crop_pixels(1920, 1080);
        assert!(x % 2 == 0 && y % 2 == 0 && w % 2 == 0 && h % 2 == 0);
        assert!(x + w <= 1920 && y + h <= 1080);
        assert_eq!((w, h), (960, 540));
        p.crop = Some(Crop {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 0.5,
        });
        assert_eq!(p.crop_pixels(1920, 1080), (0, 0, 960, 540));
        p.turn = 90;
        assert_eq!(p.oriented(1920, 1080), (1080, 1920));
        assert_eq!(p.output_size(1920, 1080), (540, 960));
    }

    #[test]
    fn a_full_frame_crop_is_dropped() {
        let mut p = plan();
        p.crop = Some(Crop::full());
        p.clamp_to(10.0);
        assert!(p.crop.is_none());
    }

    #[test]
    fn fades_ramp_in_and_out() {
        let mut p = plan();
        p.fade_in = 2.0;
        p.fade_out = 2.0;
        assert_eq!(p.fade_gain(0.0, 10.0), 0.0);
        assert_eq!(p.fade_gain(1.0, 10.0), 0.5);
        assert_eq!(p.fade_gain(5.0, 10.0), 1.0);
        assert_eq!(p.fade_gain(9.0, 10.0), 0.5);
        assert!(p.needs_pixels());
    }

    fn pixels(values: &[u8]) -> Vec<u8> {
        values.iter().flat_map(|v| [*v, 0, 0, 255]).collect()
    }

    fn reds(buf: &[u8]) -> Vec<u8> {
        buf.as_chunks::<4>().0.iter().map(|p| p[0]).collect()
    }

    #[test]
    fn turning_clockwise_moves_the_top_left_to_the_top_right() {
        let src = pixels(&[1, 2, 3, 4, 5, 6]);
        let (out, w, h) = orient(&src, 3, 2, 90, false, false);
        assert_eq!((w, h), (2, 3));
        assert_eq!(reds(&out), vec![4, 1, 5, 2, 6, 3]);
        let (out, w, h) = orient(&src, 3, 2, 180, false, false);
        assert_eq!((w, h), (3, 2));
        assert_eq!(reds(&out), vec![6, 5, 4, 3, 2, 1]);
        let (out, _, _) = orient(&src, 3, 2, 270, false, false);
        assert_eq!(reds(&out), vec![3, 6, 2, 5, 1, 4]);
    }

    #[test]
    fn flips_happen_before_the_turn() {
        let src = pixels(&[1, 2, 3, 4, 5, 6]);
        let (out, _, _) = orient(&src, 3, 2, 0, true, false);
        assert_eq!(reds(&out), vec![3, 2, 1, 6, 5, 4]);
        let (out, _, _) = orient(&src, 3, 2, 0, false, true);
        assert_eq!(reds(&out), vec![4, 5, 6, 1, 2, 3]);
        let (flipped, w, h) = orient(&src, 3, 2, 0, true, false);
        let (twice, _, _) = orient(&flipped, w, h, 90, false, false);
        let (once, _, _) = orient(&src, 3, 2, 90, true, false);
        assert_eq!(reds(&once), reds(&twice));
    }

    #[test]
    fn removing_a_range_splits_and_trims_pieces() {
        let mut p = Plan::whole(10.0);
        let cut = p.remove_range(3.0, 5.0);
        assert!((cut - 2.0).abs() < 1e-9);
        assert_eq!(p.segments.len(), 2);
        assert_eq!((p.segments[0].end, p.segments[1].start), (3.0, 5.0));
        assert!((p.kept_secs() - 8.0).abs() < 1e-9);
        assert_eq!(p.remove_range(0.0, 10.0), 0.0);
        assert!((p.kept_secs() - 8.0).abs() < 1e-9);
    }

    #[test]
    fn scaling_the_height_keeps_the_proportions_and_never_enlarges() {
        let mut p = Plan::whole(1.0);
        p.scale_height = Some(720);
        assert_eq!(p.output_size(1920, 1080), (1280, 720));
        assert_eq!(p.output_size(1280, 720), (1280, 720));
        assert_eq!(p.output_size(640, 360), (640, 360));
        assert!(!p.is_plain_cut());
    }

    #[test]
    fn keeping_from_and_until_a_moment_drops_the_rest() {
        let mut p = Plan::whole(10.0);
        p.split(3.0);
        p.split(6.0);
        assert!(p.keep_from(4.0));
        assert_eq!(p.segments.len(), 2);
        assert_eq!(p.bounds().0, 4.0);
        assert!(p.keep_until(5.0));
        assert_eq!(p.segments.len(), 1);
        assert_eq!(p.bounds(), (4.0, 5.0));
        assert!(!p.keep_from(9.0));
    }

    #[test]
    fn a_piece_volume_is_not_a_plain_cut_and_stops_pieces_merging() {
        let mut p = Plan::whole(10.0);
        p.split(5.0);
        p.set_piece_volume(1, 0.0);
        assert!(p.has_piece_volume());
        p.clamp_to(10.0);
        assert_eq!(p.segments.len(), 2);
        let mut q = Plan::whole(10.0);
        q.set_piece_volume(0, 0.5);
        assert!(!q.is_plain_cut());
    }

    #[test]
    fn captions_are_clamped_and_make_the_cut_non_plain() {
        let mut p = Plan::whole(10.0);
        let mut c = Caption::new(-3.0, 40.0);
        c.size = 5.0;
        c.x = -1.0;
        p.captions = vec![c, Caption::new(2.0, 2.0)];
        assert!(!p.is_plain_cut());
        p.clamp_to(10.0);
        assert_eq!(p.captions.len(), 1);
        let c = &p.captions[0];
        assert_eq!((c.start, c.end, c.x), (0.0, 10.0, 0.0));
        assert_eq!(c.size, CAPTION_SIZE_MAX);
        assert!(c.shown_at(1.0) && !c.shown_at(10.0));
    }
}
