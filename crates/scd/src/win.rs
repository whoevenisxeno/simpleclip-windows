use crate::popup::Kind;
use crate::state::Daemon;
use sc_core::capture::CaptureState;
use sc_core::logo;
use sc_core::look::look;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::core::{w, BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM};
use windows::Win32::Media::Audio::{
    PlaySoundW, SND_ASYNC, SND_FILENAME, SND_MEMORY, SND_NODEFAULT,
};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, SendInput, UnregisterHotKey, HOT_KEY_MODIFIERS, INPUT,
    INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, MOD_ALT, MOD_CONTROL,
    MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VIRTUAL_KEY, VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EnumWindows, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, MsgWaitForMultipleObjectsEx, PeekMessageW, SetForegroundWindow,
    ShowWindow, TranslateMessage, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, SW_MINIMIZE,
    SW_RESTORE, WM_HOTKEY,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "SimpleClip";

pub fn attach_parent_console() -> Option<std::fs::File> {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS).ok()? };
    std::fs::OpenOptions::new().write(true).open("CONOUT$").ok()
}

/// Keeps the Windows runtime loaded for as long as we run.
///
/// Screen capture remembers the system objects it asks about. If the thread
/// that restarts it was the only user of the runtime, its parts are unloaded
/// when that thread ends, and the next start calls into memory that is gone.
pub fn keep_runtime_loaded() {
    // Never handed back on purpose: it lasts until the program ends.
    if let Err(e) = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() } {
        tracing::warn!(error = %e, "couldn't keep the Windows runtime loaded");
    }
}

pub fn acquire_single_instance() -> bool {
    // A test copy runs beside the real one.
    if sc_core::paths::sandboxed() {
        return true;
    }
    unsafe {
        match CreateMutexW(None, true, w!("Local\\SimpleClipDaemon")) {
            Ok(_) => GetLastError() != ERROR_ALREADY_EXISTS,
            Err(_) => true,
        }
    }
}

pub fn local_time() -> (u16, u16, u16, u16, u16, u16) {
    let t = unsafe { GetLocalTime() };
    (t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

pub fn foreground_exe() -> Option<PathBuf> {
    foreground_process().map(|(_, exe)| exe)
}

/// The program whose window is in front, and its process id.
pub fn foreground_process() -> Option<(u32, PathBuf)> {
    owner_of(unsafe { GetForegroundWindow() })
}

fn owner_of(hwnd: HWND) -> Option<(u32, PathBuf)> {
    if hwnd.is_invalid() {
        return None;
    }
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok =
            QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(proc);
        ok.ok()?;
        let exe = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
        Some((pid, exe))
    }
}

pub fn is_running(pid: u32) -> bool {
    const STILL_ACTIVE: u32 = 259;
    unsafe {
        let Ok(proc) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let ok = windows::Win32::System::Threading::GetExitCodeProcess(proc, &mut code).is_ok();
        let _ = CloseHandle(proc);
        ok && code == STILL_ACTIVE
    }
}

pub fn parse_hotkey(spec: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut key = None;
    for part in spec.split('+').map(|p| p.trim().to_ascii_uppercase()) {
        match part.as_str() {
            "CTRL" | "CONTROL" => mods |= MOD_CONTROL,
            "ALT" => mods |= MOD_ALT,
            "SHIFT" => mods |= MOD_SHIFT,
            "SUPER" | "WIN" | "META" | "CMD" => mods |= MOD_WIN,
            "" => return None,
            k => {
                if key.replace(parse_key(k)?).is_some() {
                    return None;
                }
            }
        }
    }
    key.map(|k| (mods, k))
}

fn parse_key(k: &str) -> Option<u32> {
    sc_core::keys::vk_from_name(k)
}

pub fn spawn_hotkey(daemon: Daemon) {
    std::thread::Builder::new()
        .name("sc-hotkey".into())
        .spawn(move || hotkey_loop(daemon))
        .expect("hotkey thread");
}

const SAVE_ID: i32 = 0x5C01;
const SHOT_ID: i32 = 0x5C02;
const OPEN_ID: i32 = 0x5C03;
const EXTRA_BASE: i32 = 0x5C10;

const RETRY_KEYS: Duration = Duration::from_secs(10);
const LOOK_FOR_CHANGES: Duration = Duration::from_secs(1);

/// A shortcut to have: its id, what it is for (for the log) and its keys.
type Wanted = (i32, &'static str, String);

struct Binding {
    id: i32,
    what: &'static str,
    keys: String,
    held: bool,
}

impl Binding {
    fn take(&mut self) -> Result<(), Refused> {
        let (mods, vk) = parse_hotkey(&self.keys).ok_or(Refused::NotAKey)?;
        unsafe { RegisterHotKey(None, self.id, mods | MOD_NOREPEAT, vk) }
            .map_err(|_| Refused::Taken)?;
        tracing::info!(hotkey = %self.keys, what = self.what, "hotkey registered");
        self.held = true;
        Ok(())
    }

    fn uses_alt(&self) -> bool {
        parse_hotkey(&self.keys).is_some_and(|(mods, _)| mods.0 & MOD_ALT.0 != 0)
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        if self.held {
            unsafe {
                let _ = UnregisterHotKey(None, self.id);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Refused {
    Taken,
    NotAKey,
}

fn wanted_keys(h: &sc_core::config::HotkeySettings) -> Vec<Wanted> {
    let mut all = vec![
        (SAVE_ID, "save", h.save.clone()),
        (SHOT_ID, "screenshot", h.screenshot.clone()),
        (OPEN_ID, "open", h.open.clone()),
    ];
    let extras = h.extra.iter().zip(EXTRA_BASE..);
    all.extend(extras.map(|(e, id)| (id, "shortcut", e.keys.clone())));
    let mut seen = Vec::new();
    all.retain(|(_, _, keys)| {
        let keys = keys.trim().to_ascii_uppercase();
        let first = !keys.is_empty() && !seen.contains(&keys);
        seen.push(keys);
        first
    });
    all
}

/// Makes the registered shortcuts match `wanted` and says which new ones were
/// refused. Those tried before are only tried again, quietly, with `retry`.
fn sync_hotkeys(
    bindings: &mut Vec<Binding>,
    wanted: &[Wanted],
    retry: bool,
) -> Vec<(String, Refused)> {
    // All that changed is let go first, so that two can swap keys.
    bindings.retain(|b| {
        wanted
            .iter()
            .any(|(id, _, keys)| *id == b.id && *keys == b.keys)
    });
    let mut refused = Vec::new();
    for (id, what, keys) in wanted {
        if let Some(b) = bindings.iter_mut().find(|b| b.id == *id) {
            if retry && !b.held {
                let _ = b.take();
            }
            continue;
        }
        let mut b = Binding {
            id: *id,
            what,
            keys: keys.clone(),
            held: false,
        };
        if let Err(why) = b.take() {
            tracing::warn!(hotkey = %keys, what, ?why, "hotkey refused");
            refused.push((keys.clone(), why));
        }
        bindings.push(b);
    }
    refused
}

/// Sleeps until this thread has a message, or for `most`.
fn wait_for_message(most: Duration) {
    unsafe {
        MsgWaitForMultipleObjectsEx(
            None,
            most.as_millis() as u32,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        );
    }
}

fn hotkey_loop(daemon: Daemon) {
    let mut bindings: Vec<Binding> = Vec::new();
    let mut tried = std::time::Instant::now();
    loop {
        let hotkeys = daemon.config.read().unwrap().hotkeys.clone();
        let retry = tried.elapsed() >= RETRY_KEYS;
        if retry {
            tried = std::time::Instant::now();
        }
        for (keys, why) in sync_hotkeys(&mut bindings, &wanted_keys(&hotkeys), retry) {
            notify(
                Kind::Error,
                &format!("Couldn't use {}", sc_core::keys::pretty(&keys)),
                match why {
                    Refused::Taken => "Another app has it. Change it in Settings.",
                    Refused::NotAKey => "It isn't a key SimpleClip knows. Change it in Settings.",
                },
            );
        }
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message != WM_HOTKEY {
                continue;
            }
            let id = msg.wParam.0 as i32;
            if let Some(b) = bindings.iter().find(|b| b.id == id) {
                tracing::info!(what = b.what, "hotkey pressed");
                if b.uses_alt() {
                    mask_alt();
                }
            }
            let d = daemon.clone();
            match id {
                SAVE_ID => {
                    std::thread::spawn(move || save_from_hotkey(&d, None));
                }
                SHOT_ID => {
                    std::thread::spawn(move || screenshot_from_hotkey(&d));
                }
                OPEN_ID => {
                    std::thread::spawn(open_gui);
                }
                id if id >= EXTRA_BASE => {
                    let index = (id - EXTRA_BASE) as usize;
                    if let Some(h) = hotkeys.extra.get(index).cloned() {
                        std::thread::spawn(move || run_action(&d, h.action, h.secs));
                    }
                }
                _ => {}
            }
        }
        wait_for_message(LOOK_FOR_CHANGES);
    }
}

fn run_action(daemon: &Daemon, action: sc_core::config::HotkeyAction, secs: u32) {
    use sc_core::config::HotkeyAction::*;
    match action {
        SaveLast => save_from_hotkey(daemon, Some(secs)),
        Screenshot => screenshot_from_hotkey(daemon),
        TogglePause => {
            let paused = daemon.capture_state() != CaptureState::Paused;
            daemon.set_paused(paused);
            // Pausing shows its own card.
            if !paused {
                notify(Kind::Info, "Recording resumed", "Clips can be saved again.");
            }
        }
        OpenApp => open_gui(),
        OpenFolder => open_folder(&daemon.config.read().unwrap().save.resolve_dir()),
    }
}

fn mask_alt() {
    unsafe {
        if GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000 == 0 {
            return;
        }
        let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0xE8),
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn save_from_hotkey(daemon: &Daemon, last_secs: Option<u32>) {
    if daemon.capture_state() == CaptureState::Paused {
        crate::notify::buffering_paused(&daemon.config.read().unwrap());
        return;
    }
    if let Err(e) = daemon.save_clip(last_secs) {
        tracing::warn!(error = %e, "hotkey save failed");
        notify(Kind::Error, "Couldn't save the clip", &sentence(&e));
    }
}

fn screenshot_from_hotkey(daemon: &Daemon) {
    if let Err(e) = daemon.screenshot() {
        tracing::warn!(error = %e, "hotkey screenshot failed");
        notify(Kind::Error, "Couldn't take the screenshot", &sentence(&e));
    }
}

pub fn announce_startup(daemon: Daemon) {
    std::thread::Builder::new()
        .name("sc-startup-card".into())
        .spawn(move || {
            let (notify_on, check, hotkey, secs) = {
                let c = daemon.config.read().unwrap();
                (
                    c.general.notify,
                    c.general.update_check,
                    c.hotkeys.save.clone(),
                    c.buffer.replay_duration_secs,
                )
            };
            if !notify_on {
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
            let mut title = "SimpleClip is running".to_string();
            let mut lines = vec![if hotkey.trim().is_empty() {
                "No shortcut is set for saving clips".to_string()
            } else {
                format!(
                    "{} saves the last {}",
                    sc_core::keys::pretty(&hotkey),
                    sc_core::config::describe_secs(secs)
                )
            }];
            if check {
                let mut result = Err(String::new());
                for attempt in 0..4 {
                    result = sc_core::update::fetch_latest(VERSION);
                    if result.is_ok() {
                        break;
                    }
                    if attempt < 3 {
                        std::thread::sleep(std::time::Duration::from_secs(3));
                    }
                }
                match result {
                    Ok(Some(r)) => {
                        if first_time_for(&r.version) {
                            title = format!("SimpleClip {} is available", r.version);
                            lines.insert(0, HOW_TO_UPDATE.to_string());
                            if daemon.config.read().unwrap().general.update_sound {
                                play_update_sound();
                            }
                        }
                    }
                    Ok(None) => lines.push(format!("You are up to date ({VERSION})")),
                    Err(_) => lines.push("Couldn't check for updates".to_string()),
                }
            }
            crate::popup::show(crate::popup::Popup {
                kind: Kind::Info,
                compact: false,
                title,
                lines,
            });
        })
        .ok();
}

fn notify(kind: Kind, title: &str, line: &str) {
    crate::popup::show(crate::popup::Popup::simple(kind, title, line));
}

/// Reasons are written to follow a colon. On a card they stand alone.
fn sentence(reason: &str) -> String {
    let mut chars = reason.trim().chars();
    let first: String = chars
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    let end = if reason.trim().ends_with(['.', '?', '!']) {
        ""
    } else {
        "."
    };
    format!("{first}{}{end}", chars.as_str())
}

pub fn init_dpi() {
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

static SAVE_WAV: &[u8] = include_bytes!("../../../assets/sounds/save.wav");
static STACK_WAV: &[u8] = include_bytes!("../../../assets/sounds/stack.wav");
static UPDATE_WAV: &[u8] = include_bytes!("../../../assets/sounds/update.wav");

pub fn play_update_sound() {
    unsafe {
        let _ = PlaySoundW(
            windows::core::PCWSTR(UPDATE_WAV.as_ptr() as *const u16),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

const UPDATE_EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 60);

const VERSION: &str = env!("CARGO_PKG_VERSION");
const HOW_TO_UPDATE: &str = "Open SimpleClip to update. It only takes a moment.";

/// Whether this version was not announced before, on this start or an earlier
/// one. If that can't be noted it stays quiet: the window says it too.
fn first_time_for(version: &str) -> bool {
    sc_core::paths::dirs().is_some_and(|d| first_note(&d.data_local_dir().join("update"), version))
}

fn first_note(dir: &std::path::Path, version: &str) -> bool {
    let note = dir.join("announced.txt");
    let told = std::fs::read_to_string(&note).is_ok_and(|v| v == version);
    !told && std::fs::create_dir_all(dir).is_ok() && std::fs::write(note, version).is_ok()
}

fn announce_update(general: &sc_core::config::GeneralSettings, version: &str) {
    if !first_time_for(version) {
        return;
    }
    crate::popup::show(crate::popup::Popup {
        kind: Kind::Info,
        compact: false,
        title: format!("SimpleClip {version} is available"),
        lines: vec![HOW_TO_UPDATE.to_string(), format!("You have {VERSION}")],
    });
    if general.update_sound {
        play_update_sound();
    }
}

pub fn watch_updates(daemon: Daemon) {
    std::thread::Builder::new()
        .name("sc-update-watch".into())
        .spawn(move || loop {
            std::thread::sleep(UPDATE_EVERY);
            let general = daemon.config.read().unwrap().general.clone();
            // It is told at a later round instead of over a game.
            if !general.update_check || !general.notify || screen_is_taken() {
                continue;
            }
            if let Ok(Some(release)) = sc_core::update::fetch_latest(VERSION) {
                announce_update(&general, &release.version);
            }
        })
        .ok();
}

pub fn play_save_sound(g: &sc_core::config::GeneralSettings) {
    use windows::core::HSTRING;
    unsafe {
        if let Some(file) = g.save_sound_file.as_ref().filter(|f| f.exists()) {
            let name = HSTRING::from(file.as_os_str());
            if PlaySoundW(&name, None, SND_FILENAME | SND_ASYNC | SND_NODEFAULT).as_bool() {
                return;
            }
        }
        let built_in = match g.save_sound_style {
            sc_core::config::SaveSound::Shutter => SAVE_WAV,
            sc_core::config::SaveSound::Stack => STACK_WAV,
        };
        let _ = PlaySoundW(
            windows::core::PCWSTR(built_in.as_ptr() as *const u16),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

pub fn set_autostart(on: bool) {
    // A test copy must not take over, or remove, the real one's entry.
    if sc_core::paths::sandboxed() {
        return;
    }
    use winreg::enums::{HKEY_CURRENT_USER, KEY_WRITE};
    use winreg::RegKey;
    let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_WRITE)
    else {
        return;
    };
    if on {
        if let Ok(exe) = std::env::current_exe() {
            let _ = key.set_value(RUN_VALUE, &format!("\"{}\"", exe.display()));
        }
    } else {
        let _ = key.delete_value(RUN_VALUE);
    }
}

/// Drawn on the spot so that it carries the current accent.
fn tray_icon_image(accent: [u8; 3], paused: bool, waiting: bool) -> tray_icon::Icon {
    const N: u32 = 32;
    let colors = logo::system(accent);
    let pixels = if paused {
        let glyph = logo::Glyph::Pause;
        logo::render_glyph(N, &logo::for_glyph(glyph, colors), glyph)
    } else if waiting {
        logo::render(N, &logo::paused(colors))
    } else {
        logo::render(N, &colors)
    };
    tray_icon::Icon::from_rgba(pixels, N, N).expect("valid icon")
}

fn accent_of(daemon: &Daemon) -> [u8; 3] {
    let g = &daemon.config.read().unwrap().general;
    look(&g.theme, g.accent.as_deref(), true).accent
}

fn raise_gui() -> bool {
    unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> BOOL {
        let mut title = [0u16; 32];
        let n = GetWindowTextW(hwnd, &mut title).max(0) as usize;
        let is_title = String::from_utf16_lossy(&title[..n]) == "SimpleClip";
        // The clips folder has the same name in Explorer.
        let ours = || owner_of(hwnd).is_some_and(|(_, exe)| exe.ends_with("sc-gui.exe"));
        if is_title && (IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool()) && ours() {
            *(found.0 as *mut Option<HWND>) = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    unsafe {
        let mut found: Option<HWND> = None;
        let _ = EnumWindows(
            Some(visit),
            LPARAM(&mut found as *mut Option<HWND> as isize),
        );
        let Some(hwnd) = found else { return false };
        if !IsIconic(hwnd).as_bool() && GetForegroundWindow() == hwnd {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
            return true;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
        true
    }
}

fn open_gui() {
    if raise_gui() {
        return;
    }
    let gui = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("sc-gui.exe")))
        .filter(|p| p.exists());
    match gui {
        Some(p) => {
            let _ = Command::new(p).spawn();
        }
        None => notify(
            Kind::Error,
            "Couldn't open SimpleClip",
            "Some of its files are missing. Install it again.",
        ),
    }
}

fn open_folder(path: &std::path::Path) {
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("explorer.exe").arg(path).spawn();
}

static QUIT: AtomicBool = AtomicBool::new(false);

/// Ends the program from any thread, by way of `run_tray`.
pub fn quit() {
    QUIT.store(true, Ordering::Release);
}

/// Ends the process at once. A normal exit, with the recorder still running,
/// was seen to hang for half a minute.
pub fn leave() -> ! {
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
    std::process::abort()
}

/// How long the icon may lag behind. A click is acted on at once.
const TRAY_REFRESH: Duration = Duration::from_millis(500);
/// Explorer can be busy, or gone, when the icon is put up.
const TRAY_RETRY: Duration = Duration::from_secs(5);

pub fn run_tray(daemon: Daemon) {
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{TrayIconBuilder, TrayIconEvent};

    let save = MenuItem::new("Save clip now", true, None);
    let shot = MenuItem::new("Take screenshot", true, None);
    let open_gui_item = MenuItem::new("Open SimpleClip", true, None);
    let folder = MenuItem::new("Open clips folder", true, None);
    let pause = MenuItem::new("Pause recording", true, None);
    let autostart = CheckMenuItem::new("Start with Windows", true, false, None);
    let quit_item = MenuItem::new("Quit", true, None);

    let menu = Menu::new();
    let _ = menu.append_items(&[
        &save,
        &shot,
        &PredefinedMenuItem::separator(),
        &open_gui_item,
        &folder,
        &PredefinedMenuItem::separator(),
        &pause,
        &autostart,
        &PredefinedMenuItem::separator(),
        &quit_item,
    ]);

    let put_up = || {
        TrayIconBuilder::new()
            .with_menu(Box::new(menu.clone()))
            .with_menu_on_left_click(false)
            .with_tooltip("SimpleClip")
            .with_icon(tray_icon_image(accent_of(&daemon), false, false))
            .build()
            .expect("tray icon")
    };
    let mut tray = put_up();

    let (save_id, shot_id, gui_id, folder_id, pause_id, auto_id, quit_id) = (
        save.id().clone(),
        shot.id().clone(),
        open_gui_item.id().clone(),
        folder.id().clone(),
        pause.id().clone(),
        autostart.id().clone(),
        quit_item.id().clone(),
    );

    {
        let d = daemon.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let id = e.id;
            if id == save_id {
                let d = d.clone();
                std::thread::spawn(move || save_from_hotkey(&d, None));
            } else if id == shot_id {
                let d = d.clone();
                std::thread::spawn(move || screenshot_from_hotkey(&d));
            } else if id == gui_id {
                open_gui();
            } else if id == folder_id {
                open_folder(&d.config.read().unwrap().save.resolve_dir());
            } else if id == pause_id {
                let paused = d.capture_state() != CaptureState::Paused;
                d.set_paused(paused);
            } else if id == auto_id {
                if let Ok(path) = sc_core::config::Config::default_path() {
                    if let Ok(mut cfg) = sc_core::config::Config::load(&path) {
                        cfg.general.autostart = !cfg.general.autostart;
                        let _ = cfg.save(&path);
                    }
                }
            } else if id == quit_id {
                quit();
            }
        }));
    }
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::DoubleClick { .. } = e {
            open_gui();
        }
    }));

    let mut msg = MSG::default();
    let mut shown = None;
    let mut tried = std::time::Instant::now();
    loop {
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if QUIT.load(Ordering::Acquire) {
            return;
        }
        let starts_itself = daemon.config.read().unwrap().general.autostart;
        if autostart.is_checked() != starts_itself {
            autostart.set_checked(starts_itself);
        }
        let now = (daemon.capture_state(), daemon.waiting(), accent_of(&daemon));
        if shown != Some(now) {
            let (state, waiting, accent) = now;
            let paused = state == CaptureState::Paused;
            let stopped = state == CaptureState::Stopped;
            pause.set_text(if paused {
                "Resume recording"
            } else {
                "Pause recording"
            });
            let icon = tray_icon_image(accent, paused, waiting || stopped);
            let tip = if paused {
                "SimpleClip - paused"
            } else if stopped {
                "SimpleClip - not recording"
            } else if waiting {
                "SimpleClip - waiting for a game"
            } else {
                "SimpleClip - recording"
            };
            if tray.set_icon(Some(icon)).is_ok() && tray.set_tooltip(Some(tip)).is_ok() {
                shown = Some(now);
            } else if tried.elapsed() >= TRAY_RETRY {
                tried = std::time::Instant::now();
                tray = put_up();
            }
        }
        wait_for_message(TRAY_REFRESH);
    }
}

/// Whether something, such as a game or a film, fills the screen.
fn screen_is_taken() -> bool {
    use windows::Win32::UI::Shell::{
        SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE,
        QUNS_RUNNING_D3D_FULL_SCREEN,
    };
    let taken = [
        QUNS_BUSY,
        QUNS_RUNNING_D3D_FULL_SCREEN,
        QUNS_PRESENTATION_MODE,
    ];
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| taken.contains(&s))
}

pub fn exclusive_fullscreen() -> bool {
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    unsafe {
        SHQueryUserNotificationState()
            .map(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modifier_combos() {
        let (m, vk) = parse_hotkey("ctrl+alt+F10").unwrap();
        assert_eq!(m, MOD_CONTROL | MOD_ALT);
        assert_eq!(vk, 0x79);
        let (m, vk) = parse_hotkey("SUPER + shift + c").unwrap();
        assert_eq!(m, MOD_WIN | MOD_SHIFT);
        assert_eq!(vk, b'C' as u32);
    }

    #[test]
    fn parses_bare_and_named_keys() {
        assert_eq!(parse_hotkey("F9"), Some((HOT_KEY_MODIFIERS(0), 0x78)));
        assert_eq!(parse_hotkey("ALT+PRINT").unwrap().1, 0x2C);
        assert_eq!(parse_hotkey("CTRL+7").unwrap().1, b'7' as u32);
    }

    #[test]
    fn parses_any_key() {
        assert_eq!(parse_hotkey("`"), Some((HOT_KEY_MODIFIERS(0), 0xC0)));
        assert_eq!(parse_hotkey("CTRL+ALT+LEFT").unwrap().1, 0x25);
        assert_eq!(parse_hotkey("ALT+VK_FA").unwrap().1, 0xFA);
        assert_eq!(parse_hotkey("SHIFT+-").unwrap().1, 0xBD);
    }

    #[test]
    fn rejects_malformed_hotkeys() {
        assert!(parse_hotkey("").is_none());
        assert!(parse_hotkey("CTRL+").is_none());
        assert!(parse_hotkey("CTRL+ALT").is_none());
        assert!(parse_hotkey("A+B").is_none());
        assert!(parse_hotkey("ALT+F99").is_none());
        assert!(parse_hotkey("ALT+NOPE").is_none());
    }

    #[test]
    fn local_time_is_plausible() {
        let (y, mo, d, h, mi, s) = local_time();
        assert!(y >= 2024 && (1..=12).contains(&mo) && (1..=31).contains(&d));
        assert!(h < 24 && mi < 60 && s < 61);
    }
}

#[cfg(test)]
mod update_tests {
    use super::*;

    #[test]
    fn a_version_is_announced_once() {
        let dir = std::env::temp_dir().join(format!("sc-announced-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for version in ["6.4.0", "6.5.0"] {
            assert!(first_note(&dir, version));
            assert!(!first_note(&dir, version));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod hotkey_tests {
    use super::*;
    use sc_core::config::{ExtraHotkey, HotkeyAction, HotkeySettings};

    /// Keys no keyboard has. Every test uses its own, since Windows gives each
    /// combination to one thread only.
    fn k(n: u32) -> String {
        format!("CTRL+ALT+SHIFT+F{n}")
    }

    fn settings(save: &str, screenshot: &str, extra: &[&str]) -> HotkeySettings {
        HotkeySettings {
            save: save.into(),
            screenshot: screenshot.into(),
            open: String::new(),
            extra: extra
                .iter()
                .map(|keys| ExtraHotkey {
                    keys: keys.to_string(),
                    action: HotkeyAction::Screenshot,
                    secs: 30,
                })
                .collect(),
        }
    }

    #[derive(Default)]
    struct Keys(Vec<Binding>);

    impl Keys {
        fn sync(&mut self, h: &HotkeySettings, retry: bool) -> Vec<(String, Refused)> {
            sync_hotkeys(&mut self.0, &wanted_keys(h), retry)
        }

        fn held(&self) -> Vec<(i32, String)> {
            let held = self.0.iter().filter(|b| b.held);
            held.map(|b| (b.id, b.keys.clone())).collect()
        }
    }

    #[test]
    fn save_and_screenshot_can_swap_keys() {
        let mut keys = Keys::default();
        assert!(keys.sync(&settings(&k(13), &k(14), &[]), false).is_empty());
        assert!(keys.sync(&settings(&k(14), &k(13), &[]), false).is_empty());
        assert_eq!(keys.held(), [(SAVE_ID, k(14)), (SHOT_ID, k(13))]);
    }

    #[test]
    fn a_key_another_app_has_is_told_once_and_taken_when_it_is_free() {
        let (ready, is_ready) = std::sync::mpsc::channel();
        let (let_go, wait) = std::sync::mpsc::channel::<()>();
        let other = std::thread::spawn(move || {
            let mut keys = Keys::default();
            keys.sync(&settings(&k(15), "", &[]), false);
            ready.send(keys.held().len()).unwrap();
            let _ = wait.recv();
        });
        assert_eq!(is_ready.recv().unwrap(), 1);
        let h = settings(&k(15), "", &[]);
        let mut keys = Keys::default();
        assert_eq!(keys.sync(&h, false), [(k(15), Refused::Taken)]);
        assert!(keys.sync(&h, true).is_empty());
        assert!(keys.held().is_empty());
        let_go.send(()).unwrap();
        other.join().unwrap();
        assert!(keys.sync(&h, false).is_empty());
        assert!(keys.held().is_empty(), "only tried again now and then");
        assert!(keys.sync(&h, true).is_empty());
        assert_eq!(keys.held(), [(SAVE_ID, k(15))]);
    }

    #[test]
    fn a_shortcut_used_twice_goes_to_the_first() {
        let mut keys = Keys::default();
        let extra = [&k(17)[..], &k(16).to_lowercase(), "", &k(17)];
        assert!(keys.sync(&settings(&k(16), "", &extra), false).is_empty());
        assert_eq!(keys.held(), [(SAVE_ID, k(16)), (EXTRA_BASE, k(17))]);
        keys.sync(&settings(&k(17), "", &extra), false);
        assert_eq!(
            keys.held(),
            [(SAVE_ID, k(17)), (EXTRA_BASE + 1, k(16).to_lowercase())]
        );
    }

    #[test]
    fn removing_the_first_shortcut_keeps_the_rest_working() {
        let mut keys = Keys::default();
        let extra = [&k(18)[..], &k(19), &k(20)];
        keys.sync(&settings("", "", &extra), false);
        assert!(keys.sync(&settings("", "", &extra[1..]), false).is_empty());
        assert_eq!(keys.held(), [(EXTRA_BASE, k(19)), (EXTRA_BASE + 1, k(20))]);
        keys.sync(&settings("", "", &[]), false);
        assert!(keys.held().is_empty());
    }

    #[test]
    fn a_key_that_does_not_exist_is_refused_as_such() {
        let mut keys = Keys::default();
        let refused = keys.sync(&settings("ALT+NOPE", "", &[]), false);
        assert_eq!(refused, [("ALT+NOPE".to_string(), Refused::NotAKey)]);
    }

    #[test]
    fn waiting_ends_as_soon_as_there_is_a_message() {
        use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_APP};
        let mut msg = MSG::default();
        let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) };
        let me = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            unsafe { PostThreadMessageW(me, WM_APP, Default::default(), Default::default()) }
        });
        let began = std::time::Instant::now();
        wait_for_message(Duration::from_secs(10));
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn reasons_become_sentences() {
        assert_eq!(sentence("the disk is full"), "The disk is full.");
        assert_eq!(sentence("Raise it in System."), "Raise it in System.");
    }
}
