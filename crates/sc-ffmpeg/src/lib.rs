#![cfg(any(target_os = "linux", windows))]

mod audio_encoder;
pub mod caption;
mod compress;
mod convert;
mod edit;
mod encoder;
#[cfg(target_os = "linux")]
mod hw;
mod input;
mod mux;
mod player;
mod recorder;
#[cfg(any(test, feature = "sample"))]
pub mod sample;
mod stretch;
mod thumb;
mod trim;

pub use audio_encoder::AacEncoder;
pub use compress::{
    audio_peaks, compress, compress_watched, plan_compress, source_facts, source_fps, CompressPlan,
    Compressed, Source, PEAK_SECS,
};
pub use convert::Bgra2Nv12;
pub use edit::{
    render as render_edit, render_painted, Canvas, Painter, Progress as EditProgress, Rendered,
    Stamp, CANCELLED,
};
pub use encoder::{CodecParams, Encoder};
pub use mux::Mp4Muxer;
pub use player::{
    first_pts, media_info, spawn_audio, spawn_video, MediaInfo, VideoFrame, AUDIO_RATE,
};
pub use recorder::Recorder;
pub use stretch::Stretcher;
pub use thumb::{frame_at, thumbnail};
pub use trim::{probe_duration, trim_copy, with_sound_of};

use ffmpeg_next as ff;
use sc_core::encode::{Codec, EncoderKind};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("ffmpeg: {0}")]
    Ffmpeg(String),
    #[error("no usable hardware encoder found for {codec}")]
    NoEncoder { codec: &'static str },
    #[error("{}", av_message(*code, ctx))]
    Av { code: i32, ctx: &'static str },
}

fn av_message(code: i32, ctx: &str) -> String {
    match code {
        -2 => "couldn't open the file; it may have been moved or deleted".into(),
        -13 => "couldn't open the file; permission denied".into(),
        -1_094_995_529 => "this file is not a valid video".into(),
        _ => format!("ffmpeg returned {code} at {ctx}"),
    }
}

pub fn init() -> Result<()> {
    ff::init().map_err(|e| Error::Ffmpeg(e.to_string()))
}

pub(crate) const H264_CANDIDATES: &[(EncoderKind, &str)] = &[
    #[cfg(windows)]
    (EncoderKind::Nvenc, "h264_nvenc"),
    #[cfg(windows)]
    (EncoderKind::Amf, "h264_amf"),
    #[cfg(windows)]
    (EncoderKind::Qsv, "h264_qsv"),
    #[cfg(target_os = "linux")]
    (EncoderKind::Nvenc, "h264_nvenc"),
    #[cfg(target_os = "linux")]
    (EncoderKind::Vaapi, "h264_vaapi"),
    #[cfg(target_os = "linux")]
    (EncoderKind::Qsv, "h264_qsv"),
    #[cfg(target_os = "linux")]
    (EncoderKind::Amf, "h264_amf"),
    #[cfg(windows)]
    (EncoderKind::Software, "libx264"),
    #[cfg(windows)]
    (EncoderKind::Software, "h264_mf"),
];

#[cfg(target_os = "linux")]
pub(crate) const ENCODE_ORDER: &[(EncoderKind, &str)] = &[(EncoderKind::Vaapi, "h264_vaapi")];
#[cfg(windows)]
pub(crate) const ENCODE_ORDER: &[(EncoderKind, &str)] = H264_CANDIDATES;

/// H.265. Hardware only: encoding it on the processor would cost far more than
/// it saves.
#[cfg(windows)]
const HEVC_ORDER: &[(EncoderKind, &str)] = &[
    (EncoderKind::Nvenc, "hevc_nvenc"),
    (EncoderKind::Amf, "hevc_amf"),
    (EncoderKind::Qsv, "hevc_qsv"),
];
#[cfg(not(windows))]
const HEVC_ORDER: &[(EncoderKind, &str)] = &[];

pub(crate) fn encode_order(codec: Codec) -> &'static [(EncoderKind, &'static str)] {
    match codec {
        Codec::H264 => ENCODE_ORDER,
        Codec::Hevc => HEVC_ORDER,
        Codec::Av1 => &[],
    }
}

pub(crate) fn codec_name(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "h264",
        Codec::Hevc => "hevc",
        Codec::Av1 => "av1",
    }
}

pub fn detect_h264_encoder() -> Option<(EncoderKind, &'static str)> {
    H264_CANDIDATES
        .iter()
        .find(|(_, name)| ff::encoder::find_by_name(name).is_some())
        .map(|(kind, name)| (*kind, *name))
}
