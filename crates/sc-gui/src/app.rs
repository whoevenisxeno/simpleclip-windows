use crate::daemon::Link;
use crate::theme::{self, icon};
use crate::{config_io, daemon, screens, widgets};
use egui::{vec2, Align2, Color32, FontId, RichText};
use sc_core::config::Config;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(PartialEq, Clone)]
pub enum Screen {
    Wizard,
    Dashboard,
    Gallery,
    Edit(PathBuf),
    Settings,
    /// An add-on's own page, by add-on id.
    Addon(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum ToastKind {
    Ok,
    Warn,
    Error,
}

pub struct Toast {
    text: String,
    kind: ToastKind,
    born: Instant,
}

#[derive(Default)]
pub struct AutoSave {
    dirty_since: Option<Instant>,
    pub saved_at: Option<Instant>,
    pub error: Option<String>,
    attempted: Option<Config>,
}

pub struct ScApp {
    pub cfg: Config,
    saved_cfg: Config,
    pub autosave: AutoSave,
    pub link: Link,
    pub link_rx: crossbeam_channel::Receiver<Link>,
    pub screen: Screen,
    pub wizard: screens::wizard::WizardState,
    pub toast: Option<Toast>,
    /// Whether the window has been made to fit the screen.
    fitted: bool,
    pub devices: Devices,
    pub gallery: screens::gallery::Cache,
    pub editor: screens::editor::EditorState,
    pub settings: screens::settings::SettingsState,
    shown_opened: Option<PathBuf>,
    pub thumbs: crate::thumbs::Thumbs,
    pub library: crate::library::Library,
    pub sheet: screens::sheet::SheetState,
    pub star: crate::star::StarPrompt,
    applied_look: (String, Option<String>),
    icon_stale: bool,
    pub presets: Vec<crate::presets::Preset>,
    pub share: Option<crate::screens::share::ShareState>,
    pub updater: crate::update::Updater,
    pub start: screens::dashboard::Start,
    pub asked: Option<screens::dashboard::Asked>,
    pub cleaning: Option<crossbeam_channel::Receiver<crate::dupes::Outcome>>,
    shot: Option<Shot>,
    tags_read: Option<Instant>,
    pages: crate::page::Pages,
    asks_read: Option<Instant>,
    watch: crate::hostapi::Watch,
    config: config_io::File,
    config_read: Option<Instant>,
    /// Where to return to when an add-on's page is done.
    pub back_to: Option<Screen>,
}

#[derive(Default)]
pub struct Devices {
    pub monitors: Vec<sc_core::capture::MonitorInfo>,
    pub audio: Vec<sc_core::audio::AudioDevice>,
    pub loaded: bool,
    previews: std::collections::HashMap<String, egui::TextureHandle>,
    previewed_at: Option<Instant>,
}

impl Devices {
    pub fn refresh(&mut self) {
        use sc_core::ipc::{Request, Response};
        if let Ok(Response::Monitors { monitors: m }) = daemon::request(Request::ListMonitors) {
            self.monitors = m;
        }
        if let Ok(Response::AudioDevices { devices: a }) =
            daemon::request(Request::ListAudioDevices)
        {
            self.audio = a;
        }
        self.previewed_at = None;
        self.loaded = true;
    }

    pub fn refresh_previews(&mut self, ctx: &egui::Context) {
        let stale = self
            .previewed_at
            .is_none_or(|t| t.elapsed() > Duration::from_secs(4));
        if !stale {
            return;
        }
        self.previewed_at = Some(Instant::now());
        // Screenshot mode leaves the pickers blank: its pictures get published.
        if std::env::var_os("SC_GUI_SHOTS").is_some() {
            return;
        }
        let positions_known =
            self.monitors.len() < 2 || self.monitors.iter().any(|m| m.x != 0 || m.y != 0);
        if !positions_known {
            return;
        }
        for m in &self.monitors {
            let Some(img) =
                crate::screenshot::capture_region(m.x, m.y, m.width as i32, m.height as i32, 480)
            else {
                continue;
            };
            match self.previews.get_mut(&m.id) {
                Some(tex) => tex.set(img, egui::TextureOptions::LINEAR),
                None => {
                    let tex = ctx.load_texture(
                        format!("monitor-{}", m.id),
                        img,
                        egui::TextureOptions::LINEAR,
                    );
                    self.previews.insert(m.id.clone(), tex);
                }
            }
        }
    }

    pub fn preview(&self, id: &str) -> Option<&egui::TextureHandle> {
        self.previews.get(id)
    }

    pub fn ensure(&mut self, link: &Link) {
        if !self.loaded && matches!(link, Link::Connected(_)) {
            self.refresh();
        }
    }
}

impl ScApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        let (tx, rx) = crossbeam_channel::unbounded();
        std::thread::spawn(daemon::ensure_running);
        daemon::spawn_status_poller(cc.egui_ctx.clone(), tx);
        let shot = Shot::from_env();
        if let Some(s) = &shot {
            std::env::set_var("SC_LIBRARY", s.dir.join("library.json"));
        }
        let mut cfg = config_io::load();
        if let Some(s) = &shot {
            cfg.save.directory = Some(s.dir.join("clips"));
            cfg.capture.monitor_id.clear();
            cfg.audio.desktop_device.clear();
            cfg.audio.mic_device = None;
            cfg.hotkeys = Default::default();
            cfg.events.enabled = true;
            cfg.hotkeys.extra = vec![
                sc_core::config::ExtraHotkey {
                    keys: "CTRL+F1".into(),
                    action: sc_core::config::HotkeyAction::SaveLast,
                    secs: 15,
                },
                sc_core::config::ExtraHotkey {
                    keys: "CTRL+F2".into(),
                    action: sc_core::config::HotkeyAction::TogglePause,
                    secs: 30,
                },
                sc_core::config::ExtraHotkey {
                    keys: String::new(),
                    action: sc_core::config::HotkeyAction::SaveLast,
                    secs: 120,
                },
            ];
            cfg.audio.mic_enabled = true;
            cfg.general.setup_complete = true;
            cfg.general.theme = "system".into();
            cfg.general.accent = None;
            cfg.general.discord_presence = true;
            cfg.buffer.replay_duration_secs = 60;
            if let Ok(t) = std::env::var("SC_GUI_THEME") {
                cfg.general.theme = t;
            }
        }
        crate::themes::set_theme(
            &cc.egui_ctx,
            &cfg.general.theme,
            cfg.general.accent.as_deref(),
        );
        let mut updated_from = None;
        if shot.is_none() {
            std::thread::spawn(crate::update::clean_old_downloads);
        }
        if shot.is_none() && cfg.general.last_version.as_deref() != Some(env!("CARGO_PKG_VERSION"))
        {
            updated_from = cfg
                .general
                .last_version
                .clone()
                .or_else(|| cfg.general.setup_complete.then(String::new));
            cfg.general.last_version = Some(env!("CARGO_PKG_VERSION").to_string());
            let _ = config_io::save(&cfg);
        }
        let screen = if cfg.general.setup_complete {
            Screen::Dashboard
        } else {
            Screen::Wizard
        };
        let mut app = Self::assemble(&cc.egui_ctx, cfg, rx, shot);
        app.screen = screen;
        app.start = screens::dashboard::Start::Since(Instant::now());
        if app.shot.is_some() {
            app.settings.addon.demo(true);
        }
        let failed = app.shot.is_none().then(crate::update::take_failed);
        if let Some(version) = failed.flatten() {
            app.updater.after_failure();
            app.toast(
                format!(
                    "SimpleClip {version} couldn’t be installed, so you still have {}. Try again, or get it from the release page.",
                    env!("CARGO_PKG_VERSION")
                ),
                ToastKind::Error,
            );
        } else if updated_from.is_some() {
            app.toast(
                format!("SimpleClip updated to {}", env!("CARGO_PKG_VERSION")),
                ToastKind::Ok,
            );
        }
        app
    }

    fn assemble(
        ctx: &egui::Context,
        cfg: Config,
        link_rx: crossbeam_channel::Receiver<Link>,
        shot: Option<Shot>,
    ) -> Self {
        let mut library = crate::library::Library::load();
        let (presets, presets_problem) = crate::presets::load();
        let problem = library.problem.take().or(presets_problem);
        let mut app = Self {
            applied_look: (cfg.general.theme.clone(), cfg.general.accent.clone()),
            saved_cfg: cfg.clone(),
            cfg,
            autosave: AutoSave::default(),
            link: Link::Disconnected,
            link_rx,
            screen: Screen::Dashboard,
            wizard: Default::default(),
            toast: None,
            fitted: false,
            devices: Devices::default(),
            gallery: Default::default(),
            editor: Default::default(),
            settings: Default::default(),
            shown_opened: None,
            thumbs: crate::thumbs::Thumbs::new(ctx.clone()),
            library,
            sheet: Default::default(),
            star: Default::default(),
            icon_stale: true,
            presets,
            share: None,
            updater: Default::default(),
            start: Default::default(),
            asked: None,
            cleaning: None,
            shot,
            tags_read: None,
            pages: Default::default(),
            asks_read: None,
            watch: Default::default(),
            config: config_io::File::new(config_io::path()),
            config_read: None,
            back_to: None,
        };
        if let Some(text) = problem {
            app.toast(text, ToastKind::Error);
        }
        if let Some(text) = sc_core::config::Config::take_notice(&config_io::path()) {
            app.toast(text, ToastKind::Warn);
        }
        app
    }

    pub fn toast(&mut self, text: impl Into<String>, kind: ToastKind) {
        self.toast = Some(Toast {
            text: text.into(),
            kind,
            born: Instant::now(),
        });
    }

    pub fn goto(&mut self, screen: Screen) {
        if let Screen::Edit(path) = &screen {
            self.gallery.opened = Some(path.clone());
        }
        self.flush_config();
        if let Some(e) = self.settings.addon.flush_now() {
            self.toast(e, ToastKind::Error);
        }
        if screen != Screen::Settings {
            self.settings.query.clear();
            self.settings.dupes = None;
        }
        if !matches!(screen, Screen::Edit(_)) {
            self.editor.stop_player();
        }
        self.screen = screen;
    }

    /// Whether closing the window now would cut something short.
    fn at_work(&self) -> bool {
        self.editor.saving()
            || self.share.as_ref().is_some_and(|s| s.working())
            || self.gallery.moving()
            || self.cleaning.is_some()
    }

    pub fn taking_shots(&self) -> bool {
        self.shot.is_some()
    }

    pub fn settings_dirty(&self) -> bool {
        self.cfg != self.saved_cfg
    }

    pub fn flush_config(&mut self) {
        if self.cfg != self.saved_cfg {
            self.save_now();
        }
    }

    fn save_now(&mut self) {
        // Screenshot mode runs on made-up settings.
        if self.taking_shots() {
            return;
        }
        match self.config.save(&self.cfg) {
            Ok(()) => {
                self.saved_cfg = self.cfg.clone();
                self.autosave.saved_at = Some(Instant::now());
                self.autosave.error = None;
            }
            Err(e) => self.autosave.error = Some(e),
        }
        self.autosave.dirty_since = None;
        self.autosave.attempted = Some(self.cfg.clone());
    }

    /// Takes over what the tray icon changed, unless something here is about
    /// to be saved.
    fn follow_config(&mut self) {
        let busy = self.screen == Screen::Wizard || self.cfg != self.saved_cfg;
        let soon = self.config_read.is_some_and(|t| t.elapsed() < CONFIG_EVERY);
        if busy || soon || self.shot.is_some() {
            return;
        }
        self.config_read = Some(Instant::now());
        if let Some(cfg) = self.config.changed() {
            self.saved_cfg = cfg.clone();
            self.cfg = cfg;
        }
    }

    fn autosave(&mut self, ctx: &egui::Context) {
        if self.screen == Screen::Wizard || self.cfg == self.saved_cfg {
            self.autosave.dirty_since = None;
            return;
        }
        if self.autosave.attempted.as_ref() == Some(&self.cfg) {
            return;
        }
        let since = *self.autosave.dirty_since.get_or_insert_with(Instant::now);
        if since.elapsed() > Duration::from_millis(600) {
            self.save_now();
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

impl eframe::App for ScApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.draw(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.pages.close();
        let _ = self.library.save();
        self.follow_config();
        self.flush_config();
        let _ = self.settings.addon.flush_now();
    }
}

impl ScApp {
    fn draw(&mut self, ctx: &egui::Context) {
        if self.screen != Screen::Settings {
            widgets::set_search_query(ctx, "");
        }
        let look = (
            self.cfg.general.theme.clone(),
            self.cfg.general.accent.clone(),
        );
        if look != self.applied_look {
            crate::themes::set_theme(ctx, &look.0, look.1.as_deref());
            self.applied_look = look;
            self.icon_stale = true;
        }
        if self.icon_stale {
            self.icon_stale = false;
            let colors = crate::window_colors(&self.cfg.general);
            ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(std::sync::Arc::new(
                crate::window_icon(colors),
            ))));
            crate::taskbar::set_icon(colors);
        }
        while let Ok(link) = self.link_rx.try_recv() {
            if matches!(self.link, Link::Disconnected) && matches!(link, Link::Connected(_)) {
                self.thumbs.retry_failed();
                self.start = Default::default();
            }
            self.link = link;
        }
        self.thumbs.poll();
        self.thumbs.asleep = ctx.input(|i| i.viewport().minimized) == Some(true);
        if self.thumbs.asleep {
            self.thumbs.trim_to(0);
        }
        let dirs = screens::gallery::library_dirs(self);
        self.gallery.tick(ctx, dirs, self.shot.is_some());
        screens::gallery::poll_moves(self, ctx);
        crate::dupes::poll(self);
        screens::dashboard::take_answer(self);
        self.follow_config();
        self.autosave(ctx);
        if !self.fitted {
            self.fitted = fit_screen(ctx);
        }

        self.addon_pages_tick(ctx);

        if self.screen == Screen::Wizard {
            egui::CentralPanel::default().show(ctx, |ui| screens::wizard::view(self, ui));
        } else {
            let p = theme::pal(ctx);
            egui::SidePanel::left("nav")
                .exact_width(196.0)
                .resizable(false)
                .frame(
                    egui::Frame::none()
                        .fill(p.sidebar)
                        .inner_margin(egui::Margin::symmetric(12.0, 18.0))
                        .stroke(egui::Stroke::new(1.0_f32, p.line)),
                )
                .show(ctx, |ui| self.sidebar(ui));
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(p.bg))
                .show(ctx, |ui| {
                    if let Screen::Addon(id) = self.screen.clone() {
                        self.addon_page(ui, &id);
                        return;
                    }
                    if self.screen == Screen::Settings {
                        let avail = ui.available_width();
                        let content = avail.min(1040.0) - 56.0;
                        let side = ((avail - content) / 2.0).max(28.0);
                        ui.horizontal_top(|ui| {
                            ui.add_space(side);
                            ui.vertical(|ui| {
                                ui.set_width(content.max(320.0));
                                ui.add_space(20.0);
                                screens::settings::view(self, ui);
                            });
                        });
                        return;
                    }
                    let page = match &self.screen {
                        Screen::Edit(path) => egui::Id::new(path),
                        Screen::Gallery => egui::Id::new("clips"),
                        _ => egui::Id::new("home"),
                    };
                    egui::ScrollArea::vertical()
                        .id_salt((page, self.shot.as_ref().map(|s| s.step)))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let avail = ui.available_width();
                            let content = avail.min(980.0) - 56.0;
                            let side = ((avail - content) / 2.0).max(28.0);
                            ui.horizontal_top(|ui| {
                                ui.add_space(side);
                                ui.vertical(|ui| {
                                    ui.set_width(content.max(320.0));
                                    ui.add_space(20.0);
                                    match self.screen.clone() {
                                        Screen::Dashboard => screens::dashboard::view(self, ui),
                                        Screen::Gallery => screens::gallery::view(self, ui),
                                        Screen::Edit(path) => {
                                            screens::editor::view(self, ui, &path)
                                        }
                                        Screen::Settings | Screen::Wizard | Screen::Addon(_) => {}
                                    }
                                    ui.add_space(32.0);
                                });
                            });
                        });
                });
        }
        self.updater.show(
            ctx,
            self.cfg.general.update_check && self.shot.is_none(),
            self.screen == Screen::Wizard,
            self.at_work(),
        );
        if let Some((text, ok)) = self.updater.take_notice() {
            self.toast(text, if ok { ToastKind::Ok } else { ToastKind::Warn });
        }
        screens::sheet::show(self, ctx);
        screens::gallery::ask_no_bin(self, ctx);
        // A button pressed on any screen gets its answer.
        screens::dashboard::addon_replies(self);
        screens::share::show(self, ctx);
        screens::editor::ask_before_closing(self, ctx);
        let update_open = self.updater.open;
        let star_busy = self.screen == Screen::Wizard || update_open;
        if self.shot.is_none() || self.star.is_showing() {
            crate::star::show(self, ctx, star_busy);
        }
        self.take_clip_tags();
        self.library.flush_if_due();
        if let Some(text) = self.library.problem.take() {
            self.toast(text, ToastKind::Error);
        }
        if let Some(left) = self.library.due_in() {
            ctx.request_repaint_after(left + Duration::from_millis(10));
        }
        // Everything else asks for its own frames. This is for what only time
        // changes, and for what Settings shows of other programs.
        let live = self.screen == Screen::Settings && !self.thumbs.asleep;
        ctx.request_repaint_after(match (live, ctx.input(|i| i.focused)) {
            (true, true) => SETTINGS_EVERY,
            (true, false) => ASIDE_EVERY,
            _ => IDLE_EVERY,
        });
        if self.gallery.opened != self.shown_opened {
            self.shown_opened = self.gallery.opened.clone();
            ctx.request_repaint();
        }
        self.show_toast(ctx);
        self.drive_shot(ctx);
        widgets::focus_ring(ctx);
    }
}

impl ScApp {
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal_ui(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            ui.add_space(3.0);
            widgets::mark(ui, 40.0);
            ui.label(
                RichText::new("SimpleClip")
                    .font(FontId::new(16.0, theme::semibold()))
                    .color(p.text),
            );
        });
        ui.add_space(18.0);

        ui.spacing_mut().item_spacing.y = 4.0;
        let items = [
            (Screen::Dashboard, icon::HOME, "Home"),
            (Screen::Gallery, icon::CLIPS, "Clips"),
            (Screen::Settings, icon::SETTINGS, "Settings"),
        ];
        let clip_count = screens::gallery::summary(self).originals;
        for (screen, glyph, label) in items {
            let selected = self.screen == screen
                || matches!((&self.screen, &screen), (Screen::Edit(_), Screen::Gallery));
            let badge =
                (screen == Screen::Gallery && clip_count > 0).then(|| clip_count.to_string());
            let after_clips = screen == Screen::Gallery;
            if widgets::nav_item(ui, glyph, label, selected, badge.as_deref()).clicked() {
                self.goto(screen);
            }
            if after_clips {
                self.addon_nav(ui);
            }
        }

        const FOOT: f32 = 116.0;
        ui.add_space((ui.available_height() - FOOT).max(8.0));
        self.status_block(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Label::new(RichText::new("Setup guide").size(12.5).color(p.text_2))
                        .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.wizard = Default::default();
                self.goto(Screen::Wizard);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .size(12.0)
                        .color(p.text_3),
                );
                let busy = self.updater.checking();
                let tip = if busy {
                    "Checking for updates\u{2026}"
                } else {
                    "Check for updates"
                };
                if widgets::mini_icon_button(ui, icon::REFRESH, "Check", tip, busy).clicked() {
                    self.updater.check_now(ui.ctx());
                }
            });
        });
    }

    /// Add-ons with a page of their own go right under Clips. With none
    /// installed, nothing is drawn here.
    fn addon_nav(&mut self, ui: &mut egui::Ui) {
        if self.shot.is_none() {
            self.settings.addon.refresh();
        }
        for page in self.settings.addon.pages() {
            let selected = matches!(&self.screen, Screen::Addon(id) if id == &page.addon);
            let badge = self.settings.addon.badge(&page.addon);
            let glyph = crate::addon::glyph(&page.button.icon);
            let label = &page.button.label;
            if widgets::nav_item(ui, glyph, label, selected, badge.as_deref()).clicked() {
                self.pages.retry();
                self.goto(Screen::Addon(page.addon.clone()));
            }
        }
    }

    fn addon_context(&mut self, ctx: &egui::Context) -> crate::addon::Context {
        let p = theme::pal(ctx);
        let hex = |c: Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
        let theme = serde_json::json!({
            "dark": p.dark, "bg": hex(p.bg), "sidebar": hex(p.sidebar), "card": hex(p.card),
            "card_hi": hex(p.card_hi), "line": hex(p.line), "text": hex(p.text),
            "text_2": hex(p.text_2), "text_3": hex(p.text_3), "accent": hex(p.accent),
            "green": hex(p.green), "red": hex(p.red), "orange": hex(p.orange),
        })
        .to_string();
        self.settings.addon.set_theme_text(theme.clone());
        crate::addon::Context {
            clips: screens::gallery::library_dirs(self),
            theme,
        }
    }

    /// Whether something of ours has to be drawn over the page. The page is a
    /// window of its own and would cover it.
    fn covers_page(&self) -> bool {
        self.sheet.open.is_some()
            || self.sheet.renaming.is_some()
            || self.sheet.manage
            || self.sheet.ask.is_some()
            || self.sheet.folder_dialog.is_some()
            || self.share.is_some()
            || self.gallery.no_bin.is_some()
            || self.updater.open
            || self.star.is_showing()
    }

    fn addon_page(&mut self, ui: &mut egui::Ui, id: &str) {
        let Some(home) = self
            .settings
            .addon
            .pages()
            .into_iter()
            .find(|h| h.addon == id)
        else {
            self.pages.close();
            self.goto(Screen::Dashboard);
            return;
        };
        if self.covers_page() || self.settings.addon.busy_for(id).is_some() {
            self.pages.hide();
            return;
        }
        let mut area = ui.max_rect();
        // Leaves room for a message at the bottom.
        if self.toast.is_some() {
            area.max.y -= 80.0;
        }
        let k = ui.ctx().pixels_per_point();
        let spot =
            [area.min.x, area.min.y, area.width(), area.height()].map(|v| (v * k).round() as i32);
        let context = self.addon_context(ui.ctx());
        let p = theme::pal_ui(ui);
        match self.pages.show(&home, spot, &context) {
            // Only to notice when the page has stopped. What it asks for wakes us.
            crate::page::PageState::Ready if !self.thumbs.asleep => {
                ui.ctx().request_repaint_after(PAGE_EVERY);
            }
            crate::page::PageState::Ready => {}
            crate::page::PageState::Starting => {
                ui.centered_and_justified(|ui| {
                    ui.add(egui::Spinner::new().color(p.accent).size(28.0));
                });
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            }
            crate::page::PageState::Failed(why) => {
                ui.vertical_centered(|ui| {
                    ui.add_space(area.height() * 0.35);
                    ui.label(RichText::new(why).color(p.text_2));
                    ui.add_space(10.0);
                    if widgets::primary_button(ui, Some(icon::REFRESH), "Try again").clicked() {
                        self.pages.retry();
                    }
                });
            }
        }
    }

    /// Keeps add-on pages in step with the rest of the app and does what
    /// add-ons asked for.
    fn addon_pages_tick(&mut self, ctx: &egui::Context) {
        if self.shot.is_some() {
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) && !screens::editor::hold_close(self, ctx)
        {
            self.pages.close();
        }
        if let Some(id) = self.pages.running().map(str::to_string) {
            let on_screen = matches!(&self.screen, Screen::Addon(s) if s == &id);
            let shop = &self.settings.addon;
            // Removing or updating needs the add-on's program to be free.
            if shop.busy_for(&id).is_some() || (!on_screen && shop.staged(&id)) {
                self.pages.close();
            } else if !on_screen {
                self.pages.hide();
            }
        }
        if self.asks_read.is_some_and(|t| t.elapsed() < ASKS_EVERY) {
            return;
        }
        self.asks_read = Some(Instant::now());
        self.settings.addon.refresh();
        let folders = self.settings.addon.folders();
        self.watch
            .set(folders.iter().map(|(_, d)| d.clone()).collect(), ctx);
        if folders.is_empty() {
            return;
        }
        for (id, dir) in folders {
            for ask in crate::hostapi::take(&dir) {
                use crate::hostapi::Ask;
                match ask {
                    Ask::Toast { text, warn } => {
                        let kind = if warn { ToastKind::Warn } else { ToastKind::Ok };
                        self.toast(text, kind);
                    }
                    Ask::Play { path } => screens::gallery::play(self, &path),
                    Ask::Rescan => self.gallery.rescan(),
                    Ask::Edit { path } => {
                        if self.screen != Screen::Wizard && !is_picture(&path) {
                            self.goto(Screen::Edit(path));
                        }
                    }
                    Ask::Details { path } => {
                        if self.screen != Screen::Wizard {
                            self.goto(Screen::Gallery);
                            self.gallery.rescan();
                            self.sheet.open_clip(path);
                        }
                    }
                    Ask::Compress { path } => {
                        if self.share.as_ref().is_some_and(|s| s.is_working()) {
                            self.toast("Another clip is still being compressed", ToastKind::Warn);
                        } else if self.screen != Screen::Wizard && !is_picture(&path) {
                            self.goto(Screen::Gallery);
                            self.gallery.rescan();
                            self.share = Some(screens::share::ShareState::choosing(path));
                        }
                    }
                    Ask::Annotate {
                        path,
                        note,
                        tags,
                        game,
                        from,
                    } => {
                        self.annotate(&path, &note, &tags, &game);
                        self.library.set_from_if_unset(&path, &from);
                    }
                    Ask::Back => {
                        if let Some(screen) = self.back_to.take() {
                            self.goto(screen);
                        }
                    }
                    Ask::OpenPage => {
                        let has_page = self.settings.addon.pages().iter().any(|p| p.addon == id);
                        if has_page && self.screen != Screen::Wizard {
                            self.goto(Screen::Addon(id.clone()));
                        }
                    }
                }
            }
        }
    }

    /// A note and bookmarks for a clip an add-on brought in. What you have
    /// already written on a clip is never replaced.
    fn annotate(
        &mut self,
        path: &std::path::Path,
        note: &str,
        tags: &[crate::hostapi::Tag],
        game: &str,
    ) {
        if self.library.meta(path).is_some() {
            return;
        }
        if !game.trim().is_empty() {
            self.library.set_game_if_unset(path, game);
        }
        if !note.trim().is_empty() {
            self.library.set_note(path, note);
        }
        for tag in tags {
            let known = self
                .library
                .bookmarks
                .iter()
                .find(|b| b.name.eq_ignore_ascii_case(&tag.name))
                .map(|b| b.id);
            let id = known.unwrap_or_else(|| self.library.add_bookmark(&tag.name, tag.color));
            if !self.library.bookmarks_of(path).iter().any(|b| b.id == id) {
                self.library.toggle_bookmark(path, id);
            }
        }
    }

    fn status_block(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal_ui(ui);
        let (color, word, sub, fill) = match &self.link {
            Link::Connected(s) => {
                use screens::dashboard::{standing, Standing};
                let now = standing(s);
                let (c, w) = match now {
                    Standing::Covered => (p.red, "Recording"),
                    Standing::Waiting => (p.orange, "Waiting for a game"),
                    Standing::Paused => (p.orange, "Paused"),
                    Standing::NotRecording(_) => (p.orange, "Not recording"),
                };
                let fill = s.buffer_fill.clamp(0.0, 1.0);
                let ready = (fill * s.buffer_secs as f32).round() as u32;
                let sub = match now {
                    Standing::Paused => "Clipping is off".to_string(),
                    Standing::NotRecording(_) => "See Home for why".to_string(),
                    _ if fill >= 0.995 => format!("{} s ready", s.buffer_secs),
                    _ => format!("{ready} of {} s ready", s.buffer_secs),
                };
                (c, w, sub, Some((fill, now == Standing::Covered)))
            }
            Link::Disconnected => (p.text_3, "Not running", "Start from Home".to_string(), None),
        };
        egui::Frame::none()
            .fill(p.card)
            .rounding(egui::Rounding::same(theme::radius::TILE))
            .stroke(egui::Stroke::new(1.0_f32, p.line))
            .inner_margin(egui::Margin::symmetric(12.0, 11.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        widgets::dot(ui, color);
                        ui.label(
                            RichText::new(word)
                                .font(FontId::new(13.0, theme::semibold()))
                                .color(p.text),
                        );
                    });
                    if let Some((f, live)) = fill {
                        meter(ui, f, if live { p.accent } else { p.text_3 });
                    }
                    ui.label(RichText::new(sub).size(11.5).color(p.text_2));
                });
            });
    }

    fn show_toast(&mut self, ctx: &egui::Context) {
        let Some(t) = &self.toast else { return };
        let stays = if t.kind == ToastKind::Error { 10 } else { 4 };
        let Some(left) = Duration::from_secs(stays).checked_sub(t.born.elapsed()) else {
            self.toast = None;
            return;
        };
        let p = theme::pal(ctx);
        let kind = t.kind;
        let text = t.text.clone();
        egui::Area::new(egui::Id::new("toast"))
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -22.0))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(Color32::BLACK)
                    .stroke(egui::Stroke::new(1.0_f32, Color32::from_gray(0x34)))
                    .rounding(egui::Rounding::same(theme::radius::CARD))
                    .inner_margin(egui::Margin::symmetric(18.0, 12.0))
                    .shadow(theme::float_shadow(&p))
                    .show(ui, |ui| {
                        ui.set_max_width((ui.ctx().screen_rect().width() - 80.0).min(620.0));
                        ui.horizontal(|ui| {
                            let glyph = match kind {
                                ToastKind::Ok => Some(sc_core::logo::Glyph::Tick),
                                ToastKind::Error => Some(sc_core::logo::Glyph::Cross),
                                ToastKind::Warn => None,
                            };
                            match glyph {
                                Some(glyph) => {
                                    let (mark, _) = ui.allocate_exact_size(
                                        vec2(26.0, 26.0),
                                        egui::Sense::hover(),
                                    );
                                    widgets::paint_status(ui.painter(), mark, glyph);
                                    ui.add_space(2.0);
                                }
                                None => {
                                    let (dot, _) = ui.allocate_exact_size(
                                        vec2(10.0, 26.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().circle_filled(dot.center(), 4.5, p.orange);
                                }
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(text).color(Color32::WHITE).size(14.0),
                                )
                                .wrap(),
                            );
                        });
                    });
            });
        ctx.request_repaint_after(left);
    }
}

/// The buffer as fifteen blocks.
fn meter(ui: &mut egui::Ui, fill: f32, color: Color32) {
    const BLOCKS: usize = 15;
    let p = theme::pal_ui(ui);
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), egui::Sense::hover());
    let gap = 2.0;
    let w = (bar.width() - gap * (BLOCKS - 1) as f32) / BLOCKS as f32;
    let lit = (fill * BLOCKS as f32).round() as usize;
    for i in 0..BLOCKS {
        let r = egui::Rect::from_min_size(
            egui::pos2(bar.left() + i as f32 * (w + gap), bar.top()),
            vec2(w, bar.height()),
        );
        ui.painter()
            .rect_filled(r, 1.5, if i < lit { color } else { p.card_hi });
    }
}

/// Room left for the taskbar and the title bar.
const SPARE: egui::Vec2 = egui::vec2(20.0, 100.0);

/// The size the window should be on this screen, when it is too big for it.
fn fitting_size(window: egui::Vec2, screen: egui::Vec2) -> Option<egui::Vec2> {
    let most = screen - SPARE;
    (window.x > most.x || window.y > most.y).then(|| window.min(most))
}

/// Shrinks a window that opened larger than a small screen, where its lower
/// buttons could not be reached. True once the screen's size is known.
fn fit_screen(ctx: &egui::Context) -> bool {
    let (screen, window) = ctx.input(|i| (i.viewport().monitor_size, i.viewport().inner_rect));
    let (Some(screen), Some(window)) = (screen, window) else {
        return false;
    };
    if let Some(size) = fitting_size(window.size(), screen) {
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
            size.min(egui::vec2(820.0, 560.0)),
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(10.0, 10.0)));
    }
    true
}

struct Shot {
    dir: PathBuf,
    step: usize,
    waited: u32,
    since: Instant,
    requested: bool,
}

/// How long a picture may wait for what it shows to be there.
const SHOT_WAIT: Duration = Duration::from_secs(60);

const CONFIG_EVERY: Duration = Duration::from_secs(1);
const SETTINGS_EVERY: Duration = Duration::from_millis(1500);
/// While another program is in front.
const ASIDE_EVERY: Duration = Duration::from_secs(5);
const IDLE_EVERY: Duration = Duration::from_secs(30);
const TAGS_EVERY: Duration = Duration::from_secs(2);
const PAGE_EVERY: Duration = Duration::from_secs(2);
const ASKS_EVERY: Duration = Duration::from_millis(700);

fn is_picture(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["png", "jpg", "jpeg"]
            .iter()
            .any(|p| e.eq_ignore_ascii_case(p))
    })
}

const SHOT_PLAN: &[(&str, bool)] = &[
    ("home", true),
    ("clips", true),
    ("clips-spot", true),
    ("clips-bookmarks", true),
    ("clips-folders", true),
    ("clips-trimmed", true),
    ("clips-compressed", true),
    ("details", true),
    ("details-ask", true),
    ("bookmarks", true),
    ("newfolder", true),
    ("editor", true),
    ("editor-crop", true),
    ("editor-rotate", true),
    ("editor-fades", true),
    ("editor-sound", true),
    ("editor-text", true),
    ("editor-save", true),
    ("wizard1", true),
    ("wizard2", true),
    ("wizard3", true),
    ("wizard4", true),
    ("settings", true),
    ("settings-sound", true),
    ("settings-quality", true),
    ("settings-storage", true),
    ("settings-hotkeys", true),
    ("settings-card", true),
    ("settings-look", true),
    ("settings-system", true),
    ("settings-addon", true),
    ("settings-addon-on", true),
    ("settings-search", true),
    ("settings-dupes", true),
    ("look-accent", true),
    ("look-sand", true),
    ("settings-light", false),
    ("settings-addon-on", false),
    ("home", false),
    ("clips", false),
    ("details", false),
    ("editor", false),
    ("share", true),
    ("update", true),
    ("uninstall", true),
    ("update-download", true),
    ("update-forced", true),
    ("star", true),
];

impl Shot {
    fn from_env() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("SC_GUI_SHOTS")?);
        std::fs::create_dir_all(&dir).ok()?;
        Some(Self {
            dir,
            step: 0,
            waited: 0,
            since: Instant::now(),
            requested: false,
        })
    }
}

impl ScApp {
    fn take_clip_tags(&mut self) {
        if self.shot.is_some() || self.tags_read.is_some_and(|t| t.elapsed() < TAGS_EVERY) {
            return;
        }
        self.tags_read = Some(Instant::now());
        let Some(root) = sc_core::store::root() else {
            return;
        };
        for note in sc_core::store::take_clip_tags(&root) {
            self.library.set_tag(&note.path, &note.tag);
        }
    }

    fn shot_demo_data(&mut self) {
        if !self.library.bookmarks.is_empty() {
            return;
        }
        let colors = crate::library::COLORS;
        let clutch = self.library.add_bookmark("Clutch", colors[3]);
        let funny = self.library.add_bookmark("Funny", colors[2]);
        let fail = self.library.add_bookmark("Fail", colors[0]);
        let paths: Vec<_> = self
            .gallery
            .all_paths()
            .into_iter()
            .filter(|p| !self.library.is_trimmed(p))
            .collect();
        if let Some(p) = paths.first() {
            self.library.toggle_bookmark(p, clutch);
            self.library.toggle_bookmark(p, funny);
            self.library
                .set_note(p, "1v3 on B site. Send this one to the group chat.");
        }
        if let Some(p) = paths.get(1) {
            self.library.toggle_bookmark(p, fail);
            self.library.set_tag(p, "Clip that");
        }
        if let Some(p) = paths.get(2) {
            self.library.toggle_bookmark(p, funny);
            self.library.set_note(p, "Lag spike right before the flick");
        }
        let all = self.gallery.all_paths();
        if let Some(p) = all.get(5) {
            self.library.set_trimmed(p, true);
        }
        if let Some(p) = all.get(6) {
            self.library.set_compressed(p, true);
        }
    }

    fn drive_shot(&mut self, ctx: &egui::Context) {
        let Some(mut shot) = self.shot.take() else {
            return;
        };
        ctx.request_repaint();
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let (Some(img), true) = (image, shot.requested) {
            let (name, dark) = SHOT_PLAN[shot.step];
            let path = shot.dir.join(format!(
                "{}-{}.png",
                name,
                if dark { "dark" } else { "light" }
            ));
            if let Ok(file) = std::fs::File::create(&path) {
                let mut enc = png::Encoder::new(file, img.width() as u32, img.height() as u32);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                if let Ok(mut w) = enc.write_header() {
                    let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    let _ = w.write_image_data(&bytes);
                }
            }
            shot.step += 1;
            shot.waited = 0;
            shot.since = Instant::now();
            shot.requested = false;
        }
        if shot.step >= SHOT_PLAN.len() {
            let (ready, failed, loading) = self.thumbs.stats();
            let _ = std::fs::write(
                shot.dir.join("stats.txt"),
                format!(
                    "previews ready={ready} failed={failed} loading={loading}
"
                ),
            );
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.shot = Some(shot);
            return;
        }
        let (name, dark) = SHOT_PLAN[shot.step];
        if shot.waited == 0 {
            self.cfg.general.setup_complete = true;
            let (shot_theme, shot_accent) = match name {
                "look-accent" => ("ember".to_string(), Some("#e84576".to_string())),
                "look-sand" => ("sand".to_string(), Some("#0b9cbd".to_string())),
                _ => (
                    std::env::var("SC_GUI_THEME")
                        .unwrap_or_else(|_| if dark { "system" } else { "daylight" }.into()),
                    None,
                ),
            };
            self.cfg.general.theme = shot_theme;
            self.cfg.general.accent = shot_accent;
            self.cfg.save.library_folders = if name == "settings-storage" {
                vec![shot.dir.clone(), PathBuf::from(r"E:\Old clips")]
            } else {
                Vec::new()
            };
            self.saved_cfg = self.cfg.clone();
            self.settings = Default::default();
            self.settings.addon.demo(name != "settings-addon");
            {
                use screens::settings::Tab;
                match name {
                    "settings-sound" => self.settings.tab = Tab::Sound,
                    "settings-quality" => self.settings.tab = Tab::Quality,
                    "settings-storage" => self.settings.tab = Tab::Storage,
                    "settings-dupes" => {
                        self.settings.tab = Tab::Storage;
                        let demo = |name: &str, mb: u64| crate::dupes::Item {
                            path: std::path::PathBuf::from(format!("{name}.mp4")),
                            bytes: mb * 1_048_576,
                        };
                        let found = crate::dupes::plan(vec![
                            demo("sc-apex-20261026-193000", 52),
                            demo("sc-apex-20261026-193000-trim", 14),
                            demo("sc-apex-20261026-193000-trim-10mb", 9),
                            demo("sc-valorant-20261027-211500", 61),
                            demo("sc-valorant-20261027-211500-25mb", 24),
                            demo("sc-cs2-20261026-180000", 48),
                        ]);
                        self.settings.dupes = Some(found);
                    }
                    "settings-hotkeys" => self.settings.tab = Tab::Hotkeys,
                    "settings-card" => self.settings.tab = Tab::SaveCard,
                    "settings-look" | "look-accent" | "look-sand" => self.settings.tab = Tab::Look,
                    "settings-system" => self.settings.tab = Tab::System,
                    "settings-addon-on" => self.settings.tab = Tab::Addons,
                    "settings-addon" => {
                        self.settings.tab = Tab::Addons;
                        self.settings.addon.asking = true;
                    }
                    "settings-search" => self.settings.query = "sound".into(),
                    _ => {}
                }
            }
            self.wizard.step = match name {
                "wizard1" => 0,
                "wizard2" => 1,
                "wizard3" => 2,
                "wizard4" => 3,
                _ => self.wizard.step,
            };
            self.shot_demo_data();
            self.sheet = Default::default();
            self.gallery.reset_view();
            self.gallery.opened = self.gallery.first_video();
            self.screen = match name {
                "home" => Screen::Dashboard,
                "clips" | "clips-spot" | "clips-bookmarks" | "clips-folders" | "clips-trimmed"
                | "clips-compressed" | "share" | "details" | "details-ask" | "bookmarks"
                | "newfolder" => Screen::Gallery,
                "update" => Screen::Dashboard,
                "uninstall" => Screen::Settings,
                "update-download" | "update-forced" => Screen::Dashboard,
                "star" => Screen::Dashboard,
                n if n.starts_with("settings") || n.starts_with("look") => Screen::Settings,
                "editor" | "editor-crop" | "editor-rotate" | "editor-fades" | "editor-sound"
                | "editor-text" | "editor-save" => {
                    let first = self.gallery.first_video();
                    first.map(Screen::Edit).unwrap_or(Screen::Gallery)
                }
                _ => Screen::Wizard,
            };
            match name {
                "clips-bookmarks" => self.gallery.show_by(false),
                "clips-trimmed" => self.gallery.show_trimmed(),
                "clips-compressed" => self.gallery.show_compressed(),
                "share" => {
                    if let Some(p) = self.gallery.first_video() {
                        self.share = Some(screens::share::ShareState::demo(p));
                    }
                }
                "clips-folders" => self.gallery.show_by(true),
                "clips-spot" => {
                    let last =
                        self.gallery.all_paths().into_iter().rfind(|p| {
                            !self.library.is_trimmed(p) && !self.library.is_compressed(p)
                        });
                    if let Some(p) = last {
                        screens::gallery::spotlight(self, &p);
                    }
                }
                "details" | "details-ask" => {
                    let first = self
                        .gallery
                        .all_paths()
                        .into_iter()
                        .find(|p| !self.library.is_trimmed(p));
                    if let (Some(p), "details-ask") = (&first, name) {
                        if let Some(h) = self.settings.addon.buttons_at("clip").into_iter().next() {
                            self.sheet.ask = Some(screens::sheet::AskDialog::new(
                                h,
                                Some(p.clone()),
                                vec!["When the clip".into(), "actually hits".into()],
                            ));
                        }
                    }
                    if let Some(p) = first {
                        self.sheet.open_clip(p);
                    }
                }
                "bookmarks" => self.sheet.manage = true,
                "uninstall" => {
                    ctx.data_mut(|d| d.insert_temp(egui::Id::new("uninstall-ask"), true))
                }
                "star" => self.star.force(),
                "update-download" => {
                    self.updater.demo_download("4.9.0");
                }
                "update-forced" => {
                    self.updater.demo_download("9.0.0");
                }
                "update" => {
                    self.updater.demo();
                }
                "newfolder" => {
                    self.sheet.folder_dialog = Some(screens::sheet::FolderDialog {
                        name: "Best of".into(),
                        move_clip: None,
                    })
                }
                _ => {}
            }
        }
        shot.waited += 1;
        if name.starts_with("editor") && shot.waited == 60 {
            self.editor.demo(name);
        }
        if shot.step == 0 && shot.waited == 1 {
            if let Some(scale) = std::env::var("SC_GUI_SHOT_SCALE")
                .ok()
                .and_then(|s| s.parse().ok())
            {
                ctx.set_zoom_factor(scale);
            }
        }
        if shot.step == 0 && shot.waited == 5 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(
                std::env::var("SC_GUI_SHOT_WIDTH")
                    .ok()
                    .and_then(|w| w.parse().ok())
                    .unwrap_or(1080.0),
                std::env::var("SC_GUI_SHOT_HEIGHT")
                    .ok()
                    .and_then(|h| h.parse().ok())
                    .unwrap_or(900.0),
            )));
        }
        let recording = matches!(&self.link, Link::Connected(s)
            if screens::dashboard::standing(s) == screens::dashboard::Standing::Covered
                && s.buffer_fill >= 0.995);
        let settled = (recording && !self.thumbs.pending()) || shot.since.elapsed() > SHOT_WAIT;
        if shot.waited >= (if name.starts_with("editor") { 220 } else { 45 })
            && settled
            && !shot.requested
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
            shot.requested = true;
        }
        self.shot = Some(shot);
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;

    #[test]
    fn a_window_too_big_for_the_screen_is_shrunk_and_others_are_left() {
        let window = egui::vec2(1080.0, 720.0);
        assert_eq!(fitting_size(window, egui::vec2(1920.0, 1080.0)), None);
        assert_eq!(
            fitting_size(window, egui::vec2(1280.0, 720.0)),
            Some(egui::vec2(1080.0, 620.0))
        );
    }
}

#[cfg(test)]
pub(crate) mod headless {
    use super::*;
    use std::path::Path;

    /// The whole window without a window, away from the real settings, clips
    /// and service.
    pub struct Window {
        pub ctx: egui::Context,
        pub app: ScApp,
        pub tx: crossbeam_channel::Sender<Link>,
        pub home: PathBuf,
        pub time: f64,
        pub texts: Vec<String>,
        pub spots: Vec<egui::Rect>,
        pub size: egui::Vec2,
        /// How soon the last frame asked for the next one.
        pub next: Duration,
        pub commands: Vec<egui::ViewportCommand>,
        pub minimized: bool,
        pub closing: bool,
    }

    static SETUP: std::sync::Once = std::sync::Once::new();

    pub fn sandbox() -> PathBuf {
        let base = std::env::temp_dir().join(format!("sc-gui-headless-{}", std::process::id()));
        SETUP.call_once(|| {
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(&base).unwrap();
            std::env::set_var("SC_HOME", base.join("home"));
            std::env::set_var("SC_SOCKET", format!("sc-headless-{}", std::process::id()));
        });
        base
    }

    fn texts(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(t) => out.push((
                t.galley.text().to_string(),
                t.galley.rect.translate(t.pos.to_vec2()),
            )),
            egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
            _ => {}
        }
    }

    impl Window {
        pub fn new(name: &str) -> Self {
            let home = sandbox().join(name);
            let _ = std::fs::remove_dir_all(&home);
            std::fs::create_dir_all(home.join("clips")).unwrap();
            let mut cfg = Config::default();
            cfg.save.directory = Some(home.join("clips"));
            cfg.general.update_check = false;
            cfg.general.star_prompt_done = true;
            cfg.general.setup_complete = true;
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let (tx, rx) = crossbeam_channel::unbounded();
            let mut app = ScApp::assemble(&ctx, cfg, rx, None);
            app.library = crate::library::Library::load_from(home.join("library.json"));
            app.config = config_io::File::new(home.join("config.toml"));
            app.icon_stale = false;
            app.fitted = true;
            Self {
                ctx,
                app,
                tx,
                home,
                time: 0.0,
                texts: Vec::new(),
                spots: Vec::new(),
                size: vec2(1080.0, 720.0),
                next: Duration::ZERO,
                commands: Vec::new(),
                minimized: false,
                closing: false,
            }
        }

        pub fn connect(&self, state: sc_core::capture::CaptureState) {
            let status = serde_json::json!({
                "state": state, "recording": false, "buffer_secs": 30, "buffer_fill": 1.0,
                "monitor": null, "encoder": null, "drift_ms": 0.0, "daemon_version": "0",
            });
            let status = serde_json::from_value(status).unwrap();
            self.tx.send(Link::Connected(status)).unwrap();
        }

        pub fn clips(&self) -> PathBuf {
            self.home.join("clips")
        }

        pub fn clip(&self, name: &str) -> PathBuf {
            let path = self.clips().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"clip").unwrap();
            path
        }

        pub fn frame(&mut self, events: Vec<egui::Event>) -> Duration {
            self.time += 0.05;
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                time: Some(self.time),
                events,
                system_theme: Some(egui::Theme::Dark),
                ..Default::default()
            };
            let view = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            view.minimized = Some(self.minimized);
            if self.closing {
                view.events.push(egui::ViewportEvent::Close);
            }
            let since = Instant::now();
            let app = &mut self.app;
            let mut out = self.ctx.run(input, |ctx| app.draw(ctx));
            let took = since.elapsed();
            let mut seen = Vec::new();
            for s in &out.shapes {
                texts(&s.shape, &mut seen);
            }
            (self.texts, self.spots) = seen.into_iter().unzip();
            if let Some(v) = out.viewport_output.remove(&egui::ViewportId::ROOT) {
                self.next = v.repaint_delay;
                self.commands = v.commands;
            }
            took
        }

        pub fn has(&self, text: &str) -> bool {
            self.texts.iter().any(|t| t.contains(text))
        }

        /// Where the last thing drawn with exactly this text is.
        pub fn spot(&self, text: &str) -> egui::Rect {
            let i = self.texts.iter().rposition(|t| t == text);
            self.spots[i.unwrap_or_else(|| panic!("no \"{text}\": {:?}", self.texts))]
        }

        pub fn click(&mut self, text: &str) {
            let pos = self.spot(text).center();
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![press(true)]);
            self.frame(vec![press(false)]);
        }

        /// Draws until something is on screen, for what arrives from a thread.
        pub fn until(&mut self, text: &str) {
            for _ in 0..200 {
                self.frame(Vec::new());
                if self.has(text) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("\"{text}\" never showed: {:?}", self.texts);
        }
    }

    #[test]
    fn what_the_tray_changed_is_taken_over_and_never_put_back() {
        let mut w = Window::new("tray");
        let file = w.home.join("config.toml");
        w.app.save_now();
        let was = w.app.cfg.general.autostart;
        let mut tray = w.app.cfg.clone();
        tray.general.autostart = !was;
        std::thread::sleep(Duration::from_millis(20));
        tray.save(&file).unwrap();
        w.frame(Vec::new());
        assert_eq!(w.app.cfg.general.autostart, !was);
        assert!(!w.app.settings_dirty());
        w.app.cfg.buffer.replay_duration_secs = 45;
        w.app.goto(Screen::Gallery);
        let saved = Config::load(&file).unwrap();
        assert_eq!(saved.general.autostart, !was);
        assert_eq!(saved.buffer.replay_duration_secs, 45);
    }

    #[test]
    fn a_long_message_stays_inside_a_small_window() {
        let mut w = Window::new("long-toast");
        w.size = vec2(820.0, 560.0);
        w.frame(Vec::new());
        let long = "The file with your notes and bookmarks was damaged. \
                    The last good copy is back, so only recent changes may be missing. \
                    It was kept in C:/Users/someone/AppData/Roaming/SimpleClip/data.";
        for text in ["Renamed", long] {
            w.app.toast(text, ToastKind::Error);
            for _ in 0..3 {
                w.frame(Vec::new());
            }
            assert!(w.spot(text).height() < 60.0, "{:?}", w.spot(text));
        }
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, w.size);
        assert!(screen.contains_rect(w.spot(long)), "{:?}", w.spot(long));
    }

    #[test]
    fn each_page_keeps_its_own_place() {
        let mut w = Window::new("scroll-places");
        many(&w.clips(), 300);
        w.connect(sc_core::capture::CaptureState::Active);
        w.app.screen = Screen::Gallery;
        w.until("Clips  180");
        for _ in 0..30 {
            w.frame(vec![
                egui::Event::PointerMoved(egui::pos2(600.0, 500.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, -300.0),
                    modifiers: Default::default(),
                },
            ]);
        }
        let top = |w: &mut Window| {
            for _ in 0..10 {
                w.frame(Vec::new());
            }
            w.app.screen == Screen::Dashboard || w.spot("Game").top() > 0.0
        };
        assert!(!top(&mut w));
        w.app.goto(Screen::Dashboard);
        top(&mut w);
        assert!(w.spot("You\u{2019}re covered").top() > 0.0);
        w.app.goto(Screen::Gallery);
        assert!(!top(&mut w));
    }

    fn shot_of(w: &mut Window, name: &str, dark: bool) {
        w.app.shot = Some(Shot {
            dir: w.home.clone(),
            step: SHOT_PLAN.iter().position(|s| *s == (name, dark)).unwrap(),
            waited: 0,
            since: Instant::now(),
            requested: false,
        });
        for _ in 0..60 {
            w.frame(Vec::new());
        }
    }

    #[test]
    fn a_light_picture_is_light_and_waits_for_the_recorder() {
        let asked = |w: &Window| w.app.shot.as_ref().unwrap().requested;
        let mut w = Window::new("shots");
        w.app.save_now();
        let before = std::fs::read(w.home.join("config.toml")).unwrap();
        shot_of(&mut w, "look-sand", true);
        shot_of(&mut w, "settings-light", false);
        assert_eq!(theme::pal(&w.ctx).bg, theme::LIGHT.bg);
        assert!(!asked(&w));
        w.connect(sc_core::capture::CaptureState::Active);
        w.frame(Vec::new());
        assert!(asked(&w));
        w.app.cfg.buffer.replay_duration_secs = 7;
        w.app.flush_config();
        let after = std::fs::read(w.home.join("config.toml")).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn an_edit_not_saved_yet_is_not_replaced_by_the_file() {
        let mut w = Window::new("tray-edit");
        w.app.save_now();
        let tray = w.app.cfg.clone();
        std::thread::sleep(Duration::from_millis(20));
        tray.save(&w.home.join("config.toml")).unwrap();
        w.app.cfg.buffer.replay_duration_secs = 45;
        w.frame(Vec::new());
        assert_eq!(w.app.cfg.buffer.replay_duration_secs, 45);
    }

    #[test]
    fn a_window_nobody_touches_hardly_draws() {
        let mut w = Window::new("idle");
        w.connect(sc_core::capture::CaptureState::Active);
        for (screen, minimized) in [
            (Screen::Dashboard, false),
            (Screen::Gallery, false),
            (Screen::Dashboard, true),
            (Screen::Gallery, true),
            (Screen::Settings, true),
        ] {
            if minimized {
                w.clip("Ace.mp4");
            }
            w.app.screen = screen;
            w.minimized = minimized;
            for _ in 0..40 {
                w.frame(Vec::new());
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(w.next >= Duration::from_secs(10), "{:?}", w.next);
        }
    }

    pub fn many(dir: &Path, n: usize) {
        for i in 0..n {
            let game = ["apex", "cs2", "valorant", "rainbowsix"][i % 4];
            let kind = ["", "", "", "-trim", "-10mb"][i % 5];
            let folder = dir.join(format!("day{}", i % 60));
            if i < 60 {
                std::fs::create_dir_all(&folder).unwrap();
            }
            std::fs::write(folder.join(format!("sc-{game}-{i}{kind}.mp4")), b"x").unwrap();
        }
    }

    /// Run with: cargo test --release -p sc-gui frame_times -- --ignored --nocapture
    #[test]
    #[ignore = "a measurement"]
    fn frame_times_with_5000_clips() {
        let mut w = Window::new("speed");
        many(&w.clips(), 5000);
        w.connect(sc_core::capture::CaptureState::Active);
        for screen in [Screen::Dashboard, Screen::Gallery] {
            let name = if screen == Screen::Gallery {
                "Clips"
            } else {
                "Home"
            };
            w.app.screen = screen;
            for _ in 0..40 {
                w.frame(Vec::new());
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut took: Vec<f64> = Vec::new();
            for _ in 0..60 {
                took.push(w.frame(Vec::new()).as_secs_f64() * 1e3);
                std::thread::sleep(Duration::from_millis(100));
            }
            took.sort_by(f64::total_cmp);
            println!(
                "{name}: median {:.2} ms, worst {:.2} ms, next frame in {:?}",
                took[30], took[59], w.next
            );
        }
    }
}
