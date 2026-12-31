use crate::{err, AacEncoder, Encoder, Error, Mp4Muxer, Result};
use ffmpeg_next as ff;
use sc_core::audio::{AudioBuffer, AudioRole};
use sc_core::compress::CompressOptions;
use sc_core::encode::EncodedPacket;
use sc_core::time::Timestamp;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;

const AUDIO_RATE: u32 = 48_000;
const AUDIO_KBPS: u32 = 96;
const HEADROOM: f64 = 0.93;
const MIN_BPP: f64 = 0.055;
const MIN_FPS: u32 = 5;

#[derive(Debug)]
pub struct Compressed {
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_kbps: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub secs: f64,
    pub has_audio: bool,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompressPlan {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_kbps: u32,
    pub audio_kbps: u32,
}

/// The rate a clip was recorded at. The average is no use: a still screen holds
/// few frames, so it is read from how closely frames follow when things move.
pub fn source_fps(path: &Path) -> Result<u32> {
    crate::init()?;
    let mut ictx = crate::input::open_input(path).map_err(err)?;
    let (index, tick, average) = {
        let s = ictx
            .streams()
            .best(ff::media::Type::Video)
            .ok_or_else(|| Error::Ffmpeg("there is no video in that file".into()))?;
        let (tb, r) = (s.time_base(), s.avg_frame_rate());
        let average = if r.denominator() > 0 {
            r.numerator() as f64 / r.denominator() as f64
        } else {
            30.0
        };
        (
            s.index(),
            tb.numerator() as f64 / tb.denominator().max(1) as f64,
            average,
        )
    };
    let times: Vec<f64> = ictx
        .packets()
        .filter(|(s, _)| s.index() == index)
        .filter_map(|(_, p)| p.pts())
        .take(20_000)
        .map(|t| t as f64 * tick)
        .collect();
    let fps = moving_rate(times).unwrap_or(average);
    Ok((fps.round() as u32).clamp(10, 240))
}

/// The frame rate of the busiest half second among `times`, in seconds,
/// snapped to a usual rate when it is near one.
fn moving_rate(mut times: Vec<f64>) -> Option<f64> {
    const WINDOW: f64 = 0.5;
    const USUAL: [f64; 11] = [
        24.0, 25.0, 30.0, 48.0, 50.0, 60.0, 90.0, 120.0, 144.0, 165.0, 240.0,
    ];
    times.sort_by(f64::total_cmp);
    if times.last()? - times.first()? < WINDOW {
        return None;
    }
    let (mut most, mut from) = (0, 0);
    for (to, t) in times.iter().enumerate() {
        while t - times[from] >= WINDOW - 1e-4 {
            from += 1;
        }
        most = most.max(to + 1 - from);
    }
    let fps = most as f64 / WINDOW;
    let usual = USUAL
        .into_iter()
        .min_by(|a, b| (a - fps).abs().total_cmp(&(b - fps).abs()))?;
    Some(if (usual - fps).abs() <= usual * 0.08 {
        usual
    } else {
        fps
    })
}

pub fn source_facts(path: &Path) -> Result<Source> {
    let info = crate::media_info(path)?;
    Ok(Source {
        width: info.width,
        height: info.height,
        fps: source_fps(path)?,
        secs: info.duration,
        has_audio: info.audio_streams > 0,
        bytes: std::fs::metadata(path).map_err(Error::Io)?.len(),
    })
}

fn pick_size(w: u32, h: u32, fps: u32, video_kbps: f64, cap: Option<u32>) -> (u32, u32) {
    let limit = cap.map_or(h, |c| c.min(h));
    let mut heights = vec![h, 1080, 900, 720, 540, 480, 360];
    if let Some(c) = cap {
        heights.push(c);
    }
    heights.retain(|&x| x <= limit);
    heights.sort_unstable_by(|a, b| b.cmp(a));
    heights.dedup();
    for &oh in &heights {
        let ow = ((w as u64 * oh as u64 / h.max(1) as u64) as u32) & !1;
        let bpp = video_kbps * 1000.0 / (ow as f64 * oh as f64 * fps as f64);
        if bpp >= MIN_BPP {
            return (ow.max(2), (oh & !1).max(2));
        }
    }
    let oh = *heights.last().unwrap_or(&limit);
    (
        (((w as u64 * oh as u64 / h.max(1) as u64) as u32) & !1).max(2),
        (oh & !1).max(2),
    )
}

pub fn plan_compress(src: &Source, opts: &CompressOptions) -> CompressPlan {
    let fps = opts
        .max_fps
        .map_or(src.fps, |m| src.fps.min(m))
        .clamp(MIN_FPS, 240);
    let audio_kbps = if src.has_audio && !opts.mute {
        AUDIO_KBPS
    } else {
        0
    };
    let secs = src.secs.max(0.5);
    let mut video = ((opts.target_bytes() as f64 * 8.0 * HEADROOM) / secs / 1000.0
        - audio_kbps as f64)
        .max(120.0);
    let source_video = (src.bytes as f64 * 8.0 / secs / 1000.0 - audio_kbps as f64).max(120.0);
    video = video.min(source_video);
    let (width, height) = pick_size(src.width, src.height, fps, video, opts.max_height);
    CompressPlan {
        width,
        height,
        fps,
        video_kbps: video as u32,
        audio_kbps,
    }
}

/// Loudest sample in each `PEAK_SECS` slice of the clip's sound, 0 to 1. Empty without sound.
pub const PEAK_SECS: f64 = 0.02;

pub fn audio_peaks(path: &Path, tracks: usize) -> Vec<f32> {
    if tracks == 0 {
        return Vec::new();
    }
    let mix = decode_audio_mix(path, tracks);
    let per = (crate::AUDIO_RATE as f64 * PEAK_SECS) as usize * 2;
    mix.chunks(per.max(2))
        .map(|c| c.iter().fold(0.0f32, |m, v| m.max(v.abs())))
        .collect()
}

pub(crate) fn decode_audio_mix(path: &Path, tracks: usize) -> Vec<f32> {
    let stop = Arc::new(AtomicBool::new(false));
    let mut mix: Vec<f32> = Vec::new();
    for n in 0..tracks {
        let mut at = 0;
        for chunk in crate::spawn_audio(path, 0.0, n, stop.clone()) {
            let end = at + chunk.len();
            if mix.len() < end {
                mix.resize(end, 0.0);
            }
            for (m, v) in mix[at..end].iter_mut().zip(&chunk) {
                *m += *v;
            }
            at = end;
        }
    }
    for m in &mut mix {
        *m = m.clamp(-1.0, 1.0);
    }
    mix
}

struct Pass<'a> {
    enc: Encoder,
    mux: Mp4Muxer,
    aac: Option<AacEncoder>,
    audio: &'a [f32],
    audio_pos: usize,
    first: Option<f64>,
    /// The newest packet, kept back because the last one is written differently.
    held: Option<EncodedPacket>,
    last_ns: i64,
    frame_ns: i64,
}

impl Pass<'_> {
    fn video_frame(&mut self, (pts, nv12): (f64, Vec<u8>)) -> Result<()> {
        let first = *self.first.get_or_insert(pts);
        let ns = (((pts - first).max(0.0)) * 1e9) as i64;
        let ns = ns.max(self.last_ns + 1);
        self.last_ns = ns;
        let made = self.enc.push_nv12(&nv12, ns)?;
        self.write_video(made)?;
        self.feed_audio(ns as f64 / 1e9 + 0.1)
    }

    fn write_video(&mut self, made: Vec<EncodedPacket>) -> Result<()> {
        for p in made {
            if let Some(before) = self.held.replace(p) {
                self.mux.write(&before)?;
            }
        }
        Ok(())
    }

    fn feed_audio(&mut self, until: f64) -> Result<()> {
        let Some(aac) = self.aac.as_mut() else {
            return Ok(());
        };
        let chunk = 1024 * 2;
        while self.audio_pos < self.audio.len() {
            let t = (self.audio_pos / 2) as f64 / AUDIO_RATE as f64;
            if t > until {
                break;
            }
            let end = (self.audio_pos + chunk).min(self.audio.len());
            let buf = AudioBuffer {
                role: AudioRole::Desktop,
                sample_rate: AUDIO_RATE,
                channels: 2,
                timestamp: Timestamp::from_nanos((t * 1e9) as i64),
                samples: self.audio[self.audio_pos..end].to_vec(),
            };
            self.audio_pos = end;
            for p in aac.push(&buf)? {
                self.mux.write_audio(&p)?;
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        self.feed_audio(f64::MAX)?;
        // Players skip a last frame that is shown for no time after a long wait.
        let sound = (self.audio.len() / 2) as i64 * 1_000_000_000 / i64::from(AUDIO_RATE);
        let end = sound.max(self.last_ns + self.frame_ns);
        let rest = self.enc.flush()?;
        self.write_video(rest)?;
        if let Some(p) = self.held.take() {
            self.mux.write_final(&p, end)?;
        }
        if let Some(aac) = self.aac.as_mut() {
            for p in aac.flush()? {
                self.mux.write_audio(&p)?;
            }
        }
        self.mux.finish()
    }
}

/// How many resized frames may wait for the encoder.
const FRAMES_AHEAD: usize = 8;

/// Turns decoded frames into the size and pixel layout the encoder takes,
/// leaving out those over the frame rate limit.
struct Resize {
    scaler: Option<ff::software::scaling::Context>,
    out: ff::frame::Video,
    w: u32,
    h: u32,
    tb: f64,
    min_gap: f64,
    last_kept: Option<f64>,
}

impl Resize {
    /// None for a frame that is left out.
    fn frame(&mut self, frame: &ff::frame::Video) -> Result<Option<(f64, Vec<u8>)>> {
        let at = frame.pts().map(|p| p as f64 * self.tb).unwrap_or(0.0);
        if self.last_kept.is_some_and(|last| at - last < self.min_gap) {
            return Ok(None);
        }
        self.last_kept = Some(at);
        if self.scaler.is_none() {
            self.scaler = Some(
                ff::software::scaling::Context::get(
                    frame.format(),
                    frame.width(),
                    frame.height(),
                    ff::format::Pixel::NV12,
                    self.w,
                    self.h,
                    // Averaging is quicker than bicubic and suits making a picture smaller.
                    if self.h < frame.height() {
                        ff::software::scaling::Flags::AREA
                    } else {
                        ff::software::scaling::Flags::BICUBIC
                    },
                )
                .map_err(err)?,
            );
        }
        self.scaler
            .as_mut()
            .unwrap()
            .run(frame, &mut self.out)
            .map_err(err)?;
        let (w, h) = (self.w as usize, self.h as usize);
        let mut nv12 = Vec::with_capacity(w * h * 3 / 2);
        let (s0, s1) = (self.out.stride(0), self.out.stride(1));
        let (d0, d1) = (self.out.data(0), self.out.data(1));
        for row in 0..h {
            nv12.extend_from_slice(&d0[row * s0..row * s0 + w]);
        }
        for row in 0..h / 2 {
            nv12.extend_from_slice(&d1[row * s1..row * s1 + w]);
        }
        Ok(Some((at, nv12)))
    }
}

/// Decodes and resizes the whole video, handing each frame to `send`. It stops
/// early, without an error, when nobody is taking them any more.
fn read_frames(
    src: &Path,
    (w, h): (u32, u32),
    min_gap: f64,
    send: &SyncSender<(f64, Vec<u8>)>,
) -> Result<()> {
    let mut ictx = crate::input::open_input(src).map_err(err)?;
    let (index, params, tb) = {
        let s = ictx
            .streams()
            .best(ff::media::Type::Video)
            .ok_or_else(|| Error::Ffmpeg("there is no video in that file".into()))?;
        let r = s.time_base();
        (
            s.index(),
            s.parameters(),
            r.numerator() as f64 / r.denominator().max(1) as f64,
        )
    };
    let mut context = ff::codec::context::Context::from_parameters(params).map_err(err)?;
    // On one thread, decoding is most of the time a compression takes.
    context.set_threading(ff::threading::Config {
        kind: ff::threading::Type::Frame,
        count: crate::edit::decode_threads(),
    });
    let mut decoder = context.decoder().video().map_err(err)?;
    let mut resize = Resize {
        scaler: None,
        out: ff::frame::Video::empty(),
        w,
        h,
        tb,
        min_gap,
        last_kept: None,
    };
    let mut frame = ff::frame::Video::empty();
    for (stream, packet) in ictx.packets() {
        if stream.index() != index || decoder.send_packet(&packet).is_err() {
            continue;
        }
        while decoder.receive_frame(&mut frame).is_ok() {
            if let Some(ready) = resize.frame(&frame)? {
                if send.send(ready).is_err() {
                    return Ok(());
                }
            }
        }
    }
    let _ = decoder.send_eof();
    while decoder.receive_frame(&mut frame).is_ok() {
        if let Some(ready) = resize.frame(&frame)? {
            if send.send(ready).is_err() {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// One whole encode. The picture is read and resized on a second thread while
/// this one encodes, so neither waits for the other to finish.
#[allow(clippy::too_many_arguments)]
fn encode_once(
    src: &Path,
    dst: &Path,
    (w, h): (u32, u32),
    fps: u32,
    min_gap: f64,
    video_kbps: u32,
    audio: &[f32],
    keep_going: &mut dyn FnMut(f64) -> bool,
) -> Result<()> {
    let enc = Encoder::new(w, h, fps, video_kbps, fps * 2, false)?;
    let vparams = enc.codec_params()?;
    let aac = if audio.is_empty() {
        None
    } else {
        Some(AacEncoder::new(AUDIO_RATE, 2, AUDIO_KBPS)?)
    };
    let mux = match &aac {
        Some(a) => Mp4Muxer::with_audio(dst, &vparams, &a.codec_params()?, a.rate())?,
        None => Mp4Muxer::from_params(dst, &vparams)?,
    };
    let mut pass = Pass {
        enc,
        mux,
        aac,
        audio,
        audio_pos: 0,
        first: None,
        held: None,
        last_ns: -1,
        frame_ns: 1_000_000_000 / i64::from(fps.max(1)),
    };
    std::thread::scope(|scope| {
        let (send, frames) = sync_channel(FRAMES_AHEAD);
        let reader = scope.spawn(move || read_frames(src, (w, h), min_gap, &send));
        for ready in &frames {
            pass.video_frame(ready)?;
            if !keep_going(pass.last_ns.max(0) as f64 / 1e9) {
                // Leaving drops the channel, which stops the reader.
                return Err(Error::Ffmpeg("cancelled".into()));
            }
        }
        reader
            .join()
            .map_err(|_| Error::Ffmpeg("reading the video failed".into()))?
    })?;
    pass.finish()
}

pub fn compress(src: &Path, dst: &Path, opts: &CompressOptions) -> Result<Compressed> {
    compress_watched(src, dst, opts, &mut |_| true)
}

/// `compress`, telling `step` how far along it is, from 0 to 1. When `step`
/// returns false it stops, with the error "cancelled", and leaves no file.
pub fn compress_watched(
    src: &Path,
    dst: &Path,
    opts: &CompressOptions,
    step: &mut dyn FnMut(f32) -> bool,
) -> Result<Compressed> {
    crate::write_whole(dst, |part| compress_to(src, part, opts, step))
}

fn compress_to(
    src: &Path,
    dst: &Path,
    opts: &CompressOptions,
    step: &mut dyn FnMut(f32) -> bool,
) -> Result<Compressed> {
    crate::init()?;
    opts.validate().map_err(Error::Ffmpeg)?;
    let facts = source_facts(src)?;
    let target_bytes = opts.target_bytes();
    if facts.bytes <= target_bytes && !opts.changes_picture_or_sound() {
        return Err(Error::Ffmpeg(
            "this clip is already under that size, so it can be shared as it is".into(),
        ));
    }
    let info = crate::media_info(src)?;
    let audio = if info.audio_streams > 0 && !opts.mute {
        decode_audio_mix(src, info.audio_streams)
    } else {
        Vec::new()
    };
    let mut plan = plan_compress(&facts, opts);
    if audio.is_empty() {
        plan.audio_kbps = 0;
    }
    let mut video_kbps = plan.video_kbps as f64;
    let fps = plan.fps;
    let min_gap = if fps < facts.fps {
        0.9 / fps as f64
    } else {
        0.0
    };

    for _ in 0..3 {
        let (w, h) = pick_size(facts.width, facts.height, fps, video_kbps, opts.max_height);
        let secs = facts.secs.max(0.5);
        encode_once(
            src,
            dst,
            (w, h),
            fps,
            min_gap,
            video_kbps as u32,
            &audio,
            &mut |at| step((at / secs).clamp(0.0, 1.0) as f32),
        )?;
        let got = std::fs::metadata(dst).map_err(Error::Io)?.len();
        if got <= target_bytes {
            return Ok(Compressed {
                bytes: got,
                width: w,
                height: h,
                fps,
                video_kbps: video_kbps as u32,
            });
        }
        video_kbps = (video_kbps * target_bytes as f64 / got as f64 * 0.95).max(80.0);
    }
    Err(Error::Ffmpeg(
        "couldn't get this clip under that size; try a larger limit".into(),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_still_stretches_do_not_lower_the_frame_rate() {
        let mut t: Vec<f64> = (0..60).map(|i| i as f64 * 0.5).collect();
        t.extend((1..=120).map(|i| 30.0 + i as f64 / 60.0));
        assert_eq!(super::moving_rate(t), Some(60.0));
    }

    #[test]
    fn one_second_of_movement_in_a_long_still_clip_is_enough() {
        let mut t: Vec<f64> = (0..120).map(|i| i as f64 * 0.5).collect();
        t.extend((1..60).map(|i| 20.0 + i as f64 / 60.0));
        t.extend([40.0001, 40.0002]);
        assert_eq!(super::moving_rate(t), Some(60.0));
    }

    #[test]
    fn a_steady_clip_keeps_its_rate_despite_jitter() {
        let t = (0..300)
            .map(|i| i as f64 / 30.0 + if i % 7 == 0 { 0.001 } else { 0.0 })
            .collect();
        assert_eq!(super::moving_rate(t), Some(30.0));
    }

    use super::*;
    use crate::sample::make_clip;

    fn facts(w: u32, h: u32, fps: u32, secs: f64, bytes: u64) -> Source {
        Source {
            width: w,
            height: h,
            fps,
            secs,
            has_audio: true,
            bytes,
        }
    }

    #[test]
    fn small_bitrates_pick_smaller_pictures() {
        assert_eq!(pick_size(1920, 1080, 60, 12_000.0, None), (1920, 1080));
        let (_, h) = pick_size(1920, 1080, 60, 1_200.0, None);
        assert!(h < 1080);
        let (w, h) = pick_size(1280, 720, 30, 50_000.0, None);
        assert_eq!((w, h), (1280, 720));
        let (w, h) = pick_size(1920, 1080, 60, 300.0, None);
        assert!(w % 2 == 0 && h % 2 == 0);
    }

    #[test]
    fn a_height_cap_limits_the_picture_even_when_there_is_room() {
        assert_eq!(pick_size(1920, 1080, 30, 50_000.0, Some(720)), (1280, 720));
        assert_eq!(pick_size(1920, 1080, 30, 50_000.0, Some(480)), (852, 480));
        assert_eq!(pick_size(1280, 720, 30, 50_000.0, Some(1080)), (1280, 720));
        let (_, h) = pick_size(1920, 1080, 30, 50_000.0, Some(600));
        assert_eq!(h, 600);
    }

    #[test]
    fn a_cap_and_a_tight_budget_still_shrink_to_fit() {
        let (_, h) = pick_size(1920, 1080, 60, 700.0, Some(720));
        assert!(h <= 480, "{h}");
    }

    #[test]
    fn the_plan_follows_the_size_and_the_caps() {
        let src = facts(1920, 1080, 60, 30.0, 120_000_000);
        let plain = plan_compress(&src, &CompressOptions::with_size(10));
        assert!(plain.height < 1080);
        assert_eq!(plain.fps, 60);
        assert_eq!(plain.audio_kbps, AUDIO_KBPS);

        let big = plan_compress(&src, &CompressOptions::with_size(500));
        assert_eq!((big.width, big.height), (1920, 1080));
        assert!(big.video_kbps > plain.video_kbps);

        let capped = plan_compress(
            &src,
            &CompressOptions {
                target_mb: 500,
                max_height: Some(720),
                max_fps: Some(30),
                mute: true,
            },
        );
        assert_eq!((capped.width, capped.height), (1280, 720));
        assert_eq!(capped.fps, 30);
        assert_eq!(capped.audio_kbps, 0);
    }

    #[test]
    fn a_frame_rate_cap_never_raises_the_rate() {
        let src = facts(1280, 720, 24, 10.0, 50_000_000);
        let plan = plan_compress(
            &src,
            &CompressOptions {
                max_fps: Some(60),
                ..CompressOptions::with_size(25)
            },
        );
        assert_eq!(plan.fps, 24);
    }

    #[test]
    fn muting_gives_the_picture_the_sounds_share() {
        let src = facts(1920, 1080, 30, 20.0, 80_000_000);
        let with = plan_compress(&src, &CompressOptions::with_size(10));
        let without = plan_compress(
            &src,
            &CompressOptions {
                mute: true,
                ..CompressOptions::with_size(10)
            },
        );
        assert!(without.video_kbps > with.video_kbps);
        assert!(without.video_kbps - with.video_kbps >= AUDIO_KBPS - 1);
        assert_eq!(without.audio_kbps, 0);
    }

    #[test]
    fn the_video_never_gets_more_bits_than_the_source_had() {
        let src = facts(1280, 720, 30, 10.0, 1_000_000);
        let plan = plan_compress(&src, &CompressOptions::with_size(500));
        assert!(plan.video_kbps <= 704, "{}", plan.video_kbps);
    }

    fn video_packets(path: &Path) -> usize {
        crate::init().unwrap();
        let mut ictx = ff::format::input(&path).unwrap();
        let index = ictx.streams().best(ff::media::Type::Video).unwrap().index();
        ictx.packets().filter(|(s, _)| s.index() == index).count()
    }

    fn workdir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sc-compress-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_clip_that_already_fits_is_left_alone_unless_something_is_changed() {
        let dir = workdir("fits");
        let src = dir.join("clip.mp4");
        if !make_clip(&src, 4, 320, 180, true) {
            return;
        }
        let dst = dir.join("out.mp4");
        let err = compress(&src, &dst, &CompressOptions::with_size(50)).unwrap_err();
        assert!(err.to_string().contains("already under"));
        assert!(!dst.exists());
        let muted = CompressOptions {
            mute: true,
            ..CompressOptions::with_size(50)
        };
        let done = compress(&src, &dst, &muted).unwrap();
        assert!(done.bytes > 0 && dst.exists());
        assert_eq!(crate::media_info(&dst).unwrap().audio_streams, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_options_shape_the_saved_clip() {
        let dir = workdir("shape");
        let src = dir.join("clip.mp4");
        if !make_clip(&src, 6, 640, 360, true) {
            return;
        }
        let normal = dir.join("normal.mp4");
        let opts = CompressOptions {
            target_mb: 1,
            max_fps: Some(60),
            ..CompressOptions::default()
        };
        let done = compress(&src, &normal, &opts).unwrap();
        assert!(done.bytes <= 1_000_000);
        let info = crate::media_info(&normal).unwrap();
        assert_eq!(info.audio_streams, 1);
        let full_rate = video_packets(&normal);
        assert!(full_rate >= 170, "{full_rate}");

        let shaped = dir.join("shaped.mp4");
        let opts = CompressOptions {
            target_mb: 1,
            max_height: Some(180),
            max_fps: Some(15),
            mute: true,
        };
        let done = compress(&src, &shaped, &opts).unwrap();
        assert!(done.bytes <= 1_000_000);
        assert_eq!(done.height, 180);
        assert_eq!(done.fps, 15);
        let info = crate::media_info(&shaped).unwrap();
        assert_eq!((info.width, info.height), (320, 180));
        assert_eq!(info.audio_streams, 0);
        let halved = video_packets(&shaped);
        assert!(
            (80..=100).contains(&halved),
            "expected about 90 frames at 15 fps, got {halved}"
        );
        assert!((info.duration - 6.0).abs() < 0.3, "{}", info.duration);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_options_are_refused_before_any_work() {
        let dir = workdir("bad");
        let dst = dir.join("never.mp4");
        let err = compress(
            Path::new("whatever.mp4"),
            &dst,
            &CompressOptions::with_size(0),
        )
        .unwrap_err();
        assert!(err.to_string().contains("between"));
        assert!(!dst.exists());
    }

    #[test]
    fn a_change_at_the_end_of_a_still_clip_survives() {
        let dir = std::env::temp_dir().join(format!("sc-still-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("a.mp4"), dir.join("b.mp4"));
        if !crate::sample::make_still_clip(&src) {
            return;
        }
        let opts = CompressOptions {
            max_height: Some(160),
            ..Default::default()
        };
        compress(&src, &dst, &opts).unwrap();
        let end = crate::sample::brightness(&dst, 1.5);
        assert!(end > 180.0, "{end}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
