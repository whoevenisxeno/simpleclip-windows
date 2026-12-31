use crate::time::Timestamp;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    // "av1" was once a setting that did nothing.
    #[serde(alias = "av1")]
    H264,
    Hevc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EncoderKind {
    Nvenc,
    Qsv,
    Amf,
    Software,
}

/// What a video encoder is asked to make.
#[derive(Debug, Clone, Copy)]
pub struct Wanted {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub gop_frames: u32,
}

#[derive(Debug, Clone)]
pub struct EncodedPacket {
    pub timestamp: Timestamp,
    pub duration: i64,
    pub keyframe: bool,
    /// Shared, so taking a clip out of the buffer copies none of it.
    pub data: Arc<[u8]>,
}
