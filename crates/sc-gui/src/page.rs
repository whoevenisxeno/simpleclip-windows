//! Add-on pages. An add-on with a "sidebar" button gets an entry under Clips,
//! and its page is the add-on's own window placed inside ours. The add-on's
//! code stays in its own process: nothing here knows what the page does.

use crate::addon::{self, Home};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId,
    PostMessageW, SetParent, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, SWP_ASYNCWINDOWPOS,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, WM_CLOSE, WS_CHILD, WS_CLIPCHILDREN, WS_POPUP,
};

const NO_WINDOW: u32 = 0x0800_0000;
const APPEAR_WITHIN: Duration = Duration::from_secs(15);
/// Long enough for an add-on to tidy up, such as closing a port it opened.
const CLOSE_WITHIN: Duration = Duration::from_secs(8);
/// A page out of sight is moved here instead of hidden: a hidden window stops
/// being updated, and the add-on would stop working with it.
const AWAY: i32 = -32000;

/// Where the page goes, in physical pixels inside our window.
pub type Spot = [i32; 4];

struct Search {
    pid: u32,
    found: Option<HWND>,
}

unsafe extern "system" fn of_process(window: HWND, data: LPARAM) -> BOOL {
    let search = &mut *(data.0 as *mut Search);
    let mut pid = 0;
    GetWindowThreadProcessId(window, Some(&mut pid));
    if pid == search.pid {
        search.found = Some(window);
        return false.into();
    }
    true.into()
}

/// Our real window, by its title. The windowing library keeps untitled helper
/// windows too, and ours is not shown yet while the first frame is drawn.
unsafe extern "system" fn main_window(window: HWND, data: LPARAM) -> BOOL {
    let mut title = [0u16; 64];
    let n = GetWindowTextW(window, &mut title).max(0) as usize;
    if String::from_utf16_lossy(&title[..n]) == crate::TITLE {
        of_process(window, data)
    } else {
        true.into()
    }
}

pub fn own_window() -> Option<HWND> {
    let mut search = Search {
        pid: std::process::id(),
        found: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(main_window),
            LPARAM(&mut search as *mut Search as isize),
        );
    }
    search.found
}

fn child_of(parent: HWND, pid: u32) -> Option<HWND> {
    let mut search = Search { pid, found: None };
    unsafe {
        let _ = EnumChildWindows(
            Some(parent),
            Some(of_process),
            LPARAM(&mut search as *mut Search as isize),
        );
    }
    search.found
}

struct Hosted {
    addon: String,
    process: Child,
    parent: HWND,
    window: Option<HWND>,
    since: Instant,
    placed: Option<Spot>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PageState {
    Starting,
    Ready,
    Failed(String),
}

#[derive(Default)]
pub struct Pages {
    hosted: Option<Hosted>,
    failed: Option<(String, String)>,
}

impl Pages {
    /// The add-on whose page process is running, if any.
    pub fn running(&self) -> Option<&str> {
        self.hosted.as_ref().map(|h| h.addon.as_str())
    }

    pub fn retry(&mut self) {
        self.failed = None;
    }

    fn start(&mut self, h: &Home, context: &addon::Context) -> Result<(), String> {
        let parent = own_window().ok_or("SimpleClip couldn't find its own window")?;
        // Without this our drawing would paint over the page.
        unsafe {
            let style = GetWindowLongPtrW(parent, GWL_STYLE);
            SetWindowLongPtrW(parent, GWL_STYLE, style | WS_CLIPCHILDREN.0 as isize);
        }
        let mut args = addon::button_args(&h.button.id, None, &context.clips, &[]);
        args.push("--host".into());
        args.push((parent.0 as isize).to_string().into());
        let mut cmd = Command::new(&h.exe);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(NO_WINDOW);
        if let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|p| p.to_path_buf()))
        {
            cmd.env("PATH", addon::path_with(&dir, std::env::var_os("PATH")));
        }
        context.apply(&mut cmd);
        let process = cmd.spawn().map_err(|_| "The add-on could not start")?;
        self.hosted = Some(Hosted {
            addon: h.addon.clone(),
            process,
            parent,
            window: None,
            since: Instant::now(),
            placed: None,
        });
        Ok(())
    }

    /// Called every frame the page is on screen.
    pub fn show(&mut self, h: &Home, spot: Spot, context: &addon::Context) -> PageState {
        if let Some((addon, why)) = &self.failed {
            if addon == &h.addon {
                return PageState::Failed(why.clone());
            }
            self.failed = None;
        }
        if self.running().is_some_and(|a| a != h.addon) {
            self.close();
        }
        if self.hosted.is_none() {
            if let Err(why) = self.start(h, context) {
                self.failed = Some((h.addon.clone(), why.clone()));
                return PageState::Failed(why);
            }
        }
        let Some(page) = self.hosted.as_mut() else {
            return PageState::Starting;
        };
        let gone = !matches!(page.process.try_wait(), Ok(None));
        if gone || (page.window.is_none() && page.since.elapsed() > APPEAR_WITHIN) {
            let _ = page.process.kill();
            let why = "The page stopped. If it is already open in another window, close that first"
                .to_string();
            self.failed = Some((h.addon.clone(), why.clone()));
            self.hosted = None;
            return PageState::Failed(why);
        }
        if page.window.is_none() {
            page.window = child_of(page.parent, page.process.id());
        }
        let Some(window) = page.window else {
            return PageState::Starting;
        };
        if page.placed != Some(spot) && place(window, spot) {
            page.placed = Some(spot);
        }
        PageState::Ready
    }

    /// Puts the page away without ending it, so what it is doing carries on.
    pub fn hide(&mut self) {
        let Some(page) = self.hosted.as_mut() else {
            return;
        };
        if let (Some(window), Some(_)) = (page.window, page.placed) {
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
            if unsafe { SetWindowPos(window, None, AWAY, AWAY, 0, 0, flags) }.is_ok() {
                page.placed = None;
            }
        }
    }

    /// Asks the page to finish and waits for it. Our window must still exist,
    /// or the page would be destroyed before it could tidy up.
    pub fn close(&mut self) {
        let Some(mut page) = self.hosted.take() else {
            return;
        };
        let window = page
            .window
            .or_else(|| child_of(page.parent, page.process.id()));
        if let Some(window) = window {
            // Taken out of our window first. While we wait below we are not
            // handling messages, and a child being destroyed waits for its
            // parent to answer.
            unsafe {
                let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(window, None, AWAY, AWAY, 0, 0, flags);
                let style = GetWindowLongPtrW(window, GWL_STYLE);
                SetWindowLongPtrW(
                    window,
                    GWL_STYLE,
                    (style & !(WS_CHILD.0 as isize)) | WS_POPUP.0 as isize,
                );
                let _ = SetParent(window, None);
                let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            let start = Instant::now();
            while start.elapsed() < CLOSE_WITHIN {
                if !matches!(page.process.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let _ = page.process.kill();
        let _ = page.process.wait();
    }
}

fn place(window: HWND, [x, y, w, h]: Spot) -> bool {
    let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    unsafe { SetWindowPos(window, None, x, y, w.max(1), h.max(1), flags) }.is_ok()
}

impl Drop for Pages {
    fn drop(&mut self) {
        self.close();
    }
}
