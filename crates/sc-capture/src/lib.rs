pub mod diag;
mod exclusive;
mod gpu;
mod win;

pub use win::{list_audio_devices, list_monitors, start, start_idle, CaptureHandle, GpuFrame};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("windows capture: {0}")]
    Windows(String),
}

#[derive(Debug, Clone)]
pub struct Options {
    pub monitor_id: String,
    pub show_cursor: bool,
    /// `None` decides by the graphics card: off on NVIDIA, on elsewhere.
    pub fullscreen_fallback: Option<bool>,
    pub fps: u32,
    pub desktop_audio: bool,
    pub audio_device: String,
    pub mic_enabled: bool,
    pub mic_device: String,
}
