//! The window as a page inside SimpleClip (docs/ADDONS.md, "A page of your
//! own"). It becomes a child of SimpleClip's window, tells SimpleClip what to
//! show beside its sidebar entry, and never outlives it.

use crate::{data, net, safe};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsWindow, IsWindowVisible, SetParent, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, GWL_STYLE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN,
    WS_CLIPSIBLINGS, WS_EX_APPWINDOW, WS_EX_NOPARENTNOTIFY, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
    WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

pub const TITLE: &str = "SimpleClip - Clip sharing";
/// Where the window waits, off screen, until SimpleClip puts it in place.
pub const AWAY: i32 = -32000;
/// The window must have been shown before it is moved into SimpleClip, or
/// showing it afterwards would undo that.
const SETTLE: u32 = 3;
const REPORT_EVERY: Duration = Duration::from_secs(2);

struct Search {
    pid: u32,
    found: Option<HWND>,
}

unsafe extern "system" fn ours(window: HWND, data: LPARAM) -> BOOL {
    let search = &mut *(data.0 as *mut Search);
    let mut pid = 0;
    GetWindowThreadProcessId(window, Some(&mut pid));
    if pid != search.pid || !IsWindowVisible(window).as_bool() {
        return true.into();
    }
    let mut title = [0u16; 96];
    let n = GetWindowTextW(window, &mut title).max(0) as usize;
    if String::from_utf16_lossy(&title[..n]) == TITLE {
        search.found = Some(window);
        return false.into();
    }
    true.into()
}

fn own_window() -> Option<HWND> {
    let mut search = Search {
        pid: std::process::id(),
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(ours), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
}

fn handle(raw: isize) -> HWND {
    HWND(raw as *mut core::ffi::c_void)
}

fn alive(window: isize) -> bool {
    unsafe { IsWindow(Some(handle(window))).as_bool() }
}

/// If SimpleClip vanishes without closing us, an opened router port must not
/// stay behind.
fn watch(parent: isize) {
    std::thread::spawn(move || {
        while alive(parent) {
            std::thread::sleep(Duration::from_secs(1));
        }
        // A normal close finishes well within this.
        std::thread::sleep(Duration::from_secs(6));
        if let Some(port) = data::load().ok().and_then(|s| s.mapped_port) {
            if net::close_router(port).is_ok() {
                if let Ok(mut settings) = data::load() {
                    settings.mapped_port = None;
                    let _ = data::save(&settings);
                }
            }
        }
        std::process::exit(0);
    });
}

/// Our own window, when we aren't a page inside SimpleClip. 0 if not found.
pub fn standalone_window() -> isize {
    own_window().map_or(0, |w| w.0 as isize)
}

pub struct Host {
    parent: isize,
    window: Option<isize>,
    frames: u32,
    folder: PathBuf,
    reported: Option<(Instant, String)>,
}

impl Host {
    pub fn new(parent: isize) -> Self {
        watch(parent);
        let folder = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(PathBuf::from))
            .unwrap_or_else(data::dir);
        Self {
            parent,
            window: None,
            frames: 0,
            folder,
            reported: None,
        }
    }

    pub fn step(&mut self, ctx: &egui::Context) {
        self.frames += 1;
        if self.window.is_none() {
            // Looking for our window must not become a busy loop if it never
            // turns up, such as when SimpleClip's own window is hidden.
            let wait = if self.frames < 60 { 16 } else { 250 };
            ctx.request_repaint_after(Duration::from_millis(wait));
            if self.frames >= SETTLE {
                self.attach();
            }
            return;
        }
        // A window inside another program's window is not given the keyboard
        // by itself.
        if ctx.input(|i| i.pointer.any_pressed()) {
            if let Some(w) = self.window {
                unsafe {
                    let _ = SetFocus(Some(handle(w)));
                }
            }
        }
    }

    fn attach(&mut self) {
        let Some(window) = own_window() else {
            return;
        };
        let framed = WS_POPUP.0
            | WS_CAPTION.0
            | WS_THICKFRAME.0
            | WS_SYSMENU.0
            | WS_MINIMIZEBOX.0
            | WS_MAXIMIZEBOX.0;
        unsafe {
            let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
            let style = (style & !framed) | WS_CHILD.0 | WS_CLIPSIBLINGS.0 | WS_CLIPCHILDREN.0;
            SetWindowLongPtrW(window, GWL_STYLE, style as isize);
            let extra = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
            let extra = (extra & !WS_EX_APPWINDOW.0) | WS_EX_NOPARENTNOTIFY.0;
            SetWindowLongPtrW(window, GWL_EXSTYLE, extra as isize);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
            let _ = SetWindowPos(window, None, AWAY, AWAY, 800, 600, flags);
            if SetParent(window, Some(handle(self.parent))).is_ok() {
                self.window = Some(window.0 as isize);
            }
        }
    }

    /// SimpleClip's window and our page in it, as window numbers. The page is
    /// 0 until it is in place.
    pub fn windows(&self) -> (isize, isize) {
        (self.parent, self.window.unwrap_or(0))
    }

    /// Whether typing goes to the page. None until it is in place.
    pub fn has_keyboard(&self) -> Option<bool> {
        self.window.map(|w| unsafe { GetFocus() } == handle(w))
    }

    /// Whether the person can see the page right now.
    pub fn on_screen(&self) -> bool {
        let Some(w) = self.window else {
            return false;
        };
        let (mut mine, mut theirs) = (RECT::default(), RECT::default());
        unsafe {
            if GetWindowRect(handle(w), &mut mine).is_err()
                || GetWindowRect(handle(self.parent), &mut theirs).is_err()
            {
                return false;
            }
        }
        mine.right > theirs.left && mine.bottom > theirs.top
    }

    /// Writes the badge SimpleClip shows beside the sidebar entry.
    pub fn report(&mut self, badge: &str) {
        let same = self
            .reported
            .as_ref()
            .is_some_and(|(at, last)| last == badge && at.elapsed() < REPORT_EVERY);
        if same {
            return;
        }
        self.reported = Some((Instant::now(), badge.to_string()));
        let updated = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let text = serde_json::json!({ "line": badge, "updated": updated }).to_string();
        let tmp = self.folder.join("status.json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(tmp, self.folder.join("status.json"));
        }
    }

    pub fn ask(&self, request: serde_json::Value) {
        let folder = self.folder.join("host");
        let name = format!("{:016x}", safe::random_u64());
        let tmp = folder.join(format!("{name}.tmp"));
        if std::fs::create_dir_all(&folder).is_ok()
            && std::fs::write(&tmp, request.to_string()).is_ok()
        {
            let _ = std::fs::rename(tmp, folder.join(format!("{name}.json")));
        }
    }

    pub fn toast(&self, text: &str, warn: bool) {
        self.ask(serde_json::json!({ "do": "toast", "text": text, "warn": warn }));
    }
}
