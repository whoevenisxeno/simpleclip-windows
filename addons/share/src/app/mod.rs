//! The Clip sharing window.

mod alert;
mod estimate;
mod fresh;
mod friends;
mod hosted;
mod hosting;
pub mod inbox;
mod library;
mod modal;
mod peek;
mod picker;
mod player;
mod reconnect;
mod send;
mod setup;
mod shots;
mod squeeze;
mod thumbs;
mod vaultui;
mod watch;

use crate::data::{self, Friend, Settings};
use crate::look::theme::{self, icon, pal, pal_ui};
use crate::look::{self, widgets};
use crate::p2p::{Event, Node, Peer};
use crate::{net, safe, wire};
use eframe::egui::{self, vec2, FontId, RichText};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often to check whether SimpleClip's theme was changed.
const THEME_CHECK: Duration = Duration::from_secs(3);

/// The answer from a background job, picked up by the next frame.
pub type Slot<T> = Arc<Mutex<Option<T>>>;

pub fn background<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> T + Send + 'static,
) -> Slot<T> {
    let slot: Slot<T> = Arc::default();
    let (out, ctx) = (slot.clone(), ctx.clone());
    std::thread::spawn(move || {
        let got = work();
        if let Ok(mut g) = out.lock() {
            *g = Some(got);
        }
        ctx.request_repaint();
    });
    slot
}

pub fn take<T>(slot: &mut Option<Slot<T>>) -> Option<T> {
    let got = slot.as_ref()?.lock().ok()?.take()?;
    *slot = None;
    Some(got)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Vault,
    Friends,
    Setup,
}

pub struct Conn {
    pub peer: Peer,
    pub verified: bool,
}

pub struct Offer {
    pub session: u64,
    pub xfer: u64,
    pub name: String,
    pub size: u64,
}

pub struct App {
    pub settings: Settings,
    pub node: Node,
    events: Receiver<Event>,
    pub alerts: std::sync::Arc<alert::Switches>,
    pub tab: Tab,
    pub agree: Vec<bool>,
    pub conns: Vec<Conn>,
    pub requests: Vec<(Peer, Instant)>,
    pub offers: Vec<Offer>,
    pub shown: modal::Shown,
    pub dialog: Option<modal::Dialog>,
    pub hosting: hosting::Hosting,
    /// The way picked in the invite sheet.
    pub invite_way: hosting::Way,
    pub wipe_on_exit: bool,
    pub addresses: Vec<(String, std::net::Ipv4Addr)>,
    pub target: String,
    pub connecting: Option<String>,
    pub share_paths: Vec<PathBuf>,
    /// Clips from SimpleClip waiting on this page to be sent somewhere.
    pub ready: Vec<PathBuf>,
    /// Clips just sent over from SimpleClip: asks where they should go.
    pub send: Option<Vec<PathBuf>>,
    /// What has been filled in for them so far.
    pub form: Option<send::Form>,
    pub picker: Option<picker::Picker>,
    pub thumbs: thumbs::Thumbs,
    pub friend_views: std::collections::HashMap<u64, library::View>,
    pub local_tags: Option<(Instant, crate::media::Library)>,
    pub copied: Option<Instant>,
    pub watch: Option<watch::Watch>,
    pub facts: estimate::Facts,
    pub again: reconnect::Reconnect,
    came_from_clips: bool,
    pub notes: Vec<(bool, String)>,
    /// Damaged files found at the start, shown until dismissed.
    pub lost: Vec<String>,
    pub vault: vaultui::VaultState,
    /// Which things in the vault you have seen.
    pub fresh: fresh::Fresh,
    pub help: setup::HelpState,
    /// Set when we are a page inside SimpleClip.
    host: Option<hosted::Host>,
    idle_since: Instant,
    theme: (String, Option<String>),
    next_theme: Instant,
    logo: Option<egui::TextureHandle>,
    next_inbox: Instant,
    _lock: Option<std::fs::File>,
    shots: Option<shots::Shots>,
}

impl App {
    fn new(
        ctx: &egui::Context,
        lock: Option<std::fs::File>,
        shots: Option<shots::Shots>,
        host: Option<hosted::Host>,
    ) -> Result<Self, String> {
        theme::install_fonts(ctx);
        let theme = look::app_choice();
        look::apply(ctx, &theme);
        let (settings, settings_lost) = data::load_or_reset()?;
        let (keys, identity_lost) = match &shots {
            Some(_) => (wire::generate_keys(), None),
            None => data::identity()?,
        };
        let waker = ctx.clone();
        // Copies a crash may have left. Only one window runs at a time.
        crate::shrink::tidy();
        // Events pass through the notifier, which wakes the window after.
        let (node, events) = Node::new(keys, settings.policy(), || {});
        let alerts = std::sync::Arc::new(alert::Switches::default());
        alerts.set(&settings.prefs);
        alert::keep_going(alerts.clone());
        let events = alert::watch(events, alerts.clone(), move || waker.request_repaint());
        node.set_describer(crate::p2p::Describer {
            meta: crate::media::describe,
            preview: |file| crate::media::small_preview(file, crate::p2p::MAX_PREVIEW),
        });
        let mut app = Self {
            agree: vec![false; crate::notice::AGREE.len()],
            settings,
            node,
            events,
            alerts,
            tab: Tab::Friends,
            conns: Vec::new(),
            requests: Vec::new(),
            offers: Vec::new(),
            shown: Default::default(),
            dialog: None,
            hosting: Default::default(),
            invite_way: Default::default(),
            wipe_on_exit: false,
            addresses: net::local_addresses(),
            target: String::new(),
            connecting: None,
            share_paths: Vec::new(),
            ready: Vec::new(),
            send: None,
            form: None,
            picker: None,
            thumbs: thumbs::Thumbs::new(ctx.clone()),
            friend_views: Default::default(),
            local_tags: None,
            copied: None,
            watch: None,
            facts: Default::default(),
            again: Default::default(),
            came_from_clips: false,
            notes: Vec::new(),
            lost: settings_lost.into_iter().chain(identity_lost).collect(),
            vault: Default::default(),
            fresh: fresh::Fresh::load(),
            help: Default::default(),
            host,
            idle_since: Instant::now(),
            theme,
            next_theme: Instant::now() + THEME_CHECK,
            logo: None,
            next_inbox: Instant::now(),
            _lock: lock,
            shots,
        };
        if app.shots.is_none() {
            // A crash may have left a port open on the router.
            app.unmap(ctx);
            app.vault.restore(&app.settings, ctx);
            // With a vault, that is what you came for.
            if app.settings.vault.is_some() {
                app.tab = Tab::Vault;
            }
        }
        Ok(app)
    }

    pub fn note(&mut self, good: bool, text: impl Into<String>) {
        self.notes.push((good, text.into()));
        let extra = self.notes.len().saturating_sub(6);
        self.notes.drain(..extra);
    }

    /// Saves the settings and tells the running connections.
    pub fn store(&mut self) {
        if self.shots.is_some() {
            return;
        }
        self.node.set_policy(self.settings.policy());
        self.alerts.set(&self.settings.prefs);
        if let Err(e) = data::save(&self.settings) {
            self.note(false, e);
        }
    }

    pub fn block(&mut self, peer: &Peer) {
        let friend = Friend {
            name: peer.name.clone(),
            key: safe::hex(&peer.key),
        };
        self.settings.friends.retain(|f| f.key != friend.key);
        if !self.settings.blocked.iter().any(|f| f.key == friend.key) {
            self.settings.blocked.push(friend);
        }
        self.store();
    }

    pub fn trust(&mut self, peer: &Peer, on: bool) {
        let key = safe::hex(&peer.key);
        self.settings.friends.retain(|f| f.key != key);
        if on {
            self.settings.friends.push(Friend {
                name: peer.name.clone(),
                key,
            });
        }
        self.store();
    }

    pub fn add_shares(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let mut skipped = 0;
        for p in paths {
            let clip = p
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(safe::clean_name);
            if clip.is_none() || !p.is_file() {
                skipped += 1;
            } else if !self.share_paths.contains(&p) {
                self.share_paths.push(p);
            }
        }
        if skipped > 0 {
            self.note(false, "Only clips and screenshots can be shared");
        }
        self.node.set_shares(&self.share_paths);
    }

    pub fn browse_files(&self) -> Vec<PathBuf> {
        let mut d = rfd::FileDialog::new().add_filter("Clips and screenshots", safe::MEDIA);
        if let Some(dir) = self.settings.clips_dirs.first() {
            d = d.set_directory(dir);
        }
        d.pick_files().unwrap_or_default()
    }

    /// Any kind of file, for the vault's other files.
    pub fn browse_any_files(&self) -> Vec<PathBuf> {
        rfd::FileDialog::new().pick_files().unwrap_or_default()
    }

    pub fn shots_off(&self) -> bool {
        self.shots.is_none()
    }

    /// Gives a clip that arrived its description and bookmarks in SimpleClip.
    pub fn annotate(&self, path: &std::path::Path, meta: &crate::vault::Meta, from: &str) {
        self.ask_host(serde_json::json!({
            "do": "annotate", "path": path,
            "note": meta.note, "tags": meta.tags, "game": meta.game, "from": from,
        }));
    }

    /// Asks SimpleClip to do something. False when we are not its page.
    pub fn ask_host(&self, request: serde_json::Value) -> bool {
        match &self.host {
            Some(host) => {
                host.ask(request);
                true
            }
            None => false,
        }
    }

    /// Goes back to where you were choosing clips.
    pub fn back_to_clips(&mut self) {
        if std::mem::take(&mut self.came_from_clips) {
            self.ask_host(serde_json::json!({ "do": "back" }));
        }
    }

    fn poll_events(&mut self, _ctx: &egui::Context) {
        while let Ok(e) = self.events.try_recv() {
            match e {
                Event::Request { peer } => {
                    self.tell_host(&format!(
                        "{} wants to connect. Open Sharing to answer",
                        peer.name
                    ));
                    self.requests.push((peer, Instant::now()));
                }
                Event::RequestGone { session } => {
                    self.requests.retain(|(p, _)| p.session != session)
                }
                Event::Waiting { safety, .. } => {
                    self.connecting = Some(format!(
                        "Waiting for them to let you in. Your safety code: {safety}"
                    ))
                }
                Event::Connected {
                    peer,
                    verified,
                    incoming,
                } => {
                    self.connecting = None;
                    if !incoming {
                        self.again.trying = None;
                    }
                    self.note(true, format!("Connected to {}", peer.name));
                    // Otherwise they are remembered once the codes match.
                    if verified {
                        self.remember_friend(&peer, incoming);
                    }
                    self.conns.push(Conn { peer, verified });
                }
                Event::ConnectFailed(why) => {
                    self.connecting = None;
                    self.again.dialing = None;
                    match self.again.trying.take() {
                        Some(name) => self.note(
                            false,
                            format!("Couldn't reach {name}: {why}. Ask them to press Go online, or to send a new code"),
                        ),
                        None => self.note(false, why),
                    }
                }
                Event::Disconnected { session, .. } => {
                    if let Some(c) = self.conns.iter().find(|c| c.peer.session == session) {
                        let text = format!("{} disconnected", c.peer.name);
                        self.note(false, text);
                    }
                    self.conns.retain(|c| c.peer.session != session);
                    self.offers.retain(|o| o.session != session);
                }
                Event::RemoteList { .. } => {}
                Event::Received { path, meta, from } => self.annotate(&path, &meta, &from),
                Event::OfferGone { session, xfer } => self
                    .offers
                    .retain(|o| o.session != session || o.xfer != xfer),
                Event::Offered {
                    session,
                    xfer,
                    name,
                    size,
                } => {
                    self.tell_host("A friend wants to send you a clip. Open Sharing to answer");
                    self.offers.push(Offer {
                        session,
                        xfer,
                        name,
                        size,
                    });
                }
                Event::Done {
                    name,
                    sending,
                    result,
                } => match result {
                    Ok(Some(path)) => {
                        if let Some(host) = &self.host {
                            host.ask(serde_json::json!({ "do": "rescan" }));
                        }
                        self.tell_host(&format!("Received {name}"));
                        self.note(true, format!("Saved {}", path.display()));
                    }
                    Ok(None) => self.note(true, format!("Sent {name}")),
                    Err(why) => {
                        let verb = if sending { "send" } else { "receive" };
                        self.note(false, format!("Couldn't {verb} {name}: {why}"));
                    }
                },
            }
        }
    }

    /// A message in SimpleClip, for when our page is not the one on screen.
    pub fn tell(&self, text: &str) {
        self.tell_host(text);
    }

    fn tell_host(&self, text: &str) {
        if let Some(host) = self.host.as_ref().filter(|h| !h.on_screen()) {
            host.toast(text, false);
        }
    }

    fn poll_inbox(&mut self, ctx: &egui::Context) {
        if Instant::now() < self.next_inbox {
            return;
        }
        self.next_inbox = Instant::now() + Duration::from_millis(500);
        for r in inbox::take() {
            if !r.clips.is_empty() && r.clips != self.settings.clips_dirs {
                self.settings.clips_dirs = r.clips;
                self.store();
            }
            let files: Vec<PathBuf> = r.picked.into_iter().filter(|p| p.is_file()).collect();
            if !files.is_empty() {
                self.send = Some(files);
                self.form = None;
                self.picker = None;
                self.vault.details = None;
                self.came_from_clips = self.is_page();
                // "Send to vault" after an edit: the sheet, set on the vault.
                if r.action == "vault" {
                    if let Some(files) = self.send.clone() {
                        self.open_send(ctx, files, Some("shared".into()));
                    }
                }
            }
            if r.action == "vault" {
                self.tab = Tab::Vault;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn dropped(&mut self, ctx: &egui::Context) {
        let files: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if files.is_empty() || self.settings.terms < data::TERMS || self.blocked_by_dialog() {
            return;
        }
        match self.tab {
            // With a friend there, a drop means send; otherwise share.
            Tab::Friends if self.conns.iter().any(|c| c.verified) => self.send = Some(files),
            Tab::Friends => self.add_shares(files),
            Tab::Vault => self.ask_upload(ctx, files),
            Tab::Setup => {}
        }
    }

    fn blocked_by_dialog(&self) -> bool {
        self.dialog.is_some()
            || self.watch.is_some()
            || self.send.is_some()
            || self.vault.details.is_some()
            || !self.requests.is_empty()
            || !self.offers.is_empty()
    }

    fn follow_theme(&mut self, ctx: &egui::Context) {
        if Instant::now() < self.next_theme {
            return;
        }
        self.next_theme = Instant::now() + THEME_CHECK;
        let now = look::app_choice();
        if now != self.theme {
            look::apply(ctx, &now);
            self.theme = now;
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let p = pal_ui(ui);
        ui.horizontal(|ui| {
            let logo = self.logo.get_or_insert_with(|| {
                let image = decode_png(LOGO)
                    .unwrap_or_else(|| egui::ColorImage::new([1, 1], egui::Color32::TRANSPARENT));
                ui.ctx()
                    .load_texture("logo", image, egui::TextureOptions::LINEAR)
            });
            ui.add(egui::Image::new(egui::load::SizedTexture::new(
                logo.id(),
                vec2(30.0, 30.0),
            )));
            ui.label(
                RichText::new("SimpleClip")
                    .font(FontId::new(17.0, theme::semibold()))
                    .color(p.text),
            );
        });
        ui.add_space(18.0);
        ui.spacing_mut().item_spacing.y = 4.0;
        let friends = (!self.conns.is_empty()).then(|| self.conns.len().to_string());
        for (tab, glyph, label, badge) in [
            (Tab::Vault, icon::FOLDER, "Vault", None),
            (Tab::Friends, icon::SHARE, "Friends", friends),
            (Tab::Setup, icon::SETTINGS, "Setup", None),
        ] {
            if widgets::nav_item(ui, glyph, label, self.tab == tab, badge.as_deref()).clicked() {
                self.tab = tab;
                self.picker = None;
            }
        }
        const FOOT: f32 = 100.0;
        ui.add_space((ui.available_height() - FOOT).max(8.0));
        self.status_block(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Clip sharing add-on")
                    .size(12.5)
                    .color(p.text_2),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                        .size(12.0)
                        .color(p.text_3),
                );
            });
        });
    }

    /// The same box that says "Recording" in SimpleClip, here for the port.
    fn status_block(&mut self, ui: &mut egui::Ui) {
        let p = pal_ui(ui);
        let (color, word, sub) = match self.node.port() {
            Some(port) => (p.orange, "Port open", format!("Listening on {port}")),
            None => (p.green, "Port closed", "Nobody can knock".to_string()),
        };
        egui::Frame::none()
            .fill(p.card)
            .rounding(egui::Rounding::same(theme::radius::TILE))
            .stroke(egui::Stroke::new(1.0_f32, p.line))
            .inner_margin(egui::Margin::symmetric(12.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.horizontal(|ui| {
                        widgets::dot(ui, color);
                        ui.label(RichText::new(word).font(FontId::new(13.5, theme::semibold())));
                    });
                    ui.label(RichText::new(sub).size(12.0).color(p.text_2));
                });
            });
    }

    pub fn is_page(&self) -> bool {
        self.host.is_some()
    }

    /// The top of the page inside SimpleClip: title, tabs and the sharing
    /// state on one line.
    fn page_header(&mut self, ui: &mut egui::Ui) {
        let p = pal_ui(ui);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Sharing")
                    .font(FontId::new(30.0, theme::semibold()))
                    .color(p.text),
            );
            ui.add_space(14.0);
            let mut tab = self.tab;
            let options = [
                (Tab::Vault, "Vault"),
                (Tab::Friends, "Friends"),
                (Tab::Setup, "Setup"),
            ];
            if widgets::segmented(ui, &mut tab, &options) {
                self.tab = tab;
                self.picker = None;
            }
            if self.node.port().is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::quiet_button(ui, None, "Turn off").clicked() {
                        let ctx = ui.ctx().clone();
                        self.stop_hosting(&ctx);
                    }
                    ui.label(
                        RichText::new("Friends can connect")
                            .size(13.0)
                            .color(p.text_2),
                    );
                    widgets::dot(ui, p.orange);
                });
            }
        });
        ui.add_space(14.0);
    }

    fn page_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.picker.is_some() {
            return picker::show(self, ui);
        }
        match self.tab {
            Tab::Vault => vaultui::show(self, ui, ctx),
            Tab::Friends => friends::show(self, ui, ctx),
            Tab::Setup => setup::show(self, ui, ctx),
        }
    }

    /// Transfers and the latest news, along the bottom.
    fn activity(&mut self, ctx: &egui::Context, free: bool) {
        let busy = !self.node.progress().is_empty() || self.vault.transferring();
        if !busy && self.notes.is_empty() {
            return;
        }
        let p = pal(ctx);
        egui::TopBottomPanel::bottom("activity")
            .frame(
                egui::Frame::none()
                    .fill(p.bg)
                    .inner_margin(egui::Margin::symmetric(28.0, 10.0)),
            )
            .show(ctx, |ui| {
                ui.add_enabled_ui(free, |ui| friends::transfers(self, ui));
                for (good, text) in self.notes.iter().rev().take(2) {
                    ui.horizontal(|ui| {
                        widgets::dot(ui, if *good { p.green } else { p.orange });
                        ui.add(
                            egui::Label::new(RichText::new(text).size(12.5).color(p.text_2))
                                .truncate(),
                        )
                        .on_hover_text(text);
                    });
                }
            });
    }

    /// What could not be read at the start, before anything else is asked.
    fn lost_files(&mut self, ui: &mut egui::Ui) {
        widgets::page_title(ui, "Something was damaged", None);
        for text in &self.lost {
            widgets::warning(ui, pal_ui(ui).orange, text);
            ui.add_space(8.0);
        }
        if widgets::primary_button(ui, None, "Continue").clicked() {
            self.lost.clear();
        }
    }

    fn screen(&mut self, ctx: &egui::Context) {
        let p = pal(ctx);
        let page = egui::Frame::none()
            .fill(p.bg)
            .inner_margin(egui::Margin::symmetric(28.0, 18.0));
        if !self.lost.is_empty() {
            egui::CentralPanel::default()
                .frame(page)
                .show(ctx, |ui| self.lost_files(ui));
            return;
        }
        if self.settings.terms < data::TERMS {
            egui::CentralPanel::default()
                .frame(page)
                .show(ctx, |ui| setup::first_run(self, ui, ctx));
            return;
        }
        let free = !self.blocked_by_dialog();
        if self.is_page() {
            picker::footer(self, ctx, free);
            self.activity(ctx, free);
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(p.bg))
                .show(ctx, |ui| {
                    ui.add_enabled_ui(free, |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                // The same column SimpleClip uses for its own pages.
                                let avail = ui.available_width();
                                // Wider than SimpleClip's column: a library wants room.
                                let content = avail.min(1100.0) - 56.0;
                                let side = ((avail - content) / 2.0).max(28.0);
                                ui.horizontal_top(|ui| {
                                    ui.add_space(side);
                                    ui.vertical(|ui| {
                                        ui.set_width(content.max(320.0));
                                        ui.add_space(26.0);
                                        self.page_header(ui);
                                        self.page_body(ui, ctx);
                                        ui.add_space(32.0);
                                    });
                                });
                            });
                    });
                });
            modal::show(self, ctx);
            return;
        }
        egui::SidePanel::left("sidebar")
            .exact_width(215.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(p.sidebar)
                    .inner_margin(egui::Margin::symmetric(13.0, 18.0)),
            )
            .show(ctx, |ui| {
                ui.add_enabled_ui(free, |ui| self.sidebar(ui));
            });
        picker::footer(self, ctx, free);
        self.activity(ctx, free);
        egui::CentralPanel::default().frame(page).show(ctx, |ui| {
            ui.add_enabled_ui(free, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.page_body(ui, ctx));
            });
        });
        modal::show(self, ctx);
    }
}

const LOGO: &[u8] = include_bytes!("../../../../assets/icon-64.png");

fn decode_png(bytes: &[u8]) -> Option<egui::ColorImage> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    pixels.truncate(info.buffer_size());
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [info.width as usize, info.height as usize],
        &pixels,
    ))
}

/// The title of a screen. Inside SimpleClip the page header already has one.
pub fn heading(app: &App, ui: &mut egui::Ui, title: &str, subtitle: &str) {
    if !app.is_page() {
        widgets::page_title(ui, title, Some(subtitle));
    }
}

pub fn file_label(path: &std::path::Path) -> String {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("clip");
    safe::clean_text(name, 120)
}

impl eframe::App for App {
    /// A window inside another program is never told that it is in use, so
    /// text boxes would not draw their typing cursor. Having the keyboard is
    /// what counts.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(typing) = self.host.as_ref().and_then(|h| h.has_keyboard()) {
            input.focused = typing;
        }
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.shots.is_none() {
            self.poll_events(ctx);
            self.poll_hosting(ctx);
            self.poll_inbox(ctx);
            vaultui::poll(self, ctx);
            self.dropped(ctx);
        }
        if self.shots.is_none() {
            self.follow_theme(ctx);
            self.thumbs.client = self.vault.client();
            self.thumbs.poll();
        }
        if let Some(mut host) = self.host.take() {
            host.step(ctx);
            let badge = if !self.requests.is_empty() || !self.offers.is_empty() {
                "!"
            } else if self.node.port().is_some() {
                "Open"
            } else {
                ""
            };
            host.report(badge);
            self.host = Some(host);
        }
        // Sound must not carry on from a page that is out of sight, or behind
        // a question.
        let hidden = self.host.as_ref().is_some_and(|h| !h.on_screen());
        if hidden || !self.requests.is_empty() || !self.offers.is_empty() {
            if let Some(w) = &mut self.watch {
                w.pause();
            }
        }
        self.alerts.find_windows(self.host.as_ref());
        self.alerts
            .drawn
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.announce();
        // A frame that is due but that Windows won't draw keeps this thread
        // spinning, so none is due soon. `alert::keep_going` calls instead.
        if self.shots.is_none() && self.alerts.unseen() {
            ctx.request_repaint_after(Duration::from_secs(3600));
            return;
        }
        self.screen(ctx);
        if let Some(mut shots) = self.shots.take() {
            shots.step(self, ctx);
            self.shots = Some(shots);
        }
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.watch = None;
        self.vault.stop_all();
        self.again.announcer.leave();
        // Ends the tunnel's program with us.
        self.hosting.cloud = hosting::Cloud::Off;
        self.node.close();
        self.node.disconnect_all();
        if self.settings.mapped_port.is_some() {
            self.unmap_and_wait();
            let _ = data::save(&self.settings);
        }
        if self.wipe_on_exit {
            self._lock = None;
            let _ = data::wipe();
        }
    }
}

/// `parent` is SimpleClip's window when we are shown as a page inside it.
pub fn run(parent: Option<isize>) -> Result<(), String> {
    let shots = shots::Shots::from_env();
    let lock = if shots.is_some() {
        None
    } else {
        match inbox::claim_window() {
            Some(lock) => Some(lock),
            None => return Ok(()),
        }
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1080.0, 760.0])
        .with_min_inner_size([820.0, 560.0])
        .with_title(hosted::TITLE);
    if parent.is_some() {
        // Starts off screen and without a frame, until SimpleClip places it.
        viewport = viewport
            .with_decorations(false)
            .with_taskbar(false)
            .with_min_inner_size([1.0, 1.0])
            .with_position([hosted::AWAY as f32, hosted::AWAY as f32]);
    }
    if let Some(i) = decode_png(LOGO) {
        viewport = viewport.with_icon(egui::IconData {
            width: i.size[0] as u32,
            height: i.size[1] as u32,
            rgba: i
                .pixels
                .iter()
                .flat_map(|p| p.to_srgba_unmultiplied())
                .collect(),
        });
    }
    let options = eframe::NativeOptions {
        viewport,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "SimpleClip - Clip sharing",
        options,
        Box::new(move |cc| {
            let host = parent.map(hosted::Host::new);
            Ok(Box::new(App::new(&cc.egui_ctx, lock, shots, host)?))
        }),
    )
    .map_err(|e| e.to_string())
}
