//! The Friends tab: invite or join, then swap clips.

use super::hosting::{Cloud, Router, Way};
use super::library::{self, Entry, Group, Item, Out, Setup, View};
use super::modal::Dialog;
use super::picker::Target;
use super::thumbs::Source;
use super::{file_label, App};
use crate::invite;
use crate::look::theme::{self, icon, pal_ui};
use crate::look::widgets::{self, button_if, primary_button, quiet_button, small, Tone};
use crate::{media, net, notice, safe, wire};
use eframe::egui::{self, FontId, RichText};
use std::net::SocketAddr;

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(FontId::new(16.0, theme::semibold())));
}

/// A card with a big glyph, for the two ways to get started.
fn start_card(
    ui: &mut egui::Ui,
    glyph: &str,
    title: &str,
    text: &str,
    body: impl FnOnce(&mut egui::Ui),
) {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(p.card)
        .rounding(egui::Rounding::same(theme::radius::CARD))
        .stroke(egui::Stroke::new(1.0_f32, p.line))
        .inner_margin(egui::Margin::same(20.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(168.0);
            ui.label(
                RichText::new(glyph)
                    .font(FontId::new(28.0, theme::icons()))
                    .color(p.accent),
            );
            heading(ui, title);
            small(ui, text);
            ui.add_space(4.0);
            body(ui);
        });
}

pub fn show(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    super::heading(
        app,
        ui,
        "Friends",
        "Send clips straight from your PC to theirs.",
    );
    ready_banner(app, ui);
    connected(app, ui, ctx);
    super::reconnect::show(app, ui, ctx);
    if app.node.port().is_some() {
        hosting_card(app, ui, ctx);
        ui.add_space(14.0);
        start_card(
            ui,
            "\u{E8AB}",
            "Join a friend too",
            "Paste the invite code they sent you.",
            |ui| join(app, ui),
        );
    } else {
        ui.columns(2, |columns| {
            start_card(
                &mut columns[0],
                "\u{E8FA}",
                "Invite a friend",
                "Get a code to send them. You choose how they reach you, and you approve them.",
                |ui| {
                    if primary_button(ui, Some(icon::SHARE), "Invite a friend").clicked() {
                        app.dialog = Some(Dialog::Invite);
                    }
                },
            );
            start_card(
                &mut columns[1],
                "\u{E8AB}",
                "Join a friend",
                "Paste the invite code they sent you.",
                |ui| join(app, ui),
            );
        });
    }
    ui.add_space(14.0);
    share_list(app, ui);
}

fn ready_banner(app: &mut App, ui: &mut egui::Ui) {
    if app.ready.is_empty() {
        return;
    }
    let title = match app.ready.as_slice() {
        [one] => file_label(one),
        many => format!("{} clips", many.len()),
    };
    widgets::section(ui, Some("Waiting to be sent"), |s| {
        s.full(|ui| {
            heading(ui, &title);
            ui.horizontal_wrapped(|ui| {
                let friends: Vec<(u64, String)> = app
                    .conns
                    .iter()
                    .filter(|c| c.verified)
                    .map(|c| (c.peer.session, c.peer.name.clone()))
                    .collect();
                for (session, name) in &friends {
                    if primary_button(ui, Some(icon::SHARE), &format!("Send to {name}")).clicked() {
                        let files = std::mem::take(&mut app.ready);
                        app.offer_all(*session, name, &files);
                    }
                }
                if friends.is_empty() {
                    small(ui, "Invite or join a friend below, then press send.");
                }
                if quiet_button(ui, None, "Dismiss").clicked() {
                    app.ready.clear();
                }
            });
        });
    });
}

fn connected(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let sessions: Vec<u64> = app.conns.iter().map(|c| c.peer.session).collect();
    for session in sessions {
        let Some(at) = app.conns.iter().position(|c| c.peer.session == session) else {
            continue;
        };
        let peer = app.conns[at].peer.clone();
        let verified = app.conns[at].verified;
        let address = if peer.addr == "127.0.0.1" {
            "through a tunnel".to_string()
        } else {
            peer.addr.clone()
        };
        widgets::section(ui, None, |s| {
            s.full(|ui| {
                let p = pal_ui(ui);
                ui.horizontal(|ui| {
                    widgets::dot(ui, if verified { p.green } else { p.orange });
                    heading(ui, &peer.name);
                    small(
                        ui,
                        format!("{address}  \u{2022}  safety code {}", peer.safety),
                    );
                });
                if !verified {
                    widgets::warning(ui, p.orange, notice::COMPARE);
                    ui.label(RichText::new(&peer.safety).monospace().size(24.0));
                    ui.horizontal(|ui| {
                        if primary_button(ui, None, "The codes match").clicked() {
                            app.node.verify(session);
                            app.conns[at].verified = true;
                            // We were the ones connecting if an address is waiting.
                            let incoming = app.again.dialing.is_none();
                            app.remember_friend(&peer, incoming);
                        }
                        if quiet_button(ui, None, "Disconnect").clicked() {
                            app.node.disconnect(session);
                        }
                    });
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    if primary_button(ui, Some(icon::SHARE), "Send clips").clicked() {
                        app.open_picker(Target::Friend {
                            session,
                            name: peer.name.clone(),
                        });
                    }
                    if quiet_button(ui, None, "Disconnect").clicked() {
                        app.node.disconnect(session);
                    }
                    ui.menu_button("More", |ui| {
                        let key = safe::hex(&peer.key);
                        let mut always = app.settings.friends.iter().any(|f| f.key == key);
                        if ui
                            .checkbox(&mut always, "Always let them in")
                            .on_hover_text(notice::ALWAYS)
                            .changed()
                        {
                            app.trust(&peer, always);
                        }
                        if ui.button("Block").clicked() {
                            app.block(&peer);
                            ui.close_menu();
                        }
                        ui.label(format!("ID {}", wire::fingerprint(&peer.key)));
                    });
                });
            });
        });
        if verified {
            their_clips(app, ui, ctx, session, &peer.name);
        }
    }
}

/// What a friend is sharing, as a library of its own.
fn their_clips(app: &mut App, ui: &mut egui::Ui, _ctx: &egui::Context, session: u64, name: &str) {
    let listed = app.node.remote_list(session);
    for item in &listed {
        fetch_preview(app, session, item.id);
    }
    let items: Vec<Item> = listed
        .into_iter()
        .map(|i| Item {
            id: i.id.to_string(),
            game: if i.meta.game.is_empty() {
                media::game_of(&i.name)
            } else {
                i.meta.game.clone()
            },
            taken: media::from_unix(i.meta.taken),
            name: i.name,
            bytes: i.size,
            folder: String::new(),
            tags: i.meta.tags,
            note: i.meta.note,
            owner: String::new(),
            dir: false,
            count: 0,
            preview: Source::Friend { session, id: i.id },
            can_change: false,
            badge: None,
        })
        .collect();
    if items.is_empty() {
        small(
            ui,
            format!("{name} isn't sharing a list. They can still send you clips."),
        );
        ui.add_space(10.0);
        return;
    }
    heading(ui, &format!("{name}'s shared clips"));
    small(ui, "Click one to download it.");
    let menu = |chosen: &[&Item]| {
        let label = if chosen.len() == 1 {
            "Download".to_string()
        } else {
            format!("Download {}", chosen.len())
        };
        vec![Entry::Item(label, ())]
    };
    let setup = Setup {
        picking: false,
        menu: &menu,
        empty: "Nothing here.",
    };
    let mut view = app
        .friend_views
        .remove(&session)
        .unwrap_or_else(|| View::new(Group::Folder));
    let outs = ui
        .push_id(session, |ui| {
            library::show(ui, &mut view, &mut app.thumbs, &items, "", &setup)
        })
        .inner;
    app.friend_views.insert(session, view);
    let mut wanted = Vec::new();
    for out in outs {
        match out {
            Out::Open(id) => wanted.push(id),
            Out::Menu((), ids) => wanted.extend(ids),
            _ => {}
        }
    }
    for id in wanted.iter().filter_map(|id| id.parse::<u64>().ok()) {
        if let Err(e) = app.node.get(session, id) {
            app.note(false, e);
        }
    }
    ui.add_space(10.0);
}

/// Asks for a friend's preview and shows it once it is here.
fn fetch_preview(app: &mut App, session: u64, id: u64) {
    let source = Source::Friend { session, id };
    if app.thumbs.has(&source) {
        return;
    }
    match app.node.preview(session, id) {
        Some(bytes) => {
            if let Some(image) = super::thumbs::decode(&bytes) {
                app.thumbs.put(&source, image);
            }
        }
        None => app.node.want_preview(session, id),
    }
}

/// What is offered: its picture, bookmarks and description, before the answer.
pub fn offer_preview(
    app: &mut App,
    ui: &mut egui::Ui,
    session: u64,
    xfer: u64,
    meta: &crate::vault::Meta,
) {
    fetch_preview(app, session, xfer);
    if let Some(texture) = app.thumbs.get(&Source::Friend { session, id: xfer }) {
        let size = egui::vec2(256.0, 144.0);
        ui.add(egui::Image::new(egui::load::SizedTexture::new(texture.id(), size)).rounding(10.0));
    }
    super::watch::tags_and_note(ui, &meta.tags, &meta.note);
}

fn hosting_card(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let p = pal_ui(ui);
    let code = app.invite_code();
    let mut switch = None;
    let mut stop = false;
    widgets::section(ui, None, |s| {
        s.full(|ui| {
            let way = match app.hosting.way {
                Way::Local => "your network or VPN",
                Way::Router => "your router",
                Way::Tunnel => "a Cloudflare quick tunnel",
            };
            ui.horizontal(|ui| {
                widgets::dot(ui, p.orange);
                heading(ui, "Sharing is on");
                small(ui, format!("through {way}"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    stop = quiet_button(ui, None, "Turn off").clicked();
                });
            });
            match &code {
                Some(code) => {
                    small(ui, "Send this code to your friend. When they paste it, you'll be asked to let them in.");
                    ui.horizontal(|ui| {
                        if primary_button(ui, Some(icon::COPY), "Copy invite code").clicked() {
                            ui.output_mut(|o| o.copied_text = code.clone());
                            app.copied = Some(std::time::Instant::now());
                        }
                        if app.copied.is_some_and(|t| t.elapsed().as_secs() < 4) {
                            ui.label(RichText::new("Copied").color(p.green));
                        }
                    });
                    let short: String = code.chars().take(56).collect();
                    ui.label(RichText::new(format!("{short}\u{2026}")).monospace().color(p.text_3));
                }
                None => match &app.hosting.cloud {
                    Cloud::Starting { step, .. } => {
                        let (done, size) = step.lock().map(|g| *g).unwrap_or_default();
                        if size > 0 && done < size {
                            small(ui, format!("Downloading cloudflared, {} of {}", safe::size_text(done), safe::size_text(size)));
                            ui.add(egui::ProgressBar::new(done as f32 / size as f32).fill(p.accent));
                        } else {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                small(ui, "Setting up your Cloudflare tunnel. This takes a few seconds.");
                            });
                        }
                    }
                    _ if matches!(app.hosting.router, Router::Asking(_)) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            small(ui, "Asking your router\u{2026}");
                        });
                    }
                    Cloud::Failed(_) => {}
                    _ => widgets::warning(ui, p.red, "This PC has no network address, so there is no invite code."),
                },
            }
            match (&app.hosting.way, &app.hosting.router, &app.hosting.cloud) {
                (Way::Tunnel, _, Cloud::Failed(e)) => {
                    widgets::warning(ui, p.red, &format!("The tunnel didn't start: {e}."));
                    if primary_button(ui, Some(icon::REFRESH), "Try again").clicked() {
                        switch = Some(Way::Tunnel);
                    }
                }
                (Way::Router, Router::Failed(e), _) => {
                    widgets::warning(ui, p.orange, &format!("Your router couldn't open the port: {e}. The code above only works on your network."));
                    if primary_button(ui, None, "Use a Cloudflare tunnel instead").clicked() {
                        switch = Some(Way::Tunnel);
                    }
                }
                (Way::Router, Router::Open(r, _), _) if r.behind_another_router() => {
                    widgets::warning(ui, p.orange, "Your router is behind your provider's (CGNAT), so friends on the internet can't reach you this way.");
                    if primary_button(ui, None, "Use a Cloudflare tunnel instead").clicked() {
                        switch = Some(Way::Tunnel);
                    }
                }
                (Way::Router, Router::Open(r, _), _) if r.permanent => {
                    widgets::warning(ui, p.orange, "This router ignores time limits. If the app crashes, delete the rule in the router.");
                }
                (Way::Local, _, _) => {
                    small(ui, "Friend not on your network or VPN?");
                    if quiet_button(ui, None, "Use a Cloudflare tunnel instead").clicked() {
                        app.dialog = Some(Dialog::Invite);
                        app.invite_way = Way::Tunnel;
                    }
                }
                _ => {}
            }
            if app.hosting.way != Way::Tunnel {
                if let Some(port) = app.node.port() {
                    egui::CollapsingHeader::new("Or give them your address").show(ui, |ui| {
                        for (adapter, ip) in &app.addresses {
                            ui.horizontal(|ui| {
                                ui.monospace(format!("{ip}:{port}"));
                                small(ui, safe::clean_text(adapter, 60));
                            });
                        }
                    });
                }
            }
        });
    });
    if let Some(way) = switch {
        // The tunnel needs its own yes the first time.
        if way == Way::Tunnel && app.hosting.way != Way::Tunnel {
            app.invite_way = Way::Tunnel;
            app.dialog = Some(Dialog::Invite);
        } else {
            app.start_hosting(ctx, way);
        }
    }
    if stop {
        app.stop_hosting(ctx);
    }
    if app.hosting.on_public && app.node.port().is_some() {
        widgets::warning(ui, pal_ui(ui).orange, notice::PUBLIC_NETWORK);
        ui.add_space(8.0);
    }
    super::reconnect::visibility(app, ui);
}

fn join(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 100.0).max(110.0);
        let hint = widgets::hint(ui, "Invite code or address");
        let edit = ui.add_sized(
            [width, 32.0],
            egui::TextEdit::singleline(&mut app.target)
                .hint_text(hint)
                .vertical_align(egui::Align::Center),
        );
        // A pasted code is complete, so there is nothing left to press.
        let pasted = edit.changed() && invite::decode(&app.target).is_some();
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let idle = app.connecting.is_none();
        let go = button_if(ui, idle, Tone::Primary, None, "Join");
        if idle && (go || enter || pasted) && !app.target.trim().is_empty() {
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
        let Some(code) = invite::decode(&text) else {
            return app.note(false, "That invite code is incomplete or damaged");
        };
        app.target.clear();
        app.again.trying = None;
        app.again.dialing = Some(crate::known::Reach::invite(&code));
        let direct: Vec<SocketAddr> = code.addrs.into_iter().map(SocketAddr::V4).collect();
        match code.tunnel {
            Some(host) => {
                app.connecting = Some("Connecting through their Cloudflare tunnel\u{2026}".into());
                app.node.connect_through(direct, host, code.key);
            }
            None => {
                app.connecting = Some("Connecting\u{2026}".into());
                app.node.connect(direct, Some(code.key));
            }
        }
    } else {
        match net::parse_address(&text, invite::DEFAULT_PORT) {
            Ok(addrs) => app.dialog = Some(Dialog::TypedAddress(addrs)),
            Err(e) => app.note(false, e),
        }
    }
}

fn share_list(app: &mut App, ui: &mut egui::Ui) {
    widgets::section(ui, Some("Clips your friends can browse"), |s| {
        s.row("Your share list", notice::SHARE_LIST, |ui| {
            if quiet_button(ui, Some(icon::ADD), "Add clips").clicked() {
                app.open_picker(Target::ShareList);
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
