//! Your clips on this PC, read the way SimpleClip reads them: the same
//! folders, game names, bookmarks, notes and previews. Nothing here writes to
//! SimpleClip's files.

use crate::vault::Meta;
use sc_core::ipc::{self, Envelope, Request, Response, IPC_VERSION};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const PREVIEW_WIDTH: u32 = 480;
const MAX_DEPTH: u8 = 3;

/// A bookmark by name, so it means the same on someone else's PC.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Tag {
    pub name: String,
    pub color: [u8; 3],
}

/// The colours SimpleClip offers for bookmarks.
pub const COLORS: [[u8; 3]; 8] = [
    [0xff, 0x45, 0x3a],
    [0xff, 0x9f, 0x0a],
    [0xff, 0xd6, 0x0a],
    [0x30, 0xd1, 0x58],
    [0x64, 0xd2, 0xff],
    [0x0a, 0x84, 0xff],
    [0xbf, 0x5a, 0xf2],
    [0xff, 0x37, 0x5f],
];
/// The most a vault keeps on one clip.
const MAX_TAGS: usize = 8;

/// Adds the tag, or takes it off if it is there.
pub fn toggle_tag(tags: &mut Vec<Tag>, tag: &Tag) {
    match tags.iter().position(|t| t.name == tag.name) {
        Some(at) => {
            tags.remove(at);
        }
        None if tags.len() < MAX_TAGS => tags.push(tag.clone()),
        None => {}
    }
}

#[derive(Debug, Clone)]
pub struct LocalClip {
    pub path: PathBuf,
    pub name: String,
    pub game: String,
    pub taken: SystemTime,
    pub bytes: u64,
    pub is_image: bool,
    /// The folder inside the clips folder, "" for its top.
    pub folder: String,
    pub tags: Vec<Tag>,
    pub note: String,
    pub edited: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Bookmark {
    id: u32,
    name: String,
    color: [u8; 3],
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct ClipMeta {
    bookmarks: Vec<u32>,
    note: String,
    trimmed: bool,
    compressed: bool,
    game: Option<String>,
}

/// SimpleClip's library file: bookmarks and what you noted on each clip.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Library {
    bookmarks: Vec<Bookmark>,
    clips: HashMap<String, ClipMeta>,
}

impl Library {
    pub fn load() -> Self {
        let path = std::env::var_os("SC_LIBRARY")
            .map(PathBuf::from)
            .or_else(|| crate::data::app_roaming().map(|d| d.join("data").join("library.json")));
        path.and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    /// Read again at most every few seconds, for use while drawing.
    pub fn load_cached(slot: &mut Option<(std::time::Instant, Library)>) -> &Library {
        if slot
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed().as_secs() >= 5)
        {
            *slot = Some((std::time::Instant::now(), Self::load()));
        }
        &slot.as_ref().expect("just filled").1
    }

    pub fn parse(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_default()
    }

    /// Every bookmark you have made, in your order.
    pub fn tags(&self) -> Vec<Tag> {
        self.bookmarks
            .iter()
            .map(|b| Tag {
                name: b.name.clone(),
                color: b.color,
            })
            .collect()
    }
}

/// The clip folders SimpleClip told us about, or where it saves by default.
pub fn clip_folders(saved: &[PathBuf]) -> Vec<PathBuf> {
    let told: Vec<PathBuf> = std::env::var_os("SC_CLIPS")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    let list = if !told.is_empty() {
        told
    } else if !saved.is_empty() {
        saved.to_vec()
    } else {
        let home = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_default();
        vec![home.join("Videos").join("SimpleClip")]
    };
    list.into_iter()
        .filter(|d| !d.as_os_str().is_empty())
        .collect()
}

/// The game SimpleClip would file a clip under, from its name.
pub fn game_of(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    if !(stem == "sc" || stem.starts_with("sc-")) {
        return "Other".to_string();
    }
    let mut parts: Vec<&str> = stem.split('-').skip(1).collect();
    while let Some(last) = parts.last() {
        let digits = !last.is_empty() && last.chars().all(|c| c.is_ascii_digit());
        let size = last
            .strip_suffix("mb")
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if digits || size || last.starts_with("trim") {
            parts.pop();
        } else {
            break;
        }
    }
    let name = parts.join(" ");
    let mut c = name.chars();
    match c.next() {
        Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
        None => "Desktop".to_string(),
    }
}

/// A name SimpleClip made itself, which is shown as a date instead.
pub fn is_default_name(name: &str) -> bool {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    stem == "sc" || stem.starts_with("sc-")
}

pub fn scan(folders: &[PathBuf], library: &Library) -> Vec<LocalClip> {
    fn walk(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for path in entries.flatten().map(|e| e.path()) {
            if path.is_dir() {
                if depth < MAX_DEPTH {
                    walk(&path, depth + 1, out);
                }
            } else {
                out.push(path);
            }
        }
    }
    let mut clips = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for root in folders {
        let mut files = Vec::new();
        walk(root, 0, &mut files);
        for path in files {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !matches!(ext.as_str(), "mp4" | "mkv" | "png") || !seen.insert(path.clone()) {
                continue;
            }
            let Ok(info) = path.metadata() else {
                continue;
            };
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let meta = library.clips.get(path.to_string_lossy().as_ref());
            let tags = meta
                .map(|m| {
                    m.bookmarks
                        .iter()
                        .filter_map(|id| library.bookmarks.iter().find(|b| b.id == *id))
                        .map(|b| Tag {
                            name: b.name.clone(),
                            color: b.color,
                        })
                        .collect()
                })
                .unwrap_or_default();
            let folder = path
                .parent()
                .and_then(|p| p.strip_prefix(root).ok())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            clips.push(LocalClip {
                game: meta
                    .and_then(|m| m.game.clone())
                    .unwrap_or_else(|| game_of(&name)),
                taken: info.modified().unwrap_or(UNIX_EPOCH),
                bytes: info.len(),
                is_image: ext == "png",
                folder,
                tags,
                note: meta.map(|m| m.note.clone()).unwrap_or_default(),
                edited: meta.is_some_and(|m| m.trimmed || m.compressed),
                name,
                path,
            });
        }
    }
    clips.sort_by_key(|c| std::cmp::Reverse(c.taken));
    clips
}

/// Asks SimpleClip's service for a clip's preview picture, as it does for its
/// own library. None when the service isn't running.
pub fn preview_file(clip: &Path) -> Option<PathBuf> {
    use interprocess::local_socket::{prelude::*, GenericNamespaced, Stream};
    let socket =
        std::env::var("SC_SOCKET").unwrap_or_else(|_| ipc::DEFAULT_SOCKET_NAME.to_string());
    let name = socket.to_ns_name::<GenericNamespaced>().ok()?;
    let stream = Stream::connect(name).ok()?;
    let mut writer = &stream;
    let mut reader = BufReader::new(&stream);
    let request = Request::Thumbnail {
        path: clip.to_path_buf(),
        width: PREVIEW_WIDTH,
    };
    ipc::write_message(&mut writer, &Envelope::new(1, request)).ok()?;
    let answer: Envelope<Response> = ipc::read_message(&mut reader, IPC_VERSION).ok()??;
    match answer.payload {
        Response::Thumbnail { path } => Some(path),
        _ => None,
    }
}

/// Asks SimpleClip's recorder for its popup card, the one that says a clip was
/// saved. False when it isn't running.
pub fn popup(title: &str, line: &str) -> bool {
    use interprocess::local_socket::{prelude::*, GenericNamespaced, Stream};
    let socket =
        std::env::var("SC_SOCKET").unwrap_or_else(|_| ipc::DEFAULT_SOCKET_NAME.to_string());
    let Ok(name) = socket.to_ns_name::<GenericNamespaced>() else {
        return false;
    };
    let Ok(stream) = Stream::connect(name) else {
        return false;
    };
    let mut writer = &stream;
    let mut reader = BufReader::new(&stream);
    let request = Request::Popup {
        title: title.to_string(),
        line: line.to_string(),
    };
    if ipc::write_message(&mut writer, &Envelope::new(1, request)).is_err() {
        return false;
    }
    let answer: Result<Option<Envelope<Response>>, _> = ipc::read_message(&mut reader, IPC_VERSION);
    matches!(answer, Ok(Some(a)) if matches!(a.payload, Response::Ok))
}

/// The description, bookmarks, game and date of one of your clips.
/// Whether compressing again would only cost picture: SimpleClip marked it as
/// compressed, or its name ends in a size such as `-10mb` or `-25mb-2`.
pub fn already_compressed(file: &Path, library: &Library) -> bool {
    if library
        .clips
        .get(file.to_string_lossy().as_ref())
        .is_some_and(|m| m.compressed)
    {
        return true;
    }
    let Some(stem) = file.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let number = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
    let size = |p: &str| p.strip_suffix("mb").is_some_and(number);
    let parts: Vec<&str> = stem.split('-').collect();
    match parts.as_slice() {
        [.., last] if size(last) => true,
        [.., before, last] => size(before) && number(last),
        _ => false,
    }
}

pub fn meta_of(file: &Path, library: &Library) -> Meta {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let found = library.clips.get(file.to_string_lossy().as_ref());
    let tags = found
        .map(|m| {
            m.bookmarks
                .iter()
                .filter_map(|id| library.bookmarks.iter().find(|b| b.id == *id))
                .map(|b| Tag {
                    name: b.name.clone(),
                    color: b.color,
                })
                .collect()
        })
        .unwrap_or_default();
    Meta {
        note: found.map(|m| m.note.clone()).unwrap_or_default(),
        tags,
        game: found
            .and_then(|m| m.game.clone())
            .unwrap_or_else(|| game_of(&name)),
        taken: file
            .metadata()
            .and_then(|m| m.modified())
            .map_or(0, unix_secs),
    }
}

pub fn describe(file: &Path) -> Meta {
    meta_of(file, &Library::load())
}

/// A PNG preview of a clip or screenshot, no bigger than `limit` bytes.
pub fn small_preview(file: &Path, limit: usize) -> Option<Vec<u8>> {
    let picture = if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        file.to_path_buf()
    } else {
        preview_file(file)?
    };
    fit_png(&std::fs::read(picture).ok()?, limit)
}

/// Pixels as RGBA, shrunk by whole steps to about `width` wide.
pub fn read_png(bytes: &[u8], width: usize) -> Option<(usize, usize, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (w, h) = (reader.info().width as usize, reader.info().height as usize);
    // A picture from someone else must not be able to ask for all the memory.
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return None;
    }
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let channels = info.color_type.samples();
    let step = w.div_ceil(width.max(1)).max(1);
    let (tw, th) = ((w / step).max(1), (h / step).max(1));
    let mut out = Vec::with_capacity(tw * th * 4);
    for y in 0..th {
        for x in 0..tw {
            let at = (y * step * w + x * step) * channels;
            let px = &buf[at..at + channels];
            out.extend_from_slice(&match channels {
                1 => [px[0], px[0], px[0], 255],
                2 => [px[0], px[0], px[0], px[1]],
                3 => [px[0], px[1], px[2], 255],
                _ => [px[0], px[1], px[2], px[3]],
            });
        }
    }
    Some((tw, th, out))
}

fn write_png(w: usize, h: usize, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let rgb: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&rgb).ok()?;
    drop(writer);
    Some(out)
}

/// The picture as it is if it is small enough, otherwise smaller copies until
/// one is.
pub fn fit_png(bytes: &[u8], limit: usize) -> Option<Vec<u8>> {
    if bytes.len() <= limit && bytes.starts_with(b"\x89PNG") {
        return Some(bytes.to_vec());
    }
    [480, 400, 320, 240, 160, 96].into_iter().find_map(|width| {
        let (w, h, pixels) = read_png(bytes, width)?;
        write_png(w, h, &pixels).filter(|out| out.len() <= limit)
    })
}

pub fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn from_unix(secs: u64) -> SystemTime {
    UNIX_EPOCH + std::time::Duration::from_secs(secs)
}

fn local(t: SystemTime) -> time::OffsetDateTime {
    let utc = time::OffsetDateTime::from(t);
    time::UtcOffset::current_local_offset()
        .map(|o| utc.to_offset(o))
        .unwrap_or(utc)
}

pub fn day_label(t: SystemTime) -> String {
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let day = local(t);
    let today = local(SystemTime::now());
    if day.date() == today.date() {
        return "Today".into();
    }
    if Some(day.date()) == today.date().previous_day() {
        return "Yesterday".into();
    }
    format!(
        "{} {} {} {}",
        DAYS[day.weekday().number_days_from_monday() as usize],
        day.day(),
        MONTHS[day.month() as usize - 1],
        day.year(),
    )
}

pub fn time_label(t: SystemTime) -> String {
    let l = local(t);
    format!("{:02}:{:02}", l.hour(), l.minute())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_clips_are_known_by_their_mark_or_their_name() {
        let marked = Library::parse(r#"{"clips":{"V/a.mp4":{"compressed":true}}}"#);
        let is = |name: &str| already_compressed(Path::new(name), &marked);
        assert!(is("V/a.mp4"));
        assert!(is("V/sc-game-20261019-10mb.mp4"));
        assert!(is("V/sc-game-20261019-trim-25mb-2.mp4"));
        assert!(!is("V/sc-game-20261019.mp4"));
        assert!(!is("V/sc-game-20261019-trim.mp4"));
        assert!(!is("V/my-2-clips.mp4"));
        assert!(!is("V/mb.mp4"));
    }

    #[test]
    fn games_are_named_as_simpleclip_names_them() {
        assert_eq!(game_of("sc-valorant-20261027-211500.mp4"), "Valorant");
        assert_eq!(
            game_of("sc-rainbow-six-20261027-211500-trim.mp4"),
            "Rainbow six"
        );
        assert_eq!(game_of("sc-apex-20261027-10mb.mp4"), "Apex");
        assert_eq!(game_of("sc-20261027-211500.mp4"), "Desktop");
        assert_eq!(game_of("my ace.mp4"), "Other");
        assert!(is_default_name("sc-apex-1.mp4") && !is_default_name("my ace.mp4"));
    }

    #[test]
    fn a_big_preview_is_shrunk_until_it_fits() {
        let (w, h) = (1920usize, 1080usize);
        // Noise, which hardly compresses.
        let mut seed = 7u32;
        let pixels: Vec<u8> = (0..w * h * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as u8
            })
            .collect();
        let big = write_png(w, h, &pixels).unwrap();
        let small = fit_png(&big, 200 * 1024).unwrap();
        assert!(small.len() <= 200 * 1024);
        assert!(read_png(&small, 4000).unwrap().0 >= 96);
        assert_eq!(fit_png(&small, 200 * 1024).unwrap(), small);
        assert_eq!(fit_png(b"not a picture", 100), None);
    }

    #[test]
    fn local_clips_carry_their_bookmarks_notes_and_folder() {
        let dir = std::env::temp_dir().join(format!("sc-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("best")).unwrap();
        let clip = dir.join("best").join("sc-apex-1.mp4");
        std::fs::write(&clip, b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        let json = serde_json::json!({
            "bookmarks": [{"id": 3, "name": "Clutch", "color": [1, 2, 3]}],
            "clips": { clip.to_string_lossy(): {"bookmarks": [3, 99], "note": "nice"} }
        });
        let found = scan(
            &[dir.clone(), dir.clone()],
            &Library::parse(&json.to_string()),
        );
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].folder.as_str(), found[0].note.as_str()),
            ("best", "nice")
        );
        assert_eq!(
            found[0].tags,
            vec![Tag {
                name: "Clutch".into(),
                color: [1, 2, 3]
            }]
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
