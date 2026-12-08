//! What a vault file that is not a clip looks like, without opening it: a
//! tile for its kind, the first lines of a text file, the names inside a zip.
//! Only the start or the end of the file is fetched, and everything that comes
//! back is shown as plain text.

use crate::look::theme::{self, mix, pal_ui, Palette};
use crate::safe;
use crate::vault::Client;
use eframe::egui::{self, vec2, Align2, FontId, Rect, Rounding, Stroke};
use std::io::Read;

const TEXT_BYTES: u64 = 4096;
const TEXT_LINES: usize = 14;
const LINE_CHARS: usize = 110;
const ZIP_TAIL: u64 = 66 * 1024;
const ZIP_DIRECTORY_MAX: u64 = 512 * 1024;
const ZIP_NAMES: usize = 12;
const ZIP_SCAN: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Archive,
    Document,
    Text,
    Program,
    Audio,
    Data,
    Other,
}

impl Kind {
    pub fn of(name: &str) -> Self {
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" => Kind::Archive,
            "pdf" | "doc" | "docx" | "odt" | "rtf" | "ppt" | "pptx" | "xls" | "xlsx" | "ods" => {
                Kind::Document
            }
            "txt" | "md" | "log" | "ini" | "cfg" | "conf" | "toml" | "yaml" | "yml" | "json"
            | "xml" | "csv" | "tsv" | "properties" | "srt" | "lua" | "bat" | "cmd" | "ps1"
            | "sh" | "py" | "rs" | "js" | "ts" | "html" | "css" => Kind::Text,
            "exe" | "msi" | "dll" | "scr" | "com" | "jar" | "apk" | "appx" | "msix" | "lnk" => {
                Kind::Program
            }
            "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" => Kind::Audio,
            "bin" | "dat" | "db" | "sqlite" | "sav" | "dem" | "replay" => Kind::Data,
            _ => Kind::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Archive => "Archive",
            Kind::Document => "Document",
            Kind::Text => "Text",
            Kind::Program => "Program",
            Kind::Audio => "Audio",
            Kind::Data => "Data",
            Kind::Other => "File",
        }
    }

    pub fn color(self, p: &Palette) -> egui::Color32 {
        match self {
            Kind::Archive => p.orange,
            Kind::Document => p.red,
            Kind::Text => p.accent,
            Kind::Program => p.red,
            Kind::Audio => p.green,
            Kind::Data | Kind::Other => p.text_2,
        }
    }

    /// Programs and scripts can do things when opened.
    pub fn runs_code(name: &str) -> bool {
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        matches!(
            ext.as_str(),
            "exe"
                | "msi"
                | "dll"
                | "scr"
                | "com"
                | "jar"
                | "apk"
                | "appx"
                | "msix"
                | "lnk"
                | "bat"
                | "cmd"
                | "ps1"
                | "vbs"
                | "js"
                | "hta"
                | "cpl"
                | "reg"
        )
    }
}

/// The ending of a name in capitals, for the tile.
pub fn ending(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.chars().take(5).collect::<String>().to_uppercase())
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "FILE".into())
}

/// A tile for a file with no picture: its ending and its kind, in the
/// kind's colour.
pub fn tile(ui: &egui::Ui, rect: Rect, name: &str) {
    let p = pal_ui(ui);
    let kind = Kind::of(name);
    let color = kind.color(&p);
    let round = Rounding::same(8.0);
    ui.painter()
        .rect_filled(rect, round, mix(p.card_hi, color, 0.16));
    ui.painter()
        .rect_stroke(rect, round, Stroke::new(1.0_f32, mix(p.card, color, 0.40)));
    let tall = rect.height() > 70.0;
    let size = if tall {
        22.0
    } else {
        (rect.height() * 0.32).clamp(11.0, 16.0)
    };
    let shift = if rect.height() > 44.0 {
        size * 0.45
    } else {
        0.0
    };
    ui.painter().text(
        rect.center() - vec2(0.0, shift),
        Align2::CENTER_CENTER,
        ending(name),
        FontId::new(size, theme::semibold()),
        color,
    );
    if rect.height() > 44.0 {
        ui.painter().text(
            rect.center() + vec2(0.0, size * 0.75),
            Align2::CENTER_CENTER,
            kind.label(),
            FontId::proportional(11.0),
            p.text_2,
        );
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Peek {
    Text {
        lines: Vec<String>,
        more: bool,
    },
    Zip {
        names: Vec<String>,
        total: usize,
        /// Bytes once unpacked, when the whole list was read.
        unpacked: Option<u64>,
    },
    /// Nothing to show, and why.
    Nothing(&'static str),
}

/// Fetches what can be shown for this file. Runs in the background.
pub fn read(client: &Client, path: &str, size: u64) -> Peek {
    let name = path.rsplit('/').next().unwrap_or("");
    let kind = Kind::of(name);
    if kind == Kind::Program || (Kind::runs_code(name) && kind != Kind::Text) {
        return Peek::Nothing("Programs are not shown. Only run ones you trust.");
    }
    if size == 0 {
        return Peek::Nothing("This file is empty.");
    }
    if name.to_ascii_lowercase().ends_with(".zip") {
        return zip(client, path, size);
    }
    if kind == Kind::Archive || kind == Kind::Audio || kind == Kind::Document {
        return Peek::Nothing("No preview for this kind. Download it to open it.");
    }
    let end = TEXT_BYTES.min(size) - 1;
    let Ok(res) = client.part(path, 0, Some(end)) else {
        return Peek::Nothing("The preview could not be loaded.");
    };
    let mut bytes = Vec::new();
    if res
        .into_reader()
        .take(TEXT_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return Peek::Nothing("The preview could not be loaded.");
    }
    match text_lines(&bytes, size > TEXT_BYTES) {
        Some(p) => p,
        None => Peek::Nothing("This does not look like plain text."),
    }
}

/// The first lines, when the bytes read as text.
pub fn text_lines(bytes: &[u8], cut: bool) -> Option<Peek> {
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t.to_string(),
        // The read may stop inside a character.
        Err(e) if e.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()
        }
        Err(_) => return None,
    };
    let odd = text
        .chars()
        .filter(|c| c.is_control() && !matches!(*c, '\n' | '\r' | '\t'))
        .count();
    if odd * 50 > text.chars().count().max(1) {
        return None;
    }
    let mut lines: Vec<String> = text
        .lines()
        .map(|l| safe::clean_text(&l.replace('\t', "    "), LINE_CHARS))
        .collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let more = cut || lines.len() > TEXT_LINES;
    lines.truncate(TEXT_LINES);
    if lines.is_empty() {
        return None;
    }
    Some(Peek::Text { lines, more })
}

fn zip(client: &Client, path: &str, size: u64) -> Peek {
    let sorry = Peek::Nothing("This zip could not be read.");
    let tail_len = ZIP_TAIL.min(size);
    let get = |from: u64, to: u64| -> Option<Vec<u8>> {
        let res = client.part(path, from, Some(to)).ok()?;
        let mut out = Vec::new();
        res.into_reader()
            .take(to - from + 1)
            .read_to_end(&mut out)
            .ok()?;
        Some(out)
    };
    let tail_at = size - tail_len;
    let Some(tail) = get(tail_at, size - 1) else {
        return sorry;
    };
    let Some((entries, dir_size, dir_at)) = end_of_directory(&tail) else {
        return sorry;
    };
    if dir_size > ZIP_DIRECTORY_MAX || dir_at.saturating_add(dir_size) > size {
        return Peek::Nothing("This zip is too large to list.");
    }
    let dir = if dir_at >= tail_at {
        tail[(dir_at - tail_at) as usize..].to_vec()
    } else {
        match get(dir_at, dir_at + dir_size - 1) {
            Some(d) => d,
            None => return sorry,
        }
    };
    names_in(&dir, entries)
}

/// How many entries, how big the directory is and where it starts, from the
/// end of a zip.
pub fn end_of_directory(tail: &[u8]) -> Option<(usize, u64, u64)> {
    let at = (0..tail.len().checked_sub(21)?)
        .rev()
        .find(|&i| tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06])?;
    let r = &tail[at..];
    let entries = u16::from_le_bytes([r[10], r[11]]) as usize;
    let dir_size = u32::from_le_bytes([r[12], r[13], r[14], r[15]]) as u64;
    let dir_at = u32::from_le_bytes([r[16], r[17], r[18], r[19]]) as u64;
    // Zip64 puts the real numbers elsewhere.
    if dir_at == 0xFFFF_FFFF || dir_size == 0xFFFF_FFFF || entries == 0xFFFF {
        return None;
    }
    Some((entries, dir_size, dir_at))
}

/// The first names in a zip's directory.
pub fn names_in(dir: &[u8], entries: usize) -> Peek {
    let mut names = Vec::new();
    let mut unpacked = 0u64;
    let mut at = 0usize;
    let mut read = 0usize;
    while read < entries.min(ZIP_SCAN) {
        let Some(head) = dir.get(at..at + 46) else {
            break;
        };
        if head[..4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let u16at = |i: usize| u16::from_le_bytes([head[i], head[i + 1]]) as usize;
        let (name_len, extra, comment) = (u16at(28), u16at(30), u16at(32));
        unpacked += u32::from_le_bytes([head[24], head[25], head[26], head[27]]) as u64;
        let Some(raw) = dir.get(at + 46..at + 46 + name_len) else {
            break;
        };
        if names.len() < ZIP_NAMES {
            let name = String::from_utf8_lossy(raw).replace('\\', "/");
            names.push(safe::clean_text(&name, 90));
        }
        at += 46 + name_len + extra + comment;
        read += 1;
    }
    if names.is_empty() {
        return Peek::Nothing("This zip is empty.");
    }
    Peek::Zip {
        names,
        total: entries,
        unpacked: (read == entries).then_some(unpacked),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_zip(names: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut dir = Vec::new();
        for name in names {
            let at = out.len() as u32;
            out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            out.extend_from_slice(&[0u8; 26]);
            out.extend_from_slice(name.as_bytes());
            dir.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            let mut head = [0u8; 42];
            head[20..24].copy_from_slice(&5u32.to_le_bytes());
            head[24..26].copy_from_slice(&(name.len() as u16).to_le_bytes());
            head[38..42].copy_from_slice(&at.to_le_bytes());
            dir.extend_from_slice(&head);
            dir.extend_from_slice(name.as_bytes());
        }
        let dir_at = out.len() as u32;
        out.extend_from_slice(&dir);
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
        out.extend_from_slice(&(names.len() as u16).to_le_bytes());
        out.extend_from_slice(&(names.len() as u16).to_le_bytes());
        out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
        out.extend_from_slice(&dir_at.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    #[test]
    fn a_zip_lists_its_names() {
        let zip = tiny_zip(&["binds.cfg", "crosshair/main.cfg", "notes.txt"]);
        let (entries, size, at) = end_of_directory(&zip).unwrap();
        assert_eq!(entries, 3);
        let peek = names_in(&zip[at as usize..(at + size) as usize], entries);
        assert_eq!(
            peek,
            Peek::Zip {
                names: vec![
                    "binds.cfg".into(),
                    "crosshair/main.cfg".into(),
                    "notes.txt".into()
                ],
                total: 3,
                unpacked: Some(15),
            }
        );
    }

    #[test]
    fn something_that_is_not_a_zip_has_no_list() {
        assert!(end_of_directory(&[7u8; 300]).is_none());
        assert!(matches!(names_in(&[1, 2, 3], 4), Peek::Nothing(_)));
    }

    #[test]
    fn text_shows_its_first_lines_and_binary_shows_nothing() {
        let lines = "one\ntwo\n".repeat(20);
        let Some(Peek::Text { lines, more }) = text_lines(lines.as_bytes(), false) else {
            panic!("text")
        };
        assert_eq!(lines.len(), TEXT_LINES);
        assert!(more);
        assert!(text_lines(&[0x4d, 0x5a, 0, 0, 3], false).is_none());
        assert!(text_lines(b"", false).is_none());
        // Cut in the middle of a character.
        let cut = "caf\u{e9}".as_bytes();
        assert!(text_lines(&cut[..cut.len() - 1], true).is_some());
    }

    #[test]
    fn control_and_direction_characters_never_reach_the_screen() {
        let typed = "a\u{202E}b\u{200B}c and then some more plain words\n";
        let Some(Peek::Text { lines, .. }) = text_lines(typed.as_bytes(), false) else {
            panic!("text")
        };
        assert_eq!(
            lines,
            vec!["abc and then some more plain words".to_string()]
        );
    }

    #[test]
    fn kinds_follow_the_ending() {
        assert_eq!(Kind::of("a.ZIP"), Kind::Archive);
        assert_eq!(Kind::of("a.cfg"), Kind::Text);
        assert_eq!(Kind::of("noending"), Kind::Other);
        assert!(Kind::runs_code("setup.EXE"));
        assert!(!Kind::runs_code("notes.txt"));
        assert_eq!(ending("a.tar.gz"), "GZ");
        assert_eq!(ending("README"), "FILE");
    }
}
