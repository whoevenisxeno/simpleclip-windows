use crate::update::{curl, is_newer, version_of};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub const CATALOG_URL: &str =
    "https://raw.githubusercontent.com/whoevenisxeno/simpleclip-windows/addons/catalog.json";
pub const CATALOG_API: &str =
    "https://api.github.com/repos/whoevenisxeno/simpleclip-windows/contents/catalog.json?ref=addons";
pub const PACKAGE_PREFIX: &str =
    "https://raw.githubusercontent.com/whoevenisxeno/simpleclip-windows/addons/packages/";
pub const MANIFEST: &str = "manifest.json";
pub const SETTINGS: &str = "settings.json";
pub const ENABLED: &str = "enabled";
/// What add-ons can rely on from this app. See docs/ADDONS.md.
pub const ADDON_API: u32 = 2;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub about: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub exe: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub min_app: String,
    pub background: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<Button>,
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "known_settings"
    )]
    pub settings: Vec<Setting>,
}

/// Keeps the settings this version understands. One made for a newer app must
/// not hide the whole add-on.
fn known_settings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Setting>, D::Error> {
    Ok(Vec::<Value>::deserialize(d)?
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect())
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Button {
    pub id: String,
    pub label: String,
    pub place: String,
    pub icon: String,
    pub hint: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ask: Vec<Ask>,
    #[serde(skip_serializing_if = "is_zero")]
    pub wait: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub busy: String,
    /// A clip button that also works on several selected clips at once. Each
    /// is passed as its own `--clip`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub multi: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ask {
    pub key: String,
    pub label: String,
    pub hint: String,
    pub max: u32,
}

pub const BUTTON_WAIT: u32 = 15;
pub const BUTTON_WAIT_MAX: u32 = 900;

impl Button {
    pub fn wait_secs(&self) -> u32 {
        if self.wait == 0 {
            BUTTON_WAIT
        } else {
            self.wait.clamp(1, BUTTON_WAIT_MAX)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Setting {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub hint: String,
    #[serde(flatten)]
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Kind {
    Toggle {
        default: bool,
    },
    Choice {
        options: Vec<String>,
        default: String,
    },
    Number {
        min: i64,
        max: i64,
        default: i64,
        #[serde(default)]
        unit: String,
    },
    Text {
        default: String,
        #[serde(default)]
        max: usize,
    },
    Place {
        default: [f32; 2],
        #[serde(default)]
        preview: String,
    },
}

pub fn place_of(v: &Value) -> Option<[f32; 2]> {
    let a = v.as_array()?;
    let x = a.first()?.as_f64()? as f32;
    let y = a.get(1)?.as_f64()? as f32;
    (x.is_finite() && y.is_finite()).then(|| [x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)])
}

pub fn text_of(v: Option<&Value>, default: &str, max: usize) -> String {
    let cleaned: String = v
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let words = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = if max > 0 {
        words.chars().take(max).collect()
    } else {
        words
    };
    let cut = cut.trim().to_string();
    if cut.is_empty() {
        default.to_string()
    } else {
        cut
    }
}

pub fn place_value(p: [f32; 2]) -> Value {
    let r = |f: f32| (f.clamp(0.0, 1.0) as f64 * 1000.0).round() / 1000.0;
    Value::from(vec![r(p[0]), r(p[1])])
}

impl Manifest {
    pub fn exe_name(&self) -> String {
        if self.exe.is_empty() {
            format!("sc-{}.exe", self.name)
        } else {
            self.exe.clone()
        }
    }

    pub fn legacy(&self) -> bool {
        self.exe.is_empty()
    }

    pub fn title(&self) -> String {
        if !self.title.is_empty() {
            return self.title.clone();
        }
        if self.name == "events" {
            return "Game events".into();
        }
        self.name.clone()
    }

    pub fn setting(&self, key: &str) -> Option<&Setting> {
        self.settings.iter().find(|s| s.key == key)
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub fn root() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("SC_ADDONS_DIR") {
        return Some(PathBuf::from(p));
    }
    crate::paths::dirs().map(|d| d.data_local_dir().join("addons"))
}

pub fn dir_of(root: &Path, id: &str) -> PathBuf {
    root.join(id)
}

pub fn staged_of(root: &Path, id: &str) -> PathBuf {
    root.join(format!("{id}.new"))
}

fn plain_file(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['/', '\\', ':'])
        && name != ".."
        && name.to_ascii_lowercase().ends_with(".exe")
}

pub fn part_of(root: &Path, entry: &Entry) -> PathBuf {
    root.join(format!("{}-{}.zip.part", entry.id, entry.version))
}

pub fn read_manifest(dir: &Path) -> Option<Manifest> {
    let text = std::fs::read_to_string(dir.join(MANIFEST)).ok()?;
    let m: Manifest = serde_json::from_str(&text).ok()?;
    if !valid_id(&m.name) || !plain_file(&m.exe_name()) || !dir.join(m.exe_name()).exists() {
        return None;
    }
    Some(m)
}

pub fn installed(root: &Path) -> Vec<(PathBuf, Manifest)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<(PathBuf, Manifest)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter_map(|p| {
            let name = p.file_name()?.to_str()?.to_string();
            let m = read_manifest(&p)?;
            (m.name == name).then_some((p, m))
        })
        .collect();
    out.sort_by(|a, b| a.1.name.cmp(&b.1.name));
    out
}

pub fn read_settings(dir: &Path) -> Map<String, Value> {
    std::fs::read_to_string(dir.join(SETTINGS))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub fn write_settings(dir: &Path, values: &Map<String, Value>) -> std::io::Result<()> {
    let tmp = dir.join("settings.json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_string_pretty(values).unwrap_or_default(),
    )?;
    std::fs::rename(&tmp, dir.join(SETTINGS))
}

pub fn is_enabled(values: &Map<String, Value>) -> bool {
    values.get(ENABLED).and_then(Value::as_bool).unwrap_or(true)
}

pub fn value(m: &Manifest, values: &Map<String, Value>, key: &str) -> Option<Value> {
    let s = m.setting(key)?;
    let got = values.get(key);
    Some(match &s.kind {
        Kind::Toggle { default } => Value::Bool(got.and_then(Value::as_bool).unwrap_or(*default)),
        Kind::Choice { options, default } => Value::String(
            got.and_then(Value::as_str)
                .filter(|v| options.iter().any(|o| o == v))
                .unwrap_or(default)
                .to_string(),
        ),
        Kind::Number {
            min, max, default, ..
        } => Value::from(
            got.and_then(Value::as_i64)
                .unwrap_or(*default)
                .clamp(*min, *max),
        ),
        Kind::Place { default, .. } => place_value(got.and_then(place_of).unwrap_or(*default)),
        Kind::Text { default, max } => Value::String(text_of(got, default, *max)),
    })
}

pub const STATUS: &str = "status.json";

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub line: String,
    pub updated: u64,
}

pub fn read_status(dir: &Path) -> Option<Status> {
    let text = std::fs::read_to_string(dir.join(STATUS)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_status(dir: &Path, line: &str) -> std::io::Result<()> {
    let s = Status {
        line: line.into(),
        updated: crate::addon::now_secs(),
    };
    let tmp = dir.join("status.json.tmp");
    std::fs::write(&tmp, serde_json::to_string(&s).unwrap_or_default())?;
    std::fs::rename(&tmp, dir.join(STATUS))
}

pub const CLIP_TAGS: &str = "clip-tags";

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipTag {
    pub path: PathBuf,
    pub tag: String,
}

pub fn tag_clip(root: &Path, path: &Path, tag: &str) -> std::io::Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = root.join(CLIP_TAGS);
    std::fs::create_dir_all(&dir)?;
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("{}-{}-{n}", crate::addon::now_secs(), std::process::id());
    let note = ClipTag {
        path: path.to_path_buf(),
        tag: tag.to_string(),
    };
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, serde_json::to_string(&note).unwrap_or_default())?;
    std::fs::rename(&tmp, dir.join(format!("{name}.json")))
}

pub fn take_clip_tags(root: &Path) -> Vec<ClipTag> {
    let Ok(entries) = std::fs::read_dir(root.join(CLIP_TAGS)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for path in entries.flatten().map(|e| e.path()) {
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let note = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<ClipTag>(&t).ok());
        if std::fs::remove_file(&path).is_ok() {
            out.extend(note.filter(|n| !n.tag.is_empty()));
        }
    }
    out
}

pub const SAVES: &str = "saves.json";
const SAVES_KEPT: usize = 20;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub path: PathBuf,
    pub start_ms: u64,
    pub end_ms: u64,
}

pub fn read_saves(root: &Path) -> Vec<Saved> {
    std::fs::read_to_string(root.join(SAVES))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn note_save(root: &Path, saved: Saved) -> std::io::Result<()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
    std::fs::create_dir_all(root)?;
    let mut list = read_saves(root);
    list.push(saved);
    let extra = list.len().saturating_sub(SAVES_KEPT);
    list.drain(..extra);
    let tmp = root.join("saves.json.tmp");
    std::fs::write(&tmp, serde_json::to_string(&list).unwrap_or_default())?;
    std::fs::rename(&tmp, root.join(SAVES))
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Catalog {
    pub addons: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub about: String,
    pub version: String,
    pub min_app: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

impl Entry {
    fn ok(&self) -> bool {
        valid_id(&self.id)
            && version_of(&self.version).is_ok()
            && self.url.starts_with(PACKAGE_PREFIX)
            && self.url.ends_with(".zip")
            && !self.url[PACKAGE_PREFIX.len()..].contains("..")
            && self.sha256.len() == 64
            && self.sha256.chars().all(|c| c.is_ascii_hexdigit())
    }

    pub fn fits(&self, app: &str) -> bool {
        self.min_app.is_empty() || !is_newer(&self.min_app, app)
    }
}

pub fn parse_catalog(bytes: &[u8]) -> Result<Catalog, String> {
    let mut c: Catalog = serde_json::from_slice(bytes)
        .map_err(|_| "the add-on list could not be read".to_string())?;
    c.addons.retain(Entry::ok);
    let mut seen = std::collections::HashSet::new();
    c.addons.retain(|e| seen.insert(e.id.clone()));
    Ok(c)
}

pub fn fetch_catalog() -> Result<Catalog, String> {
    if let Ok(local) = std::env::var("SC_CATALOG") {
        let bytes = std::fs::read(&local).map_err(|e| format!("couldn't read {local}: {e}"))?;
        return parse_catalog(&bytes);
    }
    curl(&["-H", "Accept: application/vnd.github.raw", CATALOG_API])
        .and_then(|b| parse_catalog(&b))
        .or_else(|_| curl(&[CATALOG_URL]).and_then(|b| parse_catalog(&b)))
}

pub fn needs_update(have: &Manifest, entry: &Entry) -> bool {
    have.legacy() || is_newer(&entry.version, &have.version)
}

pub fn sha256_of(path: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new("certutil");
    cmd.arg("-hashfile").arg(path).arg("SHA256");
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim().replace(' ', ""))
        .find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|l| l.to_ascii_lowercase())
}

pub fn download(entry: &Entry, dest: &Path) -> Result<(), String> {
    let local = std::env::var("SC_ADDON_SOURCE").ok().map(PathBuf::from);
    match local {
        Some(dir) => {
            let name = entry.url.rsplit('/').next().unwrap_or_default();
            std::fs::copy(dir.join(name), dest)
                .map(|_| ())
                .map_err(|e| format!("couldn't copy the add-on: {e}"))?;
        }
        None => {
            let d = dest.to_string_lossy().to_string();
            curl(&["--max-time", "600", "-o", &d, &entry.url])?;
        }
    }
    match sha256_of(dest) {
        Some(h) if h.eq_ignore_ascii_case(&entry.sha256) => Ok(()),
        _ => {
            let _ = std::fs::remove_file(dest);
            Err("the download did not match its checksum, so it was not installed".into())
        }
    }
}

pub fn unpack(zip: &Path, stage: &Path, entry: &Entry) -> Result<Manifest, String> {
    let _ = std::fs::remove_dir_all(stage);
    std::fs::create_dir_all(stage).map_err(|e| format!("couldn't prepare the add-on: {e}"))?;
    let mut cmd = std::process::Command::new("tar");
    cmd.arg("-xf").arg(zip).arg("-C").arg(stage);
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000);
    let ok = cmd.status().map(|s| s.success()).unwrap_or(false);
    let m = ok.then(|| read_manifest(stage)).flatten();
    match m {
        Some(m) if m.name == entry.id && m.version == entry.version => Ok(m),
        _ => {
            let _ = std::fs::remove_dir_all(stage);
            Err("the add-on package was incomplete, so it was not installed".into())
        }
    }
}

pub fn stage(root: &Path, entry: &Entry) -> Result<Manifest, String> {
    std::fs::create_dir_all(root).map_err(|e| format!("couldn't prepare the add-on: {e}"))?;
    let zip = part_of(root, entry);
    download(entry, &zip)?;
    let part = root.join(format!("{}.part", entry.id));
    let result = unpack(&zip, &part, entry);
    let _ = std::fs::remove_file(&zip);
    let m = result?;
    let new = staged_of(root, &entry.id);
    let _ = std::fs::remove_dir_all(&new);
    if let Err(e) = std::fs::rename(&part, &new) {
        let _ = std::fs::remove_dir_all(&part);
        return Err(format!("couldn't prepare the add-on: {e}"));
    }
    Ok(m)
}

fn staged_manifest(root: &Path, id: &str) -> Option<Manifest> {
    read_manifest(&staged_of(root, id)).filter(|m| m.name == id)
}

pub fn has_staged(root: &Path, id: &str) -> bool {
    staged_manifest(root, id).is_some()
}

pub fn apply(root: &Path, id: &str) -> Result<bool, String> {
    let new = staged_of(root, id);
    if !new.exists() {
        return Ok(false);
    }
    if staged_manifest(root, id).is_none() {
        let _ = std::fs::remove_dir_all(&new);
        return Ok(false);
    }
    let live = dir_of(root, id);
    let old = root.join(format!("{id}.old"));
    if old.exists() {
        // An earlier update was cut short.
        if live.exists() {
            keep_data(&old, &live)
        } else {
            std::fs::rename(&old, &live)
        }
        .map_err(|e| format!("couldn't finish the last update: {e}"))?;
        let _ = std::fs::remove_dir_all(&old);
    }
    if live.exists() {
        std::fs::rename(&live, &old).map_err(|_| "the add-on is still running".to_string())?;
    }
    if let Err(e) = std::fs::rename(&new, &live) {
        let _ = std::fs::rename(&old, &live);
        return Err(format!("couldn't finish the update: {e}"));
    }
    if old.exists() && keep_data(&old, &live).is_ok() {
        let _ = std::fs::remove_dir_all(&old);
    }
    Ok(true)
}

/// Moves the settings, and all that the new version doesn't bring itself, out
/// of the old version's folder.
fn keep_data(old: &Path, live: &Path) -> std::io::Result<()> {
    if old.join(SETTINGS).exists() {
        std::fs::rename(old.join(SETTINGS), live.join(SETTINGS))?;
    }
    move_missing(old, live)
}

fn move_missing(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (mine, theirs) = (entry.path(), to.join(entry.file_name()));
        if !theirs.exists() {
            std::fs::rename(mine, theirs)?;
        } else if mine.is_dir() && theirs.is_dir() {
            move_missing(&mine, &theirs)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sc-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(dir: &Path, manifest: &str, exe: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(MANIFEST), manifest).unwrap();
        std::fs::write(dir.join(exe), b"x").unwrap();
    }

    fn entry(id: &str, version: &str) -> Entry {
        Entry {
            id: id.into(),
            version: version.into(),
            url: format!("{PACKAGE_PREFIX}{id}-{version}.zip"),
            sha256: "a".repeat(64),
            ..Default::default()
        }
    }

    #[test]
    fn a_setting_from_a_newer_app_is_skipped_not_fatal() {
        let m: Manifest = serde_json::from_str(
            r#"{"name":"x","version":"1.0.0","some_new_field":{"a":1},
               "buttons":[{"id":"p","label":"P","place":"a-new-place"}],
               "settings":[{"key":"a","label":"A","kind":"colour-wheel"},
                           {"key":"b","label":"B","kind":"toggle","default":true}]}"#,
        )
        .unwrap();
        assert_eq!(m.settings.len(), 1);
        assert_eq!(m.settings[0].key, "b");
        assert_eq!(m.buttons.len(), 1);
    }

    #[test]
    fn clip_tags_are_handed_over_once() {
        let root = temp("tags");
        assert!(take_clip_tags(&root).is_empty());
        tag_clip(&root, Path::new("a.mp4"), "Clip that").unwrap();
        tag_clip(&root, Path::new("b.mp4"), "Clip that").unwrap();
        std::fs::write(root.join(CLIP_TAGS).join("bad.json"), "nonsense").unwrap();
        std::fs::write(root.join(CLIP_TAGS).join("half.tmp"), "x").unwrap();
        let mut got = take_clip_tags(&root);
        got.sort_by(|x, y| x.path.cmp(&y.path));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].path, PathBuf::from("a.mp4"));
        assert_eq!(got[1].tag, "Clip that");
        assert!(take_clip_tags(&root).is_empty());
        assert!(root.join(CLIP_TAGS).join("half.tmp").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn saved_clips_are_listed_newest_last_and_only_the_last_few_are_kept() {
        let root = temp("saves");
        assert!(read_saves(&root).is_empty());
        for i in 0..25u64 {
            let s = Saved {
                path: PathBuf::from(format!("clip{i}.mp4")),
                start_ms: i * 1000,
                end_ms: i * 1000 + 500,
            };
            note_save(&root, s).unwrap();
        }
        let list = read_saves(&root);
        assert_eq!(list.len(), SAVES_KEPT);
        assert_eq!(list[0].path, PathBuf::from("clip5.mp4"));
        assert_eq!(list.last().unwrap().end_ms, 24_500);
        std::fs::write(root.join(SAVES), "nonsense").unwrap();
        assert!(read_saves(&root).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_old_events_manifest_still_reads_and_counts_as_outdated() {
        let dir = temp("legacy");
        let events = dir.join("events");
        put(
            &events,
            r#"{"name":"events","version":"6.9.0"}"#,
            "sc-events.exe",
        );
        let m = read_manifest(&events).unwrap();
        assert!(m.legacy());
        assert_eq!(m.title(), "Game events");
        assert!(needs_update(&m, &entry("events", "1.0.0")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_full_manifest_with_buttons_and_settings_reads() {
        let dir = temp("full");
        let voice = dir.join("voice");
        put(
            &voice,
            r#"{"name":"voice","version":"1.2.0","title":"Clip that","exe":"sc-voice.exe","background":true,
               "buttons":[{"id":"spin","label":"Spin","place":"home","icon":"dice"}],
               "settings":[{"key":"phrase","label":"Phrase","kind":"choice","options":["clip that","save that"],"default":"clip that"},
                           {"key":"beep","label":"Beep","kind":"toggle","default":true},
                           {"key":"secs","label":"Length","kind":"number","min":5,"max":120,"default":30,"unit":"s"}]}"#,
            "sc-voice.exe",
        );
        let m = read_manifest(&voice).unwrap();
        assert!(!m.legacy() && m.background);
        assert_eq!(m.buttons[0].place, "home");
        let mut v = Map::new();
        assert_eq!(value(&m, &v, "phrase"), Some(Value::from("clip that")));
        v.insert("phrase".into(), Value::from("nonsense"));
        v.insert("secs".into(), Value::from(500));
        v.insert("beep".into(), Value::from(false));
        assert_eq!(value(&m, &v, "phrase"), Some(Value::from("clip that")));
        assert_eq!(value(&m, &v, "secs"), Some(Value::from(120)));
        assert_eq!(value(&m, &v, "beep"), Some(Value::from(false)));
        assert_eq!(value(&m, &v, "missing"), None);
        assert_eq!(installed(&dir).len(), 1);
        assert!(!needs_update(&m, &entry("voice", "1.2.0")));
        assert!(needs_update(&m, &entry("voice", "1.10.0")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folders_that_do_not_match_their_manifest_are_ignored() {
        let dir = temp("mismatch");
        put(
            &dir.join("voice"),
            r#"{"name":"events","version":"1.0.0","exe":"a.exe"}"#,
            "a.exe",
        );
        put(
            &dir.join("voice.new"),
            r#"{"name":"voice","version":"1.0.0","exe":"a.exe"}"#,
            "a.exe",
        );
        put(
            &dir.join("Bad Name"),
            r#"{"name":"Bad Name","version":"1.0.0","exe":"a.exe"}"#,
            "a.exe",
        );
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        assert!(installed(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_round_trip_and_enabled_defaults_on() {
        let dir = temp("settings");
        assert!(is_enabled(&read_settings(&dir)));
        let mut v = Map::new();
        v.insert(ENABLED.into(), Value::Bool(false));
        write_settings(&dir, &v).unwrap();
        assert!(!is_enabled(&read_settings(&dir)));
        std::fs::write(dir.join(SETTINGS), "{broken").unwrap();
        assert!(read_settings(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_catalog_keeps_only_safe_entries() {
        let good = entry("voice", "1.0.0");
        let mut elsewhere = entry("roulette", "1.0.0");
        elsewhere.url = "https://evil.example/roulette.zip".into();
        let mut no_hash = entry("x", "1.0.0");
        no_hash.sha256 = "abc".into();
        let mut sneaky = entry("y", "1.0.0");
        sneaky.url = format!("{PACKAGE_PREFIX}../../main/y.zip");
        let mut bad_id = entry("z", "1.0.0");
        bad_id.id = "../z".into();
        let mut climbing = entry("w", "1.0.0");
        climbing.version = "1/../../../w".into();
        let dup = entry("voice", "9.0.0");
        let json = serde_json::to_vec(&Catalog {
            addons: vec![
                good.clone(),
                elsewhere,
                no_hash,
                sneaky,
                bad_id,
                climbing,
                dup,
            ],
        })
        .unwrap();
        let c = parse_catalog(&json).unwrap();
        assert_eq!(c.addons, vec![good]);
        assert!(parse_catalog(b"<html>").is_err());
        assert_eq!(parse_catalog(b"{}").unwrap().addons.len(), 0);
    }

    #[test]
    fn an_add_on_needing_a_newer_app_does_not_fit() {
        let mut e = entry("voice", "1.0.0");
        assert!(e.fits("6.9.0"));
        e.min_app = "6.10.0".into();
        assert!(!e.fits("6.9.0"));
        assert!(e.fits("6.10.0"));
        assert!(e.fits("7.0.0"));
    }

    #[test]
    fn applying_a_staged_update_swaps_folders_and_keeps_settings() {
        let dir = temp("apply");
        put(
            &dir.join("voice"),
            r#"{"name":"voice","version":"1.0.0","exe":"v.exe"}"#,
            "v.exe",
        );
        let mut v = Map::new();
        v.insert("phrase".into(), Value::from("save that"));
        write_settings(&dir.join("voice"), &v).unwrap();
        assert_eq!(apply(&dir, "voice"), Ok(false));
        put(
            &staged_of(&dir, "voice"),
            r#"{"name":"voice","version":"1.1.0","exe":"v.exe"}"#,
            "v.exe",
        );
        assert!(has_staged(&dir, "voice"));
        assert_eq!(apply(&dir, "voice"), Ok(true));
        assert_eq!(read_manifest(&dir.join("voice")).unwrap().version, "1.1.0");
        assert_eq!(read_settings(&dir.join("voice")), v);
        assert!(!staged_of(&dir, "voice").exists());
        assert!(!dir.join("voice.old").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_an_add_on_stored_survives_an_update_even_one_cut_short() {
        let dir = temp("data");
        let (live, old) = (dir.join("voice"), dir.join("voice.old"));
        let manifest = |v: &str| format!(r#"{{"name":"voice","version":"{v}","exe":"v.exe"}}"#);
        let update = |v: &str| {
            let new = staged_of(&dir, "voice");
            put(&new, &manifest(v), "v.exe");
            std::fs::create_dir_all(new.join("model")).unwrap();
            std::fs::write(new.join("model/words.txt"), v).unwrap();
            assert_eq!(apply(&dir, "voice"), Ok(true));
            assert_eq!(read_manifest(&live).unwrap().version, v);
            assert!(!old.exists());
        };
        let read = |name: &str| std::fs::read_to_string(live.join(name)).unwrap_or_default();
        put(&live, &manifest("1.0.0"), "v.exe");
        std::fs::create_dir_all(live.join("model")).unwrap();
        for name in ["model/big.bin", "model/words.txt", "notes.json", SETTINGS] {
            std::fs::write(live.join(name), "mine").unwrap();
        }
        let kept = || {
            for name in ["model/big.bin", "notes.json", SETTINGS] {
                assert_eq!(read(name), "mine", "{name}");
            }
        };
        update("1.1.0");
        kept();
        assert_eq!(read("model/words.txt"), "1.1.0");

        std::fs::rename(&live, &old).unwrap();
        update("1.2.0");
        kept();

        std::fs::rename(&live, &old).unwrap();
        put(&live, &manifest("1.3.0"), "v.exe");
        update("1.4.0");
        kept();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_noted_at_the_same_moment_are_all_kept() {
        let root = temp("saves-together");
        let savers: Vec<_> = (0..SAVES_KEPT)
            .map(|i| {
                let root = root.clone();
                std::thread::spawn(move || {
                    let path = PathBuf::from(format!("{i}.mp4"));
                    note_save(
                        &root,
                        Saved {
                            path,
                            ..Default::default()
                        },
                    )
                })
            })
            .collect();
        for s in savers {
            s.join().unwrap().unwrap();
        }
        assert_eq!(read_saves(&root).len(), SAVES_KEPT);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_local_package_installs_end_to_end_and_a_tampered_one_does_not() {
        let dir = temp("stage");
        let src = dir.join("src");
        put(
            &src,
            r#"{"name":"voice","version":"1.0.0","exe":"v.exe"}"#,
            "v.exe",
        );
        let pkgs = dir.join("pkgs");
        std::fs::create_dir_all(&pkgs).unwrap();
        let zip = pkgs.join("voice-1.0.0.zip");
        let mut cmd = std::process::Command::new("tar");
        cmd.args(["-a", "-c", "-f"])
            .arg(&zip)
            .arg("-C")
            .arg(&src)
            .args([MANIFEST, "v.exe"]);
        assert!(cmd.status().unwrap().success());
        let mut e = entry("voice", "1.0.0");
        e.sha256 = sha256_of(&zip).unwrap();
        std::env::set_var("SC_ADDON_SOURCE", &pkgs);
        let root = dir.join("root");
        let m = stage(&root, &e).unwrap();
        assert_eq!(m.version, "1.0.0");
        assert_eq!(apply(&root, "voice"), Ok(true));
        assert_eq!(installed(&root).len(), 1);
        e.sha256 = "b".repeat(64);
        assert!(stage(&root, &e).unwrap_err().contains("checksum"));
        e.sha256 = sha256_of(&zip).unwrap();
        e.version = "2.0.0".into();
        std::fs::copy(&zip, pkgs.join("voice-2.0.0.zip")).unwrap();
        e.url = format!("{PACKAGE_PREFIX}voice-2.0.0.zip");
        assert!(stage(&root, &e).unwrap_err().contains("incomplete"));
        std::env::remove_var("SC_ADDON_SOURCE");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_manifest_pointing_outside_its_folder_is_refused() {
        let dir = temp("escape");
        let a = dir.join("a");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(dir.join("x.exe"), b"x").unwrap();
        std::fs::write(
            a.join(MANIFEST),
            r#"{"name":"a","version":"1.0.0","exe":"..\\x.exe"}"#,
        )
        .unwrap();
        assert!(read_manifest(&a).is_none());
        std::fs::write(a.join("run.bat"), b"x").unwrap();
        std::fs::write(
            a.join(MANIFEST),
            r#"{"name":"a","version":"1.0.0","exe":"run.bat"}"#,
        )
        .unwrap();
        assert!(read_manifest(&a).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_staged_folder_for_another_add_on_is_thrown_away() {
        let dir = temp("wrong-stage");
        put(
            &staged_of(&dir, "voice"),
            r#"{"name":"events","version":"9.0.0","exe":"v.exe"}"#,
            "v.exe",
        );
        assert!(!has_staged(&dir, "voice"));
        assert_eq!(apply(&dir, "voice"), Ok(false));
        assert!(!staged_of(&dir, "voice").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "reaches GitHub"]
    fn the_published_catalog_reads_from_the_api_and_the_mirror() {
        let api = curl(&["-H", "Accept: application/vnd.github.raw", CATALOG_API]).unwrap();
        let raw = curl(&[CATALOG_URL]).unwrap();
        assert!(!parse_catalog(&api).unwrap().addons.is_empty());
        assert!(!parse_catalog(&raw).unwrap().addons.is_empty());
        assert!(!fetch_catalog().unwrap().addons.is_empty());
    }

    #[test]
    fn a_text_setting_is_tidied_cut_and_falls_back() {
        let m: Manifest = serde_json::from_str(
            r#"{"name":"voice","version":"1.2.0","settings":[
                {"key":"phrase","label":"Phrase","kind":"text","default":"simple clip that","max":12}]}"#,
        )
        .unwrap();
        assert!(matches!(&m.settings[0].kind, Kind::Text { max: 12, .. }));
        let get = |v: Value| {
            let map = Map::from_iter([("phrase".to_string(), v)]);
            value(&m, &map, "phrase").unwrap()
        };
        assert_eq!(
            value(&m, &Map::new(), "phrase"),
            Some(Value::from("simple clip that"))
        );
        assert_eq!(
            get(Value::from("  clip   it\tnow ")),
            Value::from("clip it now")
        );
        assert_eq!(
            get(Value::from("abcdefghijk lmnop")),
            Value::from("abcdefghijk")
        );
        assert_eq!(get(Value::from("   ")), Value::from("simple clip that"));
        assert_eq!(get(Value::from(5)), Value::from("simple clip that"));
    }

    #[test]
    fn a_place_setting_reads_clamps_and_falls_back() {
        let m: Manifest = serde_json::from_str(
            r#"{"name":"keys","version":"1.0.0","settings":[
                {"key":"where","label":"Position","kind":"place","default":[0.03,0.75],"preview":"preview.png"}]}"#,
        )
        .unwrap();
        assert!(matches!(
            &m.settings[0].kind,
            Kind::Place { preview, .. } if preview == "preview.png"
        ));
        let mut v = Map::new();
        assert_eq!(
            value(&m, &v, "where"),
            Some(serde_json::json!([0.03, 0.75]))
        );
        v.insert("where".into(), serde_json::json!([1.7, -0.2]));
        assert_eq!(value(&m, &v, "where"), Some(serde_json::json!([1.0, 0.0])));
        v.insert("where".into(), serde_json::json!("left"));
        assert_eq!(
            value(&m, &v, "where"),
            Some(serde_json::json!([0.03, 0.75]))
        );
        assert_eq!(place_of(&place_value([0.12345, 0.5])), Some([0.123, 0.5]));
    }
}
