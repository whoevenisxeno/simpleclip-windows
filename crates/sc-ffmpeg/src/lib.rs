mod audio_encoder;
pub mod caption;
mod compress;
mod convert;
mod edit;
mod encoder;
mod input;
mod mux;
mod player;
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
pub use mux::{compressed_path, part_path, unique_output, write_whole, Mp4Muxer};
pub use player::{
    first_pts, media_info, spawn_audio, spawn_video, MediaInfo, VideoFrame, AUDIO_RATE,
};
pub use stretch::Stretcher;
pub use thumb::{frame_at, thumbnail};
pub use trim::{probe_duration, trim_copy, with_sound_of};

use ffmpeg_next as ff;
use sc_core::encode::{Codec, EncoderKind};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Ffmpeg(String),
    #[error("no usable hardware encoder found for {codec}")]
    NoEncoder { codec: &'static str },
    #[error("{}", av_message(*code, ctx))]
    Av { code: i32, ctx: &'static str },
    #[error("{}", io_message(.0))]
    Io(std::io::Error),
}

pub(crate) const OPEN_TO_WRITE: &str = "avio_open";
const DISK_FULL: &str = "the disk is full";
const READ_ONLY: &str = "that disk is read only";
const NO_FOLDER: &str = "the folder is missing";
const NOT_ALLOWED: &str = "Windows doesn't allow writing there";

pub(crate) fn err(e: ff::Error) -> Error {
    Error::Av {
        code: e.into(),
        ctx: "reading the video",
    }
}

/// Why a file couldn't be written, in plain words.
pub fn io_message(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        StorageFull => DISK_FULL.into(),
        ReadOnlyFilesystem => READ_ONLY.into(),
        NotFound => NO_FOLDER.into(),
        PermissionDenied => NOT_ALLOWED.into(),
        _ if e.raw_os_error() == Some(32) => "another app is using that file".into(),
        _ => e.to_string(),
    }
}

fn av_message(code: i32, ctx: &str) -> String {
    match code {
        -2 if ctx == OPEN_TO_WRITE => NO_FOLDER.into(),
        -13 if ctx == OPEN_TO_WRITE => NOT_ALLOWED.into(),
        -28 => DISK_FULL.into(),
        -30 => READ_ONLY.into(),
        mux::NO_MEMORY => "there isn't enough free memory".into(),
        -2 => "couldn't open the file; it may have been moved or deleted".into(),
        -13 => "couldn't open the file; permission denied".into(),
        -1_094_995_529 => "this file is not a valid video".into(),
        _ => format!("ffmpeg returned {code} at {ctx}"),
    }
}

pub fn init() -> Result<()> {
    ff::init().map_err(|e| Error::Ffmpeg(e.to_string()))
}

const H264_ORDER: &[(EncoderKind, &str)] = &[
    (EncoderKind::Nvenc, "h264_nvenc"),
    (EncoderKind::Amf, "h264_amf"),
    (EncoderKind::Qsv, "h264_qsv"),
    (EncoderKind::Software, "libx264"),
    (EncoderKind::Software, "h264_mf"),
];

/// H.265. Hardware only: encoding it on the processor would cost far more than
/// it saves.
const HEVC_ORDER: &[(EncoderKind, &str)] = &[
    (EncoderKind::Nvenc, "hevc_nvenc"),
    (EncoderKind::Amf, "hevc_amf"),
    (EncoderKind::Qsv, "hevc_qsv"),
];

pub(crate) fn encode_order(codec: Codec) -> &'static [(EncoderKind, &'static str)] {
    match codec {
        Codec::H264 => H264_ORDER,
        Codec::Hevc => HEVC_ORDER,
    }
}

pub(crate) fn codec_name(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "h264",
        Codec::Hevc => "hevc",
    }
}
