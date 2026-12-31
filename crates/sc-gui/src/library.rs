use crate::dupes::{kind_of, Kind};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Bookmark {
    pub id: u32,
    pub name: String,
    pub color: [u8; 3],
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Default, Debug)]
pub struct ClipMeta {
    #[serde(default)]
    pub bookmarks: Vec<u32>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub trimmed: bool,
    #[serde(default)]
    pub compressed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Where a clip someone else sent came from, as an add-on told us.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

impl ClipMeta {
    fn is_empty(&self) -> bool {
        self.bookmarks.is_empty()
            && self.note.trim().is_empty()
            && !self.trimmed
            && !self.compressed
            && self.game.is_none()
            && self.tag.is_none()
            && self.from.is_none()
    }
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Library {
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    clips: HashMap<String, ClipMeta>,
    #[serde(default)]
    next_id: u32,
    #[serde(skip)]
    path: PathBuf,
    #[serde(skip)]
    dirty_since: Option<Instant>,
    /// Goes up with every change, so what was worked out from it can be kept.
    #[serde(skip)]
    pub revision: u64,
    /// The file is there but could not be read, so it must not be replaced.
    #[serde(skip)]
    locked: bool,
    #[serde(skip)]
    failed_at: u64,
    /// Something to tell the person about the file, once.
    #[serde(skip)]
    pub problem: Option<String>,
}

/// How a file of yours was read.
#[derive(Debug, PartialEq)]
pub enum Read<T> {
    Fine(T),
    Missing,
    /// It was damaged and moved aside. Holds the last good copy, if any.
    Damaged(Option<T>),
    Locked,
}

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(end);
    PathBuf::from(name)
}

/// Reads a JSON file that holds things only the person can make again. A
/// damaged one is kept as `.bad`, and `.bak` is the last one that read well.
pub fn read_file<T: DeserializeOwned>(path: &Path) -> Read<T> {
    let mut tries = 0;
    let bytes = loop {
        match std::fs::read(path) {
            Ok(b) => break b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Missing,
            Err(_) if tries < 5 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(_) => return Read::Locked,
        }
    };
    let bak = beside(path, ".bak");
    if let Ok(v) = serde_json::from_slice(&bytes) {
        let _ = std::fs::write(&bak, &bytes);
        return Read::Fine(v);
    }
    let bad = (1..)
        .map(|n| match n {
            1 => beside(path, ".bad"),
            n => beside(path, &format!(".bad{n}")),
        })
        .find(|p| !p.exists())
        .unwrap();
    if std::fs::rename(path, bad).is_err() {
        return Read::Locked;
    }
    let last = std::fs::read(&bak)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    if last.is_some() {
        let _ = std::fs::copy(&bak, path);
    }
    Read::Damaged(last)
}

/// Written beside it and moved into place, so it is never left half written.
pub fn write_file<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(&tmp, path)
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

impl Library {
    pub fn default_path() -> PathBuf {
        if let Some(p) = std::env::var_os("SC_LIBRARY") {
            return PathBuf::from(p);
        }
        sc_core::paths::dirs()
            .map(|d| d.data_dir().join("library.json"))
            .unwrap_or_else(|| PathBuf::from("library.json"))
    }

    pub fn load() -> Self {
        Self::load_from(Self::default_path())
    }

    pub fn load_from(path: PathBuf) -> Self {
        let got = read_file(&path);
        let (mut locked, mut problem) = (false, None);
        let mut lib: Library = match got {
            Read::Fine(lib) => lib,
            Read::Missing => Library::default(),
            Read::Damaged(Some(lib)) => {
                problem = Some(
                    "The file with your notes and bookmarks was damaged. \
                     The last good copy is back, so only recent changes may be missing."
                        .to_string(),
                );
                lib
            }
            Read::Damaged(None) => {
                problem = Some(format!(
                    "The file with your notes and bookmarks was damaged and there was no copy. \
                     It was kept in {}.",
                    path.parent().unwrap_or(&path).display()
                ));
                Library::default()
            }
            Read::Locked => {
                locked = true;
                problem = Some(
                    "Your notes and bookmarks can’t be read right now, and new ones won’t be \
                     saved. Close SimpleClip and open it again."
                        .to_string(),
                );
                Library::default()
            }
        };
        lib.path = path;
        lib.locked = locked;
        lib.problem = problem;
        lib
    }

    /// Writes the file if anything changed since it was read or written.
    pub fn save(&mut self) -> std::io::Result<()> {
        if self.dirty_since.is_none() || self.locked {
            return Ok(());
        }
        write_file(&self.path, self)?;
        self.dirty_since = None;
        Ok(())
    }

    fn touch(&mut self) {
        self.revision += 1;
        self.dirty_since.get_or_insert_with(Instant::now);
    }

    /// How long until a change is due to be saved. A save that failed is tried
    /// again less often.
    pub fn due_in(&self) -> Option<Duration> {
        let since = self.dirty_since.filter(|_| !self.locked)?;
        let wait = match self.failed_at == self.revision {
            true => Duration::from_secs(10),
            false => Duration::from_millis(500),
        };
        Some(wait.saturating_sub(since.elapsed()))
    }

    pub fn flush_if_due(&mut self) {
        if self.due_in().is_none_or(|left| !left.is_zero()) {
            return;
        }
        if let Err(e) = self.save() {
            let first = self.revision != self.failed_at;
            self.failed_at = self.revision;
            self.dirty_since = Some(Instant::now());
            if first {
                self.problem = Some(format!("Couldn’t save your notes and bookmarks: {e}"));
            }
        }
    }

    pub fn bookmark(&self, id: u32) -> Option<&Bookmark> {
        self.bookmarks.iter().find(|b| b.id == id)
    }

    pub fn add_bookmark(&mut self, name: &str, color: [u8; 3]) -> u32 {
        let id = self
            .bookmarks
            .iter()
            .map(|b| b.id)
            .max()
            .unwrap_or(0)
            .max(self.next_id)
            + 1;
        self.next_id = id;
        self.bookmarks.push(Bookmark {
            id,
            name: name.trim().to_string(),
            color,
        });
        self.touch();
        id
    }

    pub fn edit_bookmark(&mut self, id: u32, name: &str, color: [u8; 3]) {
        if let Some(b) = self.bookmarks.iter_mut().find(|b| b.id == id) {
            if b.name != name || b.color != color {
                b.name = name.to_string();
                b.color = color;
                self.touch();
            }
        }
    }

    pub fn delete_bookmark(&mut self, id: u32) {
        self.bookmarks.retain(|b| b.id != id);
        for m in self.clips.values_mut() {
            m.bookmarks.retain(|b| *b != id);
        }
        self.clips.retain(|_, m| !m.is_empty());
        self.touch();
    }

    pub fn bookmark_uses(&self, id: u32) -> usize {
        self.clips
            .values()
            .filter(|m| m.bookmarks.contains(&id))
            .count()
    }

    pub fn meta(&self, path: &Path) -> Option<&ClipMeta> {
        self.clips.get(&key(path))
    }

    pub fn bookmarks_of(&self, path: &Path) -> Vec<&Bookmark> {
        self.meta(path)
            .map(|m| {
                m.bookmarks
                    .iter()
                    .filter_map(|id| self.bookmark(*id))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn note(&self, path: &Path) -> &str {
        self.meta(path).map(|m| m.note.as_str()).unwrap_or("")
    }

    fn meta_mut(&mut self, path: &Path) -> &mut ClipMeta {
        self.touch();
        self.clips.entry(key(path)).or_default()
    }

    pub fn toggle_bookmark(&mut self, path: &Path, id: u32) {
        let m = self.meta_mut(path);
        if let Some(i) = m.bookmarks.iter().position(|b| *b == id) {
            m.bookmarks.remove(i);
        } else {
            m.bookmarks.push(id);
        }
        self.prune(path);
    }

    pub fn is_trimmed(&self, path: &Path) -> bool {
        self.meta(path).is_some_and(|m| m.trimmed) || kind_of(path) == Kind::Trimmed
    }

    pub fn is_compressed(&self, path: &Path) -> bool {
        self.meta(path).is_some_and(|m| m.compressed) || kind_of(path) == Kind::Compressed
    }

    pub fn game(&self, path: &Path) -> Option<&str> {
        self.meta(path).and_then(|m| m.game.as_deref())
    }

    pub fn set_game_if_unset(&mut self, path: &Path, game: &str) {
        if self.game(path).is_some() || game.is_empty() {
            return;
        }
        self.meta_mut(path).game = Some(game.to_string());
    }

    pub fn tag(&self, path: &Path) -> Option<&str> {
        self.meta(path).and_then(|m| m.tag.as_deref())
    }

    pub fn set_tag(&mut self, path: &Path, tag: &str) {
        if self.tag(path) != Some(tag) {
            self.meta_mut(path).tag = Some(tag.to_string());
        }
    }

    pub fn source(&self, path: &Path) -> Option<&str> {
        self.meta(path).and_then(|m| m.from.as_deref())
    }

    /// The first answer stays: it is where the clip came from.
    pub fn set_from_if_unset(&mut self, path: &Path, from: &str) {
        let from = from.trim();
        if from.is_empty() || self.source(path).is_some() {
            return;
        }
        self.meta_mut(path).from = Some(from.to_string());
    }

    pub fn set_trimmed(&mut self, path: &Path, trimmed: bool) {
        if self.meta(path).is_some_and(|m| m.trimmed) == trimmed {
            return;
        }
        self.meta_mut(path).trimmed = trimmed;
        self.prune(path);
    }

    pub fn set_compressed(&mut self, path: &Path, compressed: bool) {
        if self.meta(path).is_some_and(|m| m.compressed) == compressed {
            return;
        }
        self.meta_mut(path).compressed = compressed;
        self.prune(path);
    }

    pub fn set_note(&mut self, path: &Path, note: &str) {
        if self.note(path) == note {
            return;
        }
        self.meta_mut(path).note = note.to_string();
        self.prune(path);
    }

    fn prune(&mut self, path: &Path) {
        if self.clips.get(&key(path)).is_some_and(ClipMeta::is_empty) {
            self.clips.remove(&key(path));
        }
    }

    pub fn rekey(&mut self, old: &Path, new: &Path) {
        if let Some(m) = self.clips.remove(&key(old)) {
            self.clips.insert(key(new), m);
            self.touch();
        }
    }

    /// Gives a copy made from a clip what you wrote on the clip. What the copy
    /// already has stays.
    pub fn inherit(&mut self, from: &Path, to: &Path) {
        let Some(old) = self.meta(from).cloned().filter(|_| from != to) else {
            return;
        };
        let m = self.meta_mut(to);
        for id in old.bookmarks {
            if !m.bookmarks.contains(&id) {
                m.bookmarks.push(id);
            }
        }
        let note = old.note.trim();
        if m.note.trim().is_empty() {
            m.note = note.to_string();
        } else if !m.note.contains(note) {
            m.note = format!("{}\n{note}", m.note.trim_end());
        }
        m.game = m.game.take().or(old.game);
        m.tag = m.tag.take().or(old.tag);
        m.from = m.from.take().or(old.from);
        self.prune(to);
    }

    pub fn forget(&mut self, path: &Path) {
        if self.clips.remove(&key(path)).is_some() {
            self.touch();
        }
    }
}

pub fn clean_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let ends = |c: char| c == '.' || c.is_whitespace();
    let short: String = cleaned.trim_matches(ends).chars().take(120).collect();
    short.trim_end_matches(ends).to_string()
}

fn free_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let make = |n: u32| {
        let file = if n <= 1 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem} ({n}).{ext}")
        };
        dir.join(file)
    };
    (1..).map(make).find(|p| !p.exists()).unwrap()
}

pub fn rename_clip(path: &Path, new_stem: &str) -> Result<PathBuf, String> {
    let stem = clean_name(new_stem);
    if stem.is_empty() {
        return Err("Type a name first.".into());
    }
    let dir = path.parent().ok_or("That clip has no folder.")?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
    if path.file_stem().and_then(|s| s.to_str()) == Some(stem.as_str()) {
        return Ok(path.to_path_buf());
    }
    let old = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let target = if old.to_lowercase() == stem.to_lowercase() {
        // Windows would call the new name taken: it is this very file.
        dir.join(format!("{stem}.{ext}"))
    } else {
        free_path(dir, &stem, ext)
    };
    std::fs::rename(path, &target).map_err(|e| format!("Couldn’t rename: {e}"))?;
    Ok(target)
}

/// Moves a clip into a folder. To another drive it is a copy, which can take
/// a while, so call this off the UI thread.
pub fn move_clip(path: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    if path.parent() == Some(dest_dir) {
        return Ok(path.to_path_buf());
    }
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("Couldn’t create the folder: {e}"))?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
    let target = free_path(dest_dir, stem, ext);
    match std::fs::rename(path, &target) {
        Ok(()) => Ok(target),
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => copy_over(path, &target),
        Err(e) => Err(format!("Couldn’t move the clip: {e}")),
    }
}

/// Copies under another name first, so a copy that stops halfway never looks
/// like a clip and leaves nothing behind.
fn copy_over(path: &Path, target: &Path) -> Result<PathBuf, String> {
    let part = beside(target, ".part");
    let done = (|| {
        let size = std::fs::metadata(path)?.len();
        if std::fs::copy(path, &part)? != size {
            return Err(std::io::Error::other("the copy is incomplete"));
        }
        std::fs::rename(&part, target)?;
        std::fs::remove_file(path).inspect_err(|_| {
            let _ = std::fs::remove_file(target);
        })
    })();
    match done {
        Ok(()) => Ok(target.to_path_buf()),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(format!("Couldn’t move the clip: {e}"))
        }
    }
}

pub fn create_folder(root: &Path, name: &str) -> Result<PathBuf, String> {
    let clean = clean_name(name);
    if clean.is_empty() {
        return Err("Type a folder name first.".into());
    }
    let dir = root.join(&clean);
    if dir.exists() {
        return Err(format!(
            "A folder called \u{201C}{clean}\u{201D} already exists."
        ));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn’t create the folder: {e}"))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_starts_with_the_note_bookmarks_and_game() {
        let mut lib = Library::default();
        let (a, b, c) = (Path::new("a.mp4"), Path::new("b.mp4"), Path::new("c.mp4"));
        lib.inherit(a, b);
        assert!(lib.meta(b).is_none());
        let id = lib.add_bookmark("Clutch", COLORS[0]);
        lib.toggle_bookmark(a, id);
        lib.set_note(a, "the 1v4");
        lib.set_game_if_unset(a, "Apex");
        lib.set_trimmed(a, true);
        lib.inherit(a, b);
        assert_eq!((lib.note(b), lib.game(b)), ("the 1v4", Some("Apex")));
        assert_eq!(lib.bookmarks_of(b).len(), 1);
        assert!(!lib.is_trimmed(b));
        lib.set_game_if_unset(c, "Siege");
        lib.inherit(a, c);
        assert_eq!(lib.game(c), Some("Siege"));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sc-lib-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn where_a_clip_came_from_is_kept_and_never_replaced() {
        let dir = std::env::temp_dir().join(format!("sc-from-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("library.json");
        let clip = dir.join("a.mp4");
        let mut lib = Library::load_from(file.clone());
        lib.set_from_if_unset(&clip, "  ");
        assert!(lib.meta(&clip).is_none());
        lib.set_from_if_unset(&clip, "Marco");
        lib.set_from_if_unset(&clip, "someone else");
        assert_eq!(lib.source(&clip), Some("Marco"));
        lib.save().unwrap();
        assert_eq!(Library::load_from(file).source(&clip), Some("Marco"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_tag_stays_with_the_clip_and_survives_a_reload() {
        let dir = tmp("tag");
        let file = dir.join("lib.json");
        let mut lib = Library::load_from(file.clone());
        let (a, b) = (dir.join("a.mp4"), dir.join("b.mp4"));
        assert_eq!(lib.tag(&a), None);
        lib.set_tag(&a, "Clip that");
        lib.rekey(&a, &b);
        assert_eq!(lib.tag(&a), None);
        assert_eq!(lib.tag(&b), Some("Clip that"));
        lib.save().unwrap();
        assert_eq!(Library::load_from(file).tag(&b), Some("Clip that"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bookmarks_notes_and_rekey_roundtrip() {
        let dir = tmp("roundtrip");
        let file = dir.join("lib.json");
        let mut lib = Library::load_from(file.clone());
        let id = lib.add_bookmark("Clutch", COLORS[3]);
        let clip = dir.join("a.mp4");
        lib.toggle_bookmark(&clip, id);
        lib.set_note(&clip, "ace on B site");
        lib.save().unwrap();

        let mut back = Library::load_from(file);
        assert_eq!(back.bookmarks_of(&clip).len(), 1);
        assert_eq!(back.note(&clip), "ace on B site");

        let moved = dir.join("b.mp4");
        back.rekey(&clip, &moved);
        assert!(back.meta(&clip).is_none());
        assert_eq!(back.bookmarks_of(&moved)[0].name, "Clutch");
    }

    #[test]
    fn deleting_a_bookmark_clears_it_everywhere() {
        let mut lib = Library::default();
        let id = lib.add_bookmark("Fail", COLORS[0]);
        let p = Path::new("x.mp4");
        lib.toggle_bookmark(p, id);
        assert_eq!(lib.bookmark_uses(id), 1);
        lib.delete_bookmark(id);
        assert!(lib.bookmarks.is_empty());
        assert!(lib.meta(p).is_none());
    }

    #[test]
    fn empty_entries_are_pruned() {
        let mut lib = Library::default();
        let p = Path::new("x.mp4");
        lib.set_note(p, "hi");
        lib.set_note(p, "");
        assert!(lib.meta(p).is_none());
    }

    #[test]
    fn compressed_clips_are_flagged_and_recognised_by_name() {
        let mut lib = Library::default();
        let a = Path::new("V/a.mp4");
        assert!(!lib.is_compressed(a));
        lib.set_compressed(a, true);
        assert!(lib.is_compressed(a));
        lib.set_compressed(a, false);
        assert!(!lib.is_compressed(a));
        assert!(lib.is_compressed(Path::new("V/sc-game-20261019-10mb.mp4")));
        assert!(lib.is_compressed(Path::new("V/sc-game-20261019-trim-25mb-2.mp4")));
        assert!(!lib.is_compressed(Path::new("V/sc-game-20261019.mp4")));
        assert!(!lib.is_compressed(Path::new("V/my-2-clips.mp4")));
        assert!(!lib.is_compressed(Path::new("V/mb.mp4")));
    }

    #[test]
    fn trimmed_clips_are_flagged_and_recognised_by_name() {
        let mut lib = Library::default();
        let a = Path::new("V/a.mp4");
        assert!(!lib.is_trimmed(a));
        lib.set_trimmed(a, true);
        assert!(lib.is_trimmed(a));
        let b = Path::new("V/renamed.mp4");
        lib.rekey(a, b);
        assert!(lib.is_trimmed(b));
        assert!(lib.is_trimmed(Path::new("V/sc-game-20261019-trim.mp4")));
        assert!(lib.is_trimmed(Path::new("V/sc-game-20261019-trim2.mp4")));
        assert!(!lib.is_trimmed(Path::new("V/trimmer-time.mp4")));
        lib.set_trimmed(b, false);
        assert!(lib.meta(b).is_none());
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(clean_name("  my: clip?*  "), "my- clip--");
        assert_eq!(clean_name("..."), "");
        assert_eq!(clean_name("ok name"), "ok name");
        assert_eq!(clean_name("name . ."), "name");
        let long = format!("{}. more", "a".repeat(119));
        assert_eq!(clean_name(&long), "a".repeat(119));
    }

    #[test]
    fn rename_move_and_collisions() {
        let dir = tmp("files");
        let a = dir.join("a.mp4");
        std::fs::write(&a, b"1").unwrap();
        std::fs::write(dir.join("b.mp4"), b"2").unwrap();

        let renamed = rename_clip(&a, "b").unwrap();
        assert_eq!(renamed.file_name().unwrap(), "b (2).mp4");
        assert_eq!(std::fs::read(dir.join("b.mp4")).unwrap(), b"2");

        let folder = create_folder(&dir, "Best of").unwrap();
        assert!(create_folder(&dir, "Best of").is_err());
        let moved = move_clip(&renamed, &folder).unwrap();
        assert!(moved.exists() && !renamed.exists());
        assert!(rename_clip(&moved, "  ").is_err());
    }

    fn noted(file: &Path) -> Library {
        let mut lib = Library::load_from(file.to_path_buf());
        lib.set_note(Path::new("a.mp4"), "ace");
        lib.save().unwrap();
        Library::load_from(file.to_path_buf())
    }

    #[test]
    fn a_damaged_library_is_kept_and_the_last_good_one_comes_back() {
        let dir = tmp("damaged");
        let file = dir.join("library.json");
        let lib = noted(&file);
        assert!(lib.problem.is_none());
        std::fs::write(&file, b"{\"clips\": {\"a.mp4").unwrap();

        let mut lib = Library::load_from(file.clone());
        assert_eq!(lib.note(Path::new("a.mp4")), "ace");
        assert!(lib.problem.take().unwrap().contains("last good copy"));
        assert!(dir.join("library.json.bad").exists());

        lib.set_note(Path::new("b.mp4"), "new");
        lib.save().unwrap();
        assert_eq!(
            Library::load_from(file.clone()).note(Path::new("a.mp4")),
            "ace"
        );

        std::fs::write(&file, b"").unwrap();
        std::fs::remove_file(dir.join("library.json.bak")).unwrap();
        let lib = Library::load_from(file.clone());
        assert!(lib.problem.unwrap().contains("no copy"));
        assert!(dir.join("library.json.bad2").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_library_brought_back_is_still_there_the_next_time() {
        let dir = tmp("brought-back");
        let file = dir.join("library.json");
        noted(&file);
        std::fs::write(&file, b"{").unwrap();
        for _ in 0..2 {
            let mut lib = Library::load_from(file.clone());
            assert_eq!(lib.note(Path::new("a.mp4")), "ace");
            lib.save().unwrap();
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_library_that_cannot_be_read_is_never_written_over() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tmp("locked");
        let file = dir.join("library.json");
        noted(&file);
        let before = std::fs::read(&file).unwrap();
        let hold = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        let mut lib = Library::load_from(file.clone());
        drop(hold);
        assert!(lib.problem.is_some());
        lib.set_note(Path::new("b.mp4"), "new");
        lib.save().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_save_that_fails_is_said_once_and_not_tried_all_the_time() {
        let dir = tmp("cannot-save");
        std::fs::write(dir.join("file"), b"x").unwrap();
        let mut lib = Library::load_from(dir.join("file").join("library.json"));
        lib.problem = None;
        lib.locked = false;
        lib.set_note(Path::new("a.mp4"), "ace");
        std::thread::sleep(Duration::from_millis(520));
        lib.flush_if_due();
        assert!(lib.problem.take().unwrap().contains("Couldn’t save"));
        assert!(lib.due_in().unwrap() > Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_library_nobody_changed_is_not_written() {
        let dir = tmp("unchanged");
        let file = dir.join("library.json");
        Library::load_from(file.clone()).save().unwrap();
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_copy_takes_over_what_was_written_on_the_clip() {
        let mut lib = Library::default();
        let (a, b) = (Path::new("a.mp4"), Path::new("a-trim.mp4"));
        lib.inherit(a, b);
        assert!(lib.meta(b).is_none());
        let (fun, ace) = (
            lib.add_bookmark("Fun", COLORS[0]),
            lib.add_bookmark("Ace", COLORS[1]),
        );
        lib.toggle_bookmark(a, fun);
        lib.toggle_bookmark(a, ace);
        lib.set_note(a, "1v3");
        lib.set_game_if_unset(a, "Apex");
        lib.toggle_bookmark(b, ace);
        lib.set_note(b, "mine");
        lib.set_trimmed(b, true);
        lib.inherit(a, b);
        lib.inherit(a, b);
        let m = lib.meta(b).unwrap();
        assert_eq!(m.bookmarks, vec![ace, fun]);
        assert_eq!(m.note, "mine\n1v3");
        assert_eq!(m.game.as_deref(), Some("Apex"));
        assert!(m.trimmed);
        assert!(!lib.meta(a).unwrap().trimmed);
    }

    #[test]
    fn changing_only_the_case_of_a_name_works() {
        let dir = tmp("case");
        let a = dir.join("ace.mp4");
        std::fs::write(&a, b"1").unwrap();
        let new = rename_clip(&a, "Ace").unwrap();
        assert_eq!(new, dir.join("Ace.mp4"));
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["Ace.mp4"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_move_that_fails_halfway_leaves_the_clip_and_nothing_else() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tmp("copyover");
        let (a, to) = (dir.join("a.mp4"), dir.join("to"));
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(&a, b"clip").unwrap();
        let hold = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&a)
            .unwrap();
        assert!(copy_over(&a, &to.join("a.mp4")).is_err());
        assert!(a.exists());
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 0);
        drop(hold);
        let moved = copy_over(&a, &to.join("a.mp4")).unwrap();
        assert_eq!(std::fs::read(moved).unwrap(), b"clip");
        assert!(!a.exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
