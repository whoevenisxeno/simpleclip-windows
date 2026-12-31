use crate::thumb::STILL;
use crate::{err, Error, Result};
use crossbeam_channel::{bounded, Receiver, SendTimeoutError, Sender};
use ffmpeg_next as ff;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const AUDIO_RATE: u32 = 48_000;

pub struct VideoFrame {
    pub pts: f64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

fn send<T>(tx: &Sender<T>, mut item: T, stop: &AtomicBool) -> bool {
    loop {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        match tx.send_timeout(item, Duration::from_millis(40)) {
            Ok(()) => return true,
            Err(SendTimeoutError::Timeout(back)) => item = back,
            Err(SendTimeoutError::Disconnected(_)) => return false,
        }
    }
}

pub struct MediaInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub audio_streams: usize,
}

pub fn media_info(path: &Path) -> Result<MediaInfo> {
    crate::init()?;
    let ictx = crate::input::open_input(path).map_err(err)?;
    let v = ictx
        .streams()
        .best(ff::media::Type::Video)
        .ok_or_else(|| Error::Ffmpeg("there is no video in that file".into()))?;
    let dec = ff::codec::context::Context::from_parameters(v.parameters())
        .map_err(err)?
        .decoder()
        .video()
        .map_err(err)?;
    Ok(MediaInfo {
        duration: ictx.duration() as f64 / ff::ffi::AV_TIME_BASE as f64,
        width: dec.width(),
        height: dec.height(),
        audio_streams: ictx
            .streams()
            .filter(|s| s.parameters().medium() == ff::media::Type::Audio)
            .count(),
    })
}

pub fn spawn_video(
    path: &Path,
    start: f64,
    max_width: u32,
    stop: Arc<AtomicBool>,
) -> Receiver<VideoFrame> {
    let (tx, rx) = bounded(4);
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = std::panic::catch_unwind(|| {
            let _ = run_video(&path, start, max_width, &tx, &stop);
        });
    });
    rx
}

fn run_video(
    path: &PathBuf,
    start: f64,
    max_width: u32,
    tx: &Sender<VideoFrame>,
    stop: &AtomicBool,
) -> Result<()> {
    crate::init()?;
    let mut ictx = crate::input::open_input(path.as_ref()).map_err(err)?;
    let (index, params, tb, offset) = {
        let s = ictx
            .streams()
            .best(ff::media::Type::Video)
            .ok_or_else(|| Error::Ffmpeg("there is no video in that file".into()))?;
        let r = s.time_base();
        let tb = r.numerator() as f64 / r.denominator().max(1) as f64;
        let off = if s.start_time() > 0 {
            s.start_time() as f64 * tb
        } else {
            0.0
        };
        (s.index(), s.parameters(), tb, off)
    };
    let mut context = ff::codec::context::Context::from_parameters(params).map_err(err)?;
    // One core can't keep up with 1080p60 HEVC, and the picture fell behind the sound.
    context.set_threading(ff::codec::threading::Config {
        kind: ff::codec::threading::Type::Frame,
        count: std::thread::available_parallelism().map_or(4, |n| n.get().min(8)),
    });
    let mut decoder = context.decoder().video().map_err(err)?;
    if start > 0.05 {
        let t = ((start + offset) * ff::ffi::AV_TIME_BASE as f64) as i64;
        let _ = ictx.seek(t, ..t);
    }

    let (sw, sh) = (decoder.width(), decoder.height());
    let tw = max_width.min(sw).max(2) & !1;
    let th = ((sh as u64 * tw as u64 / sw.max(1) as u64) as u32).max(2) & !1;
    let mut scaler: Option<ff::software::scaling::Context> = None;

    let mut frame = ff::frame::Video::empty();
    let mut rgba = ff::frame::Video::empty();
    let time_of = |frame: &ff::frame::Video| {
        frame
            .pts()
            .map(|p| p as f64 * tb - offset)
            .unwrap_or(start)
            .max(0.0)
    };
    let mut emit = |frame: &ff::frame::Video, pts: f64| -> Result<bool> {
        if scaler.is_none() {
            scaler = Some(
                ff::software::scaling::Context::get(
                    frame.format(),
                    frame.width(),
                    frame.height(),
                    ff::format::Pixel::RGBA,
                    tw,
                    th,
                    ff::software::scaling::Flags::BILINEAR,
                )
                .map_err(err)?,
            );
        }
        scaler
            .as_mut()
            .unwrap()
            .run(frame, &mut rgba)
            .map_err(err)?;
        let stride = rgba.stride(0);
        let data = rgba.data(0);
        let mut out = Vec::with_capacity((tw * th * 4) as usize);
        for row in 0..th as usize {
            out.extend_from_slice(&data[row * stride..row * stride + tw as usize * 4]);
        }
        Ok(send(
            tx,
            VideoFrame {
                pts,
                width: tw,
                height: th,
                rgba: out,
            },
            stop,
        ))
    };

    let mut earlier = ff::frame::Video::empty();
    let (mut sent, mut passed) = (false, false);
    let mut take = |frame: &mut ff::frame::Video| -> Result<bool> {
        let pts = time_of(frame);
        if pts + 0.001 < start {
            std::mem::swap(frame, &mut earlier);
            passed = true;
            return Ok(true);
        }
        // Until the next frame of a still scene, the one before it is on show.
        if passed && !sent && pts > start + STILL && !emit(&earlier, start)? {
            return Ok(false);
        }
        sent = true;
        emit(frame, pts)
    };
    for (stream, packet) in ictx.packets() {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if stream.index() != index || decoder.send_packet(&packet).is_err() {
            continue;
        }
        while decoder.receive_frame(&mut frame).is_ok() {
            if !take(&mut frame)? {
                return Ok(());
            }
        }
    }
    let _ = decoder.send_eof();
    while decoder.receive_frame(&mut frame).is_ok() {
        if !take(&mut frame)? {
            return Ok(());
        }
    }
    if passed && !sent {
        emit(&earlier, start)?;
    }
    Ok(())
}

pub fn spawn_audio(
    path: &Path,
    start: f64,
    nth: usize,
    stop: Arc<AtomicBool>,
) -> Receiver<Vec<f32>> {
    let (tx, rx) = bounded(24);
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = std::panic::catch_unwind(|| {
            let _ = run_audio(&path, start, nth, &tx, &stop);
        });
    });
    rx
}

fn run_audio(
    path: &PathBuf,
    start: f64,
    nth: usize,
    tx: &Sender<Vec<f32>>,
    stop: &AtomicBool,
) -> Result<()> {
    crate::init()?;
    let mut ictx = crate::input::open_input(path.as_ref()).map_err(err)?;
    // Counted from the picture, so sound that starts after it stays late.
    let offset = ictx
        .streams()
        .best(ff::media::Type::Video)
        .filter(|v| v.start_time() > 0)
        .map_or(0.0, |v| v.start_time() as f64 * f64::from(v.time_base()));
    let (index, params, tb) = {
        let Some(s) = ictx
            .streams()
            .filter(|s| s.parameters().medium() == ff::media::Type::Audio)
            .nth(nth)
        else {
            return Ok(());
        };
        let r = s.time_base();
        let tb = r.numerator() as f64 / r.denominator().max(1) as f64;
        (s.index(), s.parameters(), tb)
    };
    let mut decoder = ff::codec::context::Context::from_parameters(params)
        .map_err(err)?
        .decoder()
        .audio()
        .map_err(err)?;
    if start > 0.05 {
        let t = ((start + offset) * ff::ffi::AV_TIME_BASE as f64) as i64;
        let _ = ictx.seek(t, ..t);
    }

    let mut resampler: Option<ff::software::resampling::Context> = None;
    let mut frame = ff::frame::Audio::empty();
    let mut out = ff::frame::Audio::empty();

    let mut begun = false;
    let mut handle = |frame: &mut ff::frame::Audio| -> Result<bool> {
        let pts = frame.pts().map(|p| p as f64 * tb - offset);
        if pts.is_some_and(|p| p + frame.samples() as f64 / frame.rate().max(1) as f64 <= start) {
            return Ok(true);
        }
        if !begun {
            begun = true;
            let wait = pts.map_or(0.0, |p| p - start).max(0.0);
            let mut quiet = (wait * AUDIO_RATE as f64).round() as usize * 2;
            while quiet > 0 {
                let n = quiet.min(AUDIO_RATE as usize);
                if !send(tx, vec![0.0; n], stop) {
                    return Ok(false);
                }
                quiet -= n;
            }
        }
        if frame.channel_layout().is_empty() {
            frame.set_channel_layout(ff::ChannelLayout::default(frame.channels() as i32));
        }
        if resampler.is_none() {
            resampler = Some(
                ff::software::resampling::Context::get(
                    frame.format(),
                    frame.channel_layout(),
                    frame.rate(),
                    ff::format::Sample::F32(ff::format::sample::Type::Packed),
                    ff::ChannelLayout::STEREO,
                    AUDIO_RATE,
                )
                .map_err(err)?,
            );
        }
        resampler
            .as_mut()
            .unwrap()
            .run(frame, &mut out)
            .map_err(err)?;
        let n = out.samples() * 2;
        if n == 0 {
            return Ok(true);
        }
        let bytes = &out.data(0)[..n * 4];
        let chunk: Vec<f32> = (0..n)
            .map(|i| {
                f32::from_le_bytes([
                    bytes[i * 4],
                    bytes[i * 4 + 1],
                    bytes[i * 4 + 2],
                    bytes[i * 4 + 3],
                ])
            })
            .collect();
        Ok(send(tx, chunk, stop))
    };

    for (stream, packet) in ictx.packets() {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if stream.index() != index || decoder.send_packet(&packet).is_err() {
            continue;
        }
        while decoder.receive_frame(&mut frame).is_ok() {
            if !handle(&mut frame)? {
                return Ok(());
            }
        }
    }
    let _ = decoder.send_eof();
    while decoder.receive_frame(&mut frame).is_ok() {
        if !handle(&mut frame)? {
            return Ok(());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::make_clip;

    #[test]
    fn seeking_past_the_last_frame_still_shows_it() {
        let dir = std::env::temp_dir().join(format!("sc-player-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip.mp4");
        if !make_clip(&clip, 2, 320, 180, false) {
            return;
        }
        let frames = |start| -> Vec<VideoFrame> {
            spawn_video(&clip, start, 320, Arc::new(AtomicBool::new(false)))
                .iter()
                .collect()
        };
        let last = frames(1.99);
        assert_eq!(last.len(), 1);
        assert_eq!((last[0].pts, last[0].width), (1.99, 320));
        assert!(last[0].rgba[0] > 180, "{}", last[0].rgba[0]);
        assert_eq!(frames(1.9).len(), 3);
        let still = dir.join("still.mp4");
        assert!(crate::sample::make_still_clip(&still));
        let shown: Vec<_> = spawn_video(&still, 0.5, 320, Arc::new(AtomicBool::new(false)))
            .iter()
            .map(|f| (f.pts, f.rgba[0] > 100))
            .collect();
        assert_eq!(shown, [(0.5, false), (1.0, true)]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
