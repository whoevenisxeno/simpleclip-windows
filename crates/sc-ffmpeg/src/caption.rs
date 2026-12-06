use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use sc_core::edit::Caption;

static FONT: &[u8] = include_bytes!("../../../assets/fonts/Geist-600.ttf");

/// A caption drawn to straight RGBA, ready to be stamped on a picture or shown as a texture.
pub struct Bitmap {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

fn font() -> Option<FontRef<'static>> {
    FontRef::try_from_slice(FONT).ok()
}

fn width_of<F: Font>(f: &ab_glyph::PxScaleFont<&F>, line: &str) -> f32 {
    let mut w = 0.0;
    let mut prev = None;
    for ch in line.chars() {
        let id = f.glyph_id(ch);
        if let Some(p) = prev {
            w += f.kern(p, id);
        }
        w += f.h_advance(id);
        prev = Some(id);
    }
    w
}

fn wrap<F: Font>(f: &ab_glyph::PxScaleFont<&F>, text: &str, max: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.lines() {
        let mut cur = String::new();
        for word in para.split_whitespace() {
            let next = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if !cur.is_empty() && width_of(f, &next) > max {
                lines.push(std::mem::take(&mut cur));
                cur = word.to_string();
            } else {
                cur = next;
            }
        }
        lines.push(cur);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

/// Draws the caption for a picture of `frame_h` pixels high, wrapped inside `frame_w`.
pub fn bitmap(c: &Caption, frame_w: usize, frame_h: usize) -> Option<Bitmap> {
    if c.text.trim().is_empty() || frame_w < 8 || frame_h < 8 {
        return None;
    }
    let font = font()?;
    let px = (c.size * frame_h as f32).max(8.0);
    let scaled = font.as_scaled(PxScale::from(px));
    let pad = (px * 0.35).round();
    let max_text = (frame_w as f32 * 0.92 - pad * 2.0).max(px);
    let lines = wrap(&scaled, &c.text, max_text);
    if lines.is_empty() {
        return None;
    }
    let line_h = (scaled.ascent() - scaled.descent() + scaled.line_gap()).ceil();
    let widest = lines
        .iter()
        .map(|l| width_of(&scaled, l))
        .fold(0.0f32, f32::max);
    let shadow = (px * 0.06).ceil().max(1.0);
    let w = (widest + pad * 2.0 + shadow).ceil() as usize;
    let h = (line_h * lines.len() as f32 + pad * 2.0 + shadow).ceil() as usize;
    let (w, h) = (w.max(2) & !1, h.max(2) & !1);
    let mut rgba = vec![0u8; w * h * 4];
    if c.boxed {
        let r = (px * 0.25).round().max(2.0);
        for y in 0..h {
            for x in 0..w {
                let dx = (r - x as f32).max(x as f32 - (w as f32 - 1.0 - r)).max(0.0);
                let dy = (r - y as f32).max(y as f32 - (h as f32 - 1.0 - r)).max(0.0);
                let d = (dx * dx + dy * dy).sqrt();
                let a = (r + 0.5 - d).clamp(0.0, 1.0);
                let i = (y * w + x) * 4;
                rgba[i + 3] = (a * 150.0) as u8;
            }
        }
    }
    let layer = |dx: f32, dy: f32, color: [u8; 3], strength: f32, rgba: &mut Vec<u8>| {
        for (n, line) in lines.iter().enumerate() {
            let lw = width_of(&scaled, line);
            let mut x = pad + (widest - lw) / 2.0 + dx;
            let base = pad + n as f32 * line_h + scaled.ascent() + dy;
            let mut prev = None;
            for ch in line.chars() {
                let id = scaled.glyph_id(ch);
                if let Some(p) = prev {
                    x += scaled.kern(p, id);
                }
                let glyph = id.with_scale_and_position(scaled.scale(), ab_glyph::point(x, base));
                x += scaled.h_advance(id);
                prev = Some(id);
                let Some(out) = font.outline_glyph(glyph) else {
                    continue;
                };
                let b = out.px_bounds();
                out.draw(|gx, gy, cov| {
                    let px_x = b.min.x as i32 + gx as i32;
                    let px_y = b.min.y as i32 + gy as i32;
                    if px_x < 0 || px_y < 0 || px_x as usize >= w || px_y as usize >= h {
                        return;
                    }
                    let i = (px_y as usize * w + px_x as usize) * 4;
                    let a = (cov * strength).clamp(0.0, 1.0);
                    let under = rgba[i + 3] as f32 / 255.0;
                    let out_a = a + under * (1.0 - a);
                    if out_a <= 0.0 {
                        return;
                    }
                    for k in 0..3 {
                        let c = color[k] as f32 * a + rgba[i + k] as f32 * under * (1.0 - a);
                        rgba[i + k] = (c / out_a).round().clamp(0.0, 255.0) as u8;
                    }
                    rgba[i + 3] = (out_a * 255.0).round() as u8;
                });
            }
        }
    };
    if !c.boxed {
        layer(shadow, shadow, [0, 0, 0], 0.7, &mut rgba);
    }
    layer(0.0, 0.0, c.color, 1.0, &mut rgba);
    Some(Bitmap {
        width: w,
        height: h,
        rgba,
    })
}

/// Top left corner of the caption's bitmap inside a picture of the given size.
pub fn origin(c: &Caption, b: &Bitmap, frame_w: usize, frame_h: usize) -> (i64, i64) {
    let x = (c.x * frame_w as f32 - b.width as f32 / 2.0).round() as i64;
    let y = (c.y * frame_h as f32 - b.height as f32 / 2.0).round() as i64;
    (
        x.clamp(0, (frame_w as i64 - b.width as i64).max(0)),
        y.clamp(0, (frame_h as i64 - b.height as i64).max(0)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caption_draws_some_opaque_pixels_and_fits_the_frame() {
        let c = Caption::new(0.0, 1.0);
        let b = bitmap(&c, 640, 360).unwrap();
        assert!(b.width <= 640 && b.height <= 360);
        assert!(b.rgba.chunks(4).any(|p| p[3] > 200));
        let (x, y) = origin(&c, &b, 640, 360);
        assert!(x >= 0 && y >= 0);
        assert!(x as usize + b.width <= 640 && y as usize + b.height <= 360);
    }

    #[test]
    fn long_text_wraps_into_more_lines_instead_of_overflowing() {
        let mut c = Caption::new(0.0, 1.0);
        c.text = "word ".repeat(60);
        let b = bitmap(&c, 640, 360).unwrap();
        assert!(b.width <= 640);
        assert!(b.height > bitmap(&Caption::new(0.0, 1.0), 640, 360).unwrap().height);
    }

    #[test]
    fn blank_text_draws_nothing() {
        let mut c = Caption::new(0.0, 1.0);
        c.text = "  ".into();
        assert!(bitmap(&c, 640, 360).is_none());
    }
}
