//! Test mode: with SC_SHARE_SHOT=<folder>, walk the screens with made-up data,
//! save a picture of each and quit. Nothing real is read, saved or opened.

use super::hosting::Way;
use super::library::{Group, Sort, View};
use super::modal::Dialog;
use super::picker::{item_of, Picker, Target};
use super::thumbs::Source;
use super::{App, Conn, Tab};
use crate::media::{LocalClip, Tag};
use crate::p2p::Peer;
use crate::vault::{Entry, Info, Meta};
use eframe::egui::{self, Color32};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

const SCREENS: &[&str] = &[
    "welcome",
    "vault",
    "vault-list",
    "vault-selected",
    "vault-games",
    "vault-details",
    "vault-files",
    "vault-files-open",
    "picker",
    "send",
    "friends",
    "invite",
    "connected",
    "request",
    "setup",
];
const SETTLE: u32 = 10;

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

/// A made-up picture, so previews have something to show.
fn gradient(a: [u8; 3], b: [u8; 3]) -> egui::ColorImage {
    let (w, h) = (320usize, 180usize);
    let pixels = (0..w * h)
        .map(|i| {
            let t = ((i % w) as f32 / w as f32 + (i / w) as f32 / h as f32) / 2.0;
            let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
            Color32::from_rgb(mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]))
        })
        .collect();
    egui::ColorImage {
        size: [w, h],
        pixels,
    }
}

const LOOKS: [([u8; 3], [u8; 3]); 5] = [
    ([66, 40, 92], [255, 74, 94]),
    ([16, 12, 44], [36, 196, 216]),
    ([240, 150, 70], [14, 32, 40]),
    ([228, 96, 66], [34, 36, 38]),
    ([36, 110, 80], [20, 22, 48]),
];

fn ago(hours: u64) -> SystemTime {
    SystemTime::now() - Duration::from_secs(hours * 3600)
}

fn tag(name: &str, color: [u8; 3]) -> Tag {
    Tag {
        name: name.into(),
        color,
    }
}

fn demo_vault(app: &mut App) {
    let info = Info {
        name: "Friends vault".into(),
        user: "player".into(),
        role: "member".into(),
        quota: 100_000_000_000,
        used: 23_400_000_000,
        user_used: 4_100_000_000,
        trash_days: 7,
        features: vec!["files".into()],
        other_files: true,
        ..Default::default()
    };
    let other = |name: &str, owner: &str, size: u64, hours: u64, mine: bool| Entry {
        name: name.into(),
        path: name.into(),
        owner: owner.into(),
        size,
        added: crate::media::unix_secs(ago(hours)),
        can_change: mine,
        other: true,
        ..Default::default()
    };
    let clip = |path: &str,
                owner: &str,
                size: u64,
                n: usize,
                game: &str,
                hours: u64,
                tags: Vec<Tag>,
                note: &str,
                mine: bool| Entry {
        name: path.rsplit('/').next().unwrap_or(path).into(),
        path: path.into(),
        owner: owner.into(),
        size,
        added: crate::media::unix_secs(ago(hours)),
        sha: format!("{n}").repeat(64),
        thumb: true,
        meta: Meta {
            game: game.into(),
            tags,
            note: note.into(),
            taken: crate::media::unix_secs(ago(hours)),
        },
        can_change: mine,
        dir: false,
        other: false,
    };
    let folder = |path: &str, owner: &str| Entry {
        name: path.into(),
        path: path.into(),
        owner: owner.into(),
        dir: true,
        ..Default::default()
    };
    let clutch = tag("Clutch", [48, 209, 88]);
    let funny = tag("Funny", [255, 214, 10]);
    app.vault.demo(
        info,
        vec![
            folder("Best of November", "alex"),
            folder("Tournament", "player"),
            clip(
                "sc-valorant-20261127-201500.mp4",
                "player",
                48_000_000,
                1,
                "Valorant",
                2,
                vec![clutch.clone(), funny.clone()],
                "1v3 on B site",
                true,
            ),
            clip(
                "sc-apex-20261127-183000.mp4",
                "alex",
                61_500_000,
                2,
                "Apex",
                4,
                vec![],
                "",
                false,
            ),
            clip(
                "triple kill from the roof.mp4",
                "sam",
                33_000_000,
                3,
                "Rainbowsix",
                27,
                vec![funny],
                "",
                false,
            ),
            clip(
                "sc-rainbowsix-20261125-220100.mp4",
                "player",
                27_400_000,
                4,
                "Rainbowsix",
                70,
                vec![clutch.clone()],
                "",
                true,
            ),
            other("crosshair-settings.txt", "alex", 1_900, 5, false),
            other("tournament-bracket.pdf", "player", 482_000, 30, true),
            other("keybinds-backup.zip", "sam", 3_400_000, 52, false),
            other("aim-trainer-setup.exe", "sam", 48_000_000, 70, false),
            clip(
                "Best of November/ace.mp4",
                "alex",
                52_000_000,
                5,
                "Valorant",
                90,
                vec![clutch],
                "",
                false,
            ),
        ],
    );
    for (n, look) in LOOKS.iter().enumerate() {
        let source = Source::Vault {
            sha: format!("{}", n + 1).repeat(64),
            path: String::new(),
        };
        app.thumbs.put(&source, gradient(look.0, look.1));
    }
}

fn demo_local(app: &mut App) -> Vec<LocalClip> {
    (0..5)
        .map(|n| {
            let path = PathBuf::from(format!("sample-{n}.mp4"));
            app.thumbs.put(
                &Source::Local(path.clone()),
                gradient(LOOKS[n].1, LOOKS[n].0),
            );
            LocalClip {
                path,
                name: format!(
                    "sc-{}-2026112{}-1{}1500.mp4",
                    ["valorant", "apex", "rainbowsix", "valorant", "apex"][n],
                    7 - n / 2,
                    n
                ),
                game: ["Valorant", "Apex", "Rainbowsix", "Valorant", "Apex"][n].into(),
                taken: ago(1 + n as u64 * 13),
                bytes: 20_000_000 + n as u64 * 7_000_000,
                is_image: false,
                folder: String::new(),
                tags: if n == 0 {
                    vec![tag("Clutch", [48, 209, 88])]
                } else {
                    vec![]
                },
                note: String::new(),
                edited: n == 3,
            }
        })
        .collect()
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
    app.send = None;
    app.picker = None;
    app.requests.clear();
    app.conns.clear();
    app.notes.clear();
    app.tab = Tab::Friends;
    demo_vault(app);
    // Dated in the future so it is never read again: the real library, with
    // the person's own bookmarks, must not appear in a picture.
    let made_up = crate::media::Library::parse(
        r#"{"bookmarks":[{"id":1,"name":"Clutch","color":[48,209,88]},{"id":2,"name":"Funny","color":[255,214,10]},{"id":3,"name":"Fail","color":[255,69,58]}]}"#,
    );
    app.local_tags = Some((Instant::now() + Duration::from_secs(3600), made_up));
    app.vault.details = None;
    app.vault.view = View::new(Group::Folder);
    if name.starts_with("vault") || name == "picker" || name == "send" {
        app.tab = Tab::Vault;
    }
    match name {
        "vault-list" => app.vault.view.list = true,
        "vault-selected" => {
            app.vault
                .view
                .selected
                .insert("sc-valorant-20261127-201500.mp4".into());
            app.vault
                .view
                .selected
                .insert("sc-rainbowsix-20261125-220100.mp4".into());
        }
        "vault-games" => app.vault.view.sort = Sort::Game,
        "vault-details" => app.vault.open_details("sc-valorant-20261127-201500.mp4"),
        "vault-files" | "vault-files-open" => {
            app.vault.other_view = true;
            if let Some(i) = &mut app.vault.info {
                i.role = "admin".into();
                i.version = crate::vault::SERVER_VERSION.into();
                i.other_files_setting = Some(true);
            }
            if name == "vault-files-open" {
                use super::peek::{Block, Peek};
                app.vault.demo_peek(
                    "crosshair-settings.txt",
                    Peek::Blocks(vec![
                        Block::Rows(vec![("Encoding", "UTF-8".into()), ("Lines", "6".into())]),
                        Block::Lines {
                            lines: [
                                "// crosshair, 1080p",
                                "cl_crosshair_color 3",
                                "cl_crosshairsize 2.5",
                                "cl_crosshairgap -1",
                                "cl_crosshairthickness 1",
                                "cl_crosshair_outline 1",
                            ]
                            .map(String::from)
                            .to_vec(),
                            more: false,
                        },
                    ]),
                );
                app.vault.demo_peek(
                    "keybinds-backup.zip",
                    Peek::Blocks(vec![Block::Names {
                        names: [
                            "binds/main.cfg",
                            "binds/movement.cfg",
                            "crosshair.cfg",
                            "notes.txt",
                        ]
                        .map(String::from)
                        .to_vec(),
                        summary: "4 items inside, 9.6 KB unpacked".into(),
                    }]),
                );
            }
        }
        "picker" => {
            let local = demo_local(app);
            let mut view = View::new(Group::Date);
            view.selected.extend(
                local
                    .iter()
                    .take(2)
                    .map(|c| c.path.to_string_lossy().into_owned()),
            );
            app.picker = Some(Picker {
                target: Target::Vault("shared".into()),
                items: local.iter().map(item_of).collect(),
                view,
                compress: true,
            });
        }
        "send" => {
            app.conns.push(Conn {
                peer: demo_peer(),
                verified: true,
            });
            let files: Vec<PathBuf> = vec![
                "sc-valorant-20261127-201500.mp4".into(),
                "my ace.mp4".into(),
            ];
            app.form = Some(super::send::Form::demo(files.clone()));
            app.send = Some(files);
        }
        "invite" => {
            app.invite_way = Way::Tunnel;
            app.dialog = Some(Dialog::Invite);
        }
        "connected" => app.conns.push(Conn {
            peer: demo_peer(),
            verified: true,
        }),
        "request" => app.requests.push((demo_peer(), Instant::now())),
        "setup" => {
            app.tab = Tab::Setup;
            if let Some(i) = &mut app.vault.info {
                i.web = Some(crate::vault::Web {
                    password: true,
                    sessions: 2,
                });
            }
        }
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
