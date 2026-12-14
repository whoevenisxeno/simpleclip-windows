use crate::app::{ScApp, Screen, ToastKind};
use crate::daemon::Link;
use crate::theme::{self, icon, pal_ui};
use crate::widgets;
use egui::{pos2, vec2, Align, Align2, FontId, Layout, RichText, Sense, Stroke, Ui};
use sc_core::capture::CaptureState;
use sc_core::ipc::{Request, Response, StatusReport};

pub fn view(app: &mut ScApp, ui: &mut Ui) {
    match app.link.clone() {
        Link::Disconnected => offline(app, ui),
        Link::Connected(s) => online(app, ui, &s),
    }
}

fn offline(app: &mut ScApp, ui: &mut Ui) {
    let _ = app;
    let p = pal_ui(ui);
    widgets::page_title(ui, "Home", None);
    widgets::card(ui, |ui| {
        ui.add_space(18.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("SimpleClip isn’t running")
                    .font(FontId::new(16.0, theme::semibold()))
                    .color(p.text),
            );
            ui.add_space(4.0);
            widgets::secondary(
                ui,
                "The background service keeps your replay buffer. Start it to begin.",
            );
            ui.add_space(14.0);
            if widgets::primary_button(ui, Some(icon::PLAY), "Start SimpleClip").clicked() {
                crate::daemon::spawn_daemon();
            }
        });
        ui.add_space(18.0);
    });
}

fn online(app: &mut ScApp, ui: &mut Ui, s: &StatusReport) {
    let top = ui.cursor().top();
    let paused = s.state == CaptureState::Paused;

    header(app, ui, paused, s.waiting);
    storage_warning(app, ui);
    hero(app, ui, s, paused);
    ui.add_space(22.0);
    specs(app, ui, s);
    ui.add_space(22.0);
    recent(app, ui);
    #[cfg(windows)]
    addon_buttons(app, ui);
    let used = ui.cursor().top() - top;
    ui.add_space(fold_gap(ui.clip_rect().height(), used));
    insights(app, ui);
}

fn header(app: &ScApp, ui: &mut Ui, paused: bool, waiting: bool) {
    let p = pal_ui(ui);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(if paused {
                "Paused"
            } else if waiting {
                "Waiting for a game"
            } else {
                "You’re covered"
            })
            .font(FontId::new(28.0, theme::semibold()))
            .color(p.text),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !app.cfg.hotkeys.save.is_empty() {
                ui.label(
                    RichText::new("saves from any game")
                        .size(13.0)
                        .color(p.text_2),
                );
                ui.add_space(4.0);
                widgets::keycaps_rtl(ui, &app.cfg.hotkeys.save);
            }
        });
    });
    ui.add_space(14.0);
}

fn storage_warning(app: &mut ScApp, ui: &mut Ui) {
    let limit = app.cfg.save.warn_at_gb;
    let used = crate::screens::gallery::own_bytes(app);
    // "Not now" lasts until the app is closed.
    let hush = egui::Id::new("storage-warning-hushed");
    let hushed = ui.data(|d| d.get_temp::<bool>(hush).unwrap_or(false));
    if hushed || !crate::screens::gallery::over_limit(used, limit) {
        return;
    }
    let p = pal_ui(ui);
    widgets::card(ui, |ui| {
        ui.label(
            RichText::new(format!(
                "Your clips take up {}, past your {limit} GB warning",
                crate::screens::gallery::size_label(used)
            ))
            .font(FontId::new(15.0, theme::semibold()))
            .color(p.text),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if widgets::quiet_button(ui, None, "Look through clips").clicked() {
                app.goto(Screen::Gallery);
            }
            if widgets::quiet_button(ui, None, "Change the limit").clicked() {
                crate::screens::settings::open_storage(app);
            }
            if widgets::quiet_button(ui, None, "Not now").clicked() {
                ui.data_mut(|d| d.insert_temp(hush, true));
            }
        });
    });
    ui.add_space(14.0);
}

pub const PEEK: f32 = 84.0;

pub fn fold_gap(view: f32, used: f32) -> f32 {
    (view - 20.0 - used - PEEK).max(36.0)
}

fn insights(app: &mut ScApp, ui: &mut Ui) {
    let p = pal_ui(ui);
    let st = crate::screens::gallery::stats(app);
    let head = ui.horizontal(|ui| {
        ui.label(
            RichText::new("Your stats")
                .font(FontId::new(16.0, theme::semibold()))
                .color(p.text),
        );
        if let Some(d) = st.since {
            ui.label(
                RichText::new(format!("since {}", crate::stats::date_label(d)))
                    .size(13.0)
                    .color(p.text_3),
            );
        }
    });
    let low = ui.clip_rect().bottom() - head.response.rect.top() < PEEK + 40.0;
    let a = ui
        .ctx()
        .animate_bool_with_time(ui.id().with("stats-peek"), low, 0.25);
    if a > 0.01 {
        ui.painter().text(
            pos2(ui.max_rect().right(), head.response.rect.center().y),
            Align2::RIGHT_CENTER,
            "Scroll down for more",
            FontId::new(12.5, egui::FontFamily::Proportional),
            p.accent.linear_multiply(a),
        );
    }
    ui.add_space(8.0);
    if st.clips + st.shots + st.edited + st.compressed == 0 {
        widgets::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(10.0);
                widgets::secondary(ui, "Your stats fill in as you save clips.");
                ui.add_space(10.0);
            });
        });
        return;
    }
    let size = crate::screens::gallery::size_label;
    let gap = 12.0;
    let w = ((ui.available_width() - gap * 3.0) / 4.0).floor();
    let plural = |n: usize, one: &str, many: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {many}")
        }
    };
    let row = |ui: &mut Ui, tiles: [(&str, String, String); 4]| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (l, v, sub) in tiles {
                big_tile(ui, w, l, &v, &sub);
            }
        });
    };
    row(
        ui,
        [
            (
                "Clips saved",
                st.clips.to_string(),
                format!("{} today", st.today),
            ),
            (
                "Screenshots",
                st.shots.to_string(),
                "PNG files in your folder".into(),
            ),
            (
                "Space used",
                size(st.bytes),
                format!("about {} a clip", size(st.avg_bytes())),
            ),
            (
                "Day streak",
                plural(st.streak as usize, "day", "days"),
                format!("best {}", plural(st.best_streak as usize, "day", "days")),
            ),
        ],
    );
    ui.add_space(gap);
    let half = ((ui.available_width() - gap) / 2.0).floor();
    let when = st
        .hour
        .map(crate::stats::hour_label)
        .and_then(|l| {
            l.split_once(", ")
                .map(|(a, b)| (a.to_string(), b.to_string()))
        })
        .unwrap_or_else(|| ("\u{2013}".into(), String::new()));
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        panel(ui, half, "Last 14 days", |ui| days_chart(ui, &st.days));
        panel(ui, half, "Top games", |ui| games_chart(ui, &st.games));
    });
    ui.add_space(gap);
    row(
        ui,
        [
            (
                "This week",
                st.week.to_string(),
                "clips in the last 7 days".into(),
            ),
            (
                "Busiest day",
                st.busiest
                    .map(|b| plural(b.1, "clip", "clips"))
                    .unwrap_or_else(|| "\u{2013}".into()),
                st.busiest
                    .map(|b| crate::stats::short_date(b.0))
                    .unwrap_or_default(),
            ),
            ("You usually clip", when.0, when.1),
            (
                "Edited",
                (st.edited + st.compressed).to_string(),
                format!("{} trimmed, {} compressed", st.edited, st.compressed),
            ),
        ],
    );
    ui.add_space(gap);
    let games = st.games.iter().filter(|g| g.0 != "Everything else").count();
    widgets::card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let bits = [
                plural(st.clips + st.edited + st.compressed, "video", "videos"),
                plural(games, "game", "games"),
                plural(st.marked, "bookmarked clip", "bookmarked clips"),
                format!("{} on disk", size(st.bytes)),
            ];
            for (i, b) in bits.iter().enumerate() {
                if i > 0 {
                    ui.label(RichText::new("\u{00B7}").color(p.text_3));
                }
                ui.label(RichText::new(b).size(13.0).color(p.text_2));
            }
        });
    });
}

fn big_tile(ui: &mut Ui, w: f32, label: &str, value: &str, sub: &str) {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(p.card)
        .rounding(egui::Rounding::same(theme::radius::TILE))
        .stroke(Stroke::new(1.0_f32, p.line))
        .inner_margin(egui::Margin::symmetric(14.0, 12.0))
        .show(ui, |ui| {
            ui.set_width(w - 28.0 - 2.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    RichText::new(label)
                        .font(FontId::new(11.5, egui::FontFamily::Proportional))
                        .color(p.text_3),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(value)
                            .font(FontId::new(22.0, theme::semibold()))
                            .color(p.text),
                    )
                    .truncate(),
                );
                ui.add(egui::Label::new(RichText::new(sub).size(12.0).color(p.text_2)).truncate());
            });
        });
}

fn panel(ui: &mut Ui, w: f32, title: &str, body: impl FnOnce(&mut Ui)) {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(p.card)
        .rounding(egui::Rounding::same(theme::radius::TILE))
        .stroke(Stroke::new(1.0_f32, p.line))
        .inner_margin(egui::Margin::symmetric(16.0, 14.0))
        .show(ui, |ui| {
            ui.set_width(w - 32.0 - 2.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(title)
                        .font(FontId::new(11.5, egui::FontFamily::Proportional))
                        .color(p.text_3),
                );
                ui.add_space(10.0);
                body(ui);
            });
        });
}

fn days_chart(ui: &mut Ui, days: &[(time::Date, usize)]) {
    let p = pal_ui(ui);
    let h = 120.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let base = rect.bottom() - 18.0;
    let max = days.iter().map(|d| d.1).max().unwrap_or(0).max(1) as f32;
    let n = days.len().max(1) as f32;
    let slot = rect.width() / n;
    let bw = (slot - 2.0).clamp(4.0, 22.0);
    ui.painter().line_segment(
        [pos2(rect.left(), base), pos2(rect.right(), base)],
        Stroke::new(1.0_f32, p.line),
    );
    for (i, (d, c)) in days.iter().enumerate() {
        let cx = rect.left() + slot * (i as f32 + 0.5);
        let col = egui::Rect::from_min_max(
            pos2(rect.left() + slot * i as f32, rect.top()),
            pos2(rect.left() + slot * (i as f32 + 1.0), base),
        );
        let resp = ui.interact(col, ui.id().with(("stats-day", i)), Sense::hover());
        let hot = resp.hovered();
        if *c > 0 {
            let bh = ((base - rect.top() - 14.0) * (*c as f32 / max)).max(3.0);
            let r =
                egui::Rect::from_min_max(pos2(cx - bw / 2.0, base - bh), pos2(cx + bw / 2.0, base));
            let fill = if hot {
                p.accent
            } else {
                p.accent.linear_multiply(0.8)
            };
            ui.painter().rect_filled(
                r,
                egui::Rounding {
                    nw: 4.0,
                    ne: 4.0,
                    sw: 0.0,
                    se: 0.0,
                },
                fill,
            );
        }
        if i == 0 || i + 1 == days.len() {
            ui.painter().text(
                pos2(cx, base + 10.0),
                Align2::CENTER_CENTER,
                if i + 1 == days.len() {
                    "Today".to_string()
                } else {
                    format!("{}", d.day())
                },
                FontId::new(11.0, egui::FontFamily::Proportional),
                p.text_3,
            );
        }
        if hot {
            ui.painter()
                .rect_filled(col, 4.0, p.text_3.linear_multiply(0.08));
            resp.on_hover_text(format!(
                "{} \u{00B7} {}",
                crate::stats::short_date(*d),
                if *c == 1 {
                    "1 clip".to_string()
                } else {
                    format!("{c} clips")
                }
            ));
        }
    }
}

fn games_chart(ui: &mut Ui, games: &[(String, usize)]) {
    let p = pal_ui(ui);
    let max = games.iter().map(|g| g.1).max().unwrap_or(0).max(1) as f32;
    let rows = 5.0;
    let lh = 120.0 / rows;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 120.0), Sense::hover());
    if games.is_empty() {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            "No clips yet",
            FontId::new(13.0, egui::FontFamily::Proportional),
            p.text_3,
        );
        return;
    }
    let name_w = (rect.width() * 0.34).min(120.0);
    let count_w = 34.0;
    let track = rect.width() - name_w - count_w - 8.0;
    for (i, (g, n)) in games.iter().enumerate() {
        let y = rect.top() + lh * (i as f32 + 0.5);
        let name = ui.painter().layout_no_wrap(
            g.clone(),
            FontId::new(12.5, egui::FontFamily::Proportional),
            p.text_2,
        );
        let shown = if name.size().x > name_w - 6.0 {
            let mut s: String = g.chars().take(10).collect();
            s.push('\u{2026}');
            s
        } else {
            g.clone()
        };
        ui.painter().text(
            pos2(rect.left(), y),
            Align2::LEFT_CENTER,
            shown,
            FontId::new(12.5, egui::FontFamily::Proportional),
            p.text_2,
        );
        let x0 = rect.left() + name_w;
        let bw = (track * (*n as f32 / max)).max(4.0);
        ui.painter().rect_filled(
            egui::Rect::from_min_max(pos2(x0, y - 6.0), pos2(x0 + bw, y + 6.0)),
            egui::Rounding {
                nw: 0.0,
                sw: 0.0,
                ne: 4.0,
                se: 4.0,
            },
            p.accent.linear_multiply(0.8),
        );
        ui.painter().text(
            pos2(x0 + bw + 8.0, y),
            Align2::LEFT_CENTER,
            n.to_string(),
            FontId::new(12.5, theme::semibold()),
            p.text,
        );
    }
}

/// How full the buffer is, and the three things you can do with it.
fn hero(app: &mut ScApp, ui: &mut Ui, s: &StatusReport, paused: bool) {
    let p = pal_ui(ui);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 34.0;
        ring(ui, s.buffer_fill, s.buffer_secs, paused, s.waiting);

        ui.vertical(|ui| {
            let ready = (s.buffer_fill.clamp(0.0, 1.0) * s.buffer_secs as f32).round() as u32;
            ui.add_space(((RING - 118.0) / 2.0).max(0.0));
            ui.label(
                RichText::new("Save what just happened")
                    .font(FontId::new(22.0, theme::semibold()))
                    .color(p.text),
            );
            let line = if paused && ready > 0 {
                format!(
                    "Nothing new is being kept, but the {ready} seconds from before you paused \
can still be saved."
                )
            } else if paused {
                "Nothing new is being kept. Resume to go on.".to_string()
            } else if s.waiting {
                "Recording starts by itself when a game opens.".to_string()
            } else if ready >= s.buffer_secs {
                format!("The last {ready} seconds of your screen are ready to keep.")
            } else {
                format!("Filling up to {} seconds.", s.buffer_secs)
            };
            ui.add(egui::Label::new(RichText::new(line).size(13.0).color(p.text_2)).wrap());
            ui.add_space(14.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                use widgets::Tone;
                if widgets::sized_button(ui, Tone::Primary, Some(icon::SAVE), "Save clip", 46.0)
                    .clicked()
                {
                    send(app, Request::Save { last_secs: None });
                }
                if widgets::sized_button(ui, Tone::Quiet, Some(icon::CAMERA), "", 46.0)
                    .on_hover_text("Take a screenshot")
                    .clicked()
                {
                    send(app, Request::Screenshot);
                }
                let (g, l, r, tone) = if paused {
                    (icon::PLAY, "Resume", Request::Resume, Tone::Strong)
                } else {
                    (icon::PAUSE, "Pause", Request::Pause, Tone::Quiet)
                };
                if widgets::sized_button(ui, tone, Some(g), l, 46.0).clicked() {
                    send(app, r);
                }
            });
        });
    });
}

const RING: f32 = 196.0;

/// The buffer as a dial: it only redraws when the amount changes, so it costs
/// next to nothing.
fn ring(ui: &mut Ui, fill: f32, secs: u32, paused: bool, waiting: bool) {
    let p = pal_ui(ui);
    let fill = fill.clamp(0.0, 1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(RING, RING), Sense::hover());
    let c = rect.center();
    let r = RING / 2.0 - 18.0;
    let w = 11.0;
    let at = |radius: f32, a: f32| pos2(c.x + radius * a.cos(), c.y + radius * a.sin());
    let start = -std::f32::consts::FRAC_PI_2;
    let t = ui
        .ctx()
        .animate_value_with_time(ui.id().with("ring"), fill, 0.4);
    for i in 0..60 {
        let a = start + std::f32::consts::TAU * (i as f32 / 60.0);
        let out = if i % 5 == 0 { 11.0 } else { 9.0 };
        let on = (i as f32 / 60.0) < t;
        ui.painter().line_segment(
            [at(r + w / 2.0 + 5.0, a), at(r + w / 2.0 + out, a)],
            Stroke::new(
                1.4_f32,
                if on {
                    p.text_3
                } else {
                    p.text_3.linear_multiply(0.35)
                },
            ),
        );
    }
    ui.painter().circle_stroke(c, r, Stroke::new(w, p.card_hi));
    let color = if paused || waiting {
        p.orange
    } else {
        p.accent
    };
    if t > 0.003 {
        let n = ((t * 120.0) as usize).max(2);
        let end = start + std::f32::consts::TAU * t;
        let points = (0..=n)
            .map(|i| at(r, start + (end - start) * (i as f32 / n as f32)))
            .collect();
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(w, color)));
        for a in [start, end] {
            ui.painter().circle_filled(at(r, a), w / 2.0, color);
        }
    }
    let ready = (fill * secs as f32).round() as u32;
    ui.painter().text(
        pos2(c.x, c.y - 8.0),
        Align2::CENTER_CENTER,
        crate::lengths::label(ready as f64),
        FontId::new(40.0, theme::semibold()),
        if paused || waiting { p.text_3 } else { p.text },
    );
    ui.painter().text(
        pos2(c.x, c.y + 24.0),
        Align2::CENTER_CENTER,
        if paused {
            "Paused".to_string()
        } else if waiting {
            "Resting".to_string()
        } else {
            format!("{:.0}% buffered", fill * 100.0)
        },
        FontId::new(12.0, egui::FontFamily::Proportional),
        p.text_2,
    );
}

/// What is being recorded, as one ruled strip.
fn specs(app: &ScApp, ui: &mut Ui, s: &StatusReport) {
    let p = pal_ui(ui);
    let enc = s
        .encoder
        .map(|e| match format!("{e:?}").as_str() {
            "Amf" => "AMD AMF".to_string(),
            "Nvenc" => "NVIDIA NVENC".to_string(),
            "Qsv" => "Intel QuickSync".to_string(),
            "Vaapi" => "VA-API".to_string(),
            other => other.to_string(),
        })
        .unwrap_or_else(|| "\u{2013}".into());
    let display = s
        .monitor
        .as_ref()
        .map(|m| {
            format!(
                "{}\u{00D7}{} at {} fps",
                m.width, m.height, app.cfg.capture.target_fps
            )
        })
        .unwrap_or_else(|| "\u{2013}".into());
    let audio = match (
        app.cfg.audio.desktop_enabled,
        cfg!(windows) && app.cfg.audio.mic_enabled,
    ) {
        (true, true) => "System and mic",
        (true, false) => "System sound",
        (false, true) => "Microphone",
        (false, false) => "Off",
    };
    let cells = [
        ("Encoder", enc),
        ("Display", display),
        ("Audio", audio.to_string()),
        (
            "Quality",
            match app.cfg.encode.codec {
                sc_core::encode::Codec::Hevc => format!(
                    "{:.1} Mbps HEVC",
                    app.cfg.encode.video_kbps() as f32 / 1000.0
                ),
                _ => format!("{} Mbps", app.cfg.encode.bitrate_kbps / 1000),
            },
        ),
    ];
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::hover());
    let line = Stroke::new(1.0_f32, p.line);
    for y in [rect.top(), rect.bottom()] {
        ui.painter()
            .line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], line);
    }
    let w = rect.width() / cells.len() as f32;
    for (i, (label, value)) in cells.into_iter().enumerate() {
        let x = rect.left() + w * i as f32;
        if i > 0 {
            ui.painter()
                .line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], line);
        }
        let left = if i == 0 { x } else { x + 16.0 };
        let cell = ui.painter().with_clip_rect(egui::Rect::from_min_max(
            pos2(x, rect.top()),
            pos2(x + w - 6.0, rect.bottom()),
        ));
        cell.text(
            pos2(left, rect.top() + 21.0),
            Align2::LEFT_CENTER,
            label,
            FontId::new(11.5, egui::FontFamily::Proportional),
            p.text_3,
        );
        cell.text(
            pos2(left, rect.top() + 41.0),
            Align2::LEFT_CENTER,
            value,
            FontId::new(13.0, theme::semibold()),
            p.text,
        );
    }
}

fn recent(app: &mut ScApp, ui: &mut Ui) {
    let p = pal_ui(ui);
    let clips = crate::screens::gallery::recent_clips(app, 4);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Recent clips")
                .font(FontId::new(16.0, theme::semibold()))
                .color(p.text),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(
                    egui::Label::new(RichText::new("See all").size(13.0).color(p.text_2))
                        .sense(Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                app.goto(Screen::Gallery);
            }
        });
    });
    ui.add_space(6.0);
    if clips.is_empty() {
        widgets::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(10.0);
                widgets::secondary(ui, "Nothing saved yet. Your first clip will show up here.");
                ui.add_space(10.0);
            });
        });
        return;
    }
    let gap = 12.0;
    let w = ((ui.available_width() - gap * 3.0) / 4.0).floor();
    let h = (w * 9.0 / 16.0).round();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for clip in clips {
            ui.vertical(|ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing.y = 6.0;
                let resp = crate::screens::gallery::preview(app, ui, &clip, vec2(w, h));
                if resp.clicked() {
                    crate::screens::gallery::play(app, &clip.path);
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(crate::screens::gallery::recent_title(&clip))
                            .font(FontId::new(13.0, theme::semibold()))
                            .color(p.text),
                    )
                    .truncate(),
                );
                ui.label(
                    RichText::new(crate::screens::gallery::ago(clip.modified))
                        .size(12.0)
                        .color(p.text_2),
                );
            });
        }
    });
}

fn send(app: &mut ScApp, req: Request) {
    match crate::daemon::request(req) {
        Ok(Response::Saved { .. }) => {
            app.gallery.rescan();
        }
        Ok(Response::Error { message }) => app.toast(message, ToastKind::Warn),
        Ok(_) => {}
        Err(e) => app.toast(e.to_string(), ToastKind::Error),
    }
}

#[cfg(windows)]
pub fn addon_replies(app: &mut ScApp) {
    use crate::addon::Reply;
    app.settings.addon.refresh();
    let Some((reply, job)) = app.settings.addon.answer() else {
        return;
    };
    // A button that feeds an add-on's page takes you to the page.
    let paged = app
        .settings
        .addon
        .pages()
        .iter()
        .any(|p| p.addon == job.addon);
    if paged && !matches!(reply, Reply::Error(_)) {
        app.sheet.open = None;
        if !matches!(app.screen, crate::app::Screen::Addon(_)) {
            app.back_to = Some(app.screen.clone());
        }
        app.goto(crate::app::Screen::Addon(job.addon.clone()));
    }
    match reply {
        Reply::Open(path)
            if path.is_file()
                && job.clip.is_none()
                && app.screen == crate::app::Screen::Gallery
                && app
                    .settings
                    .addon
                    .buttons_at("clips")
                    .iter()
                    .any(|h| job.is(h)) =>
        {
            crate::screens::gallery::spotlight(app, &path);
        }
        Reply::Open(path) if path.is_file() => {
            if job.clip.is_some() {
                app.gallery.rescan();
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                app.toast(format!("Saved {name}"), ToastKind::Ok);
            }
            crate::screens::gallery::play(app, &path);
        }
        Reply::Open(_) => app.toast("That clip is no longer there", ToastKind::Warn),
        Reply::Toast(t) => app.toast(t, ToastKind::Ok),
        Reply::Error(e) => app.toast(e, ToastKind::Warn),
        Reply::Quiet | Reply::Offer => {}
    }
}

fn addon_buttons(app: &mut ScApp, ui: &mut Ui) {
    addon_replies(app);
    let list = app.settings.addon.home_buttons();
    if list.is_empty() {
        return;
    }
    let busy = app.settings.addon.pressing();
    let mut hit = None;
    ui.add_space(14.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        ui.add_enabled_ui(!busy, |ui| {
            for (i, h) in list.iter().enumerate() {
                let glyph = crate::addon::glyph(&h.button.icon);
                let mut r = widgets::quiet_button(ui, Some(glyph), &h.button.label);
                if !h.button.hint.is_empty() {
                    r = r.on_hover_text(&h.button.hint);
                }
                if r.clicked() {
                    hit = Some(i);
                }
            }
        });
    });
    if let Some(h) = hit.and_then(|i| list.get(i)) {
        crate::screens::sheet::start_addon(app, h, None, ui.ctx());
    }
}

#[cfg(test)]
mod fold_tests {
    use super::*;

    #[test]
    fn stats_peek_above_the_bottom_edge() {
        let (view, used) = (800.0, 520.0);
        let top = 20.0 + used + fold_gap(view, used);
        assert_eq!(view - top, PEEK);
    }

    #[test]
    fn short_windows_keep_a_normal_gap() {
        assert_eq!(fold_gap(470.0, 600.0), 36.0);
    }
}
