//! The Friends tab: open a port or connect, then swap clips.

use super::modal::Dialog;
use super::{file_label, App, Router};
use crate::invite::{self, Invite};
use crate::look::theme::{icon, pal_ui};
use crate::look::widgets::{self, button_if, primary_button, quiet_button, small, Tone};
use crate::{net, notice, safe, wire};
use eframe::egui::{self, FontId, RichText};
use std::net::{SocketAddr, SocketAddrV4};

pub fn show(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    widgets::page_title(ui, "Friends", Some("Send clips straight from your PC to theirs. Encrypted, and nothing opens until you say so."));
    ready_banner(app, ui);
    connected(app, ui);
    widgets::section(ui, Some("Connect"), |s| {
        s.full(|ui| host(app, ui, ctx));
        s.full(|ui| join(app, ui));
    });
    share_list(app, ui);
    widgets::section(ui, Some("You"), |s| {
        let id = format!(
            "How friends see you. Your ID is {}",
            wire::fingerprint(&app.node.public_key())
        );
        s.row("Your name", &id, |ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut app.settings.name)
                    .char_limit(40)
                    .desired_width(180.0),
            );
            if edit.lost_focus() {
                app.store();
            }
        });
    });
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(FontId::new(15.0, crate::look::theme::semibold())));
}

fn ready_banner(app: &mut App, ui: &mut egui::Ui) {
    let Some(clip) = app.ready.clone() else {
        return;
    };
    widgets::section(ui, Some("Ready to send"), |s| {
        s.full(|ui| {
            heading(ui, &file_label(&clip));
            ui.horizontal_wrapped(|ui| {
                let friends: Vec<(u64, String)> = app
                    .conns
                    .iter()
                    .filter(|c| c.verified)
                    .map(|c| (c.peer.session, c.peer.name.clone()))
                    .collect();
                for (session, name) in &friends {
                    if primary_button(ui, Some(icon::SHARE), &format!("Send to {name}")).clicked() {
                        match app.node.offer(*session, &clip) {
                            Ok(()) => {
                                app.note(true, format!("Asked {name} to take it"));
                                app.ready = None;
                            }
                            Err(e) => app.note(false, e),
                        }
                    }
                }
                if quiet_button(ui, Some(icon::ADD), "Add to share list").clicked() {
                    app.add_shares([clip.clone()]);
                    app.ready = None;
                }
                if quiet_button(ui, None, "Dismiss").clicked() {
                    app.ready = None;
                }
            });
            if !app.conns.iter().any(|c| c.verified) {
                small(ui, "Connect to a friend below, then send it.");
            }
        });
    });
}

fn connected(app: &mut App, ui: &mut egui::Ui) {
    let sessions: Vec<u64> = app.conns.iter().map(|c| c.peer.session).collect();
    for session in sessions {
        let Some(at) = app.conns.iter().position(|c| c.peer.session == session) else {
            continue;
        };
        let peer = app.conns[at].peer.clone();
        let verified = app.conns[at].verified;
        widgets::section(ui, Some("Connected"), |s| {
            s.full(|ui| {
                let p = pal_ui(ui);
                ui.horizontal(|ui| {
                    widgets::dot(ui, if verified { p.green } else { p.orange });
                    heading(ui, &peer.name);
                });
                small(
                    ui,
                    format!(
                        "ID {}  \u{2022}  {}  \u{2022}  safety code {}",
                        wire::fingerprint(&peer.key),
                        peer.addr,
                        peer.safety
                    ),
                );
                if !verified {
                    widgets::warning(ui, p.orange, notice::COMPARE);
                    ui.label(RichText::new(&peer.safety).monospace().size(24.0));
                    ui.horizontal(|ui| {
                        if primary_button(ui, None, "The codes match").clicked() {
                            app.node.verify(session);
                            app.conns[at].verified = true;
                        }
                        if quiet_button(ui, None, "Disconnect").clicked() {
                            app.node.disconnect(session);
                        }
                    });
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    if primary_button(ui, Some(icon::SHARE), "Send clips\u{2026}").clicked() {
                        for path in app.pick_clips() {
                            if let Err(e) = app.node.offer(session, &path) {
                                app.note(false, e);
                            }
                        }
                    }
                    if quiet_button(ui, None, "Disconnect").clicked() {
                        app.node.disconnect(session);
                    }
                    if quiet_button(ui, None, "Block").clicked() {
                        app.block(&peer);
                    }
                });
            });
            if !verified {
                return;
            }
            s.row("Always allow", notice::ALWAYS, |ui| {
                let key = safe::hex(&peer.key);
                let mut always = app.settings.friends.iter().any(|f| f.key == key);
                if widgets::toggle(ui, &mut always).changed() {
                    app.trust(&peer, always);
                }
            });
            let list = app.node.remote_list(session);
            if list.is_empty() {
                s.full(|ui| small(ui, "They have nothing on their share list."));
            }
            for item in list {
                s.row(&item.name, &safe::size_text(item.size), |ui| {
                    if quiet_button(ui, Some(icon::SAVE), "Download").clicked() {
                        if let Err(e) = app.node.get(session, item.id) {
                            app.note(false, e);
                        }
                    }
                });
            }
        });
    }
}

pub fn invite_for(app: &App, port: u16) -> Option<String> {
    let mut addrs: Vec<SocketAddrV4> = Vec::new();
    if let Router::Open(r, _) = &app.router {
        if !r.behind_another_router() {
            addrs.push(SocketAddrV4::new(r.external, port));
        }
    }
    // Home network and VPN addresses first: they connect fastest.
    let local = app
        .addresses
        .iter()
        .map(|(_, ip)| SocketAddrV4::new(*ip, port));
    let mut all: Vec<SocketAddrV4> = local.take(8 - addrs.len()).collect();
    all.append(&mut addrs);
    (!all.is_empty()).then(|| {
        invite::encode(&Invite {
            key: app.node.public_key(),
            addrs: all,
        })
    })
}

fn host(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let p = pal_ui(ui);
    heading(ui, "Let a friend connect to you");
    let Some(port) = app.node.port() else {
        small(
            ui,
            "Nothing is listening. Open a port when a friend is about to connect.",
        );
        if primary_button(ui, None, "Open a port\u{2026}").clicked() {
            app.want_router = false;
            app.dialog = Some(Dialog::OpenPort);
        }
        return;
    };
    match invite_for(app, port) {
        Some(code) => {
            small(
                ui,
                "Send this invite code to your friend. They paste it below on their PC.",
            );
            let mut shown = code.clone();
            ui.add(
                egui::TextEdit::multiline(&mut shown)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace),
            );
            if primary_button(ui, Some(icon::COPY), "Copy invite code").clicked() {
                ui.output_mut(|o| o.copied_text = code);
            }
        }
        None => widgets::warning(
            ui,
            p.red,
            "This PC has no network address, so there is no invite code.",
        ),
    }
    egui::CollapsingHeader::new("Or give them your address").show(ui, |ui| {
        for (adapter, ip) in &app.addresses {
            ui.horizontal(|ui| {
                ui.monospace(format!("{ip}:{port}"));
                small(ui, safe::clean_text(adapter, 60));
            });
        }
    });
    match &app.router {
        Router::Off => small(ui, "Router port not opened: this works on your home network or a VPN."),
        Router::Asking(_) => {
            ui.horizontal(|ui| {
                ui.spinner();
                small(ui, "Asking your router\u{2026}");
            });
        }
        Router::Failed(e) => widgets::warning(ui, p.red, &format!(
            "Router: {e}. Friends on your network or VPN can still connect. Otherwise use a vault."
        )),
        Router::Open(r, _) if r.behind_another_router() => widgets::warning(
            ui,
            p.orange,
            "Your router is behind another one (often your provider's, called CGNAT), so friends on \
             the internet can't reach you directly. Use a VPN or a vault.",
        ),
        Router::Open(r, _) => {
            widgets::warning(ui, p.green, &format!("Router port open. Public address {}:{port}", r.external));
            if r.permanent {
                widgets::warning(ui, p.orange, "This router ignores time limits. If the app crashes, delete the rule in the router.");
            }
        }
    }
    if quiet_button(ui, None, "Close the port and disconnect guests").clicked() {
        app.close_port(ctx);
    }
}

fn join(app: &mut App, ui: &mut egui::Ui) {
    heading(ui, "Or connect to a friend");
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 130.0).max(120.0);
        let edit = ui.add_sized(
            [width, 32.0],
            egui::TextEdit::singleline(&mut app.target)
                .hint_text(widgets::hint(
                    ui,
                    "Paste their invite code, or type an address like 192.168.0.20",
                ))
                .vertical_align(egui::Align::Center),
        );
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let idle = app.connecting.is_none();
        let go = button_if(ui, idle, Tone::Primary, None, "Connect");
        if (go || (enter && idle)) && !app.target.trim().is_empty() {
            connect(app);
        }
    });
    if let Some(text) = &app.connecting {
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            small(ui, text.as_str());
        });
    }
}

fn connect(app: &mut App) {
    let text = app.target.trim().to_string();
    if text.starts_with(invite::PREFIX) {
        let Some(i) = invite::decode(&text) else {
            return app.note(false, "That invite code is incomplete or damaged");
        };
        app.connecting = Some("Connecting…".into());
        app.node.connect(
            i.addrs.into_iter().map(SocketAddr::V4).collect(),
            Some(i.key),
        );
    } else {
        match net::parse_address(&text, invite::DEFAULT_PORT) {
            Ok(addrs) => app.dialog = Some(Dialog::TypedAddress(addrs)),
            Err(e) => app.note(false, e),
        }
    }
}

fn share_list(app: &mut App, ui: &mut egui::Ui) {
    widgets::section(ui, Some("Your share list"), |s| {
        s.row("Clips friends can download", notice::SHARE_LIST, |ui| {
            if quiet_button(ui, Some(icon::ADD), "Add clips\u{2026}").clicked() {
                let picked = app.pick_clips();
                app.add_shares(picked);
            }
        });
        let mut remove = None;
        for (i, path) in app.share_paths.iter().enumerate() {
            s.row(&file_label(path), "", |ui| {
                if quiet_button(ui, None, "Remove").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            app.share_paths.remove(i);
            app.node.set_shares(&app.share_paths);
        }
        s.full(|ui| small(ui, "You can also drag clips onto this window."));
    });
}

pub fn transfers(app: &mut App, ui: &mut egui::Ui) {
    for ((session, xfer), t) in app.node.progress() {
        ui.horizontal(|ui| {
            if quiet_button(ui, None, "Cancel").clicked() {
                app.node.cancel(session, xfer);
            }
            let part = t.done as f32 / t.size.max(1) as f32;
            let verb = if t.sending { "Sending" } else { "Receiving" };
            let accent = pal_ui(ui).accent;
            ui.add(egui::ProgressBar::new(part).fill(accent).text(format!(
                "{verb} {} ({})",
                t.name,
                safe::size_text(t.size)
            )));
        });
    }
    super::vaultui::transfer_bar(app, ui);
}
