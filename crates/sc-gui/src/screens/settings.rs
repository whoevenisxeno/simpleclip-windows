use crate::app::{ScApp, ToastKind};
use crate::screens::gallery;
use crate::theme::{self, pal_ui};
use crate::widgets::{self, section};
use egui::{vec2, Align, Layout, RichText, Sense, Ui};
use sc_core::config::{
    describe_secs, AudioTracks, EventsSettings, ExtraHotkey, FolderPolicy, FullscreenFallback,
    HotkeyAction, HotkeySettings, PopupPosition, PopupStyle, SaveSound, MAX_EXTRA_HOTKEYS,
    MAX_VOLUME_PERCENT, SAVE_LAST_CHOICES,
};
use sc_core::encode::Codec;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Capture,
    Sound,
    Quality,
    Storage,
    Hotkeys,
    SaveCard,
    Look,
    Addons,
    System,
}

const TABS: [(Tab, &str, &str); 9] = [
    (
        Tab::Capture,
        "Capture",
        "What gets recorded, and how much of it is kept ready.",
    ),
    (
        Tab::Sound,
        "Sound",
        "Game and app audio, plus an optional microphone.",
    ),
    (
        Tab::Quality,
        "Quality",
        "Sharper looks better and takes more space.",
    ),
    (
        Tab::Storage,
        "Storage",
        "Where clips and edited copies are kept.",
    ),
    (
        Tab::Hotkeys,
        "Hotkeys",
        "Click Change, then press the keys. Any key works, the backtick included.",
    ),
    (
        Tab::SaveCard,
        "Save card",
        "The small card that appears when a clip is saved.",
    ),
    (
        Tab::Look,
        "Look",
        "Pick a theme and an accent colour. Auto follows Windows light and dark.",
    ),
    (
        Tab::Addons,
        "Add-ons",
        "Optional extras that update on their own. Nothing is installed until you choose it.",
    ),
    (
        Tab::System,
        "System",
        "Startup, updates, help and uninstalling.",
    ),
];

#[derive(Default)]
pub struct SettingsState {
    pub tab: Tab,
    pub query: String,
    pub dupes: Option<crate::dupes::Plan>,
    pub addon: crate::addon::Shop,
}

pub fn view(app: &mut ScApp, ui: &mut Ui) {
    let p = pal_ui(ui);
    app.devices.ensure(&app.link);

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            widgets::page_title(ui, "Settings", None);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(4.0);
            status_pill(app, ui);
            ui.add_space(6.0);
            search_box(ui, &mut app.settings.query);
        });
    });
    ui.add_space(4.0);
    if let Some(e) = &app.autosave.error {
        widgets::notice(ui, p.red, &not_saved(e));
        ui.add_space(8.0);
    }

    widgets::set_search_query(ui.ctx(), &app.settings.query);
    widgets::reset_rows(ui.ctx());
    let searching = !widgets::search_query(ui.ctx()).is_empty();

    let height = (ui.available_height() - 12.0).max(200.0);
    if ui.available_width() < 700.0 {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for (tab, label, _) in TABS {
                let selected = !searching && app.settings.tab == tab;
                if tab_chip(ui, label, selected).clicked() {
                    app.settings.dupes = None;
                    app.settings.tab = tab;
                    app.settings.query.clear();
                }
            }
            if tab_chip(ui, "Setup guide", false).clicked() {
                app.wizard = Default::default();
                app.goto(crate::app::Screen::Wizard);
            }
        });
        ui.add_space(8.0);
        let pane_height = (ui.available_height() - 12.0).max(160.0);
        pane_scroll(app, ui, pane_height, searching);
        return;
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 28.0;
        rail(ui, height, |ui| {
            for (tab, label, _) in TABS {
                let selected = !searching && app.settings.tab == tab;
                if rail_item(ui, label, selected, tab_icon(tab)).clicked() {
                    app.settings.dupes = None;
                    app.settings.tab = tab;
                    app.settings.query.clear();
                }
            }
            ui.add_space(10.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().rect_filled(r, 0.0, p.line);
            ui.add_space(10.0);
            if rail_item(ui, "Setup guide", false, Icon::Star).clicked() {
                app.wizard = Default::default();
                app.goto(crate::app::Screen::Wizard);
            }
        });
        ui.vertical(|ui| pane_scroll(app, ui, height, searching));
    });
}

fn rail(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(vec2(168.0, height), Layout::top_down(Align::Min), |ui| {
        egui::ScrollArea::vertical()
            .id_salt("settings-rail")
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                add(ui);
            });
    });
}

fn pane_scroll(app: &mut ScApp, ui: &mut Ui, height: f32, searching: bool) {
    let p = pal_ui(ui);
    egui::ScrollArea::vertical()
        .id_salt("settings-pane")
        .auto_shrink([false, false])
        .max_height(height)
        .show(ui, |ui| {
            ui.set_width(ui.available_width() - 8.0);
            if searching {
                results(app, ui);
            } else {
                let (tab, title, sub) = TABS
                    .iter()
                    .find(|(t, _, _)| *t == app.settings.tab)
                    .copied()
                    .unwrap_or(TABS[0]);
                ui.label(
                    RichText::new(title)
                        .font(egui::FontId::new(22.0, theme::semibold()))
                        .color(p.text),
                );
                ui.add_space(-4.0);
                ui.label(RichText::new(sub).size(13.5).color(p.text_2));
                ui.add_space(14.0);
                pane(app, ui, tab);
                ui.add_space(24.0);
            }
        });
}

fn tab_chip(ui: &mut Ui, label: &str, selected: bool) -> egui::Response {
    let p = pal_ui(ui);
    let font = egui::FontId::new(
        13.5,
        if selected {
            theme::semibold()
        } else {
            egui::FontFamily::Proportional
        },
    );
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, p.text);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(24.0, 14.0), Sense::click());
    let round = egui::Rounding::same(rect.height() / 2.0);
    if selected {
        ui.painter().rect_filled(rect, round, p.accent);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, round, p.text.linear_multiply(0.06));
    }
    ui.painter().galley_with_override_text_color(
        rect.center() - galley.size() / 2.0,
        galley,
        if selected {
            theme::on_accent(&p)
        } else {
            p.text_2
        },
    );
    tab_control(ui, &resp, rect.height() / 2.0, label, selected);
    resp
}

fn tab_control(ui: &Ui, resp: &egui::Response, round: f32, label: &str, selected: bool) {
    widgets::control(ui, resp, round, || {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            label,
        )
    });
}

/// Why the settings could not be saved, and what to do about it.
pub fn not_saved(error: &str) -> String {
    if error.contains("ram-cap-mb") {
        "Not saved. A replay this long needs more memory than the limit allows. Shorten it, lower the quality, or raise Memory limit in System."
            .into()
    } else {
        format!(
            "Your changes aren\u{2019}t saved. {}",
            widgets::sentence(error)
        )
    }
}

fn pane(app: &mut ScApp, ui: &mut Ui, tab: Tab) {
    match tab {
        Tab::Capture => {
            presets_section(app, ui);
            recording(app, ui);
        }
        Tab::Sound => audio(app, ui),
        Tab::Quality => quality(app, ui),
        Tab::Storage => {
            saving(app, ui);
            cleanup(app, ui);
        }
        Tab::Hotkeys => shortcuts(app, ui),
        Tab::SaveCard => notifications(app, ui),
        Tab::Look => appearance(app, ui),
        Tab::Addons => {
            addons_section(app, ui);
        }
        Tab::System => {
            general(app, ui);
            updates(app, ui);
            help(app, ui);
            advanced(app, ui);
            reset_section(app, ui);
            uninstall_section(app, ui);
        }
    }
}

fn results(app: &mut ScApp, ui: &mut Ui) {
    let p = pal_ui(ui);
    let frame = egui::Frame::none()
        .fill(p.card)
        .rounding(egui::Rounding::same(theme::radius::CARD))
        .stroke(egui::Stroke::new(1.0_f32, p.line))
        .shadow(theme::card_shadow(&p))
        .inner_margin(egui::Margin::symmetric(16.0, 0.0));
    let mut prepared = frame.begin(ui);
    {
        let inner = &mut prepared.content_ui;
        inner.set_width(inner.available_width());
        inner.spacing_mut().item_spacing.y = 0.0;
        for (tab, _, _) in TABS {
            pane(app, inner, tab);
        }
    }
    if widgets::rows_drawn(ui.ctx()) > 0 {
        prepared.end(ui);
    } else {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Nothing matches that search.")
                    .size(14.0)
                    .color(p.text_2),
            );
        });
    }
}

fn status_pill(app: &ScApp, ui: &mut Ui) {
    let p = pal_ui(ui);
    let (color, text) = if app.autosave.error.is_some() {
        (p.red, "Not saved")
    } else if app.settings_dirty() {
        (p.orange, "Saving\u{2026}")
    } else {
        (p.green, "All changes saved")
    };
    egui::Frame::none()
        .fill(color.gamma_multiply(0.14))
        .rounding(egui::Rounding::same(14.0))
        .inner_margin(egui::Margin::symmetric(12.0, 6.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                widgets::dot(ui, color);
                ui.label(RichText::new(text).size(12.5).color(p.text));
            });
        });
}

fn search_box(ui: &mut Ui, query: &mut String) {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(p.card_hi)
        .rounding(egui::Rounding::same(theme::radius::CONTROL))
        .inner_margin(egui::Margin::symmetric(11.0, 5.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if theme::has_icons(ui.ctx()) {
                    ui.label(
                        RichText::new(theme::icon::SEARCH)
                            .font(egui::FontId::new(14.0, theme::icons()))
                            .color(p.text_3),
                    );
                }
                let words = ui.add(
                    egui::TextEdit::singleline(query)
                        .hint_text(
                            egui::RichText::new("Search settings")
                                .color(crate::theme::pal_ui(ui).text_3),
                        )
                        .frame(false)
                        .desired_width(170.0),
                );
                widgets::name(ui, &words, "Search settings");
            });
        });
}

fn rail_item(ui: &mut Ui, label: &str, selected: bool, icon: Icon) -> egui::Response {
    let p = pal_ui(ui);
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 36.0), Sense::click());
    let hover =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), theme::motion(0.12));
    let on = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("on"), selected, theme::motion(0.16));
    let round = egui::Rounding::same(theme::radius::CONTROL - 1.0);
    if on < 1.0 {
        ui.painter().rect_filled(
            rect,
            round,
            p.text.linear_multiply(0.06 * hover * (1.0 - on)),
        );
    }
    if on > 0.0 {
        ui.painter()
            .rect_filled(rect, round, theme::mix(p.bg, p.card, on));
        ui.painter().rect_stroke(
            rect,
            round,
            egui::Stroke::new(1.0_f32, p.line.linear_multiply(on)),
        );
        ui.painter().rect_filled(
            egui::Rect::from_center_size(
                egui::pos2(rect.left() + 3.0, rect.center().y),
                vec2(3.0, 16.0 * on),
            ),
            egui::Rounding::same(1.5),
            p.accent,
        );
    }
    paint_icon(
        ui.painter(),
        egui::pos2(rect.left() + 25.0, rect.center().y),
        icon,
        if selected { p.accent } else { p.text_2 },
    );
    ui.painter().text(
        egui::pos2(rect.left() + 45.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::new(
            14.0,
            if selected {
                theme::semibold()
            } else {
                egui::FontFamily::Proportional
            },
        ),
        if selected { p.text } else { p.text_2 },
    );
    tab_control(ui, &resp, theme::radius::CONTROL - 1.0, label, selected);
    resp
}

fn choice(ui: &mut Ui, value: &mut u32, options: &[(u32, &str)], suffix: &str) {
    let mut opts: Vec<(u32, String)> = options.iter().map(|(v, l)| (*v, l.to_string())).collect();
    if !opts.iter().any(|(v, _)| v == value) {
        opts.push((*value, format!("{value}{suffix}")));
        opts.sort_by_key(|(v, _)| *v);
    }
    let refs: Vec<(u32, &str)> = opts.iter().map(|(v, l)| (*v, l.as_str())).collect();
    widgets::segmented(ui, value, &refs);
}

fn recording(app: &mut ScApp, ui: &mut Ui) {
    let p = pal_ui(ui);
    section(ui, Some("Recording"), |s| {
        if !app.devices.monitors.is_empty() {
            s.full("display monitor screen record preview", |ui| {
                ui.label(RichText::new("Display").size(14.0).color(p.text));
                ui.label(
                    RichText::new("Which screen to record. The pictures show what each screen looks like right now.")
                        .size(12.0)
                        .color(p.text_2),
                );
                ui.add_space(10.0);
                widgets::monitor_picker(ui, &mut app.devices, &mut app.cfg.capture.monitor_id);
            });
        } else {
            s.row("Display", Some("Which screen to record"), |ui| {
                let current = app.cfg.capture.monitor_id.clone();
                let label = app
                    .devices
                    .monitors
                    .iter()
                    .find(|m| m.id == current)
                    .map(monitor_label)
                    .unwrap_or_else(|| "Main display".to_string());
                let list = egui::ComboBox::from_id_salt("monitor")
                    .selected_text(label)
                    .width(230.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut app.cfg.capture.monitor_id,
                            String::new(),
                            "Main display",
                        );
                        for m in &app.devices.monitors {
                            ui.selectable_value(
                                &mut app.cfg.capture.monitor_id,
                                m.id.clone(),
                                monitor_label(m),
                            );
                        }
                    });
                widgets::name(ui, &list.response, "");
            });
        }
        s.row(
            "Replay length",
            Some("How much is kept ready to save"),
            |ui| {
                choice(
                    ui,
                    &mut app.cfg.buffer.replay_duration_secs,
                    &[
                        (15, "15 s"),
                        (30, "30 s"),
                        (45, "45 s"),
                        (60, "1 min"),
                        (120, "2 min"),
                        (300, "5 min"),
                    ],
                    " s",
                );
            },
        );
        s.row(
            "Frame rate",
            Some("Higher is smoother but needs a stronger PC"),
            |ui| {
                let before = app.cfg.capture.target_fps;
                choice(
                    ui,
                    &mut app.cfg.capture.target_fps,
                    &[
                        (30, "30"),
                        (60, "60"),
                        (120, "120"),
                        (144, "144"),
                        (165, "165"),
                        (240, "240"),
                    ],
                    " fps",
                );
                let now = app.cfg.capture.target_fps;
                if now != before && before > 0 {
                    let g = &mut app.cfg.encode.gop_frames;
                    *g = ((*g as f32 * now as f32 / before as f32).round() as u32).max(1);
                }
            },
        );
        s.row("Show mouse cursor", None, |ui| {
            widgets::toggle(ui, &mut app.cfg.capture.show_cursor);
        });
        s.row(
            "Fullscreen game fallback",
            Some("Records games that freeze the normal capture. Automatic keeps it off on NVIDIA, where it can hide the game's cursor"),
            |ui| {
                widgets::segmented(
                    ui,
                    &mut app.cfg.capture.fullscreen_fallback,
                    &[
                        (FullscreenFallback::Auto, "Automatic"),
                        (FullscreenFallback::On, "On"),
                        (FullscreenFallback::Off, "Off"),
                    ],
                );
            },
        );
        s.row(
            "Record only while a game is open",
            Some("Rests on the desktop. Alt-tabbing out of a game keeps it going"),
            |ui| {
                widgets::toggle(ui, &mut app.cfg.general.games_only);
            },
        );
        if app.cfg.general.games_only {
            s.row(
                "A game it misses?",
                Some("Add its program, and it counts as a game from then on"),
                |ui| {
                    if widgets::quiet_button(ui, None, "Add a game\u{2026}").clicked() {
                        let picked = crate::dialogs::pick_program();
                        if let Some(name) = picked.as_deref().and_then(|p| p.file_name()) {
                            add_game(&mut app.cfg.general.extra_games, &name.to_string_lossy());
                        }
                    }
                },
            );
            let mut gone = None;
            for (i, name) in app.cfg.general.extra_games.iter().enumerate() {
                s.row(name, None, |ui| {
                    if widgets::quiet_button(ui, None, "Remove").clicked() {
                        gone = Some(i);
                    }
                });
            }
            if let Some(i) = gone {
                app.cfg.general.extra_games.remove(i);
            }
        }
    });
}

fn add_game(games: &mut Vec<String>, file: &str) {
    if !games.iter().any(|g| g.eq_ignore_ascii_case(file)) {
        games.push(file.to_string());
    }
}

fn monitor_label(m: &sc_core::capture::MonitorInfo) -> String {
    let main = if m.primary { " \u{00B7} main" } else { "" };
    format!("{}  ({}\u{00D7}{}{main})", m.name, m.width, m.height)
}

fn audio(app: &mut ScApp, ui: &mut Ui) {
    section(ui, None, |s| {
        s.row("System sound", Some("Game and app audio"), |ui| {
            widgets::toggle(ui, &mut app.cfg.audio.desktop_enabled);
        });
        if app.cfg.audio.desktop_enabled && app.devices.audio.iter().any(|d| d.is_monitor) {
            s.row("Output device", None, |ui| {
                device_combo(
                    ui,
                    "audio-out",
                    &mut app.cfg.audio.desktop_device,
                    &app.devices.audio,
                    true,
                );
            });
        }
        if app.cfg.audio.desktop_enabled {
            s.row(
                "System volume",
                Some("How loud game and app sound is in clips"),
                |ui| volume_slider(ui, &mut app.cfg.audio.desktop_volume),
            );
        }
        s.row("Microphone", Some("Mix your voice into clips"), |ui| {
            widgets::toggle(ui, &mut app.cfg.audio.mic_enabled);
        });
        if app.cfg.audio.mic_enabled {
            s.row(
                "Microphone volume",
                Some("How loud your voice is in clips"),
                |ui| volume_slider(ui, &mut app.cfg.audio.mic_volume),
            );
        }
        if app.cfg.audio.mic_enabled {
            s.row("Input device", None, |ui| {
                let mut id = app.cfg.audio.mic_device.clone().unwrap_or_default();
                device_combo(ui, "mic", &mut id, &app.devices.audio, false);
                app.cfg.audio.mic_device = if id.is_empty() { None } else { Some(id) };
            });
        }
        if app.cfg.audio.desktop_enabled || app.cfg.audio.mic_enabled {
            s.row(
                "Sound timing",
                Some("Shift the sound if new clips sound out of sync"),
                |ui| sync_control(ui, &mut app.cfg.audio.sync_offset_ms),
            );
        }
        if app.cfg.audio.mic_enabled && app.cfg.audio.desktop_enabled {
            s.row(
                "Tracks",
                Some("Separate keeps your voice editable on its own"),
                |ui| {
                    widgets::segmented(
                        ui,
                        &mut app.cfg.audio.tracks,
                        &[
                            (AudioTracks::Mixed, "Mixed"),
                            (AudioTracks::Separate, "Separate"),
                        ],
                    );
                },
            );
        }
    });
    if app.cfg.audio.mic_enabled && widgets::search_query(ui.ctx()).is_empty() {
        let p = pal_ui(ui);
        ui.label(
            RichText::new("If the microphone records silence, allow desktop apps in Windows Settings \u{203A} Privacy \u{203A} Microphone.")
                .size(12.0)
                .color(p.text_2),
        );
        ui.add_space(6.0);
    }
}

const SYNC_RANGE_MS: i32 = 1000;

fn sync_control(ui: &mut Ui, ms: &mut i32) {
    let steps = (SYNC_RANGE_MS / 10) as u32;
    widgets::value_label(
        ui,
        &if *ms == 0 {
            "In sync".to_string()
        } else {
            format!("{:+} ms", *ms)
        },
    );
    let mut v = (*ms / 10 + steps as i32).clamp(0, 2 * steps as i32) as u32;
    if widgets::step_slider(ui, &mut v, 2 * steps, steps).changed() {
        *ms = (v as i32 - steps as i32) * 10;
    }
}

fn volume_slider(ui: &mut Ui, percent: &mut u32) {
    widgets::value_label(ui, &format!("{percent}%"));
    widgets::percent_slider(ui, percent, MAX_VOLUME_PERCENT);
}

fn device_combo(
    ui: &mut Ui,
    id: &str,
    value: &mut String,
    devices: &[sc_core::audio::AudioDevice],
    outputs: bool,
) {
    let default_label = if outputs {
        "Default output"
    } else {
        "Default microphone"
    };
    let label = devices
        .iter()
        .find(|d| d.is_monitor == outputs && d.id == *value)
        .map(|d| d.name.clone())
        .unwrap_or_else(|| default_label.to_string());
    let list = egui::ComboBox::from_id_salt(id)
        .selected_text(label)
        .width(230.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), default_label);
            for d in devices.iter().filter(|d| d.is_monitor == outputs) {
                ui.selectable_value(value, d.id.clone(), d.name.clone());
            }
        });
    widgets::name(ui, &list.response, "");
}

fn quality(app: &mut ScApp, ui: &mut Ui) {
    section(ui, None, |s| {
        s.row(
            "Video format",
            Some(if app.cfg.encode.codec == Codec::Hevc {
                "About a third smaller. Some apps and browsers can\u{2019}t play it"
            } else {
                "Plays everywhere"
            }),
            |ui| {
                widgets::segmented(
                    ui,
                    &mut app.cfg.encode.codec,
                    &[(Codec::H264, "H.264"), (Codec::Hevc, "HEVC")],
                );
            },
        );
        s.row(
            "Video quality",
            Some(&quality_hint(app.cfg.encode.video_kbps())),
            |ui| {
                choice(
                    ui,
                    &mut app.cfg.encode.bitrate_kbps,
                    &[
                        (4_000, "Low"),
                        (8_000, "Standard"),
                        (20_000, "High"),
                        (40_000, "Ultra"),
                    ],
                    " kbps",
                );
            },
        );
        s.row(
            "Bitrate",
            Some("Fine tune it: higher is sharper and bigger"),
            |ui| {
                let mut mbps = app.cfg.encode.bitrate_kbps as f64 / 1000.0;
                let value = ui.add(
                    egui::DragValue::new(&mut mbps)
                        .range(1.0..=100.0)
                        .speed(0.25)
                        .max_decimals(1)
                        .suffix(" Mbps"),
                );
                widgets::name(ui, &value, "");
                if value.changed() {
                    app.cfg.encode.bitrate_kbps = (mbps * 1000.0).round() as u32;
                }
            },
        );
        s.row(
            "Resolution",
            Some(if app.cfg.encode.max_height.is_some() {
                "Clips are scaled down to this height"
            } else {
                "Native keeps your screen’s own size"
            }),
            |ui| {
                widgets::segmented(
                    ui,
                    &mut app.cfg.encode.max_height,
                    &[
                        (None, "Native"),
                        (Some(1440), "1440p"),
                        (Some(1080), "1080p"),
                        (Some(720), "720p"),
                        (Some(480), "480p"),
                    ],
                );
            },
        );
        s.row(
            "Record on the graphics card",
            Some("Much lighter. Turn off only if clips come out wrong"),
            |ui| {
                widgets::toggle(ui, &mut app.cfg.encode.gpu_convert);
            },
        );
    });
}

fn quality_hint(kbps: u32) -> String {
    let mb_per_min = kbps as f32 / 8.0 * 60.0 / 1000.0;
    format!("About {mb_per_min:.0} MB per minute of video")
}

pub fn open_storage(app: &mut ScApp) {
    app.settings.query.clear();
    app.settings.tab = Tab::Storage;
    app.goto(crate::app::Screen::Settings);
}

fn saving(app: &mut ScApp, ui: &mut Ui) {
    let used = crate::screens::gallery::size_label(crate::screens::gallery::own_bytes(app));
    section(ui, None, |s| {
        s.row("Clips folder", Some("Where saved clips go"), |ui| {
            let dir = app.cfg.save.resolve_dir();
            if widgets::quiet_button(ui, Some(theme::icon::FOLDER), "Open").clicked() {
                let _ = std::fs::create_dir_all(&dir);
                crate::screens::gallery::open_path(&dir);
            }
            if widgets::quiet_button(ui, None, "Choose\u{2026}").clicked() {
                if let Some(d) = crate::dialogs::pick_folder(&dir) {
                    app.cfg.save.directory = Some(d);
                }
            }
            let p = pal_ui(ui);
            ui.add(
                egui::Label::new(
                    RichText::new(dir.display().to_string())
                        .size(13.0)
                        .color(p.text_2),
                )
                .truncate(),
            );
        });
        s.row(
            "Edited clips",
            Some("Where edited copies are saved"),
            |ui| {
                let set = app.cfg.save.trim_directory.clone();
                if set.is_some() && widgets::quiet_button(ui, None, "Reset").clicked() {
                    app.cfg.save.trim_directory = None;
                }
                if widgets::quiet_button(ui, None, "Choose\u{2026}").clicked() {
                    let start = set.clone().unwrap_or_else(|| app.cfg.save.resolve_dir());
                    if let Some(d) = crate::dialogs::pick_folder(&start) {
                        app.cfg.save.trim_directory = Some(d);
                    }
                }
                let p = pal_ui(ui);
                let label = match &set {
                    Some(d) => d.display().to_string(),
                    None => "Next to the original".to_string(),
                };
                ui.add(
                    egui::Label::new(RichText::new(label).size(13.0).color(p.text_2)).truncate(),
                );
            },
        );
        s.row(
            "Other clip folders",
            Some(
                "Show clips from more folders in Clips. New clips still save to your clips folder",
            ),
            |ui| {
                if widgets::quiet_button(ui, Some(theme::icon::ADD), "Add folder\u{2026}").clicked()
                {
                    let start = app.cfg.save.resolve_dir();
                    if let Some(d) = crate::dialogs::pick_folder(&start) {
                        let save = &mut app.cfg.save;
                        if d != save.resolve_dir() && !save.library_folders.contains(&d) {
                            save.library_folders.push(d);
                        }
                    }
                }
            },
        );
        let mut gone = None;
        for (i, d) in app.cfg.save.library_folders.iter().enumerate() {
            let name = d
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| d.display().to_string());
            let missing = !d.is_dir();
            let hint = if missing {
                format!("Not found: {}", d.display())
            } else {
                d.display().to_string()
            };
            s.row(&name, Some(&hint), |ui| {
                if widgets::quiet_button(ui, None, "Remove").clicked() {
                    gone = Some(i);
                }
                if !missing
                    && widgets::quiet_button(ui, Some(theme::icon::FOLDER), "Open").clicked()
                {
                    crate::screens::gallery::open_path(d);
                }
            });
        }
        if let Some(i) = gone {
            app.cfg.save.library_folders.remove(i);
        }
        s.row("Organize into folders", None, |ui| {
            widgets::segmented(
                ui,
                &mut app.cfg.save.folder_policy,
                &[
                    (FolderPolicy::PerDay, "By day"),
                    (FolderPolicy::PerApp, "By game"),
                    (FolderPolicy::Flat, "One folder"),
                ],
            );
        });
        s.row("File name", Some("Use {app}, {date} and {time}"), |ui| {
            let name = &mut app.cfg.save.filename_template;
            widgets::text_box(ui, name, "", "sc-{app}-{date}", 250.0, 120);
        });
        s.row(
            "Storage warning",
            Some(&format!("Using {used} now")),
            |ui| {
                widgets::segmented(
                    ui,
                    &mut app.cfg.save.warn_at_gb,
                    &[
                        (0, "Off"),
                        (25, "25 GB"),
                        (50, "50 GB"),
                        (100, "100 GB"),
                        (250, "250 GB"),
                        (500, "500 GB"),
                    ],
                );
            },
        );
    });
}

fn shortcuts(app: &mut ScApp, ui: &mut Ui) {
    section(ui, None, |s| {
        s.row("Save clip", Some("Works in games and full screen"), |ui| {
            widgets::hotkey_field(ui, &mut app.cfg.hotkeys.save, "hk-save");
        });
        s.row("Take screenshot", None, |ui| {
            widgets::hotkey_field(ui, &mut app.cfg.hotkeys.screenshot, "hk-shot");
        });
        s.row("Open SimpleClip", Some("Brings this window up"), |ui| {
            if !app.cfg.hotkeys.open.is_empty() && widgets::quiet_button(ui, None, "Off").clicked()
            {
                app.cfg.hotkeys.open.clear();
            }
            widgets::hotkey_field(ui, &mut app.cfg.hotkeys.open, "hk-open");
        });
    });
    extra_shortcuts(
        &mut app.cfg.hotkeys,
        app.cfg.buffer.replay_duration_secs,
        ui,
    );
}

fn extra_shortcuts(h: &mut HotkeySettings, buffer_secs: u32, ui: &mut Ui) {
    let p = pal_ui(ui);
    let mut remove = None;
    let mut add = false;
    let count = h.extra.len();
    section(ui, Some("More shortcuts"), |s| {
        s.row(
            "Your own shortcuts",
            Some("Another clip length, a screenshot, pause and more"),
            |ui| {
                let room = count < MAX_EXTRA_HOTKEYS;
                if ui
                    .add_enabled_ui(room, |ui| {
                        widgets::quiet_button(ui, Some(theme::icon::ADD), "Add a shortcut")
                    })
                    .inner
                    .clicked()
                {
                    add = true;
                }
            },
        );
        for i in 0..count {
            let duplicate = h.duplicate_of(i);
            let entry = &mut h.extra[i];
            let hint = if let Some(other) = duplicate {
                Some(format!("Already used by “{other}”, so this one is off"))
            } else if entry.keys.trim().is_empty() {
                Some("Press Change to pick the keys".to_string())
            } else if entry.action == HotkeyAction::SaveLast && entry.secs > buffer_secs {
                Some(format!(
                    "Your replay length is {}, so this saves at most that much",
                    describe_secs(buffer_secs)
                ))
            } else {
                None
            };
            let keywords = entry.describe();
            let hint = hint.as_deref();
            s.pair(
                &keywords,
                hint,
                |ui| {
                    let list = egui::ComboBox::from_id_salt(("hk-action", i))
                        .selected_text(entry.action.label())
                        .width(210.0)
                        .height(360.0)
                        .show_ui(ui, |ui| {
                            for action in HotkeyAction::ALL {
                                ui.selectable_value(&mut entry.action, action, action.label());
                            }
                        });
                    widgets::name(ui, &list.response, "");
                    if entry.action == HotkeyAction::SaveLast {
                        let mut options = SAVE_LAST_CHOICES.to_vec();
                        if !options.contains(&entry.secs) {
                            options.push(entry.secs);
                            options.sort_unstable();
                        }
                        let list = egui::ComboBox::from_id_salt(("hk-secs", i))
                            .selected_text(describe_secs(entry.secs))
                            .width(110.0)
                            .height(360.0)
                            .show_ui(ui, |ui| {
                                for secs in options {
                                    ui.selectable_value(&mut entry.secs, secs, describe_secs(secs));
                                }
                            });
                        widgets::name(ui, &list.response, "Length");
                    }
                },
                |ui| {
                    if widgets::icon_button(ui, theme::icon::DELETE, "Remove", "Remove", true)
                        .clicked()
                    {
                        remove = Some(i);
                    }
                    widgets::hotkey_field(ui, &mut entry.keys, &format!("hk-extra-{i}"));
                    if entry.keys.trim().is_empty() {
                        ui.label(RichText::new("Not set").size(12.5).color(p.text_3));
                    }
                },
            );
        }
    });
    if add {
        h.extra.push(ExtraHotkey::default());
    }
    if let Some(i) = remove {
        h.extra.remove(i);
    }
}

fn addons_section(app: &mut ScApp, ui: &mut Ui) {
    use crate::addon::{Finished, EVENTS};
    let running = matches!(app.link, crate::daemon::Link::Connected(_));
    if widgets::search_query(ui.ctx()).is_empty() {
        app.settings.addon.open(ui.ctx());
    }
    app.settings.addon.refresh();
    app.settings.addon.sync_events(app.cfg.events.enabled);
    if let Some(e) = app.settings.addon.flush() {
        app.toast(e, ToastKind::Warn);
    }
    if let Some(done) = app.settings.addon.poll() {
        match done {
            Finished::Installed {
                id, update: false, ..
            } if id == EVENTS => {
                app.cfg.events.enabled = true;
                app.toast("Game events are on", ToastKind::Ok);
            }
            Finished::Installed {
                title,
                version,
                update: true,
                ..
            } => app.toast(format!("{title} was updated to {version}"), ToastKind::Ok),
            Finished::Installed { title, .. } => {
                app.toast(format!("{title} is installed"), ToastKind::Ok)
            }
            Finished::Removed { id, .. } if id == EVENTS => {
                app.cfg.events.enabled = false;
                app.toast("The game events add-on was removed", ToastKind::Ok);
            }
            Finished::Removed { title, .. } => {
                app.toast(format!("{title} was removed"), ToastKind::Ok)
            }
            Finished::Failed(e) => app.toast(e, ToastKind::Warn),
        }
    }
    if let Some(e) = shop_view(&mut app.cfg, &mut app.settings.addon, running, ui) {
        app.toast(e, ToastKind::Warn);
    }
}

fn list_line(shop: &crate::addon::Shop) -> String {
    match (shop.fetching(), shop.list()) {
        (true, _) => "Checking for add-ons\u{2026}".to_string(),
        (false, Some(Err(e))) => format!("Couldn’t load the list: {e}"),
        (false, Some(Ok(l))) if l.len() == 1 => "1 add-on to choose from".to_string(),
        (false, Some(Ok(l))) => format!("{} add-ons to choose from", l.len()),
        (false, None) => "Not loaded yet".to_string(),
    }
}

fn shop_view(
    cfg: &mut sc_core::config::Config,
    shop: &mut crate::addon::Shop,
    running: bool,
    ui: &mut Ui,
) -> Option<String> {
    use crate::addon::{Busy, State, EVENTS};
    let p = pal_ui(ui);
    let line = list_line(shop);
    let fetching = shop.fetching();
    let mut reload = false;
    section(ui, None, |s| {
        s.row(
            "Update add-ons automatically",
            Some("New versions install in the background, no SimpleClip update needed"),
            |ui| {
                widgets::toggle(ui, &mut cfg.addons.auto_update);
            },
        );
        s.row("Add-on list", Some(&line), |ui| {
            ui.add_enabled_ui(!fetching, |ui| {
                if widgets::quiet_button(ui, Some(theme::icon::REFRESH), "Refresh").clicked() {
                    reload = true;
                }
            });
        });
    });
    if reload {
        shop.reload(ui.ctx());
    }
    let (mut get, mut gone) = (None, None);
    let mut cards = shop.cards(env!("CARGO_PKG_VERSION"));
    cards.sort_by_key(|c| c.id == EVENTS && c.installed());
    for card in cards {
        let events = card.id == EVENTS;
        let busy = shop.busy_for(&card.id);
        let idle = !shop.busy();
        let staged = shop.staged(&card.id);
        let status = shop.status_line(&card.id).map(str::to_string);
        let pics = card
            .manifest
            .as_ref()
            .map(|m| shop.pictures(m))
            .unwrap_or_default();
        section(ui, None, |s| {
            s.full(&format!("{} {}", card.title, card.about), |ui| {
                card_head(ui, &card, status.as_deref(), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if let Some(Busy::Working { label, percent }) = &busy {
                        let text = match percent {
                            Some(n) => format!("{label}\u{2026} {n}%"),
                            None => format!("{label}\u{2026}"),
                        };
                        ui.label(RichText::new(text).size(13.0).color(p.text_2));
                        ui.ctx().request_repaint_after(Duration::from_millis(250));
                        return;
                    }
                    if staged {
                        ui.label(
                            RichText::new("Finishing the update\u{2026}")
                                .size(13.0)
                                .color(p.text_2),
                        );
                        return;
                    }
                    ui.add_enabled_ui(idle, |ui| {
                        let mut remove = |ui: &mut Ui| {
                            if widgets::quiet_button(ui, None, "Remove").clicked() {
                                gone = Some(card.id.clone());
                            }
                        };
                        match &card.state {
                            State::Get => {
                                let label = if events { "Install\u{2026}" } else { "Install" };
                                if widgets::primary_button(ui, None, label).clicked() {
                                    get = Some(card.id.clone());
                                }
                            }
                            State::Update => {
                                remove(ui);
                                if widgets::primary_button(ui, None, "Update").clicked() {
                                    get = Some(card.id.clone());
                                }
                            }
                            State::Current | State::Local => remove(ui),
                            State::Needs(v) => {
                                if card.installed() {
                                    remove(ui);
                                }
                                ui.label(
                                    RichText::new(format!("Needs SimpleClip {v}"))
                                        .size(13.0)
                                        .color(p.text_2),
                                );
                            }
                        }
                        if events && card.installed() {
                            widgets::toggle(ui, &mut cfg.events.enabled);
                        }
                    });
                });
            });
            if let (Some(m), true) = (
                &card.manifest,
                card.installed() && !events && busy.is_none(),
            ) {
                if addon_rows(s, m, shop.values_mut(&card.id), &pics) {
                    shop.touch(&card.id);
                }
            }
        });
        if events && card.installed() && busy.is_none() {
            let status = shop.events_status().cloned();
            events_options(&mut cfg.events, status.as_ref(), ui);
        }
    }
    let mut err = None;
    if let Some(id) = get {
        if id == EVENTS && !shop.events_installed() {
            shop.asking = true;
        } else if let Err(e) = shop.install(&id, running, ui.ctx()) {
            err = Some(e);
        }
    }
    if let Some(id) = gone {
        if id == EVENTS {
            cfg.events.enabled = false;
        }
        shop.remove(&id, ui.ctx());
    }
    if shop.asking {
        match events_dialog(ui) {
            Some(true) => {
                shop.asking = false;
                if let Err(e) = shop.install(EVENTS, running, ui.ctx()) {
                    err = Some(e);
                }
            }
            Some(false) => shop.asking = false,
            None => {}
        }
    }
    err
}

fn card_head(
    ui: &mut Ui,
    card: &crate::addon::Card,
    status: Option<&str>,
    buttons: impl FnOnce(&mut Ui),
) {
    let p = pal_ui(ui);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(
                RichText::new(&card.title)
                    .font(egui::FontId::new(15.5, theme::semibold()))
                    .color(p.text),
            );
            let v = card.version_line();
            if !v.is_empty() {
                ui.label(RichText::new(v).size(12.0).color(p.text_3));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), buttons);
    });
    if !card.about.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new(&card.about).size(13.0).color(p.text_2));
    }
    if let Some(line) = status {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            widgets::dot(ui, p.green);
            ui.label(RichText::new(line).size(12.5).color(p.text_2));
        });
    }
}

fn addon_rows(
    s: &mut widgets::Section,
    m: &sc_core::store::Manifest,
    values: &mut serde_json::Map<String, serde_json::Value>,
    pics: &std::collections::HashMap<String, crate::place::Picture>,
) -> bool {
    use sc_core::store::{self, Kind};
    use serde_json::Value;
    let mut changed = false;
    if m.background {
        let mut on = store::is_enabled(values);
        let mut flip = false;
        s.row(
            "On",
            Some("Runs in the background while SimpleClip is running"),
            |ui| {
                flip = widgets::toggle(ui, &mut on).changed();
            },
        );
        if flip {
            values.insert(store::ENABLED.into(), Value::Bool(on));
            changed = true;
        }
    }
    let live = !m.background || store::is_enabled(values);
    for set in m.settings.iter().filter(|x| x.key != store::ENABLED) {
        let Some(now) = store::value(m, values, &set.key) else {
            continue;
        };
        let hint = (!set.hint.is_empty()).then_some(set.hint.as_str());
        if let Kind::Place { default, .. } = &set.kind {
            let mut at = store::place_of(&now).unwrap_or(*default);
            let mut moved = false;
            s.full(&format!("{} {}", set.label, set.hint), |ui| {
                let p = pal_ui(ui);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(&set.label).size(14.0).color(p.text));
                    if let Some(h) = hint {
                        ui.label(RichText::new(h).size(12.0).color(p.text_2));
                    }
                    ui.add_space(12.0);
                    ui.add_enabled_ui(live, |ui| {
                        let id = egui::Id::new(("addon-place", &m.name, &set.key));
                        let pic = pics.get(&set.key);
                        moved = crate::place::view(ui, id, &m.title(), pic, &mut at, *default);
                    });
                    ui.add_space(4.0);
                });
            });
            if moved {
                values.insert(set.key.clone(), store::place_value(at));
                changed = true;
            }
            continue;
        }
        let mut next = None;
        s.row(&set.label, hint, |ui| {
            ui.add_enabled_ui(live, |ui| match &set.kind {
                Kind::Toggle { .. } => {
                    let mut b = now.as_bool().unwrap_or(false);
                    if widgets::toggle(ui, &mut b).changed() {
                        next = Some(Value::Bool(b));
                    }
                }
                Kind::Choice { options, .. } => {
                    let mut i = options
                        .iter()
                        .position(|o| Some(o.as_str()) == now.as_str())
                        .unwrap_or(0);
                    if options.len() <= 4 {
                        let opts: Vec<(usize, &str)> =
                            options.iter().map(String::as_str).enumerate().collect();
                        if widgets::segmented(ui, &mut i, &opts) {
                            next = options.get(i).map(|o| Value::from(o.as_str()));
                        }
                    } else {
                        let list =
                            egui::ComboBox::from_id_salt(("addon-choice", &m.name, &set.key))
                                .selected_text(options.get(i).map(String::as_str).unwrap_or(""))
                                .width(200.0)
                                .show_ui(ui, |ui| {
                                    for (j, o) in options.iter().enumerate() {
                                        if ui.selectable_label(i == j, o).clicked() {
                                            next = Some(Value::from(o.as_str()));
                                        }
                                    }
                                });
                        widgets::name(ui, &list.response, "");
                    }
                }
                Kind::Place { .. } => {}
                Kind::Text { max, .. } => {
                    let id = egui::Id::new(("addon-text", &m.name, &set.key));
                    let saved = now.as_str().unwrap_or_default().to_string();
                    let mut buf = ui
                        .data_mut(|d| d.get_temp::<String>(id))
                        .unwrap_or_else(|| saved.clone());
                    let max = if *max > 0 { *max } else { usize::MAX };
                    let r = widgets::text_box(ui, &mut buf, "", "", 220.0, max);
                    if r.has_focus() {
                        ui.data_mut(|d| d.insert_temp(id, buf.clone()));
                    } else {
                        ui.data_mut(|d| d.remove::<String>(id));
                    }
                    if r.lost_focus() && buf.trim() != saved {
                        next = Some(Value::from(buf.trim()));
                    }
                }
                Kind::Number {
                    min,
                    max,
                    default,
                    unit,
                } => {
                    let v = now.as_i64().unwrap_or(*default);
                    let shown = if unit.is_empty() {
                        v.to_string()
                    } else {
                        format!("{v} {unit}")
                    };
                    widgets::value_label(ui, &shown);
                    let span = (max - min).clamp(0, u32::MAX as i64) as u32;
                    let mut x = (v - min).clamp(0, span as i64) as u32;
                    let home = (default - min).clamp(0, span as i64) as u32;
                    if widgets::step_slider(ui, &mut x, span, home).changed() {
                        next = Some(Value::from(min + x as i64));
                    }
                }
            });
        });
        if let Some(v) = next {
            values.insert(set.key.clone(), v);
            changed = true;
        }
    }
    changed
}

fn events_options(
    events: &mut EventsSettings,
    status: Option<&sc_core::addon::EventsStatus>,
    ui: &mut Ui,
) {
    use crate::addon::{cs2_text, dota_text, league_text, r6_text};
    let cs2_line = cs2_text(status, events.enabled && events.cs2);
    let league_line = league_text(status, events.enabled && events.league);
    let r6_line = r6_text(status, events.enabled && events.r6);
    let dota_line = dota_text(status, events.enabled && events.dota2);
    ui.add_enabled_ui(events.enabled, |ui| {
        section(ui, Some("Games"), |s| {
            s.row("Rainbow Six Siege", Some(&r6_line), |ui| {
                widgets::toggle(ui, &mut events.r6);
            });
            s.row("Counter-Strike 2", Some(&cs2_line), |ui| {
                widgets::toggle(ui, &mut events.cs2);
            });
            s.row("Dota 2", Some(&dota_line), |ui| {
                widgets::toggle(ui, &mut events.dota2);
            });
            s.row("League of Legends", Some(&league_line), |ui| {
                widgets::toggle(ui, &mut events.league);
            });
        });
        section(ui, Some("Saving"), |s| {
            s.row(
                "Save a clip at",
                Some("The smallest streak that counts"),
                |ui| {
                    widgets::segmented(
                        ui,
                        &mut events.min_kills,
                        &[
                            (1, "Any kill"),
                            (2, "Double"),
                            (3, "Triple"),
                            (4, "Quadra"),
                            (5, "Penta"),
                        ],
                    );
                },
            );
            s.row(
                "Clip length",
                Some("How much before the moment is saved"),
                |ui| {
                    widgets::segmented(
                        ui,
                        &mut events.save_secs,
                        &[
                            (10, "10 s"),
                            (15, "15 s"),
                            (20, "20 s"),
                            (30, "30 s"),
                            (60, "1 min"),
                        ],
                    );
                },
            );
            s.row(
                "Test mode",
                Some("Shows a notification instead of saving a clip"),
                |ui| {
                    widgets::toggle(ui, &mut events.test_mode);
                },
            );
        });
    });
}

fn events_dialog(ui: &mut Ui) -> Option<bool> {
    let p = pal_ui(ui);
    let mut answer = None;
    let away = crate::screens::sheet::modal(ui.ctx(), "addon-window", 460.0, |ui| {
        ui.label(
            RichText::new("Turn on game events?")
                .font(egui::FontId::new(18.0, theme::semibold()))
                .color(p.text),
        );
        ui.add_space(6.0);
        widgets::secondary(
                ui,
                "This is an optional add-on, so it is not part of SimpleClip until you choose it. SimpleClip will download it from the SimpleClip add-on list on GitHub, check its checksum, and install it in your SimpleClip data folder.",
            );
        ui.add_space(8.0);
        widgets::secondary(
                ui,
                "It saves a clip by itself when you get a multi-kill in Rainbow Six Siege, Counter-Strike 2, Dota 2 or League of Legends. For CS2 and Dota 2 it adds one small file to the game's cfg folder. For Rainbow Six Siege it reads the kill feed on your screen, and only looks for your own kills. It only talks to your own computer. You can turn it off or remove it here at any time.",
            );
        ui.add_space(8.0);
        widgets::secondary(
            ui,
            "It is experimental, so it may miss a kill or save one you did not expect.",
        );
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if widgets::primary_button(ui, None, "Download and turn on").clicked() {
                answer = Some(true);
            }
            if widgets::quiet_button(ui, None, "Not now").clicked() {
                answer = Some(false);
            }
        });
    });
    answer.or(away.then_some(false))
}

fn general(app: &mut ScApp, ui: &mut Ui) {
    section(ui, None, |s| {
        s.row(
            "Start with Windows",
            Some("Runs quietly in the background, so it is always ready to save"),
            |ui| {
                widgets::toggle(ui, &mut app.cfg.general.autostart);
            },
        );
        s.row(
            "Ask about sharing after editing",
            Some("Offers to copy the clip or compress it for Discord"),
            |ui| {
                widgets::toggle(ui, &mut app.cfg.general.share_prompt);
            },
        );
        s.row(
            "Discord status",
            Some("Shows only the game you’re playing, and for how long"),
            |ui| {
                widgets::toggle(ui, &mut app.cfg.general.discord_presence);
            },
        );
    });
}

fn position_label(p: PopupPosition) -> &'static str {
    match p {
        PopupPosition::TopRight => "Top right",
        PopupPosition::TopLeft => "Top left",
        PopupPosition::BottomRight => "Bottom right",
        PopupPosition::BottomLeft => "Bottom left",
        PopupPosition::Center => "Centre",
    }
}

fn notifications(app: &mut ScApp, ui: &mut Ui) {
    section(ui, None, |s| {
        s.row("Show a card when a clip is saved", None, |ui| {
            widgets::toggle(ui, &mut app.cfg.general.notify);
        });
        s.row(
            "Card style",
            Some("Minimal is one short line, much smaller"),
            |ui| {
                widgets::segmented(
                    ui,
                    &mut app.cfg.general.popup_style,
                    &[
                        (PopupStyle::Detailed, "Detailed"),
                        (PopupStyle::Minimal, "Minimal"),
                    ],
                );
            },
        );
        s.row(
            "Card position",
            Some("Where on the screen it appears"),
            |ui| {
                let list = egui::ComboBox::from_id_salt("popup-position")
                    .selected_text(position_label(app.cfg.general.popup_position))
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for p in [
                            PopupPosition::TopRight,
                            PopupPosition::TopLeft,
                            PopupPosition::BottomRight,
                            PopupPosition::BottomLeft,
                            PopupPosition::Center,
                        ] {
                            ui.selectable_value(
                                &mut app.cfg.general.popup_position,
                                p,
                                position_label(p),
                            );
                        }
                    });
                widgets::name(ui, &list.response, "");
            },
        );
        s.row("Slide in and out", Some("Turn off to just fade"), |ui| {
            widgets::toggle(ui, &mut app.cfg.general.popup_animation);
        });
        s.row("Play a sound when a clip is saved", None, |ui| {
            widgets::toggle(ui, &mut app.cfg.general.save_sound);
        });
        if app.cfg.general.save_sound {
            let name = app
                .cfg
                .general
                .save_sound_file
                .as_ref()
                .and_then(|f| f.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "Built in, or a WAV file of your own".to_string());
            s.row("Sound", Some(&name), |ui| {
                if app.cfg.general.save_sound_file.is_some()
                    && widgets::quiet_button(ui, None, "Use built-in").clicked()
                {
                    app.cfg.general.save_sound_file = None;
                }
                if widgets::quiet_button(ui, None, "Choose file\u{2026}").clicked() {
                    if let Some(f) = rfd::FileDialog::new()
                        .set_title("Choose a sound for saved clips")
                        .add_filter("WAV audio", &["wav"])
                        .pick_file()
                    {
                        app.cfg.general.save_sound_file = Some(f);
                    }
                }
            });
            if app.cfg.general.save_sound_file.is_none() {
                s.row(
                    "Built-in sound",
                    Some("Stack is SimpleClip\u{2019}s own: three rising notes"),
                    |ui| {
                        widgets::segmented(
                            ui,
                            &mut app.cfg.general.save_sound_style,
                            &[(SaveSound::Shutter, "Shutter"), (SaveSound::Stack, "Stack")],
                        );
                    },
                );
            }
        }
        s.row(
            "Preview",
            Some("Shows a sample card and plays the sound"),
            |ui| {
                if widgets::quiet_button(ui, None, "Preview").clicked() {
                    app.flush_config();
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_millis(700));
                        let _ = crate::daemon::request(sc_core::ipc::Request::TestNotification);
                    });
                }
            },
        );
    });
}

fn advanced(app: &mut ScApp, ui: &mut Ui) {
    section(ui, Some("Advanced"), |s| {
        s.row(
            "Keyframe interval",
            Some("Time between full pictures; shorter makes cuts more exact"),
            |ui| {
                let fps = app.cfg.capture.target_fps.max(1);
                let mut secs = ((app.cfg.encode.gop_frames + fps / 2) / fps).max(1);
                let before = secs;
                choice(ui, &mut secs, &[(1, "1 s"), (2, "2 s"), (4, "4 s")], " s");
                if secs != before {
                    app.cfg.encode.gop_frames = secs * fps;
                }
            },
        );
        s.row(
            "Memory limit",
            Some("The most memory the replay may use"),
            |ui| {
                choice(
                    ui,
                    &mut app.cfg.buffer.ram_cap_mb,
                    &[
                        (512, "512 MB"),
                        (1024, "1 GB"),
                        (2048, "2 GB"),
                        (4096, "4 GB"),
                    ],
                    " MB",
                );
            },
        );
    });
}

fn updates(app: &mut ScApp, ui: &mut Ui) {
    section(ui, Some("Updates"), |s| {
        let status = app.updater.status_text();
        s.row("Version", Some(&status), |ui| {
            if widgets::quiet_button(ui, None, "Check now").clicked() {
                app.updater.check_now(ui.ctx());
            }
        });
        s.row(
            "Check for updates",
            Some("Looks on GitHub every 6 minutes for a newer version"),
            |ui| {
                widgets::toggle(ui, &mut app.cfg.general.update_check);
            },
        );
        s.row(
            "Sound when an update is found",
            Some("A short chime, different from the clip saved sound"),
            |ui| {
                widgets::toggle(ui, &mut app.cfg.general.update_sound);
                if widgets::quiet_button(ui, None, "Preview").clicked() {
                    crate::sound::play_update();
                }
            },
        );
    });
}

fn help(app: &mut ScApp, ui: &mut Ui) {
    let said_id = egui::Id::new("report-said");
    let said: Option<String> = ui.data(|d| d.get_temp(said_id));
    section(ui, Some("Help"), |s| {
        let hint = said.clone().unwrap_or_else(|| {
            "One text file with the version, settings and recent logs, to send to whoever is helping. Your name and folders are hidden"
                .into()
        });
        s.row("Report for help", Some(&hint), |ui| {
            if widgets::quiet_button(ui, None, "Make report").clicked() {
                let note = match crate::report::write() {
                    Ok(path) => {
                        crate::report::reveal(&path);
                        "Made. It is selected in the folder that opened: send that file".to_string()
                    }
                    Err(e) => e,
                };
                ui.data_mut(|d| d.insert_temp(said_id, note));
            }
        });
        s.row(
            "Detailed log",
            Some("Writes down much more. Starts the next time SimpleClip does"),
            |ui| {
                widgets::toggle(ui, &mut app.cfg.general.debug_logging);
            },
        );
        s.row(
            "Logs folder",
            Some("Where SimpleClip writes down what it does"),
            |ui| {
                if widgets::quiet_button(ui, None, "Open folder").clicked() {
                    if let Some(dir) = crate::report::logs_dir() {
                        crate::report::open_folder(&dir);
                    }
                }
            },
        );
    });
}

/// The clips in SimpleClip's own folders. One that sits deeper inside another
/// folder of yours belongs to that folder.
fn own_clips(all: Vec<PathBuf>, save: &sc_core::config::SaveSettings) -> Vec<PathBuf> {
    let main = save.resolve_dir();
    let depth = |clip: &Path, dirs: &mut dyn Iterator<Item = &PathBuf>| {
        dirs.filter(|d| !d.as_os_str().is_empty() && clip.starts_with(d))
            .map(|d| d.components().count())
            .max()
    };
    all.into_iter()
        .filter(|c| {
            let own = depth(c, &mut std::iter::once(&main).chain(&save.trim_directory));
            own.is_some() && own >= depth(c, &mut save.library_folders.iter())
        })
        .collect()
}

/// Stops at the first clip that cannot be moved, and says which.
fn bin_all(clips: &[PathBuf], bin: impl Fn(&Path) -> bool) -> Result<(), String> {
    for (done, clip) in clips.iter().enumerate() {
        if clip.exists() && !bin(clip) {
            let name = clip.file_name().unwrap_or_default().to_string_lossy();
            return Err(format!(
                "{name} couldn\u{2019}t be moved to the Recycle Bin. It may be open in another app. {done} of {} were moved, and SimpleClip is still installed.",
                clips.len()
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Default)]
struct Leaving {
    asking: bool,
    wipe: bool,
    error: Option<String>,
}

fn uninstall_section(app: &mut ScApp, ui: &mut Ui) {
    let exe = crate::update::Updater::uninstall_exe()
        .or_else(|| std::env::var_os("SC_GUI_SHOTS").map(PathBuf::from));
    let id = egui::Id::new("uninstall");
    let mut leaving: Leaving = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    section(ui, Some("Uninstall"), |s| {
        let hint = if exe.is_none() {
            "This copy was not installed, so delete its folder to remove it."
        } else {
            "Removes SimpleClip. You choose what happens to your clips."
        };
        s.row("Uninstall SimpleClip", Some(hint), |ui| {
            if exe.is_some() && widgets::quiet_button(ui, None, "Uninstall\u{2026}").clicked() {
                leaving.asking = true;
                // A search would filter the rows of the box it opens too.
                app.settings.query.clear();
                app.settings.tab = Tab::System;
            }
        });
    });
    if let Some(exe) = exe.filter(|_| leaving.asking) {
        let clips = own_clips(app.gallery.all_paths(), &app.cfg.save);
        match uninstall_dialog(ui.ctx(), clips.len(), &mut leaving) {
            Some(true) => {
                let moved = if leaving.wipe {
                    bin_all(&clips, crate::screens::gallery::delete)
                } else {
                    Ok(())
                };
                match moved {
                    Ok(()) => {
                        app.editor = Default::default();
                        crate::update::Updater::start_uninstall(&exe);
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Err(e) => leaving.error = Some(e),
                }
                app.gallery.rescan();
            }
            Some(false) => leaving = Leaving::default(),
            None => {}
        }
    }
    ui.data_mut(|d| d.insert_temp(id, leaving));
}

fn uninstall_dialog(ctx: &egui::Context, clips: usize, leaving: &mut Leaving) -> Option<bool> {
    let p = theme::pal(ctx);
    let mut answer = None;
    let away = crate::screens::sheet::modal(ctx, "uninstall-window", 440.0, |ui| {
        ui.label(
            RichText::new("Uninstall SimpleClip?")
                .font(egui::FontId::new(18.0, theme::semibold()))
                .color(p.text),
        );
        ui.add_space(4.0);
        widgets::secondary(ui, "Your settings stay in case you come back.");
        ui.add_space(14.0);
        section(ui, None, |s| {
            let hint = match clips {
                0 => "There are no clips in your clips folder.".to_string(),
                1 => "Moves 1 clip or screenshot from your clips folder to the Recycle Bin. Other clip folders are left alone.".to_string(),
                n => format!("Moves {n} clips and screenshots from your clips folder to the Recycle Bin. Other clip folders are left alone."),
            };
            s.row("Also delete my clips", Some(&hint), |ui| {
                ui.add_enabled_ui(clips > 0, |ui| widgets::toggle(ui, &mut leaving.wipe));
            });
        });
        if let Some(e) = &leaving.error {
            widgets::notice(ui, p.red, e);
            ui.add_space(14.0);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            widgets::secondary(
                ui,
                "If you enjoyed SimpleClip, a star on GitHub helps a lot:",
            );
            ui.hyperlink_to(
                "star the project",
                "https://github.com/whoevenisxeno/simpleclip-windows",
            );
        });
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if widgets::primary_button(ui, None, "Uninstall").clicked() {
                answer = Some(true);
            }
            if widgets::quiet_button(ui, None, "Cancel").clicked() {
                answer = Some(false);
            }
        });
    });
    answer.or(away.then_some(false))
}

fn reset_section(app: &mut ScApp, ui: &mut Ui) {
    let id = egui::Id::new("reset-confirm");
    let mut asking: bool = ui.data(|d| d.get_temp(id)).unwrap_or(false);
    let mut go = false;
    section(ui, Some("Reset"), |s| {
        let hint = if asking {
            "Sure? Clips and bookmarks stay. A copy of the settings is kept."
        } else {
            "Defaults for everything, then the setup guide. Clips and bookmarks stay."
        };
        s.row("Reset all settings", Some(hint), |ui| {
            if asking {
                if widgets::primary_button(ui, None, "Yes, reset").clicked() {
                    go = true;
                }
                if widgets::quiet_button(ui, None, "Cancel").clicked() {
                    asking = false;
                }
            } else if widgets::quiet_button(ui, None, "Reset\u{2026}").clicked() {
                asking = true;
            }
        });
    });
    if go {
        asking = false;
        if let Ok(path) = sc_core::config::Config::default_path() {
            let _ = std::fs::copy(&path, path.with_extension("toml.bak"));
        }
        app.cfg = sc_core::config::Config::default();
        app.flush_config();
        app.wizard = Default::default();
        app.goto(crate::app::Screen::Wizard);
    }
    ui.data_mut(|d| d.insert_temp(id, asking));
}

fn appearance(app: &mut ScApp, ui: &mut Ui) {
    section(ui, None, |s| {
        s.full("theme appearance look colors colours palette", |ui| {
            let accent = app.cfg.general.accent.clone();
            widgets::theme_picker(ui, &mut app.cfg.general.theme, false, accent.as_deref());
        });
        s.row("Accent colour", Some("Laid over any theme"), |ui| {
            widgets::accent_picker(ui, &mut app.cfg.general.accent);
        });
    });
}

fn preset_summary(p: &crate::presets::Preset) -> String {
    format!(
        "{} fps, {} Mbps, {} s replay{}",
        p.fps,
        p.bitrate_kbps / 1000,
        p.replay_secs,
        match p.max_height {
            Some(h) => format!(", {h}p"),
            None => String::new(),
        }
    )
}

fn presets_section(app: &mut ScApp, ui: &mut Ui) {
    use crate::presets;
    let built_in = presets::built_in();
    let user = app.presets.clone();
    let name_id = egui::Id::new("preset-name");
    let mut apply: Option<presets::Preset> = None;
    let mut delete: Option<usize> = None;
    let mut save_as: Option<String> = None;

    section(ui, Some("Presets"), |s| {
        s.row(
            "Preset",
            Some("Quick recording setups. Choosing one changes the settings below."),
            |ui| {
                let list = egui::ComboBox::from_id_salt("preset-choice")
                    .selected_text("Choose\u{2026}")
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        for p in built_in.iter().chain(user.iter()) {
                            if ui
                                .selectable_label(
                                    false,
                                    format!("{}  ({})", p.name, preset_summary(p)),
                                )
                                .clicked()
                            {
                                apply = Some(p.clone());
                            }
                        }
                    });
                widgets::name(ui, &list.response, "");
            },
        );
        s.row(
            "Save as a preset",
            Some("Keeps frame rate, quality, sound and length"),
            |ui| {
                let mut name: String = ui.data(|d| d.get_temp(name_id)).unwrap_or_default();
                ui.add_enabled_ui(!name.trim().is_empty(), |ui| {
                    if widgets::quiet_button(ui, None, "Save").clicked() {
                        save_as = Some(name.trim().to_string());
                        name.clear();
                    }
                });
                widgets::text_box(ui, &mut name, "Name", "Preset name", 170.0, 40);
                ui.data_mut(|d| d.insert_temp(name_id, name));
            },
        );
        for (i, p) in user.iter().enumerate() {
            s.row(&p.name, Some(&preset_summary(p)), |ui| {
                if widgets::quiet_button(ui, None, "Delete").clicked() {
                    delete = Some(i);
                }
                if widgets::quiet_button(ui, None, "Apply").clicked() {
                    apply = Some(p.clone());
                }
            });
        }
    });

    if let Some(p) = apply {
        presets::apply(&p, &mut app.cfg);
        app.toast(format!("Applied {}", p.name), crate::app::ToastKind::Ok);
    }
    if let Some(name) = save_as {
        presets::upsert(&mut app.presets, presets::capture(&app.cfg, &name));
        match presets::save(&app.presets) {
            Ok(()) => app.toast(format!("Saved {name}"), crate::app::ToastKind::Ok),
            Err(e) => app.toast(
                format!("Couldn’t save the preset: {e}"),
                crate::app::ToastKind::Error,
            ),
        }
    }
    if let Some(i) = delete {
        if i < app.presets.len() {
            let gone = app.presets.remove(i);
            let _ = presets::save(&app.presets);
            app.toast(format!("Deleted {}", gone.name), crate::app::ToastKind::Ok);
        }
    }
}

#[derive(Clone, Copy)]
enum Icon {
    Monitor,
    Sound,
    Gauge,
    Drive,
    Keys,
    Bell,
    Palette,
    Sliders,
    Addons,
    Star,
}

fn tab_icon(tab: Tab) -> Icon {
    match tab {
        Tab::Capture => Icon::Monitor,
        Tab::Sound => Icon::Sound,
        Tab::Quality => Icon::Gauge,
        Tab::Storage => Icon::Drive,
        Tab::Hotkeys => Icon::Keys,
        Tab::SaveCard => Icon::Bell,
        Tab::Look => Icon::Palette,
        Tab::Addons => Icon::Addons,
        Tab::System => Icon::Sliders,
    }
}

fn arc(center: egui::Pos2, radius: f32, from: f32, to: f32) -> Vec<egui::Pos2> {
    (0..=14)
        .map(|i| {
            let a = (from + (to - from) * i as f32 / 14.0).to_radians();
            egui::pos2(center.x + radius * a.cos(), center.y + radius * a.sin())
        })
        .collect()
}

fn paint_icon(painter: &egui::Painter, c: egui::Pos2, icon: Icon, color: egui::Color32) {
    let s = egui::Stroke::new(1.5_f32, color);
    let at = |x: f32, y: f32| egui::pos2(c.x + x, c.y + y);
    let line = |pts: &[(f32, f32)], closed: bool| {
        let v: Vec<egui::Pos2> = pts.iter().map(|(x, y)| at(*x, *y)).collect();
        painter.add(if closed {
            egui::Shape::closed_line(v, s)
        } else {
            egui::Shape::line(v, s)
        });
    };
    match icon {
        Icon::Monitor => {
            painter.rect_stroke(
                egui::Rect::from_center_size(at(0.0, -1.0), vec2(14.0, 10.0)),
                2.0,
                s,
            );
            line(&[(0.0, 4.0), (0.0, 6.5)], false);
            line(&[(-3.5, 6.5), (3.5, 6.5)], false);
        }
        Icon::Sound => {
            line(
                &[
                    (-7.0, -2.5),
                    (-4.0, -2.5),
                    (-0.5, -6.0),
                    (-0.5, 6.0),
                    (-4.0, 2.5),
                    (-7.0, 2.5),
                ],
                true,
            );
            painter.add(egui::Shape::line(arc(at(1.0, 0.0), 3.5, -50.0, 50.0), s));
            painter.add(egui::Shape::line(arc(at(1.0, 0.0), 7.0, -50.0, 50.0), s));
        }
        Icon::Gauge => {
            painter.add(egui::Shape::line(arc(at(0.0, 3.5), 7.5, 180.0, 360.0), s));
            line(&[(0.0, 3.5), (3.5, -1.5)], false);
            line(&[(-7.5, 3.5), (-6.0, 3.5)], false);
            line(&[(7.5, 3.5), (6.0, 3.5)], false);
        }
        Icon::Drive => {
            line(&[(-7.0, 1.0), (-5.0, -5.0), (5.0, -5.0), (7.0, 1.0)], false);
            painter.rect_stroke(
                egui::Rect::from_min_max(at(-7.0, 1.0), at(7.0, 6.0)),
                2.0,
                s,
            );
            painter.circle_filled(at(-3.5, 3.5), 1.0, color);
        }
        Icon::Keys => {
            painter.rect_stroke(
                egui::Rect::from_center_size(at(0.0, 0.0), vec2(16.0, 11.0)),
                2.5,
                s,
            );
            for x in [-4.0, 0.0, 4.0] {
                painter.circle_filled(at(x, -1.8), 0.9, color);
            }
            line(&[(-4.0, 2.0), (4.0, 2.0)], false);
        }
        Icon::Bell => {
            line(
                &[
                    (-6.0, 4.5),
                    (-4.5, 3.0),
                    (-4.5, -1.0),
                    (-3.0, -4.0),
                    (0.0, -5.5),
                    (3.0, -4.0),
                    (4.5, -1.0),
                    (4.5, 3.0),
                    (6.0, 4.5),
                ],
                true,
            );
            line(&[(-1.5, 7.0), (1.5, 7.0)], false);
        }
        Icon::Palette => {
            painter.circle_stroke(at(0.0, 0.0), 7.5, s);
            for (x, y) in [(-3.5, -1.5), (0.0, -4.0), (3.5, -1.5)] {
                painter.circle_filled(at(x, y), 1.1, color);
            }
            painter.circle_filled(at(1.5, 3.0), 1.1, color);
        }
        Icon::Sliders => {
            line(&[(-7.0, -3.5), (-4.6, -3.5)], false);
            line(&[(0.6, -3.5), (7.0, -3.5)], false);
            line(&[(-7.0, 3.5), (0.6, 3.5)], false);
            line(&[(5.4, 3.5), (7.0, 3.5)], false);
            painter.circle_stroke(at(-2.0, -3.5), 2.4, s);
            painter.circle_stroke(at(3.0, 3.5), 2.4, s);
        }
        Icon::Addons => {
            painter.rect_stroke(
                egui::Rect::from_center_size(at(0.0, 0.0), vec2(13.0, 13.0)),
                3.0,
                s,
            );
            line(&[(-3.5, 0.0), (3.5, 0.0)], false);
            line(&[(0.0, -3.5), (0.0, 3.5)], false);
        }
        Icon::Star => {
            let mut pts = Vec::new();
            for i in 0..10 {
                let r = if i % 2 == 0 { 7.5 } else { 3.2 };
                let a = (-90.0 + 36.0 * i as f32).to_radians();
                pts.push(at(r * a.cos(), r * a.sin()));
            }
            painter.add(egui::Shape::closed_line(pts, s));
        }
    }
}

fn cleanup(app: &mut ScApp, ui: &mut Ui) {
    let mut scan = false;
    section(ui, Some("Clean up"), |s| {
        s.row(
            "Remove duplicate clips",
            Some("Keeps the compressed copy, else the edited one, else the original."),
            |ui| {
                if widgets::quiet_button(ui, None, "Remove duplicates\u{2026}").clicked() {
                    scan = true;
                }
            },
        );
    });
    if scan {
        let items = gallery::video_files(app)
            .into_iter()
            .map(|(path, bytes)| crate::dupes::Item { path, bytes })
            .collect();
        let found = crate::dupes::plan(items);
        if found.remove.is_empty() {
            app.toast("No duplicate clips found", ToastKind::Ok);
        } else {
            app.settings.dupes = Some(found);
        }
    }
    if app.settings.dupes.is_some() {
        match dupes_dialog(app, &ui.ctx().clone()) {
            Some(true) => crate::dupes::start(app),
            Some(false) => app.settings.dupes = None,
            None => {}
        }
    }
}

fn dupes_dialog(app: &mut ScApp, ctx: &egui::Context) -> Option<bool> {
    let plan = app.settings.dupes.clone()?;
    let mut answer = None;
    let closed = crate::screens::sheet::modal(ctx, "dupes-dialog", 600.0, |ui| {
        answer = dupes_body(ui, &plan, &mut |ui, item, tag, color, muted| {
            dupe_row(ui, app, item, tag, color, muted)
        });
    });
    if closed && answer.is_none() {
        answer = Some(false);
    }
    answer
}

type DupeRow<'a> = dyn FnMut(&mut Ui, &crate::dupes::Item, &str, egui::Color32, bool) + 'a;

fn dupes_body(ui: &mut Ui, plan: &crate::dupes::Plan, row: &mut DupeRow) -> Option<bool> {
    let p = pal_ui(ui);
    let removing = plan.remove.len();
    let staying: usize = plan.groups.iter().map(|g| g.keep.len()).sum();
    let list = (ui.ctx().screen_rect().height() - 340.0).clamp(90.0, 300.0);
    let mut answer = None;
    ui.label(
        RichText::new("Remove duplicate clips?")
            .font(egui::FontId::new(20.0, theme::semibold()))
            .color(p.text),
    );
    ui.add_space(2.0);
    widgets::secondary(
        ui,
        "These are extra versions of clips you also have. For each clip the best version stays: compressed, then edited, then the original.",
    );
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let w = ((ui.available_width() - 20.0) / 3.0).floor();
        stat_tile(
            ui,
            w,
            "Will be removed",
            &format!(
                "{removing} {}",
                if removing == 1 { "clip" } else { "clips" }
            ),
            p.red,
        );
        stat_tile(
            ui,
            w,
            "Space freed",
            &gallery::size_label(plan.bytes()),
            p.green,
        );
        stat_tile(
            ui,
            w,
            "Staying",
            &format!("{staying} {}", if staying == 1 { "clip" } else { "clips" }),
            p.text,
        );
    });
    ui.add_space(14.0);
    egui::ScrollArea::vertical()
        .id_salt("dupes-list")
        .max_height(list)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            for group in &plan.groups {
                egui::Frame::none()
                    .fill(p.card_hi)
                    .rounding(egui::Rounding::same(theme::radius::CONTROL))
                    .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 8.0;
                        for item in &group.keep {
                            row(ui, item, "Keeps", p.green, false);
                        }
                        for item in &group.remove {
                            row(ui, item, "Removes", p.red, true);
                        }
                    });
            }
        });
    ui.add_space(12.0);
    widgets::secondary(
        ui,
        "They go to the Recycle Bin, so you can still restore them from there.",
    );
    ui.add_space(12.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let label = format!(
            "Move {removing} {} to the Recycle Bin",
            if removing == 1 { "clip" } else { "clips" }
        );
        if widgets::primary_button(ui, None, &label).clicked() {
            answer = Some(true);
        }
        if widgets::quiet_button(ui, None, "Cancel").clicked() {
            answer = Some(false);
        }
    });
    answer
}

fn stat_tile(ui: &mut Ui, width: f32, label: &str, value: &str, color: egui::Color32) {
    let p = pal_ui(ui);
    let color = theme::readable(color, p.text, &[p.card_hi]);
    egui::Frame::none()
        .fill(p.card_hi)
        .rounding(egui::Rounding::same(theme::radius::CONTROL))
        .inner_margin(egui::Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(width - 28.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    RichText::new(label)
                        .font(egui::FontId::new(12.0, theme::semibold()))
                        .color(p.text_3),
                );
                ui.label(
                    RichText::new(value)
                        .font(egui::FontId::new(17.0, theme::semibold()))
                        .color(color),
                );
            });
        });
}

fn dupe_row(
    ui: &mut Ui,
    app: &mut ScApp,
    item: &crate::dupes::Item,
    tag: &str,
    color: egui::Color32,
    muted: bool,
) {
    let p = pal_ui(ui);
    let name = item
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("clip")
        .to_string();
    let kind = crate::dupes::kind_of(&item.path);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let size = vec2(64.0, 36.0);
        let tint = if muted {
            egui::Color32::from_white_alpha(120)
        } else {
            egui::Color32::WHITE
        };
        match app.thumbs.get(&item.path, false) {
            Some(tex) => {
                ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(tex.id(), size))
                        .rounding(egui::Rounding::same(6.0))
                        .tint(tint),
                );
            }
            None => {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter()
                    .rect_filled(rect, egui::Rounding::same(6.0), p.card);
            }
        }
        let text_w = (ui.available_width() - 96.0).max(80.0);
        ui.allocate_ui_with_layout(vec2(text_w, 36.0), Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add(
                egui::Label::new(RichText::new(&name).size(13.0).color(if muted {
                    p.text_2
                } else {
                    p.text
                }))
                .truncate(),
            );
            ui.label(
                RichText::new(format!(
                    "{} \u{2022} {}",
                    kind.label(),
                    gallery::size_label(item.bytes)
                ))
                .size(12.0)
                .color(p.text_3),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let font = egui::FontId::new(11.5, theme::semibold());
            let galley = ui.painter().layout_no_wrap(tag.to_string(), font, p.text);
            let (rect, _) = ui.allocate_exact_size(galley.size() + vec2(32.0, 8.0), Sense::hover());
            ui.painter()
                .rect_filled(rect, rect.height() / 2.0, color.gamma_multiply(0.14));
            ui.painter()
                .circle_filled(rect.left_center() + vec2(13.0, 0.0), 3.0, color);
            let at = egui::pos2(rect.left() + 22.0, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(at, galley, p.text);
        });
    });
}

#[cfg(test)]
mod uninstall_tests {
    use super::*;
    use crate::testkit::Harness;

    #[test]
    fn only_clips_in_simpleclip_s_own_folders_are_deleted() {
        let mut save = sc_core::config::Config::default().save;
        save.directory = Some("C:/Videos/SimpleClip".into());
        save.trim_directory = Some("D:/Edits".into());
        save.library_folders = vec![
            "C:/Videos".into(),
            "E:/Friends".into(),
            "C:/Videos/SimpleClip/Shared".into(),
        ];
        let all = [
            "C:/Videos/SimpleClip/a.mp4",
            "C:/Videos/SimpleClip/Apex/b.mp4",
            "D:/Edits/c-trim.mp4",
            "C:/Videos/holiday.mp4",
            "E:/Friends/d.mp4",
            "C:/Videos/SimpleClip/Shared/e.mp4",
        ];
        let own = own_clips(all.iter().map(PathBuf::from).collect(), &save);
        assert_eq!(own, all[..3].iter().map(PathBuf::from).collect::<Vec<_>>());
    }

    #[test]
    fn a_clip_that_cannot_be_moved_stops_everything() {
        let dir = std::env::temp_dir().join("sc-uninstall-bin");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clips: Vec<PathBuf> = ["a.mp4", "locked.mp4", "z.mp4"].map(|n| dir.join(n)).into();
        for c in &clips {
            std::fs::write(c, b"x").unwrap();
        }
        let bin = |p: &Path| !p.ends_with("locked.mp4") && std::fs::remove_file(p).is_ok();
        let said = bin_all(&clips, bin).unwrap_err();
        assert!(
            said.starts_with("locked.mp4") && said.contains("1 of 3"),
            "{said}"
        );
        assert!(!clips[0].exists() && clips[2].exists());
        assert!(bin_all(&clips[2..], bin).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_uninstall_box_says_what_goes_and_escape_closes_it() {
        let mut h = Harness::new().sized(900.0, 640.0);
        let mut leaving = Leaving::default();
        let mut answer = None;
        let mut f = |ui: &mut Ui| {
            answer = answer.or(uninstall_dialog(ui.ctx(), 12, &mut leaving));
        };
        for _ in 0..3 {
            h.frame(Vec::new(), egui::Modifiers::NONE, &mut f);
        }
        assert!(h.has("Moves 12 clips and screenshots from your clips folder to the Recycle Bin. Other clip folders are left alone."));
        h.key(egui::Key::Escape, egui::Modifiers::NONE, &mut f);
        assert_eq!(answer, Some(false));
    }

    #[test]
    fn a_memory_limit_problem_says_what_to_change() {
        let mut cfg = sc_core::config::Config::default();
        cfg.buffer.replay_duration_secs = 300;
        cfg.encode.bitrate_kbps = 40_000;
        cfg.buffer.ram_cap_mb = 512;
        let said = not_saved(&cfg.validate().unwrap_err().to_string());
        assert!(
            said.contains("Memory limit") && !said.contains("ram-cap"),
            "{said}"
        );
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod shortcut_tests {
    use super::*;
    use crate::testkit::Harness;

    fn entry(keys: &str, action: HotkeyAction, secs: u32) -> ExtraHotkey {
        ExtraHotkey {
            keys: keys.into(),
            action,
            secs,
        }
    }

    fn open(h: &mut Harness, hk: &mut HotkeySettings, buffer: u32) {
        for _ in 0..3 {
            h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                extra_shortcuts(hk, buffer, ui)
            });
        }
    }

    fn click(h: &mut Harness, hk: &mut HotkeySettings, buffer: u32, text: &str, nth: usize) {
        h.click_nth(text, nth, &mut |ui| extra_shortcuts(hk, buffer, ui));
        open(h, hk, buffer);
    }

    #[test]
    fn the_section_starts_with_just_an_add_button() {
        let mut h = Harness::new();
        let mut hk = HotkeySettings::default();
        open(&mut h, &mut hk, 30);
        assert!(h.has("Your own shortcuts"));
        assert!(h.has("Add a shortcut"));
        assert!(!h.has("Not set"));
    }

    #[test]
    fn adding_a_shortcut_starts_as_save_the_last_thirty_seconds() {
        let mut h = Harness::new();
        let mut hk = HotkeySettings::default();
        open(&mut h, &mut hk, 30);
        click(&mut h, &mut hk, 30, "Add a shortcut", 0);
        assert_eq!(hk.extra, vec![ExtraHotkey::default()]);
        assert!(h.has("Save the last…"));
        assert!(h.has("30 seconds"));
        assert!(h.has("Not set"));
        assert!(h.has("Press Change to pick the keys"));
    }

    #[test]
    fn removing_one_leaves_the_others() {
        let mut h = Harness::new();
        let mut hk = HotkeySettings::default();
        hk.extra = vec![
            entry("CTRL+F1", HotkeyAction::SaveLast, 15),
            entry("CTRL+F2", HotkeyAction::Screenshot, 30),
        ];
        open(&mut h, &mut hk, 30);
        click(&mut h, &mut hk, 30, theme::icon::DELETE, 0);
        assert_eq!(hk.extra.len(), 1);
        assert_eq!(hk.extra[0].keys, "CTRL+F2");
        assert_eq!(hk.extra[0].action, HotkeyAction::Screenshot);
    }

    #[test]
    fn the_add_button_stops_at_the_limit() {
        let mut h = Harness::new();
        let mut hk = HotkeySettings::default();
        hk.extra = (0..MAX_EXTRA_HOTKEYS)
            .map(|i| entry(&format!("CTRL+F{}", i + 1), HotkeyAction::Screenshot, 30))
            .collect();
        open(&mut h, &mut hk, 30);
        click(&mut h, &mut hk, 30, "Add a shortcut", 0);
        assert_eq!(hk.extra.len(), MAX_EXTRA_HOTKEYS);
    }

    #[test]
    fn a_repeated_key_says_what_it_clashes_with() {
        let mut h = Harness::new();
        let mut hk = HotkeySettings::default();
        hk.extra = vec![entry(&hk.save.clone(), HotkeyAction::Screenshot, 30)];
        open(&mut h, &mut hk, 30);
        assert!(h.has("Already used by “Save clip”, so this one is off"));
    }

    #[test]
    fn a_length_longer_than_the_replay_buffer_is_flagged() {
        let mut h = Harness::new();
        let mut hk = HotkeySettings::default();
        hk.extra = vec![entry("CTRL+F1", HotkeyAction::SaveLast, 120)];
        open(&mut h, &mut hk, 30);
        assert!(h.has("Your replay length is 30 seconds, so this saves at most that much"));
        let mut hk2 = HotkeySettings::default();
        hk2.extra = vec![entry("CTRL+F1", HotkeyAction::SaveLast, 120)];
        let mut h2 = Harness::new();
        open(&mut h2, &mut hk2, 300);
        assert!(!h2.has("Your replay length is 5 minutes, so this saves at most that much"));
    }

    #[test]
    fn the_action_can_be_changed_and_the_length_follows() {
        let mut h = Harness::new();
        let mut hk = HotkeySettings::default();
        hk.extra = vec![entry("CTRL+F1", HotkeyAction::SaveLast, 60)];
        open(&mut h, &mut hk, 300);
        assert!(h.has("1 minute"));
        click(&mut h, &mut hk, 300, "Save the last…", 0);
        for action in HotkeyAction::ALL {
            assert!(h.has(action.label()), "{}", action.label());
        }
        click(&mut h, &mut hk, 300, "Pause or resume recording", 0);
        assert_eq!(hk.extra[0].action, HotkeyAction::TogglePause);
        assert!(!h.has("1 minute"));
    }

    #[test]
    fn the_length_can_be_picked_from_the_choices() {
        let mut h = Harness::new();
        let mut hk = HotkeySettings::default();
        hk.extra = vec![entry("CTRL+F1", HotkeyAction::SaveLast, 30)];
        open(&mut h, &mut hk, 300);
        click(&mut h, &mut hk, 300, "30 seconds", 0);
        for secs in SAVE_LAST_CHOICES {
            assert!(h.has(&describe_secs(secs)), "{secs}");
        }
        click(&mut h, &mut hk, 300, "2 minutes", 0);
        assert_eq!(hk.extra[0].secs, 120);
    }
}

#[cfg(all(test, windows))]
mod addon_shop_tests {
    use super::*;
    use crate::addon::Shop;
    use crate::testkit::Harness;
    use sc_core::addon::{now_secs, EventsStatus};
    use sc_core::config::Config;
    use sc_core::store::{Entry, Kind, Manifest, Setting};
    use serde_json::Value;
    use std::path::PathBuf;

    fn entry(id: &str, title: &str, version: &str, min_app: &str) -> Entry {
        Entry {
            id: id.into(),
            title: title.into(),
            about: format!("About {title}"),
            version: version.into(),
            min_app: min_app.into(),
            ..Default::default()
        }
    }

    fn manifest(id: &str, version: &str) -> Manifest {
        Manifest {
            name: id.into(),
            version: version.into(),
            exe: format!("sc-{id}.exe"),
            ..Default::default()
        }
    }

    fn events_shop(installed: bool, status: Option<EventsStatus>) -> Shop {
        let mut shop = Shop::default();
        let mut m = manifest("events", "9.9.9");
        m.background = true;
        let have = if installed {
            vec![(PathBuf::from("events"), m)]
        } else {
            Vec::new()
        };
        shop.pretend(
            vec![entry("events", "Game events", "9.9.9", "")],
            have,
            status,
        );
        shop
    }

    fn frames(h: &mut Harness, cfg: &mut Config, shop: &mut Shop) {
        for _ in 0..3 {
            h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                shop_view(cfg, shop, false, ui);
            });
        }
    }

    fn click(h: &mut Harness, cfg: &mut Config, shop: &mut Shop, text: &str) {
        h.click_text(text, &mut |ui| {
            shop_view(cfg, shop, false, ui);
        });
        frames(h, cfg, shop);
    }

    fn switch(h: &mut Harness, cfg: &mut Config, shop: &mut Shop, row: &str) {
        let r = h.at(row, 0).unwrap_or_else(|| panic!("no {row}"));
        let at = egui::pos2(h.right - 40.0, r.center().y);
        h.click(at, &mut |ui| {
            shop_view(cfg, shop, false, ui);
        });
        frames(h, cfg, shop);
    }

    fn live(cs2: &str, league: &str) -> EventsStatus {
        EventsStatus {
            version: "9.9.9".into(),
            cs2: cs2.into(),
            league: league.into(),
            last_event: None,
            updated: now_secs(),
            ..Default::default()
        }
    }

    #[test]
    fn before_it_is_installed_there_is_only_an_install_button() {
        let mut h = Harness::new();
        let (mut cfg, mut shop) = (Config::default(), events_shop(false, None));
        frames(&mut h, &mut cfg, &mut shop);
        assert!(h.has("Game events"));
        assert!(h.has("Install…"));
        assert!(h.has("Version 9.9.9"));
        assert!(!h.has("Counter-Strike 2"));
        assert!(!h.has("Remove"));
        assert!(!h.has("Turn on game events?"));
    }

    #[test]
    fn installing_asks_first_and_not_now_changes_nothing() {
        let mut h = Harness::new();
        let (mut cfg, mut shop) = (Config::default(), events_shop(false, None));
        frames(&mut h, &mut cfg, &mut shop);
        click(&mut h, &mut cfg, &mut shop, "Install…");
        assert!(shop.asking);
        assert!(h.has("Turn on game events?"));
        assert!(h.has("Download and turn on"));
        click(&mut h, &mut cfg, &mut shop, "Not now");
        assert!(!shop.asking);
        assert!(!h.has("Turn on game events?"));
        assert!(!cfg.events.enabled);
        assert!(!shop.busy());
    }

    #[test]
    fn once_installed_the_options_appear() {
        let mut h = Harness::new();
        let mut cfg = Config::default();
        let mut shop = events_shop(true, Some(live("connected", "in-game")));
        cfg.events.enabled = true;
        frames(&mut h, &mut cfg, &mut shop);
        assert!(h.has("Remove"));
        assert!(h.has("Counter-Strike 2"));
        assert!(h.has("Connected to the game"));
        assert!(h.has("League of Legends"));
        assert!(h.has("In a match"));
        assert!(h.has("Save a clip at"));
        assert!(h.has("Clip length"));
        assert!(!h.has("Install…"));
    }

    #[test]
    fn the_status_lines_are_off_while_the_add_on_is_off() {
        let mut h = Harness::new();
        let mut cfg = Config::default();
        let mut shop = events_shop(true, Some(live("connected", "in-game")));
        frames(&mut h, &mut cfg, &mut shop);
        assert!(!h.has("Connected to the game"));
        assert!(h.has("Off"));
    }

    #[test]
    fn the_streak_and_the_clip_length_can_be_chosen() {
        let mut h = Harness::new();
        let mut cfg = Config::default();
        let mut shop = events_shop(true, None);
        cfg.events.enabled = true;
        frames(&mut h, &mut cfg, &mut shop);
        assert_eq!(cfg.events.min_kills, 2);
        click(&mut h, &mut cfg, &mut shop, "Triple");
        assert_eq!(cfg.events.min_kills, 3);
        click(&mut h, &mut cfg, &mut shop, "Any kill");
        assert_eq!(cfg.events.min_kills, 1);
        click(&mut h, &mut cfg, &mut shop, "30 s");
        assert_eq!(cfg.events.save_secs, 30);
        click(&mut h, &mut cfg, &mut shop, "1 min");
        assert_eq!(cfg.events.save_secs, 60);
        assert!(cfg.events.validate().is_ok());
    }

    #[test]
    fn every_game_has_a_row_with_its_own_status() {
        let mut h = Harness::new();
        let mut cfg = Config::default();
        cfg.events.enabled = true;
        let mut shop = events_shop(
            true,
            Some(EventsStatus {
                r6: "watching".into(),
                dota2: "not-found".into(),
                cs2: "connected".into(),
                league: "waiting".into(),
                updated: now_secs(),
                ..Default::default()
            }),
        );
        frames(&mut h, &mut cfg, &mut shop);
        for name in [
            "Rainbow Six Siege",
            "Counter-Strike 2",
            "Dota 2",
            "League of Legends",
        ] {
            assert!(h.has(name), "{name}");
        }
        assert!(h.has("Watching the kill feed"));
        assert!(h.has("Connected to the game"));
        assert!(h.has("Not found in your Steam folders"));
        assert!(h.has("Waiting for a match"));
    }

    #[test]
    fn each_game_and_test_mode_switch_on_their_own() {
        let mut h = Harness::new();
        let mut cfg = Config::default();
        cfg.events.enabled = true;
        cfg.events.r6 = false;
        let mut shop = events_shop(true, None);
        frames(&mut h, &mut cfg, &mut shop);
        assert!(h.has("Off"));
        assert!(!cfg.events.test_mode);
        switch(&mut h, &mut cfg, &mut shop, "Test mode");
        assert!(cfg.events.test_mode);
        switch(&mut h, &mut cfg, &mut shop, "Test mode");
        assert!(!cfg.events.test_mode);
        switch(&mut h, &mut cfg, &mut shop, "Rainbow Six Siege");
        assert!(cfg.events.r6);
    }

    #[test]
    fn automatic_updates_have_a_switch() {
        let mut h = Harness::new();
        let (mut cfg, mut shop) = (Config::default(), events_shop(false, None));
        frames(&mut h, &mut cfg, &mut shop);
        assert!(cfg.addons.auto_update);
        assert!(h.has("1 add-on to choose from"));
        switch(&mut h, &mut cfg, &mut shop, "Update add-ons automatically");
        assert!(!cfg.addons.auto_update);
    }

    #[test]
    fn each_card_shows_what_can_be_done() {
        let mut h = Harness::new();
        let mut cfg = Config::default();
        let mut shop = Shop::default();
        shop.pretend(
            vec![
                entry("voice", "Clip that", "1.0.0", ""),
                entry("roulette", "Clip roulette", "1.2.0", ""),
                entry("future", "Far future", "1.0.0", "99.0.0"),
            ],
            vec![
                (PathBuf::from("roulette"), manifest("roulette", "1.0.0")),
                (PathBuf::from("handmade"), manifest("handmade", "0.1.0")),
            ],
            None,
        );
        frames(&mut h, &mut cfg, &mut shop);
        assert!(h.has("Clip that"));
        assert!(h.has("Install"));
        assert!(h.has("About Clip that"));
        assert!(h.has("Update"));
        assert!(h.has("Version 1.0.0 installed. 1.2.0 is available"));
        assert!(h.has("Needs SimpleClip 99.0.0"));
        assert!(h.has("handmade"));
        assert!(h.has("Version 0.1.0"));
        assert!(h.at("Remove", 1).is_some());
        assert!(h.at("Remove", 2).is_none());
        assert!(h.has("3 add-ons to choose from"));
    }

    #[test]
    fn an_add_on_s_own_settings_are_drawn_and_saved_as_values() {
        let mut h = Harness::new();
        let mut cfg = Config::default();
        let mut shop = Shop::default();
        let mut m = manifest("voice", "1.0.0");
        m.background = true;
        m.settings = vec![
            Setting {
                key: "phrase".into(),
                label: "Phrase".into(),
                hint: "What to say".into(),
                kind: Kind::Choice {
                    options: vec!["clip that".into(), "save that".into()],
                    default: "clip that".into(),
                },
            },
            Setting {
                key: "beep".into(),
                label: "Beep".into(),
                hint: String::new(),
                kind: Kind::Toggle { default: true },
            },
            Setting {
                key: "secs".into(),
                label: "Length".into(),
                hint: String::new(),
                kind: Kind::Number {
                    min: 5,
                    max: 120,
                    default: 30,
                    unit: "s".into(),
                },
            },
        ];
        shop.pretend(
            vec![entry("voice", "Clip that", "1.0.0", "")],
            vec![(PathBuf::from("voice"), m)],
            None,
        );
        frames(&mut h, &mut cfg, &mut shop);
        for text in [
            "On",
            "Phrase",
            "What to say",
            "clip that",
            "Beep",
            "Length",
            "30 s",
        ] {
            assert!(h.has(text), "{text}");
        }
        click(&mut h, &mut cfg, &mut shop, "save that");
        assert_eq!(
            shop.values("voice").unwrap().get("phrase"),
            Some(&Value::from("save that"))
        );
        switch(&mut h, &mut cfg, &mut shop, "Beep");
        assert_eq!(
            shop.values("voice").unwrap().get("beep"),
            Some(&Value::Bool(false))
        );
        switch(&mut h, &mut cfg, &mut shop, "On");
        assert_eq!(
            shop.values("voice").unwrap().get("enabled"),
            Some(&Value::Bool(false))
        );
        let row = h.at("Length", 0).unwrap();
        let inside = egui::pos2(h.right - 100.0, row.center().y);
        h.click(inside, &mut |ui| {
            shop_view(&mut cfg, &mut shop, false, ui);
        });
        assert_eq!(shop.values("voice").unwrap().get("secs"), None);
        switch(&mut h, &mut cfg, &mut shop, "On");
        let far = egui::pos2(h.right, row.center().y);
        h.drag(inside, far, &mut |ui| {
            shop_view(&mut cfg, &mut shop, false, ui);
        });
        assert_eq!(
            shop.values("voice").unwrap().get("secs"),
            Some(&Value::from(120))
        );
    }

    fn keys_shop(on: bool) -> Shop {
        let mut shop = Shop::default();
        let mut m = manifest("keys", "1.0.0");
        m.title = "Key overlay".into();
        m.background = true;
        m.settings = vec![Setting {
            key: "where".into(),
            label: "Position".into(),
            hint: "Where it sits".into(),
            kind: Kind::Place {
                default: [0.3, 0.3],
                preview: "preview.png".into(),
            },
        }];
        shop.pretend(
            vec![entry("keys", "Key overlay", "1.0.0", "")],
            vec![(PathBuf::from("no-such-keys-folder"), m)],
            None,
        );
        shop.values_mut("keys")
            .insert("enabled".into(), Value::Bool(on));
        shop
    }

    fn place(shop: &Shop) -> Option<[f32; 2]> {
        shop.values("keys")?
            .get("where")
            .and_then(sc_core::store::place_of)
    }

    #[test]
    fn a_place_setting_shows_a_mini_screen_that_can_be_dragged() {
        let mut h = Harness::new();
        let mut cfg = Config::default();
        let mut shop = keys_shop(true);
        frames(&mut h, &mut cfg, &mut shop);
        for text in ["Position", "Where it sits", "Key overlay", "x 30%, y 30%"] {
            assert!(h.has(text), "{text}");
        }
        let at = h.at("Key overlay", 1).unwrap().center();
        h.drag(at, at + egui::vec2(-600.0, -600.0), &mut |ui| {
            shop_view(&mut cfg, &mut shop, false, ui);
        });
        frames(&mut h, &mut cfg, &mut shop);
        assert_eq!(place(&shop), Some([0.0, 0.0]));
        assert!(h.at("Top left", 1).is_some());
        click(&mut h, &mut cfg, &mut shop, "Bottom right");
        let s = crate::place::share(crate::place::BOX);
        let p = place(&shop).unwrap();
        assert!((p[0] - (1.0 - s[0])).abs() < 0.001 && (p[1] - (1.0 - s[1])).abs() < 0.001);
    }

    #[test]
    fn a_place_setting_does_nothing_while_the_add_on_is_off() {
        let mut h = Harness::new();
        let mut cfg = Config::default();
        let mut shop = keys_shop(false);
        frames(&mut h, &mut cfg, &mut shop);
        let at = h.at("Key overlay", 1).unwrap().center();
        h.drag(at, at + egui::vec2(-600.0, -600.0), &mut |ui| {
            shop_view(&mut cfg, &mut shop, false, ui);
        });
        click(&mut h, &mut cfg, &mut shop, "Top right");
        assert_eq!(place(&shop), None);
    }

    #[test]
    fn a_fresh_status_line_shows_under_the_title() {
        let mut h = Harness::new();
        let mut cfg = Config::default();
        let mut shop = Shop::default();
        shop.pretend(
            Vec::new(),
            vec![(PathBuf::from("voice"), manifest("voice", "1.0.0"))],
            None,
        );
        shop.pretend_status("voice", "Listening", now_secs());
        frames(&mut h, &mut cfg, &mut shop);
        assert!(h.has("Listening"));
        shop.pretend_status("voice", "Listening", now_secs() - 30);
        frames(&mut h, &mut cfg, &mut shop);
        assert!(!h.has("Listening"));
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;
    use crate::testkit::Harness;

    fn plan() -> crate::dupes::Plan {
        let item = |name: &str, mb: u64| crate::dupes::Item {
            path: std::path::PathBuf::from(format!("{name}.mp4")),
            bytes: mb * 1_048_576,
        };
        crate::dupes::plan(vec![
            item("sc-apex-20261026-193000", 52),
            item("sc-apex-20261026-193000-trim", 14),
            item("sc-apex-20261026-193000-trim-10mb", 9),
            item("sc-valorant-20261027-211500", 61),
            item("sc-valorant-20261027-211500-25mb", 24),
            item("sc-cs2-20261026-180000", 48),
            item("sc-cs2-20261026-180000-trim", 12),
        ])
    }

    #[test]
    fn the_duplicates_dialog_keeps_its_title_and_buttons_inside_the_window() {
        let found = plan();
        for height in [470.0, 640.0, 820.0] {
            let mut h = Harness::new().sized(1080.0, height);
            for _ in 0..4 {
                h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                    crate::screens::sheet::modal(ui.ctx(), "dupes-dialog", 600.0, |ui| {
                        dupes_body(ui, &found, &mut |ui, item, _, _, _| {
                            let w = ui.available_width();
                            ui.allocate_ui(vec2(w, 36.0), |ui| {
                                ui.label(item.path.display().to_string());
                            });
                        });
                    });
                });
            }
            let title = h
                .at("Remove duplicate clips?", 0)
                .expect("the title is drawn");
            let cancel = h.at("Cancel", 0).expect("the buttons are drawn");
            assert!(
                title.top() >= 0.0,
                "the title starts at {} at {height}",
                title.top()
            );
            assert!(
                cancel.bottom() <= height,
                "the buttons end at {} in a window {height} tall",
                cancel.bottom()
            );
        }
    }

    #[test]
    fn no_setting_is_drawn_over_another() {
        let mut w = crate::app::headless::Window::new("settings-fit");
        w.app.cfg.audio.mic_enabled = true;
        w.app.cfg.hotkeys.save = "CTRL+ALT+SHIFT+F10".into();
        w.app.cfg.hotkeys.extra = vec![ExtraHotkey {
            keys: "CTRL+ALT+SHIFT+F11".into(),
            ..Default::default()
        }];
        let mut h = Harness::new();
        for (window, inner) in [(1080.0, 828.0), (820.0, 568.0)] {
            for (tab, title, _) in TABS {
                if tab == Tab::Addons {
                    continue;
                }
                w.app.settings.tab = tab;
                h.size = vec2(window, 3000.0);
                for _ in 0..4 {
                    h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                        let page =
                            egui::Rect::from_min_size(egui::pos2(224.0, 20.0), vec2(inner, 2900.0));
                        let page = egui::UiBuilder::new().max_rect(page);
                        view(&mut w.app, &mut ui.new_child(page));
                    });
                }
                for (i, (text, a)) in h.texts.iter().enumerate() {
                    assert!(
                        a.left() >= 224.0 && a.right() <= 224.0 + inner,
                        "{title} at {window}: {text} runs off at {a:?}"
                    );
                    for (other, b) in &h.texts[i + 1..] {
                        assert!(
                            !a.shrink(1.0).intersects(b.shrink(1.0)),
                            "{title} at {window}: {text} is on top of {other}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_short_window_keeps_the_settings_rail_inside_its_height() {
        let mut h = Harness::new().sized(1000.0, 470.0);
        for _ in 0..3 {
            h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                rail(ui, 300.0, |ui| {
                    for (tab, label, _) in TABS {
                        rail_item(ui, label, false, tab_icon(tab));
                    }
                    rail_item(ui, "Setup guide", false, Icon::Star);
                });
            });
        }
        let bottom = h.at("Capture", 0).expect("the first tab is drawn").top() + 300.0;
        for (_, label, _) in TABS {
            if let Some(r) = h.at(label, 0) {
                assert!(
                    r.top() < bottom,
                    "{label} starts at {} below {bottom}",
                    r.top()
                );
            }
        }
        assert!(!h.has("Setup guide"));
    }
}
