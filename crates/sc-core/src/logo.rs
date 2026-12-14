//! The SimpleClip mark: three frames in even steps with "SC" on the front one.
//!
//! It has no tile behind it. The gaps between frames are really empty, so it
//! sits on whatever the current theme paints, and the C follows the accent. The app, the tray, the save card and the icon files all draw it
//! from here.

use crate::look::mix;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Colors {
    pub front: [u8; 3],
    pub mid: [u8; 3],
    pub back: [u8; 3],
    pub s: [u8; 3],
    pub c: [u8; 3],
    /// A thin dark edge and dark gaps, for places whose background we do not
    /// control (the taskbar, the desktop).
    pub rim: Option<[u8; 3]>,
}

const INK: [u8; 3] = [0x0a, 0x0a, 0x0c];
const WHITE: [u8; 3] = [255, 255, 255];

fn luminance(c: [u8; 3]) -> f32 {
    let f = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
}

pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// The accent, pushed away from the front frame until the letter reads on it.
fn letter(accent: [u8; 3], front: [u8; 3], away: [u8; 3]) -> [u8; 3] {
    let mut c = accent;
    for _ in 0..24 {
        if contrast(c, front) >= 3.0 {
            break;
        }
        c = mix(c, away, 0.08);
    }
    c
}

/// Colours for drawing on a theme's own background. The frames are always the
/// same greys, fading away from the front one; only the C takes the accent.
pub fn themed(accent: [u8; 3], dark: bool) -> Colors {
    let (front, mid, back, s) = if dark {
        (WHITE, [0x9b, 0x9b, 0xa1], [0x4a, 0x4a, 0x50], INK)
    } else {
        // The same fade the other way round, so it still shows on a pale theme.
        (
            [0x17, 0x17, 0x1a],
            [0x6e, 0x6e, 0x76],
            [0xb4, 0xb4, 0xbb],
            WHITE,
        )
    };
    // A white accent has no colour to lend, so the C matches the S.
    let c = if contrast(accent, WHITE) < 1.15 {
        s
    } else {
        letter(accent, front, if dark { INK } else { WHITE })
    };
    Colors {
        front,
        mid,
        back,
        s,
        c,
        rim: None,
    }
}

/// Colours for icons shown outside our own windows.
pub fn system(accent: [u8; 3]) -> Colors {
    Colors {
        rim: Some(INK),
        ..themed(accent, true)
    }
}

/// The accents the Discord status has a picture for, by file name in
/// `assets/discord`. Discord fetches those from the repository.
pub const SHARED_ART: &[(&str, [u8; 3])] = &[
    ("blue", [0x1f, 0x6b, 0xff]),
    ("sky", [0x4c, 0x8d, 0xff]),
    ("purple", [0x8b, 0x5c, 0xf6]),
    ("pink", [0xec, 0x48, 0x99]),
    ("rose", [0xe8, 0x45, 0x76]),
    ("red", [0xff, 0x45, 0x3a]),
    ("orange", [0xf2, 0x6a, 0x1f]),
    ("amber", [0xd9, 0x73, 0x1a]),
    ("yellow", [0xff, 0xd6, 0x0a]),
    ("green", [0x24, 0xa8, 0x62]),
    ("graphite", [0x26, 0xa6, 0x9a]),
    ("teal", [0x0b, 0x9c, 0xbd]),
    ("white", [0xff, 0xff, 0xff]),
];

/// The picture whose accent is closest to this one.
pub fn shared_art(accent: [u8; 3]) -> &'static str {
    let far = |c: &[u8; 3]| -> i32 {
        // Weighted the way the eye is: green most, blue least.
        [3, 4, 2]
            .iter()
            .zip(c.iter().zip(accent))
            .map(|(w, (a, b))| w * (i32::from(*a) - i32::from(b)).pow(2))
            .sum()
    };
    SHARED_ART
        .iter()
        .min_by_key(|(_, c)| far(c))
        .map_or("blue", |(name, _)| name)
}

/// What the front frame carries. The tick and the cross say how something
/// went and the bars that buffering is paused, with the same two frames
/// fading behind them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Glyph {
    #[default]
    Letters,
    Tick,
    Cross,
    Pause,
}

/// The colours a glyph is drawn in: mint when it worked, red when it did not,
/// amber while paused.
pub fn for_glyph(glyph: Glyph, c: Colors) -> Colors {
    match glyph {
        Glyph::Letters => c,
        Glyph::Tick => saved(c),
        Glyph::Cross => failed(c),
        Glyph::Pause => held(c),
    }
}

pub fn failed(mut c: Colors) -> Colors {
    c.front = [0xff, 0x4d, 0x55];
    c.mid = [0xb0, 0x35, 0x3c];
    c.back = [0x6a, 0x21, 0x26];
    c.s = INK;
    c.c = INK;
    c
}

pub fn held(mut c: Colors) -> Colors {
    c.front = [0xff, 0xae, 0x1f];
    c.mid = [0xb3, 0x78, 0x14];
    c.back = [0x6c, 0x48, 0x0c];
    c.s = INK;
    c.c = INK;
    c
}

pub fn paused(mut c: Colors) -> Colors {
    c.front = [0x9a, 0x9a, 0xa2];
    c.mid = [0x6a, 0x6a, 0x72];
    c.back = [0x45, 0x45, 0x4c];
    c.s = INK;
    c.c = INK;
    c
}

pub fn saved(mut c: Colors) -> Colors {
    c.front = [0x5e, 0xe6, 0xa8];
    c.mid = [0x3c, 0x9d, 0x73];
    c.back = [0x27, 0x5e, 0x46];
    c.s = INK;
    c.c = INK;
    c
}

#[derive(Clone, Copy)]
struct Frame {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
}

impl Frame {
    const fn new(x: f32, y: f32, w: f32, h: f32, r: f32) -> Self {
        Self { x, y, w, h, r }
    }

    /// Signed distance: negative inside.
    fn distance(&self, px: f32, py: f32) -> f32 {
        let (hw, hh) = (self.w / 2.0, self.h / 2.0);
        let qx = (px - self.x - hw).abs() - (hw - self.r);
        let qy = (py - self.y - hh).abs() - (hh - self.r);
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - self.r
    }
}

struct Shape {
    /// Back to front, the last one carries the letters.
    frames: &'static [Frame],
    centre: (f32, f32),
    scale: f32,
    stroke: f32,
    /// Width of the square of the design that fills the image.
    span: f32,
}

const FULL: Shape = Shape {
    frames: &[
        Frame::new(27.0, 15.0, 64.0, 52.0, 11.0),
        Frame::new(18.0, 24.0, 64.0, 52.0, 11.0),
        Frame::new(9.0, 33.0, 64.0, 52.0, 11.0),
    ],
    centre: (41.0, 59.0),
    scale: 0.66,
    stroke: 10.8,
    span: 85.0,
};

const TINY: Shape = Shape {
    frames: &[Frame::new(5.0, 13.0, 90.0, 74.0, 15.0)],
    centre: (50.0, 50.0),
    scale: 0.98,
    stroke: 13.0,
    span: 92.0,
};

/// Both frames stay behind the front one wherever there is room for them,
/// the taskbar and tray included. Only the very smallest sizes drop them.
fn shape(px: u32) -> &'static Shape {
    if px >= 22 {
        &FULL
    } else {
        &TINY
    }
}

/// Distance to a circular arc running clockwise (on screen) from `from` to
/// `to`, in degrees.
fn arc_distance(p: (f32, f32), c: (f32, f32), r: f32, from: f32, to: f32) -> f32 {
    let (dx, dy) = (p.0 - c.0, p.1 - c.1);
    let angle = dy.atan2(dx).to_degrees();
    let turned = (angle - from).rem_euclid(360.0);
    if turned <= to - from {
        return (dx.hypot(dy) - r).abs();
    }
    let end = |deg: f32| {
        let a = deg.to_radians();
        (p.0 - c.0 - r * a.cos()).hypot(p.1 - c.1 - r * a.sin())
    };
    end(from).min(end(to))
}

const GAP: f32 = 1.5;
const RIM: f32 = 2.6;

type Point = (f32, f32);
type Line = (Point, Point);

fn segment_distance(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// The ink on the front frame at `p`, in the letters' own coordinates.
fn ink(glyph: Glyph, c: &Colors, p: (f32, f32), stroke: f32) -> Option<[u8; 3]> {
    let half = stroke / 2.0;
    let lines: &[Line] = match glyph {
        Glyph::Letters => {
            if arc_distance(p, (27.0, 39.0), 11.0, 90.0, 330.0) <= half
                || arc_distance(p, (27.0, 61.0), 11.0, 270.0, 510.0) <= half
            {
                return Some(c.s);
            }
            return (arc_distance(p, (70.0, 50.0), 22.0, 40.0, 320.0) <= half).then_some(c.c);
        }
        Glyph::Tick => &[((29.0, 51.0), (45.0, 67.0)), ((45.0, 67.0), (76.0, 34.0))],
        Glyph::Cross => &[((35.0, 33.0), (69.0, 67.0)), ((69.0, 33.0), (35.0, 67.0))],
        Glyph::Pause => &[((41.0, 35.0), (41.0, 65.0)), ((63.0, 35.0), (63.0, 65.0))],
    };
    // A single sign reads better a little heavier than the two letters.
    lines
        .iter()
        .any(|&(a, b)| segment_distance(p, a, b) <= half * 1.15)
        .then_some(c.s)
}

fn sample(s: &Shape, c: &Colors, glyph: Glyph, x: f32, y: f32) -> Option<[u8; 3]> {
    let top = s.frames.len() - 1;
    for (i, f) in s.frames.iter().enumerate().rev() {
        let d = f.distance(x, y);
        // Greys are picked from the front backwards.
        let fill = match top - i {
            0 => c.front,
            1 => c.mid,
            _ => c.back,
        };
        if d <= -GAP / 2.0 {
            if i == top {
                // Into the letters' own coordinates.
                let lx = (x - s.centre.0) / s.scale + 52.2;
                let ly = (y - s.centre.1) / s.scale + 50.0;
                if let Some(ink) = ink(glyph, c, (lx, ly), s.stroke) {
                    return Some(ink);
                }
            }
            return Some(fill);
        }
        if d <= GAP {
            return c.rim;
        }
    }
    let rim = c.rim?;
    s.frames
        .iter()
        .any(|f| f.distance(x, y) <= RIM)
        .then_some(rim)
}

/// Straight (not premultiplied) RGBA, `px` by `px`.
pub fn render(px: u32, colors: &Colors) -> Vec<u8> {
    draw(px, shape(px), colors, Glyph::Letters)
}

/// The mark carrying a tick, a cross or the pause bars.
pub fn render_glyph(px: u32, colors: &Colors, glyph: Glyph) -> Vec<u8> {
    draw(px, shape(px), colors, glyph)
}

fn draw(px: u32, s: &Shape, colors: &Colors, glyph: Glyph) -> Vec<u8> {
    const SS: u32 = 4;
    let unit = s.span / px as f32;
    let origin = 50.0 - s.span / 2.0;
    let mut out = vec![0u8; (px * px * 4) as usize];
    for (i, dst) in out.chunks_mut(4).enumerate() {
        let (ix, iy) = (i as u32 % px, i as u32 / px);
        let (mut sum, mut hits) = ([0u32; 3], 0u32);
        for sy in 0..SS {
            for sx in 0..SS {
                let x = origin + (ix as f32 + (sx as f32 + 0.5) / SS as f32) * unit;
                let y = origin + (iy as f32 + (sy as f32 + 0.5) / SS as f32) * unit;
                if let Some(c) = sample(s, colors, glyph, x, y) {
                    for k in 0..3 {
                        sum[k] += c[k] as u32;
                    }
                    hits += 1;
                }
            }
        }
        if let Some(n) = std::num::NonZeroU32::new(hits) {
            for k in 0..3 {
                dst[k] = (sum[k] / n) as u8;
            }
            dst[3] = (hits * 255 / (SS * SS)) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLUE: [u8; 3] = [0x1f, 0x6b, 0xff];

    fn at(img: &[u8], px: u32, fx: f32, fy: f32) -> [u8; 4] {
        let i = ((fy * px as f32) as u32 * px + (fx * px as f32) as u32) as usize * 4;
        [img[i], img[i + 1], img[i + 2], img[i + 3]]
    }

    #[test]
    fn there_is_no_background() {
        for px in [16, 32, 256] {
            let img = render(px, &themed(BLUE, true));
            assert_eq!(at(&img, px, 0.0, 0.0)[3], 0, "{px}");
        }
    }

    #[test]
    fn only_the_c_follows_the_accent() {
        let blue = themed(BLUE, true);
        let orange = themed([0xf2, 0x6a, 0x1f], true);
        assert_ne!(blue.c, orange.c);
        assert_eq!(
            (blue.front, blue.mid, blue.back, blue.s),
            (orange.front, orange.mid, orange.back, orange.s)
        );
    }

    #[test]
    fn the_letter_reads_on_the_front_frame_for_any_accent() {
        for accent in [BLUE, [0x5e, 0xe6, 0xa8], WHITE, [0, 0, 0], INK] {
            for dark in [true, false] {
                let c = themed(accent, dark);
                assert!(contrast(c.c, c.front) >= 3.0, "{accent:?} {dark}");
            }
        }
    }

    #[test]
    fn a_tick_and_a_cross_keep_both_frames_behind_them() {
        for glyph in [Glyph::Tick, Glyph::Cross, Glyph::Pause] {
            let c = for_glyph(glyph, themed(BLUE, true));
            let img = render_glyph(24, &c, glyph);
            let seen = |want: [u8; 3]| img.chunks(4).any(|p| p[3] == 255 && p[..3] == want);
            assert!(seen(c.front) && seen(c.mid) && seen(c.back), "{glyph:?}");
            assert!(seen(c.s), "{glyph:?}");
        }
        let c = themed(BLUE, true);
        assert_ne!(
            render_glyph(64, &c, Glyph::Tick),
            render_glyph(64, &c, Glyph::Cross)
        );
    }

    /// Writes the icon sizes as raw RGBA when SC_ICON_DUMP names a folder;
    /// `assets/make-icon.py` packs them.
    #[test]
    fn dump_icons() {
        let Some(dir) = std::env::var_os("SC_ICON_DUMP").map(std::path::PathBuf::from) else {
            return;
        };
        for px in [16, 20, 24, 32, 40, 48, 64, 128, 256] {
            let img = render(px, &system(BLUE));
            std::fs::write(dir.join(format!("{px}.rgba")), img).unwrap();
        }
    }

    #[test]
    fn dump_shared_art() {
        let Some(dir) = std::env::var_os("SC_ART_DUMP").map(std::path::PathBuf::from) else {
            return;
        };
        for (name, accent) in SHARED_ART {
            let img = render(840, &system(*accent));
            std::fs::write(dir.join(format!("{name}.rgba")), img).unwrap();
        }
        let grey = render(840, &paused(system(BLUE)));
        std::fs::write(dir.join("paused.rgba"), grey).unwrap();
    }

    #[test]
    fn every_accent_finds_its_closest_picture() {
        for (name, accent) in SHARED_ART {
            assert_eq!(shared_art(*accent), *name);
        }
        assert_eq!(shared_art([0xee, 0x4a, 0x9b]), "pink");
        assert_eq!(shared_art([0x10, 0x60, 0xf0]), "blue");
    }

    #[test]
    fn both_back_frames_show_on_the_taskbar_and_tray() {
        for px in [24, 32, 64, 256] {
            let c = system(BLUE);
            let img = render(px, &c);
            let seen = |want: [u8; 3]| img.chunks(4).any(|p| p[3] == 255 && p[..3] == want);
            assert!(seen(c.mid) && seen(c.back), "{px}");
        }
        assert_eq!(shape(16).frames.len(), 1);
    }
}
