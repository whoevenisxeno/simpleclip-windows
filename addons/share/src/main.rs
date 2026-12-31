#![cfg_attr(windows, windows_subsystem = "windows")]

use sc_share::app::{self, inbox};
use sc_share::{data, net};
use std::path::PathBuf;

/// SimpleClip reads our output until every handle to it is closed. Without
/// this, the window we start would keep it open and the button would hang.
fn keep_pipes_to_ourselves() {
    use windows::Win32::Foundation::{SetHandleInformation, HANDLE_FLAGS, HANDLE_FLAG_INHERIT};
    use windows::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        unsafe {
            if let Ok(handle) = GetStdHandle(which) {
                let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
            }
        }
    }
}

fn start_window() -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    keep_pipes_to_ourselves();
    std::fs::create_dir_all(data::dir())?;
    Command::new(std::env::current_exe()?)
        .current_dir(data::dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

/// With `hosted`, SimpleClip shows the page itself, so no window is started.
fn button(request: inbox::Request, hosted: bool) {
    let what = if request.picked.is_empty() {
        "Opening Clip sharing"
    } else {
        "Choose where to send it in Clip sharing"
    };
    let done = inbox::post(&request).and_then(|()| {
        if hosted || inbox::window_open() {
            Ok(())
        } else {
            start_window().map_err(|e| e.to_string())
        }
    });
    let answer = match done {
        // Hosted, the page opens right there, so no message is needed.
        Ok(()) if hosted => serde_json::json!({}),
        Ok(()) => serde_json::json!({ "toast": what }),
        Err(e) => serde_json::json!({ "error": format!("Clip sharing couldn't open: {e}") }),
    };
    println!("{answer}");
}

/// SimpleClip asks this after a clip is edited: is there a vault to offer?
fn offer() {
    let connected = data::load().is_ok_and(|s| s.terms >= data::TERMS && s.vault.is_some());
    let answer = if connected {
        serde_json::json!({ "offer": true })
    } else {
        serde_json::json!({})
    };
    println!("{answer}");
}

/// SimpleClip calls this before deleting the add-on.
fn uninstall() {
    if let Some(port) = data::load().ok().and_then(|s| s.mapped_port) {
        // SimpleClip ends us after 20 s. A slow router must not keep the data.
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = net::close_router(port);
            let _ = done.send(());
        });
        let _ = wait.recv_timeout(std::time::Duration::from_secs(12));
    }
    let _ = data::wipe();
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mut request = inbox::Request::default();
    let (mut parent, mut hosted, mut ask) = (None, false, false);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--uninstall") => return uninstall(),
            Some("--button") => {
                request.action = args
                    .next()
                    .and_then(|a| a.into_string().ok())
                    .unwrap_or_default()
            }
            Some("--clip") => request.picked.extend(args.next().map(PathBuf::from)),
            Some("--clips" | "--also") => request.clips.extend(args.next().map(PathBuf::from)),
            // SimpleClip 7.7.0 and later: show ourselves inside its window.
            Some("--host") => parent = args.next().and_then(|a| a.to_str()?.parse::<isize>().ok()),
            Some("--hosted") => hosted = true,
            Some("--ask") => ask = true,
            Some("--set") => {
                args.next();
            }
            _ => {}
        }
    }
    if ask {
        return offer();
    }
    if parent.is_none() && !request.action.is_empty() {
        return button(request, hosted);
    }
    if let Err(e) = app::run(parent) {
        // A page reports a failure by stopping; SimpleClip says so.
        if parent.is_some() {
            std::process::exit(1);
        }
        rfd::MessageDialog::new()
            .set_title("Clip sharing")
            .set_description(format!("Clip sharing couldn't start: {e}"))
            .show();
    }
}
