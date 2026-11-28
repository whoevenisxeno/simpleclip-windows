//! FFmpeg comes with SimpleClip and is loaded only when first used.

use windows::core::PCWSTR;
use windows::Win32::System::LibraryLoader::LoadLibraryW;

/// Asking for FFmpeg when it isn't there would end the add-on, so this is
/// checked before anything uses it.
pub fn present() -> bool {
    option_env!("SC_FFMPEG_DLLS")
        .unwrap_or_default()
        .split(';')
        .filter(|n| !n.is_empty())
        .all(|name| {
            let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.is_ok()
        })
}
