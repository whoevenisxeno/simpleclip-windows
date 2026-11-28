//! Your clips on this PC, read the way SimpleClip reads them: the same
//! folders, game names, bookmarks, notes and previews. Nothing here writes to
//! SimpleClip's files.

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
            .or_else(|| {
                std::env::var_os("APPDATA").map(|d| {
                    PathBuf::from(d)
                        .join("SimpleClip")
                        .join("data")
                        .join("library.json")
                })
            });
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
        "{} {} {}",
        DAYS[day.weekday().number_days_from_monday() as usize],
        day.day(),
        MONTHS[day.month() as usize - 1],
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
