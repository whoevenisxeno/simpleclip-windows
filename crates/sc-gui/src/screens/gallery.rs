use crate::app::{ScApp, Screen, ToastKind};
use crate::screens::sheet;
use crate::theme::{self, icon, mix, pal_ui};
use crate::widgets;
use egui::{
    pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Rounding, Sense, Ui,
};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf, Prefix};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, PartialEq)]
pub struct Clip {
    pub path: PathBuf,
    pub name: String,
    pub modified: SystemTime,
    pub bytes: u64,
    pub is_image: bool,
    pub game: String,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum ViewKind {
    #[default]
    Originals,
    Edited,
    Compressed,
    All,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum GroupBy {
    #[default]
    Game,
    Date,
    Folder,
    Bookmark,
}

pub const SPOT_FOR: Duration = Duration::from_millis(4200);

pub struct Spot {
    pub path: PathBuf,
    pub at: Instant,
    pub scrolled: bool,
}

/// What is in the clip folders.
#[derive(Default, Clone, PartialEq)]
struct Found {
    clips: Vec<Clip>,
    folders: Vec<PathBuf>,
    /// The main folder is on a drive that isn't there, or can't be opened.
    lost: bool,
}

/// Looks through the folders on its own thread and speaks up when something
/// changed.
struct Scanner {
    ask: crossbeam_channel::Sender<(u64, Vec<PathBuf>)>,
    got: crossbeam_channel::Receiver<(u64, Found)>,
    every_ms: Arc<AtomicU64>,
}

impl Scanner {
    fn start(ctx: egui::Context) -> Self {
        let (ask, asked) = crossbeam_channel::unbounded::<(u64, Vec<PathBuf>)>();
        let (tx, got) = crossbeam_channel::unbounded();
        let every_ms = Arc::new(AtomicU64::new(LOOK_EVERY_MS));
        let wait = every_ms.clone();
        std::thread::spawn(move || {
            let Ok((mut nth, mut dirs)) = asked.recv() else {
                return;
            };
            let mut told = (0, Found::default());
            loop {
                while let Ok(newer) = asked.try_recv() {
                    (nth, dirs) = newer;
                }
                let now = (nth, look(&dirs));
                if now != told {
                    told = now;
                    if tx.send(told.clone()).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
                match asked.recv_timeout(Duration::from_millis(wait.load(Ordering::Relaxed))) {
                    Ok(newer) => (nth, dirs) = newer,
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Self { ask, got, every_ms }
    }
}

const LOOK_EVERY_MS: u64 = 3_000;
const LOOK_AWAY_MS: u64 = 10_000;
const LOOK_HIDDEN_MS: u64 = 3_600_000;

struct Moving {
    from: PathBuf,
    dest: PathBuf,
    made: bool,
    since: Instant,
    told: bool,
    rx: crossbeam_channel::Receiver<Result<PathBuf, String>>,
}

#[derive(Default)]
pub struct Cache {
    pub opened: Option<PathBuf>,
    clips: Rc<Vec<Clip>>,
    folders: Vec<PathBuf>,
    lost: bool,
    dirs: Vec<PathBuf>,
    scanner: Option<Scanner>,
    /// Counts the questions put to the scanner. Answers to older ones are
    /// from before something was deleted, renamed or moved.
    asked: u64,
    stale: bool,
    loaded: bool,
    version: u64,
    summary: Option<(SummaryKey, Rc<Summary>)>,
    shown: Option<(ViewKey, Rc<View>)>,
    rows: Rows,
    moving: Vec<Moving>,
    /// A clip on a drive without a Recycle Bin, waiting for a yes or no.
    pub no_bin: Option<PathBuf>,
    search: String,
    kind: ViewKind,
    group: GroupBy,
    only: Option<String>,
    spot: Option<Spot>,
    /// Clips picked with Ctrl or Shift, for an add-on that takes several.
    picked: std::collections::BTreeSet<PathBuf>,
}

impl Cache {
    pub fn rescan(&mut self) {
        self.stale = true;
    }

    pub fn reset_view(&mut self) {
        self.kind = ViewKind::Originals;
        self.group = GroupBy::Game;
        self.only = None;
        self.search.clear();
    }

    pub fn show_trimmed(&mut self) {
        self.kind = ViewKind::Edited;
        self.only = None;
    }

    pub fn show_compressed(&mut self) {
        self.kind = ViewKind::Compressed;
        self.only = None;
    }

    /// A clip by its path. One made a moment ago may not be in the list yet.
    pub fn find(&self, path: &Path) -> Option<Clip> {
        self.clips
            .iter()
            .find(|c| c.path.as_os_str() == path.as_os_str())
            .cloned()
            .or_else(|| clip_of(path.to_path_buf(), &path.metadata().ok()?))
    }

    pub fn folder_choices(&self, root: &Path) -> Vec<PathBuf> {
        let mut v = vec![root.to_path_buf()];
        v.extend(self.folders.iter().cloned());
        v
    }

    pub fn all_paths(&self) -> Vec<PathBuf> {
        self.clips.iter().map(|c| c.path.clone()).collect()
    }

    pub fn show_by(&mut self, folder: bool) {
        self.group = if folder {
            GroupBy::Folder
        } else {
            GroupBy::Bookmark
        };
    }

    pub fn first_video(&self) -> Option<PathBuf> {
        self.clips
            .iter()
            .find(|c| !c.is_image)
            .map(|c| c.path.clone())
    }

    /// Whether a clip is on its way to another folder.
    pub fn moving(&self) -> bool {
        !self.moving.is_empty()
    }

    pub fn renamed(&mut self, old: &Path, new: &Path) {
        let mut clips = (*self.clips).clone();
        for c in clips.iter_mut().filter(|c| c.path == old) {
            c.path = new.to_path_buf();
            c.name = name_of(new);
        }
        self.show(clips);
    }

    fn removed(&mut self, path: &Path) {
        let mut clips = (*self.clips).clone();
        clips.retain(|c| c.path != path);
        self.show(clips);
    }

    /// Shows a change right away and has the folders looked at again.
    fn show(&mut self, clips: Vec<Clip>) {
        self.clips = Rc::new(clips);
        self.version += 1;
        self.rescan();
    }

    fn take(&mut self, found: Found) {
        self.clips = Rc::new(found.clips);
        self.folders = found.folders;
        self.lost = found.lost;
        self.loaded = true;
        self.version += 1;
    }

    /// Keeps the list in step with the folders. `wait` looks right here.
    pub fn tick(&mut self, ctx: &egui::Context, dirs: Vec<PathBuf>, wait: bool) {
        self.stale |= self.dirs != dirs;
        self.dirs = dirs;
        if wait {
            if std::mem::take(&mut self.stale) {
                let found = look(&self.dirs);
                self.take(found);
            }
            return;
        }
        let scanner = self
            .scanner
            .get_or_insert_with(|| Scanner::start(ctx.clone()));
        let (hidden, focused) = ctx.input(|i| (i.viewport().minimized == Some(true), i.focused));
        let every = match (hidden, focused) {
            (true, _) => LOOK_HIDDEN_MS,
            (_, false) => LOOK_AWAY_MS,
            _ => LOOK_EVERY_MS,
        };
        if every < scanner.every_ms.swap(every, Ordering::Relaxed) {
            self.stale = true;
        }
        if std::mem::take(&mut self.stale) {
            self.asked += 1;
            let _ = scanner.ask.send((self.asked, self.dirs.clone()));
        }
        let got: Vec<(u64, Found)> = scanner.got.try_iter().collect();
        for (nth, found) in got {
            if nth == self.asked {
                self.take(found);
            }
        }
    }
}

pub fn library_dirs(app: &ScApp) -> Vec<PathBuf> {
    let save = &app.cfg.save;
    let extra = save.trim_directory.iter().chain(&save.library_folders);
    // Screenshot mode shows made-up clips only.
    let usual = (!app.taking_shots()).then(usual_dir);
    merge_dirs(save.resolve_dir(), extra.chain(&usual))
}

/// Where clips go when no folder is chosen, and when the chosen one can't be
/// used.
fn usual_dir() -> PathBuf {
    sc_core::config::SaveSettings::default().resolve_dir()
}

pub fn merge_dirs<'a>(main: PathBuf, extra: impl IntoIterator<Item = &'a PathBuf>) -> Vec<PathBuf> {
    let mut rest: Vec<PathBuf> = Vec::new();
    for d in extra {
        if d.as_os_str().is_empty()
            || d.starts_with(&main)
            || rest.iter().any(|have| d.starts_with(have))
        {
            continue;
        }
        rest.retain(|have| !have.starts_with(d));
        rest.push(d.clone());
    }
    std::iter::once(main).chain(rest).collect()
}

/// Every video in the library, as last seen in the folders.
pub fn video_files(app: &mut ScApp) -> Vec<(PathBuf, u64)> {
    if loading(app) {
        let found = look(&app.gallery.dirs);
        app.gallery.take(found);
    }
    let clips = &app.gallery.clips;
    clips
        .iter()
        .filter(|c| !c.is_image)
        .map(|c| (c.path.clone(), c.bytes))
        .collect()
}

/// Whether a file is in a folder SimpleClip saves to. Other folders added to
/// the library hold your own things, also when one is inside the other.
fn is_own(save: &sc_core::config::SaveSettings, path: &Path) -> bool {
    let depth = |d: &Path| path.starts_with(d).then(|| d.components().count());
    let own = depth(&save.resolve_dir())
        .max(save.trim_directory.as_deref().and_then(depth))
        .max(depth(&usual_dir()));
    let other = save.library_folders.iter().filter_map(|d| depth(d)).max();
    own.is_some() && own >= other
}

/// Space taken by what SimpleClip saved. Extra folders added to the library
/// hold other things, so they are not counted.
pub fn own_bytes(app: &mut ScApp) -> u64 {
    summary(app).own_bytes
}

#[derive(PartialEq)]
struct SummaryKey {
    version: u64,
    revision: u64,
    day: time::Date,
    save: sc_core::config::SaveSettings,
}

/// What Home and the sidebar show, worked out once for every change.
pub struct Summary {
    pub originals: usize,
    edited: usize,
    compressed: usize,
    own_bytes: u64,
    pub recent: Vec<Clip>,
    pub stats: crate::stats::Stats,
}

const RECENT: usize = 4;

pub fn summary(app: &mut ScApp) -> Rc<Summary> {
    let key = SummaryKey {
        version: app.gallery.version,
        revision: app.library.revision,
        day: local(SystemTime::now()).date(),
        save: app.cfg.save.clone(),
    };
    if let Some((k, s)) = &app.gallery.summary {
        if *k == key {
            return s.clone();
        }
    }
    let (clips, lib) = (app.gallery.clips.clone(), &app.library);
    let mut s = Summary {
        originals: 0,
        edited: 0,
        compressed: 0,
        own_bytes: 0,
        recent: Vec::new(),
        stats: crate::stats::Stats::compute(&clips, lib, SystemTime::now(), local),
    };
    for c in clips.iter() {
        if is_own(&key.save, &c.path) {
            s.own_bytes += c.bytes;
        }
        match kind_of(lib, &c.path) {
            ViewKind::Compressed => s.compressed += 1,
            ViewKind::Edited => s.edited += 1,
            _ => {
                s.originals += 1;
                if s.recent.len() < RECENT {
                    let game = game(lib, c).to_string();
                    s.recent.push(Clip { game, ..c.clone() });
                }
            }
        }
    }
    let s = Rc::new(s);
    app.gallery.summary = Some((key, s.clone()));
    s
}

fn kind_of(lib: &crate::library::Library, path: &Path) -> ViewKind {
    if lib.is_compressed(path) {
        ViewKind::Compressed
    } else if lib.is_trimmed(path) {
        ViewKind::Edited
    } else {
        ViewKind::Originals
    }
}

/// The game a clip belongs to: what is known about it, else its file name.
pub fn game<'a>(lib: &'a crate::library::Library, c: &'a Clip) -> &'a str {
    match lib.game(&c.path) {
        Some(name) => sc_core::games::known(name).unwrap_or(name),
        None => &c.game,
    }
}

/// Whether clips taking `used` bytes are past a limit of `warn_at_gb`, where
/// zero means never warn.
pub fn over_limit(used: u64, warn_at_gb: u32) -> bool {
    warn_at_gb > 0 && used > u64::from(warn_at_gb) * 1_000_000_000
}

fn game_of(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if !(stem == "sc" || stem.starts_with("sc-")) {
        return "Other".to_string();
    }
    let mut program = crate::dupes::root_of(stem);
    while let Some((rest, last)) = program.rsplit_once('-') {
        if !last.bytes().all(|b| b.is_ascii_digit()) {
            break;
        }
        program = rest;
    }
    let program = program.strip_prefix("sc-").unwrap_or("");
    if program.is_empty() {
        return "Desktop".to_string();
    }
    if let Some(name) = sc_core::games::known(program) {
        return name.to_string();
    }
    let words = sc_core::games::without_build(program).replace('-', " ");
    let mut c = words.chars();
    c.next().map_or_else(String::new, |f| {
        f.to_uppercase().collect::<String>() + c.as_str()
    })
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("clip")
        .to_string()
}

fn clip_of(path: PathBuf, meta: &std::fs::Metadata) -> Option<Clip> {
    let ext = path.extension()?.to_str()?.to_lowercase();
    if !matches!(ext.as_str(), "mp4" | "mkv" | "png") {
        return None;
    }
    Some(Clip {
        game: game_of(&path),
        name: name_of(&path),
        modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        bytes: meta.len(),
        is_image: ext == "png",
        path,
    })
}

/// Everything in the clip folders, and the folders inside the main one.
fn look(dirs: &[PathBuf]) -> Found {
    let mut found = Found::default();
    for (i, dir) in dirs.iter().enumerate() {
        let opened = walk(dir, 0, &mut |path, meta| match meta {
            None if i == 0 => found.folders.push(path),
            None => {}
            Some(meta) => found.clips.extend(clip_of(path, &meta)),
        });
        if i == 0 {
            // A folder that was never made is only empty. A missing drive is not.
            found.lost = opened.is_err_and(|e| {
                e.kind() != std::io::ErrorKind::NotFound
                    || dir.ancestors().last().is_some_and(|root| !root.exists())
            });
        }
    }
    let mut seen = HashSet::new();
    found.clips.retain(|c| seen.insert(c.path.clone()));
    found
        .clips
        .sort_by(|a, b| (b.modified, &a.path).cmp(&(a.modified, &b.path)));
    found.folders.sort();
    found
}

/// Hands over every folder and file, with what Windows already said about
/// the files while listing them.
fn walk(
    dir: &Path,
    depth: u8,
    each: &mut dyn FnMut(PathBuf, Option<std::fs::Metadata>),
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)?.flatten() {
        // Deleted clips are kept here, in a library folder that is a whole drive.
        if entry.file_name().eq_ignore_ascii_case("$RECYCLE.BIN") {
            continue;
        }
        let path = entry.path();
        // A link says nothing about what it leads to.
        let meta = match entry.metadata() {
            Ok(m) if !m.file_type().is_symlink() => m,
            _ => match path.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            },
        };
        if !meta.is_dir() {
            each(path, Some(meta));
        } else {
            each(path.clone(), None);
            if depth < 3 {
                let _ = walk(&path, depth + 1, each);
            }
        }
    }
    Ok(())
}

pub fn folder_label(dir: &Path, root: &Path) -> String {
    if dir == root {
        return "Main folder".to_string();
    }
    match dir.strip_prefix(root) {
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(" / "),
        Err(_) => dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| dir.display().to_string()),
    }
}

fn local(t: SystemTime) -> time::OffsetDateTime {
    let utc = time::OffsetDateTime::from(t);
    time::UtcOffset::local_offset_at(utc)
        .map(|o| utc.to_offset(o))
        .unwrap_or(utc)
}

pub fn day_label(t: SystemTime) -> String {
    let l = local(t);
    let today = local(SystemTime::now());
    if l.date() == today.date() {
        return "Today".into();
    }
    if Some(l.date()) == today.date().previous_day() {
        return "Yesterday".into();
    }
    format!("{} {}", crate::stats::short_date(l.date()), l.year())
}

pub fn time_label(t: SystemTime) -> String {
    let l = local(t);
    format!("{:02}:{:02}", l.hour(), l.minute())
}

pub fn ago(t: SystemTime) -> String {
    let secs = SystemTime::now()
        .duration_since(t)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    match secs {
        0..=59 => "Just now".into(),
        60..=3599 => format!("{} min ago", secs / 60),
        _ => format!("{} {}", day_label(t), time_label(t)),
    }
}

pub fn size_label(bytes: u64) -> String {
    // Decimal units, as in Compress for Discord and Clip sharing.
    match bytes {
        0..=999_999 => format!("{:.0} KB", bytes as f64 / 1e3),
        1_000_000..=999_999_999 => format!("{:.0} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

pub fn spotlight(app: &mut ScApp, path: &Path) {
    app.gallery.kind = kind_of(&app.library, path);
    app.gallery.search.clear();
    app.gallery.only = None;
    if !app.gallery.clips.iter().any(|c| c.path == path) {
        app.gallery.rescan();
    }
    app.gallery.spot = Some(Spot {
        path: path.to_path_buf(),
        at: Instant::now(),
        scrolled: false,
    });
}

pub fn spot_glow(age: f32) -> f32 {
    let secs = SPOT_FOR.as_secs_f32();
    if !(0.0..secs).contains(&age) {
        return 0.0;
    }
    let rise = (age / 0.25).min(1.0);
    let fall = ((secs - age) / 0.8).min(1.0);
    let pulse = 0.75 + 0.25 * (age * std::f32::consts::TAU * 1.4).cos();
    rise * fall * pulse
}

fn spot_card(app: &mut ScApp, ui: &mut Ui, path: &Path, rect: egui::Rect) {
    let Some(spot) = app.gallery.spot.as_mut().filter(|s| s.path == path) else {
        return;
    };
    if !spot.scrolled {
        spot.scrolled = true;
        ui.scroll_to_rect(rect.expand(40.0), Some(Align::Center));
    }
    let age = spot.at.elapsed().as_secs_f32();
    let k = spot_glow(age);
    if k <= 0.0 {
        app.gallery.spot = None;
        return;
    }
    let hue = (age * 0.35).fract();
    let a = egui::ecolor::Hsva::new(hue, 0.85, 1.0, 1.0);
    let b = egui::ecolor::Hsva::new((hue + 0.33).fract(), 0.85, 1.0, 1.0);
    let painter = ui.painter().with_clip_rect(rect.expand(26.0));
    for step in 0..10 {
        let t = step as f32 / 9.0;
        let grow = 4.0 + t * 18.0;
        let ca: Color32 = a.into();
        let cb: Color32 = b.into();
        let c = mix(ca, cb, t);
        let fade = (1.0 - t) * (1.0 - t);
        painter.rect_stroke(
            rect.expand(grow),
            Rounding::same(10.0 + grow),
            egui::Stroke::new(2.2_f32, c.linear_multiply(k * 0.16 * fade)),
        );
    }
    let c: Color32 = a.into();
    painter.rect_stroke(
        rect.expand(3.0),
        Rounding::same(12.5),
        egui::Stroke::new(3.0_f32, c.linear_multiply(k)),
    );
    ui.ctx().request_repaint();
}

pub fn play(app: &mut ScApp, path: &Path) {
    app.gallery.opened = Some(path.to_path_buf());
    open_path(path);
}

pub fn open_path(path: &Path) {
    use std::os::windows::process::CommandExt;
    // Quoted by hand: Explorer takes a comma as the end of the name.
    let _ = std::process::Command::new("explorer")
        .raw_arg(format!("\"{}\"", path.display()))
        .spawn();
}

pub fn copy_file(path: &Path) -> Result<(), String> {
    let name = path.to_string_lossy().to_string();
    let _clip = clipboard_win::Clipboard::new_attempts(10)
        .map_err(|_| "the clipboard is busy, try again".to_string())?;
    clipboard_win::raw::set_file_list_with(&[name], clipboard_win::options::DoClear)
        .map_err(|e| format!("couldn’t copy the file: {e}"))
}

pub fn reveal(path: &Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn();
}

pub const NOT_DELETED: &str = "Couldn’t move it to the Recycle Bin. It was not deleted.";

/// Network folders and USB sticks have no Recycle Bin: Windows would delete
/// for good there.
fn has_bin(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
    const DRIVE_FIXED: u32 = 3;
    if let Some(Component::Prefix(p)) = path.components().next() {
        if matches!(p.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)) {
            return false;
        }
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut root = [0u16; 512];
    unsafe {
        GetVolumePathNameW(PCWSTR(wide.as_ptr()), &mut root).is_ok()
            && GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED
    }
}

/// Moves a file to the Recycle Bin. When that can't be done the file stays.
pub fn delete(path: &Path) -> bool {
    has_bin(path) && trash::delete(path).is_ok()
}

fn gone(app: &mut ScApp, path: &Path) {
    app.library.forget(path);
    app.thumbs.forget(path);
    app.gallery.removed(path);
}

/// Deletes one clip and says how it went, or asks first where there is no
/// Recycle Bin.
pub fn delete_clip(app: &mut ScApp, path: &Path) {
    if !path.exists() {
        app.gallery.rescan();
        app.toast("That clip is no longer there", ToastKind::Warn);
    } else if delete(path) {
        gone(app, path);
        app.toast("Moved to the Recycle Bin", ToastKind::Ok);
    } else if !has_bin(path) {
        app.gallery.no_bin = Some(path.to_path_buf());
    } else {
        app.toast(NOT_DELETED, ToastKind::Error);
    }
}

/// The question for a clip on a drive without a Recycle Bin.
pub fn ask_no_bin(app: &mut ScApp, ctx: &egui::Context) {
    let Some(path) = app.gallery.no_bin.clone() else {
        return;
    };
    let (mut go, mut keep) = (false, false);
    let away = sheet::modal(ctx, "no-recycle-bin", 420.0, |ui| {
        let p = pal_ui(ui);
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.label(
            RichText::new("This drive has no Recycle Bin")
                .font(FontId::new(20.0, theme::semibold()))
                .color(p.text),
        );
        widgets::secondary(
            ui,
            format!(
                "“{}” can only be deleted for good. It can’t be brought back.",
                name_of(&path)
            ),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            keep = widgets::quiet_button(ui, None, "Keep it").clicked();
            go = widgets::quiet_button(ui, Some(icon::DELETE), "Delete for good").clicked();
        });
    });
    if go {
        match std::fs::remove_file(&path) {
            Ok(()) => {
                gone(app, &path);
                app.toast("Deleted for good", ToastKind::Ok);
            }
            Err(e) => app.toast(format!("Couldn’t delete it: {e}"), ToastKind::Error),
        }
    }
    if go || keep || away {
        app.gallery.no_bin = None;
    }
}

/// Moves a clip to a folder. `made` says the folder was made for it just now.
pub fn move_to(app: &mut ScApp, path: &Path, dest: &Path, made: bool) {
    if app.gallery.moving.iter().any(|m| m.from == path) {
        return;
    }
    let (tx, rx) = crossbeam_channel::bounded(1);
    let ctx = app.thumbs.ctx.clone();
    let (from, to) = (path.to_path_buf(), dest.to_path_buf());
    std::thread::spawn(move || {
        let _ = tx.send(crate::library::move_clip(&from, &to));
        ctx.request_repaint();
    });
    app.gallery.moving.push(Moving {
        from: path.to_path_buf(),
        dest: dest.to_path_buf(),
        made,
        since: Instant::now(),
        told: false,
        rx,
    });
}

pub fn poll_moves(app: &mut ScApp, ctx: &egui::Context) {
    use crossbeam_channel::TryRecvError;
    let root = app.cfg.save.resolve_dir();
    for mut m in std::mem::take(&mut app.gallery.moving) {
        let got = match m.rx.try_recv() {
            Ok(got) => got,
            Err(TryRecvError::Empty) => {
                if !m.told {
                    match Duration::from_millis(400).checked_sub(m.since.elapsed()) {
                        Some(left) => ctx.request_repaint_after(left),
                        None => {
                            m.told = true;
                            app.toast("Moving the clip to another drive…", ToastKind::Warn);
                        }
                    }
                }
                app.gallery.moving.push(m);
                continue;
            }
            Err(TryRecvError::Disconnected) => Err("Couldn’t move the clip".to_string()),
        };
        match got {
            Ok(new) => {
                sheet::after_file_change(app, &m.from, &new);
                app.toast(
                    if m.made {
                        "Created the folder and moved the clip".to_string()
                    } else {
                        format!("Moved to {}", folder_label(&m.dest, &root))
                    },
                    ToastKind::Ok,
                );
            }
            Err(e) if m.made => app.toast(
                format!("The folder was made, but the clip is still where it was. {e}"),
                ToastKind::Error,
            ),
            Err(e) => app.toast(e, ToastKind::Error),
        }
    }
}

struct Group {
    label: String,
    color: Option<[u8; 3]>,
    folder: Option<PathBuf>,
    bytes: u64,
    items: Vec<usize>,
}

struct Chip {
    label: String,
    color: Option<[u8; 3]>,
    count: usize,
}

#[derive(PartialEq)]
struct ViewKey {
    version: u64,
    revision: u64,
    day: time::Date,
    root: PathBuf,
    kind: ViewKind,
    group: GroupBy,
    only: Option<String>,
    search: String,
}

/// The clips on the page, worked out once for every change. `items` point
/// into the list of clips.
struct View {
    count: usize,
    bytes: u64,
    chips: Vec<Chip>,
    groups: Vec<Group>,
}

fn keys_of(
    c: &Clip,
    by: GroupBy,
    root: &Path,
    lib: &crate::library::Library,
) -> Vec<(String, Option<[u8; 3]>)> {
    match by {
        GroupBy::Game => vec![(game(lib, c).to_string(), None)],
        GroupBy::Date => vec![(day_label(c.modified), None)],
        GroupBy::Folder => {
            let dir = c.path.parent().unwrap_or(root);
            vec![(folder_label(dir, root), None)]
        }
        GroupBy::Bookmark => {
            let marks = lib.bookmarks_of(&c.path);
            if marks.is_empty() {
                vec![("No bookmark".to_string(), None)]
            } else {
                marks
                    .iter()
                    .map(|b| (b.name.clone(), Some(b.color)))
                    .collect()
            }
        }
    }
}

fn build_groups(
    clips: &[Clip],
    picks: impl Iterator<Item = usize>,
    by: GroupBy,
    root: &Path,
    lib: &crate::library::Library,
    empty_folders: &[PathBuf],
) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for i in picks {
        for (label, color) in keys_of(&clips[i], by, root, lib) {
            let g = *at.entry(label.clone()).or_insert_with(|| {
                groups.push(Group {
                    label,
                    color,
                    folder: None,
                    bytes: 0,
                    items: Vec::new(),
                });
                groups.len() - 1
            });
            groups[g].items.push(i);
            groups[g].bytes += clips[i].bytes;
        }
    }
    match by {
        GroupBy::Folder => {
            groups.extend(empty_folders.iter().map(|f| Group {
                label: folder_label(f, root),
                color: None,
                folder: Some(f.clone()),
                bytes: 0,
                items: Vec::new(),
            }));
            groups.sort_by(|a, b| {
                (a.label != "Main folder", a.label.to_lowercase())
                    .cmp(&(b.label != "Main folder", b.label.to_lowercase()))
            });
        }
        GroupBy::Bookmark => {
            groups.sort_by_key(|g| {
                lib.bookmarks
                    .iter()
                    .position(|b| b.name == g.label)
                    .unwrap_or(usize::MAX)
            });
        }
        _ => {}
    }
    groups
}

fn matches(c: &Clip, needle: &str, lib: &crate::library::Library) -> bool {
    let has = |text: &str| text.to_lowercase().contains(needle);
    needle.is_empty()
        || has(&c.name)
        || has(game(lib, c))
        || lib.meta(&c.path).is_some_and(|m| {
            has(&m.note)
                || m.tag.as_deref().is_some_and(has)
                || m.from.as_deref().is_some_and(has)
                || lib.bookmarks_of(&c.path).iter().any(|b| has(&b.name))
        })
}

/// A folder made for one day, such as 2026-10-19. A year of those would fill
/// the page with chips.
fn is_day(label: &str) -> bool {
    let shape = |c: char| if c.is_ascii_digit() { '0' } else { c };
    label.chars().map(shape).eq("0000-00-00".chars())
}

fn current_view(app: &mut ScApp) -> Rc<View> {
    let g = &app.gallery;
    let key = ViewKey {
        version: g.version,
        revision: app.library.revision,
        day: local(SystemTime::now()).date(),
        root: app.cfg.save.resolve_dir(),
        kind: g.kind,
        group: g.group,
        only: g.only.clone(),
        search: g.search.trim().to_lowercase(),
    };
    if let Some((k, v)) = &g.shown {
        if *k == key {
            return v.clone();
        }
    }
    let (clips, lib, by, root) = (&g.clips, &app.library, g.group, &key.root);
    let in_kind: Vec<usize> = (0..clips.len())
        .filter(|i| g.kind == ViewKind::All || kind_of(lib, &clips[*i].path) == g.kind)
        .collect();
    let mut chips: Vec<Chip> = Vec::new();
    if by != GroupBy::Date {
        chips = build_groups(clips, in_kind.iter().copied(), by, root, lib, &[])
            .into_iter()
            .filter(|g| by != GroupBy::Folder || !is_day(&g.label))
            .map(|g| Chip {
                label: g.label,
                color: g.color,
                count: g.items.len(),
            })
            .collect();
        if by == GroupBy::Game {
            chips.sort_by_key(|c| std::cmp::Reverse(c.count));
        }
    }
    let picks = in_kind.iter().copied().filter(|i| {
        let c = &clips[*i];
        let in_category = key
            .only
            .as_ref()
            .is_none_or(|o| keys_of(c, by, root, lib).iter().any(|(k, _)| k == o));
        in_category && matches(c, &key.search, lib)
    });
    let mut empty = Vec::new();
    if by == GroupBy::Folder && key.search.is_empty() && key.only.is_none() {
        let used: HashSet<&Path> = clips.iter().flat_map(|c| c.path.ancestors()).collect();
        empty = g.folders.clone();
        empty.retain(|f| !used.contains(f.as_path()));
    }
    let view = Rc::new(View {
        count: in_kind.len(),
        bytes: in_kind.iter().map(|i| clips[*i].bytes).sum(),
        groups: build_groups(clips, picks, by, root, lib, &empty),
        chips,
    });
    app.gallery.shown = Some((key, view.clone()));
    app.gallery.rows = Rows::default();
    view
}

fn addon_buttons(app: &mut ScApp, ui: &mut Ui) {
    let list = app.settings.addon.buttons_at("clips");
    if list.is_empty() {
        return;
    }
    let job = app.settings.addon.running().cloned();
    let busy = job.is_some();
    let mut hit = None;
    let corner = ui.clip_rect().right_bottom() - vec2(26.0, 22.0);
    egui::Area::new(egui::Id::new("clips-addon-buttons"))
        .sense(crate::widgets::pointer_only(egui::Sense::click()))
        .order(egui::Order::Middle)
        .pivot(Align2::RIGHT_BOTTOM)
        .fixed_pos(corner)
        .show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                for (i, h) in list.iter().enumerate() {
                    let glyph = crate::addon::glyph(&h.button.icon);
                    let mine = job.as_ref().is_some_and(|j| j.is(h));
                    let mut r = widgets::funky_button(ui, glyph, &h.button.label, mine);
                    if !h.button.hint.is_empty() {
                        r = r.on_hover_text(&h.button.hint);
                    }
                    if r.clicked() && !busy {
                        hit = Some(i);
                    }
                }
            });
        });
    if let Some(h) = hit.and_then(|i| list.get(i)) {
        sheet::start_addon(app, h, None, ui.ctx());
    }
}

/// Says that the folder clips are saved to can't be opened, and what to do.
pub fn lost_folder(app: &mut ScApp, ui: &mut Ui) -> bool {
    if !app.gallery.lost {
        return false;
    }
    let p = pal_ui(ui);
    widgets::card(ui, |ui| {
        ui.label(
            RichText::new("Your clips folder can’t be opened")
                .font(FontId::new(15.0, theme::semibold()))
                .color(p.text),
        );
        ui.add_space(4.0);
        widgets::secondary(
            ui,
            format!(
                "It is set to {}. If that is on another drive, connect it, or choose another folder.",
                app.cfg.save.resolve_dir().display()
            ),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if widgets::quiet_button(ui, Some(icon::REFRESH), "Try again").clicked() {
                app.gallery.rescan();
            }
            if widgets::quiet_button(ui, None, "Choose another folder").clicked() {
                crate::screens::settings::open_storage(app);
            }
        });
    });
    ui.add_space(14.0);
    true
}

pub fn loading(app: &ScApp) -> bool {
    !app.gallery.loaded
}

/// How to get a clip, with the keys as they are set now.
pub fn how_to_clip(app: &ScApp, end: &str) -> String {
    let keys = &app.cfg.hotkeys.save;
    if keys.is_empty() {
        format!("Choose Save clip on Home to {end}")
    } else {
        format!("Press {} in a game to {end}", widgets::pretty_combo(keys))
    }
}

pub fn view(app: &mut ScApp, ui: &mut Ui) {
    crate::screens::dashboard::addon_replies(app);
    let p = pal_ui(ui);
    let dir = app.cfg.save.resolve_dir();
    let kind = app.gallery.kind;
    let sum = summary(app);
    let shown = current_view(app);
    widgets::page_title(
        ui,
        "Clips",
        Some(&if loading(app) {
            "Looking for your clips…".to_string()
        } else if shown.count == 0 {
            "Nothing here yet".to_string()
        } else {
            format!(
                "{} {} • {}",
                shown.count,
                if shown.count == 1 { "item" } else { "items" },
                size_label(shown.bytes)
            )
        }),
    );

    ui.horizontal(|ui| {
        widgets::segmented(
            ui,
            &mut app.gallery.kind,
            &[
                (ViewKind::Originals, &format!("Clips  {}", sum.originals)),
                (ViewKind::Edited, &format!("Edited  {}", sum.edited)),
                (
                    ViewKind::Compressed,
                    &format!("Compressed  {}", sum.compressed),
                ),
                (ViewKind::All, "All"),
            ],
        );
    });
    ui.add_space(10.0);

    let lost = lost_folder(app, ui);
    if app.gallery.clips.is_empty() && app.gallery.folders.is_empty() {
        if lost || loading(app) {
            return;
        }
        widgets::card(ui, |ui| {
            ui.add_space(18.0);
            ui.vertical_centered(|ui| {
                if theme::has_icons(ui.ctx()) {
                    ui.label(
                        RichText::new(icon::CLIPS)
                            .font(FontId::new(30.0, theme::icons()))
                            .color(p.text_3),
                    );
                    ui.add_space(6.0);
                }
                ui.label(
                    RichText::new("No clips yet")
                        .font(FontId::new(20.0, theme::semibold()))
                        .color(p.text),
                );
                ui.add_space(4.0);
                widgets::secondary(ui, how_to_clip(app, "keep the last moments."));
                ui.add_space(14.0);
                if widgets::quiet_button(ui, Some(icon::FOLDER), "Open folder").clicked() {
                    let _ = std::fs::create_dir_all(&dir);
                    open_path(&dir);
                }
            });
            ui.add_space(22.0);
        });
        return;
    }

    addon_buttons(app, ui);

    if shown.count == 0 {
        ui.add_space(24.0);
        let text = match kind {
            ViewKind::Edited => {
                "No edited clips yet. Right-click a clip and choose Edit.".to_string()
            }
            ViewKind::Compressed => {
                "No compressed clips yet. Right-click a clip and choose Compress for Discord."
                    .to_string()
            }
            _ => how_to_clip(app, "save a clip."),
        };
        ui.vertical_centered(|ui| widgets::secondary(ui, text));
        return;
    }
    toolbar(app, ui, &dir, &shown);
    picked_bar(app, ui);
    ui.add_space(8.0);

    if shown.groups.is_empty() {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| {
            widgets::secondary(ui, "Nothing matches.");
            ui.add_space(10.0);
            if widgets::quiet_button(ui, None, "Show all").clicked() {
                app.gallery.search.clear();
                app.gallery.only = None;
            }
        });
        return;
    }
    render_groups(app, ui, &shown);
}

fn toolbar(app: &mut ScApp, ui: &mut Ui, dir: &Path, shown: &View) {
    let p = pal_ui(ui);
    // The search box gives way so that the buttons fit beside it.
    let room = (ui.available_width() - 500.0).clamp(60.0, 120.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        egui::Frame::none()
            .fill(p.card)
            .stroke(egui::Stroke::new(1.0_f32, p.line))
            .rounding(Rounding::same(theme::radius::CONTROL))
            .inner_margin(egui::Margin::symmetric(10.0, 0.0))
            .show(ui, |ui| {
                ui.set_height(30.0);
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if theme::has_icons(ui.ctx()) {
                        ui.label(
                            RichText::new(icon::SEARCH)
                                .family(theme::icons())
                                .size(13.0)
                                .color(p.text_2),
                        );
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut app.gallery.search)
                            .hint_text(
                                egui::RichText::new("Search")
                                    .color(crate::theme::pal_ui(ui).text_3),
                            )
                            .frame(false)
                            .desired_width(room),
                    );
                });
            });
        let changed = widgets::segmented(
            ui,
            &mut app.gallery.group,
            &[
                (GroupBy::Game, "Game"),
                (GroupBy::Date, "Date"),
                (GroupBy::Folder, "Folder"),
                (GroupBy::Bookmark, "Bookmark"),
            ],
        );
        if changed {
            app.gallery.only = None;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::icon_button(ui, icon::FOLDER, "Open", "Open clips folder", false).clicked()
            {
                let _ = std::fs::create_dir_all(dir);
                open_path(dir);
            }
            if widgets::icon_button(ui, icon::REFRESH, "Refresh", "Refresh", false).clicked() {
                app.gallery.rescan();
                app.thumbs.retry_failed();
            }
            if widgets::icon_button(ui, icon::TAG, "Tags", "Manage bookmarks", false).clicked() {
                app.sheet.manage = true;
            }
            if widgets::icon_button(ui, icon::ADD, "Folder", "New folder", false).clicked() {
                app.sheet.folder_dialog = Some(crate::screens::sheet::FolderDialog {
                    name: String::new(),
                    move_clip: None,
                });
            }
        });
    });

    if shown.chips.len() > 1 {
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            let none = app.gallery.only.is_none();
            if chip(ui, "All", shown.count, none, None) {
                app.gallery.only = None;
            }
            for c in &shown.chips {
                let on = app.gallery.only.as_deref() == Some(c.label.as_str());
                if chip(ui, &c.label, c.count, on, c.color) {
                    app.gallery.only = if on { None } else { Some(c.label.clone()) };
                }
            }
        });
    }
}

/// Text on one line, cut with an ellipsis where it would be wider than `most`.
pub fn elide(
    ui: &Ui,
    text: impl ToString,
    font: FontId,
    color: Color32,
    most: f32,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(most);
    ui.fonts(|f| f.layout_job(job))
}

fn chip(ui: &mut Ui, label: &str, count: usize, on: bool, dot: Option<[u8; 3]>) -> bool {
    let p = pal_ui(ui);
    let font = FontId::new(13.0, egui::FontFamily::Proportional);
    let name = elide(ui, label, font.clone(), p.text, 220.0);
    let count = ui
        .painter()
        .layout_no_wrap(format!("  {count}"), font, p.text);
    let lead = if dot.is_some() { 16.0 } else { 0.0 };
    let wide = name.size().x + count.size().x;
    let size = vec2(wide + 24.0 + lead, name.size().y + 12.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let (bg, fg) = if on {
        (p.accent, crate::theme::on_accent(&p))
    } else if resp.hovered() {
        (mix(p.card, p.text, 0.08), p.text)
    } else {
        (p.card, p.text_2)
    };
    ui.painter()
        .rect_filled(rect, Rounding::same(size.y / 2.0), bg);
    if !on {
        ui.painter().rect_stroke(
            rect,
            Rounding::same(size.y / 2.0),
            egui::Stroke::new(1.0_f32, p.line),
        );
    }
    if let Some(c) = dot {
        ui.painter().circle_filled(
            pos2(rect.left() + 14.0, rect.center().y),
            4.5,
            Color32::from_rgb(c[0], c[1], c[2]),
        );
    }
    let mut at = pos2(
        rect.left() + 12.0 + lead,
        rect.center().y - name.size().y / 2.0,
    );
    for part in [name, count] {
        let wide = part.size().x;
        ui.painter().galley_with_override_text_color(at, part, fg);
        at.x += wide;
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// Heights of the rows of cards, so that only those in sight are laid out.
#[derive(Default)]
struct Rows {
    card: f32,
    heights: Vec<Vec<f32>>,
}

const CARD_GAP: f32 = 14.0;
const ROW_GAP: f32 = 16.0;
const CARD_SPACING: f32 = 5.0;
const HEADER_SIZE: f32 = 20.0;

/// How tall a card will be. Rows are measured once they are drawn.
fn guess_height(ui: &Ui, app: &ScApp, clip: &Clip, w: f32) -> f32 {
    let line = |font: FontId| ui.fonts(|f| f.row_height(&font)) + CARD_SPACING;
    let plain = |size: f32| line(FontId::new(size, egui::FontFamily::Proportional));
    let mut h = (w * 9.0 / 16.0).round();
    h += line(FontId::new(13.5, theme::semibold())) + plain(12.0);
    if let Some(m) = app.library.meta(&clip.path) {
        if !m.bookmarks.is_empty() {
            h += plain(11.5) + 4.0;
        }
        if !m.note.trim().is_empty() {
            h += plain(12.0);
        }
    }
    h
}

fn render_groups(app: &mut ScApp, ui: &mut Ui, shown: &View) {
    let by = app.gallery.group;
    let clips = app.gallery.clips.clone();
    let avail = ui.available_width();
    let cols = (((avail + CARD_GAP) / (240.0 + CARD_GAP)).floor() as usize).max(1);
    let w = ((avail - CARD_GAP * (cols as f32 - 1.0)) / cols as f32).floor();
    let spacing = ui.spacing().item_spacing.y;

    let mut rows = std::mem::take(&mut app.gallery.rows);
    if rows.card != w {
        let height = |i: &usize| guess_height(ui, app, &clips[*i], w);
        let of_row = |row: &[usize]| row.iter().map(height).fold(0.0, f32::max);
        rows.card = w;
        rows.heights = shown
            .groups
            .iter()
            .map(|g| {
                g.items
                    .chunks(cols)
                    .map(|row| of_row(row) + spacing + ROW_GAP)
                    .collect()
            })
            .collect();
    }
    let line = ui.fonts(|f| f.row_height(&FontId::new(HEADER_SIZE, theme::semibold())));
    let header = line.max(ui.spacing().interact_size.y) + spacing + 20.0;
    let sight = ui.clip_rect().y_range().expand(120.0);
    let spot = app
        .gallery
        .spot
        .as_ref()
        .filter(|s| !s.scrolled)
        .map(|s| s.path.clone());

    // Rows out of sight become one empty stretch. Their ids are skipped too,
    // so a card keeps its own while the page scrolls.
    let mut hidden = (0.0, 0);
    for (g, heights) in shown.groups.iter().zip(&mut rows.heights) {
        let top = ui.cursor().top() + hidden.0;
        if !g.items.is_empty() && !sight.intersects(egui::Rangef::new(top, top + header)) {
            hidden = (hidden.0 + header, hidden.1 + 1);
        } else {
            skip(ui, &mut hidden);
            group_header(ui, g);
        }
        if g.items.is_empty() {
            empty_folder(app, ui, g.folder.as_deref());
            continue;
        }
        for (row, height) in g.items.chunks(cols).zip(heights) {
            let top = ui.cursor().top() + hidden.0;
            let wanted = spot
                .as_ref()
                .is_some_and(|s| row.iter().any(|i| clips[*i].path == *s));
            if !wanted && !sight.intersects(egui::Rangef::new(top, top + *height)) {
                hidden = (hidden.0 + *height, hidden.1 + 1);
                continue;
            }
            skip(ui, &mut hidden);
            let top = ui.cursor().top();
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = CARD_GAP;
                for i in row {
                    card(app, ui, &clips[*i], w, by);
                }
            });
            ui.add_space(ROW_GAP);
            *height = ui.cursor().top() - top;
        }
    }
    skip(ui, &mut hidden);
    app.gallery.rows = rows;
}

fn skip(ui: &mut Ui, (height, ids): &mut (f32, usize)) {
    ui.add_space(std::mem::take(height));
    ui.skip_ahead_auto_ids(std::mem::take(ids));
}

fn group_header(ui: &mut Ui, g: &Group) {
    let p = pal_ui(ui);
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        if let Some(c) = g.color {
            let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
            ui.painter()
                .circle_filled(rect.center(), 6.0, Color32::from_rgb(c[0], c[1], c[2]));
        }
        let font = FontId::new(HEADER_SIZE, theme::semibold());
        let most = (ui.available_width() - 180.0).max(120.0);
        ui.label(elide(ui, &g.label, font, p.text, most));
        if !g.items.is_empty() {
            let count = match g.items.len() {
                1 => "1 item".to_string(),
                n => format!("{n} items"),
            };
            ui.label(
                RichText::new(format!("{count} \u{2022} {}", size_label(g.bytes)))
                    .size(13.0)
                    .color(p.text_2),
            );
        }
    });
    ui.add_space(6.0);
}

fn empty_folder(app: &mut ScApp, ui: &mut Ui, folder: Option<&Path>) {
    let p = pal_ui(ui);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Empty. Move clips here from a clip’s details.")
                .size(13.0)
                .color(p.text_2),
        );
        let Some(folder) = folder else { return };
        if widgets::quiet_button(ui, None, "Remove folder").clicked() {
            match std::fs::remove_dir(folder) {
                Ok(()) => {
                    app.gallery.rescan();
                    app.toast("Folder removed", ToastKind::Ok);
                }
                Err(e) => app.toast(format!("Couldn’t remove it: {e}"), ToastKind::Error),
            }
        }
    });
}

pub fn preview(app: &mut ScApp, ui: &mut Ui, clip: &Clip, size: egui::Vec2) -> egui::Response {
    let p = pal_ui(ui);
    let rounding = Rounding::same(theme::radius::TILE);
    let slot = egui::Rect::from_min_size(ui.cursor().min, size);
    if !ui.is_rect_visible(slot) {
        let (_, resp) = ui.allocate_exact_size(size, Sense::click());
        return resp;
    }
    let resp = match app.thumbs.get(&clip.path, clip.is_image) {
        Some(tex) => ui.add(
            egui::Image::new(egui::load::SizedTexture::new(tex.id(), size))
                .fit_to_exact_size(size)
                .rounding(rounding)
                .sense(Sense::click()),
        ),
        None => {
            let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
            ui.painter().rect_filled(rect, rounding, p.card_hi);
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                if app.thumbs.gave_up(&clip.path) {
                    "Preview unavailable"
                } else if clip.is_image {
                    "Image"
                } else {
                    "Loading"
                },
                FontId::new(12.0, egui::FontFamily::Proportional),
                p.text_3,
            );
            resp
        }
    };
    if !clip.is_image {
        if let Some(len) = crate::lengths::of(ui.ctx(), &clip.path, clip.modified) {
            badge(ui, resp.rect, &len);
        }
    }
    if app.gallery.opened.as_deref() == Some(clip.path.as_path()) {
        let ring = resp.rect.expand(3.0);
        ui.painter().with_clip_rect(ring.expand(4.0)).rect_stroke(
            ring,
            Rounding::same(12.5),
            egui::Stroke::new(2.0_f32, p.accent.linear_multiply(0.7)),
        );
    }
    resp
}

/// The length in the bottom right corner of a thumbnail.
fn badge(ui: &Ui, rect: egui::Rect, text: &str) {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::new(11.0, theme::semibold()),
        Color32::WHITE,
    );
    let size = galley.size() + vec2(12.0, 4.0);
    let tag = egui::Rect::from_min_size(rect.right_bottom() - size - vec2(7.0, 7.0), size);
    ui.painter()
        .rect_filled(tag, 5.0, Color32::from_black_alpha(215));
    ui.painter()
        .galley(tag.center() - galley.size() / 2.0, galley, Color32::WHITE);
}

pub fn recent_title(c: &Clip) -> String {
    if is_default_name(&c.path) {
        c.game.clone()
    } else {
        c.path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&c.name)
            .to_string()
    }
}

fn is_default_name(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s == "sc" || s.starts_with("sc-"))
}

fn clip_menu(app: &mut ScApp, ui: &mut Ui, clip: &Clip) {
    ui.set_min_width(200.0);
    widgets::menu_style(ui);
    let item = widgets::menu_item;

    if item(ui, "Play") {
        play(app, &clip.path);
        ui.close_menu();
    }
    if !clip.is_image && item(ui, "Edit") {
        app.goto(Screen::Edit(clip.path.clone()));
        ui.close_menu();
    }
    ui.separator();
    if item(ui, "Copy file") {
        match copy_file(&clip.path) {
            Ok(()) => app.toast(
                "Copied. Paste it in Discord or any chat with Ctrl+V",
                ToastKind::Ok,
            ),
            Err(e) => app.toast(e, ToastKind::Warn),
        }
        ui.close_menu();
    }
    if !clip.is_image {
        ui.menu_button("Compress for Discord", |ui| {
            widgets::menu_style(ui);
            for mb in [8u32, 10, 20, 25, 50, 100] {
                if item(ui, &format!("Fit {mb} MB")) {
                    app.share = Some(super::share::ShareState::compressing(
                        clip.path.clone(),
                        sc_core::compress::CompressOptions::with_size(mb),
                    ));
                    ui.close_menu();
                }
            }
            ui.separator();
            if item(ui, "More options\u{2026}") {
                app.share = Some(super::share::ShareState::choosing(clip.path.clone()));
                ui.close_menu();
            }
        });
    }
    if item(ui, "Show in folder") {
        reveal(&clip.path);
        ui.close_menu();
    }
    ui.separator();
    if item(ui, "Rename") {
        app.sheet.start_rename(clip.path.clone());
        ui.close_menu();
    }
    if item(ui, "Notes and details\u{2026}") {
        app.sheet.open_clip(clip.path.clone());
        ui.close_menu();
    }
    ui.menu_button("Bookmarks", |ui| {
        widgets::menu_style(ui);
        let all = app.library.bookmarks.clone();
        let mine: Vec<u32> = app
            .library
            .bookmarks_of(&clip.path)
            .iter()
            .map(|b| b.id)
            .collect();
        for b in &all {
            let mark = if mine.contains(&b.id) {
                "\u{2713}  "
            } else {
                "     "
            };
            if item(ui, &format!("{mark}{}", b.name)) {
                app.library.toggle_bookmark(&clip.path, b.id);
            }
        }
        if !all.is_empty() {
            ui.separator();
        }
        if item(
            ui,
            if all.is_empty() {
                "Create a bookmark\u{2026}"
            } else {
                "Edit bookmarks\u{2026}"
            },
        ) {
            app.sheet.manage = true;
            ui.close_menu();
        }
    });
    ui.menu_button("Move to folder", |ui| {
        widgets::menu_style(ui);
        let root = app.cfg.save.resolve_dir();
        let here = clip
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        for f in app.gallery.folder_choices(&root) {
            let label = folder_label(&f, &root);
            let current = f == here;
            let text = if current {
                format!("\u{2713}  {label}")
            } else {
                format!("     {label}")
            };
            if item(ui, &text) && !current {
                move_to(app, &clip.path, &f, false);
                ui.close_menu();
            }
        }
        ui.separator();
        if item(ui, "New folder\u{2026}") {
            sheet::move_clip_to_new_folder(app, clip);
            ui.close_menu();
        }
    });
    addon_items(app, ui, clip);
    ui.separator();
    if item(ui, "Delete") {
        delete_clip(app, &clip.path);
        ui.close_menu();
    }
}

/// What installed add-ons can do with a clip. Nothing is added without one.
fn addon_items(app: &mut ScApp, ui: &mut Ui, clip: &Clip) {
    let buttons = app.settings.addon.buttons_at("clip");
    if buttons.is_empty() {
        return;
    }
    ui.separator();
    for h in buttons {
        let several = h.button.multi
            && app.gallery.picked.len() > 1
            && app.gallery.picked.contains(&clip.path);
        let label = if several {
            format!("{}  ({} clips)", h.button.label, app.gallery.picked.len())
        } else {
            h.button.label.clone()
        };
        if widgets::menu_item(ui, &label) {
            if h.button.multi && h.button.ask.is_empty() {
                send(app, &h, &clip.path, ui.ctx());
            } else {
                sheet::start_addon(app, &h, Some(clip.path.clone()), ui.ctx());
            }
            ui.close_menu();
        }
    }
}

fn sender(app: &ScApp) -> Option<crate::addon::Home> {
    app.settings.addon.for_selection()
}

/// Presses a clip button on the selection if the clip is in it, else on the
/// clip alone.
fn send(app: &mut ScApp, h: &crate::addon::Home, clip: &Path, ctx: &egui::Context) {
    if app.settings.addon.pressing() {
        app.toast(
            "An add-on is still working. Try again in a moment",
            ToastKind::Warn,
        );
        return;
    }
    let picked = if app.gallery.picked.contains(clip) {
        let most = crate::addon::MOST_PICKED;
        let mut now = std::mem::take(&mut app.gallery.picked);
        if let Some(next) = now.iter().nth(most).cloned() {
            app.gallery.picked = now.split_off(&next);
            app.toast(
                format!(
                    "That goes {most} clips at a time. The other {} are still selected",
                    app.gallery.picked.len()
                ),
                ToastKind::Warn,
            );
        }
        now.into_iter().collect()
    } else {
        vec![clip.to_path_buf()]
    };
    let dirs = library_dirs(app);
    app.settings.addon.press_on(h, picked, dirs, ctx);
}

/// The bar over the library while clips are picked.
fn picked_bar(app: &mut ScApp, ui: &mut Ui) {
    let Some(h) = sender(app) else {
        app.gallery.picked.clear();
        return;
    };
    if app.gallery.picked.is_empty() {
        return;
    }
    // Deleted or renamed clips drop out of the selection.
    let there: HashSet<&Path> = app.gallery.clips.iter().map(|c| c.path.as_path()).collect();
    app.gallery.picked.retain(|p| there.contains(p.as_path()));
    let n = app.gallery.picked.len();
    if n == 0 {
        return;
    }
    if !ui.ctx().wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.gallery.picked.clear();
        return;
    }
    let p = pal_ui(ui);
    ui.add_space(10.0);
    egui::Frame::none()
        .fill(mix(p.card, p.accent, 0.18))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{n} selected"))
                        .font(FontId::new(14.0, theme::semibold())),
                );
                if widgets::primary_button(ui, Some(icon::SHARE), &h.button.label).clicked() {
                    if let Some(first) = app.gallery.picked.iter().next().cloned() {
                        send(app, &h, &first, ui.ctx());
                    }
                }
                if widgets::quiet_button(ui, None, "Clear").clicked() {
                    app.gallery.picked.clear();
                }
            });
        });
}

fn card(app: &mut ScApp, ui: &mut Ui, clip: &Clip, w: f32, by: GroupBy) {
    let p = pal_ui(ui);
    let h = (w * 9.0 / 16.0).round();
    ui.vertical(|ui| {
        ui.set_width(w);
        ui.spacing_mut().item_spacing.y = CARD_SPACING;
        let resp = preview(app, ui, clip, vec2(w, h));
        let rect = resp.rect;
        spot_card(app, ui, &clip.path, rect);
        resp.context_menu(|ui| clip_menu(app, ui, clip));
        let hovered = ui.rect_contains_pointer(rect);
        // Selecting exists only while an add-on can do something with it.
        let sender = sender(app);
        let selected = app.gallery.picked.contains(&clip.path);
        if resp.clicked() {
            let holding = ui.input(|i| i.modifiers.command || i.modifiers.shift);
            if sender.is_some() && (holding || !app.gallery.picked.is_empty()) {
                if !app.gallery.picked.remove(&clip.path) {
                    app.gallery.picked.insert(clip.path.clone());
                }
            } else {
                play(app, &clip.path);
            }
        }

        let badge = if app.library.is_compressed(&clip.path) {
            Some("Compressed")
        } else if app.library.is_trimmed(&clip.path) {
            Some("Edited")
        } else {
            None
        };
        if let Some(badge) = badge {
            let galley = ui.painter().layout_no_wrap(
                badge.to_string(),
                FontId::new(11.0, theme::semibold()),
                Color32::WHITE,
            );
            let tag = Rect::from_min_size(
                rect.left_top() + vec2(8.0, 8.0),
                galley.size() + vec2(14.0, 6.0),
            );
            ui.painter().rect_filled(
                tag,
                Rounding::same(tag.height() / 2.0),
                Color32::from_black_alpha(150),
            );
            ui.painter()
                .galley(tag.center() - galley.size() / 2.0, galley, Color32::WHITE);
        }
        if let Some(label) = app.library.tag(&clip.path) {
            let font = FontId::new(11.0, theme::semibold());
            let galley = elide(ui, label, font, Color32::WHITE, rect.width() * 0.5);
            let size = galley.size() + vec2(14.0, 6.0);
            let tag =
                Rect::from_min_size(pos2(rect.right() - 8.0 - size.x, rect.top() + 8.0), size);
            ui.painter().rect_filled(
                tag,
                Rounding::same(tag.height() / 2.0),
                Color32::from_rgba_unmultiplied(0x6d, 0x3b, 0xf5, 225),
            );
            ui.painter()
                .galley(tag.center() - galley.size() / 2.0, galley, Color32::WHITE);
        }

        if selected {
            ui.painter().rect_stroke(
                rect.expand(2.0),
                Rounding::same(12.0),
                egui::Stroke::new(2.0_f32, p.accent),
            );
            let tick = rect.left_bottom() + vec2(19.0, -19.0);
            ui.painter().circle_filled(tick, 11.0, p.accent);
            if theme::has_icons(ui.ctx()) {
                ui.painter().text(
                    tick,
                    Align2::CENTER_CENTER,
                    "\u{E73E}",
                    FontId::new(12.0, theme::icons()),
                    theme::on_accent(&p),
                );
            }
        }

        if hovered {
            ui.painter().rect_filled(
                rect,
                Rounding::same(theme::radius::TILE),
                Color32::from_black_alpha(70),
            );
            let c = rect.center();
            ui.painter()
                .circle_filled(c, 22.0, Color32::from_white_alpha(235));
            if theme::has_icons(ui.ctx()) {
                ui.painter().text(
                    pos2(c.x + 1.0, c.y),
                    Align2::CENTER_CENTER,
                    if clip.is_image {
                        icon::CLIPS
                    } else {
                        icon::PLAY
                    },
                    FontId::new(18.0, theme::icons()),
                    Color32::from_rgb(0x1d, 0x1d, 0x1f),
                );
            }
            let bar = Rect::from_min_max(
                pos2(rect.left() + 8.0, rect.bottom() - 40.0),
                pos2(rect.right() - 8.0, rect.bottom() - 6.0),
            );
            let mut over = ui.new_child(egui::UiBuilder::new().max_rect(bar));
            over.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if widgets::icon_button(
                    ui,
                    icon::MORE,
                    "More",
                    "Details, rename, bookmarks, notes",
                    false,
                )
                .clicked()
                {
                    app.sheet.open_clip(clip.path.clone());
                }
                if widgets::icon_button(ui, icon::DELETE, "Delete", "Move to Recycle Bin", true)
                    .clicked()
                {
                    delete_clip(app, &clip.path);
                }
                if widgets::icon_button(ui, icon::FOLDER, "Show", "Show in folder", false).clicked()
                {
                    reveal(&clip.path);
                }
                if !clip.is_image
                    && widgets::icon_button(ui, icon::CUT, "Edit", "Edit", false).clicked()
                {
                    app.goto(Screen::Edit(clip.path.clone()));
                }
                if let Some(h) = &sender {
                    if widgets::icon_button(ui, icon::SHARE, "Send", &h.button.hint, false)
                        .clicked()
                    {
                        send(app, h, &clip.path, ui.ctx());
                    }
                }
            });
        }

        let when = format!("{} {}", day_label(clip.modified), time_label(clip.modified));
        let stem = clip
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&clip.name)
            .to_string();
        let custom = !is_default_name(&clip.path);
        let size = size_label(clip.bytes);
        let game = game(&app.library, clip);
        let (line1, line2) = match (custom, by) {
            (true, GroupBy::Game) => (stem, format!("{when}  \u{2022}  {size}")),
            (true, _) => (stem, format!("{game}  \u{2022}  {when}  \u{2022}  {size}")),
            (false, GroupBy::Date) => (
                game.to_string(),
                format!("{}  \u{2022}  {size}", time_label(clip.modified)),
            ),
            (false, _) => (when, size),
        };
        let title = ui.add(
            egui::Label::new(
                RichText::new(line1)
                    .font(FontId::new(13.5, theme::semibold()))
                    .color(p.text),
            )
            .truncate()
            .sense(Sense::click()),
        );
        title.context_menu(|ui| clip_menu(app, ui, clip));
        if title
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            app.sheet.open_clip(clip.path.clone());
        }
        ui.add(
            egui::Label::new(RichText::new(line2).size(12.0).color(p.text_2))
                .truncate()
                .sense(Sense::click()),
        )
        .context_menu(|ui| clip_menu(app, ui, clip));

        let marks: Vec<(String, [u8; 3])> = app
            .library
            .bookmarks_of(&clip.path)
            .iter()
            .map(|b| (b.name.clone(), b.color))
            .collect();
        if !marks.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for (name, color) in marks.iter().take(3) {
                    if widgets::bookmark_pill(ui, name, *color, true, true).clicked() {
                        app.gallery.group = GroupBy::Bookmark;
                        app.gallery.only = Some(name.clone());
                    }
                }
                if marks.len() > 3 {
                    ui.label(
                        RichText::new(format!("+{}", marks.len() - 3))
                            .size(11.5)
                            .color(p.text_2),
                    );
                }
            });
        }
        let note = app.library.note(&clip.path);
        if let Some(first) = note.lines().find(|l| !l.trim().is_empty()) {
            ui.add(
                egui::Label::new(
                    RichText::new(first.trim())
                        .size(12.0)
                        .italics()
                        .color(p.text_3),
                )
                .truncate(),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_storage_warning_starts_past_the_limit_and_can_be_off() {
        assert!(!super::over_limit(50_000_000_000, 50));
        assert!(super::over_limit(50_000_000_001, 50));
        assert!(!super::over_limit(u64::MAX, 0));
    }

    use super::*;

    #[test]
    #[ignore = "uses the real clipboard"]
    fn copied_file_lands_on_the_clipboard() {
        let file = std::env::temp_dir().join("sc-clipboard-test.mp4");
        std::fs::write(&file, b"x").unwrap();
        copy_file(&file).expect("copy");
        let _clip = clipboard_win::Clipboard::new_attempts(10).unwrap();
        let mut got = Vec::new();
        clipboard_win::raw::get_file_list_path(&mut got).expect("read back");
        assert_eq!(got, vec![file.clone()]);
        let _ = std::fs::remove_file(file);
    }

    use crate::app::headless::{many, Window};

    fn gallery(name: &str) -> Window {
        let mut w = Window::new(name);
        w.app.screen = Screen::Gallery;
        w
    }

    #[test]
    fn a_new_clip_shows_up_without_being_asked_for() {
        let mut w = gallery("new-clip");
        w.until("No clips yet");
        assert!(w.has("Press") && w.has("Open folder"));
        w.clip("Ace.mp4");
        w.app.gallery.rescan();
        w.until("Ace");
        assert!(!w.has("No clips yet"));
    }

    #[test]
    fn only_clips_in_sight_are_drawn_and_all_can_be_reached() {
        let mut w = gallery("scrolling");
        for i in 0..400 {
            w.clip(&format!("Clip {i:03}.mp4"));
        }
        w.until("400 items");
        w.frame(Vec::new());
        let drawn = |w: &Window| {
            let names = w.texts.iter().filter(|t| t.starts_with("Clip "));
            names.cloned().collect::<Vec<_>>()
        };
        let first = drawn(&w);
        assert!((3..40).contains(&first.len()), "{first:?}");
        let mut seen: HashSet<String> = first.iter().cloned().collect();
        let scroll = |w: &mut Window, y: f32| {
            w.frame(vec![
                egui::Event::PointerMoved(pos2(600.0, 500.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, y),
                    modifiers: Default::default(),
                },
            ]);
        };
        for _ in 0..200 {
            scroll(&mut w, -300.0);
            seen.extend(drawn(&w));
        }
        assert_eq!(seen.len(), 400);
        for _ in 0..200 {
            scroll(&mut w, 300.0);
        }
        assert_eq!(drawn(&w), first);
    }

    #[test]
    fn a_clips_folder_that_cannot_be_opened_is_not_an_empty_library() {
        let mut w = gallery("lost");
        let missing = ('E'..='Z')
            .rev()
            .map(|c| PathBuf::from(format!("{c}:\\Clips")))
            .find(|p| !p.ancestors().last().unwrap().exists())
            .unwrap();
        w.app.cfg.save.directory = Some(missing);
        w.until("Your clips folder can’t be opened");
        assert!(w.has("Try again") && w.has("Choose another folder"));
        assert!(!w.has("No clips yet"));
        w.app.screen = Screen::Dashboard;
        w.connect(sc_core::capture::CaptureState::Active);
        w.until("Your clips folder can’t be opened");
    }

    #[test]
    fn your_own_folders_are_never_counted_as_simpleclips() {
        let mut save = sc_core::config::SaveSettings {
            directory: Some(PathBuf::from(r"C:\Videos\SimpleClip")),
            trim_directory: Some(PathBuf::from(r"D:\Edits")),
            library_folders: vec![
                PathBuf::from(r"C:\Videos"),
                PathBuf::from(r"C:\Videos\SimpleClip\Mine"),
            ],
            ..Default::default()
        };
        let own = |save: &_, p: &str| is_own(save, Path::new(p));
        assert!(own(&save, r"C:\Videos\SimpleClip\a.mp4"));
        assert!(own(&save, r"C:\Videos\SimpleClip\2026-10-01\a.mp4"));
        assert!(own(&save, r"D:\Edits\a-trim.mp4"));
        assert!(!own(&save, r"C:\Videos\holiday.mp4"));
        assert!(!own(&save, r"C:\Videos\SimpleClip\Mine\a.mp4"));
        save.trim_directory = None;
        assert!(!own(&save, r"D:\Edits\a-trim.mp4"));
    }

    #[test]
    fn a_drive_without_a_bin_is_recognised() {
        assert!(has_bin(&std::env::temp_dir().join("a.mp4")));
        assert!(!has_bin(Path::new(r"\\somewhere\share\a.mp4")));
    }

    #[test]
    fn a_clip_that_cannot_go_to_the_bin_is_not_deleted() {
        use std::os::windows::fs::OpenOptionsExt;
        let mut w = gallery("stuck");
        let path = w.clip("Ace.mp4");
        w.until("Ace");
        // Its length may still be being read.
        let held = (0..100).find_map(|_| {
            std::thread::sleep(Duration::from_millis(20));
            let mut open = std::fs::OpenOptions::new();
            open.read(true).share_mode(0).open(&path).ok()
        });
        assert!(held.is_some());
        delete_clip(&mut w.app, &path);
        w.until(NOT_DELETED);
        assert!(w.has("Ace"));
        drop(held);
        assert!(path.exists());
    }

    #[test]
    fn deleting_for_good_is_asked_first() {
        let mut w = gallery("no-bin");
        let path = w.clip("Ace.mp4");
        w.until("Ace");
        for (press, stays) in [("Keep it", true), ("Delete for good", false)] {
            w.app.gallery.no_bin = Some(path.clone());
            for _ in 0..3 {
                w.frame(Vec::new());
            }
            assert!(w.has("This drive has no Recycle Bin"));
            w.click(press);
            assert_eq!(path.exists(), stays);
            assert!(w.app.gallery.no_bin.is_none());
        }
        w.until("No clips yet");
    }

    #[test]
    fn a_folder_made_for_a_clip_that_could_not_move_says_so() {
        let mut w = gallery("made");
        let (clip, dest) = (w.clip("Ace.mp4"), w.clips().join("Best"));
        std::fs::create_dir_all(&dest).unwrap();
        move_to(&mut w.app, &clip, &dest, true);
        w.until("Created the folder and moved the clip");
        assert!(dest.join("Ace.mp4").exists() && !clip.exists());
        move_to(&mut w.app, &clip, &dest, true);
        w.until("The folder was made, but the clip is still where it was.");
    }

    #[test]
    fn games_and_kinds_are_counted_once_and_kept() {
        let mut w = gallery("counts");
        many(&w.clips(), 200);
        w.until("Clips  120");
        let before = Rc::as_ptr(&summary(&mut w.app));
        w.frame(Vec::new());
        assert_eq!(Rc::as_ptr(&summary(&mut w.app)), before);
        assert!(w.has("Edited  40") && w.has("Compressed  40"));
    }

    #[test]
    fn what_is_in_the_recycle_bin_is_not_a_clip() {
        let w = gallery("bin");
        w.clip("Ace.mp4");
        w.clip("$RECYCLE.BIN/S-1-5-21/$RAB12CD.mp4");
        let found = look(&[w.clips()]);
        assert_eq!(found.clips.len(), 1);
        assert!(found.folders.is_empty());
    }

    #[test]
    fn a_folder_with_clips_further_in_is_not_called_empty() {
        let mut w = gallery("nested");
        w.clip("Best/Aces/Ace.mp4");
        std::fs::create_dir_all(w.clips().join("Spare")).unwrap();
        w.app.gallery.show_by(true);
        w.until("Best / Aces");
        assert!(w.has("Spare"));
        assert_eq!(w.texts.iter().filter(|t| *t == "Remove folder").count(), 1);
    }

    #[test]
    fn the_toolbar_fits_a_small_window() {
        let mut w = gallery("narrow");
        w.size = vec2(820.0, 560.0);
        w.clip("Ace.mp4");
        w.until("Ace");
        w.frame(Vec::new());
        let plus = w.spot(icon::ADD).left();
        assert!(w.spot("Bookmark").right() + 20.0 < plus, "{plus}");
        let long = "a-very-long-name-".repeat(7);
        w.clip(&format!("{long}/Ace two.mp4"));
        w.size.y = 900.0;
        w.app.gallery.rescan();
        w.app.gallery.show_by(true);
        w.until("Ace two");
        w.frame(Vec::new());
        for (text, at) in w.texts.iter().zip(&w.spots) {
            assert!(at.right() <= 800.0, "{text} {at:?}");
        }
    }

    fn g(p: &str) -> String {
        game_of(Path::new(p))
    }

    #[test]
    fn compressed_clips_group_with_their_game() {
        assert_eq!(
            g("V/sc-rainbowsix-20261019-171200-10mb.mp4"),
            "Rainbow Six Siege"
        );
        assert_eq!(g("V/sc-apex-20261017-210500-trim-25mb-2.mp4"), "Apex");
        assert_eq!(g("V/sc-20261019-181903-10mb.mp4"), "Desktop");
    }

    #[test]
    fn game_comes_from_the_default_file_name() {
        assert_eq!(
            g("V/2026-10-19/sc-rainbowsix-20261019.mp4"),
            "Rainbow Six Siege"
        );
        assert_eq!(
            g("V/2026-10-19/sc-rainbowsix-20261019-154732.mp4"),
            "Rainbow Six Siege"
        );
        assert_eq!(g("V/sc-apex-legends-20261019-trim.mp4"), "Apex legends");
        assert_eq!(g("V/sc-valorant-win64-shipping-20261019.mp4"), "VALORANT");
        assert_eq!(
            g("V/sc-readyornot-win64-shipping-20261019-trim2.mp4"),
            "Readyornot"
        );
        assert_eq!(g("V/sc-cs2-20261019-154732-2.mp4"), "Counter-Strike 2");
        assert_eq!(g("V/sc-scum-20261019.mp4"), "Scum");
    }

    #[test]
    fn a_game_written_down_before_gets_its_proper_name() {
        let mut lib = crate::library::Library::default();
        let path = PathBuf::from("V/Triple kill.mp4");
        let c = Clip {
            name: name_of(&path),
            game: game_of(&path),
            modified: SystemTime::UNIX_EPOCH,
            bytes: 0,
            is_image: false,
            path,
        };
        assert_eq!(game(&lib, &c), "Other");
        lib.set_game_if_unset(&c.path, "Rocketleague");
        assert_eq!(game(&lib, &c), "Rocket League");
    }

    #[test]
    fn clips_saved_to_the_usual_folder_are_shown_too() {
        let mut w = gallery("usual");
        let main = w.clips();
        assert_eq!(library_dirs(&w.app), [main.clone(), usual_dir()]);
        assert!(is_own(&w.app.cfg.save, &usual_dir().join("a.mp4")));
        w.app.cfg.save.directory = None;
        assert_eq!(library_dirs(&w.app), [usual_dir()]);
    }

    #[test]
    fn a_large_selection_is_sent_in_parts_and_never_dropped() {
        let mut w = gallery("many-picked");
        let h = crate::addon::Home {
            addon: "x".into(),
            exe: w.home.join("missing.exe"),
            button: Default::default(),
        };
        let paths: Vec<_> = (0..100).map(|i| w.clips().join(format!("{i}"))).collect();
        w.app.gallery.picked.extend(paths.iter().cloned());
        let ctx = w.ctx.clone();
        send(&mut w.app, &h, &paths[0], &ctx);
        assert_eq!(w.app.gallery.picked.len(), 20);
        send(&mut w.app, &h, &paths[99], &ctx);
        assert_eq!(w.app.gallery.picked.len(), 20);
    }

    #[test]
    fn a_folder_for_each_day_is_no_chip() {
        assert!(is_day("2026-10-19"));
        assert!(!is_day("2026-10-19 lan") && !is_day("Best of") && !is_day("2026"));
    }

    #[test]
    fn no_app_means_desktop() {
        assert_eq!(g("V/2026-10-19/sc-20261019.mp4"), "Desktop");
        assert_eq!(g("V/sc.mp4"), "Desktop");
    }

    #[test]
    fn game_comes_from_the_name_not_the_folder() {
        assert_eq!(g("V/Best of/sc-valorant-20261019.mp4"), "VALORANT");
        assert_eq!(g("V/Best of/Triple kill.mp4"), "Other");
    }

    #[test]
    fn folder_labels_are_relative() {
        let root = Path::new("V");
        assert_eq!(folder_label(root, root), "Main folder");
        assert_eq!(folder_label(&root.join("Best of"), root), "Best of");
        assert_eq!(
            folder_label(&root.join("Best of").join("Aces"), root),
            "Best of / Aces"
        );
    }

    #[test]
    fn default_names_are_recognised() {
        assert!(is_default_name(Path::new("V/sc-apex-20261019.mp4")));
        assert!(!is_default_name(Path::new("V/my insane ace.mp4")));
    }

    #[test]
    fn the_picked_clip_glows_then_fades_away() {
        assert_eq!(spot_glow(-0.1), 0.0);
        assert!(spot_glow(0.05) < spot_glow(0.6));
        assert!(spot_glow(1.0) > 0.4);
        let end = SPOT_FOR.as_secs_f32();
        assert!(spot_glow(end - 0.05) < 0.1);
        assert_eq!(spot_glow(end), 0.0);
        assert_eq!(spot_glow(end + 1.0), 0.0);
    }

    #[test]
    fn extra_folders_join_the_library_once() {
        let p = |s: &str| PathBuf::from(s);
        let main = p(r"C:\Videos\SimpleClip");
        let extra = [
            p(r"D:\Old clips"),
            p(r"C:\Videos\SimpleClip\2026-10-01"),
            p(r"D:\Old clips\Apex"),
            p(""),
            p(r"E:\Shadowplay\Apex"),
            p(r"E:\Shadowplay"),
            p(r"D:\Old clips"),
        ];
        assert_eq!(
            merge_dirs(main.clone(), &extra),
            [main, p(r"D:\Old clips"), p(r"E:\Shadowplay")]
        );
        let parent = [p(r"C:\Videos")];
        assert_eq!(
            merge_dirs(p(r"C:\Videos\SimpleClip"), &parent),
            [p(r"C:\Videos\SimpleClip"), p(r"C:\Videos")]
        );
    }
}
