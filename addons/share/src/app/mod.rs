//! The Clip sharing window.

mod friends;
mod help;
mod hosted;
pub mod inbox;
mod modal;
mod safety;
mod shots;
mod vaultui;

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

const IDLE_CLOSE: Duration = Duration::from_secs(2 * 3600);
const RENEW_EVERY: Duration = Duration::from_secs((net::LEASE_SECS / 2) as u64);
const SHIELD: &str = "\u{EA18}";
const HELP: &str = "\u{E897}";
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
    Friends,
    Vault,
    Help,
    Safety,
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

#[derive(Default)]
pub enum Router {
    #[default]
    Off,
    Asking(Slot<Result<net::RouterPort, String>>),
    Open(net::RouterPort, Instant),
    Failed(String),
}

pub struct App {
    pub settings: Settings,
    pub node: Node,
    events: Receiver<Event>,
    pub tab: Tab,
    pub agree: Vec<bool>,
    pub conns: Vec<Conn>,
    pub requests: Vec<(Peer, Instant)>,
    pub offers: Vec<Offer>,
    pub shown: modal::Shown,
    pub dialog: Option<modal::Dialog>,
    pub router: Router,
    /// A router answer that will arrive after the port was already closed.
    late: Option<Slot<Result<net::RouterPort, String>>>,
    /// Closing the router rule in the background; true when it worked.
    unmapping: Option<Slot<bool>>,
    pub wipe_on_exit: bool,
    pub want_router: bool,
    pub addresses: Vec<(String, std::net::Ipv4Addr)>,
    pub manual: String,
    pub target: String,
    pub connecting: Option<String>,
    pub share_paths: Vec<PathBuf>,
    /// A clip handed over by a button in SimpleClip.
    pub ready: Option<PathBuf>,
    pub notes: Vec<(bool, String)>,
    pub vault: vaultui::VaultState,
    pub help: help::HelpState,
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
        let settings = data::load();
        let keys = match &shots {
            Some(_) => wire::generate_keys(),
            None => data::identity()?,
        };
        let waker = ctx.clone();
        let (node, events) = Node::new(keys, settings.policy(), move || waker.request_repaint());
        let mut app = Self {
            agree: vec![false; crate::notice::AGREE.len()],
            settings,
            node,
            events,
            tab: Tab::Friends,
            conns: Vec::new(),
            requests: Vec::new(),
            offers: Vec::new(),
            shown: Default::default(),
            dialog: None,
            router: Router::Off,
            late: None,
            unmapping: None,
            wipe_on_exit: false,
            want_router: false,
            addresses: net::local_addresses(),
            manual: String::new(),
            target: String::new(),
            connecting: None,
            share_paths: Vec::new(),
            ready: None,
            notes: Vec::new(),
            vault: Default::default(),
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
        if let Err(e) = data::save(&self.settings) {
            self.note(false, e);
        }
    }

    pub fn open_port(&mut self, ctx: &egui::Context, with_router: bool) {
        self.addresses = net::local_addresses();
        let port = match self
            .node
            .open(std::net::Ipv4Addr::UNSPECIFIED, self.settings.port())
        {
            Ok(p) => p,
            Err(e) => return self.note(false, e),
        };
        self.idle_since = Instant::now();
        if with_router {
            // Written down first, so it gets cleaned up whatever happens next.
            self.settings.mapped_port = Some(port);
            self.store();
            self.router = Router::Asking(background(ctx, move || net::open_router(port)));
        }
    }

    pub fn close_port(&mut self, ctx: &egui::Context) {
        self.node.close();
        self.requests.clear();
        match std::mem::take(&mut self.router) {
            Router::Asking(slot) => self.late = Some(slot),
            _ => self.unmap(ctx),
        }
    }

    /// Removes our router rule. It stays written down until that works, so
    /// quitting, the next start or an uninstall can try again.
    fn unmap(&mut self, ctx: &egui::Context) {
        if let Some(port) = self.settings.mapped_port {
            self.unmapping = Some(background(ctx, move || net::close_router(port).is_ok()));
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

    pub fn pick_clips(&self) -> Vec<PathBuf> {
        let mut d = rfd::FileDialog::new().add_filter("Clips and screenshots", safe::MEDIA);
        if let Some(dir) = self.settings.clips_dirs.first() {
            d = d.set_directory(dir);
        }
        d.pick_files().unwrap_or_default()
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(e) = self.events.try_recv() {
            match e {
                Event::Request { peer } => {
                    self.tell_host(&format!(
                        "{} wants to connect. Open Sharing to answer",
                        peer.name
                    ));
                    self.requests.push((peer, Instant::now()));
                    attention(ctx);
                }
                Event::RequestGone { session } => {
                    self.requests.retain(|(p, _)| p.session != session)
                }
                Event::Waiting { safety, .. } => {
                    self.connecting = Some(format!(
                        "Waiting for them to let you in. Your safety code: {safety}"
                    ))
                }
                Event::Connected { peer, verified, .. } => {
                    self.connecting = None;
                    self.note(true, format!("Connected to {}", peer.name));
                    self.conns.push(Conn { peer, verified });
                }
                Event::ConnectFailed(why) => {
                    self.connecting = None;
                    self.note(false, why);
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
                    attention(ctx);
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
    fn tell_host(&self, text: &str) {
        if let Some(host) = self.host.as_ref().filter(|h| !h.on_screen()) {
            host.toast(text, false);
        }
    }

    fn poll_router(&mut self, ctx: &egui::Context) {
        if let Some(answer) = take(&mut self.late) {
            if answer.is_ok() {
                self.unmap(ctx);
            }
        }
        if let Some(removed) = take(&mut self.unmapping) {
            if removed && self.node.port().is_none() {
                self.settings.mapped_port = None;
                self.store();
            }
        }
        let port = self.node.port();
        match &mut self.router {
            Router::Asking(slot) => {
                let got = slot.lock().ok().and_then(|mut g| g.take());
                match got {
                    Some(Ok(r)) => self.router = Router::Open(r, Instant::now()),
                    Some(Err(e)) => self.router = Router::Failed(e),
                    None => {}
                }
            }
            Router::Open(r, since) if !r.permanent && since.elapsed() >= RENEW_EVERY => {
                if let Some(port) = port {
                    self.router = Router::Asking(background(ctx, move || net::open_router(port)));
                }
            }
            _ => {}
        }
        if port.is_some() {
            if !self.conns.is_empty() || !self.requests.is_empty() {
                self.idle_since = Instant::now();
            } else if self.idle_since.elapsed() >= IDLE_CLOSE {
                self.close_port(ctx);
                self.note(
                    false,
                    "The port was closed after 2 hours with nobody connected",
                );
            }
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
            if let Some(clip) = r.clip {
                self.ready = Some(clip);
            }
            match r.action.as_str() {
                "vault" => self.tab = Tab::Vault,
                "friend" => self.tab = Tab::Friends,
                _ => {}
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
            Tab::Friends => self.add_shares(files),
            Tab::Vault => self.ask_upload(files),
            Tab::Help | Tab::Safety => {}
        }
    }

    fn blocked_by_dialog(&self) -> bool {
        self.dialog.is_some() || !self.requests.is_empty() || !self.offers.is_empty()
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
            (Tab::Friends, icon::SHARE, "Friends", friends),
            (Tab::Vault, icon::FOLDER, "Vault", None),
            (Tab::Help, HELP, "Setup & help", None),
            (Tab::Safety, SHIELD, "Safety", None),
        ] {
            if widgets::nav_item(ui, glyph, label, self.tab == tab, badge.as_deref()).clicked() {
                self.tab = tab;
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

    /// The top of the page inside SimpleClip: a title, tabs and the port state.
    fn page_header(&mut self, ui: &mut egui::Ui) {
        let p = pal_ui(ui);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Sharing")
                    .font(FontId::new(30.0, theme::semibold()))
                    .color(p.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.node.port().is_some()
                    && widgets::quiet_button(ui, None, "Close port").clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.close_port(&ctx);
                }
                let (color, word) = match self.node.port() {
                    Some(port) => (p.orange, format!("Port {port} is open")),
                    None => (p.green, "Port closed".to_string()),
                };
                ui.label(RichText::new(word).size(13.0).color(p.text_2));
                widgets::dot(ui, color);
            });
        });
        ui.label(RichText::new("Send clips to friends, or keep them in a vault.").color(p.text_2));
        ui.add_space(8.0);
        let mut tab = self.tab;
        let options = [
            (Tab::Friends, "Friends"),
            (Tab::Vault, "Vault"),
            (Tab::Help, "Setup & help"),
            (Tab::Safety, "Safety"),
        ];
        if widgets::segmented(ui, &mut tab, &options) {
            self.tab = tab;
        }
        ui.add_space(14.0);
    }

    fn page_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        match self.tab {
            Tab::Friends => friends::show(self, ui, ctx),
            Tab::Vault => vaultui::show(self, ui, ctx),
            Tab::Help => help::show(self, ui, ctx),
            Tab::Safety => safety::show(self, ui),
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

    fn screen(&mut self, ctx: &egui::Context) {
        let p = pal(ctx);
        let page = egui::Frame::none()
            .fill(p.bg)
            .inner_margin(egui::Margin::symmetric(28.0, 18.0));
        if self.settings.terms < data::TERMS {
            egui::CentralPanel::default()
                .frame(page)
                .show(ctx, |ui| safety::first_run(self, ui, ctx));
            return;
        }
        let free = !self.blocked_by_dialog();
        if self.is_page() {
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
                                let content = avail.min(980.0) - 56.0;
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

fn attention(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
        egui::UserAttentionType::Critical,
    ));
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
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.shots.is_none() {
            self.poll_events(ctx);
            self.poll_router(ctx);
            self.poll_inbox(ctx);
            vaultui::poll(self, ctx);
            self.dropped(ctx);
        }
        if self.shots.is_none() {
            self.follow_theme(ctx);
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
        self.screen(ctx);
        if let Some(mut shots) = self.shots.take() {
            shots.step(self, ctx);
            self.shots = Some(shots);
        }
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.vault.stop_all();
        self.node.close();
        self.node.disconnect_all();
        if let Some(port) = self.settings.mapped_port.take() {
            if net::close_router(port).is_err() {
                // Keep the note so the next start or an uninstall retries.
                self.settings.mapped_port = Some(port);
            }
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
