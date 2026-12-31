use crate::state::Daemon;
use sc_core::capture::CaptureState;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const APP_ID: &str = "1562536909262164019";

const BUTTON_LABEL: &str = "Get SimpleClip";
const REPO_URL: &str = "https://github.com/whoevenisxeno/simpleclip-windows";

/// Where Discord loads the status pictures from.
const ART: &str =
    "https://raw.githubusercontent.com/whoevenisxeno/simpleclip-windows/main/assets/discord";

const MIN_GAP: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_secs(5);
const GRACE: Duration = Duration::from_secs(90);

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;

fn encode(op: u32, json: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + json.len());
    out.extend_from_slice(&op.to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(json.as_bytes());
    out
}

#[derive(Clone, PartialEq, Debug)]
struct Presence {
    game: String,
    /// Where Discord keeps the game's picture, when it knows the game.
    game_picture: Option<String>,
    paused: bool,
    started: u64,
    accent: [u8; 3],
}

fn picture(p: &Presence) -> String {
    let name = if p.paused {
        "paused"
    } else {
        sc_core::logo::shared_art(p.accent)
    };
    format!("{ART}/{name}.png")
}

fn activity_message(presence: Option<&Presence>, pid: u32, nonce: u64) -> String {
    let activity = presence.map(|p| {
        // The game's own picture with the SimpleClip mark in its corner, or
        // the mark alone when the game is not one Discord knows.
        let assets = match &p.game_picture {
            Some(game) => serde_json::json!({
                "large_image": game,
                "large_text": p.game,
                "small_image": picture(p),
                "small_text": "SimpleClip",
            }),
            None => serde_json::json!({ "large_image": picture(p), "large_text": "SimpleClip" }),
        };
        serde_json::json!({
            "details": format!("Clipping {}", p.game),
            "state": if p.paused {
                "with SimpleClip (paused)"
            } else {
                "with SimpleClip"
            },
            "assets": assets,
            "timestamps": { "start": p.started },
            "buttons": [{ "label": BUTTON_LABEL, "url": REPO_URL }],
        })
    });
    serde_json::json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": pid, "activity": activity },
        "nonce": nonce.to_string(),
    })
    .to_string()
}

struct Conn {
    pipe: File,
    nonce: u64,
}

impl Conn {
    fn open() -> Option<Self> {
        for n in 0..10 {
            let path = format!(r"\\.\pipe\discord-ipc-{n}");
            let Ok(pipe) = OpenOptions::new().read(true).write(true).open(path) else {
                continue;
            };
            let mut conn = Conn { pipe, nonce: 0 };
            let hello = serde_json::json!({ "v": 1, "client_id": APP_ID }).to_string();
            match conn.send(OP_HANDSHAKE, &hello) {
                Ok(reply) if reply.contains("READY") => return Some(conn),
                Ok(reply) => tracing::warn!(%reply, "discord refused the handshake"),
                Err(_) => {}
            }
        }
        None
    }

    fn send(&mut self, op: u32, json: &str) -> std::io::Result<String> {
        self.pipe.write_all(&encode(op, json))?;
        let mut header = [0u8; 8];
        self.pipe.read_exact(&mut header)?;
        let reply_op = u32::from_le_bytes(header[0..4].try_into().unwrap());
        let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        let mut body = vec![0u8; len.min(1 << 20)];
        self.pipe.read_exact(&mut body)?;
        if reply_op == OP_CLOSE {
            return Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "Discord closed the connection",
            ));
        }
        let reply = String::from_utf8_lossy(&body).into_owned();
        tracing::debug!(summary = %summarize(&reply), "discord reply");
        Ok(reply)
    }

    fn set(&mut self, presence: Option<&Presence>) -> std::io::Result<String> {
        self.nonce += 1;
        let msg = activity_message(presence, std::process::id(), self.nonce);
        self.send(OP_FRAME, &msg)
    }
}

/// What a reply is, without the account details Discord puts in it.
fn summarize(reply: &str) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(reply) else {
        return "unreadable".into();
    };
    let word = |key: &str| {
        v.get(key)
            .and_then(|x| x.as_str())
            .unwrap_or("-")
            .to_string()
    };
    let mut out = format!("cmd={} evt={}", word("cmd"), word("evt"));
    if let Some(code) = v.pointer("/data/code") {
        out.push_str(&format!(" code={code}"));
    }
    if let Some(m) = v.pointer("/data/message").and_then(|m| m.as_str()) {
        out.push_str(&format!(" message={m}"));
    }
    out
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn spawn(daemon: Daemon) {
    std::thread::Builder::new()
        .name("sc-discord".into())
        .spawn(move || run(daemon))
        .expect("discord thread");
}

struct Session {
    game: String,
    game_picture: Option<String>,
    started: u64,
    last_seen: Instant,
}

fn next_session(
    current: Option<Session>,
    seen: Option<(String, Option<String>)>,
    now: Instant,
    unix: u64,
) -> Option<Session> {
    match (current, seen) {
        (Some(mut s), Some((g, picture))) if s.game == g => {
            s.last_seen = now;
            s.game_picture = picture.or(s.game_picture);
            Some(s)
        }
        (_, Some((g, picture))) => Session {
            game: g,
            game_picture: picture,
            started: unix,
            last_seen: now,
        }
        .into(),
        (Some(s), None) if now.duration_since(s.last_seen) < GRACE => Some(s),
        (_, None) => None,
    }
}

fn run(daemon: Daemon) {
    let mut conn: Option<Conn> = None;
    let mut session: Option<Session> = None;
    let mut shown: Option<Presence> = None;
    let mut last_sent: Option<Instant> = None;
    let mut warned = false;
    loop {
        std::thread::sleep(POLL);
        let (enabled, accent) = {
            let cfg = daemon.config.read().unwrap();
            let g = &cfg.general;
            (
                g.discord_presence,
                sc_core::look::look(&g.theme, g.accent.as_deref(), true).accent,
            )
        };
        let state = daemon.capture_state();
        let clipping = matches!(state, CaptureState::Active | CaptureState::Paused);

        let seen = if enabled && clipping {
            crate::win::foreground_exe().and_then(|exe| {
                let found = crate::games::detect(&exe, crate::win::exclusive_fullscreen())?;
                // Discord's own name and picture, when it knows the game.
                Some(match crate::gamelist::find(&exe) {
                    Some(g) => (g.name, Some(g.picture)),
                    None => (found, None),
                })
            })
        } else {
            None
        };
        session = if enabled && clipping {
            next_session(session.take(), seen, Instant::now(), unix_now())
        } else {
            None
        };
        let want = session.as_ref().map(|s| Presence {
            game: s.game.clone(),
            game_picture: s.game_picture.clone(),
            paused: state == CaptureState::Paused,
            started: s.started,
            accent,
        });

        let Some(want) = want else {
            if shown.take().is_some() {
                if let Some(c) = conn.as_mut() {
                    if c.set(None).is_err() {
                        conn = None;
                    }
                }
            }
            if !enabled {
                conn = None;
            }
            continue;
        };

        if conn.is_none() {
            conn = Conn::open();
            if conn.is_some() {
                tracing::info!("discord rich presence connected");
                warned = false;
                shown = None;
            } else if !warned {
                tracing::debug!("discord is not running; rich presence waits");
                warned = true;
            }
        }
        let Some(c) = conn.as_mut() else { continue };
        if shown.as_ref() == Some(&want) || last_sent.is_some_and(|t| t.elapsed() < MIN_GAP) {
            continue;
        }
        match c.set(Some(&want)) {
            Ok(reply) => {
                if reply.contains("\"ERROR\"") {
                    tracing::warn!(%reply, "discord rejected the presence");
                }
                tracing::info!(game = %want.game, "discord status shown");
                shown = Some(want);
                last_sent = Some(Instant::now());
            }
            Err(e) => {
                tracing::info!(error = %e, "discord connection lost");
                conn = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_carry_opcode_and_length() {
        let p = encode(1, "{}");
        assert_eq!(&p[0..4], &1u32.to_le_bytes());
        assert_eq!(&p[4..8], &2u32.to_le_bytes());
        assert_eq!(&p[8..], b"{}");
    }

    #[test]
    fn presence_shows_game_and_start_time() {
        let p = Presence {
            game: "Valorant".into(),
            game_picture: None,
            paused: false,
            started: 1_700_000_000,
            accent: [0xec, 0x48, 0x99],
        };
        let v: serde_json::Value =
            serde_json::from_str(&activity_message(Some(&p), 42, 7)).unwrap();
        assert_eq!(v["cmd"], "SET_ACTIVITY");
        assert_eq!(v["args"]["pid"], 42);
        assert_eq!(v["nonce"], "7");
        assert_eq!(v["args"]["activity"]["details"], "Clipping Valorant");
        assert_eq!(v["args"]["activity"]["state"], "with SimpleClip");
        let image = v["args"]["activity"]["assets"]["large_image"]
            .as_str()
            .unwrap();
        assert!(image.ends_with("/assets/discord/pink.png"), "{image}");
        assert!(image.len() <= 256);
        assert_eq!(
            v["args"]["activity"]["timestamps"]["start"],
            1_700_000_000u64
        );
    }

    #[test]
    fn status_has_one_button_to_the_repo() {
        let p = Presence {
            game: "Apex Legends".into(),
            game_picture: None,
            paused: false,
            started: 1,
            accent: [0xec, 0x48, 0x99],
        };
        let v: serde_json::Value = serde_json::from_str(&activity_message(Some(&p), 1, 1)).unwrap();
        let buttons = v["args"]["activity"]["buttons"].as_array().unwrap();
        assert_eq!(buttons.len(), 1);
        assert_eq!(buttons[0]["url"], REPO_URL);
        assert!(BUTTON_LABEL.chars().count() <= 32);
        assert!(REPO_URL.len() <= 512 && REPO_URL.starts_with("https://"));
    }

    #[test]
    fn paused_reads_sensibly() {
        let p = Presence {
            game: "Apex Legends".into(),
            game_picture: None,
            paused: true,
            started: 1,
            accent: [0xec, 0x48, 0x99],
        };
        let v: serde_json::Value = serde_json::from_str(&activity_message(Some(&p), 1, 1)).unwrap();
        assert_eq!(v["args"]["activity"]["state"], "with SimpleClip (paused)");
        assert!(picture(&p).ends_with("/paused.png"));
    }

    #[test]
    fn a_known_game_shows_its_picture_with_the_simpleclip_mark_in_the_corner() {
        let p = Presence {
            game: "Counter-Strike 2".into(),
            game_picture: Some("https://cdn.discordapp.com/app-icons/1/abc.png".into()),
            paused: false,
            started: 1,
            accent: [0xec, 0x48, 0x99],
        };
        let v: serde_json::Value = serde_json::from_str(&activity_message(Some(&p), 1, 1)).unwrap();
        let assets = &v["args"]["activity"]["assets"];
        assert_eq!(
            assets["large_image"],
            "https://cdn.discordapp.com/app-icons/1/abc.png"
        );
        assert_eq!(assets["large_text"], "Counter-Strike 2");
        assert!(assets["small_image"]
            .as_str()
            .unwrap()
            .ends_with("/pink.png"));
        assert_eq!(assets["small_text"], "SimpleClip");
    }

    #[test]
    fn an_unknown_game_shows_the_simpleclip_mark_alone() {
        let p = Presence {
            game: "Some Game".into(),
            game_picture: None,
            paused: false,
            started: 1,
            accent: [0xec, 0x48, 0x99],
        };
        let v: serde_json::Value = serde_json::from_str(&activity_message(Some(&p), 1, 1)).unwrap();
        let assets = &v["args"]["activity"]["assets"];
        assert!(assets["large_image"]
            .as_str()
            .unwrap()
            .ends_with("/pink.png"));
        assert!(assets["small_image"].is_null());
    }

    #[test]
    fn every_picture_the_status_can_ask_for_is_there() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/discord");
        let names = sc_core::logo::SHARED_ART.iter().map(|(n, _)| *n);
        for name in names.chain(["paused"]) {
            assert!(dir.join(format!("{name}.png")).is_file(), "{name}");
        }
    }

    #[test]
    fn clearing_sends_a_null_activity() {
        let v: serde_json::Value = serde_json::from_str(&activity_message(None, 1, 1)).unwrap();
        assert!(v["args"]["activity"].is_null());
    }

    fn session(game: &str, started: u64, seen: Instant) -> Session {
        Session {
            game: game.into(),
            game_picture: None,
            started,
            last_seen: seen,
        }
    }

    #[test]
    fn a_session_starts_when_a_game_appears() {
        let now = Instant::now();
        let s = next_session(None, Some(("Valorant".into(), None)), now, 100).unwrap();
        assert_eq!((s.game.as_str(), s.started), ("Valorant", 100));
        assert!(next_session(None, None, now, 100).is_none());
    }

    #[test]
    fn the_timer_keeps_running_while_the_same_game_stays_up() {
        let t0 = Instant::now();
        let s = next_session(
            Some(session("Valorant", 100, t0)),
            Some(("Valorant".into(), None)),
            t0 + Duration::from_secs(60),
            160,
        )
        .unwrap();
        assert_eq!(s.started, 100);
    }

    #[test]
    fn alt_tabbing_out_briefly_keeps_the_session() {
        let t0 = Instant::now();
        let s = next_session(
            Some(session("Valorant", 100, t0)),
            None,
            t0 + Duration::from_secs(30),
            130,
        );
        assert_eq!(s.unwrap().started, 100);
    }

    #[test]
    fn being_away_too_long_ends_it_and_a_new_game_restarts_the_timer() {
        let t0 = Instant::now();
        let away = t0 + GRACE + Duration::from_secs(1);
        assert!(next_session(Some(session("Valorant", 100, t0)), None, away, 500).is_none());
        let other = next_session(
            Some(session("Valorant", 100, t0)),
            Some(("Minecraft".into(), None)),
            t0 + Duration::from_secs(5),
            105,
        )
        .unwrap();
        assert_eq!((other.game.as_str(), other.started), ("Minecraft", 105));
    }

    #[test]
    #[ignore = "talks to the running Discord app"]
    fn discord_accepts_the_app_id() {
        assert!(
            Conn::open().is_some(),
            "Discord not running or refused the app id"
        );
    }

    #[test]
    #[ignore = "talks to the running Discord app"]
    fn discord_accepts_the_presence() {
        let mut conn = Conn::open().expect("Discord is running and accepted the app id");
        let p = Presence {
            game: "Counter-Strike 2".into(),
            game_picture: Some(
                "https://cdn.discordapp.com/app-icons/1158877933042143272/558f5a26ecb3b17c3dea3d15c1df537a.png"
                    .into(),
            ),
            paused: false,
            started: unix_now(),
            accent: [0xec, 0x48, 0x99],
        };
        let reply = conn.set(Some(&p)).expect("presence sent");
        assert!(!reply.contains("\"ERROR\""), "Discord said: {reply}");
        println!("Discord replied: {reply}");
        let secs = std::env::var("SC_PRESENCE_TEST_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(4);
        std::thread::sleep(Duration::from_secs(secs));
        conn.set(None).expect("presence cleared");
    }
}

#[cfg(test)]
mod summary_tests {
    use super::summarize;

    #[test]
    fn a_reply_is_reduced_to_what_it_is_without_the_account() {
        let reply =
            r#"{"cmd":"DISPATCH","data":{"user":{"id":"1","username":"someone"}},"evt":"READY"}"#;
        let text = summarize(reply);
        assert_eq!(text, "cmd=DISPATCH evt=READY");
        assert!(!text.contains("someone"));
        assert_eq!(summarize("nope"), "unreadable");
    }
}
