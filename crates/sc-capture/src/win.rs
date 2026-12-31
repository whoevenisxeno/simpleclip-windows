use crate::gpu::{self, Follower};
use crate::{Error, Options, Result};
use sc_core::audio::{AudioBuffer, AudioDevice, AudioRole};
use sc_core::capture::{FramePool, MonitorInfo, VideoFrame};
use sc_core::time::{frames_to_ns, ns_to_frames, Timestamp, LONG_GAP_NS};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};
use windows_capture::capture::{CaptureControl, Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::monitor::Monitor;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
    MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
};

type BoxErr = Box<dyn std::error::Error + Send + Sync>;

/// Where frames are kept. Until the encoder is chosen both copies are made,
/// because a still screen may send nothing more for a long while.
#[derive(Clone, Copy, PartialEq, Default)]
pub(crate) enum Keep {
    #[default]
    Both,
    Memory,
    Card,
}

#[derive(Default)]
pub(crate) struct Slot {
    pub(crate) keep: Keep,
    /// Counts the pictures delivered, which only happens on change.
    pub(crate) serial: u64,
    /// Set while Graphics Capture only has old pictures to give, so that they
    /// do not overwrite the ones taken in its place.
    pub(crate) frozen: bool,
    pub(crate) data: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) stride: u32,
    pub(crate) has_frame: bool,
    pub(crate) device: Option<ID3D11Device>,
    pub(crate) context: Option<ID3D11DeviceContext>,
    pub(crate) texture: Option<ID3D11Texture2D>,
}

// The device is switched to multithread protected before anything shares it.
unsafe impl Send for Slot {}

struct Grabber {
    slot: Arc<Mutex<Slot>>,
    scratch: Vec<u8>,
}

impl GraphicsCaptureApiHandler for Grabber {
    type Flags = Arc<Mutex<Slot>>;
    type Error = BoxErr;

    fn new(ctx: Context<Self::Flags>) -> std::result::Result<Self, Self::Error> {
        gpu::share_between_threads(&ctx.device_context);
        {
            let mut s = ctx.flags.lock().unwrap();
            s.device = Some(ctx.device.clone());
            s.context = Some(ctx.device_context.clone());
        }
        Ok(Self {
            slot: ctx.flags,
            scratch: Vec::new(),
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _control: InternalCaptureControl,
    ) -> std::result::Result<(), Self::Error> {
        let (w, h) = (frame.width(), frame.height());
        let (keep, frozen) = {
            let s = self.slot.lock().unwrap();
            (s.keep, s.frozen)
        };
        if frozen {
            return Ok(());
        }
        let mut s = if keep == Keep::Card {
            self.slot.lock().unwrap()
        } else {
            let fb = frame.buffer()?;
            let bytes = fb.as_nopadding_buffer(&mut self.scratch);
            let mut s = self.slot.lock().unwrap();
            s.data.clear();
            s.data.extend_from_slice(bytes);
            s
        };
        if keep != Keep::Memory {
            if s.texture
                .as_ref()
                .is_none_or(|t| gpu::size_of(t).1 != (w, h))
            {
                let device = s.device.as_ref().ok_or("no graphics device")?;
                s.texture = Some(gpu::spare_texture(device, frame.desc())?);
            }
            if let (Some(context), Some(texture)) = (&s.context, &s.texture) {
                unsafe { context.CopyResource(texture, frame.as_raw_texture()) };
            }
        }
        s.width = w;
        s.height = h;
        s.stride = w * 4;
        s.has_frame = true;
        s.serial += 1;
        Ok(())
    }
}

type Control = CaptureControl<Grabber, BoxErr>;

pub struct CaptureHandle {
    pub width: u32,
    pub height: u32,
    fps: u32,
    epoch: Instant,
    stop: Arc<AtomicBool>,
    slot: Arc<Mutex<Slot>>,
    control: Option<Control>,
    /// The monitor asked for, when another had to stand in for it.
    missing: Option<usize>,
    pacer: Option<JoinHandle<()>>,
    fullscreen: Option<JoinHandle<()>>,
    audio: Vec<JoinHandle<()>>,
}

/// One tick of the recording clock while frames stay on the graphics card.
pub struct GpuFrame<'a> {
    pub timestamp_ns: i64,
    slot: &'a Mutex<Slot>,
    scaler: &'a mut Follower,
}

impl GpuFrame<'_> {
    /// Converts and scales the newest screen picture into `texture`, an NV12
    /// `ID3D11Texture2D` on the capture's device.
    pub fn draw(&mut self, texture: *mut c_void, slice: usize) -> bool {
        let s = self.slot.lock().unwrap();
        let Some(source) = &s.texture else {
            return false;
        };
        let Some(target) = (unsafe { ID3D11Texture2D::from_raw_borrowed(&texture) }) else {
            return false;
        };
        match self.scaler.draw(source, target, slice as u32) {
            Ok(()) => true,
            Err(e) => {
                tracing::debug!(error = %e, "drawing the frame on the card failed");
                false
            }
        }
    }
}

impl CaptureHandle {
    /// The capture's `ID3D11Device`, for an encoder that shares it.
    pub fn d3d_device(&self) -> Option<*mut c_void> {
        self.slot
            .lock()
            .unwrap()
            .device
            .as_ref()
            .map(Interface::as_raw)
    }

    /// Sends frames in ordinary memory at the recording rate.
    pub fn feed_memory(&mut self, frames: crossbeam_channel::Sender<VideoFrame>) -> Result<()> {
        {
            let mut s = self.slot.lock().unwrap();
            s.keep = Keep::Memory;
            s.texture = None;
        }
        let (slot, stop) = (self.slot.clone(), self.stop.clone());
        let (epoch, fps, width, height) = (self.epoch, self.fps, self.width, self.height);
        self.pacer = Some(
            std::thread::Builder::new()
                .name("sc-capture-pacer".into())
                .spawn(move || pace_memory(slot, frames, stop, epoch, fps, width, height))
                .map_err(werr)?,
        );
        Ok(())
    }

    /// Calls `sink` at the recording rate with a frame it can draw at
    /// `out_width` by `out_height`. Nothing is copied into ordinary memory.
    pub fn feed_card(
        &mut self,
        out_width: u32,
        out_height: u32,
        mut sink: impl FnMut(&mut GpuFrame) + Send + 'static,
    ) -> Result<()> {
        let mut scaler = {
            let s = self.slot.lock().unwrap();
            let (Some(device), Some(context)) = (&s.device, &s.context) else {
                return Err(werr("no graphics device"));
            };
            Follower::new(
                device,
                context,
                (self.width, self.height),
                (out_width, out_height),
                self.fps,
            )
            .map_err(werr)?
        };
        {
            let mut s = self.slot.lock().unwrap();
            s.keep = Keep::Card;
            s.data = Vec::new();
        }
        let (slot, stop) = (self.slot.clone(), self.stop.clone());
        let (epoch, fps) = (self.epoch, self.fps);
        self.pacer = Some(
            std::thread::Builder::new()
                .name("sc-venc".into())
                .spawn(move || {
                    let mut changes = Changes::new(fps);
                    ticks(&stop, fps, || {
                        if !changes.due(&slot) {
                            return;
                        }
                        sink(&mut GpuFrame {
                            timestamp_ns: epoch.elapsed().as_nanos() as i64,
                            slot: &slot,
                            scaler: &mut scaler,
                        });
                    });
                })
                .map_err(werr)?,
        );
        Ok(())
    }

    /// The size of the screen now, which may no longer be the one recorded.
    pub fn screen_size(&self) -> (u32, u32) {
        let s = self.slot.lock().unwrap();
        (s.width & !1, s.height & !1)
    }

    /// Why no new picture can come from this capture any more, if so.
    pub fn lost(&self) -> Option<&'static str> {
        let device = self.slot.lock().unwrap().device.clone();
        if device.is_some_and(|d| unsafe { d.GetDeviceRemovedReason() }.is_err()) {
            return Some("The graphics card was reset");
        }
        self.control
            .as_ref()
            .is_none_or(|c| c.is_finished())
            .then_some("Windows stopped capturing the screen")
    }

    pub fn chosen_monitor_is_back(&self) -> bool {
        self.missing.is_some_and(|n| find_monitor(n).is_some())
    }

    pub fn latest_frame(&self) -> Option<VideoFrame> {
        let s = self.slot.lock().unwrap();
        if !s.has_frame {
            return None;
        }
        let (width, height) = (s.width & !1, s.height & !1);
        let (mut data, stride) = if s.keep == Keep::Card {
            // Only a screenshot or a game check needs the pixels, so they are
            // fetched from the card when asked for.
            let (device, context, texture) =
                (s.device.as_ref()?, s.context.as_ref()?, s.texture.as_ref()?);
            match gpu::read_back(device, context, texture) {
                Ok(read) => read,
                Err(e) => {
                    tracing::warn!(error = %e, "reading the screen back failed");
                    return None;
                }
            }
        } else {
            (s.data.clone(), s.stride)
        };
        let size = (stride * height) as usize;
        if data.len() < size {
            return None;
        }
        data.truncate(size);
        Some(VideoFrame {
            width,
            height,
            stride,
            timestamp: Timestamp::from_nanos(0),
            data: data.into(),
        })
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.pacer.take() {
            let _ = t.join();
        }
        if let Some(t) = self.fullscreen.take() {
            let _ = t.join();
        }
        if let Some(c) = self.control.take() {
            if let Err(e) = c.stop() {
                tracing::warn!(error = %e, "stopping graphics capture");
            }
        }
        for t in self.audio.drain(..) {
            let _ = t.join();
        }
    }
}

fn werr(e: impl std::fmt::Display) -> Error {
    Error::Windows(e.to_string())
}

/// By the number `list_monitors` gives it, which is not its place in the list.
fn find_monitor(number: usize) -> Option<Monitor> {
    Monitor::enumerate()
        .ok()?
        .into_iter()
        .find(|m| m.index().is_ok_and(|i| i == number))
}

/// The chosen monitor, or the main one and the number of the one missing.
fn pick_monitor(id: &str) -> Result<(Monitor, Option<usize>)> {
    let number = id.trim().parse().ok();
    if let Some(chosen) = number.and_then(find_monitor) {
        return Ok((chosen, None));
    }
    if let Some(monitor) = number {
        tracing::warn!(monitor, "monitor not found; using primary");
    }
    Ok((Monitor::primary().map_err(werr)?, number))
}

/// How long Windows may wait between two pictures. It only hands one over when
/// the screen refreshes, so this counts refreshes: 60 frames a second need every
/// second one at 144 Hz, and every one at 75 Hz.
fn update_every(fps: u32, refresh: Option<u32>) -> Duration {
    let hz = f64::from(refresh.filter(|hz| *hz > 0).unwrap_or(fps));
    // 119.88 Hz is told as 119, and is still twice 60.
    let refreshes = (hz / f64::from(fps) + 0.05).floor().max(1.0);
    Duration::from_secs_f64((refreshes - 0.5) / hz)
}

/// Starts capturing without choosing yet where the frames go.
pub fn start_idle(
    audio: Option<crossbeam_channel::Sender<AudioBuffer>>,
    opts: &Options,
) -> Result<CaptureHandle> {
    let epoch = Instant::now();
    let (monitor, missing) = pick_monitor(&opts.monitor_id)?;
    let slot = Arc::new(Mutex::new(Slot::default()));
    let fps = opts.fps.clamp(1, 240);

    let cursor = if opts.show_cursor {
        CursorCaptureSettings::WithCursor
    } else {
        CursorCaptureSettings::WithoutCursor
    };
    let paced =
        MinimumUpdateIntervalSettings::Custom(update_every(fps, monitor.refresh_rate().ok()));
    let make_settings = |border, interval| {
        Settings::new(
            monitor,
            cursor,
            border,
            SecondaryWindowSettings::Default,
            interval,
            DirtyRegionSettings::Default,
            ColorFormat::Bgra8,
            slot.clone(),
        )
    };
    // Older Windows can refuse either of these, so each is dropped in turn.
    let usual = MinimumUpdateIntervalSettings::Default;
    let attempts = [
        (DrawBorderSettings::WithoutBorder, paced),
        (DrawBorderSettings::Default, paced),
        (DrawBorderSettings::WithoutBorder, usual),
        (DrawBorderSettings::Default, usual),
    ];
    let mut control: Option<Control> = None;
    let mut refused = String::new();
    let mut attempts_refused = 0u32;
    for (border, interval) in attempts {
        match Grabber::start_free_threaded(make_settings(border, interval)) {
            Ok(c) => {
                control = Some(c);
                break;
            }
            Err(e) => {
                tracing::debug!(error = %e, "capture settings refused; trying plainer ones");
                refused = e.to_string();
                attempts_refused += 1;
            }
        }
    }
    let control = control.ok_or_else(|| werr(refused))?;
    tracing::info!(
        monitor = %opts.monitor_id,
        cursor = opts.show_cursor,
        fps,
        attempts_refused = attempts_refused,
        "graphics capture started"
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    let (width, height) = loop {
        {
            let s = slot.lock().unwrap();
            if s.has_frame {
                break (s.width & !1, s.height & !1);
            }
        }
        if Instant::now() > deadline {
            let _ = control.stop();
            return Err(werr("no frame received from Graphics Capture"));
        }
        std::thread::sleep(Duration::from_millis(10));
    };

    let stop = Arc::new(AtomicBool::new(false));

    let mut audio_threads = Vec::new();
    if let Some(tx) = audio {
        let mut sources = Vec::new();
        if opts.desktop_audio {
            sources.push(Source {
                role: AudioRole::Desktop,
                device: opts.audio_device.clone(),
            });
        }
        if opts.mic_enabled {
            sources.push(Source {
                role: AudioRole::Microphone,
                device: opts.mic_device.clone(),
            });
        }
        for src in sources {
            let (tx, stop) = (tx.clone(), stop.clone());
            audio_threads.push(
                std::thread::Builder::new()
                    .name(format!("sc-capture-{}", src.label().replace(' ', "-")))
                    .spawn(move || capture_audio(tx, epoch, stop, src))
                    .map_err(werr)?,
            );
        }
    }

    let fallback = opts
        .fullscreen_fallback
        .unwrap_or_else(|| !crate::exclusive::on_nvidia(&slot));
    tracing::info!(fallback, "fullscreen game fallback");
    let fullscreen = {
        let (slot, stop) = (slot.clone(), stop.clone());
        let screen = monitor.as_raw_hmonitor() as isize;
        let size = (width, height);
        Some(
            std::thread::Builder::new()
                .name("sc-capture-fullscreen".into())
                .spawn(move || crate::exclusive::watch(slot, stop, screen, size, fps, fallback))
                .map_err(werr)?,
        )
    };

    Ok(CaptureHandle {
        width,
        height,
        fps,
        epoch,
        stop,
        slot,
        control: Some(control),
        missing,
        pacer: None,
        fullscreen,
        audio: audio_threads,
    })
}

/// Runs `tick` `fps` times a second until told to stop.
fn ticks(stop: &AtomicBool, fps: u32, mut tick: impl FnMut()) {
    let period = Duration::from_nanos(1_000_000_000 / fps as u64);
    let mut next = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        next += period;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > period * 4 {
            next = now;
        }
        tick();
    }
}

/// A still screen is only encoded this often.
const STILL_EVERY: Duration = Duration::from_millis(500);
/// Encoders hold back up to this many pictures until more come. A picture that
/// stops is sent as often again, or a clip would end before its last change.
const HELD_BACK: u32 = 3;

/// Decides whether a tick of the clock has anything worth encoding.
struct Changes {
    seen: u64,
    sent: Option<Instant>,
    again: u32,
    still_every: Duration,
}

impl Changes {
    fn new(fps: u32) -> Self {
        Self {
            seen: 0,
            sent: None,
            again: 0,
            // Half a period early, so the tick it falls on is not missed.
            still_every: STILL_EVERY
                .saturating_sub(Duration::from_nanos(500_000_000 / u64::from(fps.max(1)))),
        }
    }

    fn due(&mut self, slot: &Mutex<Slot>) -> bool {
        let serial = slot.lock().unwrap().serial;
        self.take(serial, Instant::now())
    }

    fn take(&mut self, serial: u64, now: Instant) -> bool {
        let changed = serial != self.seen;
        let stale = self
            .sent
            .is_none_or(|at| now.duration_since(at) >= self.still_every);
        let due = changed || stale || self.again > 0;
        if changed {
            self.again = HELD_BACK;
        } else {
            self.again = self.again.saturating_sub(1);
        }
        if due {
            self.seen = serial;
            self.sent = Some(now);
        }
        due
    }
}

fn same_size(slot: &Mutex<Slot>, width: u32, height: u32, warned: &mut bool) -> bool {
    let s = slot.lock().unwrap();
    let same = s.width & !1 == width && s.height & !1 == height;
    if !same && !*warned {
        tracing::warn!(
            "capture size changed ({}x{} -> {}x{}); waiting to start over at the new one",
            width,
            height,
            s.width,
            s.height
        );
        *warned = true;
    }
    same
}

fn pace_memory(
    slot: Arc<Mutex<Slot>>,
    tx: crossbeam_channel::Sender<VideoFrame>,
    stop: Arc<AtomicBool>,
    epoch: Instant,
    fps: u32,
    width: u32,
    height: u32,
) {
    let pool = FramePool::new(1);
    let mut warned = false;
    let mut changes = Changes::new(fps);
    let (mut sent, mut dropped, mut report) = (0u32, 0u32, Instant::now());
    ticks(&stop, fps, || {
        if !same_size(&slot, width, height, &mut warned) || !changes.due(&slot) {
            return;
        }
        let frame = {
            let s = slot.lock().unwrap();
            let Some(data) = s.data.get(..(s.stride * height) as usize) else {
                return;
            };
            VideoFrame {
                width,
                height,
                stride: s.stride,
                timestamp: Timestamp::from_nanos(epoch.elapsed().as_nanos() as i64),
                data: pool.copy_of(data),
            }
        };
        match tx.try_send(frame) {
            Ok(()) => sent += 1,
            Err(_) => dropped += 1,
        }
        if report.elapsed() >= Duration::from_secs(5) {
            tracing::debug!(sent, dropped, "capture pacer, last 5s");
            (sent, dropped, report) = (0, 0, Instant::now());
        }
    });
}

const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;

#[derive(Clone)]
struct Source {
    role: AudioRole,
    device: String,
}

impl Source {
    fn is_loopback(&self) -> bool {
        self.role == AudioRole::Desktop
    }

    fn label(&self) -> &'static str {
        match self.role {
            AudioRole::Desktop => "desktop audio",
            AudioRole::Microphone => "microphone",
        }
    }
}

fn capture_audio(
    tx: crossbeam_channel::Sender<AudioBuffer>,
    epoch: Instant,
    stop: Arc<AtomicBool>,
    src: Source,
) {
    if let Err(e) = wasapi::initialize_mta().ok() {
        tracing::warn!(error = %e, "COM init for audio failed");
        return;
    }
    let mut produced_frames: u64 = 0;
    let t0 = epoch.elapsed();
    let mut failures = 0u32;
    while !stop.load(Ordering::Relaxed) {
        if let Err(e) = audio_session(&tx, epoch, t0, &stop, &src, &mut produced_frames) {
            failures += 1;
            if failures == 1 {
                tracing::warn!(error = %e, source = src.label(), "audio capture interrupted; retrying");
            }
            // Filled up in small steps, because the other source waits for this
            // one, and a clip saved now would lack the sound of that wait.
            for _ in 0..10 {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
                pad_silence(&tx, src.role, epoch, t0, &mut produced_frames);
            }
        }
    }
}

const BEHIND_LIMIT: u64 = RATE as u64 / 20;
const AHEAD_LIMIT: u64 = RATE as u64 / 16;
const AHEAD_KEEP: u64 = RATE as u64 / 100;
const FADE_FRAMES: usize = 96;

#[derive(Debug, PartialEq)]
enum Correction {
    None,
    Pad(u64),
    Drop(u64),
}

fn correction(expected: u64, produced: u64, incoming: u64) -> Correction {
    let have = produced + incoming;
    if expected > have + BEHIND_LIMIT {
        Correction::Pad(expected - have)
    } else if have > expected + AHEAD_LIMIT {
        Correction::Drop(((have - expected).saturating_sub(AHEAD_KEEP)).min(incoming))
    } else {
        Correction::None
    }
}

fn drop_front(samples: &mut Vec<f32>, frames: u64) {
    let cut = (frames as usize * CHANNELS as usize).min(samples.len());
    samples.drain(..cut);
    let ramp = FADE_FRAMES.min(samples.len() / CHANNELS as usize);
    for f in 0..ramp {
        let g = f as f32 / ramp as f32;
        for c in 0..CHANNELS as usize {
            samples[f * CHANNELS as usize + c] *= g;
        }
    }
}

fn expected_frames(epoch: Instant, t0: Duration) -> u64 {
    let elapsed = epoch.elapsed().saturating_sub(t0);
    ns_to_frames(elapsed.as_nanos() as i64, RATE) as u64
}

/// Fills a hole with silence, or only moves past it after the PC has slept.
fn pad(
    tx: &crossbeam_channel::Sender<AudioBuffer>,
    role: AudioRole,
    t0: Duration,
    produced_frames: &mut u64,
    gap: u64,
) {
    if gap > ns_to_frames(LONG_GAP_NS, RATE) as u64 {
        *produced_frames += gap;
        return;
    }
    let silence = vec![0.0; gap as usize * CHANNELS as usize];
    send(tx, role, t0, produced_frames, silence);
}

fn pad_silence(
    tx: &crossbeam_channel::Sender<AudioBuffer>,
    role: AudioRole,
    epoch: Instant,
    t0: Duration,
    produced_frames: &mut u64,
) {
    if let Correction::Pad(gap) = correction(expected_frames(epoch, t0), *produced_frames, 0) {
        pad(tx, role, t0, produced_frames, gap);
    }
}

fn settle(
    tx: &crossbeam_channel::Sender<AudioBuffer>,
    role: AudioRole,
    epoch: Instant,
    t0: Duration,
    produced_frames: &mut u64,
    samples: &mut Vec<f32>,
) {
    let incoming = (samples.len() / CHANNELS as usize) as u64;
    match correction(expected_frames(epoch, t0), *produced_frames, incoming) {
        Correction::Pad(gap) => pad(tx, role, t0, produced_frames, gap),
        Correction::Drop(frames) => drop_front(samples, frames),
        Correction::None => {}
    }
}

fn send(
    tx: &crossbeam_channel::Sender<AudioBuffer>,
    role: AudioRole,
    t0: Duration,
    produced_frames: &mut u64,
    samples: Vec<f32>,
) {
    let frames = (samples.len() / CHANNELS as usize) as u64;
    let ts = t0.as_nanos() as i64 + frames_to_ns(*produced_frames as i64, RATE);
    *produced_frames += frames;
    let _ = tx.send(AudioBuffer {
        role,
        sample_rate: RATE,
        channels: CHANNELS,
        timestamp: Timestamp::from_nanos(ts),
        samples,
    });
}

fn audio_session(
    tx: &crossbeam_channel::Sender<AudioBuffer>,
    epoch: Instant,
    t0: Duration,
    stop: &AtomicBool,
    src: &Source,
    produced_frames: &mut u64,
) -> std::result::Result<(), BoxErr> {
    use wasapi::{
        DeviceEnumerator, DeviceEventCallbacks, Direction, Role, SampleType, StreamMode, WaveFormat,
    };

    let enumerator = DeviceEnumerator::new()?;
    let kind = if src.is_loopback() {
        Direction::Render
    } else {
        Direction::Capture
    };
    // Set by Windows before the device is picked, so no change is missed.
    let moved = Arc::new(AtomicBool::new(false));
    let _watch = if src.device.is_empty() {
        let mut events = DeviceEventCallbacks::new();
        let moved = moved.clone();
        events.set_default_device_callback(move |direction, role, _| {
            if direction == kind && matches!(role, Role::Console) {
                moved.store(true, Ordering::Relaxed);
            }
        });
        enumerator.register_notification_callback(events).ok()
    } else {
        None
    };
    let dev = if src.device.is_empty() {
        enumerator.get_default_device(&kind)?
    } else {
        enumerator.get_device(&src.device)?
    };
    let mut client = dev.get_iaudioclient()?;
    let fmt = WaveFormat::new(
        32,
        32,
        &SampleType::Float,
        RATE as usize,
        CHANNELS as usize,
        None,
    );
    let (period, _min) = client.get_device_period()?;
    client.initialize_client(
        &fmt,
        &Direction::Capture,
        &StreamMode::PollingShared {
            autoconvert: true,
            buffer_duration_hns: period.max(1_000_000),
        },
    )?;
    let cap = client.get_audiocaptureclient()?;
    let block = fmt.get_blockalign() as usize;
    client.start_stream()?;
    tracing::info!(device = %dev.get_friendlyname().unwrap_or_default(), source = src.label(), "audio capture started");

    let mut buf = vec![0u8; block * RATE as usize / 2];
    while !stop.load(Ordering::Relaxed) {
        if moved.load(Ordering::Relaxed) {
            tracing::info!(
                source = src.label(),
                "the default device changed; moving to it"
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        let mut samples: Vec<f32> = Vec::new();
        while let Some(n) = cap.get_next_packet_size()? {
            if n == 0 {
                break;
            }
            let (frames, _info) = cap.read_from_device(&mut buf)?;
            samples.extend(
                buf[..frames as usize * block]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes(*c)),
            );
        }
        settle(tx, src.role, epoch, t0, produced_frames, &mut samples);
        if !samples.is_empty() {
            send(tx, src.role, t0, produced_frames, samples);
        }
    }
    let _ = client.stop_stream();
    Ok(())
}

pub fn list_monitors() -> Result<Vec<MonitorInfo>> {
    let primary = Monitor::primary().ok();
    Monitor::enumerate()
        .map_err(werr)?
        .into_iter()
        .map(|m| {
            let index = m.index().map_err(werr)?;
            let origin = monitor_origin(&m);
            Ok(MonitorInfo {
                id: index.to_string(),
                name: m.name().unwrap_or_else(|_| format!("Display {index}")),
                width: m.width().unwrap_or(0),
                height: m.height().unwrap_or(0),
                refresh_mhz: m.refresh_rate().unwrap_or(0) * 1000,
                primary: primary == Some(m),
                x: origin.0,
                y: origin.1,
            })
        })
        .collect()
}

pub fn list_audio_devices() -> Result<Vec<AudioDevice>> {
    use wasapi::{DeviceEnumerator, Direction};
    let _ = wasapi::initialize_mta();
    let en = DeviceEnumerator::new().map_err(werr)?;
    let mut out = Vec::new();
    for (dir, is_monitor) in [(Direction::Render, true), (Direction::Capture, false)] {
        let coll = en.get_device_collection(&dir).map_err(werr)?;
        for dev in &coll {
            let dev = dev.map_err(werr)?;
            out.push(AudioDevice {
                id: dev.get_id().map_err(werr)?,
                name: dev.get_friendlyname().unwrap_or_default(),
                is_monitor,
            });
        }
    }
    Ok(out)
}

fn monitor_origin(m: &Monitor) -> (i32, i32) {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let ok = unsafe { GetMonitorInfoW(HMONITOR(m.as_raw_hmonitor()), &mut info) }.as_bool();
    if ok {
        (info.rcMonitor.left, info.rcMonitor.top)
    } else {
        (0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: u64 = RATE as u64;

    #[test]
    fn every_kept_frame_can_get_a_new_picture_whatever_the_screen_refreshes_at() {
        for fps in [30, 50, 60, 120] {
            for hz in [59, 60, 75, 100, 119, 120, 143, 144, 165, 240, 360] {
                let refresh = 1.0 / f64::from(hz);
                let wait = update_every(fps, Some(hz)).as_secs_f64();
                let gap = (wait / refresh).ceil() * refresh;
                let needed = (1.0 / f64::from(fps)).max(refresh);
                assert!(gap <= needed * 1.02, "{fps} fps at {hz} Hz: {gap}");
                assert!(gap > needed / 2.0, "{fps} fps at {hz} Hz takes too many");
            }
        }
        assert!(update_every(60, None) < Duration::from_millis(16));
    }

    #[test]
    fn a_still_screen_is_encoded_twice_a_second() {
        let start = Instant::now();
        let mut c = Changes::new(60);
        let sent = (0..600u64)
            .filter(|i| c.take(1, start + Duration::from_nanos(i * 16_666_667)))
            .count();
        assert!((20..=25).contains(&sent), "{sent}");
    }

    #[test]
    fn a_picture_that_stops_is_sent_again_so_the_encoder_lets_go_of_it() {
        let start = Instant::now();
        let mut c = Changes::new(60);
        let sent: Vec<bool> = [1, 2, 2, 2, 2, 2, 2]
            .into_iter()
            .enumerate()
            .map(|(i, serial)| c.take(serial, start + Duration::from_millis(16 * i as u64)))
            .collect();
        assert_eq!(sent, [true, true, true, true, true, false, false]);
    }

    #[test]
    fn a_missing_sound_device_leaves_no_long_hole() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let stop = Arc::new(AtomicBool::new(false));
        let quit = stop.clone();
        let src = Source {
            role: AudioRole::Microphone,
            device: "no such device".into(),
        };
        let thread = std::thread::spawn(move || capture_audio(tx, Instant::now(), quit, src));
        std::thread::sleep(Duration::from_millis(1_500));
        stop.store(true, Ordering::Relaxed);
        thread.join().unwrap();
        let longest = rx.iter().map(|b| b.samples.len() / 2).max().unwrap_or(0);
        assert!(longest > 0 && longest < RATE as usize / 2, "{longest}");
    }

    #[test]
    fn a_moving_screen_is_encoded_every_tick() {
        let start = Instant::now();
        let mut c = Changes::new(60);
        let sent = (0..600u64)
            .filter(|i| c.take(i + 1, start + Duration::from_nanos(i * 16_666_667)))
            .count();
        assert_eq!(sent, 600);
    }

    #[test]
    fn a_steady_stream_needs_no_correction() {
        assert_eq!(correction(R, R - 480, 480), Correction::None);
        assert_eq!(correction(R, R + 1_000, 0), Correction::None);
        assert_eq!(correction(R + 2_000, R, 0), Correction::None);
    }

    #[test]
    fn a_stream_that_fell_behind_is_padded_with_silence() {
        assert_eq!(correction(R, R / 2, 480), Correction::Pad(R / 2 - 480));
        assert_eq!(correction(R / 2, 0, 0), Correction::Pad(R / 2));
    }

    #[test]
    fn a_stream_that_ran_ahead_has_the_excess_dropped() {
        let ahead = R / 8;
        assert_eq!(
            correction(R, R + ahead - 10_000, 10_000),
            Correction::Drop(ahead - R / 100)
        );
    }

    #[test]
    fn the_time_of_the_sound_is_right_after_a_week() {
        let week = 7 * 24 * 3600;
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut produced = week * R;
        let silence = vec![0.0; 960];
        send(
            &tx,
            AudioRole::Desktop,
            Duration::ZERO,
            &mut produced,
            silence,
        );
        let at = rx.recv().unwrap().timestamp.as_nanos();
        assert_eq!(at, week as i64 * 1_000_000_000);
        let Some(epoch) = Instant::now().checked_sub(Duration::from_secs(week)) else {
            return; // the PC has not been on for that long
        };
        let expected = expected_frames(epoch, Duration::ZERO);
        assert!(expected.abs_diff(week * R) < R, "{expected}");
    }

    #[test]
    fn only_a_short_hole_is_filled_with_silence() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut produced = 0;
        pad(
            &tx,
            AudioRole::Desktop,
            Duration::ZERO,
            &mut produced,
            2 * R,
        );
        assert_eq!(rx.try_recv().unwrap().samples.len() as u64, 4 * R);
        let night = 8 * 3600 * R;
        pad(
            &tx,
            AudioRole::Desktop,
            Duration::ZERO,
            &mut produced,
            night,
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(produced, night + 2 * R);
    }

    #[test]
    fn dropping_never_takes_more_than_arrived() {
        assert_eq!(correction(R, R * 2, 480), Correction::Drop(480));
        assert_eq!(correction(R, R * 2, 0), Correction::Drop(0));
    }

    #[test]
    fn dropping_fades_the_rest_back_in_without_a_click() {
        let mut s = vec![0.5f32; 2 * 1000];
        drop_front(&mut s, 300);
        assert_eq!(s.len(), 2 * 700);
        assert_eq!(s[0], 0.0);
        assert!(s[2] > 0.0 && s[2] < 0.05);
        assert!((s[2 * FADE_FRAMES] - 0.5).abs() < 1e-6);
        assert_eq!(*s.last().unwrap(), 0.5);
    }

    #[test]
    fn dropping_more_than_there_is_leaves_nothing() {
        let mut s = vec![0.5f32; 20];
        drop_front(&mut s, 500);
        assert!(s.is_empty());
    }

    #[test]
    fn a_slow_drift_is_pulled_back_in_small_steps() {
        let mut produced: u64 = 0;
        let mut dropped = 0u64;
        for tick in 1..=6_000u64 {
            let expected = tick * 480;
            let incoming = 481;
            match correction(expected, produced, incoming) {
                Correction::Drop(n) => {
                    dropped += n;
                    produced += incoming - n;
                }
                _ => produced += incoming,
            }
        }
        let expected = 6_000 * 480;
        assert!(
            produced.abs_diff(expected) <= AHEAD_LIMIT,
            "{produced} vs {expected}"
        );
        assert!(dropped > 0);
    }
}
