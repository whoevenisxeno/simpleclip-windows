//! The Vault tab: the server's folders, used like folders of your own.

use super::modal::Dialog;
use super::{background, file_label, take, App, Slot};
use crate::data::{self, Settings, VaultAccount};
use crate::look::theme::{self, icon, pal_ui};
use crate::look::widgets::{self, button_if, primary_button, quiet_button, small, Tone};
use crate::safe;
use crate::vault::{parse_key, Client, Entry, Info};
use eframe::egui::{self, FontId, RichText};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub enum Task {
    Upload { file: PathBuf, folder: String },
    Download { path: String },
}

struct Transfer {
    label: String,
    upload: bool,
    stop: Arc<AtomicBool>,
    step: Arc<Mutex<(u64, u64)>>,
    done: Option<Slot<Result<String, String>>>,
}

struct Listing {
    folder: String,
    info: Info,
    entries: Vec<Entry>,
}

#[derive(Default)]
pub struct VaultState {
    client: Option<Client>,
    pub info: Option<Info>,
    pub folder: String,
    pub entries: Vec<Entry>,
    pub key_text: String,
    error: Option<String>,
    listing: Option<Slot<Result<Listing, String>>>,
    joining: Option<Slot<Result<(Client, String, Info), String>>>,
    change: Option<Slot<Result<(), String>>>,
    waiting: VecDeque<Task>,
    active: Option<Transfer>,
}

pub fn pretty(folder: &str) -> String {
    folder
        .replacen("shared", "Shared", 1)
        .replacen("mine", "My folder", 1)
}

impl VaultState {
    pub fn restore(&mut self, settings: &Settings, ctx: &egui::Context) {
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
                self.open("shared".into(), ctx);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// For the screenshot mode.
    pub fn demo(&mut self, info: Info, entries: Vec<Entry>) {
        self.client = Client::new("https://vault.example.com", "demo-demo-demo-demo").ok();
        self.info = Some(info);
        self.entries = entries;
        self.folder = "shared".into();
    }

    pub fn connected(&self) -> bool {
        self.client.is_some()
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

    pub fn open(&mut self, folder: String, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if self.folder != folder {
            self.entries.clear();
        }
        self.folder = folder.clone();
        self.listing = Some(background(ctx, move || {
            let info = client.info()?;
            let entries = client.list(&folder)?;
            Ok(Listing {
                folder,
                info,
                entries,
            })
        }));
    }

    fn act(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce(Client) -> Result<(), String> + Send + 'static,
    ) {
        if let Some(client) = self.client.clone() {
            self.error = None;
            self.change = Some(background(ctx, move || work(client)));
        }
    }

    pub fn mkdir(&mut self, path: String, ctx: &egui::Context) {
        self.act(ctx, move |c| c.mkdir(&path));
    }

    pub fn rename(&mut self, path: String, name: String, ctx: &egui::Context) {
        self.act(ctx, move |c| c.rename(&path, &name));
    }

    pub fn delete(&mut self, path: String, ctx: &egui::Context) {
        self.act(ctx, move |c| c.delete(&path));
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

    fn forget(&mut self) {
        self.stop_all();
        *self = Self::default();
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
        let mut report = move |done: u64, size: u64| {
            if let Ok(mut g) = p.lock() {
                *g = (done, size);
            }
            repaint.request_repaint();
        };
        let (label, upload) = match &task {
            Task::Upload { file, .. } => (file_label(file), true),
            Task::Download { path } => (
                path.rsplit('/').next().unwrap_or_default().to_string(),
                false,
            ),
        };
        let done = background(ctx, move || match task {
            Task::Upload { file, folder } => client
                .upload(&file, &folder, &s, &mut report)
                .map(|name| format!("Uploaded {name} to {}", pretty(&folder))),
            Task::Download { path } => client
                .download(&path, &into, &s, &mut report)
                .map(|to| format!("Saved {}", to.display())),
        });
        self.active = Some(Transfer {
            label,
            upload,
            stop,
            step,
            done: Some(done),
        });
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
                    app.vault.open("shared".into(), ctx);
                }
                None => app.vault.error = Some("Windows couldn't encrypt the vault key".into()),
            },
            Err(e) => app.vault.error = Some(e),
        }
    }
    if let Some(got) = take(&mut app.vault.listing) {
        match got {
            Ok(l) if l.folder == app.vault.folder => {
                app.vault.info = Some(l.info);
                app.vault.entries = l.entries;
                app.vault.error = None;
            }
            Ok(_) => {}
            Err(e) => app.vault.error = Some(e),
        }
    }
    if let Some(got) = take(&mut app.vault.change) {
        let folder = app.vault.folder.clone();
        app.vault.open(folder, ctx);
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
            Ok(text) => app.note(true, text),
            Err(e) => app.note(false, format!("{label}: {e}")),
        }
        if upload && app.vault.waiting.is_empty() {
            let folder = app.vault.folder.clone();
            app.vault.open(folder, ctx);
        }
    }
    let into = app.settings.download_dir();
    app.vault.start_next(ctx, into);
}

pub fn transfer_bar(app: &mut App, ui: &mut egui::Ui) {
    let waiting = app.vault.waiting.len();
    let Some(t) = &app.vault.active else {
        return;
    };
    let (done, size) = t.step.lock().map(|g| *g).unwrap_or_default();
    ui.horizontal(|ui| {
        if quiet_button(ui, None, "Cancel").clicked() {
            t.stop.store(true, Ordering::Relaxed);
        }
        let verb = if t.upload { "Uploading" } else { "Downloading" };
        let more = if waiting > 0 {
            format!(", {waiting} more waiting")
        } else {
            String::new()
        };
        let text = if size == 0 {
            format!("Preparing {}{more}", t.label)
        } else {
            format!("{verb} {} ({}){more}", t.label, safe::size_text(size))
        };
        let accent = pal_ui(ui).accent;
        ui.add(
            egui::ProgressBar::new(done as f32 / size.max(1) as f32)
                .fill(accent)
                .text(text),
        );
    });
}

impl App {
    /// Every upload goes through the warning first.
    pub fn ask_upload(&mut self, files: Vec<PathBuf>) {
        if !self.vault.connected() {
            return self.note(false, "Add a vault first");
        }
        if self.vault.info.as_ref().is_some_and(|i| i.role == "viewer") {
            return self.note(false, "Your key can only look and download");
        }
        let files: Vec<PathBuf> = files
            .into_iter()
            .filter(|p| {
                p.is_file()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .and_then(safe::clean_name)
                        .is_some()
            })
            .collect();
        if files.is_empty() {
            return self.note(false, "Only clips and screenshots can be uploaded");
        }
        self.dialog = Some(Dialog::Upload {
            files,
            folder: self.vault.folder.clone(),
        });
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let title = app
        .vault
        .info
        .as_ref()
        .filter(|_| app.vault.connected())
        .map_or("Vault".to_string(), |i| i.name.clone());
    super::heading(
        app,
        ui,
        &title,
        "A clip folder on a server that you or a friend runs. Use it like a folder of your own.",
    );
    if !app.vault.connected() {
        return join_card(app, ui);
    }
    header(app, ui);
    if let Some(e) = &app.vault.error {
        let red = pal_ui(ui).red;
        widgets::warning(ui, red, e);
    }
    if let Some(clip) = app.ready.clone() {
        widgets::section(ui, Some("Ready to upload"), |s| {
            s.row(
                &file_label(&clip),
                "Open another folder first if you want it somewhere else.",
                |ui| {
                    if quiet_button(ui, None, "Dismiss").clicked() {
                        app.ready = None;
                    }
                    if primary_button(
                        ui,
                        Some(icon::SAVE),
                        &format!("Upload to {}", pretty(&app.vault.folder)),
                    )
                    .clicked()
                    {
                        app.ask_upload(vec![clip.clone()]);
                    }
                },
            );
        });
    }
    browser(app, ui, ctx);
}

fn join_card(app: &mut App, ui: &mut egui::Ui) {
    widgets::section(ui, Some("Add a vault"), |s| {
        s.full(|ui| {
            small(
                ui,
                "Paste the vault key the owner gave you. It works like a password.",
            );
            ui.add(
                egui::TextEdit::singleline(&mut app.vault.key_text)
                    .password(true)
                    .hint_text(widgets::hint(ui, "SCV1-\u{2026}"))
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                let ready = !app.vault.key_text.trim().is_empty() && app.vault.joining.is_none();
                if button_if(
                    ui,
                    ready,
                    Tone::Primary,
                    Some(icon::ADD),
                    "Add vault\u{2026}",
                ) {
                    match parse_key(&app.vault.key_text) {
                        Ok((url, token)) => app.dialog = Some(Dialog::JoinVault { url, token }),
                        Err(e) => app.vault.error = Some(e),
                    }
                }
                if app.vault.joining.is_some() {
                    ui.spinner();
                }
                if app.settings.vault.is_some()
                    && quiet_button(ui, None, "Forget the saved vault").clicked()
                {
                    app.settings.vault = None;
                    app.store();
                    app.vault.forget();
                }
            });
            if let Some(e) = &app.vault.error {
                let red = pal_ui(ui).red;
                widgets::warning(ui, red, e);
            }
        });
    });
}

fn header(app: &mut App, ui: &mut egui::Ui) {
    widgets::section(ui, None, |s| {
        if let Some(i) = &app.vault.info {
            s.full(|ui| {
                let part = i.used as f32 / i.quota.max(1) as f32;
                let used = format!(
                    "{} of {} used",
                    safe::size_text(i.used),
                    safe::size_text(i.quota)
                );
                ui.label(RichText::new(used).font(FontId::new(15.0, theme::semibold())));
                let p = pal_ui(ui);
                let (bar, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 6.0),
                    egui::Sense::hover(),
                );
                ui.painter()
                    .rect_filled(bar, egui::Rounding::same(3.0), p.card_hi);
                let mut full = bar;
                full.set_width((bar.width() * part.min(1.0)).max(6.0));
                let color = if part > 0.9 { p.orange } else { p.accent };
                ui.painter()
                    .rect_filled(full, egui::Rounding::same(3.0), color);
                let mine = if i.user_quota > 0 {
                    format!(
                        "{} of {}",
                        safe::size_text(i.user_used),
                        safe::size_text(i.user_quota)
                    )
                } else {
                    safe::size_text(i.user_used)
                };
                small(
                    ui,
                    format!("Signed in as {} ({}). Your uploads: {mine}", i.user, i.role),
                );
            });
        }
        let url = app
            .settings
            .vault
            .as_ref()
            .map(|v| v.url.clone())
            .unwrap_or_else(|| {
                app.vault
                    .client
                    .as_ref()
                    .map(|c| c.url().to_string())
                    .unwrap_or_default()
            });
        let (kind, line) = if url.starts_with("http://") {
            (
                "Plain HTTP: home network only",
                format!("{url}. {}", crate::notice::VAULT_HTTP),
            )
        } else {
            ("Encrypted with HTTPS", url)
        };
        s.row(kind, &line, |ui| {
            if quiet_button(ui, None, "Forget this vault").clicked() {
                app.settings.vault = None;
                app.store();
                app.vault.forget();
            }
        });
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Root {
    Shared,
    Mine,
}

fn browser(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let folder = app.vault.folder.clone();
    let writer = app.vault.info.as_ref().is_some_and(|i| i.role != "viewer");
    let mut root = if folder.starts_with("mine") {
        Root::Mine
    } else {
        Root::Shared
    };
    ui.horizontal(|ui| {
        if widgets::segmented(
            ui,
            &mut root,
            &[(Root::Shared, "Shared"), (Root::Mine, "My folder")],
        ) {
            app.vault.open(
                if root == Root::Mine { "mine" } else { "shared" }.into(),
                ctx,
            );
        }
        if app.vault.listing.is_some() {
            ui.spinner();
        }
    });
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        if writer && primary_button(ui, Some(icon::ADD), "Upload clips\u{2026}").clicked() {
            let picked = app.pick_clips();
            if !picked.is_empty() {
                app.ask_upload(picked);
            }
        }
        if writer && quiet_button(ui, Some(icon::FOLDER), "New folder").clicked() {
            app.dialog = Some(Dialog::NewFolder {
                parent: folder.clone(),
                name: String::new(),
            });
        }
        if quiet_button(ui, Some(icon::REFRESH), "Refresh").clicked() {
            app.vault.open(folder.clone(), ctx);
        }
        if let Some((up, _)) = folder.rsplit_once('/') {
            if quiet_button(ui, Some(icon::BACK), "Up").clicked() {
                app.vault.open(up.to_string(), ctx);
            }
        }
    });
    let entries = app.vault.entries.clone();
    widgets::section(ui, Some(&pretty(&folder)), |s| {
        if entries.is_empty() && app.vault.listing.is_none() {
            s.full(|ui| small(ui, "This folder is empty."));
        }
        for e in &entries {
            let path = format!("{folder}/{}", e.name);
            let detail = if e.dir {
                format!("Folder by {}", e.owner)
            } else {
                format!("{} \u{2022} by {}", safe::size_text(e.size), e.owner)
            };
            s.row(&e.name, &detail, |ui| {
                if e.can_change {
                    if quiet_button(ui, None, "Delete").clicked() {
                        app.dialog = Some(Dialog::DeleteInVault {
                            path: path.clone(),
                            name: e.name.clone(),
                            folder: e.dir,
                        });
                    }
                    if quiet_button(ui, None, "Rename").clicked() {
                        app.dialog = Some(Dialog::Rename {
                            path: path.clone(),
                            name: e.name.clone(),
                        });
                    }
                }
                if e.dir {
                    if quiet_button(ui, Some(icon::FOLDER), "Open").clicked() {
                        app.vault.open(path.clone(), ctx);
                    }
                } else if quiet_button(ui, Some(icon::SAVE), "Download").clicked() {
                    app.vault.queue(Task::Download { path: path.clone() });
                }
            });
        }
    });
    if writer {
        small(
            ui,
            "You can also drag clips onto this window to upload them here.",
        );
    }
}
