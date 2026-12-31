//! Setup: your settings, help getting connected, and everything about safety.
//! Also the agreement shown before first use.

use super::modal::Dialog;
use super::{background, take, App, Slot};
use crate::data::Quality;
use crate::data::{self, Friend};
use crate::look::theme::{self, icon, pal_ui};
use crate::look::widgets::{self, button_if, quiet_button, small, Section, Tone};
use crate::{net, notice, shrink, wire};
use eframe::egui::{self, FontId, RichText};
use std::net::Ipv4Addr;

const SERVER_URL: &str =
    "https://github.com/whoevenisxeno/simpleclip-windows/tree/main/addons/share/vault";
const MAKE_KEY: &str =
    "python3 ~/sc-vault/server.py --root ~/sc-vault/data add-user NAME --url ADDRESS";
const DEPLOY: &str = "./deploy.sh you@your-server --quota-gb 100 --lan";

#[derive(Default)]
pub struct HelpState {
    pub port_text: String,
    check: Option<Slot<Result<Ipv4Addr, String>>>,
    result: Option<(bool, String)>,
    pub test: Option<Slot<bool>>,
}

fn switch(s: &mut Section, title: &str, hint: &str, on: &mut bool) -> bool {
    let mut changed = false;
    s.row(title, hint, |ui| {
        changed = widgets::toggle(ui, on).changed()
    });
    changed
}

/// Your sign-in on the vault's web page. The app has the key, so it decides.
fn web_page(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let Some(info) = app.vault.info.clone() else {
        return;
    };
    let Some(web) = info.web else {
        return;
    };
    let url = app.vault.client().map(|c| c.url().to_string());
    let (mut set, mut remove, mut sign_out) = (false, false, false);
    widgets::section(ui, Some("Vault web page"), |s| {
        s.row(
            "Watch in a browser",
            "Your vault key can do everything there. A password can only watch.",
            |ui| {
                if let Some(url) = &url {
                    if quiet_button(ui, None, "Open").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                }
            },
        );
        let hint = format!(
            "{} Your name there: {}",
            if web.password { "On." } else { "Not set." },
            info.user
        );
        s.row("Password", &hint, |ui| {
            let long = (8..=200).contains(&app.vault.web_password.chars().count());
            let action = if web.password { "Change" } else { "Set" };
            set = button_if(ui, long, Tone::Primary, None, action);
            let hint = widgets::hint(ui, "8 characters or more");
            ui.add(
                egui::TextEdit::singleline(&mut app.vault.web_password)
                    .password(true)
                    .hint_text(hint)
                    .desired_width(170.0),
            );
            remove = web.password && quiet_button(ui, None, "Remove").clicked();
        });
        if web.sessions > 0 {
            let hint = format!(
                "You are signed in on {} browser{}. The app stays connected.",
                web.sessions,
                if web.sessions == 1 { "" } else { "s" }
            );
            s.row("Sign out everywhere", &hint, |ui| {
                sign_out = quiet_button(ui, None, "Sign out").clicked();
            });
        }
    });
    if set {
        let password = std::mem::take(&mut app.vault.web_password);
        app.vault
            .act(ctx, move |c| c.set_web_password(Some(&password)));
    } else if remove {
        app.vault.act(ctx, |c| c.set_web_password(None));
    } else if sign_out {
        app.vault.act(ctx, |c| c.sign_out_web());
    }
}

/// How sharing behaves.
fn preferences(app: &mut App, ui: &mut egui::Ui) {
    let before = app.settings.prefs.clone();
    let mut prefs = before.clone();
    widgets::section(ui, Some("Uploading to a vault"), |s| {
        switch(
            s,
            "Compress clips",
            "Saves vault space and loads much faster for others. The clips on your PC stay as they are. A compressed copy has one sound track, with all of yours mixed.",
            &mut prefs.compress,
        );
        if prefs.compress {
            let size = format!(
                "About {} MB a minute. Clips already that small are left alone.",
                shrink::minute_mb(prefs.quality)
            );
            s.row("Quality", &size, |ui| {
                widgets::segmented(
                    ui,
                    &mut prefs.quality,
                    &[
                        (Quality::Small, "Small"),
                        (Quality::Balanced, "Balanced"),
                        (Quality::High, "High"),
                    ],
                );
            });
            s.row(
                "Frame rate",
                "A lower limit looks sharper at the same size.",
                |ui| {
                    widgets::segmented(
                        ui,
                        &mut prefs.max_fps,
                        &[(0, "Keep"), (60, "60"), (30, "30")],
                    );
                },
            );
        }
    });
    widgets::section(ui, Some("What goes with your clips"), |s| {
        switch(
            s,
            "Send bookmarks and descriptions",
            "To vaults and friends. Off, only the preview, game and date go along.",
            &mut prefs.send_details,
        );
    });
    widgets::section(ui, Some("Watching vault clips"), |s| {
        switch(
            s,
            "Click to watch",
            "Off, clicking a clip opens its details, and Watch is in its menu.",
            &mut prefs.click_watches,
        );
        switch(
            s,
            "Start playing by itself",
            "Off, a clip loads and waits for you.",
            &mut prefs.autoplay,
        );
        switch(
            s,
            "Load the whole clip",
            "Keeps loading while paused, so jumping around is instant. Off saves data and loads only what is coming up. It is held in memory, never saved.",
            &mut prefs.load_all,
        );
    });
    let mut test = false;
    widgets::section(ui, Some("Notifications"), |s| {
        switch(
            s,
            "Show a popup",
            "When a friend wants to connect or to send you a clip and you aren't looking at Sharing. It is SimpleClip's clip saved card, so it shows over most games and needs the recorder running.",
            &mut prefs.notify_popup,
        );
        switch(
            s,
            "Play a sound",
            "The Windows notification sound.",
            &mut prefs.notify_sound,
        );
        s.row(
            "Try it",
            "The taskbar button flashes too. Sharing has to stay open in SimpleClip, which may be minimised.",
            |ui| {
                test = quiet_button(ui, None, "Send a test").clicked();
            },
        );
    });
    if test {
        app.test_notification(ui.ctx());
    }
    widgets::section(ui, Some("Sharing with friends"), |s| {
        s.row(
            "Turn off when nobody is connected",
            "Closes the port or tunnel for you after this long.",
            |ui| {
                widgets::segmented(
                    ui,
                    &mut prefs.close_after_min,
                    &[
                        (15, "15 min"),
                        (30, "30 min"),
                        (60, "1 hour"),
                        (120, "2 hours"),
                    ],
                );
            },
        );
    });
    if prefs != before {
        let details = prefs.send_details != before.send_details;
        app.settings.prefs = prefs;
        app.store();
        // The share list was described under the old choice.
        if details {
            app.node.set_shares(&app.share_paths);
        }
    }
}

impl App {
    fn test_notification(&mut self, ctx: &egui::Context) {
        let switches = self.alerts.clone();
        self.help.test = Some(background(ctx, move || {
            super::alert::show(
                &switches,
                "Marco wants to connect",
                "This is a test from Sharing",
            )
        }));
    }
}

/// Laid out like SimpleClip's setup guide.
pub fn first_run(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let width = ui.available_width().min(620.0);
        let side = (ui.available_width() - width) / 2.0;
        ui.horizontal(|ui| {
            ui.add_space(side);
            ui.vertical(|ui| {
                ui.set_width(width);
                let p = pal_ui(ui);
                ui.add_space(24.0);
                widgets::badge(ui, icon::SHARE, 56.0, p.accent);
                ui.add_space(6.0);
                ui.label(RichText::new("Before you use Clip sharing").font(FontId::new(30.0, theme::semibold())).color(p.text));
                ui.label(RichText::new("It connects your PC to other computers. Read each one and switch it on to continue.").color(p.text_2));
                ui.add_space(12.0);
                widgets::section(ui, None, |s| {
                    for (i, (title, text)) in notice::AGREE.iter().enumerate() {
                        s.full(|ui| {
                            ui.horizontal(|ui| {
                                let color = [p.accent, p.orange, p.red, p.text_2][i % 4];
                                let glyph = [icon::SHARE, icon::CAMERA, icon::SAVE, icon::SETTINGS][i % 4];
                                widgets::badge(ui, glyph, 36.0, color);
                                let text_width = ui.available_width() - 72.0 - 46.0;
                                ui.vertical(|ui| {
                                    ui.set_width(text_width);
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    ui.add(egui::Label::new(RichText::new(*title).font(FontId::new(14.5, theme::semibold()))).wrap());
                                    small(ui, *text);
                                });
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    widgets::toggle(ui, &mut app.agree[i]).on_hover_text("I understand");
                                });
                            });
                        });
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    let all = app.agree.iter().all(|a| *a);
                    if button_if(ui, all, Tone::Primary, None, "I understand, continue") {
                        app.settings.terms = data::TERMS;
                        app.store();
                    }
                    if !app.is_page() && quiet_button(ui, None, "Close").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        });
    });
}

fn people(s: &mut Section, list: &mut Vec<Friend>, label: &str, action: &str) -> bool {
    let mut remove = None;
    for (i, f) in list.iter().enumerate() {
        let id = f
            .key_bytes()
            .map(|k| wire::fingerprint(&k))
            .unwrap_or_default();
        s.row(&f.name, &format!("{label}  \u{2022}  ID {id}"), |ui| {
            if quiet_button(ui, None, action).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        list.remove(i);
    }
    remove.is_some()
}

/// A guide that stays folded until wanted.
fn guide(s: &mut Section, title: &str, rows: &[(&str, &str)], extra: impl FnOnce(&mut egui::Ui)) {
    s.full(|ui| {
        egui::CollapsingHeader::new(
            RichText::new(title).font(FontId::new(14.0, theme::semibold())),
        )
        .id_salt(title)
        .show(ui, |ui| {
            for (head, text) in rows {
                ui.add_space(4.0);
                ui.label(RichText::new(*head).size(13.5));
                small(ui, *text);
            }
            extra(ui);
        });
    });
}

fn command(ui: &mut egui::Ui, title: &str, line: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).size(13.5));
    ui.horizontal_wrapped(|ui| {
        ui.monospace(line);
        if quiet_button(ui, Some(icon::COPY), "Copy").clicked() {
            ui.output_mut(|o| o.copied_text = line.to_string());
        }
    });
}

pub fn show(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    super::heading(app, ui, "Setup", "Your settings, help and safety.");
    if let Some(got) = take(&mut app.help.check) {
        app.help.result = Some(match got {
            Ok(ip) if net::is_home_address(ip.into()) => (
                false,
                "Your router answers but sits behind your provider's (CGNAT). Use a Cloudflare tunnel or a vault.".into(),
            ),
            Ok(ip) => (true, format!("Your router can open ports. Your public address is {ip}.")),
            Err(e) => (false, format!("No luck: {e}. Use a Cloudflare tunnel or a vault.")),
        });
    }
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
        let folder = app.settings.download_dir().display().to_string();
        s.row("Received clips are saved in", &folder, |ui| {
            if quiet_button(ui, None, "Change\u{2026}").clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                    app.settings.download_dir = Some(d);
                    app.store();
                }
            }
            if app.settings.download_dir.is_some()
                && quiet_button(ui, None, "Use the default").clicked()
            {
                app.settings.download_dir = None;
                app.store();
            }
        });
        if let Some(url) = app.settings.vault.as_ref().map(|v| v.url.clone()) {
            s.row("Vault", &url, |ui| {
                if quiet_button(ui, None, "Forget this vault").clicked() {
                    app.dialog = Some(Dialog::ForgetVault);
                }
            });
        }
        if people(s, &mut app.settings.friends, "Always allow list", "Remove") {
            app.store();
        }
        if people(s, &mut app.settings.blocked, "Blocked", "Unblock") {
            app.store();
        }
    });
    if take(&mut app.help.test) == Some(false) {
        app.note(false, "No popup: SimpleClip's recorder isn't answering");
    }
    web_page(app, ui, ctx);
    preferences(app, ui);
    widgets::section(ui, Some("Connection"), |s| {
        let busy = app.help.check.is_some();
        s.row(
            "Check my router",
            "Asks whether it can open ports. Nothing is opened.",
            |ui| {
                if button_if(ui, !busy, Tone::Quiet, Some(icon::REFRESH), "Check") {
                    app.help.result = None;
                    app.help.check = Some(background(ctx, net::check_router));
                }
                if busy {
                    ui.spinner();
                }
            },
        );
        if let Some((good, text)) = &app.help.result {
            s.full(|ui| {
                let p = pal_ui(ui);
                widgets::warning(ui, if *good { p.green } else { p.orange }, text);
            });
        }
        let open = app.node.port().is_some();
        let hint = if open {
            "Turn sharing off to change it."
        } else {
            "TCP. Change it only if something else uses it, then press Enter."
        };
        s.row("Port number", hint, |ui| {
            if app.help.port_text.is_empty() {
                app.help.port_text = app.settings.port().to_string();
            }
            let edit = ui.add_enabled(
                !open,
                egui::TextEdit::singleline(&mut app.help.port_text)
                    .char_limit(5)
                    .desired_width(80.0),
            );
            if edit.lost_focus() {
                match app.help.port_text.trim().parse::<u16>() {
                    Ok(p) if p >= 1024 => {
                        app.settings.port = p;
                        app.store();
                    }
                    _ => app.note(false, "Use a port from 1024 to 65535"),
                }
                app.help.port_text = app.settings.port().to_string();
            }
        });
        s.row("Windows Firewall", "If a friend on your network can't reach you, allow sc-share on private networks. This can need an administrator.", |ui| {
            if quiet_button(ui, None, "Open firewall settings").clicked() {
                if let Err(e) = std::process::Command::new("control.exe").arg("firewall.cpl").spawn() {
                    app.note(false, format!("Couldn't open it: {e}"));
                }
            }
        });
    });
    widgets::section(ui, Some("Guides"), |s| {
        guide(s, "Which way should I invite?", &[
            ("Same network or VPN", "Fastest. Also for Tailscale, Nebula or WireGuard."),
            ("Through my router", "Direct over the internet. Needs UPnP and a public address."),
            ("Cloudflare quick tunnel", "Works almost anywhere with no router setup. Cloudflare carries the connection but can't read it. It can be slower, and Cloudflare offers quick tunnels for testing with no uptime promise."),
        ], |_| {});
        guide(
            s,
            "Run your own vault",
            &[(
                "What you need",
                "A Linux computer that stays on, with Python 3.9 or newer and SSH.",
            )],
            |ui| {
                command(ui, "Install it, from the vault folder", DEPLOY);
                command(ui, "Make a key for each person, on the server", MAKE_KEY);
                small(ui, "For friends away from home use a VPN or a Cloudflare Tunnel. Never forward the vault's port on your router.");
                if quiet_button(ui, None, "Full guide").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(SERVER_URL));
                }
            },
        );
        guide(s, "If something goes wrong", &[
            ("\"Couldn't reach\"", "Their sharing must be on. If direct connections fail, ask them to invite with a Cloudflare tunnel."),
            ("The codes differ", "Disconnect. Someone may be in between."),
            ("\"Not let in\"", "They said no, or you asked again within a minute of a no."),
            ("A clip is refused", "Only clips and screenshots up to 8 GB are accepted."),
            ("No previews", "SimpleClip's service makes them. Check that it's running."),
            ("Wrong vault key", "Ask the vault's owner for a new one."),
        ], |_| {});
    });
    widgets::section(ui, Some("Safety and privacy"), |s| {
        let warnings: Vec<(&str, &str)> = notice::AGREE
            .iter()
            .copied()
            .chain([
                ("Letting someone connect", notice::OPEN_PORT),
                ("Opening your router", notice::ROUTER),
                ("Cloudflare quick tunnels", notice::TUNNEL),
                ("Connecting by address", notice::TYPED_ADDRESS),
                ("Vaults", notice::VAULT_JOIN),
            ])
            .collect();
        guide(s, "All warnings", &warnings, |_| {});
        guide(
            s,
            "What is stored on this PC",
            &[("", notice::PRIVACY)],
            |_| {},
        );
        guide(s, "Removing the add-on", &[("", notice::REMOVE)], |_| {});
        s.row(
            "Delete all sharing data",
            "Your identity, friend lists and vault key. Clips stay.",
            |ui| {
                if quiet_button(ui, None, "Delete\u{2026}").clicked() {
                    app.dialog = Some(Dialog::WipeData);
                }
            },
        );
    });
}
