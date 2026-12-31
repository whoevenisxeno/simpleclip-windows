//! What a vault file that is not a clip looks like, without opening it: a
//! tile for its kind, and facts read from the file's own bytes. Pictures are
//! shown, music shows its tags and cover, documents their title and text,
//! archives their contents, programs their header. Only parts of the file are
//! fetched, nothing is ever run, and everything that comes back is shown as
//! plain text.

use crate::look::theme::{self, mix, pal_ui, Palette};
use crate::safe;
use crate::vault::Client;
use eframe::egui::{self, vec2, Align2, FontId, Rect, Rounding, Stroke};
use std::io::{Cursor, Read};

const HEAD: u64 = 8192;
const TEXT_BYTES: u64 = 64 * 1024;
const TEXT_LINES: usize = 14;
const LINE_CHARS: usize = 110;
const IMAGE_MAX: u64 = 8 * 1024 * 1024;
const PICTURE_SIDE: u32 = 560;
const COVER_MAX: usize = 4 * 1024 * 1024;
const PDF_ALL: u64 = 6 * 1024 * 1024;
const PDF_PART: u64 = 512 * 1024;
const ZIP_TAIL: u64 = 66 * 1024;
const ZIP_DIRECTORY_MAX: u64 = 512 * 1024;
const ZIP_NAMES: usize = 12;
const ZIP_SCAN: usize = 2000;
const PART_MAX: u64 = 1024 * 1024;
const INFLATED_MAX: u64 = 2 * 1024 * 1024;
const TAR_SCAN: u64 = 256 * 1024;
const TABLE_ROWS: usize = 8;
const TABLE_COLS: usize = 8;
const HEX_BYTES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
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
        match extension(name).as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" | "tif" | "tiff"
            | "heic" | "avif" | "psd" => Kind::Image,
            "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "iso" => {
                Kind::Archive
            }
            "pdf" | "doc" | "docx" | "odt" | "rtf" | "ppt" | "pptx" | "odp" | "xls" | "xlsx"
            | "ods" | "epub" => Kind::Document,
            "txt" | "md" | "log" | "ini" | "cfg" | "conf" | "toml" | "yaml" | "yml" | "json"
            | "xml" | "csv" | "tsv" | "properties" | "srt" | "lua" | "bat" | "cmd" | "ps1"
            | "sh" | "py" | "rs" | "js" | "ts" | "html" | "css" | "reg" | "vbs" | "url" => {
                Kind::Text
            }
            "exe" | "msi" | "dll" | "scr" | "com" | "jar" | "apk" | "appx" | "msix" | "lnk"
            | "sys" | "cpl" | "hta" => Kind::Program,
            "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" | "wma" | "mid" => Kind::Audio,
            "bin" | "dat" | "db" | "sqlite" | "sav" | "dem" | "replay" => Kind::Data,
            _ => Kind::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Image => "Picture",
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
            Kind::Image => egui::Color32::from_rgb(0xA8, 0x85, 0xF0),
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
        matches!(
            extension(name).as_str(),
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
                | "pif"
                | "vbe"
                | "jse"
                | "wsf"
                | "msc"
                | "chm"
                | "url"
        )
    }
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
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
    let fill = mix(p.card_hi, color, 0.16);
    ui.painter().rect_filled(rect, round, fill);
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
        theme::readable(color, p.text, &[fill]),
    );
    if rect.height() > 44.0 {
        ui.painter().text(
            rect.center() + vec2(0.0, size * 0.75),
            Align2::CENTER_CENTER,
            kind.label(),
            FontId::proportional(11.0),
            theme::readable(p.text_2, p.text, &[fill]),
        );
    }
}

/// A folder's tile.
pub fn folder_tile(ui: &egui::Ui, rect: Rect) {
    let p = pal_ui(ui);
    let round = Rounding::same(8.0);
    ui.painter()
        .rect_filled(rect, round, mix(p.card_hi, p.accent, 0.16));
    ui.painter().rect_stroke(
        rect,
        round,
        Stroke::new(1.0_f32, mix(p.card, p.accent, 0.40)),
    );
    if theme::has_icons(ui.ctx()) {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            theme::icon::FOLDER,
            FontId::new((rect.height() * 0.42).min(30.0), theme::icons()),
            p.accent,
        );
    }
}

/// A picture, scaled down, as plain pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
    /// The size of the picture before it was scaled down.
    pub full: (u32, u32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// Label and value pairs.
    Rows(Vec<(&'static str, String)>),
    Picture(Picture),
    /// Fixed-width lines, such as the start of a text file.
    Lines {
        lines: Vec<String>,
        more: bool,
    },
    /// The words of a document.
    Prose {
        lines: Vec<String>,
        more: bool,
    },
    /// What is inside an archive.
    Names {
        names: Vec<String>,
        summary: String,
    },
    Table {
        rows: Vec<Vec<String>>,
        more: bool,
    },
    /// Something worth knowing before opening the file.
    Warn(String),
    Note(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Peek {
    Blocks(Vec<Block>),
    /// Nothing to show, and why.
    Nothing(&'static str),
}

/// Where a file's bytes come from.
pub trait Fetch {
    fn size(&self) -> u64;
    /// Up to `len` bytes from `from`, fewer near the end.
    fn get(&self, from: u64, len: u64) -> Option<Vec<u8>>;
}

struct Remote<'a> {
    client: &'a Client,
    path: &'a str,
    size: u64,
}

impl Fetch for Remote<'_> {
    fn size(&self) -> u64 {
        self.size
    }

    fn get(&self, from: u64, len: u64) -> Option<Vec<u8>> {
        if len == 0 || from >= self.size {
            return Some(Vec::new());
        }
        let to = from.saturating_add(len).min(self.size) - 1;
        let res = self.client.part(self.path, from, Some(to)).ok()?;
        let mut out = Vec::new();
        res.into_reader()
            .take(to - from + 1)
            .read_to_end(&mut out)
            .ok()?;
        Some(out)
    }
}

/// Fetches what can be shown for this file. Runs in the background.
pub fn read(client: &Client, path: &str, size: u64) -> Peek {
    let name = path.rsplit('/').next().unwrap_or("");
    look(&Remote { client, path, size }, name)
}

const SORRY: &str = "The preview could not be loaded.";

pub fn look(f: &dyn Fetch, name: &str) -> Peek {
    let size = f.size();
    if size == 0 {
        return Peek::Nothing("This file is empty.");
    }
    let ext = extension(name);
    if ext == "lnk" {
        return Peek::Nothing("Shortcuts are not shown. Only open ones you trust.");
    }
    let Some(head) = f.get(0, HEAD.min(size)) else {
        return Peek::Nothing(SORRY);
    };
    let kind = sniff(&head);
    let mut blocks = Vec::new();
    if let Some(warning) = mismatch(&ext, kind) {
        blocks.push(Block::Warn(warning));
    }
    let body = match kind {
        Some(Sniff::Png | Sniff::Jpeg | Sniff::Gif | Sniff::Webp | Sniff::Bmp | Sniff::Ico) => {
            image(f, &head)
        }
        Some(Sniff::Zip) => zip_peek(f),
        Some(Sniff::Tar) => tar_peek(f),
        Some(Sniff::Gzip) => gzip_peek(f, &head),
        Some(Sniff::Pdf) => pdf_peek(f),
        Some(Sniff::Wav) => wav_peek(f, &head),
        Some(Sniff::Mp3) => mp3_peek(f, &head),
        Some(Sniff::Flac) => flac_peek(f),
        Some(Sniff::Exe) => pe_peek(&head),
        Some(Sniff::Elf) => elf_peek(&head),
        Some(Sniff::Sqlite) => sqlite_peek(&head),
        Some(other) => Ok(vec![Block::Rows(vec![("Type", other.label().into())])]),
        None => text_peek(f, &ext).or_else(|_| Ok(hex_peek(&head))),
    };
    match body {
        Ok(more) if !more.is_empty() => {
            blocks.extend(more);
            Peek::Blocks(blocks)
        }
        Ok(_) | Err(_) if blocks.is_empty() => Peek::Nothing(SORRY),
        Ok(_) => Peek::Blocks(blocks),
        Err(why) => {
            blocks.push(Block::Note(why.into()));
            Peek::Blocks(blocks)
        }
    }
}

type Seen = Result<Vec<Block>, &'static str>;

// ---------------------------------------------------------------- kinds

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniff {
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Ico,
    Pdf,
    Zip,
    Rar,
    SevenZip,
    Gzip,
    Bzip2,
    Xz,
    Zstd,
    Tar,
    Exe,
    Elf,
    Sqlite,
    Wav,
    Mp3,
    Flac,
    Ogg,
    Mp4,
    Matroska,
    Ole,
    Font,
    Rtf,
}

impl Sniff {
    pub fn label(self) -> &'static str {
        match self {
            Sniff::Png => "a PNG picture",
            Sniff::Jpeg => "a JPEG picture",
            Sniff::Gif => "a GIF picture",
            Sniff::Webp => "a WebP picture",
            Sniff::Bmp => "a bitmap picture",
            Sniff::Ico => "an icon",
            Sniff::Pdf => "a PDF document",
            Sniff::Zip => "a zip archive",
            Sniff::Rar => "a RAR archive",
            Sniff::SevenZip => "a 7-Zip archive",
            Sniff::Gzip => "a gzip archive",
            Sniff::Bzip2 => "a bzip2 archive",
            Sniff::Xz => "an xz archive",
            Sniff::Zstd => "a zstd archive",
            Sniff::Tar => "a tar archive",
            Sniff::Exe => "a Windows program",
            Sniff::Elf => "a Linux program",
            Sniff::Sqlite => "a SQLite database",
            Sniff::Wav => "WAV audio",
            Sniff::Mp3 => "MP3 audio",
            Sniff::Flac => "FLAC audio",
            Sniff::Ogg => "Ogg audio",
            Sniff::Mp4 => "an MP4 media file",
            Sniff::Matroska => "a Matroska media file",
            Sniff::Ole => "an old Office or installer file",
            Sniff::Font => "a font",
            Sniff::Rtf => "a rich text document",
        }
    }
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// What the first bytes say a file is.
pub fn sniff(h: &[u8]) -> Option<Sniff> {
    let starts = |m: &[u8]| h.starts_with(m);
    let at = |i: usize, m: &[u8]| h.get(i..i + m.len()) == Some(m);
    Some(if starts(b"\x89PNG\r\n\x1a\n") {
        Sniff::Png
    } else if starts(&[0xFF, 0xD8, 0xFF]) {
        Sniff::Jpeg
    } else if starts(b"GIF87a") || starts(b"GIF89a") {
        Sniff::Gif
    } else if starts(b"RIFF") && at(8, b"WEBP") {
        Sniff::Webp
    } else if starts(b"RIFF") && at(8, b"WAVE") {
        Sniff::Wav
    } else if starts(b"BM")
        && le32(h, 14).is_some_and(|n| matches!(n, 12 | 40 | 52 | 56 | 64 | 108 | 124))
    {
        Sniff::Bmp
    } else if starts(&[0, 0, 1, 0]) && le16(h, 4).is_some_and(|n| (1..=64).contains(&n)) {
        Sniff::Ico
    } else if starts(b"%PDF-") {
        Sniff::Pdf
    } else if starts(b"PK\x03\x04") || starts(b"PK\x05\x06") {
        Sniff::Zip
    } else if starts(b"Rar!\x1a\x07") {
        Sniff::Rar
    } else if starts(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        Sniff::SevenZip
    } else if starts(&[0x1F, 0x8B]) {
        Sniff::Gzip
    } else if starts(b"BZh") && h.get(3).is_some_and(|c| (b'1'..=b'9').contains(c)) {
        Sniff::Bzip2
    } else if starts(&[0xFD, b'7', b'z', b'X', b'Z', 0]) {
        Sniff::Xz
    } else if starts(&[0x28, 0xB5, 0x2F, 0xFD]) {
        Sniff::Zstd
    } else if at(257, b"ustar") {
        Sniff::Tar
    } else if starts(b"MZ") && le32(h, 0x3c).is_some_and(|pe| at(pe as usize, b"PE\0\0")) {
        Sniff::Exe
    } else if starts(b"\x7fELF") {
        Sniff::Elf
    } else if starts(b"SQLite format 3\0") {
        Sniff::Sqlite
    } else if starts(b"ID3") || mp3_run(h) {
        Sniff::Mp3
    } else if starts(b"fLaC") {
        Sniff::Flac
    } else if starts(b"OggS") {
        Sniff::Ogg
    } else if at(4, b"ftyp") {
        Sniff::Mp4
    } else if starts(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Sniff::Matroska
    } else if starts(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        Sniff::Ole
    } else if starts(b"wOFF") || starts(b"wOF2") || starts(&[0, 1, 0, 0, 0]) || starts(b"OTTO") {
        Sniff::Font
    } else if starts(b"{\\rtf") {
        Sniff::Rtf
    } else {
        return None;
    })
}

/// What a name's ending promises, as the kinds of bytes it may hold. An empty
/// list means plain text.
fn promises(ext: &str) -> Option<&'static [Sniff]> {
    Some(match ext {
        "png" => &[Sniff::Png],
        "jpg" | "jpeg" => &[Sniff::Jpeg],
        "gif" => &[Sniff::Gif],
        "webp" => &[Sniff::Webp],
        "bmp" => &[Sniff::Bmp],
        "ico" => &[Sniff::Ico],
        "pdf" => &[Sniff::Pdf],
        "zip" | "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "jar" | "apk" | "appx"
        | "msix" | "epub" => &[Sniff::Zip],
        "rar" => &[Sniff::Rar],
        "7z" => &[Sniff::SevenZip],
        "gz" | "tgz" => &[Sniff::Gzip],
        "bz2" => &[Sniff::Bzip2],
        "xz" => &[Sniff::Xz],
        "zst" => &[Sniff::Zstd],
        "tar" => &[Sniff::Tar],
        "exe" | "dll" | "scr" | "sys" | "cpl" => &[Sniff::Exe],
        "doc" => &[Sniff::Ole, Sniff::Rtf],
        "xls" | "ppt" | "msi" => &[Sniff::Ole],
        "rtf" => &[Sniff::Rtf],
        "wav" => &[Sniff::Wav],
        "mp3" => &[Sniff::Mp3],
        "flac" => &[Sniff::Flac],
        "ogg" | "opus" => &[Sniff::Ogg],
        "m4a" | "mp4" | "mov" => &[Sniff::Mp4],
        "txt" | "md" | "log" | "ini" | "cfg" | "conf" | "toml" | "yaml" | "yml" | "json"
        | "xml" | "csv" | "tsv" | "srt" | "bat" | "cmd" | "ps1" | "sh" | "py" | "js" | "html"
        | "css" | "rs" | "lua" | "svg" | "reg" | "vbs" | "url" => &[],
        _ => return None,
    })
}

/// A warning when the bytes are not what the name says.
fn mismatch(ext: &str, found: Option<Sniff>) -> Option<String> {
    let found = found?;
    let expected = promises(ext)?;
    if expected.contains(&found) {
        return None;
    }
    Some(if expected.is_empty() {
        format!(
            "The name says .{ext}, but the content is {}, not text.",
            found.label()
        )
    } else {
        format!(
            "The name says .{ext}, but the content is {}.",
            found.label()
        )
    })
}

// --------------------------------------------------------------- helpers

fn date(unix: i64) -> Option<String> {
    let d = time::OffsetDateTime::from_unix_timestamp(unix).ok()?;
    Some(format!(
        "{:04}-{:02}-{:02}",
        d.year(),
        u8::from(d.month()),
        d.day()
    ))
}

fn clock(secs: f64) -> String {
    let s = secs.round().max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn shown(s: &str, max: usize) -> String {
    safe::clean_text(s, max)
}

fn row(rows: &mut Vec<(&'static str, String)>, label: &'static str, value: &str) {
    let value = shown(value, 160);
    if !value.is_empty() {
        rows.push((label, value));
    }
}

fn rows_block(rows: Vec<(&'static str, String)>) -> Vec<Block> {
    if rows.is_empty() {
        Vec::new()
    } else {
        vec![Block::Rows(rows)]
    }
}

fn utf16(bytes: &[u8], big: bool) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| {
            if big {
                u16::from_be_bytes([c[0], c[1]])
            } else {
                u16::from_le_bytes([c[0], c[1]])
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

// -------------------------------------------------------------- pictures

fn picture_of(bytes: &[u8]) -> Option<Picture> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let full = (img.width(), img.height());
    let img = if full.0.max(full.1) > PICTURE_SIDE {
        img.thumbnail(PICTURE_SIDE, PICTURE_SIDE)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Some(Picture {
        w: rgba.width() as usize,
        h: rgba.height() as usize,
        rgba: rgba.into_raw(),
        full,
    })
}

fn dimensions(head: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(Cursor::new(head))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

fn image(f: &dyn Fetch, head: &[u8]) -> Seen {
    let size = f.size();
    let mut rows = Vec::new();
    let sized = dimensions(head);
    if size > IMAGE_MAX {
        if let Some((w, h)) = sized {
            row(&mut rows, "Size", &format!("{w} x {h} pixels"));
        }
        let mut blocks = rows_block(rows);
        blocks.push(Block::Note(
            "Too big to show here. Download it to open it.".into(),
        ));
        return Ok(blocks);
    }
    let all = f.get(0, size).ok_or(SORRY)?;
    let Some(pic) = picture_of(&all) else {
        let mut blocks = rows_block(rows);
        blocks.push(Block::Note("This picture could not be read.".into()));
        return Ok(blocks);
    };
    row(
        &mut rows,
        "Size",
        &format!("{} x {} pixels", pic.full.0, pic.full.1),
    );
    let mut blocks = vec![Block::Picture(pic)];
    blocks.extend(rows_block(rows));
    Ok(blocks)
}

// ----------------------------------------------------------------- text

/// The text of the bytes, when they read as text. A read that stops inside a
/// character is fine.
pub fn decode_text(bytes: &[u8]) -> Option<(String, &'static str)> {
    if bytes.is_empty() {
        return None;
    }
    let (text, how) = if bytes.starts_with(&[0xFF, 0xFE]) {
        (utf16(&bytes[2..], false), "UTF-16")
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        (utf16(&bytes[2..], true), "UTF-16")
    } else {
        if bytes.contains(&0) {
            return None;
        }
        let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        match std::str::from_utf8(body) {
            Ok(t) => (t.to_string(), "UTF-8"),
            Err(e) if e.error_len().is_none() => (
                String::from_utf8_lossy(&body[..e.valid_up_to()]).into_owned(),
                "UTF-8",
            ),
            Err(_) => return None,
        }
    };
    let odd = text
        .chars()
        .filter(|c| c.is_control() && !matches!(*c, '\n' | '\r' | '\t' | '\u{feff}'))
        .count();
    if odd * 50 > text.chars().count().max(1) {
        return None;
    }
    Some((text, how))
}

/// The first lines of a text, tidied for the screen.
pub fn first_lines(text: &str, cut: bool) -> Option<(Vec<String>, bool)> {
    let mut lines: Vec<String> = text
        .lines()
        .map(|l| {
            // The text is tidied and trimmed, so the indent is put back.
            let l = l.replace('\t', "    ");
            let indent = l.chars().take_while(|c| *c == ' ').count().min(40);
            format!("{}{}", " ".repeat(indent), safe::clean_text(&l, LINE_CHARS))
        })
        .collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let more = cut || lines.len() > TEXT_LINES;
    lines.truncate(TEXT_LINES);
    (!lines.is_empty()).then_some((lines, more))
}

fn split_row(line: &str, delim: char) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c == delim && !quoted => cells.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    cells.push(cell);
    cells
}

fn table_of(text: &str, delim: char, cut: bool) -> Option<Block> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    for line in lines.by_ref().take(TABLE_ROWS) {
        rows.push(
            split_row(line, delim)
                .into_iter()
                .take(TABLE_COLS)
                .map(|c| shown(c.trim(), 26))
                .collect(),
        );
    }
    let wide = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.len() < 2 || wide < 2 {
        return None;
    }
    let more = cut || lines.next().is_some();
    Some(Block::Table { rows, more })
}

fn text_peek(f: &dyn Fetch, ext: &str) -> Seen {
    let size = f.size();
    let n = TEXT_BYTES.min(size);
    let bytes = f.get(0, n).ok_or(SORRY)?;
    let (text, how) = decode_text(&bytes).ok_or("This does not look like plain text.")?;
    let cut = size > n;
    let mut blocks = Vec::new();
    let mut rows = Vec::new();
    row(&mut rows, "Encoding", how);
    if !cut {
        row(&mut rows, "Lines", &text.lines().count().to_string());
    }
    blocks.extend(rows_block(rows));
    let delim = match ext {
        "csv" => Some(
            if text
                .lines()
                .next()
                .is_some_and(|l| l.contains(';') && !l.contains(','))
            {
                ';'
            } else {
                ','
            },
        ),
        "tsv" => Some('\t'),
        _ => None,
    };
    if let Some(table) = delim.and_then(|d| table_of(&text, d, cut)) {
        blocks.push(table);
        return Ok(blocks);
    }
    if ext == "json" && !cut {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Ok(pretty) = serde_json::to_string_pretty(&v) {
                if let Some((lines, more)) = first_lines(&pretty, false) {
                    blocks.push(Block::Lines { lines, more });
                    return Ok(blocks);
                }
            }
        }
    }
    let (lines, more) = first_lines(&text, cut).ok_or("This file has no text in it.")?;
    blocks.push(Block::Lines { lines, more });
    Ok(blocks)
}

/// The first bytes as a dump, for anything else.
fn hex_peek(head: &[u8]) -> Vec<Block> {
    let mut lines = Vec::new();
    for (i, chunk) in head.chunks(16).take(HEX_BYTES / 16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
        let text: String = chunk
            .iter()
            .map(|&b| {
                if (0x20..0x7f).contains(&b) {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        lines.push(format!("{:04x}  {:<47}  {text}", i * 16, hex.join(" ")));
    }
    vec![
        Block::Rows(vec![("Type", "Unknown kind of data".into())]),
        Block::Lines { lines, more: true },
    ]
}

// ------------------------------------------------------------------ zip

#[derive(Debug, Clone, PartialEq)]
pub struct ZipEntry {
    pub name: String,
    pub method: u16,
    pub csize: u64,
    pub size: u64,
    pub offset: u64,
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

/// The entries in a zip's directory, and whether all of them were read.
pub fn entries_in(dir: &[u8], entries: usize) -> (Vec<ZipEntry>, bool) {
    let mut out = Vec::new();
    let mut at = 0usize;
    while out.len() < entries.min(ZIP_SCAN) {
        let Some(head) = dir.get(at..at + 46) else {
            break;
        };
        if head[..4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let u16at = |i: usize| u16::from_le_bytes([head[i], head[i + 1]]) as usize;
        let u32at = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
        let (name_len, extra, comment) = (u16at(28), u16at(30), u16at(32));
        let Some(raw) = dir.get(at + 46..at + 46 + name_len) else {
            break;
        };
        out.push(ZipEntry {
            name: String::from_utf8_lossy(raw).replace('\\', "/"),
            method: u16at(10) as u16,
            csize: u64::from(u32at(20)),
            size: u64::from(u32at(24)),
            offset: u64::from(u32at(42)),
        });
        at += 46 + name_len + extra + comment;
    }
    let complete = out.len() == entries;
    (out, complete)
}

fn zip_entries(f: &dyn Fetch) -> Result<(Vec<ZipEntry>, usize, bool), &'static str> {
    let size = f.size();
    let tail_len = ZIP_TAIL.min(size);
    let tail_at = size - tail_len;
    let tail = f
        .get(tail_at, tail_len)
        .ok_or("This zip could not be read.")?;
    let (count, dir_size, dir_at) = end_of_directory(&tail).ok_or("This zip could not be read.")?;
    if dir_size > ZIP_DIRECTORY_MAX || dir_at.saturating_add(dir_size) > size {
        return Err("This zip is too large to list.");
    }
    let dir = if dir_at >= tail_at {
        tail[(dir_at - tail_at) as usize..].to_vec()
    } else {
        f.get(dir_at, dir_size)
            .ok_or("This zip could not be read.")?
    };
    let (entries, complete) = entries_in(&dir, count);
    if entries.is_empty() {
        return Err("This zip is empty.");
    }
    Ok((entries, count, complete))
}

/// The names in a zip's directory, as a list.
pub fn names_block(entries: &[ZipEntry], total: usize, complete: bool) -> Block {
    let names = entries
        .iter()
        .take(ZIP_NAMES)
        .map(|e| shown(&e.name, 90))
        .collect();
    let mut summary = if total == 1 {
        "1 item inside".to_string()
    } else {
        format!("{total} items inside")
    };
    if complete {
        let unpacked: u64 = entries.iter().map(|e| e.size).sum();
        summary += &format!(", {} unpacked", safe::size_text(unpacked));
    }
    Block::Names { names, summary }
}

/// One file out of a zip, unpacked, never more than `max` bytes of it.
fn unpack(f: &dyn Fetch, e: &ZipEntry, max: u64) -> Option<Vec<u8>> {
    if e.csize > PART_MAX {
        return None;
    }
    let local = f.get(e.offset, 30)?;
    if local.len() < 30 || local[..4] != [0x50, 0x4b, 0x03, 0x04] {
        return None;
    }
    let skip = 30 + u64::from(le16(&local, 26)?) + u64::from(le16(&local, 28)?);
    let data = f.get(e.offset + skip, e.csize)?;
    match e.method {
        0 => Some(data.into_iter().take(max as usize).collect()),
        8 => {
            let mut out = Vec::new();
            let _ = flate2::read::DeflateDecoder::new(&data[..])
                .take(max)
                .read_to_end(&mut out);
            (!out.is_empty()).then_some(out)
        }
        _ => None,
    }
}

fn find<'a>(entries: &'a [ZipEntry], name: &str) -> Option<&'a ZipEntry> {
    entries.iter().find(|e| e.name == name)
}

fn text_of(f: &dyn Fetch, entries: &[ZipEntry], name: &str, max: u64) -> Option<String> {
    let bytes = unpack(f, find(entries, name)?, max)?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|&e| e <= 8) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let code = &rest[1..end];
        let ch = match code {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => code
                .strip_prefix('#')
                .and_then(|n| {
                    n.strip_prefix(['x', 'X'])
                        .map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok())
                })
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => out.push(c),
            None => out.push_str(&rest[..=end]),
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The text inside the first `<tag ...>...</tag>`.
fn xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let mut from = 0;
    while let Some(i) = xml[from..].find(&open) {
        let start = from + i + open.len();
        match xml.as_bytes().get(start) {
            Some(b'>') | Some(b' ') | Some(b'/') | Some(b'\t') | Some(b'\n') => {
                let gt = xml[start..].find('>')? + start;
                if xml.as_bytes()[gt - 1] == b'/' {
                    return None;
                }
                let end = xml[gt..].find(&format!("</{tag}>"))? + gt;
                return Some(unescape(&xml[gt + 1..end]));
            }
            _ => from = start,
        }
    }
    None
}

/// The value of an attribute on the first `<tag ...>`.
fn xml_attr(xml: &str, tag: &str, attr: &str) -> Option<String> {
    let open = format!("<{tag} ");
    let i = xml.find(&open)?;
    let end = xml[i..].find('>')? + i;
    let inside = &xml[i..end];
    let key = format!("{attr}=\"");
    let v = inside.find(&key)? + key.len();
    let close = inside[v..].find('"')? + v;
    Some(unescape(&inside[v..close]))
}

/// The paragraphs of a word-processing document.
fn paragraphs(xml: &str, text_tag: &str, para_tag: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        let after = &rest[i + 1..];
        let Some(end) = after.find('>') else { break };
        let tag = &after[..end];
        rest = &after[end + 1..];
        let closing = tag.starts_with('/');
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        if closing && name == para_tag {
            let line = shown(cur.trim(), LINE_CHARS * 2);
            if !line.is_empty() {
                lines.push(line);
                if lines.len() > TEXT_LINES {
                    break;
                }
            }
            cur.clear();
        } else if !closing && name == text_tag && !tag.ends_with('/') {
            let Some(close) = rest.find('<') else { break };
            cur.push_str(&unescape(&rest[..close]));
            rest = &rest[close..];
        } else if !closing && matches!(name, "w:tab" | "w:br") {
            cur.push(' ');
        }
    }
    lines
}

fn short_date(stamp: &str) -> String {
    stamp.chars().take(10).collect()
}

fn zip_peek(f: &dyn Fetch) -> Seen {
    let (entries, total, complete) = zip_entries(f)?;
    let mut rows = Vec::new();
    let mut blocks = Vec::new();
    let names = |prefix: &str, suffix: &str| {
        entries
            .iter()
            .filter(|e| e.name.starts_with(prefix) && e.name.ends_with(suffix))
            .count()
    };
    if find(&entries, "word/document.xml").is_some() {
        row(&mut rows, "Type", "Word document");
        office_facts(f, &entries, &mut rows);
        if let Some(xml) = text_of(f, &entries, "word/document.xml", INFLATED_MAX) {
            let lines = paragraphs(&xml, "w:t", "w:p");
            if !lines.is_empty() {
                let more = lines.len() > TEXT_LINES;
                blocks.push(Block::Prose {
                    lines: lines.into_iter().take(TEXT_LINES).collect(),
                    more,
                });
            }
        }
    } else if find(&entries, "xl/workbook.xml").is_some() {
        row(&mut rows, "Type", "Excel workbook");
        office_facts(f, &entries, &mut rows);
        if let Some(xml) = text_of(f, &entries, "xl/workbook.xml", 256 * 1024) {
            let mut sheets = Vec::new();
            let mut rest = xml.as_str();
            while let Some(i) = rest.find("<sheet ") {
                rest = &rest[i..];
                if let Some(n) = xml_attr(rest, "sheet", "name") {
                    sheets.push(shown(&n, 30));
                }
                rest = &rest[7..];
            }
            row(&mut rows, "Sheets", &sheets.join(", "));
        }
    } else if find(&entries, "ppt/presentation.xml").is_some() {
        row(&mut rows, "Type", "PowerPoint presentation");
        office_facts(f, &entries, &mut rows);
        let slides = names("ppt/slides/slide", ".xml");
        if slides > 0 {
            row(&mut rows, "Slides", &slides.to_string());
        }
    } else if let Some(mime) = text_of(f, &entries, "mimetype", 128)
        .filter(|m| m.starts_with("application/vnd.oasis.opendocument"))
    {
        let what = match mime.rsplit('.').next().unwrap_or("") {
            "text" => "OpenDocument text",
            "spreadsheet" => "OpenDocument spreadsheet",
            "presentation" => "OpenDocument presentation",
            _ => "OpenDocument file",
        };
        row(&mut rows, "Type", what);
        if let Some(meta) = text_of(f, &entries, "meta.xml", 64 * 1024) {
            row(
                &mut rows,
                "Title",
                &xml_tag(&meta, "dc:title").unwrap_or_default(),
            );
            let author = xml_tag(&meta, "meta:initial-creator")
                .or_else(|| xml_tag(&meta, "dc:creator"))
                .unwrap_or_default();
            row(&mut rows, "Author", &author);
            row(
                &mut rows,
                "Created",
                &short_date(&xml_tag(&meta, "meta:creation-date").unwrap_or_default()),
            );
            row(
                &mut rows,
                "Pages",
                &xml_attr(&meta, "meta:document-statistic", "meta:page-count").unwrap_or_default(),
            );
        }
    } else if find(&entries, "AndroidManifest.xml").is_some() {
        row(&mut rows, "Type", "Android app");
    } else if find(&entries, "AppxManifest.xml").is_some() {
        row(&mut rows, "Type", "Windows app package");
    } else if let Some(mf) = text_of(f, &entries, "META-INF/MANIFEST.MF", 32 * 1024) {
        row(&mut rows, "Type", "Java archive");
        for (key, label) in [
            ("Main-Class", "Starts with"),
            ("Implementation-Title", "Name"),
            ("Bundle-Name", "Name"),
            ("Implementation-Version", "Version"),
            ("Created-By", "Made with"),
        ] {
            if let Some(v) = mf.lines().find_map(|l| l.strip_prefix(&format!("{key}: "))) {
                row(&mut rows, label, v.trim());
            }
        }
    }
    let office = blocks_is_document(&rows);
    let mut out = rows_block(rows);
    out.extend(blocks);
    if !office {
        out.push(names_block(&entries, total, complete));
    }
    Ok(out)
}

/// Office files are described by their facts; other zips by their names.
fn blocks_is_document(rows: &[(&'static str, String)]) -> bool {
    rows.iter().any(|(k, v)| {
        *k == "Type"
            && matches!(
                v.as_str(),
                "Word document" | "Excel workbook" | "PowerPoint presentation"
            )
    })
}

fn office_facts(f: &dyn Fetch, entries: &[ZipEntry], rows: &mut Vec<(&'static str, String)>) {
    if let Some(core) = text_of(f, entries, "docProps/core.xml", 64 * 1024) {
        row(
            rows,
            "Title",
            &xml_tag(&core, "dc:title").unwrap_or_default(),
        );
        row(
            rows,
            "Author",
            &xml_tag(&core, "dc:creator").unwrap_or_default(),
        );
        row(
            rows,
            "Last edited by",
            &xml_tag(&core, "cp:lastModifiedBy").unwrap_or_default(),
        );
        row(
            rows,
            "Created",
            &short_date(&xml_tag(&core, "dcterms:created").unwrap_or_default()),
        );
        row(
            rows,
            "Changed",
            &short_date(&xml_tag(&core, "dcterms:modified").unwrap_or_default()),
        );
    }
    if let Some(app) = text_of(f, entries, "docProps/app.xml", 64 * 1024) {
        row(rows, "Pages", &xml_tag(&app, "Pages").unwrap_or_default());
        row(rows, "Words", &xml_tag(&app, "Words").unwrap_or_default());
        row(
            rows,
            "Made with",
            &xml_tag(&app, "Application").unwrap_or_default(),
        );
    }
}

// ------------------------------------------------------------------ tar

fn octal(field: &[u8]) -> Option<u64> {
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        // Very large files use a binary number instead.
        return field[1..]
            .iter()
            .take(7)
            .try_fold(0u64, |n, &b| Some(n << 8 | u64::from(b)));
    }
    let text: String = field
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| b as char)
        .collect();
    let text = text.trim();
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(text, 8).ok()
}

/// The first names in a tar, with how many items and bytes were counted and
/// whether the whole archive was seen.
pub fn tar_names(bytes: &[u8]) -> (Vec<String>, usize, u64, bool) {
    let mut names = Vec::new();
    let (mut count, mut unpacked) = (0usize, 0u64);
    let mut at = 0usize;
    let mut long: Option<String> = None;
    let mut complete = false;
    while let Some(h) = bytes.get(at..at + 512) {
        if h.iter().all(|&b| b == 0) {
            complete = true;
            break;
        }
        let Some(size) = octal(&h[124..136]) else {
            break;
        };
        let flag = h[156];
        let cstr = |s: &[u8]| -> String {
            String::from_utf8_lossy(&s[..s.iter().position(|&b| b == 0).unwrap_or(s.len())])
                .into_owned()
        };
        let data_at = at + 512;
        let padded = size.div_ceil(512) * 512;
        let Some(next) = (data_at as u64).checked_add(padded) else {
            break;
        };
        match flag {
            b'L' => {
                long = bytes
                    .get(data_at..data_at + (size as usize).min(1024))
                    .map(cstr);
            }
            b'x' | b'g' => {}
            _ => {
                let mut name = long.take().unwrap_or_else(|| {
                    let base = cstr(&h[..100]);
                    if &h[257..262] == b"ustar" && h[345] != 0 {
                        format!("{}/{base}", cstr(&h[345..500]))
                    } else {
                        base
                    }
                });
                if flag == b'5' && !name.ends_with('/') {
                    name.push('/');
                }
                if names.len() < ZIP_NAMES {
                    names.push(shown(&name, 90));
                }
                count += 1;
                unpacked += size;
            }
        }
        if next as usize > bytes.len() {
            break;
        }
        at = next as usize;
    }
    (names, count, unpacked, complete)
}

fn tar_block(bytes: &[u8], whole_file: bool) -> Option<Block> {
    let (names, count, unpacked, complete) = tar_names(bytes);
    if names.is_empty() {
        return None;
    }
    let whole = complete && whole_file;
    let mut summary = if whole {
        if count == 1 {
            "1 item inside".to_string()
        } else {
            format!("{count} items inside")
        }
    } else {
        "The first items only".to_string()
    };
    if whole {
        summary += &format!(", {} unpacked", safe::size_text(unpacked));
    }
    Some(Block::Names { names, summary })
}

fn tar_peek(f: &dyn Fetch) -> Seen {
    let n = TAR_SCAN.min(f.size());
    let bytes = f.get(0, n).ok_or(SORRY)?;
    let mut out = vec![Block::Rows(vec![("Type", "Tar archive".into())])];
    out.extend(tar_block(&bytes, n == f.size()));
    Ok(out)
}

fn gzip_peek(f: &dyn Fetch, head: &[u8]) -> Seen {
    let mut rows = vec![("Type", "Gzip compressed".to_string())];
    let flags = head.get(3).copied().unwrap_or(0);
    if let Some(mtime) = le32(head, 4).filter(|&t| t > 0) {
        if let Some(d) = date(i64::from(mtime)) {
            row(&mut rows, "Packed on", &d);
        }
    }
    let mut at = 10usize;
    if flags & 4 != 0 {
        at += 2 + le16(head, at).unwrap_or(0) as usize;
    }
    if flags & 8 != 0 {
        if let Some(raw) = head.get(at..) {
            let end = raw.iter().position(|&b| b == 0).unwrap_or(0);
            row(
                &mut rows,
                "Original name",
                &String::from_utf8_lossy(&raw[..end]),
            );
        }
    }
    let size = f.size();
    if size > 18 {
        if let Some(t) = f.get(size - 4, 4).and_then(|t| le32(&t, 0)) {
            row(&mut rows, "Unpacked", &safe::size_text(u64::from(t)));
        }
    }
    let mut out = vec![Block::Rows(rows)];
    let n = TAR_SCAN.min(size);
    if let Some(packed) = f.get(0, n) {
        let mut inflated = Vec::new();
        let _ = flate2::read::GzDecoder::new(&packed[..])
            .take(INFLATED_MAX)
            .read_to_end(&mut inflated);
        if sniff(&inflated) == Some(Sniff::Tar) {
            out.extend(tar_block(&inflated, false));
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ pdf

fn pdf_string(body: &[u8], key: &[u8], near: &[&[u8]]) -> Option<String> {
    let mut from = 0;
    while let Some(i) = find_bytes(&body[from..], key) {
        let at = from + i;
        from = at + key.len();
        let mut p = from;
        match body.get(p) {
            Some(b' ' | b'\r' | b'\n' | b'\t' | b'(' | b'<') => {}
            _ => continue,
        }
        let around = &body[at.saturating_sub(400)..(at + 400).min(body.len())];
        if !near.iter().any(|n| find_bytes(around, n).is_some()) {
            continue;
        }
        while body.get(p).is_some_and(|b| b.is_ascii_whitespace()) {
            p += 1;
        }
        let raw = match body.get(p) {
            Some(b'(') => literal_string(&body[p + 1..]),
            Some(b'<') if body.get(p + 1) != Some(&b'<') => hex_string(&body[p + 1..]),
            _ => continue,
        };
        let text = if raw.starts_with(&[0xFE, 0xFF]) {
            utf16(&raw[2..], true)
        } else {
            raw.iter().map(|&b| b as char).collect()
        };
        let text = shown(&text, 160);
        if !text.is_empty() {
            return Some(text);
        }
    }
    None
}

fn literal_string(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut depth, mut i) = (1, 0);
    while i < b.len() && out.len() < 400 {
        match b[i] {
            b'\\' => {
                i += 1;
                match b.get(i) {
                    Some(b'n') => out.push(b'\n'),
                    Some(b'r') => out.push(b'\r'),
                    Some(b't') => out.push(b'\t'),
                    Some(d @ b'0'..=b'7') => {
                        let mut v = u32::from(d - b'0');
                        for _ in 0..2 {
                            match b.get(i + 1) {
                                Some(d @ b'0'..=b'7') => {
                                    v = v * 8 + u32::from(d - b'0');
                                    i += 1;
                                }
                                _ => break,
                            }
                        }
                        out.push(v as u8);
                    }
                    Some(&c) => out.push(c),
                    None => break,
                }
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                out.push(b')');
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

fn hex_string(b: &[u8]) -> Vec<u8> {
    let digits: Vec<u8> = b
        .iter()
        .take_while(|&&c| c != b'>')
        .filter(|c| c.is_ascii_hexdigit())
        .take(800)
        .copied()
        .collect();
    digits
        .chunks(2)
        .filter_map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
        .collect()
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Pages named plainly in the file. A file that packs its objects away shows
/// none.
fn pdf_pages(body: &[u8]) -> usize {
    let mut count = 0;
    let mut from = 0;
    while let Some(i) = find_bytes(&body[from..], b"/Type") {
        let mut p = from + i + 5;
        from = p;
        while body.get(p).is_some_and(|b| b.is_ascii_whitespace()) {
            p += 1;
        }
        if body.get(p..p + 5) == Some(b"/Page") && body.get(p + 5) != Some(&b's') {
            count += 1;
        }
    }
    count
}

fn pdf_peek(f: &dyn Fetch) -> Seen {
    let size = f.size();
    let whole = size <= PDF_ALL;
    let body = if whole {
        f.get(0, size).ok_or(SORRY)?
    } else {
        let mut b = f.get(0, PDF_PART).ok_or(SORRY)?;
        b.extend_from_slice(b"\n");
        b.extend(f.get(size - PDF_PART, PDF_PART).ok_or(SORRY)?);
        b
    };
    let mut rows = Vec::new();
    let version: String = body
        .get(5..8)
        .map(|v| v.iter().map(|&b| b as char).collect())
        .unwrap_or_default();
    if version.starts_with(|c: char| c.is_ascii_digit()) {
        row(&mut rows, "Type", &format!("PDF {version}"));
    }
    let info: &[&[u8]] = &[b"/Producer", b"/Creator", b"/Author", b"/CreationDate"];
    row(
        &mut rows,
        "Title",
        &pdf_string(&body, b"/Title", info).unwrap_or_default(),
    );
    row(
        &mut rows,
        "Author",
        &pdf_string(&body, b"/Author", info).unwrap_or_default(),
    );
    row(
        &mut rows,
        "Made with",
        &pdf_string(&body, b"/Creator", info).unwrap_or_default(),
    );
    row(
        &mut rows,
        "Converted by",
        &pdf_string(&body, b"/Producer", info).unwrap_or_default(),
    );
    let pages = if whole { pdf_pages(&body) } else { 0 };
    if pages > 0 {
        row(&mut rows, "Pages", &pages.to_string());
    }
    let mut out = rows_block(rows);
    if find_bytes(&body, b"/Encrypt").is_some() {
        out.push(Block::Warn(
            "This PDF is encrypted. It may ask for a password.".into(),
        ));
    }
    out.push(Block::Note(
        "The pages are not drawn here. Download it to read it.".into(),
    ));
    Ok(out)
}

// ---------------------------------------------------------------- audio

fn wav_peek(f: &dyn Fetch, head: &[u8]) -> Seen {
    let mut rows = vec![("Type", "WAV audio".to_string())];
    let mut at = 12usize;
    let (mut rate, mut channels, mut bits, mut byte_rate, mut code) =
        (0u32, 0u16, 0u16, 0u32, 0u16);
    let mut data = None;
    while let Some(id) = head.get(at..at + 4) {
        let Some(len) = le32(head, at + 4) else { break };
        if id == b"fmt " {
            code = le16(head, at + 8).unwrap_or(0);
            channels = le16(head, at + 10).unwrap_or(0);
            rate = le32(head, at + 12).unwrap_or(0);
            byte_rate = le32(head, at + 16).unwrap_or(0);
            bits = le16(head, at + 22).unwrap_or(0);
        } else if id == b"data" {
            let left = f.size().saturating_sub(at as u64 + 8);
            data = Some(if len == 0 || u64::from(len) > left {
                left
            } else {
                u64::from(len)
            });
            break;
        }
        at += 8 + len as usize + (len as usize & 1);
    }
    let format = match code {
        1 => "PCM",
        3 => "Floating point",
        0xFFFE => "PCM",
        _ => "Compressed",
    };
    let layout = match channels {
        1 => "mono".to_string(),
        2 => "stereo".to_string(),
        n if n > 0 => format!("{n} channels"),
        _ => String::new(),
    };
    let sound = [
        (rate > 0).then(|| format!("{:.1} kHz", f64::from(rate) / 1000.0)),
        Some(layout).filter(|l| !l.is_empty()),
        (bits > 0).then(|| format!("{bits}-bit")),
        Some(format.to_string()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ");
    row(&mut rows, "Sound", &sound);
    if let (Some(d), true) = (data, byte_rate > 0) {
        row(&mut rows, "Length", &clock(d as f64 / f64::from(byte_rate)));
    }
    Ok(rows_block(rows))
}

/// A frame header of an MP3: bitrate in kbit/s, sample rate and samples per
/// frame, whether it is mono, and where the side information ends.
struct Frame {
    kbps: u32,
    rate: u32,
    samples: u32,
    mono: bool,
    mpeg1: bool,
    layer: u8,
    padded: bool,
}

fn mp3_frame(h: &[u8]) -> Option<Frame> {
    if h.len() < 4 || h[0] != 0xFF || h[1] & 0xE0 != 0xE0 {
        return None;
    }
    let version = (h[1] >> 3) & 3;
    let layer = (h[1] >> 1) & 3;
    if version == 1 || layer == 0 {
        return None;
    }
    let (bitrate, sample) = ((h[2] >> 4) as usize, ((h[2] >> 2) & 3) as usize);
    if bitrate == 0 || bitrate == 15 || sample == 3 {
        return None;
    }
    const V1: [[u32; 15]; 3] = [
        [
            0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
        ],
        [
            0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
        ],
        [
            0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ],
    ];
    const V2: [[u32; 15]; 2] = [
        [
            0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
        ],
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    ];
    let mpeg1 = version == 3;
    let kbps = if mpeg1 {
        V1[(3 - layer) as usize][bitrate]
    } else {
        V2[usize::from(layer != 3)][bitrate]
    };
    let rate = [44100, 48000, 32000][sample]
        >> match version {
            3 => 0,
            2 => 1,
            _ => 2,
        };
    let samples = match (layer, mpeg1) {
        (3, _) => 384,
        (2, _) => 1152,
        (_, true) => 1152,
        _ => 576,
    };
    Some(Frame {
        kbps,
        rate,
        samples,
        mono: h[3] >> 6 == 3,
        mpeg1,
        layer,
        padded: h[2] & 2 != 0,
    })
}

impl Frame {
    /// How many bytes this frame takes, so the next one can be found.
    fn len(&self) -> usize {
        let pad = usize::from(self.padded);
        let bits = self.kbps as usize * 1000;
        let rate = self.rate as usize;
        match self.layer {
            3 => (12 * bits / rate + pad) * 4,
            1 if !self.mpeg1 => 72 * bits / rate + pad,
            _ => 144 * bits / rate + pad,
        }
    }
}

/// A frame header with another right after it, which text and other bytes
/// that only happen to start the same way do not have.
fn mp3_run(h: &[u8]) -> bool {
    mp3_frame(h).is_some_and(|f| {
        h.get(f.len()..)
            .is_some_and(|rest| mp3_frame(rest).is_some())
    })
}

fn syncsafe(b: &[u8]) -> usize {
    b.iter()
        .take(4)
        .fold(0usize, |n, &x| n << 7 | (x & 0x7f) as usize)
}

/// A tag's text, whatever way it was written.
fn id3_text(enc: u8, b: &[u8]) -> String {
    let text = match enc {
        1 | 2 => {
            let (body, big) = match b {
                [0xFF, 0xFE, rest @ ..] => (rest, false),
                [0xFE, 0xFF, rest @ ..] => (rest, true),
                _ => (b, enc == 2),
            };
            utf16(body, big)
        }
        3 => String::from_utf8_lossy(b).into_owned(),
        _ => b.iter().map(|&c| c as char).collect(),
    };
    shown(text.trim_end_matches('\0'), 160)
}

/// Where a text ends, for the encoding, and where the next part begins.
fn id3_end(enc: u8, b: &[u8]) -> Option<(usize, usize)> {
    if matches!(enc, 1 | 2) {
        let i = b.as_chunks::<2>().0.iter().position(|c| *c == [0, 0])? * 2;
        Some((i, i + 2))
    } else {
        let i = b.iter().position(|&c| c == 0)?;
        Some((i, i + 1))
    }
}

fn mp3_peek(f: &dyn Fetch, head: &[u8]) -> Seen {
    let size = f.size();
    let mut rows = vec![("Type", "MP3 audio".to_string())];
    let mut cover = None;
    let mut audio_at = 0u64;
    if head.starts_with(b"ID3") && head.len() >= 10 {
        let version = head[3];
        let tag_len = syncsafe(&head[6..10]) as u64;
        audio_at = 10 + tag_len;
        let want = tag_len.min(COVER_MAX as u64 + 64 * 1024);
        let tag = f.get(10, want).ok_or(SORRY)?;
        let mut at = 0usize;
        let id_len = if version == 2 { 3 } else { 4 };
        while let Some(h) = tag.get(at..at + id_len + if version == 2 { 3 } else { 6 }) {
            if h[0] == 0 {
                break;
            }
            let id = String::from_utf8_lossy(&h[..id_len]).into_owned();
            let len = match version {
                2 => (usize::from(h[3]) << 16) | (usize::from(h[4]) << 8) | usize::from(h[5]),
                4 => syncsafe(&h[4..8]),
                _ => be32(h, 4).unwrap_or(0) as usize,
            };
            let start = at + h.len();
            let Some(body) = tag.get(start..start + len) else {
                break;
            };
            at = start + len;
            let (enc, rest) = match body.split_first() {
                Some((e, r)) => (*e, r),
                None => continue,
            };
            match id.as_str() {
                "TIT2" | "TT2" => row(&mut rows, "Title", &id3_text(enc, rest)),
                "TPE1" | "TP1" => row(&mut rows, "Artist", &id3_text(enc, rest)),
                "TALB" | "TAL" => row(&mut rows, "Album", &id3_text(enc, rest)),
                "TDRC" | "TYER" | "TYE" => row(&mut rows, "Year", &id3_text(enc, rest)),
                "TRCK" | "TRK" => row(&mut rows, "Track", &id3_text(enc, rest)),
                "TCON" | "TCO" => row(&mut rows, "Genre", &id3_text(enc, rest)),
                "APIC" | "PIC" if cover.is_none() && rest.len() < COVER_MAX => {
                    let after_mime = if id == "PIC" {
                        rest.get(3..)
                    } else {
                        id3_end(0, rest).and_then(|(_, next)| rest.get(next..))
                    };
                    // One byte for the kind of picture, then its description.
                    let after_kind = after_mime.and_then(|r| r.get(1..));
                    if let Some(r) = after_kind {
                        if let Some((_, next)) = id3_end(enc, r) {
                            cover = r.get(next..).and_then(picture_of);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // The old kind of tag sits at the very end.
    if !rows.iter().any(|(k, _)| *k == "Title") && size > 128 {
        if let Some(t) = f.get(size - 128, 128).filter(|t| t.starts_with(b"TAG")) {
            let field = |a: usize, b: usize| {
                shown(&t[a..b].iter().map(|&c| c as char).collect::<String>(), 30)
            };
            row(&mut rows, "Title", &field(3, 33));
            row(&mut rows, "Artist", &field(33, 63));
            row(&mut rows, "Album", &field(63, 93));
            row(&mut rows, "Year", &field(93, 97));
        }
    }
    if let Some(buf) = f.get(audio_at, 4096) {
        if let Some(i) = (0..buf.len().saturating_sub(4)).find(|&i| mp3_frame(&buf[i..]).is_some())
        {
            let frame = mp3_frame(&buf[i..]).ok_or(SORRY)?;
            let side = match (frame.mpeg1, frame.mono) {
                (true, false) => 32,
                (true, true) | (false, false) => 17,
                (false, true) => 9,
            };
            let xing = buf
                .get(i + 4 + side..i + 4 + side + 12)
                .filter(|x| x.starts_with(b"Xing") || x.starts_with(b"Info"));
            let frames = xing
                .filter(|x| x[7] & 1 != 0)
                .and_then(|x| be32(x, 8))
                .filter(|&n| n > 0);
            let sound = format!(
                "{} kbit/s, {:.1} kHz, {}",
                frame.kbps,
                f64::from(frame.rate) / 1000.0,
                if frame.mono { "mono" } else { "stereo" }
            );
            row(&mut rows, "Sound", &sound);
            if let Some(n) = frames {
                let secs = f64::from(n) * f64::from(frame.samples) / f64::from(frame.rate);
                row(&mut rows, "Length", &clock(secs));
            } else {
                let bytes = size.saturating_sub(audio_at + i as u64);
                let secs = bytes as f64 * 8.0 / (f64::from(frame.kbps) * 1000.0);
                row(&mut rows, "Length", &format!("about {}", clock(secs)));
            }
        }
    }
    let mut out = Vec::new();
    out.extend(cover.map(Block::Picture));
    out.extend(rows_block(rows));
    Ok(out)
}

fn flac_peek(f: &dyn Fetch) -> Seen {
    let mut rows = vec![("Type", "FLAC audio".to_string())];
    let mut cover = None;
    let mut at = 4u64;
    for _ in 0..24 {
        let Some(h) = f.get(at, 4).filter(|h| h.len() == 4) else {
            break;
        };
        let last = h[0] & 0x80 != 0;
        let kind = h[0] & 0x7f;
        let len = (u64::from(h[1]) << 16) | (u64::from(h[2]) << 8) | u64::from(h[3]);
        let body_at = at + 4;
        at = body_at + len;
        let wanted = match kind {
            0 | 4 => len <= 1024 * 1024,
            6 => len <= COVER_MAX as u64,
            _ => false,
        };
        if wanted {
            let Some(b) = f.get(body_at, len) else { break };
            match kind {
                0 if b.len() >= 18 => {
                    let rate =
                        (u32::from(b[10]) << 12) | (u32::from(b[11]) << 4) | u32::from(b[12] >> 4);
                    let channels = ((b[12] >> 1) & 7) + 1;
                    let bits = (((b[12] & 1) << 4) | (b[13] >> 4)) + 1;
                    let total = (u64::from(b[13] & 0xf) << 32)
                        | (u64::from(b[14]) << 24)
                        | (u64::from(b[15]) << 16)
                        | (u64::from(b[16]) << 8)
                        | u64::from(b[17]);
                    row(
                        &mut rows,
                        "Sound",
                        &format!(
                            "{:.1} kHz, {channels} ch, {bits}-bit",
                            f64::from(rate) / 1000.0
                        ),
                    );
                    if rate > 0 && total > 0 {
                        row(&mut rows, "Length", &clock(total as f64 / f64::from(rate)));
                    }
                }
                4 => {
                    let mut p = 0usize;
                    let vendor = le32(&b, p).unwrap_or(0) as usize;
                    p += 4 + vendor;
                    let n = le32(&b, p).unwrap_or(0) as usize;
                    p += 4;
                    for _ in 0..n.min(64) {
                        let Some(l) = le32(&b, p).map(|l| l as usize) else {
                            break;
                        };
                        let Some(text) = b.get(p + 4..p + 4 + l) else {
                            break;
                        };
                        p += 4 + l;
                        let text = String::from_utf8_lossy(text);
                        if let Some((k, v)) = text.split_once('=') {
                            let label = match k.to_ascii_uppercase().as_str() {
                                "TITLE" => "Title",
                                "ARTIST" => "Artist",
                                "ALBUM" => "Album",
                                "DATE" => "Year",
                                "TRACKNUMBER" => "Track",
                                "GENRE" => "Genre",
                                _ => continue,
                            };
                            if !rows.iter().any(|(r, _)| *r == label) {
                                row(&mut rows, label, v);
                            }
                        }
                    }
                }
                6 => {
                    // Kind, type of picture text, description, sizes, then the picture.
                    let mime = be32(&b, 4).unwrap_or(0) as usize;
                    let desc = be32(&b, 8 + mime).unwrap_or(0) as usize;
                    let p = 12 + mime + desc + 16;
                    if let Some(n) = be32(&b, p).map(|n| n as usize) {
                        cover = b.get(p + 4..p + 4 + n).and_then(picture_of);
                    }
                }
                _ => {}
            }
        }
        if last {
            break;
        }
    }
    let mut out = Vec::new();
    out.extend(cover.map(Block::Picture));
    out.extend(rows_block(rows));
    Ok(out)
}

// -------------------------------------------------------------- programs

fn pe_peek(head: &[u8]) -> Seen {
    let sorry = "This program's header could not be read.";
    let pe = le32(head, 0x3c).ok_or(sorry)? as usize;
    let coff = pe + 4;
    let machine = le16(head, coff).ok_or(sorry)?;
    let stamp = le32(head, coff + 4).ok_or(sorry)?;
    let chars = le16(head, coff + 18).ok_or(sorry)?;
    let opt = coff + 20;
    let magic = le16(head, opt).ok_or(sorry)?;
    let subsystem = le16(head, opt + 68).ok_or(sorry)?;
    let (dirs_at, dirs_n) = match magic {
        0x20b => (opt + 112, le32(head, opt + 108).unwrap_or(0)),
        _ => (opt + 96, le32(head, opt + 92).unwrap_or(0)),
    };
    let dir = |i: u32| {
        if i < dirs_n {
            le32(head, dirs_at + 8 * i as usize + 4).unwrap_or(0)
        } else {
            0
        }
    };
    let arch = match machine {
        0x14c => "32-bit",
        0x8664 => "64-bit",
        0xAA64 => "ARM 64-bit",
        0x1c0 | 0x1c4 => "ARM",
        _ => "other processor",
    };
    let what = if subsystem == 1 {
        "Driver"
    } else if chars & 0x2000 != 0 {
        "Library (DLL)"
    } else if subsystem == 3 {
        "Console program"
    } else {
        "Windows program"
    };
    let mut rows = vec![("Type", format!("{what}, {arch}"))];
    if dir(14) > 0 {
        row(&mut rows, "Made with", ".NET");
    }
    let now = time::OffsetDateTime::now_utc().year();
    if let Some(d) = date(i64::from(stamp)).filter(|d| {
        d[..4]
            .parse::<i32>()
            .is_ok_and(|y| (1995..=now + 1).contains(&y))
    }) {
        row(&mut rows, "Built", &d);
    }
    row(
        &mut rows,
        "Signature",
        if dir(4) > 0 {
            "In the file, not checked here"
        } else {
            "None in the file"
        },
    );
    Ok(vec![
        Block::Rows(rows),
        Block::Warn("Only the header was read. Nothing was run. Open programs only if you trust who sent them.".into()),
    ])
}

fn elf_peek(head: &[u8]) -> Seen {
    let bits = if head.get(4) == Some(&2) {
        "64-bit"
    } else {
        "32-bit"
    };
    let kind = match le16(head, 16) {
        Some(2) => "Program",
        Some(3) => "Program or library",
        Some(1) => "Object file",
        _ => "Program",
    };
    Ok(vec![Block::Rows(vec![(
        "Type",
        format!("Linux {}, {bits}", kind.to_lowercase()),
    )])])
}

fn sqlite_peek(head: &[u8]) -> Seen {
    let mut rows = vec![("Type", "SQLite database".to_string())];
    if let Some(p) = head.get(16..18) {
        let page = u32::from(u16::from_be_bytes([p[0], p[1]]));
        row(
            &mut rows,
            "Page size",
            &(if page == 1 { 65536 } else { page }).to_string(),
        );
    }
    Ok(vec![Block::Rows(rows)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct Mem(Vec<u8>);

    impl Fetch for Mem {
        fn size(&self) -> u64 {
            self.0.len() as u64
        }

        fn get(&self, from: u64, len: u64) -> Option<Vec<u8>> {
            let from = (from as usize).min(self.0.len());
            let to = (from + len as usize).min(self.0.len());
            Some(self.0[from..to].to_vec())
        }
    }

    fn deflate(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    /// A zip whose entries are packed when they are not just names.
    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut dir = Vec::new();
        for (name, data) in files {
            let packed = deflate(data);
            let at = out.len() as u32;
            out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            let mut local = [0u8; 26];
            local[4..6].copy_from_slice(&8u16.to_le_bytes());
            local[18..22].copy_from_slice(&(data.len() as u32).to_le_bytes());
            local[22..24].copy_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&local);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&packed);
            dir.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            let mut head = [0u8; 42];
            head[6..8].copy_from_slice(&8u16.to_le_bytes());
            head[16..20].copy_from_slice(&(packed.len() as u32).to_le_bytes());
            head[20..24].copy_from_slice(&(data.len() as u32).to_le_bytes());
            head[24..26].copy_from_slice(&(name.len() as u16).to_le_bytes());
            head[38..42].copy_from_slice(&at.to_le_bytes());
            dir.extend_from_slice(&head);
            dir.extend_from_slice(name.as_bytes());
        }
        let dir_at = out.len() as u32;
        out.extend_from_slice(&dir);
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
        out.extend_from_slice(&dir_at.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    fn blocks(p: Peek) -> Vec<Block> {
        match p {
            Peek::Blocks(b) => b,
            Peek::Nothing(why) => panic!("nothing: {why}"),
        }
    }

    fn rows_of(b: &[Block]) -> Vec<(&'static str, String)> {
        b.iter()
            .filter_map(|b| match b {
                Block::Rows(r) => Some(r.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn value(b: &[Block], key: &str) -> Option<String> {
        rows_of(b)
            .into_iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v)
    }

    #[test]
    fn a_zip_lists_its_names() {
        let zip = zip_of(&[
            ("binds.cfg", b"bind a b"),
            ("crosshair/main.cfg", b"x"),
            ("notes.txt", b"hello"),
        ]);
        let b = blocks(look(&Mem(zip), "settings.zip"));
        let Some(Block::Names { names, summary }) = b.last() else {
            panic!("names")
        };
        assert_eq!(names, &["binds.cfg", "crosshair/main.cfg", "notes.txt"]);
        assert_eq!(summary, "3 items inside, 14 B unpacked");
    }

    #[test]
    fn something_that_is_not_a_zip_has_no_list() {
        assert!(end_of_directory(&[7u8; 300]).is_none());
        assert!(entries_in(&[1, 2, 3], 4).0.is_empty());
    }

    #[test]
    fn a_word_document_shows_its_details_and_first_words() {
        let docx = zip_of(&[
            ("[Content_Types].xml", b"<x/>"),
            (
                "docProps/core.xml",
                b"<cp:coreProperties><dc:title>Match plan</dc:title><dc:creator>Sam &amp; Co</dc:creator>\
<dcterms:created xsi:type=\"dcterms:W3CDTF\">2026-11-30T10:00:00Z</dcterms:created></cp:coreProperties>",
            ),
            ("docProps/app.xml", b"<Properties><Pages>3</Pages><Words>420</Words></Properties>"),
            (
                "word/document.xml",
                b"<w:document><w:body><w:p><w:r><w:t>Opening round</w:t></w:r></w:p>\
<w:p><w:r><w:t xml:space=\"preserve\">We hold </w:t></w:r><w:r><w:t>the A site.</w:t></w:r></w:p></w:body></w:document>",
            ),
        ]);
        let b = blocks(look(&Mem(docx), "plan.docx"));
        assert_eq!(value(&b, "Type").as_deref(), Some("Word document"));
        assert_eq!(value(&b, "Title").as_deref(), Some("Match plan"));
        assert_eq!(value(&b, "Author").as_deref(), Some("Sam & Co"));
        assert_eq!(value(&b, "Created").as_deref(), Some("2026-11-30"));
        assert_eq!(value(&b, "Pages").as_deref(), Some("3"));
        let prose = b.iter().find_map(|b| match b {
            Block::Prose { lines, .. } => Some(lines.clone()),
            _ => None,
        });
        assert_eq!(
            prose.unwrap(),
            vec![
                "Opening round".to_string(),
                "We hold the A site.".to_string()
            ]
        );
    }

    #[test]
    fn a_spreadsheet_lists_its_sheets() {
        let xlsx = zip_of(&[
            ("xl/workbook.xml", b"<workbook><sheets><sheet name=\"Stats\" sheetId=\"1\"/><sheet name=\"Maps\" sheetId=\"2\"/></sheets></workbook>"),
        ]);
        let b = blocks(look(&Mem(xlsx), "book.xlsx"));
        assert_eq!(value(&b, "Type").as_deref(), Some("Excel workbook"));
        assert_eq!(value(&b, "Sheets").as_deref(), Some("Stats, Maps"));
    }

    #[test]
    fn text_shows_its_first_lines_and_binary_shows_nothing_as_text() {
        let lines = "one\ntwo\n".repeat(20);
        let (text, _) = decode_text(lines.as_bytes()).unwrap();
        let (lines, more) = first_lines(&text, false).unwrap();
        assert_eq!(lines.len(), TEXT_LINES);
        assert!(more);
        assert!(decode_text(&[0x4d, 0x5a, 0, 0, 3]).is_none());
        assert!(decode_text(b"").is_none());
        // Cut in the middle of a character.
        let cut = "caf\u{e9}".as_bytes();
        assert!(decode_text(&cut[..cut.len() - 1]).is_some());
    }

    #[test]
    fn utf16_text_is_read_too() {
        let mut bytes = vec![0xFF, 0xFE];
        for u in "Windows Registry\r\nkey".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let b = blocks(look(&Mem(bytes), "settings.reg"));
        assert_eq!(value(&b, "Encoding").as_deref(), Some("UTF-16"));
        assert!(b
            .iter()
            .any(|b| matches!(b, Block::Lines { lines, .. } if lines[0] == "Windows Registry")));
    }

    #[test]
    fn control_and_direction_characters_never_reach_the_screen() {
        let typed = "a\u{202E}b\u{200B}c and then some more plain words\n";
        let (text, _) = decode_text(typed.as_bytes()).unwrap();
        let (lines, _) = first_lines(&text, false).unwrap();
        assert_eq!(
            lines,
            vec!["abc and then some more plain words".to_string()]
        );
    }

    #[test]
    fn a_csv_becomes_a_table() {
        let csv = "name,kills,deaths\nsam,12,3\n\"lee, j\",9,5\n";
        let b = blocks(look(&Mem(csv.as_bytes().to_vec()), "stats.csv"));
        let Some(Block::Table { rows, more }) = b.last() else {
            panic!("table")
        };
        assert_eq!(rows[0], ["name", "kills", "deaths"]);
        assert_eq!(rows[2][0], "lee, j");
        assert!(!more);
    }

    #[test]
    fn json_is_laid_out() {
        let b = blocks(look(&Mem(br#"{"a":1,"b":[true]}"#.to_vec()), "x.json"));
        let Some(Block::Lines { lines, .. }) = b.last() else {
            panic!("lines")
        };
        assert_eq!(lines[0], "{");
        assert!(lines[1].starts_with("  "), "indent kept: {:?}", lines[1]);
        assert!(lines.iter().any(|l| l.trim() == "\"a\": 1,"));
    }

    #[test]
    fn a_picture_is_decoded_and_sized() {
        let mut img = image::RgbaImage::new(40, 20);
        for p in img.pixels_mut() {
            *p = image::Rgba([200, 30, 30, 255]);
        }
        let mut png = Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let b = blocks(look(&Mem(png.into_inner()), "shot.png"));
        let Some(Block::Picture(pic)) = b.first() else {
            panic!("picture")
        };
        assert_eq!((pic.w, pic.h, pic.full), (40, 20, (40, 20)));
        assert_eq!(&pic.rgba[..4], &[200, 30, 30, 255]);
        assert_eq!(value(&b, "Size").as_deref(), Some("40 x 20 pixels"));
    }

    #[test]
    fn a_big_picture_is_scaled_down() {
        let img = image::RgbaImage::new(2000, 1000);
        let mut png = Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let b = blocks(look(&Mem(png.into_inner()), "wide.png"));
        let Some(Block::Picture(pic)) = b.first() else {
            panic!("picture")
        };
        assert_eq!(pic.full, (2000, 1000));
        assert!(pic.w <= PICTURE_SIDE as usize && pic.h <= PICTURE_SIDE as usize);
    }

    #[test]
    fn a_name_that_lies_is_called_out() {
        let mut exe = vec![0u8; 0x200];
        exe[..2].copy_from_slice(b"MZ");
        exe[0x3c] = 0x80;
        exe[0x80..0x84].copy_from_slice(b"PE\0\0");
        exe[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        exe[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
        exe[0x98 + 68..0x98 + 70].copy_from_slice(&2u16.to_le_bytes());
        let b = blocks(look(&Mem(exe), "holiday.txt"));
        let Some(Block::Warn(w)) = b.first() else {
            panic!("warning")
        };
        assert!(w.contains(".txt") && w.contains("Windows program"), "{w}");
        assert_eq!(
            value(&b, "Type").as_deref(),
            Some("Windows program, 64-bit")
        );
        assert_eq!(value(&b, "Signature").as_deref(), Some("None in the file"));
    }

    #[test]
    fn an_honest_name_gets_no_warning() {
        let b = blocks(look(&Mem(zip_of(&[("a.txt", b"hi")])), "x.zip"));
        assert!(!b.iter().any(|b| matches!(b, Block::Warn(_))));
    }

    #[test]
    fn a_wav_shows_its_sound_and_length() {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&44100u32.to_le_bytes());
        wav.extend_from_slice(&(44100u32 * 4).to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(44100u32 * 4 * 75).to_le_bytes());
        wav.extend(std::iter::repeat_n(0u8, 44100 * 4 * 75));
        let b = blocks(look(&Mem(wav), "take.wav"));
        assert_eq!(
            value(&b, "Sound").as_deref(),
            Some("44.1 kHz, stereo, 16-bit, PCM")
        );
        assert_eq!(value(&b, "Length").as_deref(), Some("1:15"));
    }

    #[test]
    fn an_mp3_shows_its_tags() {
        let frame = |text: &str, id: &[u8; 4]| {
            let mut body = vec![3u8];
            body.extend_from_slice(text.as_bytes());
            let mut f = id.to_vec();
            f.extend_from_slice(&(body.len() as u32).to_be_bytes());
            f.extend_from_slice(&[0, 0]);
            f.extend(body);
            f
        };
        let mut tag = frame("Clutch", b"TIT2");
        tag.extend(frame("The Band", b"TPE1"));
        let mut mp3 = b"ID3\x03\x00\x00".to_vec();
        let n = tag.len();
        mp3.extend_from_slice(&[
            ((n >> 21) & 0x7f) as u8,
            ((n >> 14) & 0x7f) as u8,
            ((n >> 7) & 0x7f) as u8,
            (n & 0x7f) as u8,
        ]);
        mp3.extend(tag);
        // 128 kbit/s, 44.1 kHz, stereo: 417 bytes a frame.
        for _ in 0..40 {
            mp3.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
            mp3.extend(std::iter::repeat_n(0u8, 413));
        }
        let b = blocks(look(&Mem(mp3), "song.mp3"));
        assert_eq!(value(&b, "Title").as_deref(), Some("Clutch"));
        assert_eq!(value(&b, "Artist").as_deref(), Some("The Band"));
        assert_eq!(
            value(&b, "Sound").as_deref(),
            Some("128 kbit/s, 44.1 kHz, stereo")
        );
        assert!(value(&b, "Length").unwrap().starts_with("about "));
    }

    #[test]
    fn a_flac_shows_its_tags_and_length() {
        let mut info = vec![0u8; 34];
        // 44.1 kHz, 2 channels, 16 bits, 441000 samples (10 s).
        let rate = 44100u32;
        info[10] = (rate >> 12) as u8;
        info[11] = (rate >> 4) as u8;
        info[12] = (((rate & 0xf) as u8) << 4) | (1 << 1);
        info[13] = 15 << 4;
        info[14..18].copy_from_slice(&441000u32.to_be_bytes());
        let mut comment = Vec::new();
        comment.extend_from_slice(&3u32.to_le_bytes());
        comment.extend_from_slice(b"abc");
        comment.extend_from_slice(&1u32.to_le_bytes());
        let c = b"TITLE=Last Light";
        comment.extend_from_slice(&(c.len() as u32).to_le_bytes());
        comment.extend_from_slice(c);
        let mut flac = b"fLaC".to_vec();
        flac.push(0);
        flac.extend_from_slice(&[0, 0, 34]);
        flac.extend(info);
        flac.push(0x80 | 4);
        flac.extend_from_slice(&(comment.len() as u32).to_be_bytes()[1..]);
        flac.extend(comment);
        let b = blocks(look(&Mem(flac), "song.flac"));
        assert_eq!(value(&b, "Title").as_deref(), Some("Last Light"));
        assert_eq!(value(&b, "Length").as_deref(), Some("0:10"));
        assert_eq!(
            value(&b, "Sound").as_deref(),
            Some("44.1 kHz, 2 ch, 16-bit")
        );
    }

    #[test]
    fn a_pdf_shows_what_it_says_about_itself() {
        let pdf = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
2 0 obj\n<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>\nendobj\n\
3 0 obj\n<< /Type /Page /Parent 2 0 R >>\nendobj\n4 0 obj\n<< /Type /Page /Parent 2 0 R >>\nendobj\n\
5 0 obj\n<< /Title (Rules \\(v2\\)) /Author (Sam) /Producer (Writer) >>\nendobj\n%%EOF";
        let b = blocks(look(&Mem(pdf.to_vec()), "rules.pdf"));
        assert_eq!(value(&b, "Type").as_deref(), Some("PDF 1.7"));
        assert_eq!(value(&b, "Pages").as_deref(), Some("2"));
        assert_eq!(value(&b, "Title").as_deref(), Some("Rules (v2)"));
        assert_eq!(value(&b, "Author").as_deref(), Some("Sam"));
    }

    #[test]
    fn a_tar_lists_its_names() {
        let mut tar = Vec::new();
        for (name, body) in [("a.txt", &b"hello"[..]), ("dir/b.cfg", &b"x"[..])] {
            let mut h = [0u8; 512];
            h[..name.len()].copy_from_slice(name.as_bytes());
            h[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
            h[156] = b'0';
            h[257..262].copy_from_slice(b"ustar");
            tar.extend_from_slice(&h);
            let mut data = body.to_vec();
            data.resize(512, 0);
            tar.extend(data);
        }
        tar.extend(std::iter::repeat_n(0u8, 1024));
        let b = blocks(look(&Mem(tar), "pack.tar"));
        let Some(Block::Names { names, summary }) = b.last() else {
            panic!("names")
        };
        assert_eq!(names, &["a.txt", "dir/b.cfg"]);
        assert_eq!(summary, "2 items inside, 6 B unpacked");
    }

    #[test]
    fn a_gzip_tells_its_original_name() {
        let mut e = flate2::GzBuilder::new()
            .filename("backup.sql")
            .write(Vec::new(), flate2::Compression::fast());
        e.write_all(&vec![b'x'; 5000]).unwrap();
        let gz = e.finish().unwrap();
        let b = blocks(look(&Mem(gz), "backup.sql.gz"));
        assert_eq!(value(&b, "Original name").as_deref(), Some("backup.sql"));
        assert_eq!(value(&b, "Unpacked").as_deref(), Some("5 KB"));
    }

    #[test]
    fn unknown_bytes_get_a_dump() {
        let b = blocks(look(
            &Mem((0..200u8).map(|i| i | 0x80).collect()),
            "save.dat",
        ));
        assert!(matches!(b.last(), Some(Block::Lines { lines, .. }) if lines.len() == 8));
        assert_eq!(value(&b, "Type").as_deref(), Some("Unknown kind of data"));
    }

    #[test]
    fn programs_are_read_but_shortcuts_are_not() {
        assert!(matches!(
            look(&Mem(vec![1, 2, 3]), "x.lnk"),
            Peek::Nothing(_)
        ));
        assert!(matches!(look(&Mem(Vec::new()), "x.txt"), Peek::Nothing(_)));
    }

    #[test]
    fn kinds_follow_the_ending() {
        assert_eq!(Kind::of("a.ZIP"), Kind::Archive);
        assert_eq!(Kind::of("a.cfg"), Kind::Text);
        assert_eq!(Kind::of("a.gif"), Kind::Image);
        assert_eq!(Kind::of("noending"), Kind::Other);
        assert!(Kind::runs_code("setup.EXE"));
        assert!(!Kind::runs_code("notes.txt"));
        assert_eq!(ending("a.tar.gz"), "GZ");
        assert_eq!(ending("README"), "FILE");
    }
}
