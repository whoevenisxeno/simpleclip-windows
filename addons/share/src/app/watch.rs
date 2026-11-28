//! Watching a vault clip without downloading it, with SimpleClip's player.
//! Only vault clips can be watched: a friend's clips are downloaded.

use super::player::{self, Player};
use super::vaultui::After;
use super::{background, take, App, Slot};
use crate::look::theme::{self, icon, pal_ui};
use crate::look::widgets::{self, primary_button, quiet_button, small};
use crate::media::{self, Tag};
use crate::safe;
use crate::stream::Relay;
use crate::vault::{Client, Entry};
use eframe::egui::{self, Color32, FontId, RichText};
use sc_ffmpeg::MediaInfo;
use std::path::PathBuf;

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
}

/// FFmpeg comes with SimpleClip. Asking for it before it is there would end
/// the add-on, so its presence is checked first.
fn decoder_present() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::System::LibraryLoader::LoadLibraryW;
    let names = option_env!("SC_FFMPEG_DLLS").unwrap_or_default();
    names
        .split(';')
        .filter(|n| n.starts_with("avformat") || n.starts_with("avcodec"))
        .all(|name| {
            let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.is_ok()
        })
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
    ) -> Self {
        let path = path.to_string();
        let on_pc = local.is_some();
        let opening = background(ctx, move || {
            if !decoder_present() {
                return Err(
                    "Watching needs SimpleClip's video files. Open Sharing from inside SimpleClip"
                        .to_string(),
                );
            }
            let (relay, source) = match (local, client) {
                (Some(file), _) => (None, file),
                (None, Some(client)) => {
                    let relay = Relay::start(client, &path)?;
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
            volume: 1.0,
            error: None,
        }
    }

    pub fn pause(&mut self) {
        if let Some(p) = &mut self.player {
            if p.is_playing() {
                p.pause();
            }
        }
    }

    fn poll(&mut self) {
        match take(&mut self.opening) {
            Some(Ok(ready)) => {
                let mut player = Player::with_info(&ready.source, Ok(ready.info));
                player.set_gain(self.volume);
                self.relay = ready.relay;
                self.player = Some(player);
            }
            Some(Err(e)) => self.error = Some(e),
            None => {}
        }
    }
}

fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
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

/// A bar to click or drag along, with what is played filled in.
fn seek_bar(ui: &mut egui::Ui, part: f32, width: f32) -> Option<f32> {
    let p = pal_ui(ui);
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(width, 18.0), egui::Sense::click_and_drag());
    let bar = egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width(), 5.0));
    ui.painter()
        .rect_filled(bar, egui::Rounding::same(2.5), p.card_hi);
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
    let tallest = (ctx.screen_rect().height() - 340.0).clamp(180.0, 520.0);
    match &mut watch.player {
        Some(player) => {
            if let Some((_, response)) = player.frame(ui, player::View::default(), tallest) {
                if response.clicked() {
                    player.toggle();
                }
            }
            let (space, back, forward) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::Space),
                    i.key_pressed(egui::Key::ArrowLeft),
                    i.key_pressed(egui::Key::ArrowRight),
                )
            });
            if space {
                player.toggle();
            }
            if back || forward {
                player.seek(player.position() + if forward { 5.0 } else { -5.0 });
            }
            ui.horizontal(|ui| {
                let (glyph, fallback) = if player.is_playing() {
                    (icon::PAUSE, "Pause")
                } else {
                    (icon::PLAY, "Play")
                };
                if widgets::icon_button(ui, glyph, fallback, "Space", false).clicked() {
                    player.toggle();
                }
                let (now, total) = (player.position(), player.duration());
                small(ui, format!("{} / {}", clock(now), clock(total)));
                let width = (ui.available_width() - 150.0).max(80.0);
                if let Some(part) = seek_bar(ui, (now / total.max(0.01)) as f32, width) {
                    player.seek(f64::from(part) * total);
                }
                ui.spacing_mut().slider_width = 90.0;
                ui.spacing_mut().interact_size.y = 18.0;
                let slider = egui::Slider::new(&mut watch.volume, 0.0..=1.5).show_value(false);
                if ui.add(slider).on_hover_text("Volume").changed() {
                    player.set_gain(watch.volume);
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
    let streamed = if watch.local {
        "Playing the copy already on this PC".to_string()
    } else {
        format!(
            "Streaming from the vault, nothing saved  \u{2022}  {}",
            safe::size_text(e.size)
        )
    };
    small(ui, format!("{streamed}  \u{2022}  added by {}", e.owner));
    tags_and_note(ui, &e.meta.tags, &e.meta.note);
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
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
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
