use crate::audio_mix::{apply_volume, Mixer, Track};
use crate::watchdog::Vitals;
use anyhow::{bail, Context, Result};
use sc_core::audio::{AudioBuffer, AudioRole};
use sc_core::buffer::PacketRing;
use sc_core::capture::VideoFrame;
use sc_core::config::{AudioTracks, Config, EncodeSettings, MAX_SYNC_OFFSET_MS};
use sc_core::encode::{Codec, EncodedPacket, EncoderKind, Wanted};
use sc_ffmpeg::{AacEncoder, Bgra2Nv12, CodecParams, Encoder, Mp4Muxer};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub struct Pipeline {
    video_ring: Arc<Mutex<PacketRing>>,
    audio_tracks: Vec<Arc<AudioTrack>>,
    video_params: Arc<CodecParams>,
    pub width: u32,
    pub height: u32,
    pub encoder: EncoderKind,
    max_height: Option<u32>,
    packets: Arc<AtomicU64>,
    gate: Arc<Gate>,
    volumes: Arc<Volumes>,
    sync_ns: AtomicI64,
    capture: sc_capture::CaptureHandle,
    _video: Vec<JoinHandle<()>>,
    _audio_encode: JoinHandle<()>,
}

/// Whether anything is being recorded right now.
#[derive(Default)]
struct Gate {
    paused: AtomicBool,
    idle: AtomicBool,
    /// Goes up each time recording starts again after a rest.
    run: AtomicU32,
}

impl Gate {
    fn copy(&self) -> Self {
        Self {
            paused: AtomicBool::new(self.paused.load(Ordering::Relaxed)),
            idle: AtomicBool::new(self.idle.load(Ordering::Relaxed)),
            run: AtomicU32::new(self.run.load(Ordering::Relaxed)),
        }
    }

    fn closed(&self) -> bool {
        self.paused.load(Ordering::Relaxed) || self.idle.load(Ordering::Relaxed)
    }
}

struct Volumes {
    desktop: AtomicU32,
    mic: AtomicU32,
}

impl Volumes {
    fn of(&self, role: AudioRole) -> u32 {
        match role {
            AudioRole::Desktop => self.desktop.load(Ordering::Relaxed),
            AudioRole::Microphone => self.mic.load(Ordering::Relaxed),
        }
    }
}

#[derive(Clone)]
struct AudioMeta {
    params: Arc<CodecParams>,
    rate: i32,
}

/// One track of a clip.
type Sound = (AudioMeta, Vec<EncodedPacket>);

struct AudioTrack {
    ring: Mutex<PacketRing>,
    meta: Mutex<Option<AudioMeta>>,
}

#[derive(Clone, Copy, PartialEq)]
enum AudioMode {
    Single(AudioRole),
    Mixed,
    Separate,
}

impl AudioMode {
    fn from_config(cfg: &Config) -> Self {
        let mic = cfg.audio.mic_enabled;
        match (cfg.audio.desktop_enabled, mic) {
            (true, true) if cfg.audio.tracks == AudioTracks::Separate => Self::Separate,
            (true, true) => Self::Mixed,
            (false, true) => Self::Single(AudioRole::Microphone),
            _ => Self::Single(AudioRole::Desktop),
        }
    }

    fn track_count(self) -> usize {
        if self == Self::Separate {
            2
        } else {
            1
        }
    }
}

const AUDIO_KBPS: u32 = 192;

fn output_size(w: u32, h: u32, max_h: Option<u32>) -> (u32, u32) {
    match max_h {
        Some(m) if m < h => {
            let oh = m & !1;
            let ow = ((w as u64 * oh as u64 / h as u64) as u32) & !1;
            (ow.max(2), oh.max(2))
        }
        _ => (w, h),
    }
}

/// How long sound is kept, in seconds. A clip can start up to a keyframe early
/// and its sound can be moved.
fn audio_secs(cfg: &Config) -> u64 {
    let keyframe = cfg
        .encode
        .gop_frames
        .div_ceil(cfg.capture.target_fps.max(1));
    let moved = MAX_SYNC_OFFSET_MS as u64 / 1000;
    cfg.buffer.replay_duration_secs as u64 + u64::from(keyframe) + moved + 1
}

/// The most bytes the video, and each track of sound, may hold. There is room
/// for bursts, but all of them together stay within the user's limit.
fn ring_limits(cfg: &Config, video_kbps: u32, tracks: usize) -> (usize, usize) {
    let bytes = |kbps: u32, secs: u64| u64::from(kbps) * 125 * secs;
    let audio = bytes(AUDIO_KBPS, audio_secs(cfg)) * 11 / 10;
    let video = bytes(video_kbps, cfg.buffer.replay_duration_secs as u64) * 3 / 2;
    let cap = u64::from(cfg.buffer.ram_cap_mb) * 1024 * 1024;
    let left = cap.saturating_sub(audio * tracks as u64);
    (video.min(left) as usize, audio as usize)
}

/// Puts encoded video in the replay buffer and notes how recording is going.
struct Keeper {
    ring: Arc<Mutex<PacketRing>>,
    made: Arc<AtomicU64>,
    gate: Arc<Gate>,
    run: u32,
    /// Pictures from before this are the encoder letting go of what it still
    /// held when recording stopped.
    from_ns: i64,
    failing: bool,
    frames_in: u32,
    packets_out: u32,
    errors: u32,
    spent: std::time::Duration,
    report: std::time::Instant,
}

impl Keeper {
    fn new(ring: Arc<Mutex<PacketRing>>, made: Arc<AtomicU64>, gate: Arc<Gate>) -> Self {
        Self {
            ring,
            made,
            gate,
            run: 0,
            from_ns: i64::MIN,
            failing: false,
            frames_in: 0,
            packets_out: 0,
            errors: 0,
            spent: std::time::Duration::ZERO,
            report: std::time::Instant::now(),
        }
    }

    /// Called before each picture goes in. After a rest the first one is made
    /// playable on its own, so that what is held starts right there.
    fn before(&mut self, encoder: &mut Encoder, at_ns: i64) {
        let run = self.gate.run.load(Ordering::Relaxed);
        if run != self.run {
            self.run = run;
            // The encoder counts in microseconds, rounded down.
            self.from_ns = at_ns - 1_000;
            encoder.start_afresh();
        }
    }

    fn take(&mut self, pushed: sc_ffmpeg::Result<Vec<EncodedPacket>>, since: std::time::Instant) {
        self.frames_in += 1;
        match pushed {
            Ok(packets) => {
                self.failing = false;
                self.packets_out += packets.len() as u32;
                self.made.fetch_add(packets.len() as u64, Ordering::Relaxed);
                let mut ring = self.ring.lock().unwrap();
                for p in packets {
                    if p.timestamp.as_nanos() >= self.from_ns {
                        ring.push(p);
                    }
                }
            }
            Err(e) => {
                self.errors += 1;
                if !std::mem::replace(&mut self.failing, true) {
                    tracing::warn!(error = %e, "video encode failed");
                }
            }
        }
        self.spent += since.elapsed();
        if self.report.elapsed() >= std::time::Duration::from_secs(5) {
            tracing::debug!(
                frames_in = self.frames_in,
                packets_out = self.packets_out,
                errors = self.errors,
                avg_ms = self.spent.as_secs_f64() * 1000.0 / self.frames_in.max(1) as f64,
                "video encode, last 5s"
            );
            (self.frames_in, self.packets_out, self.errors) = (0, 0, 0);
            (self.spent, self.report) = (std::time::Duration::ZERO, std::time::Instant::now());
        }
    }
}

/// The chosen format first, then the other. HEVC also stands in for H.264: a
/// screen over 4096 wide is more than cards take in H.264, and the processor
/// would have to do it all.
fn codecs(chosen: Codec) -> [Codec; 2] {
    match chosen {
        Codec::Hevc => [Codec::Hevc, Codec::H264],
        Codec::H264 => [Codec::H264, Codec::Hevc],
    }
}

impl Pipeline {
    /// Nothing is recorded until `set_idle(false)`.
    pub fn start(cfg: &Config) -> Result<Self> {
        let (vtx, vrx) = crossbeam_channel::bounded(4);
        let (atx, arx) = crossbeam_channel::unbounded();
        let mode = AudioMode::from_config(cfg);
        let want_audio = cfg.audio.desktop_enabled || cfg.audio.mic_enabled;
        let audio_tx = want_audio.then_some(atx);
        let opts = sc_capture::Options {
            monitor_id: cfg.capture.monitor_id.clone(),
            show_cursor: cfg.capture.show_cursor,
            fullscreen_fallback: match cfg.capture.fullscreen_fallback {
                sc_core::config::FullscreenFallback::Auto => None,
                sc_core::config::FullscreenFallback::On => Some(true),
                sc_core::config::FullscreenFallback::Off => Some(false),
            },
            fps: cfg.capture.target_fps,
            desktop_audio: cfg.audio.desktop_enabled,
            audio_device: cfg.audio.desktop_device.clone(),
            mic_enabled: cfg.audio.mic_enabled,
            mic_device: cfg.audio.mic_device.clone().unwrap_or_default(),
        };
        let mut cap = sc_capture::start_idle(audio_tx, &opts).context("starting capture")?;
        let (src_w, src_h) = (cap.width, cap.height);
        let (width, height) = output_size(src_w, src_h, cfg.encode.max_height);
        let scaling = (width, height) != (src_w, src_h);
        // Closed until the caller says otherwise, so nothing is recorded that
        // should not be.
        let gate = Arc::new(Gate {
            idle: true.into(),
            ..Gate::default()
        });
        let fps = cfg.capture.target_fps.max(1);
        let secs = cfg.buffer.replay_duration_secs as u64;
        let packets = Arc::new(AtomicU64::new(0));

        let codecs = codecs(cfg.encode.codec);
        let wanted = |codec| Wanted {
            codec,
            width,
            height,
            fps,
            bitrate_kbps: EncodeSettings {
                codec,
                ..cfg.encode.clone()
            }
            .video_kbps(),
            gop_frames: cfg.encode.gop_frames,
        };

        // Best case: frames never leave the graphics card.
        let on_card = cap
            .d3d_device()
            .filter(|_| cfg.encode.gpu_convert)
            .and_then(|device| {
                codecs.iter().find_map(|&codec| {
                    // SAFETY: the device belongs to the running capture.
                    unsafe { Encoder::on_gpu(device, wanted(codec)) }
                        .ok()
                        .map(|e| (e, codec))
                })
            });
        let card = on_card.is_some();

        let (venc, codec) = match on_card {
            Some(found) => found,
            None => {
                let mut found = Err(None);
                for &codec in &codecs {
                    match Encoder::in_memory(wanted(codec), cfg.encode.gpu_convert && !scaling) {
                        Ok(e) => {
                            found = Ok((e, codec));
                            break;
                        }
                        Err(e) => found = Err(Some(e)),
                    }
                }
                match found {
                    Ok(f) => f,
                    Err(Some(e)) => return Err(e).context("opening video encoder"),
                    Err(None) => bail!("no video encoder"),
                }
            }
        };
        if codec != cfg.encode.codec {
            tracing::warn!(chosen = ?cfg.encode.codec, used = ?codec, width, height,
                "the graphics card can't record in the chosen format");
        }
        let encoder_kind = venc.kind();
        let gpu_convert = venc.takes_bgra();
        let video_params = Arc::new(venc.codec_params().context("video params")?);
        let (video_bytes, audio_bytes) =
            ring_limits(cfg, wanted(codec).bitrate_kbps, mode.track_count());
        let video_ring = Arc::new(Mutex::new(PacketRing::lasting(video_bytes, secs)));
        let mut threads = Vec::new();
        let mut venc = Some(venc);

        if card {
            let mut venc = venc.take().context("video encoder")?;
            let mut keep = Keeper::new(video_ring.clone(), packets.clone(), gate.clone());
            let vgate = gate.clone();
            cap.feed_card(width, height, move |frame| {
                if vgate.closed() {
                    return;
                }
                let t = std::time::Instant::now();
                keep.before(&mut venc, frame.timestamp_ns);
                let pushed =
                    venc.push_texture(frame.timestamp_ns, |tex, slice| frame.draw(tex, slice));
                keep.take(pushed, t);
            })
            .context("recording on the graphics card")?;
        }

        if let Some(mut venc) = venc {
            cap.feed_memory(vtx).context("starting frames")?;
            let mut conv = if gpu_convert {
                None
            } else {
                Some(Bgra2Nv12::new_scaled(src_w, src_h, width, height).context("converter")?)
            };
            let vgate = gate.clone();
            let (ntx, nrx) =
                crossbeam_channel::bounded::<(sc_core::capture::FrameBuf, i64, usize)>(2);
            let convert = std::thread::Builder::new()
                .name("sc-vconv".into())
                .spawn(move || {
                    for frame in vrx.iter() {
                        if vgate.closed() {
                            continue;
                        }
                        let ts = frame.timestamp.as_nanos();
                        let item = match conv.as_mut() {
                            Some(c) => match c.convert(&frame.data, frame.stride as usize) {
                                Ok(nv12) => (nv12.into(), ts, 0),
                                Err(e) => {
                                    tracing::debug!(error = %e, "frame convert failed");
                                    continue;
                                }
                            },
                            None => (frame.data, ts, frame.stride as usize),
                        };
                        if ntx.send(item).is_err() {
                            break;
                        }
                    }
                })
                .context("video convert thread")?;
            let mut keep = Keeper::new(video_ring.clone(), packets.clone(), gate.clone());
            let encode = std::thread::Builder::new()
                .name("sc-venc".into())
                .spawn(move || {
                    for (pixels, ts, stride) in nrx.iter() {
                        let t = std::time::Instant::now();
                        keep.before(&mut venc, ts);
                        let pushed = if stride == 0 {
                            venc.push_nv12(&pixels, ts)
                        } else {
                            venc.push_bgra(&pixels, stride, ts)
                        };
                        keep.take(pushed, t);
                    }
                })
                .context("video encode thread")?;
            threads.extend([convert, encode]);
        }

        let audio_tracks: Vec<Arc<AudioTrack>> = (0..mode.track_count())
            .map(|_| {
                Arc::new(AudioTrack {
                    ring: Mutex::new(PacketRing::lasting(audio_bytes, audio_secs(cfg))),
                    meta: Mutex::new(None),
                })
            })
            .collect();
        let volumes = Arc::new(Volumes {
            desktop: AtomicU32::new(cfg.audio.desktop_volume),
            mic: AtomicU32::new(cfg.audio.mic_volume),
        });
        let (tracks, agate, avolumes) = (audio_tracks.clone(), gate.clone(), volumes.clone());
        let audio_encode = std::thread::Builder::new()
            .name("sc-aenc".into())
            .spawn(move || audio_loop(arx, tracks, mode, agate, avolumes))
            .context("audio encode thread")?;

        tracing::info!(
            width,
            height,
            fps,
            card,
            codec = ?codec,
            audio_tracks = audio_tracks.len(),
            mic = cfg.audio.mic_enabled,
            "capture pipeline running"
        );
        Ok(Self {
            video_ring,
            audio_tracks,
            video_params,
            width,
            height,
            encoder: encoder_kind,
            max_height: cfg.encode.max_height,
            packets,
            gate,
            volumes,
            sync_ns: AtomicI64::new(cfg.audio.sync_offset_ms as i64 * 1_000_000),
            capture: cap,
            _video: threads,
            _audio_encode: audio_encode,
        })
    }
}

fn audio_loop(
    rx: crossbeam_channel::Receiver<AudioBuffer>,
    tracks: Vec<Arc<AudioTrack>>,
    mode: AudioMode,
    gate: Arc<Gate>,
    volumes: Arc<Volumes>,
) {
    let mut encoders: Vec<Option<AacEncoder>> = tracks.iter().map(|_| None).collect();
    let mut lanes: Vec<Track> = tracks.iter().map(|_| Track::default()).collect();
    let mut mixer = Mixer::default();
    let mut run = 0;
    for mut buf in rx.iter() {
        if buf.sample_rate == 0 || gate.closed() {
            continue;
        }
        // After a rest the sound starts over, rather than being padded with
        // silence for however long that was.
        let now = gate.run.load(Ordering::Relaxed);
        if now != run {
            run = now;
            encoders.iter_mut().for_each(|e| *e = None);
            lanes.iter_mut().for_each(|l| *l = Track::default());
            mixer = Mixer::default();
        }
        apply_volume(&mut buf.samples, volumes.of(buf.role));
        match mode {
            AudioMode::Mixed => {
                if mixer.starts_over(&buf) {
                    mixer = Mixer::default();
                    encoders[0] = None;
                }
                mixer.push(&buf);
                while let Some(out) = mixer.pop() {
                    encode_into(&tracks[0], &mut encoders[0], &out);
                }
            }
            AudioMode::Separate => {
                let i = usize::from(buf.role == AudioRole::Microphone);
                encode_lane(&tracks[i], &mut lanes[i], &mut encoders[i], &buf);
            }
            AudioMode::Single(role) => {
                if buf.role == role {
                    encode_lane(&tracks[0], &mut lanes[0], &mut encoders[0], &buf);
                }
            }
        }
    }
}

fn encode_lane(
    track: &AudioTrack,
    lane: &mut Track,
    enc: &mut Option<AacEncoder>,
    buf: &AudioBuffer,
) {
    if lane.starts_over(buf) {
        *lane = Track::default();
        *enc = None;
    }
    if let Some(aligned) = lane.push(buf) {
        encode_into(track, enc, &aligned);
    }
}

fn encode_into(track: &AudioTrack, enc: &mut Option<AacEncoder>, buf: &AudioBuffer) {
    if enc.is_none() {
        match AacEncoder::new(buf.sample_rate, buf.channels, AUDIO_KBPS) {
            Ok(e) => {
                if let Ok(p) = e.codec_params() {
                    *track.meta.lock().unwrap() = Some(AudioMeta {
                        params: Arc::new(p),
                        rate: e.rate(),
                    });
                }
                *enc = Some(e);
            }
            Err(err) => {
                tracing::warn!(error = %err, "aac init failed");
                return;
            }
        }
    }
    if let Some(e) = enc.as_mut() {
        if let Ok(pkts) = e.push(buf) {
            let mut r = track.ring.lock().unwrap();
            for p in pkts {
                r.push(p);
            }
        }
    }
}

/// When the last frame should stop showing: where the sound ends, if that is a
/// little later, as it is after a still screen.
fn picture_end(last: &EncodedPacket, audio: &[Sound]) -> i64 {
    const MOST: i64 = 2_000_000_000;
    let shown = last.timestamp.as_nanos();
    audio
        .iter()
        .filter_map(|(_, t)| t.last())
        .map(|p| p.timestamp.as_nanos())
        .max()
        .map_or(shown, |sound| sound.clamp(shown, shown + MOST))
}

fn merge_write(
    video: &[EncodedPacket],
    audio: &[Sound],
    end: i64,
    mux: &mut Mp4Muxer,
) -> Result<()> {
    let mut vi = 0usize;
    let mut ai = vec![0usize; audio.len()];
    loop {
        let next_audio = audio
            .iter()
            .enumerate()
            .filter_map(|(t, (_, a))| a.get(ai[t]).map(|p| (t, p)))
            .min_by_key(|(_, p)| p.timestamp);
        let next_video = video.get(vi);
        match next_audio {
            Some((t, a)) if next_video.is_none_or(|v| v.timestamp > a.timestamp) => {
                mux.write_audio_track(t, a).context("write audio packet")?;
                ai[t] += 1;
            }
            _ => {
                let Some(v) = next_video else { break };
                if vi + 1 == video.len() && end > v.timestamp.as_nanos() {
                    mux.write_final(v, end)
                } else {
                    mux.write(v)
                }
                .context("write video packet")?;
                vi += 1;
            }
        }
    }
    Ok(())
}

/// The sound from `start` on, moved by `offset_ns`. What that moves past the
/// newest sound belongs to pictures the clip does not have.
fn clip_audio(ring: &PacketRing, start: i64, offset_ns: i64) -> Vec<EncodedPacket> {
    let newest = ring.latest().map_or(0, |t| t.as_nanos());
    let mut held = ring.snapshot_since(start.saturating_sub(offset_ns));
    held.retain_mut(|p| {
        p.timestamp.0 += offset_ns;
        p.timestamp.as_nanos() <= newest
    });
    held
}

fn write_clip(
    video: &[EncodedPacket],
    video_params: &CodecParams,
    audio: &[Sound],
    path: &Path,
) -> Result<f64> {
    let (Some(first), Some(last)) = (video.first(), video.last()) else {
        bail!("nothing is held yet, try again in a moment");
    };
    let params: Vec<(&CodecParams, i32)> =
        audio.iter().map(|(m, _)| (&*m.params, m.rate)).collect();
    let mut mux = Mp4Muxer::with_audio_tracks(path, video_params, &params).context("open muxer")?;
    let end = picture_end(last, audio);
    merge_write(video, audio, end, &mut mux)?;
    mux.finish().context("finish mp4")?;
    Ok((end - first.timestamp.as_nanos()) as f64 / 1_000_000_000.0)
}

/// A clip taken out of the buffer and not written yet. Writing one needs
/// nothing from the recorder, so a slow drive holds up nobody.
pub struct Clip {
    video: Vec<EncodedPacket>,
    params: Arc<CodecParams>,
    audio: Vec<Sound>,
    pub width: u32,
    pub height: u32,
    pub encoder: EncoderKind,
}

impl Clip {
    pub fn write(&self, path: &Path) -> Result<f64> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).context("can't open the clip folder")?;
        }
        sc_ffmpeg::write_whole(path, |part| {
            write_clip(&self.video, &self.params, &self.audio, part)
        })
    }
}

/// Removes what a crash or a power cut left half written in the clip folder
/// `dir` and the folders for days or games in it.
pub fn sweep_unfinished(dir: &Path) {
    let files = |dir: &Path| -> Vec<PathBuf> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.map(|e| e.path()).collect()
    };
    let top = files(dir);
    let below: Vec<PathBuf> = top
        .iter()
        .filter(|p| p.is_dir())
        .flat_map(|p| files(p))
        .collect();
    for p in top.iter().chain(&below) {
        if p.extension().is_some_and(|e| e == "scpart") && abandoned(p) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Whether nobody is writing `part`. Windows opens a file for us alone only if
/// no program has it open, also one on another PC sharing the folder. A file
/// just closed may be about to get its real name.
fn abandoned(part: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const JUST_CLOSED: std::time::Duration = std::time::Duration::from_secs(60);
    let alone = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(part);
    let changed = alone.and_then(|file| file.metadata()?.modified()).ok();
    let age = changed.and_then(|t| t.elapsed().ok());
    age.is_some_and(|a| a > JUST_CLOSED)
}

/// Cuts one part of the screen out of `frame`: its size, greys and tints.
pub fn crop(frame: &VideoFrame, region: [f32; 4]) -> Result<(u32, u32, Vec<u8>, Vec<u8>)> {
    let (stride, w, h) = (frame.stride as usize, frame.width, frame.height);
    let (cw, ch, gray) = sc_core::region::crop_gray(&frame.data, stride, w, h, region)
        .context("that part of the screen is empty")?;
    let (_, _, tint) = sc_core::region::crop_tint(&frame.data, stride, w, h, region)
        .context("that part of the screen is empty")?;
    Ok((cw, ch, gray, tint))
}

pub fn write_png(frame: &VideoFrame, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let (w, h, stride) = (
        frame.width as usize,
        frame.height as usize,
        frame.stride as usize,
    );
    let mut rgb = Vec::with_capacity(w * h * 3);
    for row in frame.data.chunks_exact(stride).take(h) {
        for px in row[..w * 4].as_chunks::<4>().0 {
            rgb.extend_from_slice(&[px[2], px[1], px[0]]);
        }
    }
    sc_ffmpeg::write_whole(path, |part| {
        let mut file = std::io::BufWriter::new(std::fs::File::create(part)?);
        let mut enc = png::Encoder::new(&mut file, frame.width, frame.height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        let mut writer = enc.write_header()?;
        writer.write_image_data(&rgb)?;
        writer.finish()?;
        std::io::Write::flush(&mut file)?;
        Ok(())
    })
}

impl Pipeline {
    pub fn set_volumes(&self, desktop: u32, mic: u32) {
        self.volumes.desktop.store(desktop, Ordering::Relaxed);
        self.volumes.mic.store(mic, Ordering::Relaxed);
    }

    pub fn clip(&self, secs: u32) -> Result<Clip> {
        let video = self.video_ring.lock().unwrap().snapshot(secs);
        if video.is_empty() {
            bail!("nothing is held yet, try again in a moment");
        }
        let start = video.first().unwrap().timestamp.as_nanos();
        let offset = self.sync_ns.load(Ordering::Relaxed);
        let mut parts = Vec::new();
        for t in &self.audio_tracks {
            if let Some(m) = t.meta.lock().unwrap().clone() {
                let pkts = clip_audio(&t.ring.lock().unwrap(), start, offset);
                if !pkts.is_empty() {
                    parts.push((m, pkts));
                }
            }
        }
        Ok(Clip {
            video,
            params: self.video_params.clone(),
            audio: parts,
            width: self.width,
            height: self.height,
            encoder: self.encoder,
        })
    }

    pub fn vitals(&self) -> Vitals {
        let (w, h) = self.capture.screen_size();
        let (w, h) = output_size(w, h, self.max_height);
        Vitals {
            packets: self.packets.load(Ordering::Relaxed),
            resting: self.gate.closed(),
            lost: self.capture.lost(),
            chosen_is_back: self.capture.chosen_monitor_is_back(),
            outgrown: w * h > self.width * self.height,
        }
    }

    pub fn set_sync_offset_ms(&self, ms: i32) {
        self.sync_ns.store(ms as i64 * 1_000_000, Ordering::Relaxed);
    }

    /// Pausing drops what was held: nothing from before it can be clipped.
    pub fn set_paused(&self, paused: bool) {
        self.change_gate(|g| g.paused.store(paused, Ordering::Relaxed));
        if paused {
            self.clear_rings();
        }
    }

    fn clear_rings(&self) {
        self.video_ring.lock().unwrap().clear();
        for t in &self.audio_tracks {
            t.ring.lock().unwrap().clear();
        }
    }

    /// Rests the recorder while no game is open. What it already holds stays
    /// saveable until recording starts again.
    pub fn set_idle(&self, idle: bool) {
        self.change_gate(|g| g.idle.store(idle, Ordering::Relaxed));
    }

    fn change_gate(&self, change: impl Fn(&Gate)) {
        let was = self.gate.closed();
        if was {
            // Cleared before it opens, so no old footage leaves a hole in a clip.
            let next = self.gate.copy();
            change(&next);
            if !next.closed() {
                self.clear_rings();
                self.gate.run.fetch_add(1, Ordering::Relaxed);
            }
        }
        change(&self.gate);
    }

    pub fn frame(&self) -> Result<VideoFrame> {
        self.capture.latest_frame().context("no frame captured yet")
    }

    pub fn buffer_fill(&self) -> f32 {
        self.video_ring.lock().unwrap().fill()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_core::time::Timestamp;
    use sc_ffmpeg::{first_pts, frame_at, spawn_audio};

    #[test]
    fn everything_held_stays_within_the_memory_limit() {
        let mut cfg = Config::default();
        for (secs, kbps, cap) in [(30, 8_000, 2048), (300, 50_000, 1800), (300, 8_000, 298)] {
            cfg.buffer.replay_duration_secs = secs;
            cfg.encode.bitrate_kbps = kbps;
            cfg.buffer.ram_cap_mb = cap;
            cfg.validate().unwrap();
            for tracks in [1, 2] {
                let (video, audio) = ring_limits(&cfg, kbps, tracks);
                assert!(video + audio * tracks <= cap as usize * 1024 * 1024);
                let wanted = kbps as usize * 125 * secs as usize;
                assert!(video > wanted * 95 / 100, "{video} of {wanted}");
            }
        }
    }

    #[test]
    fn sound_after_a_night_asleep_starts_afresh() {
        let track = AudioTrack {
            ring: Mutex::new(PacketRing::lasting(1_000_000, 30)),
            meta: Mutex::new(None),
        };
        let (mut lane, mut enc) = (Track::default(), None);
        let night = 8 * 3_600_000_000_000i64;
        for at in (0..50).chain(0..50).enumerate().map(|(i, n)| {
            let slept = if i < 50 { 0 } else { night };
            slept + n * 10_000_000
        }) {
            let buf = AudioBuffer {
                role: AudioRole::Desktop,
                sample_rate: 48_000,
                channels: 2,
                timestamp: Timestamp::from_nanos(at),
                samples: vec![0.0; 960],
            };
            encode_lane(&track, &mut lane, &mut enc, &buf);
        }
        let held = track.ring.lock().unwrap().snapshot(3600);
        assert!((15..30).contains(&held.len()), "{}", held.len());
        // An encoder gives its first packet a little before the sound it got.
        assert!(held[0].timestamp.as_nanos() > night - 50_000_000);
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(dir).unwrap().flatten();
        entries
            .map(|e| e.file_name().into_string().unwrap())
            .collect()
    }

    #[test]
    fn only_whole_clips_get_a_clips_name() {
        let Some((video, params)) = video_packets(0, 1, 0) else {
            return;
        };
        let mut clip = Clip {
            video,
            params: Arc::new(params),
            audio: Vec::new(),
            width: W,
            height: H,
            encoder: EncoderKind::Software,
        };
        let dir = folder("whole-clip");
        clip.write(&dir.join("a.mp4")).unwrap();
        assert_eq!(names(&dir), ["a.mp4"]);
        // A folder in the way of the final name makes the last step fail.
        std::fs::create_dir_all(dir.join("b.mp4").join("x")).unwrap();
        assert!(clip.write(&dir.join("b.mp4")).is_err());
        clip.video.clear();
        assert!(clip.write(&dir.join("c.mp4")).is_err());
        assert_eq!(names(&dir), ["a.mp4", "b.mp4"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_unfinished_clips_nobody_is_writing_are_swept_away() {
        let dir = folder("sweep");
        let day = dir.join("2026-01-01");
        std::fs::create_dir_all(&day).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
        let make = |path: PathBuf, stale: bool| {
            let file = std::fs::File::create(path).unwrap();
            if stale {
                file.set_modified(old).unwrap();
            }
            file
        };
        make(dir.join("a.mp4.scpart"), true);
        make(day.join("b.mp4.scpart"), true);
        make(dir.join("new.mp4.scpart"), false);
        make(dir.join("old.mp4"), true);
        make(dir.join("other.mp4.part"), true);
        let _writing = make(dir.join("slow.mp4.scpart"), true);
        sweep_unfinished(&dir);
        assert!(names(&day).is_empty());
        let mut left = names(&dir);
        left.sort();
        let kept = [
            "2026-01-01",
            "new.mp4.scpart",
            "old.mp4",
            "other.mp4.part",
            "slow.mp4.scpart",
        ];
        assert_eq!(left, kept);
        drop(_writing);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_clip_being_written_by_ffmpeg_is_not_taken_for_abandoned() {
        let Some((_, params)) = video_packets(0, 1, 0) else {
            return;
        };
        let dir = folder("sweep-ffmpeg");
        let part = dir.join("a.mp4.scpart");
        let mux = Mp4Muxer::from_params(&part, &params).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
        let file = std::fs::OpenOptions::new().write(true).open(&part).unwrap();
        file.set_modified(old).unwrap();
        drop(file);
        sweep_unfinished(&dir);
        assert_eq!(names(&dir), ["a.mp4.scpart"]);
        drop(mux);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn after_a_rest_the_buffer_starts_at_the_first_new_picture() {
        let Ok(mut enc) = Encoder::new(640, 360, 30, 2000, 300, false) else {
            return; // no encoder here
        };
        let ring = Arc::new(Mutex::new(PacketRing::lasting(10_000_000, 30)));
        let gate = Arc::new(Gate::default());
        let mut keep = Keeper::new(ring.clone(), Arc::default(), gate.clone());
        let picture = vec![128u8; 640 * 360 * 3 / 2];
        let mut push = |ms: i64| {
            keep.before(&mut enc, ms * 1_000_000);
            let packets = enc.push_nv12(&picture, ms * 1_000_000);
            keep.take(packets, std::time::Instant::now());
        };
        // Hardware may still hold this one when the rest begins.
        push(0);
        ring.lock().unwrap().clear();
        gate.run.fetch_add(1, Ordering::Relaxed);
        for ms in [1_000, 1_033, 1_066, 1_100, 1_133] {
            push(ms);
        }
        let held = ring.lock().unwrap().snapshot(30);
        let first = held.first().expect("something held").timestamp;
        assert_eq!(first.as_nanos() / 1_000_000, 1_000);
    }

    #[test]
    fn a_screen_too_wide_for_one_format_can_use_the_other() {
        assert_eq!(codecs(Codec::H264), [Codec::H264, Codec::Hevc]);
        assert_eq!(codecs(Codec::Hevc), [Codec::Hevc, Codec::H264]);
    }

    const FPS: i64 = 30;
    const W: u32 = 160;
    const H: u32 = 90;

    fn video_packets(
        first_ms: i64,
        secs: i64,
        event_ms: i64,
    ) -> Option<(Vec<EncodedPacket>, CodecParams)> {
        let mut enc = Encoder::new(W, H, FPS as u32, 2000, FPS as u32, false).ok()?;
        let params = enc.codec_params().ok()?;
        let mut out = Vec::new();
        for n in 0..secs * FPS {
            let ts = first_ms * 1_000_000 + n * 1_000_000_000 / FPS;
            let luma = if ts / 1_000_000 >= event_ms { 200 } else { 40 };
            let mut nv12 = vec![128u8; (W * H * 3 / 2) as usize];
            nv12[..(W * H) as usize].fill(luma);
            out.extend(enc.push_nv12(&nv12, ts).ok()?);
        }
        out.extend(enc.flush().ok()?);
        Some((out, params))
    }

    fn audio_packets(
        first_ms: i64,
        secs: i64,
        event_ms: i64,
    ) -> Option<(AudioMeta, Vec<EncodedPacket>)> {
        let mut enc = AacEncoder::new(48_000, 2, AUDIO_KBPS).ok()?;
        let meta = AudioMeta {
            params: Arc::new(enc.codec_params().ok()?),
            rate: enc.rate(),
        };
        let mut out = Vec::new();
        for i in 0..secs * 100 {
            let ts = first_ms * 1_000_000 + i * 10_000_000;
            let loud = ts / 1_000_000 >= event_ms;
            let samples: Vec<f32> = (0..480)
                .flat_map(|k| {
                    let n = (i * 480 + k) as f32;
                    let v = if loud {
                        (2.0 * std::f32::consts::PI * 440.0 * n / 48_000.0).sin() * 0.5
                    } else {
                        0.0
                    };
                    [v, v]
                })
                .collect();
            let buf = AudioBuffer {
                role: AudioRole::Desktop,
                sample_rate: 48_000,
                channels: 2,
                timestamp: Timestamp::from_nanos(ts),
                samples,
            };
            out.extend(enc.push(&buf).ok()?);
        }
        out.extend(enc.flush().ok()?);
        Some((meta, out))
    }

    fn picture_event(path: &Path) -> f64 {
        let mut t = 0.0;
        while t < 8.0 {
            let (_, _, rgb) = frame_at(path, t, 64).unwrap();
            let mean = rgb.iter().map(|v| *v as f64).sum::<f64>() / rgb.len() as f64;
            if mean > 110.0 {
                return t;
            }
            t += 1.0 / 30.0;
        }
        panic!("the picture never changes");
    }

    fn sound_event(path: &Path) -> f64 {
        let (_, audio_start) = first_pts(path).unwrap();
        let lead = audio_start.unwrap_or(0.0);
        let stop = Arc::new(AtomicBool::new(false));
        let rx = spawn_audio(path, 0.0, 0, stop);
        let mut at = 0usize;
        for chunk in rx.iter() {
            if let Some(i) = chunk.iter().position(|v| v.abs() > 0.1) {
                return lead + (at + i) as f64 / 2.0 / 48_000.0;
            }
            at += chunk.len();
        }
        panic!("the sound never starts");
    }

    fn scenario(name: &str, first_ms: i64, offset_ms: i64) -> Option<(f64, f64)> {
        let (video, params) = video_packets(first_ms, 4, 2_000)?;
        let (meta, audio) = audio_packets(first_ms, 4, 2_000)?;
        let mut ring = PacketRing::new(usize::MAX / 4);
        for p in audio {
            ring.push(p);
        }
        let start = video.first().unwrap().timestamp.as_nanos();
        let offset = offset_ms * 1_000_000;
        let parts = vec![(meta, clip_audio(&ring, start, offset))];
        let dir = std::env::temp_dir().join(format!("sc-sync-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clip.mp4");
        write_clip(&video, &params, &parts, &path).unwrap();
        let out = (picture_event(&path), sound_event(&path));
        let _ = std::fs::remove_dir_all(&dir);
        Some(out)
    }

    #[test]
    fn sound_and_picture_line_up_whenever_capture_started_late() {
        for (name, first_ms) in [("a", 0), ("b", 120), ("c", 700), ("d", 2_300)] {
            let Some((picture, sound)) = scenario(name, first_ms, 0) else {
                return;
            };
            assert!(
                (sound - picture).abs() < 0.09,
                "first frame at {first_ms} ms: picture {picture:.3}s, sound {sound:.3}s"
            );
        }
    }

    #[test]
    fn the_sync_offset_moves_the_sound_later_or_earlier() {
        let Some((picture, base)) = scenario("base", 700, 0) else {
            return;
        };
        let (_, later) = scenario("later", 700, 250).unwrap();
        let (_, earlier) = scenario("earlier", 700, -250).unwrap();
        assert!(((later - base) - 0.25).abs() < 0.04, "{later} vs {base}");
        assert!(
            ((earlier - base) + 0.25).abs() < 0.04,
            "{earlier} vs {base}"
        );
        assert!((base - picture).abs() < 0.09);
    }

    #[test]
    fn audio_selection_follows_the_offset_and_never_precedes_the_picture() {
        let (meta, audio) = match audio_packets(0, 3, 0) {
            Some(a) => a,
            None => return,
        };
        let _ = meta;
        let mut ring = PacketRing::new(usize::MAX / 4);
        for p in audio {
            ring.push(p);
        }
        let start = 1_000_000_000;
        let plain = clip_audio(&ring, start, 0);
        assert!(plain.iter().all(|p| p.timestamp.as_nanos() >= start));
        let later = clip_audio(&ring, start, 300_000_000);
        assert!(later.iter().all(|p| p.timestamp.as_nanos() >= start));
        assert!(later.first().unwrap().timestamp.as_nanos() - start < 25_000_000);
        let earlier = clip_audio(&ring, start, -300_000_000);
        assert!(earlier.iter().all(|p| p.timestamp.as_nanos() >= start));
        assert!(earlier.len() < plain.len());
        let ends = |sound: &[EncodedPacket]| sound.last().unwrap().timestamp;
        assert!(ends(&later) <= ends(&plain), "sound past the last picture");
    }
}
