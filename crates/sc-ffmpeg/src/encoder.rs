use crate::{Error, Result};
use ffmpeg_next::ffi;
use sc_core::encode::{Codec, EncodedPacket, EncoderKind, Wanted};
use sc_core::time::{Timestamp, LONG_GAP_NS};
use std::ffi::CString;
use std::ptr;

const TIMEBASE_HZ: i64 = 1_000_000;

/// `AVD3D11VADeviceContext`, which the bindings leave out.
#[repr(C)]
struct D3d11Device {
    device: *mut std::ffi::c_void,
    device_context: *mut std::ffi::c_void,
    video_device: *mut std::ffi::c_void,
    video_context: *mut std::ffi::c_void,
    lock: *mut std::ffi::c_void,
    unlock: *mut std::ffi::c_void,
    lock_ctx: *mut std::ffi::c_void,
    bind_flags: u32,
    misc_flags: u32,
}

/// `AVD3D11VAFramesContext`.
#[repr(C)]
struct D3d11Frames {
    texture: *mut std::ffi::c_void,
    bind_flags: u32,
    misc_flags: u32,
    texture_infos: *mut std::ffi::c_void,
}

const D3D11_BIND_RENDER_TARGET: u32 = 0x20;

pub struct Encoder {
    ctx: *mut ffi::AVCodecContext,
    device: *mut ffi::AVBufferRef,
    frames: *mut ffi::AVBufferRef,
    width: i32,
    height: i32,
    base_ns: Option<i64>,
    kind: EncoderKind,
    name: &'static str,
    key_every_us: i64,
    last_key_us: Option<i64>,
    last_us: i64,
    bgra: bool,
}

unsafe impl Send for Encoder {}

impl Encoder {
    /// An H.264 encoder fed from ordinary memory.
    pub fn new(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        gop_frames: u32,
        gpu_convert: bool,
    ) -> Result<Self> {
        let want = Wanted {
            codec: Codec::H264,
            width,
            height,
            fps,
            bitrate_kbps,
            gop_frames,
        };
        Self::in_memory(want, gpu_convert)
    }

    pub fn in_memory(want: Wanted, gpu_convert: bool) -> Result<Self> {
        crate::init()?;
        let mut last_err = Error::NoEncoder {
            codec: crate::codec_name(want.codec),
        };
        let forced = std::env::var("SC_ENCODER").ok();
        for &(kind, name) in crate::encode_order(want.codec) {
            if forced.as_deref().is_some_and(|f| f != name) {
                continue;
            }
            let modes: &[bool] = if gpu_convert && bgra_capable(kind) {
                &[true, false]
            } else {
                &[false]
            };
            for &bgra in modes {
                let mut enc = Self::closed(kind, name, want, bgra);
                match unsafe { enc.open(want) } {
                    Ok(()) => {
                        tracing::info!(encoder = name, bgra, "video encoder opened");
                        return Ok(enc);
                    }
                    Err(e) => {
                        tracing::debug!(encoder = name, bgra, error = %e, "encoder unavailable");
                        enc.cleanup();
                        last_err = e;
                    }
                }
            }
        }
        Err(last_err)
    }

    fn closed(kind: EncoderKind, name: &'static str, want: Wanted, bgra: bool) -> Self {
        Self {
            ctx: ptr::null_mut(),
            device: ptr::null_mut(),
            frames: ptr::null_mut(),
            width: want.width as i32,
            height: want.height as i32,
            base_ns: None,
            kind,
            name,
            key_every_us: key_every_us(want.gop_frames, want.fps),
            last_key_us: None,
            last_us: 0,
            bgra,
        }
    }

    /// An encoder that takes NV12 textures living on `device`, an
    /// `ID3D11Device`, so frames never pass through ordinary memory.
    ///
    /// # Safety
    /// `device` must be a live `ID3D11Device` pointer.
    pub unsafe fn on_gpu(device: *mut std::ffi::c_void, want: Wanted) -> Result<Self> {
        crate::init()?;
        let mut last_err = Error::NoEncoder {
            codec: crate::codec_name(want.codec),
        };
        let forced = std::env::var("SC_ENCODER").ok();
        for &(kind, name) in crate::encode_order(want.codec) {
            if !matches!(kind, EncoderKind::Nvenc | EncoderKind::Amf)
                || forced.as_deref().is_some_and(|f| f != name)
            {
                continue;
            }
            let mut enc = Self::closed(kind, name, want, false);
            match enc.open_on(device, want) {
                Ok(()) => {
                    tracing::info!(encoder = name, "video encoder opened on the graphics card");
                    return Ok(enc);
                }
                Err(e) => {
                    tracing::debug!(encoder = name, error = %e, "encoder can't stay on the card");
                    enc.cleanup();
                    last_err = e;
                }
            }
        }
        Err(last_err)
    }

    unsafe fn open_on(&mut self, device: *mut std::ffi::c_void, want: Wanted) -> Result<()> {
        let fail = |ctx: &'static str, code: i32| Error::Av { code, ctx };
        self.device = ffi::av_hwdevice_ctx_alloc(ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA);
        if self.device.is_null() {
            return Err(fail("av_hwdevice_ctx_alloc", -1));
        }
        let dctx = (*self.device).data as *mut ffi::AVHWDeviceContext;
        let d3d = (*dctx).hwctx as *mut D3d11Device;
        // ffmpeg releases the device when the context goes, so give it a reference.
        add_ref(device);
        (*d3d).device = device;
        let rc = ffi::av_hwdevice_ctx_init(self.device);
        if rc < 0 {
            return Err(fail("av_hwdevice_ctx_init", rc));
        }
        self.frames = ffi::av_hwframe_ctx_alloc(self.device);
        if self.frames.is_null() {
            return Err(fail("av_hwframe_ctx_alloc", -1));
        }
        let fctx = (*self.frames).data as *mut ffi::AVHWFramesContext;
        (*fctx).format = ffi::AVPixelFormat::AV_PIX_FMT_D3D11;
        (*fctx).sw_format = ffi::AVPixelFormat::AV_PIX_FMT_NV12;
        (*fctx).width = self.width;
        (*fctx).height = self.height;
        (*((*fctx).hwctx as *mut D3d11Frames)).bind_flags = D3D11_BIND_RENDER_TARGET;
        let rc = ffi::av_hwframe_ctx_init(self.frames);
        if rc < 0 {
            return Err(fail("av_hwframe_ctx_init", rc));
        }
        self.open(want)
    }

    /// Takes a texture from the encoder's own pool, lets `draw` fill it (the
    /// `ID3D11Texture2D` and the slice in it) and encodes it.
    pub fn push_texture(
        &mut self,
        pts_nanos: i64,
        draw: impl FnOnce(*mut std::ffi::c_void, usize) -> bool,
    ) -> Result<Vec<EncodedPacket>> {
        unsafe {
            let mut frame = ffi::av_frame_alloc();
            let rc = ffi::av_hwframe_get_buffer(self.frames, frame, 0);
            if rc < 0 {
                ffi::av_frame_free(&mut frame);
                return Err(Error::Av {
                    code: rc,
                    ctx: "av_hwframe_get_buffer",
                });
            }
            if !draw((*frame).data[0].cast(), (*frame).data[1] as usize) {
                ffi::av_frame_free(&mut frame);
                return Ok(Vec::new());
            }
            self.encode(frame, pts_nanos)
        }
    }

    /// Sends a filled frame, which is freed, and takes what the encoder has.
    unsafe fn encode(
        &mut self,
        mut frame: *mut ffi::AVFrame,
        pts_nanos: i64,
    ) -> Result<Vec<EncodedPacket>> {
        let base = *self.base_ns.get_or_insert(pts_nanos);
        let pts = (pts_nanos - base) / (1_000_000_000 / TIMEBASE_HZ);
        if self.key_due(pts) {
            (*frame).pict_type = ffi::AVPictureType::AV_PICTURE_TYPE_I;
        }
        (*frame).pts = pts;
        let rc = ffi::avcodec_send_frame(self.ctx, frame);
        ffi::av_frame_free(&mut frame);
        if rc < 0 {
            return Err(Error::Av {
                code: rc,
                ctx: "avcodec_send_frame",
            });
        }
        self.drain()
    }

    /// Makes the next picture a keyframe, playable without what came before.
    pub fn start_afresh(&mut self) {
        self.last_key_us = None;
    }

    /// Whether the frame at `pts_us` should start afresh. Counted in time, not
    /// frames, so clips can still be cut anywhere when frames are far apart.
    /// Always after a long gap, where the replay buffer starts over.
    fn key_due(&mut self, pts_us: i64) -> bool {
        let gap_us = pts_us - std::mem::replace(&mut self.last_us, pts_us);
        let due = gap_us > LONG_GAP_NS / 1000
            || self
                .last_key_us
                .is_none_or(|last| pts_us - last >= self.key_every_us);
        if due {
            self.last_key_us = Some(pts_us);
        }
        due
    }

    pub fn kind(&self) -> EncoderKind {
        self.kind
    }

    pub fn takes_bgra(&self) -> bool {
        self.bgra
    }
}

impl Encoder {
    unsafe fn open(&mut self, want: Wanted) -> Result<()> {
        let (fps, bitrate, gop) = (
            want.fps as i32,
            i64::from(want.bitrate_kbps),
            want.gop_frames as i32,
        );
        let cname = CString::new(self.name).unwrap();
        let codec = ffi::avcodec_find_encoder_by_name(cname.as_ptr());
        if codec.is_null() {
            return Err(Error::NoEncoder { codec: self.name });
        }
        self.ctx = ffi::avcodec_alloc_context3(codec);
        if self.ctx.is_null() {
            return Err(Error::Av {
                code: -1,
                ctx: "avcodec_alloc_context3",
            });
        }
        let c = &mut *self.ctx;
        c.width = self.width;
        c.height = self.height;
        c.time_base = ffi::AVRational {
            num: 1,
            den: TIMEBASE_HZ as i32,
        };
        c.framerate = ffi::AVRational { num: fps, den: 1 };
        c.pix_fmt = if self.bgra {
            bgra_format(self.kind)
        } else if self.frames.is_null() {
            ffi::AVPixelFormat::AV_PIX_FMT_NV12
        } else {
            ffi::AVPixelFormat::AV_PIX_FMT_D3D11
        };
        if want.codec == Codec::Hevc {
            // The tag players outside ffmpeg expect in an MP4.
            c.codec_tag = u32::from_le_bytes(*b"hvc1");
        }
        c.bit_rate = bitrate * 1000;
        c.gop_size = gop;
        c.max_b_frames = 0;
        if !self.frames.is_null() {
            c.hw_frames_ctx = ffi::av_buffer_ref(self.frames);
        }
        c.flags |= ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
        c.rc_max_rate = bitrate * 1000;
        c.rc_buffer_size = (bitrate * 1000) as i32;
        c.colorspace = ffi::AVColorSpace::AVCOL_SPC_BT709;
        c.color_primaries = ffi::AVColorPrimaries::AVCOL_PRI_BT709;
        c.color_trc = ffi::AVColorTransferCharacteristic::AVCOL_TRC_BT709;
        c.color_range = ffi::AVColorRange::AVCOL_RANGE_MPEG;
        let mut opts = ptr::null_mut();
        for (k, v) in encoder_options(self.kind, self.name) {
            let (k, v) = (CString::new(*k).unwrap(), CString::new(*v).unwrap());
            ffi::av_dict_set(&mut opts, k.as_ptr(), v.as_ptr(), 0);
        }
        let rc = ffi::avcodec_open2(self.ctx, codec, &mut opts);
        ffi::av_dict_free(&mut opts);
        if rc < 0 {
            return Err(Error::Av {
                code: rc,
                ctx: "avcodec_open2",
            });
        }
        Ok(())
    }
}

fn bgra_capable(kind: EncoderKind) -> bool {
    matches!(
        kind,
        EncoderKind::Amf | EncoderKind::Nvenc | EncoderKind::Qsv
    )
}

fn bgra_format(kind: EncoderKind) -> ffi::AVPixelFormat {
    match kind {
        EncoderKind::Nvenc => ffi::AVPixelFormat::AV_PIX_FMT_BGR0,
        _ => ffi::AVPixelFormat::AV_PIX_FMT_BGRA,
    }
}

fn encoder_options(kind: EncoderKind, name: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        EncoderKind::Nvenc => &[
            ("preset", "p4"),
            ("tune", "ll"),
            ("rc", "cbr"),
            ("zerolatency", "1"),
            ("forced-idr", "1"),
        ],
        EncoderKind::Amf => &[
            ("usage", "lowlatency"),
            ("quality", "balanced"),
            ("rc", "cbr"),
            ("forced_idr", "1"),
        ],
        EncoderKind::Qsv => &[("preset", "veryfast"), ("forced_idr", "1")],
        EncoderKind::Software if name == "libx264" => {
            &[("preset", "veryfast"), ("tune", "zerolatency")]
        }
        EncoderKind::Software => &[],
    }
}

impl Encoder {
    pub fn push_nv12(&mut self, nv12: &[u8], pts_nanos: i64) -> Result<Vec<EncodedPacket>> {
        unsafe { self.upload(nv12, pts_nanos) }
    }

    pub fn push_bgra(
        &mut self,
        bgra: &[u8],
        stride: usize,
        pts_nanos: i64,
    ) -> Result<Vec<EncodedPacket>> {
        let (w, h) = (self.width as usize, self.height as usize);
        if !self.bgra || bgra.len() < stride * h || stride < w * 4 {
            return Err(Error::Ffmpeg("bad BGRA frame".into()));
        }
        unsafe {
            let mut frame = ffi::av_frame_alloc();
            (*frame).format = bgra_format(self.kind) as i32;
            (*frame).width = self.width;
            (*frame).height = self.height;
            if ffi::av_frame_get_buffer(frame, 0) < 0 {
                ffi::av_frame_free(&mut frame);
                return Err(Error::Av {
                    code: -1,
                    ctx: "av_frame_get_buffer",
                });
            }
            let dst_stride = (*frame).linesize[0] as usize;
            for row in 0..h {
                ptr::copy_nonoverlapping(
                    bgra[row * stride..].as_ptr(),
                    (*frame).data[0].add(row * dst_stride),
                    w * 4,
                );
            }
            self.encode(frame, pts_nanos)
        }
    }

    unsafe fn upload(&mut self, nv12: &[u8], pts_nanos: i64) -> Result<Vec<EncodedPacket>> {
        let (w, h) = (self.width as usize, self.height as usize);
        if nv12.len() < w * h + w * h / 2 {
            return Err(Error::Ffmpeg("short NV12 frame".into()));
        }
        let mut frame = ffi::av_frame_alloc();
        (*frame).format = ffi::AVPixelFormat::AV_PIX_FMT_NV12 as i32;
        (*frame).width = self.width;
        (*frame).height = self.height;
        if ffi::av_frame_get_buffer(frame, 0) < 0 {
            ffi::av_frame_free(&mut frame);
            return Err(Error::Av {
                code: -1,
                ctx: "av_frame_get_buffer",
            });
        }
        copy_plane(
            (*frame).data[0],
            (*frame).linesize[0] as usize,
            &nv12[..w * h],
            w,
            h,
        );
        copy_plane(
            (*frame).data[1],
            (*frame).linesize[1] as usize,
            &nv12[w * h..],
            w,
            h / 2,
        );
        self.encode(frame, pts_nanos)
    }

    pub fn flush(&mut self) -> Result<Vec<EncodedPacket>> {
        unsafe {
            ffi::avcodec_send_frame(self.ctx, ptr::null());
            self.drain()
        }
    }
}

/// The time between keyframes, a little under so jitter never skips one.
fn key_every_us(gop_frames: u32, fps: u32) -> i64 {
    let fps = i64::from(fps.max(1));
    i64::from(gop_frames.max(1)) * TIMEBASE_HZ / fps - TIMEBASE_HZ / (2 * fps)
}

/// `IUnknown::AddRef` on a COM object.
unsafe fn add_ref(object: *mut std::ffi::c_void) {
    type AddRef = unsafe extern "system" fn(*mut std::ffi::c_void) -> u32;
    let table = *(object as *const *const AddRef);
    (*table.add(1))(object);
}

unsafe fn copy_plane(dst: *mut u8, dst_stride: usize, src: &[u8], w: usize, rows: usize) {
    for row in 0..rows {
        ptr::copy_nonoverlapping(src[row * w..].as_ptr(), dst.add(row * dst_stride), w);
    }
}

const AVERROR_EAGAIN: i32 = -11;

impl Encoder {
    unsafe fn drain(&mut self) -> Result<Vec<EncodedPacket>> {
        let mut out = Vec::new();
        let base = self.base_ns.unwrap_or(0);
        let mut pkt = ffi::av_packet_alloc();
        loop {
            let rc = ffi::avcodec_receive_packet(self.ctx, pkt);
            if rc == AVERROR_EAGAIN || rc == ffi::AVERROR_EOF {
                break;
            }
            if rc < 0 {
                ffi::av_packet_free(&mut pkt);
                return Err(Error::Av {
                    code: rc,
                    ctx: "avcodec_receive_packet",
                });
            }
            let p = &*pkt;
            let size = p.size as usize;
            let data = std::slice::from_raw_parts(p.data, size).into();
            out.push(EncodedPacket {
                timestamp: Timestamp::from_nanos(base + p.pts * 1000),
                keyframe: p.flags & ffi::AV_PKT_FLAG_KEY != 0,
                data,
            });
            ffi::av_packet_unref(pkt);
        }
        ffi::av_packet_free(&mut pkt);
        Ok(out)
    }

    fn cleanup(&mut self) {
        unsafe {
            if !self.ctx.is_null() {
                ffi::avcodec_free_context(&mut self.ctx);
            }
            if !self.frames.is_null() {
                ffi::av_buffer_unref(&mut self.frames);
            }
            if !self.device.is_null() {
                ffi::av_buffer_unref(&mut self.device);
            }
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.cleanup();
    }
}

pub struct CodecParams(*mut ffi::AVCodecParameters);

unsafe impl Send for CodecParams {}
unsafe impl Sync for CodecParams {}

impl CodecParams {
    pub(crate) fn as_ptr(&self) -> *const ffi::AVCodecParameters {
        self.0
    }

    pub(crate) fn from_context(ctx: *mut ffi::AVCodecContext) -> Result<Self> {
        unsafe {
            let p = ffi::avcodec_parameters_alloc();
            if p.is_null() {
                return Err(Error::Av {
                    code: -1,
                    ctx: "avcodec_parameters_alloc",
                });
            }
            let params = CodecParams(p);
            if ffi::avcodec_parameters_from_context(params.0, ctx) < 0 {
                return Err(Error::Av {
                    code: -1,
                    ctx: "avcodec_parameters_from_context",
                });
            }
            Ok(params)
        }
    }
}

impl Drop for CodecParams {
    fn drop(&mut self) {
        unsafe { ffi::avcodec_parameters_free(&mut self.0) };
    }
}

impl Encoder {
    pub fn codec_params(&self) -> Result<CodecParams> {
        CodecParams::from_context(self.ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_picture_after_a_long_gap_can_be_played_on_its_own() {
        let Ok(mut enc) = Encoder::new(320, 192, 10, 1000, 300, false) else {
            return; // no encoder here
        };
        let picture = vec![128u8; 320 * 192 * 3 / 2];
        let mut made = Vec::new();
        for ms in [0, 100, 200, 8_200, 8_300] {
            made.extend(enc.push_nv12(&picture, ms * 1_000_000).unwrap());
        }
        made.extend(enc.flush().unwrap());
        let keys: Vec<bool> = made.iter().map(|p| p.keyframe).collect();
        assert_eq!(keys, [true, false, false, true, false]);
    }

    /// FFmpeg says nothing about an option it does not know.
    #[test]
    fn every_encoder_knows_its_options_and_makes_keyframes_when_told() {
        for &(kind, name) in crate::H264_ORDER.iter().chain(crate::HEVC_ORDER) {
            let options = encoder_options(kind, name);
            let hardware = kind != EncoderKind::Software;
            assert!(!hardware || options.iter().any(|(k, _)| k.ends_with("idr")));
            let cname = CString::new(name).unwrap();
            unsafe {
                let codec = ffi::avcodec_find_encoder_by_name(cname.as_ptr());
                if codec.is_null() {
                    continue;
                }
                let mut ctx = ffi::avcodec_alloc_context3(codec);
                for (k, v) in options {
                    let (key, value) = (CString::new(*k).unwrap(), CString::new(*v).unwrap());
                    let rc = ffi::av_opt_set((*ctx).priv_data, key.as_ptr(), value.as_ptr(), 0);
                    assert!(rc >= 0, "{name} {k}={v}: {rc}");
                }
                ffi::avcodec_free_context(&mut ctx);
            }
        }
    }
}
