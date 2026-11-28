//! The smallest useful add-on. SimpleClip runs it with `--button greet --clip
//! <path>`, and it answers with one line of JSON.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::PathBuf;

fn json_text(s: &str) -> String {
    let escaped: String = s
        .chars()
        .map(|c| match c {
            '"' => "\\\"".to_string(),
            '\\' => "\\\\".to_string(),
            c if c.is_control() => " ".to_string(),
            c => c.to_string(),
        })
        .collect();
    format!("\"{escaped}\"")
}

/// Asks SimpleClip for something (7.7.0 and later). Older apps ignore it.
fn ask_host(request: &str) -> std::io::Result<()> {
    let own = std::env::current_exe()?;
    let folder = own.parent().unwrap_or(&own).join("host");
    std::fs::create_dir_all(&folder)?;
    let name = format!("{}", std::process::id());
    let temp = folder.join(format!("{name}.tmp"));
    std::fs::write(&temp, request)?;
    std::fs::rename(temp, folder.join(format!("{name}.json")))
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mut clip = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            // Nothing of ours lives outside this folder.
            Some("--uninstall") => return,
            Some("--clip") => clip = args.next().map(PathBuf::from),
            _ => {}
        }
    }
    let name = clip
        .as_deref()
        .and_then(|c| c.file_name())
        .map_or("there".to_string(), |n| n.to_string_lossy().into_owned());
    let _ = ask_host(r#"{"do":"rescan"}"#);
    println!("{{\"toast\":{}}}", json_text(&format!("Hello, {name}")));
}
