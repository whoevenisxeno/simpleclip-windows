//! Facts worth having in a log when a game and the capture disagree.

use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorInfo, GetForegroundWindow, GetWindowThreadProcessId, CURSORINFO,
};

const NVIDIA: u32 = 0x10DE;

/// One line for each graphics adapter and each screen on it.
pub fn graphics() -> Vec<String> {
    let mut lines = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return vec!["graphics: could not list the adapters".into()];
    };
    for i in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else {
            break;
        };
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        let name_len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..name_len]);
        let driver = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }
            .map(|v| driver_version(v, desc.VendorId))
            .unwrap_or_else(|_| "unknown".into());
        lines.push(format!(
            "adapter {i}: {name} vendor={:#06x} device={:#06x} driver={driver} vram={} MB software={}",
            desc.VendorId,
            desc.DeviceId,
            desc.DedicatedVideoMemory / (1024 * 1024),
            desc.Flags & 2 != 0,
        ));
        for o in 0.. {
            let Ok(output) = (unsafe { adapter.EnumOutputs(o) }) else {
                break;
            };
            if let Ok(d) = unsafe { output.GetDesc() } {
                let r = d.DesktopCoordinates;
                lines.push(format!(
                    "  screen {o}: {}x{} at {},{}",
                    r.right - r.left,
                    r.bottom - r.top,
                    r.left,
                    r.top
                ));
            }
        }
    }
    lines
}

fn driver_version(v: i64, vendor: u32) -> String {
    let (a, b, c, d) = (
        (v >> 48) & 0xffff,
        (v >> 32) & 0xffff,
        (v >> 16) & 0xffff,
        v & 0xffff,
    );
    if vendor == NVIDIA {
        // NVIDIA's own number is the last five digits of the Windows one.
        format!(
            "{a}.{b}.{c}.{d} ({}.{:02})",
            (c % 10) * 100 + d / 100,
            d % 100
        )
    } else {
        format!("{a}.{b}.{c}.{d}")
    }
}

/// Whether Windows is drawing the mouse cursor right now.
pub fn cursor() -> String {
    let mut info = CURSORINFO {
        cbSize: std::mem::size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetCursorInfo(&mut info) }.is_err() {
        return "cursor unreadable".into();
    }
    let flags = info.flags.0;
    format!(
        "cursor showing={} suppressed={} shape={} at {},{}",
        flags & 1 != 0,
        flags & 2 != 0,
        if info.hCursor.is_invalid() {
            "none"
        } else {
            "set"
        },
        info.ptScreenPos.x,
        info.ptScreenPos.y,
    )
}

/// The program that owns the window in front, by file name.
pub fn foreground() -> String {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return "no window in front".into();
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return format!("pid {pid} (not readable)");
        };
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        match ok {
            Ok(()) => {
                let path = String::from_utf16_lossy(&buf[..len as usize]);
                let file = path
                    .rsplit([std::path::MAIN_SEPARATOR, '/'])
                    .next()
                    .unwrap_or(&path);
                format!("{file} (pid {pid})")
            }
            Err(_) => format!("pid {pid}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_driver_numbers_read_like_the_ones_on_the_download_page() {
        // 32.0.15.6094 is driver 560.94.
        let v = (32i64 << 48) | (15i64 << 16) | 6094;
        assert_eq!(driver_version(v, NVIDIA), "32.0.15.6094 (560.94)");
        assert_eq!(driver_version(v, 0x1002), "32.0.15.6094");
    }

    #[test]
    fn the_readers_answer_without_a_screen() {
        assert!(!cursor().is_empty());
        assert!(!foreground().is_empty());
        for line in graphics() {
            println!("{line}");
        }
        println!("{} | {}", cursor(), foreground());
    }
}
