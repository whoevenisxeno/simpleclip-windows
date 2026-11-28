//! The questions that must be answered before anything risky happens.

use super::vaultui::{self, Task};
use super::{file_label, App};
use crate::look::theme::{self, pal, pal_ui};
use crate::look::widgets::{
    button_if, primary_button, quiet_button, small, warning as warn_box, Tone,
};
use crate::p2p::Peer;
use crate::{notice, safe, wire};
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
pub struct Shown(Option<((u64, u64), std::time::Instant)>);

impl Shown {
    pub fn long_enough(&mut self, question: (u64, u64), now: std::time::Instant) -> bool {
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
    OpenPort,
    TypedAddress(Vec<SocketAddr>),
    JoinVault {
        url: String,
        token: String,
    },
    Upload {
        files: Vec<PathBuf>,
        folder: String,
    },
    DeleteInVault {
        path: String,
        name: String,
        folder: bool,
    },
    Rename {
        path: String,
        name: String,
    },
    NewFolder {
        parent: String,
        name: String,
    },
    WipeData,
}

/// A dialog in the style of SimpleClip's sheets.
fn frame(ctx: &egui::Context, title: &str, body: impl FnOnce(&mut egui::Ui)) {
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
    egui::Window::new(title)
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(
            egui::Frame::none()
                .fill(p.card)
                .rounding(egui::Rounding::same(theme::radius::SHEET))
                .stroke(egui::Stroke::new(1.0_f32, p.line))
                .shadow(theme::float_shadow(&p))
                .inner_margin(egui::Margin::same(22.0)),
        )
        .show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(
                RichText::new(title)
                    .font(FontId::new(20.0, theme::semibold()))
                    .color(p.text),
            );
            ui.add_space(4.0);
            body(ui);
        });
}

fn warn(ui: &mut egui::Ui, text: &str) {
    let color = pal_ui(ui).orange;
    warn_box(ui, color, text);
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    if let Some((peer, _)) = app.requests.first().cloned() {
        let awake = app.shown.long_enough((peer.session, 0), Instant::now());
        return request(app, ctx, &peer, awake);
    }
    if let Some((session, xfer)) = app.offers.first().map(|o| (o.session, o.xfer)) {
        let awake = app.shown.long_enough((session, xfer), Instant::now());
        return offer(app, ctx, awake);
    }
    app.shown.nothing();
    let Some(mut dialog) = app.dialog.take() else {
        return;
    };
    let mut keep = true;
    match &mut dialog {
        Dialog::OpenPort => frame(ctx, "Allow friends to connect?", |ui| {
            small(ui, notice::OPEN_PORT);
            ui.separator();
            ui.checkbox(
                &mut app.want_router,
                "Also open the port on my router, for friends outside my network",
            );
            if app.want_router {
                warn(ui, notice::ROUTER);
            }
            ui.horizontal(|ui| {
                if primary_button(ui, None, "Allow and open").clicked() {
                    app.open_port(ctx, app.want_router);
                    keep = false;
                }
                if quiet_button(ui, None, "Don't open").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::TypedAddress(addrs) => frame(ctx, "Connect by address?", |ui| {
            warn(ui, notice::TYPED_ADDRESS);
            ui.horizontal(|ui| {
                if primary_button(ui, None, "Connect").clicked() {
                    app.connecting = Some("Connecting…".into());
                    app.node.connect(addrs.clone(), None);
                    keep = false;
                }
                if quiet_button(ui, None, "Cancel").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::JoinVault { url, token } => frame(ctx, "Add this vault?", |ui| {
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
        Dialog::Upload { files, folder } => frame(ctx, "Upload to the vault?", |ui| {
            let shared = folder.starts_with("shared");
            ui.label(format!("To: {}", vaultui::pretty(folder)));
            for f in files.iter().take(8) {
                ui.label(format!("• {}", file_label(f)));
            }
            if files.len() > 8 {
                ui.weak(format!("and {} more", files.len() - 8));
            }
            warn(
                ui,
                if shared {
                    notice::UPLOAD_SHARED
                } else {
                    notice::UPLOAD_MINE
                },
            );
            ui.horizontal(|ui| {
                if primary_button(ui, None, "Upload").clicked() {
                    for file in files.drain(..) {
                        app.vault.queue(Task::Upload {
                            file,
                            folder: folder.clone(),
                        });
                    }
                    app.ready = None;
                    keep = false;
                }
                if quiet_button(ui, None, "Cancel").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::DeleteInVault { path, name, folder } => {
            frame(ctx, "Delete from the vault?", |ui| {
                let what = if *folder {
                    "folder and everything in it"
                } else {
                    "clip"
                };
                ui.label(format!("Delete the {what}: {name}"));
                let days = app.vault.info.as_ref().map_or(0, |i| i.trash_days);
                ui.weak(format!(
                "The server owner may be able to restore it from the vault's trash, for up to {days} days. Don't count on it."
            ));
                ui.horizontal(|ui| {
                    if quiet_button(ui, None, "Delete").clicked() {
                        app.vault.delete(path.clone(), ctx);
                        keep = false;
                    }
                    if primary_button(ui, None, "Keep it").clicked() {
                        keep = false;
                    }
                });
            })
        }
        Dialog::Rename { path, name } => frame(ctx, "Rename", |ui| {
            ui.add(
                egui::TextEdit::singleline(name)
                    .char_limit(120)
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                if primary_button(ui, None, "Rename").clicked() && !name.trim().is_empty() {
                    app.vault.rename(path.clone(), name.trim().to_string(), ctx);
                    keep = false;
                }
                if quiet_button(ui, None, "Cancel").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::NewFolder { parent, name } => frame(ctx, "New folder", |ui| {
            ui.add(
                egui::TextEdit::singleline(name)
                    .hint_text(crate::look::widgets::hint(ui, "Folder name"))
                    .char_limit(120)
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                if primary_button(ui, None, "Create").clicked() && !name.trim().is_empty() {
                    app.vault
                        .mkdir(format!("{parent}/{}", name.trim().replace('/', "-")), ctx);
                    keep = false;
                }
                if quiet_button(ui, None, "Cancel").clicked() {
                    keep = false;
                }
            });
        }),
        Dialog::WipeData => frame(ctx, "Delete all sharing data?", |ui| {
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
    if keep && app.dialog.is_none() {
        app.dialog = Some(dialog);
    }
}

fn request(app: &mut App, ctx: &egui::Context, peer: &Peer, awake: bool) {
    if !awake {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    let mut answer = None;
    frame(ctx, "Someone wants to connect", |ui| {
        ui.label(RichText::new(&peer.name).size(20.0).strong());
        ui.weak(format!(
            "ID {}   from {}",
            wire::fingerprint(&peer.key),
            peer.addr
        ));
        ui.label("Safety code:");
        ui.label(RichText::new(&peer.safety).monospace().size(24.0).strong());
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
    let folder = app.settings.download_dir();
    if !awake {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    let mut answer = None;
    let mut leave = false;
    frame(ctx, "Accept this clip?", |ui| {
        ui.label(format!("{from} wants to send you:"));
        ui.label(RichText::new(&name).strong());
        ui.label(safe::size_text(size));
        ui.weak(format!("It would be saved in {}", folder.display()));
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
