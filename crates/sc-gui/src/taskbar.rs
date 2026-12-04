//! The taskbar button's icon. The window toolkit only swaps the title bar's
//! small one while running, so the big one is set here.

use sc_core::logo;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIcon, DestroyIcon, SendMessageW, HICON, ICON_BIG, WM_SETICON,
};

pub fn set_icon(colors: logo::Colors) {
    let Some(hwnd) = crate::page::own_window() else {
        return;
    };
    let size = crate::ICON_SIZE;
    let mut bgra = logo::render(size, &colors);
    for px in bgra.chunks_mut(4) {
        px.swap(0, 2);
    }
    // Transparency comes from the alpha channel, so the mask stays empty.
    let mask = vec![0u8; (size * size / 8) as usize];
    unsafe {
        let Ok(icon) = CreateIcon(
            None,
            size as i32,
            size as i32,
            1,
            32,
            mask.as_ptr(),
            bgra.as_ptr(),
        ) else {
            return;
        };
        post(hwnd, icon);
    }
}

unsafe fn post(hwnd: HWND, icon: HICON) {
    let old = SendMessageW(
        hwnd,
        WM_SETICON,
        Some(WPARAM(ICON_BIG as usize)),
        Some(LPARAM(icon.0 as isize)),
    );
    if old.0 != 0 {
        // The one it replaces may be shared with the small icon; only ours are
        // safe to free.
        let previous = LAST.swap(icon.0 as isize, std::sync::atomic::Ordering::SeqCst);
        if previous == old.0 {
            let _ = DestroyIcon(HICON(old.0 as *mut _));
        }
    } else {
        LAST.store(icon.0 as isize, std::sync::atomic::Ordering::SeqCst);
    }
}

static LAST: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
