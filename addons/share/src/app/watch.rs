//! Watching a vault clip without downloading it, with SimpleClip's player.
//! Only vault clips can be watched: a friend's clips are downloaded.

use super::player::{self, Player};
use super::vaultui::{self, After};
use super::{background, take, App, Slot};
use crate::data::Prefs;
use crate::look::theme::{self, icon, pal_ui};
use crate::look::widgets::{self, primary_button, quiet_button, small};
use crate::media::{self, Tag};
use crate::safe;
use crate::stream::{self, Relay};
use crate::vault::{Client, Entry};
use eframe::egui::{self, Color32, FontId, RichText};
use sc_ffmpeg::MediaInfo;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Seconds of video to have ready before playing, on a quick connection.
const START_WITH: f64 = 1.5;
/// Below this many seconds ready, playback stops to load more.
const RUN_LOW: f64 = 0.7;
/// Reading ahead when only what is coming up is wanted.
const AHEAD_LITTLE: u64 = 24 * 1024 * 1024;

struct Ready {
    relay: Option<Relay>,
    source: PathBuf,
    info: MediaInfo,
}

pub struct Watch {
    pub entry: Entry,
    opening: Option<Slot<Result<Ready, String>>>,
    player: Option<Player>,
    /// Kept for as long as the player reads through it.
    relay: Option<Relay>,
    local: bool,
    volume: f32,
    error: Option<String>,
    /// Should it be playing, as soon as enough is loaded?
    wants_play: bool,
    /// Waiting for more of the clip.
    loading: bool,
    /// When this wait began and how much had arrived by then, which gives the
    /// speed now. Time spent not fetching must not count against it.
    waiting_from: (Instant, u64),
    /// How many bytes beyond what is playing may be loaded.
    ahead: u64,
    /// The name of a new bookmark being typed.
    new_tag: Option<String>,
}

impl Watch {
    /// `path` is the clip's full path in the vault. With `local`, the copy on
    /// this PC is played and nothing is fetched.
    pub fn open(
        ctx: &egui::Context,
        entry: Entry,
        path: &str,
        client: Option<Client>,
        local: Option<PathBuf>,
        prefs: &Prefs,
    ) -> Self {
        let ahead = if prefs.load_all {
            stream::AHEAD_ALL
        } else {
            AHEAD_LITTLE
        };
        let path = path.to_string();
        let on_pc = local.is_some();
        let opening = background(ctx, move || {
            if !crate::decoder::present() {
                return Err(
                    "Watching needs SimpleClip's video files. Open Sharing from inside SimpleClip"
                        .to_string(),
                );
            }
            let (relay, source) = match (local, client) {
                (Some(file), _) => (None, file),
                (None, Some(client)) => {
                    let relay = Relay::start(client, &path, ahead)?;
                    let url = PathBuf::from(&relay.url);
                    (Some(relay), url)
                }
                (None, None) => return Err("not connected to the vault".into()),
            };
            let info = sc_ffmpeg::media_info(&source).map_err(|_| {
                "couldn't open this clip. The vault's server may need updating".to_string()
            })?;
            Ok(Ready {
                relay,
                source,
                info,
            })
        });
        Self {
            entry,
            opening: Some(opening),
            player: None,
            relay: None,
            local: on_pc,
            volume: prefs.volume.clamp(0.0, 1.5),
            error: None,
            wants_play: prefs.autoplay,
            loading: false,
            waiting_from: (Instant::now(), 0),
            ahead,
            new_tag: None,
        }
    }

    pub fn pause(&mut self) {
        self.wants_play = false;
        if let Some(p) = &mut self.player {
            if p.is_playing() {
                p.pause();
            }
        }
    }

    fn poll(&mut self) {
        match take(&mut self.opening) {
            Some(Ok(ready)) => {
                let mut player = Player::with_info(&ready.source, Ok(ready.info), 0.0);
                player.set_gain(self.volume);
                self.relay = ready.relay;
                // Reading the clip's details has already fetched a little.
                let had = self.relay.as_ref().map_or(0, Relay::received);
                self.waiting_from = (Instant::now(), had);
                self.loading = self.relay.is_some();
                // It shows the first picture and waits.
                if self.wants_play && !self.loading {
                    player.toggle();
                }
                self.player = Some(player);
            }
            Some(Err(e)) => self.error = Some(e),
            None => {}
        }
        if self.player.as_ref().is_some_and(Player::ended) && !self.loading {
            self.wants_play = false;
        }
    }

    /// Plays or pauses, as the button and space bar do.
    fn toggle(&mut self) {
        self.wants_play = !self.wants_play;
        if let Some(p) = &mut self.player {
            if !self.loading && p.is_playing() != self.wants_play {
                p.toggle();
            }
        }
    }

    /// The part of the clip loaded from where it is playing, as fractions.
    fn loaded(&self, now: f64, total: f64) -> Option<(f32, f32)> {
        let relay = self.relay.as_ref()?;
        let size = self.entry.size.max(1) as f64;
        let at = (now / total.max(0.1)).clamp(0.0, 1.0);
        let until = relay.loaded_from((at * size) as u64) as f64 / size;
        Some((at as f32, until.clamp(at, 1.0) as f32))
    }

    /// Holds playback while there is too little loaded to play smoothly, and
    /// starts it again once there is enough. Returns how far along the
    /// waiting is.
    fn buffer(&mut self) -> Option<f32> {
        let (now, total) = self.player.as_ref().map(|p| (p.position(), p.duration()))?;
        let (at, until) = self.loaded(now, total)?;
        let received = self.relay.as_ref().map_or(0, Relay::received);
        let (since, had) = self.waiting_from;
        let speed = received.saturating_sub(had) as f64 / since.elapsed().as_secs_f64().max(0.5);
        let left = (total - now).max(0.0);
        let ready = f64::from(until - at) * total;
        let all = until >= 0.999;
        if self.loading {
            let plays = self.entry.size as f64 / total.max(0.1);
            let need = seconds_needed(speed, plays, left, self.ahead);
            if all || ready >= need {
                self.loading = false;
                if let Some(p) = &mut self.player {
                    if self.wants_play && !p.is_playing() {
                        p.toggle();
                    }
                }
                return None;
            }
            return Some((ready / need.max(0.1)).clamp(0.0, 1.0) as f32);
        }
        if !all && ready < RUN_LOW.min(left) {
            if let Some(p) = &mut self.player {
                if p.is_playing() {
                    p.pause();
                }
            }
            self.loading = true;
            self.waiting_from = (Instant::now(), received);
            return Some(0.0);
        }
        None
    }
}

/// How much to load before playing, so it doesn't stop again soon. When the
/// connection is slower than the clip plays, `speed` and `plays` in bytes a
/// second, enough is loaded to cover the shortfall for the rest of it. It never
/// asks for more than may be read ahead, or the wait would not end.
fn seconds_needed(speed: f64, plays: f64, left: f64, ahead: u64) -> f64 {
    let plays = plays.max(1.0);
    let behind = (1.0 - speed / (plays * 1.15)).max(0.0);
    let room = ahead as f64 * 0.75 / plays;
    (behind * left).max(START_WITH).min(room).min(left)
}

fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A short message over the picture.
fn banner(ui: &egui::Ui, over: egui::Rect, text: &str) {
    let font = FontId::proportional(13.0);
    let words = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, Color32::WHITE);
    let back = egui::Rect::from_center_size(over.center(), words.size() + egui::vec2(28.0, 16.0));
    ui.painter().rect_filled(
        back,
        egui::Rounding::same(9.0),
        Color32::from_black_alpha(190),
    );
    ui.painter()
        .galley(back.min + egui::vec2(14.0, 8.0), words, Color32::WHITE);
}

/// Bookmarks as coloured pills, then the description.
pub fn tags_and_note(ui: &mut egui::Ui, tags: &[Tag], note: &str) {
    let p = pal_ui(ui);
    if !tags.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for tag in tags {
                let color = Color32::from_rgb(tag.color[0], tag.color[1], tag.color[2]);
                egui::Frame::none()
                    .fill(theme::mix(p.card, color, 0.4))
                    .rounding(12.0)
                    .inner_margin(egui::Margin::symmetric(10.0, 3.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new(&tag.name).size(12.5).color(p.text));
                    });
            }
        });
    }
    if !note.is_empty() {
        ui.add(egui::Label::new(RichText::new(note).size(13.5).color(p.text)).wrap());
    }
}

/// Bookmarks to put on or take off with one click or the number keys.
fn tag_bar(app: &mut App, ui: &mut egui::Ui, watch: &mut Watch) {
    let palette = vaultui::palette(app);
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        chosen = vaultui::tag_pills(ui, &palette, &watch.entry.meta.tags);
        let Some(name) = &mut watch.new_tag else {
            if quiet_button(ui, Some(icon::ADD), "New").clicked() {
                watch.new_tag = Some(String::new());
            }
            return;
        };
        let field = ui.add(
            egui::TextEdit::singleline(name)
                .hint_text(widgets::hint(ui, "New bookmark"))
                .char_limit(30)
                .desired_width(130.0),
        );
        if !field.lost_focus() {
            return field.request_focus();
        }
        let name = name.trim().to_string();
        if !name.is_empty() && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            let known = palette.iter().find(|t| t.name.eq_ignore_ascii_case(&name));
            chosen = Some(known.cloned().unwrap_or(Tag {
                name,
                color: media::COLORS[palette.len() % media::COLORS.len()],
            }));
        }
        watch.new_tag = None;
    });
    if !ui.ctx().wants_keyboard_input() {
        let typed = ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Text(t) => t.parse::<usize>().ok(),
                _ => None,
            })
        });
        if let Some(n) = typed.filter(|n| (1..=9).contains(n)) {
            chosen = palette.get(n - 1).cloned().or(chosen);
        }
    }
    if let Some(tag) = chosen {
        media::toggle_tag(&mut watch.entry.meta.tags, &tag);
        let (inside, meta) = (watch.entry.path.clone(), watch.entry.meta.clone());
        app.vault.set_meta(&inside, meta);
    }
}

/// A bar to click or drag along, with what is played filled in.
fn seek_bar(ui: &mut egui::Ui, part: f32, loaded: Option<f32>, width: f32) -> Option<f32> {
    let p = pal_ui(ui);
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(width, 18.0), egui::Sense::click_and_drag());
    let bar = egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width(), 5.0));
    ui.painter()
        .rect_filled(bar, egui::Rounding::same(2.5), p.card_hi);
    if let Some(loaded) = loaded {
        let mut have = bar;
        have.set_width(bar.width() * loaded.clamp(0.0, 1.0));
        let shade = theme::mix(p.card_hi, p.text, 0.3);
        ui.painter()
            .rect_filled(have, egui::Rounding::same(2.5), shade);
    }
    let mut done = bar;
    done.set_width(bar.width() * part.clamp(0.0, 1.0));
    ui.painter()
        .rect_filled(done, egui::Rounding::same(2.5), p.accent);
    ui.painter().circle_filled(
        egui::pos2(done.right(), bar.center().y),
        6.5,
        Color32::WHITE,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // Moves on a click or when a drag ends, not for every pixel on the way:
    // each move fetches from the vault.
    (resp.clicked() || resp.drag_stopped())
        .then(|| resp.interact_pointer_pos())
        .flatten()
        .map(|at| ((at.x - bar.left()) / bar.width()).clamp(0.0, 1.0))
}

pub fn sheet(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let Some(mut watch) = app.watch.take() else {
        return;
    };
    watch.poll();
    let waiting = watch.buffer();
    if waiting.is_some() || watch.opening.is_some() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    let broken = watch.relay.as_ref().is_some_and(Relay::broken);
    let p = pal_ui(ui);
    let e = watch.entry.clone();
    let game = if e.meta.game.is_empty() {
        media::game_of(&e.name)
    } else {
        e.meta.game.clone()
    };
    let title = if media::is_default_name(&e.name) {
        game
    } else {
        e.name
            .rsplit_once('.')
            .map_or(e.name.clone(), |(s, _)| s.to_string())
    };
    let (mut close, mut details, mut after) = (false, false, None);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .font(FontId::new(18.0, theme::semibold()))
                .color(p.text),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            close = quiet_button(ui, None, "Close").clicked();
        });
    });
    // Leaves room for the controls and what is written about the clip.
    let tallest = (ctx.screen_rect().height() - 376.0).clamp(180.0, 520.0);
    let typing = watch.new_tag.is_some();
    let (mut toggle, mut new_volume) = (false, None);
    let wants_play = watch.wants_play;
    let loaded = watch
        .player
        .as_ref()
        .and_then(|p| watch.loaded(p.position(), p.duration()));
    match &mut watch.player {
        Some(player) => {
            if let Some((rect, response)) = player.frame(ui, player::View::default(), tallest) {
                toggle |= response.clicked();
                if broken {
                    banner(
                        ui,
                        rect,
                        "The vault stopped answering. Close this and try again.",
                    );
                } else if let Some(part) = waiting {
                    let text = format!("Loading {}%", (part * 100.0) as u32);
                    banner(ui, rect, &text);
                }
            }
            let (space, back, forward) = ui.input(|i| {
                if typing {
                    return (false, false, false);
                }
                (
                    i.key_pressed(egui::Key::Space),
                    i.key_pressed(egui::Key::ArrowLeft),
                    i.key_pressed(egui::Key::ArrowRight),
                )
            });
            toggle |= space;
            if back || forward {
                player.seek(player.position() + if forward { 5.0 } else { -5.0 });
            }
            ui.horizontal(|ui| {
                // While it loads, the button shows what will happen after.
                let going = player.is_playing() || (waiting.is_some() && wants_play);
                let (glyph, fallback) = if going {
                    (icon::PAUSE, "Pause")
                } else {
                    (icon::PLAY, "Play")
                };
                toggle |= widgets::icon_button(ui, glyph, fallback, "Space", false).clicked();
                let (now, total) = (player.position(), player.duration());
                small(ui, format!("{} / {}", clock(now), clock(total)));
                let width = (ui.available_width() - 150.0).max(80.0);
                let part = (now / total.max(0.01)) as f32;
                if let Some(to) = seek_bar(ui, part, loaded.map(|l| l.1), width) {
                    player.seek(f64::from(to) * total);
                }
                ui.spacing_mut().slider_width = 90.0;
                ui.spacing_mut().interact_size.y = 18.0;
                let slider = egui::Slider::new(&mut watch.volume, 0.0..=1.5).show_value(false);
                let changed = ui.add(slider).on_hover_text("Volume");
                if changed.changed() {
                    player.set_gain(watch.volume);
                }
                // Kept for next time, once the knob is let go.
                if changed.drag_stopped() || (changed.changed() && !changed.dragged()) {
                    new_volume = Some(watch.volume);
                }
            });
        }
        None => {
            let width = ui.available_width();
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(width, tallest), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, egui::Rounding::same(10.0), Color32::BLACK);
            match &watch.error {
                Some(text) => {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        text,
                        FontId::proportional(13.0),
                        p.orange,
                    );
                }
                None => egui::Spinner::new().color(p.accent).paint_at(
                    ui,
                    egui::Rect::from_center_size(rect.center(), egui::vec2(28.0, 28.0)),
                ),
            }
        }
    }
    if toggle {
        watch.toggle();
    }
    if let Some(volume) = new_volume {
        app.settings.prefs.volume = volume;
        app.store();
    }
    let streamed = if watch.local {
        "Playing the copy already on this PC".to_string()
    } else {
        format!(
            "Streaming from the vault, nothing saved  \u{2022}  {}",
            safe::size_text(e.size)
        )
    };
    small(ui, format!("{streamed}  \u{2022}  added by {}", e.owner));
    if e.can_change {
        tag_bar(app, ui, &mut watch);
        tags_and_note(ui, &[], &e.meta.note);
    } else {
        tags_and_note(ui, &e.meta.tags, &e.meta.note);
    }
    ui.horizontal_wrapped(|ui| {
        details = primary_button(ui, Some(icon::TAG), "Details").clicked();
        if quiet_button(ui, Some(icon::SAVE), "Download").clicked() {
            after = Some(After::Keep);
        }
        if !e.name.to_ascii_lowercase().ends_with(".png") {
            if quiet_button(ui, Some(icon::CUT), "Trim and edit").clicked() {
                after = Some(After::Edit);
            }
            if quiet_button(ui, Some(icon::SHARE), "Compress for Discord").clicked() {
                after = Some(After::Compress);
            }
        }
        if quiet_button(ui, Some(icon::COPY), "Copy file").clicked() {
            after = Some(After::CopyFile);
        }
    });
    if !typing && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    let inside = e.path.clone();
    if close {
        return;
    }
    if details {
        app.vault.open_details(&inside);
        return;
    }
    if let Some(a) = after {
        // Opening it in SimpleClip's tools ends watching here.
        if a != After::Keep && a != After::CopyFile {
            app.with_clip(ctx, &inside, a);
            return;
        }
        app.with_clip(ctx, &inside, a);
    }
    app.watch = Some(watch);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_connection_loads_more_before_playing() {
        let all = stream::AHEAD_ALL;
        assert_eq!(seconds_needed(10e6, 1e6, 60.0, all), START_WITH);
        let half = seconds_needed(0.575e6, 1e6, 60.0, all);
        assert!((half - 30.0).abs() < 0.1, "{half}");
        assert!(seconds_needed(0.0, 1e6, 60.0, all) >= 59.9);
        assert_eq!(seconds_needed(10e6, 1e6, 1.0, all), 1.0);
    }

    #[test]
    fn a_wait_never_asks_for_more_than_may_be_read_ahead() {
        let got = seconds_needed(0.0, 1e6, 600.0, AHEAD_LITTLE);
        assert!(got * 1e6 < AHEAD_LITTLE as f64, "{got}");
    }
}
