//! Setup and help: everything needed to get sharing working.

use super::{background, take, App, Slot, Tab};
use crate::look::theme::{icon, pal_ui};
use crate::look::widgets::{self, button_if, quiet_button, small, Section, Tone};
use crate::{net, notice};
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
}

fn steps(s: &mut Section, list: &[(&str, &str)]) {
    for (i, (title, text)) in list.iter().enumerate() {
        s.row(&format!("{}. {title}", i + 1), text, |_| {});
    }
}

fn command(s: &mut Section, title: &str, line: &str) {
    s.row(title, line, |ui| {
        if quiet_button(ui, Some(icon::COPY), "Copy").clicked() {
            ui.output_mut(|o| o.copied_text = line.to_string());
        }
    });
}

pub fn show(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    super::heading(
        app,
        ui,
        "Setup & help",
        "Everything needed to get sharing working.",
    );
    if let Some(got) = take(&mut app.help.check) {
        app.help.result = Some(match got {
            Ok(ip) if net::is_home_address(ip.into()) => (
                false,
                "Your router answers, but it sits behind another router (often your provider's, \
                 called CGNAT). Friends on the internet can't reach you directly. Use a VPN or a vault."
                    .into(),
            ),
            Ok(ip) => (
                true,
                format!("Your router answers and your public address is {ip}. Opening a port for the internet should work."),
            ),
            Err(e) => (false, format!("No luck: {e}.")),
        });
    }
    widgets::section(ui, Some("Share with a friend"), |s| {
        steps(
            s,
            &[
                ("You both install Clip sharing", "Your friend needs the add-on too, and both of you keep SimpleClip open."),
                ("One of you opens a port", "Friends > Open a port. Copy the invite code and send it privately."),
                ("The other pastes it", "Friends > Or connect to a friend > Connect."),
                ("Check the code, then allow", "Both screens show a safety code. Read it to each other before pressing Allow."),
                ("Send clips", "Press Send clips, or use Share with friend on any clip. Your friend accepts each one."),
            ],
        );
        s.row("Ready?", "Go to Friends and open a port.", |ui| {
            if button_if(ui, true, Tone::Primary, Some(icon::SHARE), "Go to Friends") {
                app.tab = Tab::Friends;
            }
        });
    });
    widgets::section(ui, Some("Which way will work"), |s| {
        for (place, what) in [
            ("Same home network", "Open a port and leave the router box off."),
            ("Same VPN (Tailscale, Nebula, WireGuard)", "The same. Leave the router box off."),
            ("Somewhere else", "Tick \"Also open the port on my router\". It needs UPnP and a public address."),
            ("Router without UPnP", "Forward the TCP port below to this PC yourself, then give your friend your-public-address:port."),
            ("Provider uses CGNAT", "A direct connection can't work. Use a VPN or a vault."),
        ] {
            s.row(place, what, |_| {});
        }
    });
    widgets::section(ui, Some("This PC"), |s| {
        let busy = app.help.check.is_some();
        s.row(
            "Check my router",
            "Asks your router if it can open ports. Nothing is opened.",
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
        let open = app.node.port();
        let hint = match open {
            Some(_) => "Close the port to change it.",
            None => "TCP. Change it only if something else uses it. Press Enter to save.",
        };
        s.row("Port number", hint, |ui| {
            if app.help.port_text.is_empty() {
                app.help.port_text = app.settings.port().to_string();
            }
            let edit = ui.add_enabled(
                open.is_none(),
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
        let port = app.settings.port();
        for (adapter, ip) in &app.addresses {
            let line = format!("{ip}:{port}");
            s.row(&line, &crate::safe::clean_text(adapter, 60), |ui| {
                if quiet_button(ui, Some(icon::COPY), "Copy").clicked() {
                    ui.output_mut(|o| o.copied_text = line.clone());
                }
            });
        }
        s.row(
            "Windows Firewall",
            "If a friend can't reach you, allow sc-share on private networks. This can need an administrator.",
            |ui| {
                if quiet_button(ui, None, "Open firewall settings").clicked() {
                    if let Err(e) = std::process::Command::new("control.exe").arg("firewall.cpl").spawn() {
                        app.note(false, format!("Couldn't open it: {e}"));
                    }
                }
            },
        );
    });
    widgets::section(ui, Some("Use a vault"), |s| {
        steps(
            s,
            &[
                ("Get a vault key", "Whoever runs the server makes one for you. It starts with SCV1-."),
                ("Add it", "Vault > paste the key > Add vault."),
                ("Use it like a folder", "Upload, drag clips in, make folders. Shared is for everyone, My folder is hidden from other members."),
            ],
        );
    });
    widgets::section(ui, Some("Run your own vault"), |s| {
        s.row(
            "What you need",
            "A Linux computer that stays on, with Python 3.9 or newer and SSH.",
            |ui| {
                if quiet_button(ui, None, "Full guide").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(SERVER_URL));
                }
            },
        );
        command(s, "Install it (run in the vault folder)", DEPLOY);
        command(
            s,
            "Make a key for each person (run on the server)",
            MAKE_KEY,
        );
        s.row(
            "Friends away from home",
            "Use a VPN, or a Cloudflare Tunnel for HTTPS. Never forward the vault's port on your router.",
            |_| {},
        );
    });
    widgets::section(ui, Some("If something goes wrong"), |s| {
        for (problem, answer) in [
            ("\"Couldn't reach\"", "Their window must be open with the port open. Then check Which way will work, and both firewalls."),
            ("The codes differ", "Disconnect. Someone may be in between."),
            ("\"Not let in\"", "They said no, or you asked again within a minute of a no. Wait and retry."),
            ("A clip is refused", "Only clips and screenshots up to 8 GB are accepted."),
            ("The vault says it is full", "Delete something, or ask the owner for more space."),
            ("Wrong vault key", "Ask the owner for a new one."),
        ] {
            s.row(problem, answer, |_| {});
        }
    });
    widgets::section(ui, Some("Removing it"), |s| {
        s.full(|ui| small(ui, notice::REMOVE));
    });
}
