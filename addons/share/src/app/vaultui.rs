//! The Vault tab: SimpleClip's clip library, for clips on your server.

use super::library::{self, Entry as Menu, Item, Out, Setup, View};
use super::modal::Dialog;
use super::peek::{self, Block, Kind, Peek};
use super::picker::Target;
use super::squeeze::Squeeze;
use super::thumbs::Source;
use super::watch::Watch;
use super::{alert, fresh};
use super::{background, file_label, take, App, Slot};
use crate::data::Quality;
use crate::data::{self, Settings, VaultAccount};
use crate::look::theme::{self, icon, pal_ui};
use crate::look::widgets::{self, button_if, primary_button, quiet_button, small, Tone};
use crate::media::{self, Tag};
use crate::safe;
use crate::speed;
use crate::vault::{self, parse_key, Client, Entry, Info, Meta};
use eframe::egui::{self, FontId, RichText};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(30);
const PREVIEW_LIMIT: usize = 480 * 1024;

/// What to do with a vault clip once it is on this PC.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum After {
    Keep,
    Play,
    Edit,
    Compress,
    CopyFile,
    Show,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    Open,
    Details,
    Do(After),
    Rename,
    Move(String),
    Bookmark(Tag),
    CopyMine,
    NewFolder,
    Delete,
}

pub enum Task {
    Upload {
        /// What to call it in the vault, without its ending.
        name: Option<String>,
        file: PathBuf,
        folder: String,
        meta: Meta,
        /// How to make it smaller first, if at all.
        shrink: Option<(Quality, Option<u32>)>,
        /// Compressing started early, while the one before it uploads.
        ahead: Option<Squeeze>,
        /// The folder may not exist yet, so its path is made first.
        make: bool,
    },
    Download {
        path: String,
        sha: String,
        meta: Meta,
        /// Which vault it is from and who added it.
        from: String,
        after: After,
    },
}

enum Done {
    Uploaded {
        name: String,
        folder: String,
        /// Its size before and after compressing, when it was.
        saved: Option<(u64, u64)>,
        /// Why it went as it was, though compressing was wanted.
        problem: Option<String>,
        /// What was sent and how long that took, and for the compressing the
        /// video's length and the time it took.
        sent: (u64, f64),
        squeezed: Option<(f64, f64)>,
    },
    Downloaded {
        path: PathBuf,
        sha: String,
        meta: Meta,
        from: String,
        after: After,
    },
}

struct Transfer {
    label: String,
    upload: bool,
    stop: Arc<AtomicBool>,
    step: Arc<Mutex<(u64, u64)>>,
    compressing: Arc<AtomicBool>,
    /// The file is on its way, so the next one can be got ready.
    sending: Arc<AtomicBool>,
    meter: speed::Meter,
    /// Which part the meter is measuring.
    measuring: bool,
    done: Option<Slot<Result<Done, String>>>,
}

struct Listing {
    root: &'static str,
    info: Info,
    entries: Vec<Entry>,
}

/// The open details panel and what has been typed into it.
pub struct Details {
    pub entry: Entry,
    pub name: String,
    pub note: String,
    pub tags: Vec<Tag>,
    pub folder: String,
}

/// A vault signed in to: the client, the key it came from and who we are there.
type Joined = Result<(Client, String, Info), String>;

#[derive(Default)]
pub struct VaultState {
    client: Option<Client>,
    pub info: Option<Info>,
    /// "shared" or "mine".
    root: &'static str,
    /// The folder on screen, inside the root. "" is the top.
    pub here: String,
    /// The folder on the Other files page, inside the other-files tree.
    pub files_here: String,
    /// Everything under the root, each with its path inside it.
    pub tree: Vec<Entry>,
    pub view: View,
    /// Showing the files that are not clips, instead of the clips.
    pub other_view: bool,
    pub files_search: String,
    /// Files and folders being dragged on the Other files page, by path.
    files_drag: Vec<String>,
    /// The crumb at the top that the drag is over, as a path inside the root.
    files_over: Option<String>,
    /// Previews of other files, by path and checksum.
    peeks: HashMap<String, Looks>,
    /// The cards that are open.
    open_peek: BTreeSet<String>,
    pub details: Option<Details>,
    pub key_text: String,
    pub web_password: String,
    error: Option<String>,
    loaded: bool,
    listing: Option<Slot<Result<Listing, String>>>,
    /// What the place not on screen held when last seen.
    other_place: Option<Vec<Entry>>,
    joining: Option<Slot<Joined>>,
    change: Option<Slot<Result<(), String>>>,
    /// Bookmarks to save after the change under way, by full path. One at a
    /// time, or an older one could arrive last.
    unsaved: HashMap<String, Meta>,
    waiting: VecDeque<Task>,
    active: Option<Transfer>,
    finished: usize,
    last_upload: Option<(String, String)>,
    /// What compressing saved in this run of uploads.
    before: u64,
    after: u64,
    refreshed: Option<Instant>,
}

pub fn pretty(folder: &str) -> String {
    folder
        .replacen("shared", "Shared", 1)
        .replacen("mine", "My folder", 1)
        .replace('/', " \u{203A} ")
}

/// Whether a name may go into the vault: a clip always, anything else only
/// when the vault allows other files.
fn uploadable(name: &str, others: bool) -> bool {
    (safe::is_clip_name(name) && safe::clean_name(name).is_some())
        || (others && safe::clean_any_name(name).is_some())
}

/// Files in folders, ready to go up with their layout kept.
#[derive(Default)]
pub struct Tree {
    /// Each file and the folder it sits in, as a path below where it goes.
    pub files: Vec<(PathBuf, String)>,
    pub tops: Vec<String>,
    pub folders: usize,
    pub bytes: u64,
    pub skipped: usize,
}

const TREE_DEPTH: usize = 8;
const TREE_FILES: usize = 5000;

fn is_link(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // Shortcuts to other places would take whatever they point at along.
    meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
}

/// Everything under the folders given, and loose files given with them.
pub fn walk_tree(roots: &[PathBuf], others: bool) -> Tree {
    fn go(
        dir: &Path,
        inside: &str,
        depth: usize,
        others: bool,
        tree: &mut Tree,
        seen: &mut HashSet<String>,
    ) {
        let Ok(read) = std::fs::read_dir(dir) else {
            tree.skipped += 1;
            return;
        };
        let mut children: Vec<_> = read.flatten().collect();
        children.sort_by_key(|c| c.file_name());
        for child in children {
            let path = child.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                tree.skipped += 1;
                continue;
            };
            let name = child.file_name().to_string_lossy().into_owned();
            if is_link(&meta)
                || name.eq_ignore_ascii_case("desktop.ini")
                || name.eq_ignore_ascii_case("thumbs.db")
            {
                continue;
            }
            if meta.is_dir() {
                match safe::clean_dir_name(&name) {
                    Some(clean) if depth < TREE_DEPTH => {
                        go(
                            &path,
                            &format!("{inside}/{clean}"),
                            depth + 1,
                            others,
                            tree,
                            seen,
                        );
                    }
                    _ => tree.skipped += 1,
                }
            } else if meta.is_file() && uploadable(&name, others) && tree.files.len() < TREE_FILES {
                tree.bytes += meta.len();
                seen.insert(inside.to_string());
                tree.files.push((path, inside.to_string()));
            } else {
                tree.skipped += 1;
            }
        }
    }
    let mut tree = Tree::default();
    let mut seen = HashSet::new();
    for root in roots {
        let Ok(meta) = std::fs::symlink_metadata(root) else {
            continue;
        };
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if is_link(&meta) {
            continue;
        }
        if meta.is_dir() {
            match safe::clean_dir_name(&name) {
                Some(top) => {
                    tree.tops.push(top.clone());
                    go(root, &top, 0, others, &mut tree, &mut seen);
                }
                None => tree.skipped += 1,
            }
        } else if meta.is_file() && uploadable(&name, others) {
            tree.bytes += meta.len();
            tree.files.push((root.clone(), String::new()));
        } else {
            tree.skipped += 1;
        }
    }
    tree.folders = seen.len();
    tree
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(a, _)| a)
}

/// Sends the clip's preview along, so the vault looks like your library. A
/// big picture is made smaller, and a hiccup is tried again. If it still
/// fails, the server makes one itself.
fn send_preview(client: &Client, file: &Path, path: &str) {
    if !file
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(safe::is_media_name)
    {
        return;
    }
    let Some(bytes) = media::small_preview(file, PREVIEW_LIMIT) else {
        return;
    };
    for attempt in 1..=3 {
        if client.put_thumb(path, &bytes).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(500 * attempt));
    }
}

impl VaultState {
    pub fn restore(&mut self, settings: &Settings, ctx: &egui::Context) {
        self.root = "shared";
        let Some(account) = &settings.vault else {
            return;
        };
        let token = safe::unhex(&account.secret)
            .and_then(|b| data::unprotect(&b))
            .and_then(|b| String::from_utf8(b).ok());
        match token
            .ok_or_else(|| "the saved vault key can't be read, add it again".to_string())
            .and_then(|t| Client::new(&account.url, &t))
        {
            Ok(c) => {
                self.client = Some(c);
                self.reload(ctx);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// For the screenshot mode.
    pub fn demo(&mut self, info: Info, entries: Vec<Entry>) {
        self.client = Client::new("https://vault.example.com", "demo-demo-demo-demo").ok();
        self.info = Some(info);
        self.tree = entries;
        self.root = "shared";
        self.loaded = true;
        self.refreshed = Some(Instant::now());
    }

    pub fn connected(&self) -> bool {
        self.client.is_some()
    }

    pub fn client(&self) -> Option<Client> {
        self.client.clone()
    }

    pub fn can_write(&self) -> bool {
        self.info.as_ref().is_none_or(|i| i.role != "viewer")
    }

    /// The full vault path of something under the current root.
    pub fn full(&self, inside: &str) -> String {
        let root = if self.root.is_empty() {
            "shared"
        } else {
            self.root
        };
        if inside.is_empty() {
            root.to_string()
        } else {
            format!("{root}/{inside}")
        }
    }

    pub fn join(&mut self, url: &str, token: &str, ctx: &egui::Context) {
        let (url, token) = (url.to_string(), token.to_string());
        self.error = None;
        self.joining = Some(background(ctx, move || {
            let client = Client::new(&url, &token)?;
            let info = client.info()?;
            Ok((client, token, info))
        }));
    }

    pub fn reload(&mut self, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let root: &'static str = if self.root == "mine" {
            "mine"
        } else {
            "shared"
        };
        self.root = root;
        self.refreshed = Some(Instant::now());
        self.listing = Some(background(ctx, move || {
            let info = client.info()?;
            let entries = client.all(root)?;
            Ok(Listing {
                root,
                info,
                entries,
            })
        }));
    }

    pub fn switch(&mut self, root: &'static str, ctx: &egui::Context) {
        if self.root != root {
            self.root = root;
            // Shown at once when switching back, while the new list loads.
            let left = self.loaded.then(|| std::mem::take(&mut self.tree));
            let had = std::mem::replace(&mut self.other_place, left);
            self.loaded = had.is_some();
            self.tree = had.unwrap_or_default();
        }
        self.here.clear();
        self.files_here.clear();
        self.view.clear();
        self.view.only = None;
        self.reload(ctx);
    }

    /// Runs a change on the server, then lists again.
    pub fn act(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce(Client) -> Result<(), String> + Send + 'static,
    ) {
        if let Some(client) = self.client.clone() {
            self.error = None;
            self.change = Some(background(ctx, move || work(client)));
        }
    }

    pub fn transferring(&self) -> bool {
        self.active.is_some()
    }

    pub fn queue(&mut self, task: Task) {
        self.waiting.push_back(task);
    }

    pub fn stop_all(&mut self) {
        self.waiting.clear();
        if let Some(t) = &self.active {
            t.stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn forget(&mut self) {
        self.stop_all();
        *self = Self {
            root: "shared",
            ..Default::default()
        };
    }

    /// Where a clip came from, in words, to go with the copy on this PC.
    pub fn origin(&self, entry: &Entry) -> String {
        let info = self.info.as_ref();
        let vault = info.map_or("a vault", |i| i.name.as_str());
        if info.is_some_and(|i| i.user == entry.owner) {
            format!("{vault}, added by you")
        } else if entry.owner.is_empty() {
            vault.to_string()
        } else {
            format!("{vault}, added by {}", entry.owner)
        }
    }

    pub fn entry(&self, inside: &str) -> Option<&Entry> {
        self.tree.iter().find(|e| e.path == inside)
    }

    /// Folders under the root a thing could be moved to, as full paths.
    pub fn folders(&self) -> Vec<String> {
        let mut out = vec![self.full("")];
        out.extend(
            self.tree
                .iter()
                .filter(|e| e.dir && !vault::in_files(&e.path))
                .map(|e| self.full(&e.path)),
        );
        out
    }

    /// Every bookmark used in what is listed.
    pub fn tags(&self) -> Vec<Tag> {
        let mut out: Vec<Tag> = Vec::new();
        for tag in self.tree.iter().flat_map(|e| &e.meta.tags) {
            if !out.iter().any(|t| t.name == tag.name) {
                out.push(tag.clone());
            }
        }
        out
    }

    pub fn open_details(&mut self, inside: &str) {
        let Some(entry) = self.entry(inside).cloned() else {
            return;
        };
        let name = entry
            .name
            .rsplit_once('.')
            .map_or(entry.name.clone(), |(s, _)| s.to_string());
        self.details = Some(Details {
            name: if entry.dir { entry.name.clone() } else { name },
            note: entry.meta.note.clone(),
            tags: entry.meta.tags.clone(),
            folder: self.full(parent_of(&entry.path)),
            entry,
        });
    }

    /// Shows a change to a clip at once and saves it when `poll` gets to it.
    pub fn set_meta(&mut self, inside: &str, meta: Meta) {
        let full = self.full(inside);
        if let Some(e) = self.tree.iter_mut().find(|e| e.path == inside) {
            e.meta = meta.clone();
        }
        self.unsaved.insert(full, meta);
    }

    /// Saves whatever was changed in the details panel.
    pub fn save_details(&mut self, ctx: &egui::Context) {
        let Some(d) = self.details.take() else {
            return;
        };
        if !d.entry.can_change {
            return;
        }
        let path = self.full(&d.entry.path);
        let mut meta = d.entry.meta.clone();
        meta.note = d.note.trim().to_string();
        meta.tags = d.tags.clone();
        let ext = d.entry.name.rsplit_once('.').map(|(_, e)| e.to_string());
        let typed = d.name.trim();
        let name = match ext {
            Some(ext) if !d.entry.dir => format!("{typed}.{ext}"),
            _ => typed.to_string(),
        };
        let new_meta = (meta != d.entry.meta).then_some(meta);
        let new_name = (!typed.is_empty() && name != d.entry.name).then_some(name);
        let current = self.full(parent_of(&d.entry.path));
        let new_folder = (d.folder != current).then_some(d.folder);
        if new_meta.is_none() && new_name.is_none() && new_folder.is_none() {
            return;
        }
        self.act(ctx, move |c| {
            let mut path = path;
            if let Some(meta) = new_meta {
                c.set_meta(&path, &meta)?;
            }
            if let Some(name) = new_name {
                c.rename(&path, &name)?;
                path = format!("{}/{name}", parent_of(&path));
            }
            if let Some(folder) = new_folder {
                c.move_to(&path, &folder)?;
            }
            Ok(())
        });
    }

    /// While a file uploads, the next one is compressed, so it is ready to go.
    fn prepare_next(&mut self) {
        let free = self
            .active
            .as_ref()
            .is_some_and(|t| t.sending.load(Ordering::Relaxed));
        if !free {
            return;
        }
        let next = self.waiting.iter_mut().find_map(|t| match t {
            Task::Upload {
                file,
                shrink: Some(how),
                ahead,
                ..
            } => Some((file, *how, ahead)),
            _ => None,
        });
        if let Some((file, how, ahead @ None)) = next {
            *ahead = Some(Squeeze::start(file.clone(), how));
        }
    }

    /// One transfer at a time, in order.
    fn start_next(&mut self, ctx: &egui::Context, into: PathBuf) {
        if self.active.is_some() {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        let Some(task) = self.waiting.pop_front() else {
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let step = Arc::new(Mutex::new((0, 0)));
        let (s, p, repaint) = (stop.clone(), step.clone(), ctx.clone());
        let compressing = Arc::new(AtomicBool::new(false));
        let squeezing = compressing.clone();
        let sending = Arc::new(AtomicBool::new(false));
        let on_its_way = sending.clone();
        let mut report = move |done: u64, size: u64| {
            if let Ok(mut g) = p.lock() {
                *g = (done, size);
            }
            repaint.request_repaint();
        };
        let (label, upload) = match &task {
            Task::Upload { file, .. } => (file_label(file), true),
            Task::Download { path, .. } => (
                path.rsplit('/').next().unwrap_or_default().to_string(),
                false,
            ),
        };
        let done = background(ctx, move || match task {
            Task::Upload {
                file,
                name,
                folder,
                meta,
                shrink,
                ahead,
                make,
            } => {
                if make {
                    client.ensure_dirs(&folder)?;
                }
                let mut problem = None;
                let mut small = None;
                if let Some(how) = shrink {
                    let job = ahead.unwrap_or_else(|| Squeeze::start(file.clone(), how));
                    squeezing.store(true, Ordering::Relaxed);
                    let made = job.wait(&s, &mut |part| report(u64::from(part), 1000));
                    squeezing.store(false, Ordering::Relaxed);
                    if s.load(Ordering::Relaxed) {
                        return Err("cancelled".into());
                    }
                    match made {
                        Ok(copy) => small = copy,
                        // Better uploaded as it is than not at all.
                        Err(e) => problem = Some(e),
                    }
                    report(0, 0);
                }
                let sending = small.as_ref().map_or(&file, |c| &c.path);
                let size = |p: &std::path::Path| p.metadata().map_or(0, |m| m.len());
                let saved = small.as_ref().map(|c| (size(&file), size(&c.path)));
                let squeezed = small.as_ref().map(|c| (c.clip_secs, c.took_secs));
                let bytes = size(sending);
                let began = Instant::now();
                let wanted = super::send::upload_name(&file, name.as_deref())
                    .ok_or("only clips and screenshots can be uploaded")?;
                let name =
                    client.upload_as(sending, &wanted, &folder, &meta, &s, &mut |done, all| {
                        on_its_way.store(true, Ordering::Relaxed);
                        report(done, all)
                    })?;
                let sent = (bytes, began.elapsed().as_secs_f64());
                // Pictured from your clip, which SimpleClip already knows.
                send_preview(&client, &file, &format!("{folder}/{name}"));
                Ok(Done::Uploaded {
                    name,
                    folder,
                    saved,
                    problem,
                    sent,
                    squeezed,
                })
            }
            Task::Download {
                path,
                sha,
                meta,
                from,
                after,
            } => client
                .download(&path, &into, &s, &mut report)
                .map(|path| Done::Downloaded {
                    path,
                    sha,
                    meta,
                    from,
                    after,
                }),
        });
        self.active = Some(Transfer {
            label,
            upload,
            stop,
            step,
            compressing,
            sending,
            meter: Default::default(),
            measuring: false,
            done: Some(done),
        });
    }
}

impl App {
    /// A copy of a vault clip already on this PC, if it is still there.
    pub fn local_copy(&self, sha: &str, bytes: u64) -> Option<PathBuf> {
        self.settings
            .downloads
            .get(sha)
            .filter(|p| p.metadata().is_ok_and(|m| m.len() == bytes))
            .cloned()
    }

    /// Does something with a vault clip, downloading it first if needed.
    pub fn with_clip(&mut self, ctx: &egui::Context, inside: &str, after: After) {
        let Some(entry) = self.vault.entry(inside).filter(|e| !e.dir).cloned() else {
            return;
        };
        if after == After::Play {
            return self.watch_clip(ctx, inside);
        }
        match self.local_copy(&entry.sha, entry.size) {
            Some(path) => {
                let from = self.vault.origin(&entry);
                if !entry.other {
                    self.annotate(&path, &entry.meta, &from);
                }
                self.use_clip(ctx, &path, after, true);
            }
            None => {
                let path = self.vault.full(inside);
                let from = self.vault.origin(&entry);
                self.vault.queue(Task::Download {
                    path,
                    sha: entry.sha,
                    meta: entry.meta,
                    from,
                    after,
                });
            }
        }
    }

    /// Plays a vault clip straight from the vault, or from this PC if it is
    /// already here.
    pub fn watch_clip(&mut self, ctx: &egui::Context, inside: &str) {
        let Some(entry) = self.vault.entry(inside).filter(|e| !e.dir).cloned() else {
            return;
        };
        self.vault.details = None;
        let local = self.local_copy(&entry.sha, entry.size);
        let remote = local.is_none().then(|| self.vault.client()).flatten();
        let path = self.vault.full(inside);
        let prefs = self.settings.prefs.clone();
        self.watch = Some(Watch::open(ctx, entry, &path, remote, local, &prefs));
    }

    /// A clip on this PC, handed to SimpleClip's own tools.
    fn use_clip(&mut self, ctx: &egui::Context, path: &Path, after: After, was_here: bool) {
        let file = path.display().to_string();
        match after {
            After::Keep => {
                if was_here {
                    self.note(true, format!("Already on this PC: {file}"));
                }
            }
            After::CopyFile => {
                let list = [file];
                let put = clipboard_win::Clipboard::new_attempts(10).and_then(|_open| {
                    clipboard_win::raw::set_file_list_with(&list, clipboard_win::options::DoClear)
                });
                match put {
                    Ok(()) => {
                        self.note(true, "Copied. Paste it in Discord or any chat with Ctrl+V")
                    }
                    Err(_) => self.note(false, "The clipboard is busy, try again"),
                }
            }
            After::Show => {
                use std::os::windows::process::CommandExt;
                let _ = std::process::Command::new("explorer")
                    .raw_arg(format!("/select,\"{file}\""))
                    .spawn();
            }
            After::Play | After::Edit | After::Compress => {
                let what = match after {
                    After::Edit => "edit",
                    After::Compress => "compress",
                    _ => "play",
                };
                if self.ask_host(serde_json::json!({ "do": what, "path": path })) {
                    self.vault.details = None;
                    ctx.request_repaint();
                } else if after == After::Play {
                    let _ = std::process::Command::new("explorer").arg(path).spawn();
                } else {
                    self.note(
                        false,
                        "Editing and compressing need SimpleClip 7.7.0 or later",
                    );
                }
            }
        }
    }

    /// Every upload goes through the warning first.
    pub fn ask_upload(&mut self, ctx: &egui::Context, files: Vec<PathBuf>) {
        if !self.vault.connected() {
            return self.note(false, "Add a vault first");
        }
        if !self.vault.can_write() {
            return self.note(false, "Your key can only look and download");
        }
        let allowed = self.vault.info.as_ref().is_some_and(|i| i.other_files);
        // Clips and other files are kept in different folders: this page decides.
        let others = allowed && self.vault.other_view;
        let parent = if self.vault.other_view {
            self.vault.full(&vault::files_path(&self.vault.files_here))
        } else {
            self.vault.full(&self.vault.here)
        };
        if files.iter().any(|p| p.is_dir()) {
            let tree = walk_tree(&files, others);
            if tree.files.is_empty() {
                return self.note(false, "There is nothing in there that can be uploaded");
            }
            self.dialog = Some(Dialog::UploadFolders {
                folders: tree.folders,
                bytes: tree.bytes,
                skipped: tree.skipped,
                tops: tree.tops,
                files: tree.files,
                parent,
            });
            return;
        }
        let files: Vec<PathBuf> = files
            .into_iter()
            .filter(|p| {
                p.is_file()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| uploadable(n, others))
            })
            .collect();
        if files.is_empty() {
            return self.note(
                false,
                if others {
                    "Those files cannot be uploaded"
                } else if allowed {
                    "Those are not clips. Upload them from the Other files page"
                } else {
                    "Only clips can be uploaded: videos and SimpleClip's own screenshots. The vault owner can allow other files"
                },
            );
        }
        self.open_send(ctx, files, Some(parent));
    }

    /// Saves everything in a vault folder to this PC, one after the other.
    pub fn download_folder(&mut self, inside: &str) {
        let prefix = format!("{inside}/");
        let files: Vec<Entry> = self
            .vault
            .tree
            .iter()
            .filter(|e| !e.dir && e.path.starts_with(&prefix))
            .cloned()
            .collect();
        let mut queued = 0usize;
        for e in files {
            if self.local_copy(&e.sha, e.size).is_some() {
                continue;
            }
            let from = self.vault.origin(&e);
            self.vault.queue(Task::Download {
                path: self.vault.full(&e.path),
                sha: e.sha,
                meta: e.meta,
                from,
                after: After::Keep,
            });
            queued += 1;
        }
        self.note(
            queued > 0,
            match queued {
                0 => "Everything in there is already on this PC".to_string(),
                1 => "Downloading 1 file".to_string(),
                n => format!("Downloading {n} files, one after the other"),
            },
        );
    }

    /// Queues uploads, each under a chosen name or the file's own.
    pub fn upload(&mut self, files: Vec<(PathBuf, Option<String>)>, folder: &str, compress: bool) {
        // The folder for other files is made the first time something goes in.
        let make = vault::full_in_files(folder)
            && folder
                .split_once('/')
                .is_some_and(|(_, inside)| self.vault.entry(inside).is_none());
        let items = files
            .into_iter()
            .map(|(file, name)| (file, name, folder.to_string(), make))
            .collect();
        self.queue_uploads(items, compress);
    }

    /// Queues files that keep their place in folders, making the folders.
    pub fn upload_tree(
        &mut self,
        _ctx: &egui::Context,
        files: Vec<(PathBuf, String)>,
        parent: &str,
    ) {
        let mut made = HashSet::new();
        let items = files
            .into_iter()
            .map(|(file, inside)| {
                let folder = if inside.is_empty() {
                    parent.to_string()
                } else {
                    format!("{parent}/{inside}")
                };
                // One upload per folder makes it, the rest find it there.
                let make = made.insert(folder.clone());
                (file, None, folder, make)
            })
            .collect();
        self.queue_uploads(items, false);
    }

    fn queue_uploads(
        &mut self,
        files: Vec<(PathBuf, Option<String>, String, bool)>,
        compress: bool,
    ) {
        let library = media::Library::load();
        let prefs = &self.settings.prefs;
        let how = compress.then(|| (prefs.quality, prefs.fps_limit()));
        for (file, name, folder, make) in files {
            let mut meta = media::meta_of(&file, &library);
            if !self.settings.prefs.send_details {
                meta.keep_private();
            }
            let clip = file
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(safe::is_clip_name);
            let squeeze = clip && !media::already_compressed(&file, &library);
            self.vault.queue(Task::Upload {
                name,
                file,
                folder,
                meta,
                shrink: how.filter(|_| squeeze),
                ahead: None,
                make,
            });
        }
    }

    fn ask_delete(&mut self, ids: &[String]) {
        let other_view = self.vault.other_view;
        for id in ids {
            if self.vault.entry(id).is_some_and(|e| e.dir) {
                if let Some(why) = folder_guard(&self.vault.tree, id, other_view) {
                    return self.note(false, why);
                }
            }
        }
        let paths: Vec<String> = ids
            .iter()
            .filter(|id| self.vault.entry(id).is_some_and(|e| e.can_change))
            .map(|id| self.vault.full(id))
            .collect();
        if paths.is_empty() {
            return self.note(false, "Those belong to someone else");
        }
        let folders = ids
            .iter()
            .any(|id| self.vault.entry(id).is_some_and(|e| e.dir));
        let skipped = ids.len() - paths.len();
        let held: Vec<String> = ids
            .iter()
            .filter(|id| self.vault.entry(id).is_some_and(|e| e.dir && e.can_change))
            .map(|id| what_is_in(&self.vault.tree, id))
            .filter(|w| !w.is_empty())
            .collect();
        self.dialog = Some(Dialog::DeleteInVault {
            paths,
            folders,
            skipped,
            held: held.join("; "),
        });
    }

    pub fn vault_move(&mut self, ctx: &egui::Context, ids: &[String], to: String) {
        let paths: Vec<String> = ids.iter().map(|id| self.vault.full(id)).collect();
        self.vault.view.clear();
        self.vault.act(ctx, move |c| {
            let mut first = Ok(());
            for path in &paths {
                if let Err(e) = c.move_to(path, &to) {
                    first = first.and(Err(e));
                }
            }
            first
        });
    }

    fn run(&mut self, ctx: &egui::Context, command: Cmd, ids: Vec<String>) {
        let Some(first) = ids.first().cloned() else {
            return;
        };
        match command {
            Cmd::Open => self.open_item(ctx, &first),
            Cmd::Details => self.vault.open_details(&first),
            Cmd::Do(after) => {
                for id in &ids {
                    self.with_clip(ctx, id, after);
                }
            }
            Cmd::Rename => {
                let name = self
                    .vault
                    .entry(&first)
                    .map(|e| e.name.clone())
                    .unwrap_or_default();
                // The ending stays as it is, so only the name is edited.
                let folder = self.vault.entry(&first).is_some_and(|e| e.dir);
                let (name, ext) = match name.rsplit_once('.') {
                    Some((stem, ext)) if !folder => (stem.to_string(), format!(".{ext}")),
                    _ => (name, String::new()),
                };
                self.dialog = Some(Dialog::Rename {
                    path: self.vault.full(&first),
                    name,
                    ext,
                    started: false,
                });
            }
            Cmd::Move(to) => self.vault_move(ctx, &ids, to),
            Cmd::Bookmark(tag) => {
                let changes: Vec<(String, Meta)> = ids
                    .iter()
                    .filter_map(|id| self.vault.entry(id).filter(|e| e.can_change && !e.dir))
                    .map(|e| {
                        let mut meta = e.meta.clone();
                        media::toggle_tag(&mut meta.tags, &tag);
                        (e.path.clone(), meta)
                    })
                    .collect();
                for (inside, meta) in changes {
                    self.vault.set_meta(&inside, meta);
                }
            }
            Cmd::CopyMine => {
                let paths: Vec<String> = ids
                    .iter()
                    .filter(|id| self.vault.entry(id).is_some_and(|e| !e.dir))
                    .map(|id| self.vault.full(id))
                    .collect();
                self.note(true, "Copying to My folder");
                self.vault.view.clear();
                self.vault.act(ctx, move |c| {
                    paths.iter().try_for_each(|p| c.copy_to(p, "mine"))
                });
            }
            Cmd::NewFolder => {
                let here = if self.vault.other_view {
                    vault::files_path(&self.vault.files_here)
                } else {
                    self.vault.here.clone()
                };
                let parent = self.vault.full(&here);
                self.dialog = Some(Dialog::NewFolder {
                    parent,
                    name: String::new(),
                });
            }
            Cmd::Delete => self.ask_delete(&ids),
        }
    }

    fn open_item(&mut self, ctx: &egui::Context, id: &str) {
        match self.vault.entry(id) {
            Some(e) if e.dir => {
                self.vault.here = id.to_string();
                self.vault.view.only = None;
                self.vault.view.search.clear();
                self.vault.view.clear();
            }
            Some(_) if self.settings.prefs.click_watches => self.watch_clip(ctx, id),
            Some(_) => self.vault.open_details(id),
            None => {}
        }
    }
}

pub fn poll(app: &mut App, ctx: &egui::Context) {
    if let Some(got) = take(&mut app.vault.joining) {
        match got {
            Ok((client, token, info)) => match data::protect(token.as_bytes()) {
                Some(sealed) => {
                    app.settings.vault = Some(VaultAccount {
                        url: client.url().into(),
                        secret: safe::hex(&sealed),
                    });
                    app.store();
                    app.note(true, format!("Added {}", info.name));
                    app.vault.client = Some(client);
                    app.vault.key_text.clear();
                    app.vault.switch("shared", ctx);
                }
                None => app.vault.error = Some("Windows couldn't encrypt the vault key".into()),
            },
            Err(e) => app.vault.error = Some(e),
        }
    }
    if let Some(got) = take(&mut app.vault.listing) {
        match got {
            Ok(l) if l.root == app.vault.root => {
                app.vault.info = Some(l.info);
                app.vault.tree = l.entries;
                let quiet = app.vault.unsaved.is_empty() && app.vault.change.is_none();
                if let Some(w) = app.watch.as_mut().filter(|_| quiet) {
                    // What the vault says wins, so a change it refused is undone.
                    if let Some(e) = app.vault.entry(&w.entry.path) {
                        w.entry.meta = e.meta.clone();
                    }
                }
                let place = place(app);
                app.fresh.listed(&place, &app.vault.tree);
                app.vault.loaded = true;
                app.vault.error = None;
                let here = app.vault.here.clone();
                if !here.is_empty() && !app.vault.entry(&here).is_some_and(|e| e.dir) {
                    app.vault.here.clear();
                }
            }
            Ok(_) => {}
            Err(e) => app.vault.error = Some(e),
        }
    }
    if let Some(got) = take(&mut app.vault.change) {
        app.vault.reload(ctx);
        if let Err(e) = got {
            app.note(false, e);
        }
    }
    if app.vault.change.is_none() && !app.vault.unsaved.is_empty() {
        let changes = std::mem::take(&mut app.vault.unsaved);
        app.vault.act(ctx, move |c| {
            changes.iter().try_for_each(|(p, m)| c.set_meta(p, m))
        });
    }
    let finished = app
        .vault
        .active
        .as_mut()
        .and_then(|t| take(&mut t.done).map(|r| (r, t.upload, t.label.clone())));
    if let Some((result, upload, label)) = finished {
        app.vault.active = None;
        match result {
            Ok(Done::Uploaded {
                name,
                folder,
                saved,
                problem,
                sent,
                squeezed,
            }) => {
                app.vault.finished += 1;
                app.settings.rates.learn_upload(sent.0, sent.1);
                if let Some((clip, took)) = squeezed {
                    app.settings.rates.learn_squeeze(clip, took);
                }
                app.store();
                if let Some(why) = problem {
                    app.note(false, format!("{name} was uploaded uncompressed: {why}"));
                }
                if let Some((before, after)) = saved {
                    app.vault.before += before;
                    app.vault.after += after;
                }
                app.vault.last_upload = Some((name, folder));
            }
            Ok(Done::Downloaded {
                path,
                sha,
                meta,
                from,
                after,
            }) => {
                app.settings.downloads.insert(sha, path.clone());
                app.store();
                let clip = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(safe::is_clip_name);
                if clip {
                    // Now an ordinary clip of yours, with its notes and bookmarks.
                    app.annotate(&path, &meta, &from);
                    app.ask_host(serde_json::json!({ "do": "rescan" }));
                }
                // A whole folder saved at once says so once, at the end.
                if after == After::Keep && app.vault.waiting.is_empty() {
                    app.note(true, format!("Saved {}", path.display()));
                }
                app.use_clip(ctx, &path, after, false);
            }
            Err(e) => app.note(false, format!("{label}: {e}")),
        }
        let more_uploads = app
            .vault
            .waiting
            .iter()
            .any(|t| matches!(t, Task::Upload { .. }));
        if upload && !more_uploads {
            sum_up(app);
            app.vault.reload(ctx);
        }
    }
    let into = app.settings.download_dir();
    app.vault.start_next(ctx, into);
    app.vault.prepare_next();
}

/// Says what a run of uploads managed, once none are left, even if the last one
/// failed or was cancelled.
fn sum_up(app: &mut App) {
    let n = std::mem::take(&mut app.vault.finished);
    let before = std::mem::take(&mut app.vault.before);
    let after = std::mem::take(&mut app.vault.after);
    let Some((name, folder)) = app.vault.last_upload.take() else {
        return;
    };
    let what = if n == 1 { name } else { format!("{n} items") };
    let mut text = format!("Uploaded {what} to {}", pretty(&folder));
    if before > 0 {
        text += &format!(
            ", compressed from {} to {}",
            safe::size_text(before),
            safe::size_text(after)
        );
    }
    app.tell(&text);
    app.note(true, text);
}

pub fn transfer_bar(app: &mut App, ui: &mut egui::Ui) {
    // What is still queued, for a time covering the lot.
    let (mut waiting, mut queued_bytes) = (0usize, 0u64);
    for task in &app.vault.waiting {
        waiting += 1;
        if let Task::Upload { file, shrink, .. } = task {
            let bytes = file.metadata().map_or(0, |m| m.len());
            queued_bytes +=
                speed::guess(bytes, app.facts.get(file), *shrink, &app.settings.rates).after;
        }
    }
    let upload_rate = app.settings.rates.upload;
    let Some(t) = &mut app.vault.active else {
        return;
    };
    let (done, size) = t.step.lock().map(|g| *g).unwrap_or_default();
    let compressing = t.compressing.load(Ordering::Relaxed);
    if t.measuring != compressing {
        t.measuring = compressing;
        t.meter = Default::default();
    }
    if size > 0 {
        t.meter.add(Instant::now(), done);
    }
    let left = t.meter.left(size);
    let mut parts = Vec::new();
    if compressing {
        parts.push(format!("Compressing {}", t.label));
        parts.push(format!("{}%", done * 100 / size.max(1)));
    } else if size == 0 {
        parts.push(format!("Preparing {}", t.label));
    } else {
        let verb = if t.upload { "Uploading" } else { "Downloading" };
        parts.push(format!("{verb} {}", t.label));
        parts.push(format!(
            "{} of {}",
            safe::size_text(done),
            safe::size_text(size)
        ));
        if done >= size && t.upload {
            parts.push("the vault is checking it".into());
        } else if let Some(rate) = t.meter.rate() {
            parts.push(format!("{}/s", safe::size_text(rate as u64)));
        }
    }
    if let Some(left) = left.filter(|_| done < size) {
        parts.push(format!("{} left", speed::time_text(left)));
    }
    if waiting > 0 {
        let mut more = format!("{waiting} more waiting");
        let rate = t
            .meter
            .rate()
            .filter(|_| !compressing)
            .unwrap_or(upload_rate);
        if rate > 0.0 && queued_bytes > 0 {
            let all = left.unwrap_or(0.0) + queued_bytes as f64 / rate;
            more += &format!(", about {} in all", speed::time_text(all));
        }
        parts.push(more);
    }
    let text = parts.join("  \u{2022}  ");
    let part = done as f32 / size.max(1) as f32;
    ui.horizontal(|ui| {
        if quiet_button(ui, None, "Cancel").clicked() {
            t.stop.store(true, Ordering::Relaxed);
        }
        let accent = pal_ui(ui).accent;
        ui.add(egui::ProgressBar::new(part).fill(accent).text(text));
    });
    ui.ctx().request_repaint_after(Duration::from_millis(250));
}

/// The vault's listing as library items.
/// Which vault, and which side of it, the "New" labels are about.
fn place(app: &App) -> String {
    let url = app.settings.vault.as_ref().map_or("", |v| v.url.as_str());
    format!("{url} {}", app.vault.root)
}

fn is_new(app: &App, place: &str, e: &Entry) -> bool {
    app.vault
        .info
        .as_ref()
        .is_some_and(|i| app.fresh.is_new(place, e, &i.user))
}

/// How many new files a folder holds, at any depth, of those `counts` takes.
fn new_where(app: &App, place: &str, counts: impl Fn(&Entry) -> bool) -> usize {
    app.vault
        .tree
        .iter()
        .filter(|e| counts(e) && is_new(app, place, e))
        .count()
}

/// A file that belongs on the Clips side.
fn is_clip(e: &Entry) -> bool {
    !e.other && !vault::in_files(&e.path)
}

/// Remembers the new files that are in front of you.
fn looked(app: &mut App, ui: &egui::Ui, paths: &[String]) {
    let marks: Vec<String> = if ui.is_enabled() && alert::watching(&app.alerts) {
        paths
            .iter()
            .filter_map(|p| app.vault.entry(p))
            .map(fresh::mark)
            .collect()
    } else {
        Vec::new()
    };
    let place = place(app);
    app.fresh.look(&place, &marks, Instant::now());
}

pub fn items(app: &App) -> Vec<Item> {
    let place = place(app);
    app.vault
        .tree
        .iter()
        .filter(|e| is_clip(e))
        .map(|e| {
            let inside = format!("{}/", e.path);
            let when = |e: &Entry| {
                if e.meta.taken > 0 {
                    e.meta.taken
                } else {
                    e.added
                }
            };
            let held: Vec<&Entry> = if e.dir {
                app.vault
                    .tree
                    .iter()
                    .filter(|o| !o.dir && is_clip(o) && o.path.starts_with(&inside))
                    .collect()
            } else {
                Vec::new()
            };
            // A folder is as new as its newest clip, and looks like it.
            let taken = held.iter().map(|o| when(o)).max().unwrap_or(when(e));
            let face = if e.dir {
                held.iter()
                    .copied()
                    .filter(|o| o.thumb)
                    .max_by_key(|o| when(o))
            } else {
                Some(e).filter(|e| e.thumb)
            };
            let on_pc = !e.dir && app.local_copy(&e.sha, e.size).is_some();
            Item {
                id: e.path.clone(),
                name: e.name.clone(),
                game: if e.meta.game.is_empty() {
                    media::game_of(&e.name)
                } else {
                    e.meta.game.clone()
                },
                taken: media::from_unix(taken),
                bytes: e.size + held.iter().map(|o| o.size).sum::<u64>(),
                folder: parent_of(&e.path).to_string(),
                tags: e.meta.tags.clone(),
                note: e.meta.note.clone(),
                owner: e.owner.clone(),
                dir: e.dir,
                count: if e.dir {
                    app.vault
                        .tree
                        .iter()
                        .filter(|o| o.path.starts_with(&inside) && parent_of(&o.path) == e.path)
                        .count()
                } else {
                    0
                },
                preview: if let Some(face) = face {
                    Source::Vault {
                        sha: face.sha.clone(),
                        path: app.vault.full(&face.path),
                    }
                } else if let Some(local) = app.local_copy(&e.sha, e.size).filter(|_| on_pc) {
                    Source::Local(local)
                } else {
                    Source::None
                },
                can_change: e.can_change,
                badge: on_pc.then_some("On this PC"),
                new: if e.dir {
                    new_where(app, &place, |o| is_clip(o) && o.path.starts_with(&inside))
                } else {
                    usize::from(is_new(app, &place, e))
                },
            }
        })
        .collect()
}

/// The right-click menu, in the order of the one in Clips.
fn menu(chosen: &[&Item], folders: &[String], tags: &[Tag], mine: bool) -> Vec<Menu<Cmd>> {
    let one = chosen.len() == 1;
    let clips = chosen.iter().all(|i| !i.dir);
    let owned = chosen.iter().all(|i| i.can_change);
    let item = |label: &str, c: Cmd| Menu::Item(label.to_string(), c);
    let mut out = Vec::new();
    if one && !clips {
        out.push(item("Open", Cmd::Open));
    }
    if one && clips {
        out.push(item("Watch", Cmd::Do(After::Play)));
        if !chosen[0].is_image() {
            out.push(item("Edit", Cmd::Do(After::Edit)));
        }
        out.push(Menu::Line);
        out.push(item("Copy file", Cmd::Do(After::CopyFile)));
        if !chosen[0].is_image() {
            out.push(item("Compress for Discord", Cmd::Do(After::Compress)));
        }
    }
    if clips {
        out.push(item("Download", Cmd::Do(After::Keep)));
        if one {
            out.push(item("Show on this PC", Cmd::Do(After::Show)));
        }
        out.push(Menu::Line);
        if one {
            if owned {
                out.push(item("Rename", Cmd::Rename));
            }
            out.push(item("Notes and details\u{2026}", Cmd::Details));
        }
        if owned && !tags.is_empty() {
            let list = tags
                .iter()
                .map(|t| {
                    let has = chosen
                        .iter()
                        .all(|i| i.tags.iter().any(|x| x.name == t.name));
                    let mark = if has { "\u{2713}  " } else { "     " };
                    (format!("{mark}{}", t.name), Cmd::Bookmark(t.clone()))
                })
                .collect();
            out.push(Menu::Sub("Bookmarks".into(), list));
        }
        if !mine {
            out.push(item("Copy to My folder", Cmd::CopyMine));
        }
    } else if one && owned {
        out.push(item("Rename", Cmd::Rename));
    }
    if owned {
        let list = folders
            .iter()
            .filter(|f| !chosen.iter().any(|i| i.dir && f.ends_with(&i.id)))
            .map(|f| (pretty(f), Cmd::Move(f.clone())))
            .chain(std::iter::once(if mine {
                (
                    "Shared (everyone can see it)".to_string(),
                    Cmd::Move("shared".into()),
                )
            } else {
                ("My folder".to_string(), Cmd::Move("mine".into()))
            }))
            .collect();
        out.push(Menu::Sub("Move to folder".into(), list));
        out.push(Menu::Line);
        out.push(item("Delete", Cmd::Delete));
    }
    out
}

pub fn show(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    super::heading(app, ui, "Vault", "Your clips on your own server.");
    if !app.vault.connected() {
        return join_card(app, ui);
    }
    if app.vault.refreshed.is_none_or(|t| t.elapsed() > REFRESH)
        && app.vault.listing.is_none()
        && app.shots_off()
    {
        app.vault.reload(ctx);
    }
    storage_line(app, ui);
    if let Some(e) = &app.vault.error {
        let red = pal_ui(ui).red;
        widgets::warning(ui, red, e);
    }
    places(app, ui, ctx);
    ui.add_space(4.0);
    if app.vault.other_view {
        return files_view(app, ui, ctx);
    }
    let mut command: Option<Cmd> = None;
    let writer = app.vault.can_write();
    {
        let mut upload = false;
        let mut refresh = false;
        let mut list = app.vault.view.list;
        let people = app.vault.root != "mine";
        library::sort_bar(ui, &mut app.vault.view, people, |ui| {
            if writer {
                upload = primary_button(ui, Some(icon::ADD), "Upload clips").clicked();
                if quiet_button(ui, Some(icon::FOLDER), "New folder").clicked() {
                    command = Some(Cmd::NewFolder);
                }
            }
            if widgets::icon_button(
                ui,
                if list { "\u{E80A}" } else { "\u{E8FD}" },
                if list { "Grid" } else { "List" },
                if list {
                    "Show as a grid"
                } else {
                    "Show as a list"
                },
                false,
            )
            .clicked()
            {
                list = !list;
            }
            refresh =
                widgets::icon_button(ui, icon::REFRESH, "Refresh", "Refresh", false).clicked();
        });
        app.vault.view.list = list;
        if upload {
            let folder = app.vault.full(&app.vault.here);
            app.open_picker(Target::Vault(folder));
        }
        if refresh {
            app.vault.reload(ctx);
        }
    }
    if let Some(c) = command {
        let here = app.vault.here.clone();
        app.run(ctx, c, vec![here]);
    }
    selection_bar(app, ui, ctx);

    if !app.vault.loaded && app.vault.listing.is_some() {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| ui.spinner());
        return;
    }
    let list = items(app);
    let folders = app.vault.folders();
    let tags = palette(app);
    let mine = app.vault.root == "mine";
    let make = |chosen: &[&Item]| menu(chosen, &folders, &tags, mine);
    let empty = if writer {
        "This folder is empty. Press Upload clips, or drag clips onto this page."
    } else {
        "This folder is empty."
    };
    let setup = Setup {
        picking: false,
        menu: &make,
        empty,
    };
    let here = app.vault.here.clone();
    let mut view = std::mem::take(&mut app.vault.view);
    let outs = library::show(ui, &mut view, &mut app.thumbs, &list, &here, &setup);
    app.vault.view = view;
    let seen = app.vault.view.looked.clone();
    looked(app, ui, &seen);
    for out in outs {
        match out {
            Out::Open(id) => app.open_item(ctx, &id),
            Out::Menu(c, ids) => app.run(ctx, c, ids),
            Out::Drop(ids, folder) => {
                let to = app.vault.full(&folder);
                app.vault_move(ctx, &ids, to);
            }
            Out::Delete(ids) => app.ask_delete(&ids),
            Out::Rename(id) => app.run(ctx, Cmd::Rename, vec![id]),
            Out::Up => {
                if !app.vault.here.is_empty() {
                    app.vault.here = parent_of(&app.vault.here).to_string();
                    app.vault.view.clear();
                }
            }
        }
    }
}

/// Whether this page should offer the other files at all: the vault knows
/// them, and they are allowed or already there, or you run it.
fn has_other_files(app: &App) -> bool {
    app.vault.info.as_ref().is_some_and(|i| {
        i.knows_files()
            && (i.other_files
                || i.role == "admin"
                || app
                    .vault
                    .tree
                    .iter()
                    .any(|e| e.other || (vault::in_files(&e.path) && !e.dir)))
    })
}

/// The switch between clips and other files. True when the other files are
/// the ones to show.
fn kinds(app: &mut App, ui: &mut egui::Ui) -> bool {
    if !has_other_files(app) {
        app.vault.other_view = false;
        return false;
    }
    let count = app
        .vault
        .tree
        .iter()
        .filter(|e| !e.dir && (e.other || vault::in_files(&e.path)))
        .count();
    let place = place(app);
    let new_clips = new_where(app, &place, is_clip);
    let new_files = new_where(app, &place, |e| !is_clip(e));
    let clips = if new_clips > 0 {
        format!("Clips ({new_clips} new)")
    } else {
        "Clips".to_string()
    };
    let others = match (count, new_files) {
        (0, _) => "Other files".to_string(),
        (_, 0) => format!("Other files ({count})"),
        _ => format!("Other files ({count}, {new_files} new)"),
    };
    let mut now = app.vault.other_view;
    ui.add_space(6.0);
    widgets::segmented(
        ui,
        &mut now,
        &[(false, clips.as_str()), (true, others.as_str())],
    );
    app.vault.other_view = now;
    now
}

/// What was fetched to show for one file, or is still on its way.
#[derive(Default)]
pub struct Looks {
    slot: Option<Slot<Peek>>,
    got: Option<Peek>,
    /// The pictures in `got`, once they are on the graphics card.
    pics: Vec<egui::TextureHandle>,
}

impl VaultState {
    /// Opens a card with a made-up preview, for the screenshot mode.
    pub fn demo_peek(&mut self, path: &str, peek: Peek) {
        let key = format!("{path}:");
        self.open_peek.insert(key.clone());
        self.peeks.insert(
            key,
            Looks {
                slot: None,
                got: Some(peek),
                pics: Vec::new(),
            },
        );
    }
}

/// A small coloured label, such as "Runs code".
fn tag(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    let p = pal_ui(ui);
    let fill = theme::mix(p.card, color, 0.18);
    let color = theme::readable(color, p.text, &[fill]);
    egui::Frame::none()
        .fill(fill)
        .rounding(egui::Rounding::same(99.0))
        .inner_margin(egui::Margin::symmetric(8.0, 1.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(color));
        });
}

/// What opening a card shows: facts, a picture, the start of a text, the
/// names in an archive.
fn peek_panel(ui: &mut egui::Ui, key: &str, looks: Option<&mut Looks>) {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(p.bg)
        .rounding(egui::Rounding::same(theme::radius::CONTROL))
        .stroke(egui::Stroke::new(1.0_f32, p.line))
        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            let Some(Looks {
                got: Some(got),
                pics,
                ..
            }) = looks
            else {
                return small(ui, "Loading the preview\u{2026}");
            };
            let blocks = match got {
                Peek::Nothing(why) => return small(ui, *why),
                Peek::Blocks(blocks) => blocks,
            };
            let mut shown_pics = 0;
            for (n, block) in blocks.iter().enumerate() {
                if n > 0 {
                    ui.add_space(8.0);
                }
                match block {
                    Block::Picture(pic) => {
                        if pics.len() <= shown_pics {
                            let image =
                                egui::ColorImage::from_rgba_unmultiplied([pic.w, pic.h], &pic.rgba);
                            pics.push(ui.ctx().load_texture(
                                format!("peek-{key}-{shown_pics}"),
                                image,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                        let tex = &pics[shown_pics];
                        shown_pics += 1;
                        let room = egui::vec2(ui.available_width().min(480.0), 320.0);
                        let fit = (room.x / pic.w as f32).min(room.y / pic.h as f32).min(2.0);
                        let size = egui::vec2(pic.w as f32, pic.h as f32) * fit;
                        ui.add(
                            egui::Image::new(egui::load::SizedTexture::new(tex.id(), size))
                                .rounding(egui::Rounding::same(6.0)),
                        );
                    }
                    Block::Rows(rows) => {
                        egui::Grid::new(format!("peek-rows-{key}-{n}"))
                            .num_columns(2)
                            .min_row_height(16.0)
                            .spacing([16.0, 2.0])
                            .show(ui, |ui| {
                                for (label, value) in rows {
                                    ui.label(RichText::new(*label).size(12.5).color(p.text_2));
                                    ui.label(RichText::new(value).size(12.5).color(p.text));
                                    ui.end_row();
                                }
                            });
                    }
                    Block::Lines { lines, more } => {
                        for line in lines {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(if line.is_empty() { " " } else { line })
                                        .monospace()
                                        .size(12.0)
                                        .color(p.text),
                                )
                                .truncate(),
                            );
                        }
                        if *more {
                            small(ui, "\u{2026} the start of the file only");
                        }
                    }
                    Block::Prose { lines, more } => {
                        for line in lines {
                            ui.label(RichText::new(line).size(12.5).color(p.text));
                        }
                        if *more {
                            small(ui, "\u{2026} the start of the document only");
                        }
                    }
                    Block::Names { names, summary } => {
                        for name in names {
                            ui.add(
                                egui::Label::new(RichText::new(name).size(12.5).color(p.text))
                                    .truncate(),
                            );
                        }
                        small(ui, summary);
                    }
                    Block::Table { rows, more } => {
                        egui::Grid::new(format!("peek-table-{key}-{n}"))
                            .spacing([18.0, 3.0])
                            .striped(true)
                            .show(ui, |ui| {
                                for (r, cells) in rows.iter().enumerate() {
                                    for cell in cells {
                                        let color = if r == 0 { p.text_2 } else { p.text };
                                        ui.label(
                                            RichText::new(cell).monospace().size(12.0).color(color),
                                        );
                                    }
                                    ui.end_row();
                                }
                            });
                        if *more {
                            small(ui, "\u{2026} the first rows only");
                        }
                    }
                    Block::Warn(text) => {
                        ui.label(
                            RichText::new(format!("\u{26A0}  {text}"))
                                .size(12.5)
                                .color(theme::readable(p.orange, p.text, &[p.bg])),
                        );
                    }
                    Block::Note(text) => small(ui, text),
                }
            }
        });
}

/// A file's picture on its card: the vault's preview when it has one, or the
/// tile for its kind.
fn card_picture(app: &mut App, ui: &mut egui::Ui, e: &Entry) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(64.0, 64.0), egui::Sense::hover());
    if e.thumb && !e.sha.is_empty() {
        let source = Source::Vault {
            sha: e.sha.clone(),
            path: app.vault.full(&e.path),
        };
        if let Some(texture) = app.thumbs.get(&source) {
            let p = pal_ui(ui);
            let round = egui::Rounding::same(8.0);
            ui.painter().rect_filled(rect, round, p.card_hi);
            let tex = texture.size_vec2();
            let fit = (rect.width() / tex.x).min(rect.height() / tex.y);
            let inner = egui::Rect::from_center_size(rect.center(), tex * fit);
            egui::Image::new(egui::load::SizedTexture::new(texture.id(), inner.size()))
                .rounding(round)
                .paint_at(ui, inner);
            ui.painter()
                .rect_stroke(rect, round, egui::Stroke::new(1.0_f32, p.line));
            return;
        }
    }
    peek::tile(ui, rect, &e.name);
}

/// Files that are not clips, and the folders they sit in, as cards: saved to
/// this PC on request, never opened here.
fn files_view(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    egui::ScrollArea::vertical()
        .id_salt("other-files")
        .auto_shrink([false, false])
        .show(ui, |ui| files_body(app, ui, ctx));
}

/// A grab area behind a card, placed where the card was last drawn. It has to
/// come before the card's own buttons, or it would take their clicks.
fn grab_behind(ui: &egui::Ui, id: egui::Id) -> Option<egui::Response> {
    let rect: egui::Rect = ui.data(|d| d.get_temp(id))?;
    Some(ui.interact(rect, id, egui::Sense::drag()))
}

/// Whether the pointer is over this place, outlined so a drop is seen to land.
fn drop_here(ui: &egui::Ui, rect: egui::Rect, p: &theme::Palette, round: f32) -> bool {
    let over = ui
        .ctx()
        .pointer_interact_pos()
        .is_some_and(|at| rect.contains(at));
    if over {
        ui.painter().rect_stroke(
            rect,
            egui::Rounding::same(round),
            egui::Stroke::new(2.0_f32, p.accent),
        );
    }
    over
}

/// What is inside a folder, counted all the way down.
struct Inside {
    files: usize,
    bytes: u64,
    clips: usize,
    folders: usize,
}

fn inside(tree: &[Entry], dir: &str) -> Inside {
    let prefix = format!("{dir}/");
    let mut out = Inside {
        files: 0,
        bytes: 0,
        clips: 0,
        folders: 0,
    };
    let files_tree = vault::in_files(dir);
    for e in tree.iter().filter(|e| e.path.starts_with(&prefix)) {
        if e.dir {
            if parent_of(&e.path) == dir {
                out.folders += 1;
            }
        } else if e.other || files_tree {
            out.files += 1;
            out.bytes += e.size;
        } else {
            out.clips += 1;
        }
    }
    out
}

/// Why a folder may not be deleted from this page, if it may not. Clips and
/// other files are kept apart: a folder holding the other kind is never taken
/// away from here, however it got there.
fn folder_guard(tree: &[Entry], path: &str, other_view: bool) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let held = inside(tree, path);
    if other_view && held.clips > 0 {
        Some(format!(
            "\"{name}\" has {} in it. Delete or move those from the Clips page first",
            plural(held.clips, "clip", "clips")
        ))
    } else if !other_view && held.files > 0 {
        Some(format!(
            "\"{name}\" has {} in it. Delete or move those from the Other files page first",
            plural(held.files, "other file", "other files")
        ))
    } else {
        None
    }
}

/// What goes with a folder, in words.
fn what_is_in(tree: &[Entry], path: &str) -> String {
    let held = inside(tree, path);
    let prefix = format!("{path}/");
    let folders = tree
        .iter()
        .filter(|e| e.dir && e.path.starts_with(&prefix))
        .count();
    let mut parts = Vec::new();
    if held.clips > 0 {
        parts.push(plural(held.clips, "clip", "clips"));
    }
    if held.files > 0 {
        parts.push(plural(held.files, "other file", "other files"));
    }
    if folders > 0 {
        parts.push(plural(folders, "folder", "folders"));
    }
    parts.join(", ")
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn files_body(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let p = pal_ui(ui);
    let info = app.vault.info.clone().unwrap_or_default();
    let writer = app.vault.can_write();
    let (mut upload, mut upload_folder, mut new_folder, mut refresh) = (false, false, false, false);
    let mut allow: Option<bool> = None;
    if info.role == "admin" {
        widgets::section(ui, None, |s| {
            s.row(
                "Members can upload any kind of file",
                "Off unless you turn it on. Clips can always be uploaded.",
                |ui| {
                    let was = info.other_files_setting.unwrap_or(false);
                    let mut on = was;
                    if widgets::toggle(ui, &mut on).changed() && on != was {
                        allow = Some(on);
                    }
                },
            );
        });
    }
    ui.horizontal_wrapped(|ui| {
        library::search_box(ui, &mut app.vault.files_search);
        if writer && info.other_files {
            upload = primary_button(ui, Some(icon::ADD), "Upload files").clicked();
            upload_folder = quiet_button(ui, Some(icon::FOLDER), "Upload folder").clicked();
        }
        if writer {
            new_folder = quiet_button(ui, Some(icon::FOLDER), "New folder").clicked();
        }
        refresh = widgets::icon_button(ui, icon::REFRESH, "Refresh", "Refresh", false).clicked();
    });
    if refresh {
        app.vault.reload(ctx);
    }
    if let Some(on) = allow {
        app.vault.act(ctx, move |c| c.set_other_files(on));
    }
    if upload {
        let files = app.browse_any_files();
        app.ask_upload(ctx, files);
    }
    if upload_folder {
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            app.ask_upload(ctx, vec![dir]);
        }
    }
    if new_folder {
        let here = app.vault.here.clone();
        app.run(ctx, Cmd::NewFolder, vec![here]);
    }
    ui.add_space(4.0);

    // Other files have a tree of their own, kept apart from the clips. Files
    // that were put among the clips before that are listed at the top.
    let here = app.vault.files_here.clone();
    let needle = app.vault.files_search.trim().to_lowercase();
    let in_tree = |e: &Entry| vault::in_files(&e.path) && e.path != vault::FILES_DIR;
    let any_files = app
        .vault
        .tree
        .iter()
        .any(|e| !e.dir && (e.other || vault::in_files(&e.path)));
    let any_folders = app.vault.tree.iter().any(|e| e.dir && in_tree(e));
    if !any_files && !any_folders {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            if info.other_files {
                ui.label(RichText::new("No other files yet").size(16.0).color(p.text));
                small(
                    ui,
                    "Press Upload files or Upload folder, or drag them onto this page. Anyone \
with a key that can upload can add them.",
                );
            } else if info.role == "admin" {
                ui.label(
                    RichText::new("Other files are off")
                        .size(16.0)
                        .color(p.text),
                );
                small(
                    ui,
                    "Turn on the switch above so members can upload things that are not clips.",
                );
            } else {
                ui.label(
                    RichText::new("No other files here")
                        .size(16.0)
                        .color(p.text),
                );
                small(ui, "The vault admin can allow them.");
            }
        });
        return;
    }
    let prefix = if here.is_empty() {
        String::new()
    } else {
        format!("{here}/")
    };
    let matches = |e: &Entry| {
        e.name.to_lowercase().contains(&needle) || e.owner.to_lowercase().contains(&needle)
    };
    let mut folders: Vec<Entry> = Vec::new();
    let mut files: Vec<Entry> = Vec::new();
    for e in &app.vault.tree {
        let old = !e.dir && e.other && !vault::in_files(&e.path);
        if !in_tree(e) && !old {
            continue;
        }
        let rel = vault::files_rel(&e.path);
        let listed = if needle.is_empty() {
            if old {
                here.is_empty()
            } else {
                parent_of(rel) == here
            }
        } else {
            (if old {
                here.is_empty()
            } else {
                rel.starts_with(&prefix)
            }) && matches(e)
        };
        if listed {
            if e.dir {
                folders.push(e.clone());
            } else {
                files.push(e.clone());
            }
        }
    }
    folders.sort_by_key(|e| e.name.to_lowercase());
    files.sort_by_key(|e| std::cmp::Reverse(e.added));
    if files.is_empty() && folders.is_empty() {
        ui.add_space(16.0);
        ui.vertical_centered(|ui| {
            small(
                ui,
                if needle.is_empty() {
                    "Nothing in this folder yet."
                } else {
                    "Nothing matches that search."
                },
            )
        });
        return;
    }
    let total: u64 = files.iter().map(|e| e.size).sum();
    let mut line = String::new();
    if !folders.is_empty() {
        line += &plural(folders.len(), "folder", "folders");
    }
    if !files.is_empty() {
        if !line.is_empty() {
            line += ", ";
        }
        line += &format!(
            "{}, {}",
            plural(files.len(), "file", "files"),
            safe::size_text(total)
        );
    }
    small(
        ui,
        format!("{line}. Saved to this PC when you download them, never opened here."),
    );
    ui.add_space(4.0);

    for looks in app.vault.peeks.values_mut() {
        if let Some(got) = take(&mut looks.slot) {
            looks.got = Some(got);
        }
    }
    let dragging = !app.vault.files_drag.is_empty();
    let mut over: Option<String> = None;
    let mut start_drag: Option<String> = None;
    let mut open_folder: Option<String> = None;
    let mut download_folder: Option<String> = None;
    let mut download: Option<String> = None;
    let mut remove: Option<String> = None;
    let mut rename: Option<String> = None;
    let mut toggle: Option<(String, String, u64)> = None;
    let card = |p: &theme::Palette| {
        egui::Frame::none()
            .fill(p.card)
            .rounding(egui::Rounding::same(theme::radius::CARD))
            .stroke(egui::Stroke::new(1.0_f32, p.line))
            .shadow(theme::card_shadow(p))
            .inner_margin(egui::Margin::same(12.0))
    };
    let place = place(app);
    let mut seen: Vec<String> = Vec::new();
    for d in &folders {
        let stats = inside(&app.vault.tree, &d.path);
        let under = format!("{}/", d.path);
        let new = new_where(app, &place, |e| e.path.starts_with(&under));
        let gid = egui::Id::new(("sc-drag", d.path.as_str()));
        let grab = grab_behind(ui, gid);
        let shown = card(&p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(64.0, 64.0), egui::Sense::hover());
                peek::folder_tile(ui, rect);
                let room = (ui.available_width() - 280.0).max(120.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(room, 64.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(room);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.add_space(4.0);
                        let name = ui
                            .horizontal(|ui| {
                                if new > 0 {
                                    tag(ui, &format!("{new} new"), p.accent);
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&d.name)
                                            .font(FontId::new(15.0, theme::semibold()))
                                            .color(p.text),
                                    )
                                    .truncate()
                                    .sense(egui::Sense::click()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                            })
                            .inner;
                        if name.clicked() {
                            open_folder = Some(d.path.clone());
                        }
                        let mut parts = Vec::new();
                        if stats.files > 0 {
                            parts.push(format!(
                                "{}, {}",
                                plural(stats.files, "file", "files"),
                                safe::size_text(stats.bytes)
                            ));
                        } else {
                            parts.push("No other files".to_string());
                        }
                        if stats.clips > 0 {
                            parts.push(plural(stats.clips, "clip", "clips"));
                        }
                        if stats.folders > 0 {
                            parts.push(plural(stats.folders, "folder", "folders"));
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(parts.join("  \u{2022}  "))
                                    .size(12.5)
                                    .color(p.text_2),
                            )
                            .truncate(),
                        );
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, Some(icon::FOLDER), "Open").clicked() {
                        open_folder = Some(d.path.clone());
                    }
                    if d.can_change {
                        if widgets::icon_button(
                            ui,
                            icon::DELETE,
                            "Delete",
                            "Delete this folder",
                            true,
                        )
                        .clicked()
                        {
                            remove = Some(d.path.clone());
                        }
                        if widgets::icon_button(
                            ui,
                            icon::TEXT,
                            "Rename",
                            "Rename this folder",
                            false,
                        )
                        .clicked()
                        {
                            rename = Some(d.path.clone());
                        }
                    }
                    if stats.files + stats.clips > 0
                        && widgets::icon_button(
                            ui,
                            icon::SAVE,
                            "Download all",
                            "Save everything in it to this PC",
                            false,
                        )
                        .clicked()
                    {
                        download_folder = Some(d.path.clone());
                    }
                });
            });
        });
        let rect = shown.response.rect;
        ui.data_mut(|data| data.insert_temp(gid, rect));
        if d.can_change && grab.is_some_and(|g| g.drag_started()) {
            start_drag = Some(d.path.clone());
        }
        let inside_dragged = app
            .vault
            .files_drag
            .iter()
            .any(|m| *m == d.path || d.path.starts_with(&format!("{m}/")));
        if dragging && !inside_dragged && drop_here(ui, rect, &p, theme::radius::CARD) {
            over = Some(d.path.clone());
        }
        ui.add_space(8.0);
    }
    for e in &files {
        let key = format!("{}:{}", e.path, e.sha);
        let open = app.vault.open_peek.contains(&key);
        let can_peek = !e.name.to_lowercase().ends_with(".lnk");
        let new = is_new(app, &place, e);
        let gid = egui::Id::new(("sc-drag", e.path.as_str()));
        let grab = grab_behind(ui, gid);
        let shown = card(&p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                card_picture(app, ui, e);
                let buttons = 250.0 + if can_peek { 40.0 } else { 0.0 };
                let room = (ui.available_width() - buttons).max(120.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(room, 64.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(room);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if new {
                                tag(ui, "New", p.accent);
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&e.name)
                                        .font(FontId::new(15.0, theme::semibold()))
                                        .color(p.text),
                                )
                                .truncate(),
                            );
                        });
                        let old = !vault::in_files(&e.path);
                        let shown = if old {
                            e.path.as_str()
                        } else {
                            vault::files_rel(&e.path)
                        };
                        let from = pretty(parent_of(shown));
                        let place = if from.is_empty() || (needle.is_empty() && !old) {
                            String::new()
                        } else {
                            format!("{from}  \u{2022}  ")
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "{place}{}  \u{2022}  {}  \u{2022}  {}",
                                    safe::size_text(e.size),
                                    e.owner,
                                    media::day_label(media::from_unix(e.added))
                                ))
                                .size(12.5)
                                .color(p.text_2),
                            )
                            .truncate(),
                        );
                        if Kind::runs_code(&e.name) {
                            tag(ui, "Runs code when opened", p.orange);
                        }
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, Some(icon::SAVE), "Download").clicked() {
                        download = Some(e.path.clone());
                    }
                    if e.can_change {
                        if widgets::icon_button(
                            ui,
                            icon::DELETE,
                            "Delete",
                            "Delete this file",
                            true,
                        )
                        .clicked()
                        {
                            remove = Some(e.path.clone());
                        }
                        if widgets::icon_button(ui, icon::TEXT, "Rename", "Rename this file", false)
                            .clicked()
                        {
                            rename = Some(e.path.clone());
                        }
                    }
                    if can_peek
                        && quiet_button(ui, None, if open { "Hide" } else { "Preview" }).clicked()
                    {
                        toggle = Some((key.clone(), e.path.clone(), e.size));
                    }
                });
            });
            if open && can_peek {
                ui.add_space(8.0);
                peek_panel(ui, &key, app.vault.peeks.get_mut(&key));
            }
        });
        ui.data_mut(|data| data.insert_temp(gid, shown.response.rect));
        if new && library::in_sight(ui, shown.response.rect) {
            seen.push(e.path.clone());
        }
        if e.can_change && grab.is_some_and(|g| g.drag_started()) {
            start_drag = Some(e.path.clone());
        }
        ui.add_space(8.0);
    }
    looked(app, ui, &seen);
    if let Some(path) = start_drag {
        app.vault.files_drag = vec![path];
    }
    if !app.vault.files_drag.is_empty() {
        let name = app.vault.files_drag[0]
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_string();
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        if let Some(at) = ctx.pointer_interact_pos() {
            egui::Area::new(egui::Id::new("files-drag-note"))
                .order(egui::Order::Tooltip)
                .fixed_pos(at + egui::vec2(14.0, 10.0))
                .interactable(false)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(format!("Move {name}"));
                    });
                });
        }
        if ctx.input(|i| i.pointer.any_released()) {
            let moving = std::mem::take(&mut app.vault.files_drag);
            if let Some(dest) = over.take().or(app.vault.files_over.take()) {
                let ids: Vec<String> = moving
                    .into_iter()
                    .filter(|m| {
                        parent_of(m) != dest && *m != dest && !dest.starts_with(&format!("{m}/"))
                    })
                    .collect();
                if !ids.is_empty() {
                    let to = app.vault.full(&dest);
                    app.vault_move(ctx, &ids, to);
                }
            }
        } else if !ctx.input(|i| i.pointer.any_down()) {
            app.vault.files_drag.clear();
        }
        ctx.request_repaint();
    }
    app.vault.files_over = None;
    if let Some((key, path, size)) = toggle {
        if !app.vault.open_peek.remove(&key) {
            app.vault.open_peek.insert(key.clone());
            if let Some(client) = app.vault.client() {
                let full = app.vault.full(&path);
                let slot = app.vault.peeks.entry(key).or_default();
                if slot.slot.is_none() && matches!(slot.got, None | Some(Peek::Nothing(_))) {
                    slot.got = None;
                    slot.slot = Some(background(ctx, move || peek::read(&client, &full, size)));
                }
            }
        }
    }
    if let Some(dir) = open_folder {
        app.vault.files_here = vault::files_rel(&dir).to_string();
        app.vault.files_search.clear();
        app.vault.view.clear();
    }
    if let Some(dir) = download_folder {
        app.download_folder(&dir);
    }
    if let Some(id) = download {
        app.with_clip(ctx, &id, After::Show);
    }
    if let Some(id) = remove {
        app.ask_delete(&[id]);
    }
    if let Some(id) = rename {
        app.run(ctx, Cmd::Rename, vec![id]);
    }
}

fn storage_line(app: &mut App, ui: &mut egui::Ui) {
    let Some(i) = app.vault.info.clone() else {
        return;
    };
    let p = pal_ui(ui);
    let url = app
        .settings
        .vault
        .as_ref()
        .map(|v| v.url.clone())
        .unwrap_or_default();
    egui::Frame::none()
        .fill(p.card)
        .rounding(egui::Rounding::same(theme::radius::CARD))
        .stroke(egui::Stroke::new(1.0_f32, p.line))
        .inner_margin(egui::Margin::symmetric(14.0, 12.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::badge(ui, icon::FOLDER, 40.0, p.accent);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&i.name)
                                .font(FontId::new(16.0, theme::semibold()))
                                .color(p.text),
                        )
                        .on_hover_text(url.clone());
                        if url.starts_with("http://") {
                            tag(ui, "Not encrypted (HTTP)", p.orange);
                        }
                        if app.vault.client().is_some_and(|c| c.on_lan()) {
                            tag(ui, "Home network, fast", p.green);
                        }
                    });
                    small(
                        ui,
                        format!(
                            "You are {}, {} {}",
                            i.user,
                            if i.role.starts_with(['a', 'e', 'i', 'o', 'u']) {
                                "an"
                            } else {
                                "a"
                            },
                            i.role
                        ),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(190.0, 34.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            let (bar, _) = ui
                                .allocate_exact_size(egui::vec2(180.0, 6.0), egui::Sense::hover());
                            ui.painter()
                                .rect_filled(bar, egui::Rounding::same(3.0), p.card_hi);
                            let part = (i.used as f32 / i.quota.max(1) as f32).min(1.0);
                            let mut full = bar;
                            full.set_width((bar.width() * part).max(6.0));
                            let color = if part > 0.9 { p.orange } else { p.accent };
                            ui.painter()
                                .rect_filled(full, egui::Rounding::same(3.0), color);
                            ui.label(
                                RichText::new(format!(
                                    "{} of {} used",
                                    safe::size_text(i.used),
                                    safe::size_text(i.quota)
                                ))
                                .size(12.5)
                                .color(p.text_2),
                            );
                        },
                    );
                });
            });
        });
    ui.add_space(8.0);
    // Only whoever can do something about it is told.
    if let Some(theirs) = i.behind().filter(|_| i.role == "admin") {
        small(
            ui,
            format!(
                "This vault runs {theirs}, older than {}. {}",
                crate::vault::SERVER_VERSION,
                i.how_to_update()
            ),
        );
    }
}

/// Shared and My folder, then the path to where you are.
fn places(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let p = pal_ui(ui);
    let mut root = app.vault.root;
    let mut go: Option<String> = None;
    ui.horizontal_wrapped(|ui| {
        if widgets::segmented(
            ui,
            &mut root,
            &[("shared", "Shared"), ("mine", "My folder")],
        ) {
            app.vault.switch(root, ctx);
        }
        let files_page = kinds(app, ui);
        app.vault.files_over = None;
        if !files_page {
            app.vault.files_drag.clear();
        }
        let dragging = !app.vault.files_drag.is_empty();
        let here = if files_page {
            app.vault.files_here.clone()
        } else {
            app.vault.here.clone()
        };
        if here.is_empty() {
            return;
        }
        ui.add_space(8.0);
        let parts: Vec<String> = here.split('/').map(str::to_string).collect();
        let top = if files_page {
            "Other files"
        } else if app.vault.root == "mine" {
            "My folder"
        } else {
            "Shared"
        };
        let crumb = |ui: &mut egui::Ui, text: &str, last: bool| {
            let color = if last {
                p.text
            } else {
                theme::readable(p.accent, p.text, &[p.bg])
            };
            ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .font(FontId::new(15.0, theme::semibold()))
                        .color(color),
                )
                .sense(egui::Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
        };
        let first = crumb(ui, top, false);
        if first.clicked() {
            go = Some(String::new());
        }
        if dragging && drop_here(ui, first.rect.expand(3.0), &p, 4.0) {
            app.vault.files_over = Some(vault::FILES_DIR.to_string());
        }
        let mut path = String::new();
        for (n, part) in parts.iter().enumerate() {
            ui.label(RichText::new("\u{203A}").color(p.text_3));
            path = if path.is_empty() {
                part.clone()
            } else {
                format!("{path}/{part}")
            };
            let one = crumb(ui, part, n + 1 == parts.len());
            if one.clicked() {
                go = Some(path.clone());
            }
            if dragging && drop_here(ui, one.rect.expand(3.0), &p, 4.0) {
                app.vault.files_over = Some(vault::files_path(&path));
            }
        }
    });
    if let Some(folder) = go {
        if app.vault.other_view {
            app.vault.files_here = folder;
        } else {
            app.vault.here = folder;
        }
        app.vault.view.clear();
    }
}

/// What you can do with everything selected, without a right click.
fn selection_bar(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let ids: Vec<String> = app.vault.view.selected.iter().cloned().collect();
    if ids.is_empty() {
        return;
    }
    let clips = ids
        .iter()
        .all(|id| app.vault.entry(id).is_some_and(|e| !e.dir));
    let owned = ids
        .iter()
        .all(|id| app.vault.entry(id).is_some_and(|e| e.can_change));
    let mine = app.vault.root == "mine";
    let folders = app.vault.folders();
    let mut command = None;
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(theme::mix(p.card, p.accent, 0.18))
        .rounding(egui::Rounding::same(theme::radius::CONTROL))
        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("{} selected", ids.len()))
                        .font(FontId::new(14.0, theme::semibold())),
                );
                if clips && quiet_button(ui, Some(icon::SAVE), "Download").clicked() {
                    command = Some(Cmd::Do(After::Keep));
                }
                if owned {
                    ui.menu_button("Move to\u{2026}", |ui| {
                        let other = if mine { "shared" } else { "mine" };
                        for f in folders
                            .iter()
                            .map(String::as_str)
                            .chain(std::iter::once(other))
                        {
                            if ui.button(pretty(f)).clicked() {
                                command = Some(Cmd::Move(f.to_string()));
                                ui.close_menu();
                            }
                        }
                    });
                }
                if clips
                    && !mine
                    && quiet_button(ui, Some(icon::COPY), "Copy to My folder").clicked()
                {
                    command = Some(Cmd::CopyMine);
                }
                if owned && quiet_button(ui, Some(icon::DELETE), "Delete").clicked() {
                    command = Some(Cmd::Delete);
                }
                if quiet_button(ui, None, "Clear").clicked() {
                    app.vault.view.clear();
                }
            });
        });
    if let Some(c) = command {
        app.run(ctx, c, ids);
    }
}

fn join_card(app: &mut App, ui: &mut egui::Ui) {
    let accent = pal_ui(ui).accent;
    widgets::section(ui, None, |s| {
        s.full(|ui| {
            ui.horizontal(|ui| {
                widgets::badge(ui, icon::FOLDER, 48.0, accent);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Add your vault").font(FontId::new(18.0, theme::semibold())),
                    );
                    small(
                        ui,
                        "Paste the key the owner gave you. That's all the setup there is.",
                    );
                });
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 130.0).max(160.0);
                let hint = widgets::hint(ui, "SCV1-\u{2026}");
                let edit = ui.add_sized(
                    [width, 32.0],
                    egui::TextEdit::singleline(&mut app.vault.key_text)
                        .password(true)
                        .hint_text(hint)
                        .vertical_align(egui::Align::Center),
                );
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ready = !app.vault.key_text.trim().is_empty() && app.vault.joining.is_none();
                if button_if(ui, ready, Tone::Primary, None, "Add vault") || (enter && ready) {
                    match parse_key(&app.vault.key_text) {
                        Ok((url, token)) => app.dialog = Some(Dialog::JoinVault { url, token }),
                        Err(e) => app.vault.error = Some(e),
                    }
                }
                if app.vault.joining.is_some() {
                    ui.spinner();
                }
            });
            if let Some(e) = &app.vault.error {
                let red = pal_ui(ui).red;
                widgets::warning(ui, red, e);
            }
            if app.settings.vault.is_some()
                && quiet_button(ui, None, "Forget the saved vault").clicked()
            {
                app.settings.vault = None;
                app.store();
                app.vault.forget();
            }
        });
        s.row(
            "Want your own?",
            "Setup explains how to run a vault on a computer of yours.",
            |ui| {
                if quiet_button(ui, None, "How").clicked() {
                    app.tab = super::Tab::Setup;
                }
            },
        );
    });
}

/// Your bookmarks from Clips, then those already used in this vault.
pub fn palette(app: &mut App) -> Vec<Tag> {
    let mut out = media::Library::load_cached(&mut app.local_tags).tags();
    let funny = Tag {
        name: "Funny".into(),
        color: media::COLORS[2],
    };
    for t in app.vault.tags().into_iter().chain([funny]) {
        if !out.iter().any(|x| x.name.eq_ignore_ascii_case(&t.name)) {
            out.push(t);
        }
    }
    out
}

/// Every bookmark as a pill, lit when it is `on`. Returns the one clicked.
pub fn tag_pills(ui: &mut egui::Ui, palette: &[Tag], on: &[Tag]) -> Option<Tag> {
    let p = pal_ui(ui);
    let mut clicked = None;
    for tag in palette {
        let lit = on.iter().any(|t| t.name == tag.name);
        let color = egui::Color32::from_rgb(tag.color[0], tag.color[1], tag.color[2]);
        let (fill, ink) = if lit {
            (theme::mix(p.card, color, 0.45), p.text)
        } else {
            (p.card_hi, p.text_2)
        };
        let text = RichText::new(format!("\u{25CF} {}", tag.name)).color(ink);
        let pill = egui::Button::new(text).fill(fill).rounding(14.0);
        if ui.add(pill).clicked() {
            clicked = Some(tag.clone());
        }
    }
    clicked
}

/// The details panel, laid out like the one in Clips.
pub fn details_sheet(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let Some(mut d) = app.vault.details.take() else {
        return;
    };
    let p = pal_ui(ui);
    let inside = d.entry.path.clone();
    let palette = palette(app);
    let list = items(app);
    let Some(item) = list.into_iter().find(|i| i.id == inside) else {
        return;
    };
    let folders = app.vault.folders();
    let image = item.is_image();
    let mut after = None;
    let (mut close, mut save, mut delete, mut copy_mine) = (false, false, false, false);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(300.0);
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(300.0, 169.0), egui::Sense::click());
            match app.thumbs.get(&item.preview) {
                Some(t) => egui::Image::new(egui::load::SizedTexture::new(t.id(), rect.size()))
                    .rounding(10.0)
                    .paint_at(ui, rect),
                None => {
                    ui.painter()
                        .rect_filled(rect, egui::Rounding::same(10.0), p.card_hi);
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        icon::CLIPS,
                        FontId::new(26.0, theme::icons()),
                        p.text_3,
                    );
                }
            }
            if resp.clicked() {
                after = Some(After::Play);
            }
            small(
                ui,
                format!(
                    "{} {}  \u{2022}  {}  \u{2022}  added by {}",
                    media::day_label(item.taken),
                    media::time_label(item.taken),
                    safe::size_text(item.bytes),
                    item.owner
                ),
            );
            ui.horizontal_wrapped(|ui| {
                if primary_button(ui, Some(icon::PLAY), "Watch").clicked() {
                    after = Some(After::Play);
                }
                if !image && quiet_button(ui, Some(icon::CUT), "Trim and edit").clicked() {
                    after = Some(After::Edit);
                }
                if quiet_button(ui, Some(icon::COPY), "Copy file").clicked() {
                    after = Some(After::CopyFile);
                }
                if !image && quiet_button(ui, Some(icon::SHARE), "Compress for Discord").clicked() {
                    after = Some(After::Compress);
                }
                if quiet_button(ui, Some(icon::SAVE), "Download").clicked() {
                    after = Some(After::Keep);
                }
                if app.vault.root != "mine"
                    && quiet_button(ui, Some(icon::ADD), "Copy to My folder").clicked()
                {
                    copy_mine = true;
                }
                if d.entry.can_change && quiet_button(ui, Some(icon::DELETE), "Delete").clicked() {
                    delete = true;
                }
            });
        });
        ui.add_space(18.0);
        ui.vertical(|ui| {
            ui.set_width(380.0);
            ui.label(RichText::new("Details").font(FontId::new(20.0, theme::semibold())));
            let mine = d.entry.can_change;
            if !mine {
                small(
                    ui,
                    "This is someone else's clip. Copy it to My folder to change it.",
                );
            }
            ui.add_enabled_ui(mine, |ui| {
                small(ui, "Name");
                ui.add(
                    egui::TextEdit::singleline(&mut d.name)
                        .char_limit(110)
                        .desired_width(f32::INFINITY),
                );
                small(ui, "Bookmarks");
                ui.horizontal_wrapped(|ui| {
                    if let Some(tag) = tag_pills(ui, &palette, &d.tags) {
                        media::toggle_tag(&mut d.tags, &tag);
                    }
                });
                small(ui, "Folder");
                egui::ComboBox::from_id_salt("vault-folder")
                    .selected_text(pretty(&d.folder))
                    .width(360.0)
                    .show_ui(ui, |ui| {
                        let other = if app.vault.root == "mine" {
                            "shared"
                        } else {
                            "mine"
                        };
                        for f in folders
                            .iter()
                            .map(String::as_str)
                            .chain(std::iter::once(other))
                        {
                            ui.selectable_value(&mut d.folder, f.to_string(), pretty(f));
                        }
                    });
                if d.folder.starts_with("shared") && app.vault.root == "mine" {
                    let orange = p.orange;
                    widgets::warning(ui, orange, crate::notice::UPLOAD_SHARED);
                }
                small(ui, "Note");
                ui.add(
                    egui::TextEdit::multiline(&mut d.note)
                        .desired_rows(3)
                        .char_limit(2000)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                save = primary_button(ui, None, "Done").clicked();
                if mine && quiet_button(ui, None, "Cancel").clicked() {
                    close = true;
                }
            });
        });
    });
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    app.vault.details = Some(d);
    if let Some(a) = after {
        app.with_clip(ctx, &inside, a);
    }
    if copy_mine {
        app.vault.details = None;
        app.run(ctx, Cmd::CopyMine, vec![inside.clone()]);
    }
    if delete {
        app.vault.details = None;
        app.ask_delete(std::slice::from_ref(&inside));
    }
    if save {
        app.vault.save_details(ctx);
    } else if close {
        app.vault.details = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, dir: bool) -> Entry {
        let mut e = Entry {
            name: path.rsplit('/').next().unwrap().into(),
            path: path.into(),
            dir,
            ..Default::default()
        };
        e.other = !dir && !safe::is_clip_name(&e.name);
        e
    }

    #[test]
    fn clip_folders_and_file_folders_are_never_mixed_up() {
        let tree = vec![
            entry("best", true),
            entry("best/ace.mp4", false),
            entry("best/old-notes.txt", false),
            entry("fun", true),
            entry("fun/a.mp4", false),
            entry("Other files", true),
            entry("Other files/maps", true),
            entry("Other files/maps/a.zip", false),
            entry("Other files/maps/b.mp4", false),
        ];
        // From the Clips page, a folder with an old stray file in it stays.
        assert!(folder_guard(&tree, "best", false).is_some());
        assert!(folder_guard(&tree, "fun", false).is_none());
        // In the other-files tree even a video is just a file, and a folder
        // there can go with its contents.
        assert!(folder_guard(&tree, "Other files/maps", true).is_none());
        let held = inside(&tree, "Other files/maps");
        assert_eq!((held.files, held.clips), (2, 0));
        assert_eq!(what_is_in(&tree, "Other files/maps"), "2 other files");
        assert_eq!(what_is_in(&tree, "fun"), "1 clip");
    }

    #[test]
    fn folders_are_uploaded_with_their_layout_and_only_what_is_allowed() {
        let root = std::env::temp_dir().join(format!("sc-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let top = root.join("Maps v2");
        std::fs::create_dir_all(top.join("old").join("deep")).unwrap();
        std::fs::write(top.join("readme.txt"), "hi").unwrap();
        std::fs::write(top.join("old").join("a.cfg"), "abc").unwrap();
        std::fs::write(top.join("old").join("deep").join("clip.mp4"), "xyzw").unwrap();
        std::fs::write(top.join("desktop.ini"), "x").unwrap();
        std::fs::write(top.join("old").join("photo.png"), "p").unwrap();

        let all = walk_tree(std::slice::from_ref(&top), true);
        let mut got: Vec<(String, String)> = all
            .files
            .iter()
            .map(|(f, inside)| {
                (
                    f.file_name().unwrap().to_string_lossy().into_owned(),
                    inside.clone(),
                )
            })
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                ("a.cfg".to_string(), "Maps v2/old".to_string()),
                ("clip.mp4".to_string(), "Maps v2/old/deep".to_string()),
                ("photo.png".to_string(), "Maps v2/old".to_string()),
                ("readme.txt".to_string(), "Maps v2".to_string()),
            ]
        );
        assert_eq!(all.tops, vec!["Maps v2".to_string()]);
        assert_eq!((all.folders, all.bytes, all.skipped), (3, 10, 0));

        // Without permission for other files only the video goes, and the
        // picture, which is not one of SimpleClip's, counts as a file.
        let clips = walk_tree(&[top], false);
        assert_eq!(clips.files.len(), 1);
        assert_eq!(clips.skipped, 3);
        let _ = std::fs::remove_dir_all(&root);
    }
}
