//! The Vault tab: SimpleClip's clip library, for clips on your server.

use super::library::{self, Entry as Menu, Group, Item, Out, Setup, View};
use super::modal::Dialog;
use super::peek::{self, Kind, Peek};
use super::picker::Target;
use super::squeeze::Squeeze;
use super::thumbs::Source;
use super::watch::Watch;
use super::{background, file_label, take, App, Slot};
use crate::data::Quality;
use crate::data::{self, Settings, VaultAccount};
use crate::look::theme::{self, icon, pal_ui};
use crate::look::widgets::{self, button_if, primary_button, quiet_button, small, Tone};
use crate::media::{self, Tag};
use crate::safe;
use crate::speed;
use crate::vault::{parse_key, Client, Entry, Info, Meta};
use eframe::egui::{self, FontId, RichText};
use std::collections::{BTreeSet, HashMap, VecDeque};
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
    /// Everything under the root, each with its path inside it.
    pub tree: Vec<Entry>,
    pub view: View,
    /// Showing the files that are not clips, instead of the clips.
    pub other_view: bool,
    pub files_search: String,
    /// Previews of other files, by path and checksum.
    peeks: HashMap<String, Looks>,
    /// The cards that are open.
    open_peek: BTreeSet<String>,
    pub details: Option<Details>,
    pub key_text: String,
    error: Option<String>,
    loaded: bool,
    listing: Option<Slot<Result<Listing, String>>>,
    joining: Option<Slot<Joined>>,
    change: Option<Slot<Result<(), String>>>,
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
            self.tree.clear();
            self.loaded = false;
        }
        self.here.clear();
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
                .filter(|e| e.dir)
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
            } => {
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
        let others = self.vault.info.as_ref().is_some_and(|i| i.other_files);
        let files: Vec<PathBuf> = files
            .into_iter()
            .filter(|p| {
                let name = p.file_name().and_then(|n| n.to_str());
                p.is_file()
                    && name.is_some_and(|n| {
                        safe::clean_name(n).is_some()
                            || (others && safe::clean_any_name(n).is_some())
                    })
            })
            .collect();
        if files.is_empty() {
            return self.note(
                false,
                if others {
                    "Those files cannot be uploaded"
                } else {
                    "Only clips and screenshots can be uploaded. The vault owner can allow other files"
                },
            );
        }
        let folder = self.vault.full(&self.vault.here);
        self.open_send(ctx, files, Some(folder));
    }

    /// Queues uploads, each under a chosen name or the file's own.
    pub fn upload(&mut self, files: Vec<(PathBuf, Option<String>)>, folder: &str, compress: bool) {
        let library = media::Library::load();
        let prefs = &self.settings.prefs;
        let how = compress.then(|| (prefs.quality, prefs.fps_limit()));
        for (file, name) in files {
            let mut meta = media::meta_of(&file, &library);
            if !self.settings.prefs.send_details {
                meta.keep_private();
            }
            let clip = file
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(safe::is_media_name);
            self.vault.queue(Task::Upload {
                name,
                file,
                folder: folder.to_string(),
                meta,
                shrink: how.filter(|_| clip),
                ahead: None,
            });
        }
    }

    fn ask_delete(&mut self, ids: &[String]) {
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
        self.dialog = Some(Dialog::DeleteInVault {
            paths,
            folders,
            skipped,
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
                        match meta.tags.iter().position(|t| t.name == tag.name) {
                            Some(at) => {
                                meta.tags.remove(at);
                            }
                            None => meta.tags.push(tag.clone()),
                        }
                        (self.vault.full(&e.path), meta)
                    })
                    .collect();
                self.vault.act(ctx, move |c| {
                    changes.iter().try_for_each(|(p, m)| c.set_meta(p, m))
                });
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
                let parent = self.vault.full(&self.vault.here);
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
                self.vault.view.group = Group::Folder;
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
                    .is_some_and(safe::is_media_name);
                if clip {
                    // Now an ordinary clip of yours, with its notes and bookmarks.
                    app.annotate(&path, &meta, &from);
                    app.ask_host(serde_json::json!({ "do": "rescan" }));
                }
                if after == After::Keep {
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
pub fn items(app: &App) -> Vec<Item> {
    app.vault
        .tree
        .iter()
        .filter(|e| !e.other)
        .map(|e| {
            let taken = if e.meta.taken > 0 {
                e.meta.taken
            } else {
                e.added
            };
            let inside = format!("{}/", e.path);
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
                bytes: e.size,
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
                preview: if e.thumb {
                    Source::Vault {
                        sha: e.sha.clone(),
                        path: app.vault.full(&e.path),
                    }
                } else if let Some(local) = app.local_copy(&e.sha, e.size).filter(|_| on_pc) {
                    Source::Local(local)
                } else {
                    Source::None
                },
                can_change: e.can_change,
                badge: on_pc.then_some("On this PC"),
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
        library::toolbar(
            ui,
            &mut app.vault.view,
            &[
                (Group::Folder, "Folders"),
                (Group::Game, "Game"),
                (Group::Date, "Date"),
                (Group::Bookmark, "Bookmark"),
            ],
            |ui| {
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
            },
        );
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
    let mut tags = media::Library::load_cached(&mut app.local_tags).tags();
    for t in app.vault.tags() {
        if !tags.iter().any(|x| x.name == t.name) {
            tags.push(t);
        }
    }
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
            && (i.other_files || i.role == "admin" || app.vault.tree.iter().any(|e| e.other))
    })
}

/// The switch between clips and other files. True when the other files are
/// the ones to show.
fn kinds(app: &mut App, ui: &mut egui::Ui) -> bool {
    if !has_other_files(app) {
        app.vault.other_view = false;
        return false;
    }
    let count = app.vault.tree.iter().filter(|e| e.other).count();
    let others = if count > 0 {
        format!("Other files ({count})")
    } else {
        "Other files".to_string()
    };
    let mut now = app.vault.other_view;
    ui.add_space(6.0);
    widgets::segmented(ui, &mut now, &[(false, "Clips"), (true, others.as_str())]);
    app.vault.other_view = now;
    now
}

/// What was fetched to show for one file, or is still on its way.
#[derive(Default)]
pub struct Looks {
    slot: Option<Slot<Peek>>,
    got: Option<Peek>,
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
            },
        );
    }
}

/// A small coloured label, such as "Runs code".
fn tag(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(theme::mix(p.card, color, 0.18))
        .rounding(egui::Rounding::same(99.0))
        .inner_margin(egui::Margin::symmetric(8.0, 1.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(color));
        });
}

/// What opening a card shows: the start of a text file, the names in a zip.
fn peek_panel(ui: &mut egui::Ui, looks: Option<&Looks>) {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(p.bg)
        .rounding(egui::Rounding::same(theme::radius::CONTROL))
        .stroke(egui::Stroke::new(1.0_f32, p.line))
        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            match looks.and_then(|l| l.got.as_ref()) {
                None => small(ui, "Loading the preview\u{2026}"),
                Some(Peek::Nothing(why)) => small(ui, *why),
                Some(Peek::Text { lines, more }) => {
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
                Some(Peek::Zip {
                    names,
                    total,
                    unpacked,
                }) => {
                    for name in names {
                        ui.add(
                            egui::Label::new(RichText::new(name).size(12.5).color(p.text))
                                .truncate(),
                        );
                    }
                    let mut line = if *total == 1 {
                        "1 item inside".to_string()
                    } else {
                        format!("{total} items inside")
                    };
                    if let Some(bytes) = unpacked {
                        line += &format!(", {} unpacked", safe::size_text(*bytes));
                    }
                    ui.add_space(2.0);
                    small(ui, line);
                }
            }
        });
}

/// Files that are not clips, as cards: saved to this PC on request, never
/// opened here.
fn files_view(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    egui::ScrollArea::vertical()
        .id_salt("other-files")
        .auto_shrink([false, false])
        .show(ui, |ui| files_body(app, ui, ctx));
}

fn files_body(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let p = pal_ui(ui);
    let info = app.vault.info.clone().unwrap_or_default();
    let writer = app.vault.can_write();
    let mut upload = false;
    let mut refresh = false;
    let mut allow: Option<bool> = None;
    if info.role == "admin" {
        widgets::section(ui, None, |s| {
            s.row(
                "Members can upload any kind of file",
                "Off unless you turn it on. Clips and pictures can always be uploaded.",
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
    ui.horizontal(|ui| {
        library::search_box(ui, &mut app.vault.files_search);
        if writer && info.other_files {
            upload = primary_button(ui, Some(icon::ADD), "Upload files").clicked();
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
    ui.add_space(4.0);

    let everything: Vec<Entry> = app.vault.tree.iter().filter(|e| e.other).cloned().collect();
    let needle = app.vault.files_search.trim().to_lowercase();
    let mut files: Vec<Entry> = everything
        .iter()
        .filter(|e| {
            needle.is_empty()
                || e.name.to_lowercase().contains(&needle)
                || e.owner.to_lowercase().contains(&needle)
        })
        .cloned()
        .collect();
    files.sort_by_key(|e| std::cmp::Reverse(e.added));
    if everything.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            if info.other_files {
                ui.label(RichText::new("No other files yet").size(16.0).color(p.text));
                small(
                    ui,
                    "Press Upload files, or drag files onto this page. Anyone with a key that \
can upload can add them.",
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
                small(ui, "The vault owner can allow them.");
            }
        });
        return;
    }
    let total: u64 = files.iter().map(|e| e.size).sum();
    small(
        ui,
        format!(
            "{} {}, {}. Saved to this PC when you download them, never opened here.",
            files.len(),
            if files.len() == 1 { "file" } else { "files" },
            safe::size_text(total)
        ),
    );
    ui.add_space(4.0);

    for looks in app.vault.peeks.values_mut() {
        if let Some(got) = take(&mut looks.slot) {
            looks.got = Some(got);
        }
    }
    let mut download: Option<String> = None;
    let mut remove: Option<String> = None;
    let mut rename: Option<String> = None;
    let mut toggle: Option<(String, String, u64)> = None;
    {
        if files.is_empty() {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| small(ui, "Nothing matches that search."));
        }
        for e in &files {
            let key = format!("{}:{}", e.path, e.sha);
            let open = app.vault.open_peek.contains(&key);
            let kind = Kind::of(&e.name);
            let can_peek = kind != Kind::Program;
            egui::Frame::none()
                .fill(p.card)
                .rounding(egui::Rounding::same(theme::radius::CARD))
                .stroke(egui::Stroke::new(1.0_f32, p.line))
                .shadow(theme::card_shadow(&p))
                .inner_margin(egui::Margin::same(12.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(64.0, 64.0), egui::Sense::hover());
                        peek::tile(ui, rect, &e.name);
                        let buttons = 250.0 + if can_peek { 40.0 } else { 0.0 };
                        let room = (ui.available_width() - buttons).max(120.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(room, 64.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(room);
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.add_space(4.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&e.name)
                                            .font(FontId::new(15.0, theme::semibold()))
                                            .color(p.text),
                                    )
                                    .truncate(),
                                );
                                let from = pretty(e.path.rsplit_once('/').map_or("", |(d, _)| d));
                                let place = if from.is_empty() {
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
                                if widgets::icon_button(
                                    ui,
                                    icon::TEXT,
                                    "Rename",
                                    "Rename this file",
                                    false,
                                )
                                .clicked()
                                {
                                    rename = Some(e.path.clone());
                                }
                            }
                            if can_peek
                                && quiet_button(ui, None, if open { "Hide" } else { "Preview" })
                                    .clicked()
                            {
                                toggle = Some((key.clone(), e.path.clone(), e.size));
                            }
                        });
                    });
                    if open && can_peek {
                        ui.add_space(8.0);
                        peek_panel(ui, app.vault.peeks.get(&key));
                    }
                });
            ui.add_space(8.0);
        }
    }
    if let Some((key, path, size)) = toggle {
        if !app.vault.open_peek.remove(&key) {
            app.vault.open_peek.insert(key.clone());
            if let Some(client) = app.vault.client() {
                let full = app.vault.full(&path);
                let slot = app.vault.peeks.entry(key).or_default();
                if slot.got.is_none() && slot.slot.is_none() {
                    slot.slot = Some(background(ctx, move || peek::read(&client, &full, size)));
                }
            }
        }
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
        let others = kinds(app, ui);
        if others || app.vault.here.is_empty() {
            return;
        }
        ui.add_space(8.0);
        let parts: Vec<String> = app.vault.here.split('/').map(str::to_string).collect();
        let top = if app.vault.root == "mine" {
            "My folder"
        } else {
            "Shared"
        };
        let crumb = |ui: &mut egui::Ui, text: &str, last: bool| {
            let color = if last { p.text } else { p.accent };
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
        if crumb(ui, top, false).clicked() {
            go = Some(String::new());
        }
        let mut path = String::new();
        for (n, part) in parts.iter().enumerate() {
            ui.label(RichText::new("\u{203A}").color(p.text_3));
            path = if path.is_empty() {
                part.clone()
            } else {
                format!("{path}/{part}")
            };
            if crumb(ui, part, n + 1 == parts.len()).clicked() {
                go = Some(path.clone());
            }
        }
    });
    if let Some(folder) = go {
        app.vault.here = folder;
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

/// The details panel, laid out like the one in Clips.
pub fn details_sheet(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let Some(mut d) = app.vault.details.take() else {
        return;
    };
    let p = pal_ui(ui);
    let inside = d.entry.path.clone();
    let mut palette = media::Library::load_cached(&mut app.local_tags).tags();
    for t in app.vault.tags().into_iter().chain(d.tags.clone()) {
        if !palette.iter().any(|x| x.name == t.name) {
            palette.push(t);
        }
    }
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
                    if palette.is_empty() {
                        small(ui, "Make bookmarks in Clips, and they show up here.");
                    }
                    for tag in &palette {
                        let on = d.tags.iter().any(|t| t.name == tag.name);
                        let color =
                            egui::Color32::from_rgb(tag.color[0], tag.color[1], tag.color[2]);
                        let fill = if on {
                            theme::mix(p.card, color, 0.45)
                        } else {
                            p.card_hi
                        };
                        let pill = egui::Button::new(
                            RichText::new(format!("\u{25CF} {}", tag.name)).color(if on {
                                p.text
                            } else {
                                p.text_2
                            }),
                        )
                        .fill(fill)
                        .rounding(14.0);
                        if ui.add(pill).clicked() {
                            match d.tags.iter().position(|t| t.name == tag.name) {
                                Some(at) => {
                                    d.tags.remove(at);
                                }
                                None => d.tags.push(tag.clone()),
                            }
                        }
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
