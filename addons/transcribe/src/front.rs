use crate::place::{self, Front, Rect};
use crate::{gamelist, games};
use std::path::{Path, PathBuf};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsZoomed, GWL_STYLE, WS_CAPTION,
};

fn rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

unsafe fn program(window: HWND) -> Option<PathBuf> {
    let mut pid = 0u32;
    GetWindowThreadProcessId(window, Some(&mut pid));
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let read = QueryFullProcessImageNameW(
        process,
        PROCESS_NAME_WIN32,
        PWSTR(buf.as_mut_ptr()),
        &mut len,
    );
    let _ = CloseHandle(process);
    read.ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(
        &buf[..len as usize],
    )))
}

unsafe fn fills_the_screen(window: HWND) -> bool {
    let mut r = RECT::default();
    let mut screen = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
    if GetWindowRect(window, &mut r).is_err() || !GetMonitorInfoW(monitor, &mut screen).as_bool() {
        return false;
    }
    let mut class = [0u16; 128];
    let n = GetClassNameW(window, &mut class).max(0) as usize;
    place::is_game(&Front {
        rect: rect(r),
        monitor: rect(screen.rcMonitor),
        class: &String::from_utf16_lossy(&class[..n]),
        title: "",
        ours: false,
        minimized: IsIconic(window).as_bool(),
        framed: IsZoomed(window).as_bool()
            && GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0,
    })
}

fn plays(exe: &Path, extra: &[String]) -> bool {
    games::game_of(exe, false, extra).is_some() || gamelist::find(exe).is_some()
}

pub fn game(extra: &[String]) -> bool {
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() {
            return false;
        }
        let exclusive =
            SHQueryUserNotificationState().is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN);
        exclusive
            || fills_the_screen(window)
            || program(window).is_some_and(|exe| plays(&exe, extra))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_in_a_window_count_and_everyday_programs_do_not() {
        for exe in [
            r"C:\Program Files\Epic Games\rocketleague\Binaries\Win64\RocketLeague.exe",
            r"C:\Program Files (x86)\Steam\steamapps\common\REPO\REPO.exe",
            r"C:\Users\me\AppData\Roaming\.minecraft\runtime\bin\javaw.exe",
            r"C:\Users\me\AppData\Local\Roblox\Versions\v\RobloxPlayerBeta.exe",
        ] {
            assert!(plays(Path::new(exe), &[]), "{exe}");
        }
        for exe in [
            r"C:\Program Files\Waterfox\waterfox.exe",
            r"C:\Users\me\AppData\Local\Discord\app\Discord.exe",
            r"C:\Program Files\Blender Foundation\Blender\blender.exe",
        ] {
            assert!(!plays(Path::new(exe), &[]), "{exe}");
        }
    }
}
