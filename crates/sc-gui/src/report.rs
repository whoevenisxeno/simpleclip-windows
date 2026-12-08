//! Gathers what is needed to look into a problem into one text file that can
//! be sent to someone: versions, settings and the latest part of the log.
//! Names and folders that belong to the person are hidden.

use std::path::{Path, PathBuf};

/// How many of the newest daily logs are included.
const LOG_FILES: usize = 3;
/// How many of each log's last lines are kept.
const LOG_LINES: usize = 2500;

pub fn logs_dir() -> Option<PathBuf> {
    sc_core::paths::dirs().map(|d| d.data_local_dir().join("logs"))
}

/// Where the finished report is put.
fn report_path() -> Option<PathBuf> {
    let dir = sc_core::paths::dirs()?.data_local_dir().join("reports");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("SimpleClip-report.txt"))
}

/// Writes the report and returns where it went.
pub fn write() -> Result<PathBuf, String> {
    let path = report_path().ok_or("could not find a place to save the report")?;
    let logs = logs_dir().ok_or("could not find the logs folder")?;
    let config = sc_core::config::Config::default_path()
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok());
    let text = build(&logs, config.as_deref(), &secrets());
    std::fs::write(&path, text).map_err(|e| format!("could not write the report: {e}"))?;
    Ok(path)
}

/// Shows the report in a folder window with the file picked, ready to drag.
pub fn reveal(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .creation_flags(0x0800_0000)
            .spawn();
    }
    #[cfg(not(windows))]
    if let Some(dir) = path.parent() {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

pub fn open_folder(dir: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer")
            .arg(dir)
            .creation_flags(0x0800_0000)
            .spawn();
    }
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}

/// Words that identify the person and so are left out of the report.
fn secrets() -> Vec<String> {
    let mut out = Vec::new();
    for var in ["USERPROFILE", "HOME"] {
        if let Ok(v) = std::env::var(var) {
            out.push(v);
        }
    }
    for var in ["USERNAME", "USER"] {
        if let Ok(v) = std::env::var(var) {
            out.push(v);
        }
    }
    out
}

/// Replaces each secret, whatever its letter case, with a plain stand-in.
fn hide(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    let mut words: Vec<&String> = secrets.iter().filter(|s| s.len() >= 3).collect();
    // The long ones first, so a folder goes before the name inside it.
    words.sort_by_key(|w| std::cmp::Reverse(w.len()));
    for word in words {
        let stand_in = if word.contains(['\\', '/']) {
            "<home>"
        } else {
            "<user>"
        };
        out = replace_nocase(&out, word, stand_in);
    }
    out
}

fn replace_nocase(text: &str, find: &str, with: &str) -> String {
    let (lower, find) = (text.to_lowercase(), find.to_lowercase());
    // Lowercasing can change byte lengths for odd letters; then it is left be.
    if lower.len() != text.len() || find.is_empty() {
        return text.replace(find.as_str(), with);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(i) = lower[at..].find(&find) {
        out.push_str(&text[at..at + i]);
        out.push_str(with);
        at += i + find.len();
    }
    out.push_str(&text[at..]);
    out
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    let from = all.len().saturating_sub(lines);
    all[from..].join("\n")
}

fn build(logs: &Path, config: Option<&str>, secrets: &[String]) -> String {
    let mut out = String::new();
    out.push_str("SimpleClip report\n");
    out.push_str(&format!(
        "Version of the app: {}\n",
        env!("CARGO_PKG_VERSION")
    ));
    out.push_str(&format!(
        "Made at: {}\n\n",
        time::OffsetDateTime::now_local()
            .unwrap_or_else(|_| time::OffsetDateTime::now_utc())
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default()
    ));
    out.push_str("Names and folders of the person are replaced with <user> and <home>.\n\n");

    out.push_str("=== Settings (config.toml) ===\n");
    match config {
        Some(c) => out.push_str(&hide(c, secrets)),
        None => out.push_str("(not found)"),
    }
    out.push_str("\n\n");

    let mut files: Vec<PathBuf> = std::fs::read_dir(logs)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("scd.log"))
        })
        .collect();
    files.sort();
    let skip = files.len().saturating_sub(LOG_FILES);
    if files.is_empty() {
        out.push_str("=== No service logs found ===\n");
    }
    for file in files.into_iter().skip(skip) {
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push_str(&format!("=== {name} (last {LOG_LINES} lines) ===\n"));
        match std::fs::read(&file) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                out.push_str(&hide(&tail(&text, LOG_LINES), secrets));
            }
            Err(e) => out.push_str(&format!("(could not read: {e})")),
        }
        out.push_str("\n\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_folders_are_hidden_whatever_their_case() {
        let secrets = vec![r"C:\Users\Franky".to_string(), "Franky".to_string()];
        let line = r"clips in c:\users\franky\Videos by FRANKY";
        let hidden = hide(line, &secrets);
        assert_eq!(hidden, r"clips in <home>\Videos by <user>");
    }

    #[test]
    fn short_words_are_not_hidden() {
        let secrets = vec!["ab".to_string()];
        assert_eq!(hide("a cab", &secrets), "a cab");
    }

    #[test]
    fn only_the_end_of_a_long_log_is_kept() {
        let text = (1..=10)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(tail(&text, 3), "8\n9\n10");
        assert_eq!(tail(&text, 50).lines().count(), 10);
    }

    #[test]
    fn the_report_holds_settings_and_the_newest_logs() {
        let dir = std::env::temp_dir().join(format!("sc-report-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for day in ["01", "02", "03", "04"] {
            std::fs::write(
                dir.join(format!("scd.log.2026-12-{day}")),
                format!("day {day}"),
            )
            .unwrap();
        }
        let text = build(&dir, Some("fps = 60"), &[]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.contains("fps = 60"));
        assert!(!text.contains("day 01"));
        assert!(text.contains("day 04") && text.contains("day 02"));
    }
}
