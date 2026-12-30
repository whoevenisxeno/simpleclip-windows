//! Getting back to friends: the list of those you've connected with, one click
//! to reconnect or to let them reconnect, and, through a vault, who is sharing
//! right now.

use super::hosting::Way;
use super::modal::Dialog;
use super::{background, take, App, Slot};
use crate::invite::{self, Invite};
use crate::known::{self, Known, Reach};
use crate::look::theme::{icon, pal_ui};
use crate::look::widgets::{self, button_if, primary_button, quiet_button, small, Tone};
use crate::p2p::Peer;
use crate::vault::Client;
use crate::{media, notice, safe};
use eframe::egui;
use std::net::SocketAddr;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

/// How often to ask the vault who is sharing, while the list is on screen.
const ASK_EVERY: Duration = Duration::from_secs(12);
/// The vault forgets us after 90 s, so we say we are here well within that.
const SAY_EVERY: Duration = Duration::from_secs(30);

/// Someone on the vault who is sharing now.
#[derive(Debug, Clone)]
pub struct Here {
    /// Their name on the vault.
    pub user: String,
    pub invite: Invite,
}

type Asked = Result<Vec<(String, String)>, String>;

enum Say {
    /// The vault and the code to tell it, or nothing: we stopped sharing.
    Now(Option<(Client, String)>),
    /// Take back what was said, and answer when done.
    Leave(Sender<()>),
}

/// Keeps the vault told while we share. It has its own thread because the
/// window isn't drawn while minimised, and sharing carries on.
pub struct Announcer {
    send: Sender<Say>,
    last: Option<String>,
}

impl Default for Announcer {
    fn default() -> Self {
        let (send, orders) = mpsc::channel();
        std::thread::spawn(move || {
            let mut wanted: Option<(Client, String)> = None;
            let mut told: Option<Client> = None;
            loop {
                let order = orders.recv_timeout(SAY_EVERY);
                match order {
                    Ok(Say::Now(next)) => wanted = next,
                    Ok(Say::Leave(done)) => {
                        if let Some(client) = told.take() {
                            let _ = client.stop_sharing();
                        }
                        let _ = done.send(());
                        return;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                match &wanted {
                    Some((client, code)) => {
                        if client.say_sharing(code).is_ok() {
                            told = Some(client.clone());
                        }
                    }
                    None => {
                        if let Some(client) = told.take() {
                            let _ = client.stop_sharing();
                        }
                    }
                }
            }
        });
        Self { send, last: None }
    }
}

impl Announcer {
    /// Only changes are passed on. The thread repeats them by itself.
    fn set(&mut self, wanted: Option<(Client, String)>) {
        let code = wanted.as_ref().map(|w| w.1.clone());
        if code != self.last {
            self.last = code;
            let _ = self.send.send(Say::Now(wanted));
        }
    }

    /// Before the program ends, so friends don't see us as still sharing.
    pub fn leave(&self) {
        let (done, wait) = mpsc::channel();
        if self.send.send(Say::Leave(done)).is_ok() {
            let _ = wait.recv_timeout(Duration::from_secs(3));
        }
    }
}

#[derive(Default)]
pub struct Reconnect {
    pub announcer: Announcer,
    here: Vec<Here>,
    asking: Option<Slot<Asked>>,
    next_ask: Option<Instant>,
    /// How the connection now being made was addressed.
    pub dialing: Option<Reach>,
    /// The friend a reconnect is for, to say something useful if it fails.
    pub trying: Option<String>,
}

fn now() -> u64 {
    media::unix_secs(SystemTime::now())
}

impl App {
    /// A friend is connected and their identity is settled: remember them.
    pub fn remember_friend(&mut self, peer: &Peer, incoming: bool) {
        let reach = match self.again.dialing.take() {
            Some(reach) if !incoming => reach,
            other => {
                self.again.dialing = other;
                Reach::came_from(&peer.addr)
            }
        };
        let key = safe::hex(&peer.key);
        known::remember(&mut self.settings.known, &key, &peer.name, reach, now());
        self.store();
    }

    /// Keeps the vault told whether we are sharing, if you chose that.
    pub fn announce(&mut self) {
        let wanted = if self.settings.prefs.show_on_vault {
            self.vault.client().zip(self.invite_code())
        } else {
            None
        };
        self.again.announcer.set(wanted);
    }

    fn ask_vault(&mut self, ctx: &egui::Context) {
        if let Some(got) = take(&mut self.again.asking) {
            // An older vault doesn't know the question: nobody is shown.
            self.again.here = got
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(user, code)| {
                    let invite = known::from_vault(invite::decode(&code)?)?;
                    (invite.key != self.node.public_key()).then_some(Here { user, invite })
                })
                .collect();
        }
        let due = self.again.next_ask.is_none_or(|at| Instant::now() >= at);
        if due && self.again.asking.is_none() {
            self.again.next_ask = Some(Instant::now() + ASK_EVERY);
            match self.vault.client() {
                Some(client) => {
                    self.again.asking = Some(background(ctx, move || client.who_is_sharing()));
                }
                None => self.again.here.clear(),
            }
        }
        ctx.request_repaint_after(ASK_EVERY);
    }

    /// Connects to a computer known by its key. A key only the vault gave us
    /// still has to be compared with the friend.
    fn dial(&mut self, name: &str, direct: Vec<SocketAddr>, tunnel: Option<String>, key: [u8; 32]) {
        let hex = safe::hex(&key);
        let known = self.settings.known.iter().any(|f| f.key == hex);
        self.again.trying = Some(name.to_string());
        self.again.dialing = Some(Reach {
            addrs: Reach::typed(&direct).addrs,
            tunnel: tunnel.clone(),
            dialled: true,
        });
        let verb = if known { "Reconnecting" } else { "Connecting" };
        self.connecting = Some(format!("{verb} to {name}\u{2026}"));
        match tunnel {
            Some(host) => self.node.connect_through(direct, host, key, known),
            None => self.node.connect(direct, Some(key), known),
        }
    }

    fn join_here(&mut self, name: &str, invite: &Invite) {
        let direct = invite.addrs.iter().copied().map(SocketAddr::V4).collect();
        self.dial(name, direct, invite.tunnel.clone(), invite.key);
    }

    fn try_again(&mut self, friend: &Known) {
        let Some(key) = safe::unhex(&friend.key).and_then(|k| <[u8; 32]>::try_from(k).ok()) else {
            return self.note(
                false,
                "That saved friend is damaged. Forget and invite again",
            );
        };
        let direct = friend.addrs.iter().copied().map(SocketAddr::V4).collect();
        self.dial(&friend.name, direct, friend.tunnel.clone(), key);
    }
}

/// Lets friends who know you come back: one click, the same way as last time.
fn online_row(app: &mut App, s: &mut widgets::Section, ctx: &egui::Context) {
    if app.node.port().is_some() {
        return;
    }
    let way = app.settings.prefs.last_way;
    let (label, how) = match way {
        Some(Way::Local) => ("Go online", "on your network or VPN"),
        Some(Way::Router) => ("Go online", "through your router"),
        Some(Way::Tunnel) => ("Go online", "through a Cloudflare tunnel"),
        None => ("Go online\u{2026}", ""),
    };
    let start = match way {
        Some(_) => format!("Shares {how}, as last time."),
        None => "The first time, you choose how.".to_string(),
    };
    let hint = format!("{start} You still approve anyone not on your Always allow list.");
    s.row("Let them reconnect to you", &hint, |ui| {
        if primary_button(ui, Some(icon::SHARE), label).clicked() {
            match way {
                Some(way) => app.start_hosting(ctx, way),
                None => app.dialog = Some(Dialog::Invite),
            }
        }
        if way.is_some() && quiet_button(ui, None, "Another way").clicked() {
            app.dialog = Some(Dialog::Invite);
        }
    });
}

enum Act {
    Join(String, Invite),
    Try(Known),
    Forget(String),
    LetIn(Known, bool),
}

/// The friends you can get back to, those sharing now first.
pub fn show(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    app.ask_vault(ctx);
    let connected: Vec<String> = app.conns.iter().map(|c| safe::hex(&c.peer.key)).collect();
    let blocked: Vec<String> = app.settings.blocked.iter().map(|f| f.key.clone()).collect();
    let away = |key: &String| !connected.contains(key) && !blocked.contains(key);
    let here = app.again.here.clone();
    let here_for = |key: &str| here.iter().find(|h| safe::hex(&h.invite.key) == key);
    let mut friends: Vec<Known> = app
        .settings
        .known
        .iter()
        .filter(|f| away(&f.key))
        .cloned()
        .collect();
    friends.sort_by_key(|f| here_for(&f.key).is_none());
    // Vault members sharing now whom you haven't connected with yet.
    let new: Vec<&Here> = here
        .iter()
        .filter(|h| {
            let key = safe::hex(&h.invite.key);
            away(&key) && !app.settings.known.iter().any(|f| f.key == key)
        })
        .collect();
    if friends.is_empty() && new.is_empty() {
        return;
    }
    let idle = app.connecting.is_none();
    let mut act = None;
    widgets::section(ui, Some("Your friends"), |s| {
        for h in &new {
            let hint = "Sharing now on your vault. You haven't connected before, so compare the safety code with them.";
            s.row(&h.user, hint, |ui| {
                if button_if(ui, idle, Tone::Primary, None, "Join") {
                    act = Some(Act::Join(h.user.clone(), h.invite.clone()));
                }
            });
        }
        for friend in &friends {
            let online = here_for(&friend.key);
            let hint = match online {
                Some(h) => format!("Sharing now  \u{2022}  {} on your vault", h.user),
                None => format!("Connected {}", known::ago(friend.last, now())),
            };
            s.row(&friend.name, &hint, |ui| {
                if online.is_some() {
                    widgets::dot(ui, pal_ui(ui).green);
                }
                ui.menu_button("More", |ui| {
                    widgets::menu_style(ui);
                    let trusted = app.settings.friends.iter().any(|f| f.key == friend.key);
                    let mut always = trusted;
                    if ui
                        .checkbox(&mut always, "Let them in without asking")
                        .on_hover_text(notice::ALWAYS)
                        .changed()
                    {
                        act = Some(Act::LetIn(friend.clone(), always));
                        ui.close_menu();
                    }
                    if widgets::menu_item(ui, "Forget") {
                        act = Some(Act::Forget(friend.key.clone()));
                        ui.close_menu();
                    }
                });
                match online {
                    Some(h) => {
                        if button_if(ui, idle, Tone::Primary, None, "Join") {
                            act = Some(Act::Join(friend.name.clone(), h.invite.clone()));
                        }
                    }
                    None if friend.can_be_tried() => {
                        let go = button_if(ui, idle, Tone::Quiet, Some(icon::REFRESH), "Reconnect");
                        if go {
                            act = Some(Act::Try(friend.clone()));
                        }
                    }
                    None => small(ui, "Go online so they can reach you"),
                }
            });
        }
        online_row(app, s, ctx);
    });
    ui.add_space(14.0);
    match act {
        Some(Act::Join(name, invite)) => app.join_here(&name, &invite),
        Some(Act::Try(friend)) => app.try_again(&friend),
        Some(Act::Forget(key)) => {
            app.settings.known.retain(|f| f.key != key);
            app.settings.friends.retain(|f| f.key != key);
            app.store();
        }
        Some(Act::LetIn(friend, on)) => {
            app.settings.friends.retain(|f| f.key != friend.key);
            if on {
                app.settings.friends.push(crate::data::Friend {
                    name: friend.name,
                    key: friend.key,
                });
            }
            app.store();
        }
        None => {}
    }
}

/// The switch on the invite card for being seen on the vault.
pub fn visibility(app: &mut App, ui: &mut egui::Ui) {
    if !app.vault.connected() {
        return;
    }
    let mut on = app.settings.prefs.show_on_vault;
    ui.horizontal(|ui| {
        if widgets::toggle(ui, &mut on).changed() {
            app.settings.prefs.show_on_vault = on;
            app.store();
        }
        ui.label("Let people on your vault join without a code");
    });
    small(ui, notice::ON_VAULT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// A stand-in vault that notes what it is told.
    fn stand_in() -> (Client, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (heard, hears) = mpsc::channel();
        std::thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                let heard = heard.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(socket.try_clone().unwrap());
                    let mut socket = socket;
                    loop {
                        let mut first = String::new();
                        if reader.read_line(&mut first).unwrap_or(0) == 0 {
                            return;
                        }
                        let mut length = 0usize;
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                                break;
                            }
                            if let Some(n) =
                                line.to_ascii_lowercase().strip_prefix("content-length:")
                            {
                                length = n.trim().parse().unwrap_or(0);
                            }
                        }
                        let mut body = vec![0u8; length];
                        reader.read_exact(&mut body).unwrap();
                        let method = first.split(" HTTP").next().unwrap_or_default().to_string();
                        let _ = heard.send(format!("{method} {}", String::from_utf8_lossy(&body)));
                        let _ = socket.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
                        );
                    }
                });
            }
        });
        (Client::new(&url, "token-token-token-token").unwrap(), hears)
    }

    #[test]
    fn the_vault_is_told_when_sharing_starts_changes_and_ends_without_any_window() {
        let (client, hears) = stand_in();
        let wait = || hears.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut announcer = Announcer::default();
        announcer.set(Some((client.clone(), "SC1-one".into())));
        assert_eq!(wait(), r#"PUT /v1/sharing {"code":"SC1-one"}"#);
        // The same again, as on every frame, says nothing new.
        for _ in 0..50 {
            announcer.set(Some((client.clone(), "SC1-one".into())));
        }
        assert!(hears.recv_timeout(Duration::from_millis(500)).is_err());
        announcer.set(Some((client.clone(), "SC1-two".into())));
        assert_eq!(wait(), r#"PUT /v1/sharing {"code":"SC1-two"}"#);
        announcer.set(None);
        assert_eq!(wait(), "DELETE /v1/sharing ");
        // Quitting while sharing takes it back before the program ends.
        announcer.set(Some((client, "SC1-three".into())));
        assert!(wait().starts_with("PUT"));
        announcer.leave();
        assert_eq!(hears.try_recv().unwrap(), "DELETE /v1/sharing ");
    }
}
