//! Sheets that open over the page: the questions that must be answered before
//! anything risky happens, the send sheet and a vault clip's details.

use super::hosting::Way;
use super::{vaultui, App};
use crate::look::theme::{self, icon, pal, pal_ui};
use crate::look::widgets;
use crate::look::widgets::{
    button_if, primary_button, quiet_button, small, warning as warn_box, Tone,
};
use crate::p2p::Peer;
use crate::shrink;
use crate::{notice, safe, tunnel, wire};
use eframe::egui::{self, FontId, RichText};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Buttons that let someone in wake up after this long, so a click meant for
/// something else can't answer by accident.
const THINK: Duration = Duration::from_millis(1500);

/// Which question is on screen, and since when. Waiting in a queue does not
/// count: a question that has just replaced another must not take the second
/// click meant for the first one.
#[derive(Default)]
pub struct Shown(Option<((u64, u64), Instant)>);

impl Shown {
    pub fn long_enough(&mut self, question: (u64, u64), now: Instant) -> bool {
        match self.0 {
            Some((q, since)) if q == question => now.duration_since(since) >= THINK,
            _ => {
                self.0 = Some((question, now));
                false
            }
        }
    }

    pub fn nothing(&mut self) {
        self.0 = None;
    }
}

pub enum Dialog {
    Invite,
    TypedAddress(Vec<SocketAddr>),
    JoinVault {
        url: String,
        token: String,
    },
    DeleteInVault {
        paths: Vec<String>,
        folders: bool,
        skipped: usize,
        /// What a deleted folder takes with it, in words.
        held: String,
    },
    Rename {
        path: String,
        name: String,
        ext: String,
        /// The old name has been selected, ready to be typed over.
        started: bool,
    },
    NewFolder {
        parent: String,
        name: String,
    },
    /// Folders about to be uploaded, kept as they are laid out.
    UploadFolders {
        /// Each file and the folder it sits in, below `parent`.
        files: Vec<(PathBuf, String)>,
        parent: String,
        tops: Vec<String>,
        folders: usize,
        bytes: u64,
        skipped: usize,
    },
    ForgetVault,
    WipeData,
}

/// A dialog in the style of SimpleClip's sheets.
pub(super) fn frame(
    ctx: &egui::Context,
    title: &str,
    width: f32,
    body: impl FnOnce(&mut egui::Ui),
) {
    sheet_window(ctx, title, width, 0.0, body, |_| {});
}

/// A dialog whose buttons stay in view: `body` scrolls when the window is
/// too small, `footer` never does.
pub(super) fn frame_with_footer(
    ctx: &egui::Context,
    title: &str,
    width: f32,
    body: impl FnOnce(&mut egui::Ui),
    footer: impl FnOnce(&mut egui::Ui),
) {
    sheet_window(ctx, title, width, 64.0, body, footer);
}

fn sheet_window(
    ctx: &egui::Context,
    title: &str,
    width: f32,
    footer_room: f32,
    body: impl FnOnce(&mut egui::Ui),
    footer: impl FnOnce(&mut egui::Ui),
) {
    let p = pal(ctx);
    let screen = ctx.screen_rect();
    egui::Area::new("shade".into())
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.painter().rect_filled(
                screen,
                0.0,
                egui::Color32::from_black_alpha(if p.dark { 150 } else { 80 }),
            );
            ui.allocate_rect(screen, egui::Sense::click_and_drag());
        });
    egui::Window::new("sheet")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .max_height(screen.height() - 40.0)
        .frame(
            egui::Frame::none()
                .fill(p.card)
                .rounding(egui::Rounding::same(theme::radius::SHEET))
                .stroke(egui::Stroke::new(1.0_f32, p.line))
                .shadow(theme::float_shadow(&p))
                .inner_margin(egui::Margin::same(22.0)),
        )
        .show(ctx, |ui| {
            let width = width.min(screen.width() - 60.0);
            ui.set_width(width);
            // A sheet grows to its contents, and only scrolls once it would
            // not fit on screen. Room is kept for the footer below it.
            let tallest = screen.height() - 90.0 - footer_room;
            egui::ScrollArea::vertical()
                .max_height(tallest)
                .min_scrolled_height(tallest)
                .show(ui, |ui| {
                    ui.set_width(width);
                    if !title.is_empty() {
                        ui.label(
                            RichText::new(title)
                                .font(FontId::new(20.0, theme::semibold()))
                                .color(p.text),
                        );
                        ui.add_space(4.0);
                    }
                    body(ui);
                });
            footer(ui);
        });
}

fn warn(ui: &mut egui::Ui, text: &str) {
    let color = pal_ui(ui).orange;
    warn_box(ui, color, text);
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    // Someone knocking comes before anything else.
    if let Some((peer, _)) = app.requests.first().cloned() {
        let awake = app.shown.long_enough((peer.session, 0), Instant::now());
        return request(app, ctx, &peer, awake);
    }
    if let Some((session, xfer)) = app.offers.first().map(|o| (o.session, o.xfer)) {
        let awake = app.shown.long_enough((session, xfer), Instant::now());
        return offer(app, ctx, awake);
    }
    app.shown.nothing();
    if app.dialog.is_some() {
        return question(app, ctx);
    }
    if app.send.is_some() {
        return super::send::sheet(app, ctx);
    }
    if app.watch.is_some() {
        let width = (ctx.screen_rect().width() - 100.0).min(900.0);
        return frame(ctx, "", width, |ui| super::watch::sheet(app, ui, ctx));
    }
    if app.vault.details.is_some() {
        frame(ctx, "", 720.0, |ui| vaultui::details_sheet(app, ui, ctx));
    }
}

/// A choice in the invite sheet.
fn choice(ui: &mut egui::Ui, on: bool, glyph: &str, title: &str, text: &str) -> bool {
    let p = pal_ui(ui);
    let response = egui::Frame::none()
        .fill(if on {
            theme::mix(p.card, p.accent, 0.16)
        } else {
            p.card_hi
        })
        .stroke(egui::Stroke::new(
            1.0_f32,
            if on { p.accent } else { p.line },
        ))
        .rounding(egui::Rounding::same(theme::radius::TILE))
        .inner_margin(egui::Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::badge(ui, glyph, 38.0, if on { p.accent } else { p.text_2 });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        RichText::new(title)
                            .font(FontId::new(14.5, theme::semibold()))
                            .color(p.text),
                    );
                    small(ui, text);
                });
            });
        })
        .response
        .interact(egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

fn question(app: &mut App, ctx: &egui::Context) {
    let Some(mut dialog) = app.dialog.take() else {
        return;
    };
    let mut keep = true;
    match &mut dialog {
        Dialog::Invite => {
            frame(ctx, "How will your friend reach you?", 500.0, |ui| {
                for (way, glyph, title, text) in [
                (Way::Local, icon::HOME, "Same network or VPN", "At home together, or on the same Tailscale, Nebula or WireGuard."),
                (Way::Tunnel, icon::SHARE, "Over the internet, through Cloudflare", "A quick tunnel. No router setup. Works when your router can't open a port."),
                (Way::Router, icon::SETTINGS, "Over the internet, through my router", "A direct connection. Your router has to support UPnP."),
            ] {
                if choice(ui, app.invite_way == way, glyph, title, text) {
                    app.invite_way = way;
                }
            }
                let needs_download = app.invite_way == Way::Tunnel && tunnel::find().is_none();
                let summary = match app.invite_way {
                Way::Local => "Opens a port on this PC. Nobody gets in until you say yes.",
                Way::Router => "Opens your router to the internet and puts your public IP address in the code.",
                Way::Tunnel => "Cloudflare carries the connection. It can't read what you send, but sees both IP addresses.",
            };
                warn(ui, summary);
                if needs_download {
                    small(ui, notice::GET_CLOUDFLARED);
                }
                ui.horizontal(|ui| {
                    let label = if needs_download {
                        "Download and start"
                    } else {
                        "Start sharing"
                    };
                    if primary_button(ui, None, label).clicked() {
                        app.start_hosting(ctx, app.invite_way);
                        keep = false;
                    }
                    if quiet_button(ui, None, "Cancel").clicked() {
                        keep = false;
                    }
                });
                let full = match app.invite_way {
                    Way::Local => notice::OPEN_PORT,
                    Way::Router => notice::ROUTER,
                    Way::Tunnel => notice::TUNNEL,
                };
                egui::CollapsingHeader::new("What this means")
                    .id_salt("invite-details")
                    .show(ui, |ui| small(ui, full));
            })
        }
        Dialog::TypedAddress(addrs) => frame(ctx, "Connect by address?", 460.0, |ui| {
            warn(ui, notice::TYPED_ADDRESS);
            ui.horizontal(|ui| {
                if primary_button(ui, None, "Connect").clicked() {
                    app.connecting = Some("Connecting\u{2026}".into());
                    app.again.trying = None;
                    app.again.dialing = Some(crate::known::Reach::typed(addrs));
                    app.node.connect(addrs.clone(), None, false);
                    app.target.clear();
                    keep = false;
                }
                if quiet_button(ui, None, "Cancel").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::JoinVault { url, token } => frame(ctx, "Add this vault?", 480.0, |ui| {
            ui.monospace(url.as_str());
            small(ui, notice::VAULT_JOIN);
            if url.starts_with("http://") {
                warn(ui, notice::VAULT_HTTP);
            }
            ui.horizontal(|ui| {
                if primary_button(ui, None, "I understand, add it").clicked() {
                    app.vault.join(url, token, ctx);
                    keep = false;
                }
                if quiet_button(ui, None, "Cancel").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::DeleteInVault {
            paths,
            folders,
            skipped,
            held,
        } => frame(ctx, "Delete from the vault?", 460.0, |ui| {
            let what = match paths.as_slice() {
                [one] => one.rsplit('/').next().unwrap_or_default().to_string(),
                many => format!("{} items", many.len()),
            };
            ui.label(format!("Delete {what}?"));
            if *folders {
                if held.is_empty() {
                    small(ui, "The folder is empty.");
                } else {
                    small(ui, format!("Everything in it goes too: {held}."));
                }
            }
            if *skipped > 0 {
                small(ui, format!("{skipped} belonging to others will stay."));
            }
            let days = app.vault.info.as_ref().map_or(0, |i| i.trash_days);
            small(ui, format!("The server owner may be able to restore from the trash for up to {days} days. Don't count on it."));
            ui.horizontal(|ui| {
                if quiet_button(ui, Some(icon::DELETE), "Delete").clicked() {
                    let paths = std::mem::take(paths);
                    app.vault.view.clear();
                    app.vault
                        .act(ctx, move |c| paths.iter().try_for_each(|p| c.delete(p)));
                    keep = false;
                }
                if primary_button(ui, None, "Keep").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::Rename {
            path,
            name,
            ext,
            started,
        } => frame(ctx, "Rename", 420.0, |ui| {
            let mut enter = false;
            ui.horizontal(|ui| {
                let mut edit = egui::TextEdit::singleline(name)
                    .char_limit(110)
                    .desired_width(ui.available_width() - 70.0)
                    .show(ui);
                if !*started {
                    *started = true;
                    edit.response.request_focus();
                    let all = egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(name.chars().count()),
                    );
                    edit.state.cursor.set_char_range(Some(all));
                    edit.state.store(ui.ctx(), edit.response.id);
                }
                enter = edit.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                small(ui, ext.as_str());
            });
            ui.horizontal(|ui| {
                if (primary_button(ui, None, "Rename").clicked() || enter)
                    && !name.trim().is_empty()
                {
                    let (path, to) = (path.clone(), format!("{}{ext}", name.trim()));
                    app.vault.view.clear();
                    app.vault.act(ctx, move |c| c.rename(&path, &to));
                    keep = false;
                }
                if quiet_button(ui, None, "Cancel").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::UploadFolders {
            files,
            parent,
            tops,
            folders,
            bytes,
            skipped,
        } => frame(ctx, "Upload folders?", 480.0, |ui| {
            let what = match tops.as_slice() {
                [one] => format!("\"{one}\""),
                many => format!("{} folders", many.len()),
            };
            let place = vaultui::pretty(
                parent
                    .strip_prefix("shared")
                    .unwrap_or(parent)
                    .trim_start_matches('/'),
            );
            let place = if place.is_empty() {
                "the top of the vault".to_string()
            } else {
                format!("\"{place}\"")
            };
            ui.label(format!("Upload {what} to {place}?"));
            small(
                ui,
                format!(
                    "{} {} in {} {}, {}. The folders are made again in the vault.",
                    files.len(),
                    if files.len() == 1 { "file" } else { "files" },
                    folders,
                    if *folders == 1 { "folder" } else { "folders" },
                    safe::size_text(*bytes)
                ),
            );
            if *skipped > 0 {
                small(
                    ui,
                    format!(
                        "{skipped} left out: names the vault can't hold, kinds it doesn't allow, or too many files."
                    ),
                );
            }
            ui.horizontal(|ui| {
                if primary_button(ui, Some(icon::ADD), "Upload").clicked() {
                    let files = std::mem::take(files);
                    app.upload_tree(ctx, files, parent);
                    keep = false;
                }
                if quiet_button(ui, None, "Cancel").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::NewFolder { parent, name } => frame(ctx, "New folder", 420.0, |ui| {
            let hint = crate::look::widgets::hint(ui, "Folder name");
            let edit = ui.add(
                egui::TextEdit::singleline(name)
                    .hint_text(hint)
                    .char_limit(120)
                    .desired_width(f32::INFINITY),
            );
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if !edit.has_focus() && !enter {
                edit.request_focus();
            }
            ui.horizontal(|ui| {
                if (primary_button(ui, None, "Create").clicked() || enter)
                    && !name.trim().is_empty()
                {
                    let path = format!("{parent}/{}", name.trim().replace('/', "-"));
                    // The folder that holds other files is made with the first thing in it.
                    let parent = parent.clone();
                    let files = crate::vault::full_in_files(&parent);
                    // Clips never go into the folder that holds other files.
                    if !files && crate::vault::full_in_files(&path) {
                        app.note(false, "That name is kept for the Other files page");
                    } else {
                        app.vault.act(ctx, move |c| {
                            if files {
                                c.ensure_dirs(&parent)?;
                            }
                            c.mkdir(&path)
                        });
                    }
                    keep = false;
                }
                if quiet_button(ui, None, "Cancel").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::ForgetVault => frame(ctx, "Forget this vault?", 440.0, |ui| {
            small(ui, "This PC forgets your vault key. You'll need the key again to come back. Nothing on the vault changes.");
            ui.horizontal(|ui| {
                if quiet_button(ui, None, "Forget it").clicked() {
                    app.settings.vault = None;
                    app.store();
                    app.vault.forget();
                    keep = false;
                }
                if primary_button(ui, None, "Keep it").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::WipeData => frame(ctx, "Delete all sharing data?", 460.0, |ui| {
            ui.label("This forgets your sharing identity, your always-allowed and blocked friends and your vault key, then closes this window. Your clips stay.");
            ui.horizontal(|ui| {
                if quiet_button(ui, None, "Delete and close").clicked() {
                    app.wipe_on_exit = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    keep = false;
                }
                if primary_button(ui, None, "Cancel").clicked() {
                    keep = false;
                }
            });
        }),
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        keep = false;
    }
    if keep && app.dialog.is_none() {
        app.dialog = Some(dialog);
    }
}

/// The switch for making this upload smaller, saying what that will do.
pub(super) fn compress_row(app: &mut App, ui: &mut egui::Ui, on: &mut bool, files: &[PathBuf]) {
    let quality = app.settings.prefs.quality;
    ui.horizontal(|ui| {
        widgets::toggle(ui, on);
        ui.label("Compress to save space");
    });
    small(
        ui,
        if *on {
            format!(
                "{quality:?} quality, about {} MB a minute. Your own clips don't change.",
                shrink::minute_mb(quality)
            )
        } else {
            "Uploaded as they are. Big clips take longer to load for others.".to_string()
        },
    );
    super::estimate::line(app, ui, files, *on);
}

fn request(app: &mut App, ctx: &egui::Context, peer: &Peer, awake: bool) {
    if !awake {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    let from = if peer.addr == "127.0.0.1" {
        "through your tunnel".to_string()
    } else {
        format!("from {}", peer.addr)
    };
    let mut answer = None;
    frame(ctx, "Someone wants to connect", 460.0, |ui| {
        ui.horizontal(|ui| {
            widgets::avatar(ui, &peer.name, 48.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(4.0);
                ui.label(RichText::new(&peer.name).font(FontId::new(20.0, theme::semibold())));
                small(ui, format!("ID {}   {from}", wire::fingerprint(&peer.key)));
            });
        });
        ui.add_space(6.0);
        let key = safe::hex(&peer.key);
        if let Some(before) = app.settings.known.iter().find(|f| f.key == key) {
            small(
                ui,
                format!(
                    "You've connected with this computer before, as {}.",
                    before.name
                ),
            );
        }
        let p = pal_ui(ui);
        egui::Frame::none()
            .fill(theme::mix(p.card, p.accent, 0.08))
            .rounding(egui::Rounding::same(theme::radius::TILE))
            .stroke(egui::Stroke::new(
                1.0_f32,
                theme::mix(p.card, p.accent, 0.35),
            ))
            .inner_margin(egui::Margin::symmetric(16.0, 12.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                small(ui, "Safety code. Ask them to read theirs to you.");
                ui.label(
                    RichText::new(&peer.safety)
                        .monospace()
                        .size(28.0)
                        .color(p.text),
                );
            });
        ui.add_space(6.0);
        warn(ui, notice::REQUEST);
        small(ui, notice::ALWAYS);
        ui.horizontal_wrapped(|ui| {
            if button_if(ui, awake, Tone::Primary, None, "Allow this time") {
                answer = Some((true, false, false));
            }
            if button_if(ui, awake, Tone::Quiet, None, "Always allow") {
                answer = Some((true, true, false));
            }
            if quiet_button(ui, None, "No").clicked() {
                answer = Some((false, false, false));
            }
            if quiet_button(ui, None, "Block").clicked() {
                answer = Some((false, false, true));
            }
        });
    });
    if let Some((yes, always, block)) = answer {
        if always {
            app.trust(peer, true);
        }
        if block {
            app.block(peer);
        }
        app.node.answer(peer.session, yes);
        app.requests.retain(|(p, _)| p.session != peer.session);
    }
}

fn offer(app: &mut App, ctx: &egui::Context, awake: bool) {
    let Some(o) = app.offers.first() else {
        return;
    };
    let from = app
        .conns
        .iter()
        .find(|c| c.peer.session == o.session)
        .map_or_else(|| "A friend".to_string(), |c| c.peer.name.clone());
    let (session, xfer, name, size) = (o.session, o.xfer, o.name.clone(), o.size);
    let waiting = app.offers.iter().filter(|o| o.session == session).count();
    let folder = app.settings.download_dir();
    if !awake {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    let mut answer = None;
    let mut leave = false;
    frame(ctx, "Accept this clip?", 460.0, |ui| {
        ui.label(format!("{from} wants to send you:"));
        ui.label(RichText::new(&name).strong());
        ui.label(safe::size_text(size));
        if waiting > 1 {
            small(ui, format!("{} more from them are waiting.", waiting - 1));
        }
        ui.weak(format!("It would be saved in {}", folder.display()));
        if let Some(meta) = app.node.offer_meta(session, xfer) {
            super::friends::offer_preview(app, ui, session, xfer, &meta);
        }
        warn(ui, notice::OFFER);
        ui.horizontal(|ui| {
            if button_if(ui, awake, Tone::Primary, None, "Accept") {
                answer = Some(true);
            }
            if quiet_button(ui, None, "Decline").clicked() {
                answer = Some(false);
            }
            if quiet_button(ui, None, "Disconnect them").clicked() {
                leave = true;
            }
        });
    });
    if leave {
        app.node.disconnect(session);
        app.offers.retain(|o| o.session != session);
    } else if let Some(yes) = answer {
        app.node.answer_offer(session, xfer, yes);
        app.offers.remove(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_that_just_appeared_cannot_be_answered_however_long_it_waited() {
        let start = Instant::now();
        let mut shown = Shown::default();
        assert!(!shown.long_enough((1, 0), start));
        assert!(shown.long_enough((1, 0), start + THINK));
        // The next in the queue takes its place and starts from nothing.
        assert!(!shown.long_enough((2, 0), start + THINK * 10));
        assert!(!shown.long_enough((2, 0), start + THINK * 10 + THINK / 2));
        assert!(shown.long_enough((2, 0), start + THINK * 11));
        shown.nothing();
        assert!(!shown.long_enough((2, 0), start + THINK * 20));
    }
}
