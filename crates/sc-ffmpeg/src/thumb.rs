use crate::{err, Error, Result};
use ffmpeg_next as ff;
use std::path::Path;

pub fn thumbnail(path: &Path, max_width: u32) -> Result<(u32, u32, Vec<u8>)> {
    match decode(path, max_width, Target::Quarter) {
        Ok(t) => Ok(t),
        Err(_) => decode(path, max_width, Target::First),
    }
}

pub fn frame_at(path: &Path, secs: f64, max_width: u32) -> Result<(u32, u32, Vec<u8>)> {
    match decode(path, max_width, Target::At(secs.max(0.0))) {
        Ok(t) => Ok(t),
        Err(_) => decode(path, max_width, Target::First),
    }
}

/// A wait between frames that only a screen standing still makes.
pub(crate) const STILL: f64 = 0.05;

#[derive(Clone, Copy)]
enum Target {
    First,
    Quarter,
    At(f64),
}

fn decode(path: &Path, max_width: u32, target: Target) -> Result<(u32, u32, Vec<u8>)> {
    crate::init()?;
    let mut ictx = crate::input::open_input(path).map_err(err)?;
    let (index, params, tb) = {
        let stream = ictx
            .streams()
            .best(ff::media::Type::Video)
            .ok_or_else(|| Error::Ffmpeg("there is no video in that file".into()))?;
        let r = stream.time_base();
        (
            stream.index(),
            stream.parameters(),
            r.numerator() as f64 / r.denominator().max(1) as f64,
        )
    };
    let mut decoder = ff::codec::context::Context::from_parameters(params)
        .map_err(err)?
        .decoder()
        .video()
        .map_err(err)?;

    let (seek_us, want_secs) = match target {
        Target::First => (None, None),
        Target::Quarter => (Some(ictx.duration() / 4), None),
        Target::At(s) => (Some((s * ff::ffi::AV_TIME_BASE as f64) as i64), Some(s)),
    };
    if let Some(t) = seek_us.filter(|t| *t > 0) {
        let _ = ictx.seek(t, ..t);
    }

    let mut frame = ff::frame::Video::empty();
    let mut before = ff::frame::Video::empty();
    let (mut got, mut passed) = (false, false);
    let mut decoded = 0u32;
    let from = |f: &ff::frame::Video, secs: f64| f.pts().is_none_or(|p| p as f64 * tb >= secs);
    let wanted = |f: &ff::frame::Video| want_secs.is_none_or(|s| from(f, s - 0.001));
    'packets: for (stream, packet) in ictx.packets() {
        if stream.index() != index || decoder.send_packet(&packet).is_err() {
            continue;
        }
        while decoder.receive_frame(&mut frame).is_ok() {
            decoded += 1;
            if wanted(&frame) || decoded > 900 {
                got = true;
                break 'packets;
            }
            std::mem::swap(&mut frame, &mut before);
            passed = true;
        }
    }
    if !got {
        let _ = decoder.send_eof();
        while decoder.receive_frame(&mut frame).is_ok() {
            got = wanted(&frame);
            if got {
                break;
            }
            std::mem::swap(&mut frame, &mut before);
            passed = true;
        }
    }
    // On a still screen a frame is shown until long after its own time.
    if passed && (!got || want_secs.is_some_and(|s| from(&frame, s + STILL))) {
        std::mem::swap(&mut frame, &mut before);
        got = true;
    }
    if !got {
        return Err(Error::Ffmpeg("that video could not be read".into()));
    }

    let (sw, sh) = (frame.width(), frame.height());
    let tw = max_width.min(sw).max(2) & !1;
    let th = ((sh as u64 * tw as u64 / sw.max(1) as u64) as u32).max(2) & !1;
    let mut scaler = ff::software::scaling::Context::get(
        frame.format(),
        sw,
        sh,
        ff::format::Pixel::RGB24,
        tw,
        th,
        ff::software::scaling::Flags::BILINEAR,
    )
    .map_err(err)?;
    let mut rgb = ff::frame::Video::empty();
    scaler.run(&frame, &mut rgb).map_err(err)?;

    let stride = rgb.stride(0);
    let data = rgb.data(0);
    let mut out = Vec::with_capacity((tw * th * 3) as usize);
    for row in 0..th as usize {
        out.extend_from_slice(&data[row * stride..row * stride + tw as usize * 3]);
    }
    Ok((tw, th, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_an_error() {
        assert!(thumbnail(Path::new("no-such-file.mp4"), 320).is_err());
        assert!(frame_at(Path::new("no-such-file.mp4"), 3.0, 320).is_err());
    }

    #[test]
    fn a_still_screen_shows_the_frame_it_stands_on() {
        let dir = std::env::temp_dir().join(format!("sc-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip.mp4");
        if !crate::sample::make_still_clip(&clip) {
            return;
        }
        let at = |secs| crate::sample::brightness(&clip, secs);
        assert!(at(0.5) < 60.0, "{}", at(0.5));
        assert!(at(1.02) > 180.0, "{}", at(1.02));
        assert!(at(1.9) > 180.0, "past the last frame: {}", at(1.9));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
