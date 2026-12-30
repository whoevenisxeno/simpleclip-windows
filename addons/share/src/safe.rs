//! Everything that arrives from another computer goes through here before it
//! becomes a file name, a file or a line of text on screen.

use std::io::Read;
use std::path::{Path, PathBuf};

pub const MEDIA: &[&str] = &["mp4", "mkv", "mov", "webm", "png", "jpg", "jpeg"];
pub const MAX_FILE: u64 = 8 * 1024 * 1024 * 1024;
const MAX_STEM: usize = 100;

/// Strips control and direction-override characters, so a name cannot fake
/// how it reads on screen.
pub fn clean_text(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(*c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
        })
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

fn reserved(stem: &str) -> bool {
    let base = stem
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && base.ends_with(|c: char| c.is_ascii_digit()))
}

/// A bare media file name that is safe to create on Windows, or None.
pub fn clean_name(name: &str) -> Option<String> {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let swapped: String = clean_text(last, 400)
        .chars()
        .map(|c| if "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    let (stem, ext) = swapped.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    if !MEDIA.contains(&ext.as_str()) {
        return None;
    }
    let stem: String = stem
        .trim_start_matches(['.', ' '])
        .chars()
        .take(MAX_STEM)
        .collect();
    let stem = stem.trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        return None;
    }
    let lead = if reserved(stem) { "_" } else { "" };
    Some(format!("{lead}{stem}.{ext}"))
}

/// Whether the name ends like a clip or a picture.
pub fn is_media_name(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| MEDIA.contains(&ext.to_ascii_lowercase().as_str()))
}

const PICTURES: &[&str] = &["png", "jpg", "jpeg"];

/// Whether the name is a clip: a video, or a picture SimpleClip itself named
/// (`sc` or `sc-...`). Any other picture is just a file.
pub fn is_clip_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    let ext = ext.to_ascii_lowercase();
    if !MEDIA.contains(&ext.as_str()) {
        return false;
    }
    !PICTURES.contains(&ext.as_str()) || stem == "sc" || stem.starts_with("sc-")
}

/// A bare file name of any kind that is safe to create on Windows, or None.
/// The ending is only kept when it looks like one.
pub fn clean_any_name(name: &str) -> Option<String> {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let swapped: String = clean_text(last, 400)
        .chars()
        .map(|c| if "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    let (stem, ext) = match swapped.rsplit_once('.') {
        Some((s, e))
            if (1..=16).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            (s.to_string(), e.to_ascii_lowercase())
        }
        _ => (swapped.clone(), String::new()),
    };
    let stem: String = stem
        .trim_start_matches(['.', ' '])
        .chars()
        .take(MAX_STEM)
        .collect();
    let stem = stem.trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        return None;
    }
    let lead = if reserved(stem) { "_" } else { "" };
    let dot = if ext.is_empty() { "" } else { "." };
    Some(format!("{lead}{stem}{dot}{ext}"))
}

/// A folder's name for the vault, or None if nothing usable is left.
pub fn clean_dir_name(name: &str) -> Option<String> {
    let swapped: String = clean_text(name, 400)
        .chars()
        .map(|c| if "<>:\"|?*\\/".contains(c) { '_' } else { c })
        .take(MAX_STEM)
        .collect();
    let swapped = swapped.trim_matches(['.', ' ']);
    if swapped.is_empty() {
        return None;
    }
    let lead = if reserved(swapped) { "_" } else { "" };
    Some(format!("{lead}{swapped}"))
}

/// A name for the vault: a clip's as before, or any other file's when the
/// vault allows those.
pub fn clean_upload_name(name: &str) -> Option<String> {
    clean_name(name).or_else(|| clean_any_name(name))
}

/// The longest name someone can type for a clip.
pub const MAX_CHOSEN: usize = 80;

/// A clip's name while it is being typed: no spaces, and nothing a file name
/// can't hold. Both become "-".
pub fn as_typed(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_whitespace() || "\\/:*?\"<>|".contains(c) {
                '-'
            } else {
                c
            }
        })
        .take(MAX_CHOSEN)
        .collect()
}

/// The finished name, without its ending, or None if nothing usable is left.
pub fn chosen_stem(text: &str) -> Option<String> {
    let mut out = String::new();
    for c in clean_text(&as_typed(text.trim()), MAX_CHOSEN).chars() {
        if !(c == '-' && out.ends_with('-')) {
            out.push(c);
        }
    }
    // The vault limits names by bytes too.
    while out.len() > 180 {
        out.pop();
    }
    let out = out.trim_matches(['-', '.', ' ']);
    (!out.is_empty()).then(|| out.to_string())
}

/// True when the first bytes match what the extension claims.
pub fn looks_like_media(path: &Path, name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let mut head = [0u8; 12];
    let read = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head));
    read.is_ok() && head_matches(&head, &ext)
}

/// The same check on the first bytes alone. `ext` is in lower case.
pub fn head_matches(head: &[u8; 12], ext: &str) -> bool {
    match ext {
        "mp4" | "mov" => matches!(&head[4..8], b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free"),
        "mkv" | "webm" => head[..4] == [0x1A, 0x45, 0xDF, 0xA3],
        "png" => head[..8] == *b"\x89PNG\r\n\x1a\n",
        "jpg" | "jpeg" => head[..3] == [0xFF, 0xD8, 0xFF],
        _ => false,
    }
}

/// Moves a finished file to `dir/name`, or `dir/name (2)` and so on. The name
/// is claimed first, so two that finish together never share one.
pub fn settle(part: &Path, dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let mut to = dir.join(name);
    let mut n = 2;
    while let Err(e) = std::fs::File::create_new(&to) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(e);
        }
        to = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    if let Err(e) = std::fs::rename(part, &to) {
        let _ = std::fs::remove_file(&to);
        return Err(e);
    }
    Ok(to)
}

/// Tags a received file as coming from the internet, like a browser does.
pub fn mark_from_internet(path: &Path) {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let _ = std::fs::write(PathBuf::from(stream), "[ZoneTransfer]\r\nZoneId=3\r\n");
}

pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    unsafe {
        windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            windows::core::PCWSTR(wide.as_ptr()),
            Some(&mut free),
            None,
            None,
        )
    }
    .ok()?;
    Some(free)
}

/// Creates the download folder and checks there is room, keeping 500 MB spare.
pub fn prepare_dir(dir: &Path, size: u64) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("couldn't create the download folder: {e}"))?;
    match free_space(dir) {
        Some(free) if free < size.saturating_add(500 * 1024 * 1024) => {
            Err("not enough free disk space".into())
        }
        _ => Ok(()),
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

pub fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    getrandom::getrandom(&mut b).expect("the system random source failed");
    u64::from_le_bytes(b)
}

pub fn size_text(n: u64) -> String {
    // Decimal units, the same as the vault's quota and SimpleClip's sizes.
    match n {
        0..=999 => format!("{n} B"),
        1_000..=999_999 => format!("{:.0} KB", n as f64 / 1e3),
        1_000_000..=999_999_999 => format!("{:.1} MB", n as f64 / 1e6),
        _ => format!("{:.1} GB", n as f64 / 1e9),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_name_has_no_spaces() {
        assert_eq!(as_typed("my best clip"), "my-best-clip");
        assert_eq!(as_typed("a/b:c"), "a-b-c");
        assert_eq!(
            chosen_stem("  triple   kill  ").as_deref(),
            Some("triple-kill")
        );
        assert_eq!(chosen_stem("..\\..").as_deref(), None);
        assert_eq!(chosen_stem("   "), None);
        assert_eq!(chosen_stem("ace.").as_deref(), Some("ace"));
    }

    #[test]
    fn any_file_gets_a_safe_name_too() {
        assert_eq!(clean_any_name("notes.TXT").as_deref(), Some("notes.txt"));
        assert_eq!(clean_any_name("README").as_deref(), Some("README"));
        assert_eq!(
            clean_any_name(r"..\..\Windows\tool.exe").as_deref(),
            Some("tool.exe")
        );
        assert_eq!(clean_any_name("a:b?.zip").as_deref(), Some("a_b_.zip"));
        assert_eq!(clean_any_name("CON.txt").as_deref(), Some("_CON.txt"));
        assert_eq!(clean_any_name("v1.2 final").as_deref(), Some("v1.2 final"));
        assert_eq!(clean_any_name(".hidden"), None);
        assert_eq!(clean_any_name("   "), None);
        // Clips keep going through the stricter way first.
        assert_eq!(clean_upload_name("ace.MP4").as_deref(), Some("ace.mp4"));
        assert_eq!(clean_upload_name("x.zip").as_deref(), Some("x.zip"));
        assert!(is_media_name("a.PNG") && !is_media_name("a.txt") && !is_media_name("png"));
    }

    #[test]
    fn folders_get_safe_names() {
        assert_eq!(clean_dir_name("Maps v2").as_deref(), Some("Maps v2"));
        assert_eq!(clean_dir_name("a/b:c").as_deref(), Some("a_b_c"));
        assert_eq!(clean_dir_name("..").as_deref(), None);
        assert_eq!(clean_dir_name("  ").as_deref(), None);
        assert_eq!(clean_dir_name("CON").as_deref(), Some("_CON"));
        assert_eq!(clean_dir_name("old.").as_deref(), Some("old"));
    }

    #[test]
    fn only_clips_and_simpleclips_own_pictures_count_as_clips() {
        // Videos are clips whatever they are called.
        assert!(is_clip_name("my ace.mp4") && is_clip_name("x.WEBM") && is_clip_name("sc-a.mkv"));
        // A picture is one only when SimpleClip named it.
        assert!(is_clip_name("sc.png") && is_clip_name("sc-valorant-2026.JPG"));
        assert!(!is_clip_name("holiday.png") && !is_clip_name("scene.jpg"));
        assert!(!is_clip_name("scx.png") && !is_clip_name("sc_1.png"));
        assert!(!is_clip_name("notes.txt") && !is_clip_name("png") && !is_clip_name("sc"));
    }

    #[test]
    fn names_from_others_cannot_leave_the_folder() {
        assert_eq!(
            clean_name(r"..\..\Windows\evil.mp4").as_deref(),
            Some("evil.mp4")
        );
        assert_eq!(clean_name("../../x/y.MP4").as_deref(), Some("y.mp4"));
        assert_eq!(clean_name("C:evil.mp4").as_deref(), Some("C_evil.mp4"));
        assert_eq!(
            clean_name("a.mp4:stream.png").as_deref(),
            Some("a.mp4_stream.png")
        );
        assert_eq!(clean_name("..mp4"), None);
    }

    #[test]
    fn only_media_files_are_accepted() {
        for bad in ["a.exe", "a.mp4.exe", "a.bat", "a", "a.lnk", "a.mp4.scr"] {
            assert_eq!(clean_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn windows_device_names_and_hidden_direction_marks_are_neutralised() {
        assert_eq!(clean_name("CON.mp4").as_deref(), Some("_CON.mp4"));
        assert_eq!(clean_name("com1.x.mp4").as_deref(), Some("_com1.x.mp4"));
        assert_eq!(
            clean_name("clip\u{202E}4pm.mp4").as_deref(),
            Some("clip4pm.mp4")
        );
        assert_eq!(clean_text("a\nb\u{0}c", 10), "abc");
    }

    #[test]
    fn existing_files_are_never_overwritten_and_contents_are_checked() {
        let dir = std::env::temp_dir().join(format!("sc-share-safe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.mp4"), b"\0\0\0\x18ftypmp42").unwrap();
        let gone = settle(&dir.join("missing.part"), &dir, "c.mp4");
        assert!(gone.is_err() && !dir.join("c.mp4").exists());
        // Finishing at the same moment, each still gets a name of its own.
        std::thread::scope(|s| {
            for i in 0..16u8 {
                let dir = &dir;
                s.spawn(move || {
                    let part = dir.join(format!("{i}.part"));
                    std::fs::write(&part, [i]).unwrap();
                    let to = settle(&part, dir, "a.mp4").unwrap();
                    assert_eq!(std::fs::read(to).unwrap(), [i]);
                });
            }
        });
        for n in 2..18 {
            assert!(dir.join(format!("a ({n}).mp4")).exists(), "{n}");
        }
        assert!(looks_like_media(&dir.join("a.mp4"), "a.mp4"));
        std::fs::write(dir.join("b.mp4"), b"MZ this is a program").unwrap();
        assert!(!looks_like_media(&dir.join("b.mp4"), "b.mp4"));
        assert_eq!(unhex(&hex(&[0, 255, 16])), Some(vec![0, 255, 16]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
