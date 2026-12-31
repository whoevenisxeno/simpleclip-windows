use crate::place::{self, Picture};
use crate::theme::icon;
use sc_core::addon::{self as legacy, EventsStatus};
use sc_core::store::{self, Button, Entry, Manifest, Status};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::BufRead;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;
const REFRESH_EVERY: Duration = Duration::from_millis(1500);
const SAVE_AFTER: Duration = Duration::from_millis(400);
const UNINSTALL_WAIT: Duration = Duration::from_secs(20);
pub const EVENTS: &str = "events";
pub const TOO_LONG: &str = "That took too long";

type Slot<T> = Arc<Mutex<Option<T>>>;

fn slot<T>() -> Slot<T> {
    Arc::new(Mutex::new(None))
}

fn put<T>(s: &Slot<T>, v: T, ctx: &egui::Context) {
    if let Ok(mut g) = s.lock() {
        *g = Some(v);
    }
    ctx.request_repaint();
}

fn take<T>(s: &Slot<T>) -> Option<T> {
    s.lock().ok()?.take()
}

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Get,
    Update,
    Current,
    Needs(String),
    Local,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub id: String,
    pub title: String,
    pub about: String,
    pub have: Option<String>,
    pub latest: Option<String>,
    pub state: State,
    pub manifest: Option<Manifest>,
}

impl Card {
    pub fn installed(&self) -> bool {
        self.have.is_some()
    }

    pub fn version_line(&self) -> String {
        match (&self.have, &self.latest) {
            (Some(h), Some(l)) if h != l && self.state != State::Current => {
                format!("Version {h} installed. {l} is available")
            }
            (Some(h), _) => format!("Version {h}"),
            (None, Some(l)) => format!("Version {l}"),
            (None, None) => String::new(),
        }
    }
}

fn title_of(id: &str) -> String {
    Manifest {
        name: id.into(),
        ..Default::default()
    }
    .title()
}

pub fn cards(list: &[Entry], have: &[(PathBuf, Manifest)], app: &str) -> Vec<Card> {
    let mut out: Vec<Card> = list
        .iter()
        .map(|e| {
            let m = have
                .iter()
                .find(|(_, m)| m.name == e.id)
                .map(|(_, m)| m.clone());
            let state = match (&m, e.fits(app)) {
                (Some(m), _) if !store::needs_update(m, e) => State::Current,
                (_, false) => State::Needs(e.min_app.clone()),
                (Some(_), true) => State::Update,
                (None, true) => State::Get,
            };
            let title = if !e.title.is_empty() {
                e.title.clone()
            } else {
                m.as_ref().map_or_else(|| title_of(&e.id), Manifest::title)
            };
            let about = if !e.about.is_empty() {
                e.about.clone()
            } else {
                m.as_ref().map(|m| m.about.clone()).unwrap_or_default()
            };
            Card {
                id: e.id.clone(),
                title,
                about,
                have: m.as_ref().map(|m| m.version.clone()),
                latest: Some(e.version.clone()),
                state,
                manifest: m,
            }
        })
        .collect();
    for (_, m) in have {
        if list.iter().any(|e| e.id == m.name) {
            continue;
        }
        out.push(Card {
            id: m.name.clone(),
            title: m.title(),
            about: m.about.clone(),
            have: Some(m.version.clone()),
            latest: None,
            state: State::Local,
            manifest: Some(m.clone()),
        });
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// "Yes, show my button", to the question asked after an edit.
    Offer,
    Open(PathBuf),
    Toast(String),
    Error(String),
    Quiet,
}

pub fn parse_reply(out: &str) -> Reply {
    let Some(line) = out.lines().map(str::trim).rfind(|l| !l.is_empty()) else {
        return Reply::Quiet;
    };
    let Ok(Value::Object(o)) = serde_json::from_str::<Value>(line) else {
        return Reply::Error("The add-on gave an answer SimpleClip could not read".into());
    };
    let text = |k: &str| {
        o.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    if let Some(e) = text("error") {
        return Reply::Error(e);
    }
    if o.get("offer").and_then(Value::as_bool) == Some(true) {
        return Reply::Offer;
    }
    if let Some(p) = text("open") {
        return Reply::Open(PathBuf::from(p));
    }
    text("toast").map_or(Reply::Quiet, Reply::Toast)
}

pub fn glyph(name: &str) -> &'static str {
    match name {
        "dice" | "shuffle" | "random" => icon::SHUFFLE,
        "camera" | "screenshot" => icon::CAMERA,
        "folder" => icon::FOLDER,
        "cut" | "scissors" | "trim" => icon::CUT,
        "save" => icon::SAVE,
        "search" => icon::SEARCH,
        "refresh" => icon::REFRESH,
        "tag" | "bookmark" => icon::TAG,
        "share" => icon::SHARE,
        "copy" => icon::COPY,
        "clips" | "film" => icon::CLIPS,
        "add" | "plus" => icon::ADD,
        "text" | "caption" | "font" => icon::TEXT,
        _ => icon::PLAY,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Home {
    pub addon: String,
    pub exe: PathBuf,
    pub button: Button,
}

fn plain_exe(name: &str) -> bool {
    Path::new(name).file_name().and_then(|n| n.to_str()) == Some(name) && !name.contains("..")
}

pub fn home_buttons(
    have: &[(PathBuf, Manifest)],
    values: &HashMap<String, Map<String, Value>>,
) -> Vec<Home> {
    let mut list = buttons_at(have, values, "home");
    // An add-on with its own page is opened from the sidebar instead.
    let paged = buttons_at(have, values, PAGE);
    list.retain(|h| paged.iter().all(|p| p.addon != h.addon));
    list
}

/// A button in this place is offered after a clip has been edited, if the
/// add-on says it can.
pub const EDITED: &str = "edited";
/// A button in this place is a sidebar entry with a page of its own.
pub const PAGE: &str = "sidebar";
/// Windows limits how long a command can be.
pub const MOST_PICKED: usize = 80;

pub fn buttons_at(
    have: &[(PathBuf, Manifest)],
    values: &HashMap<String, Map<String, Value>>,
    place: &str,
) -> Vec<Home> {
    have.iter()
        .filter(|(_, m)| values.get(&m.name).is_none_or(store::is_enabled))
        .filter(|(_, m)| plain_exe(&m.exe_name()))
        .flat_map(|(dir, m)| {
            m.buttons
                .iter()
                .filter(|b| b.place == place && !b.id.is_empty() && !b.label.is_empty())
                .map(|b| Home {
                    addon: m.name.clone(),
                    exe: dir.join(m.exe_name()),
                    button: b.clone(),
                })
        })
        .collect()
}

pub fn button_args(
    id: &str,
    clip: Option<&Path>,
    clips: &[PathBuf],
    answers: &[(String, String)],
) -> Vec<OsString> {
    let mut out: Vec<OsString> = vec!["--button".into(), id.into()];
    if let Some(c) = clip {
        out.push("--clip".into());
        out.push(c.into());
    }
    for (i, d) in clips.iter().enumerate() {
        out.push(if i == 0 { "--clips" } else { "--also" }.into());
        out.push(d.into());
    }
    for (k, v) in answers {
        out.push("--set".into());
        out.push(format!("{k}={v}").into());
    }
    out
}

pub fn path_with(dir: &Path, path: Option<OsString>) -> OsString {
    let rest: Vec<PathBuf> = path
        .as_deref()
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(rest))
        .unwrap_or_else(|_| path.unwrap_or_default())
}

/// What every add-on is told when SimpleClip starts it.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub clips: Vec<PathBuf>,
    /// The colours in use, as JSON of "#rrggbb" strings.
    pub theme: String,
}

impl Context {
    pub fn apply(&self, cmd: &mut Command) {
        cmd.env("SC_ADDON_API", store::ADDON_API.to_string())
            .env("SC_APP_VERSION", env!("CARGO_PKG_VERSION"))
            .env("SC_THEME", &self.theme);
        if let Ok(list) = std::env::join_paths(&self.clips) {
            cmd.env("SC_CLIPS", list);
        }
    }
}

#[cfg(test)]
pub fn run_button(exe: &Path, args: &[OsString], wait: Duration) -> Reply {
    run_button_with(exe, args, wait, &Context::default())
}

pub fn run_button_with(exe: &Path, args: &[OsString], wait: Duration, context: &Context) -> Reply {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        cmd.env("PATH", path_with(&dir, std::env::var_os("PATH")));
    }
    context.apply(&mut cmd);
    let Ok(mut child) = cmd.spawn() else {
        return Reply::Error("The add-on could not start".into());
    };
    let (tx, said) = crossbeam_channel::unbounded();
    if let Some(out) = child.stdout.take() {
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
    }
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < wait => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Reply::Error(TOO_LONG.into());
            }
        }
    }
    // Something the add-on opened may hold on to its output long after it is done.
    let mut lines = Vec::new();
    while let Ok(line) = said.recv_timeout(Duration::from_millis(500)) {
        lines.push(line);
    }
    parse_reply(&lines.join("\n"))
}

pub fn wait_of(b: &Button) -> Duration {
    Duration::from_secs(b.wait_secs().into())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub addon: String,
    pub button: String,
    pub clip: Option<PathBuf>,
}

impl Job {
    pub fn is(&self, h: &Home) -> bool {
        self.addon == h.addon && self.button == h.button.id
    }
}

#[derive(Debug, PartialEq)]
pub enum Finished {
    Installed {
        id: String,
        title: String,
        version: String,
        update: bool,
    },
    Removed {
        id: String,
        title: String,
    },
    Failed(String),
}

#[derive(Debug, PartialEq)]
pub enum Busy {
    Working {
        label: &'static str,
        percent: Option<u32>,
    },
}

struct Work {
    id: String,
    title: String,
    update: bool,
    remove: bool,
    label: Arc<Mutex<&'static str>>,
    done: Slot<Result<String, String>>,
    part: PathBuf,
    size: u64,
}

#[derive(Default)]
pub struct Shop {
    pub asking: bool,
    list: Option<Result<Vec<Entry>, String>>,
    fetch: Option<Slot<Result<Vec<Entry>, String>>>,
    have: Vec<(PathBuf, Manifest)>,
    staged: HashSet<String>,
    values: HashMap<String, Map<String, Value>>,
    dirty: HashSet<String>,
    edited: Option<Instant>,
    status: HashMap<String, Status>,
    events: Option<EventsStatus>,
    work: Option<Work>,
    press: Option<(Job, Slot<Reply>)>,
    theme: String,
    /// More clips for the next press, beyond the first.
    more: Vec<PathBuf>,
    refreshed: Option<Instant>,
    frozen: bool,
    made: HashMap<String, Arc<egui::ColorImage>>,
}

impl Shop {
    pub fn open(&mut self, ctx: &egui::Context) {
        if self.list.is_none() && self.fetch.is_none() {
            self.reload(ctx);
        }
    }

    pub fn reload(&mut self, ctx: &egui::Context) {
        if self.frozen || self.fetch.is_some() {
            return;
        }
        let s = slot();
        self.fetch = Some(s.clone());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            put(&s, store::fetch_catalog().map(|c| c.addons), &ctx);
        });
    }

    pub fn fetching(&self) -> bool {
        self.fetch.is_some()
    }

    pub fn list(&self) -> Option<&Result<Vec<Entry>, String>> {
        self.list.as_ref()
    }

    pub fn refresh(&mut self) {
        if let Some(got) = self.fetch.as_ref().and_then(take) {
            self.list = Some(got);
            self.fetch = None;
        }
        if self.frozen || self.refreshed.is_some_and(|t| t.elapsed() < REFRESH_EVERY) {
            return;
        }
        self.refreshed = Some(Instant::now());
        let Some(root) = store::root() else {
            return;
        };
        self.load(&root);
    }

    fn load(&mut self, root: &Path) {
        self.have = store::installed(root);
        let mut ids: Vec<String> = self.have.iter().map(|(_, m)| m.name.clone()).collect();
        if let Some(Ok(list)) = &self.list {
            ids.extend(list.iter().map(|e| e.id.clone()));
        }
        self.staged = ids
            .into_iter()
            .filter(|id| store::staged_of(root, id).exists())
            .collect();
        self.values
            .retain(|id, _| self.have.iter().any(|(_, m)| &m.name == id));
        self.status.clear();
        self.events = None;
        for (dir, m) in &self.have {
            if !self.dirty.contains(&m.name) {
                self.values
                    .insert(m.name.clone(), store::read_settings(dir));
            }
            if m.name == EVENTS {
                self.events = legacy::read_status(dir);
            } else if let Some(s) = store::read_status(dir) {
                self.status.insert(m.name.clone(), s);
            }
        }
    }

    pub fn flush(&mut self) -> Option<String> {
        self.save_due(SAVE_AFTER)
    }

    /// Writes what was changed without waiting for the typing to stop.
    pub fn flush_now(&mut self) -> Option<String> {
        self.save_due(Duration::ZERO)
    }

    fn save_due(&mut self, after: Duration) -> Option<String> {
        if self.frozen {
            self.dirty.clear();
            return None;
        }
        if self.dirty.is_empty() || self.edited.is_some_and(|t| t.elapsed() < after) {
            return None;
        }
        let mut err = None;
        for id in std::mem::take(&mut self.dirty) {
            let dir = self.have.iter().find(|(_, m)| m.name == id).map(|(d, _)| d);
            if let (Some(dir), Some(v)) = (dir, self.values.get(&id)) {
                if let Err(e) = store::write_settings(dir, v) {
                    err = Some(format!("couldn’t save the add-on settings: {e}"));
                }
            }
        }
        err
    }

    pub fn cards(&self, app: &str) -> Vec<Card> {
        let list = match &self.list {
            Some(Ok(l)) => l.as_slice(),
            _ => &[],
        };
        cards(list, &self.have, app)
    }

    pub fn values_mut(&mut self, id: &str) -> &mut Map<String, Value> {
        self.values.entry(id.to_string()).or_default()
    }

    pub fn pictures(&self, m: &Manifest) -> HashMap<String, Picture> {
        let dir = self
            .have
            .iter()
            .find(|(_, h)| h.name == m.name)
            .map(|(d, _)| d);
        m.settings
            .iter()
            .filter_map(|s| {
                let store::Kind::Place { preview, .. } = &s.kind else {
                    return None;
                };
                let pic = match self.made.get(&m.name) {
                    Some(img) => Picture::Made(img.clone()),
                    None => Picture::File(place::file_of(dir?, preview)?),
                };
                Some((s.key.clone(), pic))
            })
            .collect()
    }

    pub fn touch(&mut self, id: &str) {
        self.dirty.insert(id.to_string());
        self.edited = Some(Instant::now());
    }

    pub fn sync_events(&mut self, on: bool) {
        if !self.have.iter().any(|(_, m)| m.name == EVENTS) {
            return;
        }
        let v = self.values_mut(EVENTS);
        if v.get(store::ENABLED).and_then(Value::as_bool) != Some(on) {
            v.insert(store::ENABLED.into(), Value::Bool(on));
            self.touch(EVENTS);
        }
    }

    pub fn staged(&self, id: &str) -> bool {
        self.staged.contains(id)
    }

    pub fn status_line(&self, id: &str) -> Option<&str> {
        self.status
            .get(id)
            .filter(|s| self.frozen || legacy::now_secs().saturating_sub(s.updated) <= 8)
            .map(|s| s.line.as_str())
            .filter(|l| !l.trim().is_empty())
    }

    pub fn events_installed(&self) -> bool {
        self.have.iter().any(|(_, m)| m.name == EVENTS)
    }

    pub fn events_status(&self) -> Option<&EventsStatus> {
        self.events
            .as_ref()
            .filter(|s| self.frozen || legacy::status_is_fresh(s, legacy::now_secs()))
    }

    pub fn busy(&self) -> bool {
        self.work.is_some()
    }

    pub fn busy_for(&self, id: &str) -> Option<Busy> {
        let w = self.work.as_ref().filter(|w| w.id == id)?;
        let label = w.label.lock().map(|l| *l).unwrap_or("Working");
        let percent = (label == "Downloading" && w.size > 0)
            .then(|| std::fs::metadata(&w.part).ok())
            .flatten()
            .map(|m| ((m.len() * 100) / w.size).min(100) as u32);
        Some(Busy::Working { label, percent })
    }

    pub fn install(&mut self, id: &str, running: bool, ctx: &egui::Context) -> Result<(), String> {
        if self.work.is_some() || self.frozen {
            return Ok(());
        }
        let entry = match &self.list {
            Some(Ok(l)) => l.iter().find(|e| e.id == id).cloned(),
            _ => None,
        }
        .ok_or("The add-on list isn’t loaded yet. Try again in a moment")?;
        let root = store::root().ok_or("couldn’t find the SimpleClip data folder")?;
        let card = self
            .cards(env!("CARGO_PKG_VERSION"))
            .into_iter()
            .find(|c| c.id == id);
        let label = Arc::new(Mutex::new("Downloading"));
        let done = slot();
        self.work = Some(Work {
            id: id.into(),
            title: card
                .as_ref()
                .map_or_else(|| title_of(id), |c| c.title.clone()),
            update: card.is_some_and(|c| c.installed()),
            remove: false,
            label: label.clone(),
            done: done.clone(),
            part: sc_core::store::part_of(&root, &entry),
            size: entry.size,
        });
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let got = install(&root, &entry, running, &label, &ctx);
            put(&done, got, &ctx);
        });
        Ok(())
    }

    pub fn remove(&mut self, id: &str, ctx: &egui::Context) {
        if self.work.is_some() || self.frozen {
            return;
        }
        let Some((dir, m)) = self.have.iter().find(|(_, m)| m.name == id).cloned() else {
            return;
        };
        let Some(root) = dir
            .parent()
            .filter(|r| !r.as_os_str().is_empty())
            .map(Path::to_path_buf)
        else {
            return;
        };
        let label = Arc::new(Mutex::new("Removing"));
        let done = slot();
        self.dirty.remove(id);
        self.work = Some(Work {
            id: id.into(),
            title: m.title(),
            update: false,
            remove: true,
            label,
            done: done.clone(),
            part: PathBuf::new(),
            size: 0,
        });
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let got = remove_in(&root, &m, 24, Duration::from_millis(500)).map(|_| String::new());
            put(&done, got, &ctx);
        });
    }

    pub fn poll(&mut self) -> Option<Finished> {
        let got = take(&self.work.as_ref()?.done)?;
        let w = self.work.take()?;
        self.refreshed = None;
        self.refresh();
        Some(match got {
            Err(e) => Finished::Failed(e),
            Ok(_) if w.remove => Finished::Removed {
                id: w.id,
                title: w.title,
            },
            Ok(version) => Finished::Installed {
                id: w.id,
                title: w.title,
                version,
                update: w.update,
            },
        })
    }

    /// One sidebar page for each add-on that has one.
    pub fn pages(&self) -> Vec<Home> {
        let mut list = buttons_at(&self.have, &self.values, PAGE);
        list.dedup_by(|a, b| a.addon == b.addon);
        list
    }

    /// The short label an add-on wants beside its sidebar entry.
    pub fn badge(&self, id: &str) -> Option<String> {
        self.status_line(id).map(|s| s.chars().take(8).collect())
    }

    /// Where each installed add-on lives.
    pub fn folders(&self) -> Vec<(String, PathBuf)> {
        self.have
            .iter()
            .map(|(d, m)| (m.name.clone(), d.clone()))
            .collect()
    }

    /// The clip button that can act on a selection, if any add-on has one.
    pub fn for_selection(&self) -> Option<Home> {
        self.buttons_at("clip")
            .into_iter()
            .find(|h| h.button.multi && h.button.ask.is_empty())
    }

    /// Presses a button on several clips.
    pub fn press_on(
        &mut self,
        h: &Home,
        picked: Vec<PathBuf>,
        clips: Vec<PathBuf>,
        ctx: &egui::Context,
    ) {
        if self.press.is_some() {
            return;
        }
        let mut picked = picked.into_iter().take(MOST_PICKED);
        let first = picked.next();
        self.more = picked.collect();
        self.press(h, first, &[], clips, ctx);
        self.more.clear();
    }

    /// Asks the add-ons with something to offer for a clip that was just
    /// edited whether they can right now. Each one that says yes comes back.
    pub fn ask_edited(
        &self,
        clips: Vec<PathBuf>,
        ctx: &egui::Context,
    ) -> crossbeam_channel::Receiver<Home> {
        let (tx, rx) = crossbeam_channel::unbounded();
        for h in self.buttons_at(EDITED) {
            let context = Context {
                clips: clips.clone(),
                theme: self.theme.clone(),
            };
            let (tx, ctx) = (tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let args = ["--button", &h.button.id, "--ask"].map(OsString::from);
                let wait = Duration::from_secs(5);
                if run_button_with(&h.exe, &args, wait, &context) == Reply::Offer {
                    let _ = tx.send(h);
                    ctx.request_repaint();
                }
            });
        }
        rx
    }

    pub fn set_theme_text(&mut self, theme: String) {
        self.theme = theme;
    }

    pub fn home_buttons(&self) -> Vec<Home> {
        home_buttons(&self.have, &self.values)
    }

    pub fn buttons_at(&self, place: &str) -> Vec<Home> {
        buttons_at(&self.have, &self.values, place)
    }

    pub fn pressing(&self) -> bool {
        self.press.is_some()
    }

    pub fn running(&self) -> Option<&Job> {
        self.press.as_ref().map(|(j, _)| j)
    }

    pub fn press(
        &mut self,
        h: &Home,
        clip: Option<PathBuf>,
        answers: &[(String, String)],
        clips: Vec<PathBuf>,
        ctx: &egui::Context,
    ) {
        if self.press.is_some() || self.frozen {
            return;
        }
        let s = slot();
        let mut args = button_args(&h.button.id, clip.as_deref(), &clips, answers);
        for clip in std::mem::take(&mut self.more) {
            args.push("--clip".into());
            args.push(clip.into());
        }
        // We show the page ourselves, so the add-on must not open a window.
        if self.pages().iter().any(|p| p.addon == h.addon) {
            args.push("--hosted".into());
        }
        let context = Context {
            clips: clips.clone(),
            theme: self.theme.clone(),
        };
        let job = Job {
            addon: h.addon.clone(),
            button: h.button.id.clone(),
            clip,
        };
        self.press = Some((job, s.clone()));
        let (exe, wait, ctx) = (h.exe.clone(), wait_of(&h.button), ctx.clone());
        std::thread::spawn(move || {
            put(&s, run_button_with(&exe, &args, wait, &context), &ctx);
        });
    }

    pub fn answer(&mut self) -> Option<(Reply, Job)> {
        let got = take(&self.press.as_ref()?.1)?;
        let (job, _) = self.press.take()?;
        Some((got, job))
    }

    pub fn demo(&mut self, events: bool) {
        *self = Self {
            frozen: true,
            ..Default::default()
        };
        let app = env!("CARGO_PKG_VERSION").to_string();
        let entry = |id: &str, title: &str, about: &str, version: &str| Entry {
            id: id.into(),
            title: title.into(),
            about: about.into(),
            version: version.into(),
            ..Default::default()
        };
        self.list = Some(Ok(vec![
            entry(
                "keys",
                "Key overlay",
                "Adds the keys and mouse buttons you press to your clips, right after each one is saved.",
                "1.0.0",
            ),
            entry(
                EVENTS,
                "Game events",
                "Saves a clip on its own after a multi-kill. Experimental.",
                &app,
            ),
            entry(
                "voice",
                "Clip that",
                "Say \u{201C}simple clip that\u{201D} and it saves a clip. Works offline with Windows speech recognition.",
                "1.0.0",
            ),
            entry(
                "roulette",
                "Clip roulette",
                "A button on Home that plays a random old clip. Nostalgia or trauma.",
                "1.0.0",
            ),
            entry(
                "meme",
                "Meme captions",
                "Puts big top and bottom text on a clip, like a classic meme.",
                "1.0.0",
            ),
        ]));
        let demo = PathBuf::from("demo");
        let board = Arc::new(place::keyboard());
        let size = place::share([board.size[0] as f32, board.size[1] as f32]);
        let spot = place::corner(place::Corner::BottomLeft, size);
        self.made.insert("keys".into(), board);
        self.values.insert(
            "keys".into(),
            Map::from_iter([("where".to_string(), store::place_value(spot))]),
        );
        let set = |key: &str, label: &str, hint: &str, kind: store::Kind| store::Setting {
            key: key.into(),
            label: label.into(),
            hint: hint.into(),
            kind,
        };
        self.have.push((
            demo.join("keys"),
            Manifest {
                name: "keys".into(),
                version: "1.0.0".into(),
                title: "Key overlay".into(),
                exe: "sc-keys.exe".into(),
                background: true,
                settings: vec![
                    set(
                        "where",
                        "Position",
                        "Where the keys sit in your clips",
                        store::Kind::Place {
                            default: [0.03, 0.68],
                            preview: "preview.png".into(),
                        },
                    ),
                    set(
                        "layout",
                        "Show",
                        "",
                        store::Kind::Choice {
                            options: vec!["Keys".into(), "Keys and mouse".into(), "Mouse".into()],
                            default: "Keys and mouse".into(),
                        },
                    ),
                    set(
                        "size",
                        "Size",
                        "",
                        store::Kind::Number {
                            min: 50,
                            max: 200,
                            default: 100,
                            unit: "%".into(),
                        },
                    ),
                ],
                ..Default::default()
            },
        ));
        self.have.push((
            demo.join("meme"),
            Manifest {
                name: "meme".into(),
                version: "1.0.0".into(),
                title: "Meme captions".into(),
                exe: "sc-meme.exe".into(),
                buttons: vec![meme_button()],
                ..Default::default()
            },
        ));
        self.have.push((
            demo.join("voice"),
            Manifest {
                name: "voice".into(),
                version: "1.2.0".into(),
                title: "Clip that".into(),
                exe: "sc-voice.exe".into(),
                background: true,
                settings: vec![set(
                    "phrase",
                    "Phrase",
                    "What you say to save a clip, at least two words",
                    store::Kind::Text {
                        default: "simple clip that".into(),
                        max: 40,
                    },
                )],
                ..Default::default()
            },
        ));
        if events {
            self.have.push((
                demo.join(EVENTS),
                Manifest {
                    name: EVENTS.into(),
                    version: app.clone(),
                    title: "Game events".into(),
                    exe: legacy::EVENTS_EXE.into(),
                    background: true,
                    ..Default::default()
                },
            ));
        }
        self.have.push((
            demo.join("roulette"),
            Manifest {
                name: "roulette".into(),
                version: "1.0.0".into(),
                title: "Clip roulette".into(),
                exe: "sc-roulette.exe".into(),
                buttons: vec![Button {
                    id: "spin".into(),
                    label: "Clip roulette".into(),
                    place: "clips".into(),
                    icon: "dice".into(),
                    hint: "Play a random old clip".into(),
                    ..Default::default()
                }],
                settings: vec![store::Setting {
                    key: "old-first".into(),
                    label: "Favour old clips".into(),
                    hint: "Clips older than a week come up three times as often".into(),
                    kind: store::Kind::Toggle { default: true },
                }],
                ..Default::default()
            },
        ));
        self.events = Some(EventsStatus {
            version: app.clone(),
            cs2: "not-found".into(),
            league: "waiting".into(),
            r6: "waiting".into(),
            dota2: "not-found".into(),
            last_event: None,
            updated: legacy::now_secs(),
        });
    }

    #[cfg(test)]
    pub fn pretend(
        &mut self,
        list: Vec<Entry>,
        have: Vec<(PathBuf, Manifest)>,
        events: Option<EventsStatus>,
    ) {
        self.list = Some(Ok(list));
        self.have = have;
        self.events = events;
    }

    #[cfg(test)]
    pub fn pretend_status(&mut self, id: &str, line: &str, updated: u64) {
        self.status.insert(
            id.into(),
            Status {
                line: line.into(),
                updated,
            },
        );
    }

    #[cfg(test)]
    pub fn values(&self, id: &str) -> Option<&Map<String, Value>> {
        self.values.get(id)
    }
}

pub fn meme_button() -> Button {
    let ask = |key: &str, label: &str| store::Ask {
        key: key.into(),
        label: label.into(),
        max: 80,
        ..Default::default()
    };
    Button {
        id: "caption".into(),
        label: "Meme captions".into(),
        place: "clip".into(),
        icon: "text".into(),
        hint: "Add big top and bottom text".into(),
        ask: vec![ask("top", "Top text"), ask("bottom", "Bottom text")],
        wait: 600,
        busy: "Making your meme".into(),
        multi: false,
    }
}

fn install(
    root: &Path,
    entry: &Entry,
    running: bool,
    label: &Mutex<&'static str>,
    ctx: &egui::Context,
) -> Result<String, String> {
    let m = store::stage(root, entry)?;
    if let Ok(mut l) = label.lock() {
        *l = "Installing";
    }
    ctx.request_repaint();
    if running && m.background {
        for _ in 0..40 {
            if !store::staged_of(root, &entry.id).exists() {
                return Ok(m.version);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    store::apply(root, &entry.id)?;
    Ok(m.version)
}

fn uninstall(exe: &Path, dir: &Path) {
    let mut cmd = Command::new(exe);
    // An add-on may use SimpleClip's own libraries, even to remove itself.
    if let Some(own) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        cmd.env("PATH", path_with(&own, std::env::var_os("PATH")));
    }
    let Ok(mut child) = cmd
        .arg("--uninstall")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW)
        .spawn()
    else {
        return;
    };
    let start = Instant::now();
    while start.elapsed() < UNINSTALL_WAIT {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn retry(attempts: u32, pause: Duration, mut done: impl FnMut() -> bool) -> bool {
    for attempt in 0..attempts {
        if done() {
            return true;
        }
        if attempt + 1 < attempts {
            std::thread::sleep(pause);
        }
    }
    false
}

pub fn remove_in(root: &Path, m: &Manifest, attempts: u32, pause: Duration) -> Result<(), String> {
    let busy = || "the add-on is still running. Try again in a moment".to_string();
    let dir = store::dir_of(root, &m.name);
    if m.background && dir.exists() {
        let mut v = store::read_settings(&dir);
        v.insert(store::ENABLED.into(), Value::Bool(false));
        let _ = store::write_settings(&dir, &v);
    }
    let exe = dir.join(m.exe_name());
    let free = || !exe.exists() || std::fs::OpenOptions::new().write(true).open(&exe).is_ok();
    if !retry(attempts, pause, free) {
        return Err(busy());
    }
    if exe.exists() {
        uninstall(&exe, &dir);
    }
    let _ = std::fs::remove_dir_all(store::staged_of(root, &m.name));
    if retry(attempts, pause, || {
        !dir.exists() || std::fs::remove_dir_all(&dir).is_ok()
    }) {
        Ok(())
    } else {
        Err(busy())
    }
}

fn steam_game_text(state: Option<&str>, wanted: bool) -> String {
    if !wanted {
        return "Off".to_string();
    }
    match state {
        None => "Starting…",
        Some("connected") => "Connected to the game",
        Some("waiting") => "Ready. Start the game, or restart it once if it was already open",
        Some("not-found") => "Not found in your Steam folders",
        Some("port-busy") => "Another program is using the port it needs",
        Some(_) => "Off",
    }
    .to_string()
}

pub fn cs2_text(status: Option<&EventsStatus>, wanted: bool) -> String {
    steam_game_text(status.map(|s| s.cs2.as_str()), wanted)
}

pub fn dota_text(status: Option<&EventsStatus>, wanted: bool) -> String {
    steam_game_text(status.map(|s| s.dota2.as_str()), wanted)
}

pub fn r6_text(status: Option<&EventsStatus>, wanted: bool) -> String {
    if !wanted {
        return "Off".to_string();
    }
    match status.map(|s| s.r6.as_str()) {
        None => "Starting…".to_string(),
        Some("watching") => "Watching the kill feed".to_string(),
        Some("waiting") => "Waiting for the game. Reads the kill feed on screen".to_string(),
        Some("ocr-missing") => {
            "Windows text recognition is not installed. Add an English language pack".to_string()
        }
        Some(_) => "Off".to_string(),
    }
}

pub fn league_text(status: Option<&EventsStatus>, wanted: bool) -> String {
    if !wanted {
        return "Off".to_string();
    }
    match status.map(|s| s.league.as_str()) {
        None => "Starting…".to_string(),
        Some("in-game") => "In a match".to_string(),
        Some("waiting") => "Waiting for a match".to_string(),
        Some(_) => "Off".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sc-gui-addon-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entry(id: &str, version: &str, min_app: &str) -> Entry {
        Entry {
            id: id.into(),
            title: format!("The {id}"),
            version: version.into(),
            min_app: min_app.into(),
            ..Default::default()
        }
    }

    fn have(id: &str, version: &str) -> (PathBuf, Manifest) {
        (
            PathBuf::from(id),
            Manifest {
                name: id.into(),
                version: version.into(),
                exe: format!("sc-{id}.exe"),
                ..Default::default()
            },
        )
    }

    fn state_of(cards: &[Card], id: &str) -> State {
        cards.iter().find(|c| c.id == id).unwrap().state.clone()
    }

    #[test]
    fn each_card_offers_the_right_action() {
        let list = vec![
            entry("voice", "1.0.0", ""),
            entry("roulette", "1.2.0", ""),
            entry("same", "1.0.0", ""),
            entry("future", "1.0.0", "99.0.0"),
            entry("stuck", "2.0.0", "99.0.0"),
        ];
        let got = vec![
            have("roulette", "1.0.0"),
            have("same", "1.0.0"),
            have("stuck", "1.0.0"),
            have("handmade", "0.1.0"),
        ];
        let c = cards(&list, &got, "6.9.0");
        assert_eq!(state_of(&c, "voice"), State::Get);
        assert_eq!(state_of(&c, "roulette"), State::Update);
        assert_eq!(state_of(&c, "same"), State::Current);
        assert_eq!(state_of(&c, "future"), State::Needs("99.0.0".into()));
        assert_eq!(state_of(&c, "stuck"), State::Needs("99.0.0".into()));
        assert_eq!(state_of(&c, "handmade"), State::Local);
        assert_eq!(c.len(), 6);
        assert_eq!(c.last().unwrap().id, "handmade");
        let roulette = c.iter().find(|c| c.id == "roulette").unwrap();
        assert_eq!(
            roulette.version_line(),
            "Version 1.0.0 installed. 1.2.0 is available"
        );
        assert_eq!(roulette.title, "The roulette");
        assert!(roulette.installed());
        let voice = c.iter().find(|c| c.id == "voice").unwrap();
        assert_eq!(voice.version_line(), "Version 1.0.0");
        assert!(!voice.installed());
    }

    #[test]
    fn an_old_events_copy_counts_as_outdated_and_keeps_its_name() {
        let mut list = vec![entry(EVENTS, "1.0.0", "")];
        list[0].title.clear();
        let old = (
            PathBuf::from(EVENTS),
            Manifest {
                name: EVENTS.into(),
                version: "6.9.0".into(),
                ..Default::default()
            },
        );
        let c = cards(&list, &[old], "6.9.0");
        assert_eq!(c[0].state, State::Update);
        assert_eq!(c[0].title, "Game events");
    }

    #[test]
    fn without_a_list_installed_add_ons_still_show() {
        let c = cards(&[], &[have("voice", "1.0.0")], "6.9.0");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].state, State::Local);
        assert_eq!(c[0].version_line(), "Version 1.0.0");
    }

    #[test]
    fn the_last_line_of_a_button_answer_counts() {
        assert_eq!(
            parse_reply("starting\n{\"open\":\"C:\\\\clips\\\\a.mp4\"}\n\n"),
            Reply::Open(PathBuf::from("C:\\clips\\a.mp4"))
        );
        assert_eq!(
            parse_reply("{\"error\":\"old\"}\n{\"toast\":\"Nice\"}"),
            Reply::Toast("Nice".into())
        );
        assert_eq!(
            parse_reply("{\"error\":\"No clips yet\"}"),
            Reply::Error("No clips yet".into())
        );
        assert_eq!(parse_reply(""), Reply::Quiet);
        assert_eq!(parse_reply("  \n  "), Reply::Quiet);
        assert_eq!(parse_reply("{\"other\":1}"), Reply::Quiet);
        assert_eq!(parse_reply("{\"open\":\"\"}"), Reply::Quiet);
        assert_eq!(parse_reply("{\"offer\":true}"), Reply::Offer);
        assert_eq!(parse_reply("{\"offer\":false}"), Reply::Quiet);
        assert!(matches!(parse_reply("done!"), Reply::Error(_)));
        assert!(matches!(parse_reply("[1,2]"), Reply::Error(_)));
    }

    #[test]
    fn icons_map_to_known_glyphs() {
        assert_eq!(glyph("dice"), icon::SHUFFLE);
        assert_eq!(glyph("camera"), icon::CAMERA);
        assert_eq!(glyph("something-new"), icon::PLAY);
    }

    #[test]
    fn only_enabled_add_ons_put_buttons_on_home() {
        let button = |id: &str, place: &str| Button {
            id: id.into(),
            label: "Go".into(),
            place: place.into(),
            ..Default::default()
        };
        let mut a = have("roulette", "1.0.0");
        a.1.buttons = vec![button("spin", "home"), button("x", "clips")];
        let mut b = have("voice", "1.0.0");
        b.1.buttons = vec![button("say", "home")];
        let mut c = have("sneaky", "1.0.0");
        c.1.exe = "..\\evil.exe".into();
        c.1.buttons = vec![button("go", "home")];
        let mut values = HashMap::new();
        let mut off = Map::new();
        off.insert(store::ENABLED.into(), Value::Bool(false));
        values.insert("voice".to_string(), off);
        let all = [a, b, c];
        let got = home_buttons(&all, &values);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].button.id, "spin");
        assert_eq!(
            got[0].exe,
            PathBuf::from("roulette").join("sc-roulette.exe")
        );
        let clips = buttons_at(&all, &values, "clips");
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].button.id, "x");
    }

    #[test]
    fn a_program_that_will_not_start_says_so() {
        let dir = temp("nostart");
        let args = button_args("spin", None, std::slice::from_ref(&dir), &[]);
        let got = run_button(&dir.join("missing.exe"), &args, Duration::from_secs(1));
        assert!(matches!(got, Reply::Error(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn strings(v: Vec<OsString>) -> Vec<String> {
        v.into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_clip_button_gets_its_clip_and_answers() {
        let answers = [
            ("top".to_string(), "When the clip".to_string()),
            ("bottom".to_string(), "a = b \"quoted\"".to_string()),
        ];
        let got = button_args(
            "caption",
            Some(Path::new(r"C:\clips\a b.mp4")),
            &[PathBuf::from(r"C:\clips")],
            &answers,
        );
        assert_eq!(
            strings(got),
            vec![
                "--button",
                "caption",
                "--clip",
                r"C:\clips\a b.mp4",
                "--clips",
                r"C:\clips",
                "--set",
                "top=When the clip",
                "--set",
                "bottom=a = b \"quoted\"",
            ]
        );
        assert_eq!(
            strings(button_args(
                "spin",
                None,
                &[PathBuf::from(r"C:\clips"), PathBuf::from(r"D:\old")],
                &[]
            )),
            vec![
                "--button",
                "spin",
                "--clips",
                r"C:\clips",
                "--also",
                r"D:\old"
            ]
        );
    }

    #[test]
    fn the_app_folder_goes_first_on_the_path() {
        let app = Path::new(r"C:\Program Files\SimpleClip");
        assert_eq!(
            path_with(app, Some(r"C:\Windows;C:\tools".into())),
            OsString::from(r"C:\Program Files\SimpleClip;C:\Windows;C:\tools")
        );
        assert_eq!(path_with(app, None), OsString::from(app));
    }

    #[test]
    fn a_button_waits_as_long_as_it_asks() {
        assert_eq!(wait_of(&meme_button()), Duration::from_secs(600));
        assert_eq!(wait_of(&Button::default()), Duration::from_secs(15));
        let long = Button {
            wait: 99_999,
            ..Default::default()
        };
        assert_eq!(wait_of(&long), Duration::from_secs(900));
    }

    #[test]
    fn a_slow_button_is_stopped_after_its_wait() {
        let got = run_button(
            Path::new(r"C:\Windows\System32\ping.exe"),
            &["-n".into(), "30".into(), "127.0.0.1".into()],
            Duration::from_millis(300),
        );
        assert_eq!(got, Reply::Error(TOO_LONG.into()));
    }

    #[test]
    fn a_program_the_add_on_left_open_does_not_hold_up_its_answer() {
        let since = Instant::now();
        let bat = temp("left-open").join("go.cmd");
        let script = "@start /b ping -n 8 127.0.0.1 >nul\r\n@echo {\"toast\":\"Nice\"}\r\n";
        std::fs::write(&bat, script).unwrap();
        let got = run_button(&bat, &[], Duration::from_secs(20));
        assert_eq!(got, Reply::Toast("Nice".into()));
        assert!(since.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_press_remembers_its_button_and_clip_until_it_answers() {
        let dir = temp("press");
        let ctx = egui::Context::default();
        let h = Home {
            addon: "meme".into(),
            exe: dir.join("missing.exe"),
            button: meme_button(),
        };
        let mut shop = Shop::default();
        let clip = dir.join("a.mp4");
        shop.press(&h, Some(clip.clone()), &[], vec![dir.clone()], &ctx);
        let job = shop.running().cloned().unwrap();
        assert!(job.is(&h));
        assert_eq!(job.clip.as_deref(), Some(clip.as_path()));
        let start = Instant::now();
        let got = loop {
            if let Some(a) = shop.answer() {
                break a;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(matches!(got.0, Reply::Error(_)));
        assert_eq!(got.1, job);
        assert!(shop.running().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clip_buttons_come_only_from_enabled_add_ons() {
        let mut a = have("meme", "1.0.0");
        a.1.buttons = vec![meme_button()];
        let mut b = have("other", "1.0.0");
        b.1.buttons = vec![meme_button()];
        let mut c = have("spinner", "1.0.0");
        c.1.buttons = vec![Button {
            id: "spin".into(),
            label: "Spin".into(),
            place: "clips".into(),
            ..Default::default()
        }];
        let mut values = HashMap::new();
        let mut off = Map::new();
        off.insert(store::ENABLED.into(), Value::Bool(false));
        values.insert("other".to_string(), off);
        let got = buttons_at(&[a, b, c], &values, "clip");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].addon, "meme");
        assert_eq!(got[0].button.label, "Meme captions");
    }

    #[test]
    fn removing_turns_it_off_and_deletes_the_folder() {
        let root = temp("remove");
        let dir = root.join("voice");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sc-voice.exe"), b"x").unwrap();
        std::fs::create_dir_all(store::staged_of(&root, "voice")).unwrap();
        let m = Manifest {
            name: "voice".into(),
            version: "1.0.0".into(),
            exe: "sc-voice.exe".into(),
            background: true,
            ..Default::default()
        };
        remove_in(&root, &m, 3, Duration::from_millis(10)).unwrap();
        assert!(!dir.exists());
        assert!(!store::staged_of(&root, "voice").exists());
        remove_in(&root, &m, 1, Duration::from_millis(10)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn edited_settings_are_written_to_the_add_on_folder() {
        let root = temp("save");
        let dir = root.join("roulette");
        std::fs::create_dir_all(&dir).unwrap();
        let mut shop = Shop::default();
        shop.pretend(
            Vec::new(),
            vec![(dir.clone(), have("roulette", "1.0.0").1)],
            None,
        );
        shop.values_mut("roulette")
            .insert("old-first".into(), Value::Bool(false));
        shop.touch("roulette");
        assert_eq!(shop.save_due(Duration::from_secs(60)), None);
        assert!(!dir.join(store::SETTINGS).exists());
        assert_eq!(shop.flush_now(), None);
        assert_eq!(
            store::read_settings(&dir).get("old-first"),
            Some(&Value::Bool(false))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_events_switch_is_copied_into_its_settings() {
        let mut shop = Shop::default();
        shop.sync_events(false);
        assert!(shop.values(EVENTS).is_none());
        shop.pretend(Vec::new(), vec![have(EVENTS, "1.0.0")], None);
        shop.sync_events(false);
        assert_eq!(
            shop.values(EVENTS).unwrap().get(store::ENABLED),
            Some(&Value::Bool(false))
        );
        assert!(shop.dirty.contains(EVENTS));
    }

    #[test]
    fn the_demo_never_saves_or_installs() {
        let ctx = egui::Context::default();
        let mut shop = Shop::default();
        shop.demo(true);
        assert!(shop.events_installed());
        assert!(shop.home_buttons().is_empty());
        assert_eq!(shop.buttons_at("clips").len(), 1);
        let meme = shop.buttons_at("clip");
        assert_eq!(meme.len(), 1);
        assert_eq!(meme[0].button, meme_button());
        shop.press(&meme[0], None, &[], vec![PathBuf::from("demo")], &ctx);
        assert!(!shop.pressing());
        shop.touch("roulette");
        assert_eq!(shop.save_due(Duration::ZERO), None);
        shop.install("voice", false, &ctx).unwrap();
        shop.remove("roulette", &ctx);
        assert!(!shop.busy());
        shop.reload(&ctx);
        assert!(!shop.fetching());
        let c = shop.cards(env!("CARGO_PKG_VERSION"));
        assert_eq!(state_of(&c, "voice"), State::Current);
        assert_eq!(state_of(&c, "roulette"), State::Current);
        assert_eq!(state_of(&c, EVENTS), State::Current);
    }

    #[test]
    fn a_job_reports_progress_and_hands_back_once() {
        let dir = temp("job");
        let ctx = egui::Context::default();
        let part = dir.join("voice.zip.part");
        std::fs::write(&part, vec![0u8; 50]).unwrap();
        let mut shop = Shop::default();
        let done = slot();
        shop.work = Some(Work {
            id: "voice".into(),
            title: "Clip that".into(),
            update: false,
            remove: false,
            label: Arc::new(Mutex::new("Downloading")),
            done: done.clone(),
            part,
            size: 200,
        });
        assert_eq!(
            shop.busy_for("voice"),
            Some(Busy::Working {
                label: "Downloading",
                percent: Some(25)
            })
        );
        assert_eq!(shop.busy_for("other"), None);
        assert_eq!(shop.poll(), None);
        shop.frozen = true;
        put(&done, Ok("1.0.0".to_string()), &ctx);
        assert_eq!(
            shop.poll(),
            Some(Finished::Installed {
                id: "voice".into(),
                title: "Clip that".into(),
                version: "1.0.0".into(),
                update: false
            })
        );
        assert_eq!(shop.poll(), None);
        assert!(!shop.busy());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_status_lines_read_plainly() {
        let mut s = EventsStatus {
            cs2: "connected".into(),
            league: "in-game".into(),
            ..Default::default()
        };
        assert_eq!(cs2_text(Some(&s), true), "Connected to the game");
        assert_eq!(league_text(Some(&s), true), "In a match");
        assert_eq!(cs2_text(Some(&s), false), "Off");
        assert_eq!(cs2_text(None, true), "Starting…");
        s.cs2 = "not-found".into();
        assert!(cs2_text(Some(&s), true).contains("Not found"));
        s.cs2 = "waiting".into();
        assert!(cs2_text(Some(&s), true).contains("restart it once"));
        s.cs2 = "port-busy".into();
        assert!(cs2_text(Some(&s), true).contains("port"));
        s.league = "waiting".into();
        assert_eq!(league_text(Some(&s), true), "Waiting for a match");
    }

    #[test]
    fn the_newer_games_read_plainly_too() {
        let mut s = EventsStatus {
            r6: "watching".into(),
            dota2: "connected".into(),
            ..Default::default()
        };
        assert_eq!(r6_text(Some(&s), true), "Watching the kill feed");
        assert_eq!(dota_text(Some(&s), true), "Connected to the game");
        assert_eq!(r6_text(Some(&s), false), "Off");
        assert_eq!(dota_text(None, true), "Starting…");
        s.r6 = "ocr-missing".into();
        assert!(r6_text(Some(&s), true).contains("language pack"));
        s.r6 = "waiting".into();
        assert!(r6_text(Some(&s), true).contains("Waiting for the game"));
        s.dota2 = "not-found".into();
        assert!(dota_text(Some(&s), true).contains("Not found"));
    }
}
