//! Test mode: with SC_SHARE_SHOT=<folder>, walk the screens with made-up data,
//! save a picture of each and quit. Nothing real is read, saved or opened.

use super::modal::Dialog;
use super::{App, Conn, Tab};
use crate::p2p::Peer;
use crate::vault::{Entry, Info};
use eframe::egui;
use std::path::PathBuf;
use std::time::Instant;

const SCREENS: &[&str] = &[
    "welcome",
    "friends",
    "open-port",
    "request",
    "vault",
    "help",
    "safety",
];
const SETTLE: u32 = 8;

pub struct Shots {
    out: PathBuf,
    at: usize,
    frames: u32,
}

fn demo_peer() -> Peer {
    Peer {
        session: 1,
        name: "Alex".into(),
        addr: "192.0.2.24".into(),
        key: [42; 32],
        safety: "7F3A-91C2-D04B".into(),
    }
}

fn set_up(app: &mut App, name: &str) {
    app.settings = Default::default();
    app.settings.name = "Player".into();
    app.settings.download_dir = Some(PathBuf::from(r"Videos\SimpleClip\Shared with me"));
    app.settings.terms = if name == "welcome" {
        0
    } else {
        crate::data::TERMS
    };
    app.addresses = vec![("Ethernet".into(), "192.0.2.10".parse().expect("fixed"))];
    app.dialog = None;
    app.requests.clear();
    app.conns.clear();
    app.tab = Tab::Friends;
    app.notes.clear();
    match name {
        "friends" => app.conns.push(Conn {
            peer: demo_peer(),
            verified: true,
        }),
        "open-port" => {
            app.want_router = true;
            app.dialog = Some(Dialog::OpenPort);
        }
        "request" => app.requests.push((demo_peer(), Instant::now())),
        "vault" => {
            app.tab = Tab::Vault;
            let info = Info {
                name: "Friends vault".into(),
                user: "player".into(),
                role: "member".into(),
                quota: 100_000_000_000,
                used: 23_400_000_000,
                user_used: 4_100_000_000,
                trash_days: 7,
                ..Default::default()
            };
            let entry = |name: &str, dir: bool, owner: &str, size: u64, can_change: bool| Entry {
                name: name.into(),
                dir,
                owner: owner.into(),
                size,
                can_change,
            };
            app.vault.demo(
                info,
                vec![
                    entry("best of november", true, "alex", 0, false),
                    entry("sample-ace.mp4", false, "player", 48_000_000, true),
                    entry("sample-clutch.mp4", false, "alex", 61_500_000, false),
                ],
            );
        }
        "help" => app.tab = Tab::Help,
        "safety" => app.tab = Tab::Safety,
        _ => {}
    }
}

impl Shots {
    pub fn from_env() -> Option<Self> {
        let out = PathBuf::from(std::env::var_os("SC_SHARE_SHOT")?);
        Some(Self {
            out,
            at: 0,
            frames: 0,
        })
    }

    pub fn step(&mut self, app: &mut App, ctx: &egui::Context) {
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let _ = save(&self.out.join(format!("{}.png", SCREENS[self.at])), &image);
            self.at += 1;
            self.frames = 0;
        }
        let Some(name) = SCREENS.get(self.at) else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        if self.frames == 0 {
            set_up(app, name);
        }
        self.frames += 1;
        if self.frames == SETTLE {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        }
        ctx.request_repaint();
    }
}

fn save(
    path: &std::path::Path,
    image: &egui::ColorImage,
) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(path.parent().ok_or("no folder")?)?;
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, image.size[0] as u32, image.size[1] as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
    encoder.write_header()?.write_image_data(&bytes)?;
    Ok(())
}
