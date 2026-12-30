//! Two real nodes talking over loopback.

use sc_share::p2p::{Event, Node, Policy};
use sc_share::wire::{self, Msg};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sc-share-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn clip(dir: &Path, name: &str, len: usize) -> PathBuf {
    let mut bytes = b"\0\0\0\x18ftypmp42".to_vec();
    bytes.extend((0..len).map(|i| (i % 251) as u8));
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn node(name: &str, downloads: PathBuf) -> (Node, Receiver<Event>) {
    let policy = Policy {
        name: name.into(),
        download_dir: downloads,
        ..Default::default()
    };
    Node::new(wire::generate_keys(), policy, || {})
}

fn wait<T>(rx: &Receiver<Event>, mut pick: impl FnMut(Event) -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let e = rx
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .expect("the expected event never came");
        if let Some(t) = pick(e) {
            return t;
        }
    }
}

fn local(port: u16) -> Vec<SocketAddr> {
    vec![SocketAddr::from((Ipv4Addr::LOCALHOST, port))]
}

struct Pair {
    host: Node,
    host_rx: Receiver<Event>,
    guest: Node,
    guest_rx: Receiver<Event>,
    host_session: u64,
    guest_session: u64,
}

/// `pinned` is the invite code path, false is typing an address by hand.
fn pair(dir: &Path, pinned: bool) -> Pair {
    pair_by(dir, pinned, pinned)
}

/// Pinned but not settled is joining someone new from the vault's list.
fn pair_by(dir: &Path, pinned: bool, settled: bool) -> Pair {
    let (host, host_rx) = node("Host", dir.join("host-in"));
    let (guest, guest_rx) = node("Guest", dir.join("guest-in"));
    let port = host.open(Ipv4Addr::LOCALHOST, 0).unwrap();
    guest.connect(local(port), pinned.then(|| host.public_key()), settled);
    let asked = wait(&host_rx, |e| match e {
        Event::Request { peer } => Some(peer),
        _ => None,
    });
    assert_eq!(asked.name, "Guest");
    let shown = wait(&guest_rx, |e| match e {
        Event::Waiting { safety, .. } => Some(safety),
        _ => None,
    });
    assert_eq!(shown, asked.safety, "both screens must show the same code");
    host.answer(asked.session, true);
    let (guest_session, verified) = wait(&guest_rx, |e| match e {
        Event::Connected { peer, verified, .. } => Some((peer.session, verified)),
        _ => None,
    });
    assert_eq!(verified, settled);
    wait(&host_rx, |e| {
        matches!(e, Event::Connected { .. }).then_some(())
    });
    Pair {
        host,
        host_rx,
        guest,
        guest_rx,
        host_session: asked.session,
        guest_session,
    }
}

fn listed(p: &Pair, n: usize) -> Vec<wire::Item> {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let list = p.guest.remote_list(p.guest_session);
        if list.len() == n {
            return list;
        }
        assert!(Instant::now() < end, "the list never arrived");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn done(rx: &Receiver<Event>, want_sending: bool) -> Result<Option<PathBuf>, String> {
    wait(rx, |e| match e {
        Event::Done {
            sending, result, ..
        } if sending == want_sending => Some(result),
        _ => None,
    })
}

#[test]
fn a_shared_clip_downloads_intact() {
    let dir = temp("get");
    let p = pair(&dir, true);
    let original = clip(&dir, "ace.mp4", 3_000_000);
    p.host.set_shares(std::slice::from_ref(&original));
    let list = listed(&p, 1);
    p.guest.get(p.guest_session, list[0].id).unwrap();
    let got = done(&p.guest_rx, false).unwrap().unwrap();
    assert_eq!(
        std::fs::read(got).unwrap(),
        std::fs::read(original).unwrap()
    );
    done(&p.host_rx, true).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_long_share_list_arrives_whole() {
    let dir = temp("pages");
    let p = pair(&dir, true);
    let files: Vec<PathBuf> = (0..150)
        .map(|i| clip(&dir, &format!("a rather long clip name number {i}.mp4"), 10))
        .collect();
    p.host.set_shares(&files);
    assert_eq!(listed(&p, 150).len(), 150);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_pushed_clip_needs_a_yes() {
    let dir = temp("offer");
    let p = pair(&dir, true);
    let file = clip(&dir, "gg.mp4", 200_000);
    p.guest.offer(p.guest_session, &file).unwrap();
    let offer = |rx: &Receiver<Event>| {
        wait(rx, |e| match e {
            Event::Offered { xfer, name, .. } => Some((xfer, name)),
            _ => None,
        })
    };
    let (xfer, name) = offer(&p.host_rx);
    assert_eq!(name, "gg.mp4");
    p.host.answer_offer(p.host_session, xfer, false);
    assert!(done(&p.guest_rx, true).is_err());
    assert!(!dir.join("host-in").join("gg.mp4").exists());

    p.guest.offer(p.guest_session, &file).unwrap();
    let (xfer, _) = offer(&p.host_rx);
    p.host.answer_offer(p.host_session, xfer, true);
    let got = done(&p.host_rx, false).unwrap().unwrap();
    assert_eq!(std::fs::read(got).unwrap(), std::fs::read(file).unwrap());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_program_dressed_as_a_clip_is_deleted() {
    let dir = temp("fake");
    let p = pair(&dir, true);
    let fake = dir.join("fake.mp4");
    std::fs::write(&fake, b"MZ definitely not a video at all").unwrap();
    p.host.set_shares(&[fake]);
    let list = listed(&p, 1);
    p.guest.get(p.guest_session, list[0].id).unwrap();
    assert!(done(&p.guest_rx, false).is_err());
    assert_eq!(std::fs::read_dir(dir.join("guest-in")).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn only_clips_can_go_on_the_share_list() {
    let dir = temp("types");
    let (host, _rx) = node("Host", dir.join("in"));
    let secret = dir.join("passwords.txt");
    std::fs::write(&secret, "hunter2").unwrap();
    host.set_shares(&[secret, clip(&dir, "a.mp4", 10)]);
    assert_eq!(host.shares().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn nothing_moves_before_the_safety_codes_are_confirmed() {
    for pinned in [false, true] {
        nothing_moves_yet(pinned);
    }
}

fn nothing_moves_yet(pinned: bool) {
    let dir = temp("unverified");
    let p = pair_by(&dir, pinned, false);
    let file = clip(&dir, "mine.mp4", 100);
    p.guest.set_shares(std::slice::from_ref(&file));
    assert!(p.guest.offer(p.guest_session, &file).is_err());
    p.host.set_shares(std::slice::from_ref(&file));
    let list = listed(&p, 1);
    assert!(p.guest.get(p.guest_session, list[0].id).is_err());
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        p.host.remote_list(p.host_session).is_empty(),
        "the guest's list leaked"
    );
    p.guest.verify(p.guest_session);
    p.guest.get(p.guest_session, list[0].id).unwrap();
    done(&p.guest_rx, false).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saying_no_keeps_them_out() {
    let dir = temp("deny");
    let (host, host_rx) = node("Host", dir.join("a"));
    let (guest, guest_rx) = node("Guest", dir.join("b"));
    let port = host.open(Ipv4Addr::LOCALHOST, 0).unwrap();
    guest.connect(local(port), Some(host.public_key()), true);
    let peer = wait(&host_rx, |e| match e {
        Event::Request { peer } => Some(peer),
        _ => None,
    });
    host.answer(peer.session, false);
    let why = wait(&guest_rx, |e| match e {
        Event::ConnectFailed(w) => Some(w),
        _ => None,
    });
    assert!(why.contains("said no"), "{why}");

    // Knocking again straight away, even as someone new, asks nothing.
    let (again, again_rx) = node("Guest again", dir.join("c"));
    again.connect(local(port), Some(host.public_key()), true);
    wait(&again_rx, |e| {
        matches!(e, Event::ConnectFailed(_)).then_some(())
    });
    assert!(host_rx
        .try_iter()
        .all(|e| !matches!(e, Event::Request { .. })));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_wrong_pinned_key_is_refused_before_anyone_is_asked() {
    let dir = temp("pin");
    let (host, host_rx) = node("Host", dir.join("a"));
    let (guest, guest_rx) = node("Guest", dir.join("b"));
    let port = host.open(Ipv4Addr::LOCALHOST, 0).unwrap();
    guest.connect(local(port), Some([9; 32]), true);
    wait(&guest_rx, |e| {
        matches!(e, Event::ConnectFailed(_)).then_some(())
    });
    assert!(host_rx.recv_timeout(Duration::from_millis(400)).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn closing_the_port_drops_guests_and_stops_listening() {
    let dir = temp("close");
    let p = pair(&dir, true);
    let port = p.host.port().unwrap();
    p.host.close();
    wait(&p.guest_rx, |e| {
        matches!(e, Event::Disconnected { .. }).then_some(())
    });
    let again = TcpStream::connect_timeout(&local(port)[0], Duration::from_millis(500));
    assert!(again.is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn junk_on_the_port_does_not_reach_the_user() {
    use std::io::Write;
    let dir = temp("junk");
    let (host, host_rx) = node("Host", dir.join("a"));
    let port = host.open(Ipv4Addr::LOCALHOST, 0).unwrap();
    for junk in [
        &b"GET / HTTP/1.1\r\n\r\n"[..],
        &[0xff; 4096][..],
        &[0, 0][..],
    ] {
        let mut s = TcpStream::connect(local(port)[0]).unwrap();
        let _ = s.write_all(junk);
    }
    assert!(host_rx.recv_timeout(Duration::from_millis(600)).is_err());
    host.close();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_hostile_friend_cannot_push_a_file_without_a_yes() {
    let dir = temp("hostile");
    let (host, host_rx) = node("Host", dir.join("host-in"));
    let port = host.open(Ipv4Addr::LOCALHOST, 0).unwrap();
    let keys = wire::generate_keys();
    let stream = TcpStream::connect(local(port)[0]).unwrap();
    let mut link = wire::initiate(stream, &keys, None).unwrap();
    link.writer
        .send(&Msg::Hello {
            name: "Mallory\u{202E}\n".into(),
        })
        .unwrap();
    let peer = wait(&host_rx, |e| match e {
        Event::Request { peer } => Some(peer),
        _ => None,
    });
    assert_eq!(peer.name, "Mallory");
    host.answer(peer.session, true);
    wait(&host_rx, |e| {
        matches!(e, Event::Connected { .. }).then_some(())
    });
    link.writer.send(&Msg::Start { xfer: 1, size: 10 }).unwrap();
    link.writer.chunk(1, b"0123456789").unwrap();
    link.writer
        .send(&Msg::End {
            xfer: 1,
            sha256: "0".repeat(64),
        })
        .unwrap();
    link.writer.send(&Msg::Get { id: 0, xfer: 2 }).unwrap();
    link.writer
        .send(&Msg::Offer {
            xfer: 3,
            name: r"..\..\run.exe".into(),
            size: 5,
            meta: Default::default(),
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !dir.join("host-in").exists(),
        "something was written without consent"
    );
    assert!(host_rx
        .try_iter()
        .all(|e| !matches!(e, Event::Offered { .. } | Event::Done { .. })));
    host.close();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_offer_cannot_be_swapped_under_the_question() {
    let dir = temp("swap");
    let (host, host_rx) = node("Host", dir.join("host-in"));
    let port = host.open(Ipv4Addr::LOCALHOST, 0).unwrap();
    let keys = wire::generate_keys();
    let stream = TcpStream::connect(local(port)[0]).unwrap();
    let mut link = wire::initiate(stream, &keys, None).unwrap();
    link.writer
        .send(&Msg::Hello {
            name: "Mallory".into(),
        })
        .unwrap();
    let peer = wait(&host_rx, |e| match e {
        Event::Request { peer } => Some(peer),
        _ => None,
    });
    assert_eq!(peer.safety, link.safety);
    host.answer(peer.session, true);
    wait(&host_rx, |e| {
        matches!(e, Event::Connected { .. }).then_some(())
    });
    let offer = |name: &str, size| Msg::Offer {
        xfer: 7,
        name: name.into(),
        size,
        meta: Default::default(),
    };
    link.writer.send(&offer("photo.png", 200_000)).unwrap();
    link.writer.send(&offer("other.mkv", 8_000_000)).unwrap();
    // Withdrawing it does not free the number either.
    link.writer.send(&Msg::Cancel { xfer: 7 }).unwrap();
    link.writer.send(&offer("third.mkv", 9_000_000)).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let seen: Vec<Event> = host_rx.try_iter().collect();
    let offers: Vec<_> = seen
        .iter()
        .filter_map(|e| match e {
            Event::Offered { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(offers, ["photo.png"]);
    assert!(seen
        .iter()
        .any(|e| matches!(e, Event::OfferGone { xfer: 7, .. })));
    host.close();
    let _ = std::fs::remove_dir_all(dir);
}

fn fake_meta(path: &Path) -> sc_share::vault::Meta {
    sc_share::vault::Meta {
        note: format!(
            "about {}\u{202E}",
            path.file_name().unwrap().to_string_lossy()
        ),
        tags: vec![sc_share::media::Tag {
            name: "Clutch".into(),
            color: [48, 209, 88],
        }],
        game: "Valorant".into(),
        taken: 1_700_000_000,
    }
}

/// Big enough to need several pieces.
fn fake_preview(_: &Path) -> Option<Vec<u8>> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend((0..150_000u32).map(|i| (i % 255) as u8));
    Some(out)
}

#[test]
fn previews_tags_and_descriptions_travel_with_clips() {
    let dir = temp("meta");
    let p = pair(&dir, true);
    let describer = sc_share::p2p::Describer {
        meta: fake_meta,
        preview: fake_preview,
    };
    p.host.set_describer(describer);
    let file = clip(&dir, "ace.mp4", 500);
    p.host.set_shares(std::slice::from_ref(&file));
    let item = listed(&p, 1).remove(0);
    assert_eq!(item.meta.game, "Valorant");
    assert_eq!(
        item.meta.note, "about ace.mp4",
        "direction marks are removed"
    );
    assert_eq!(item.meta.tags[0].name, "Clutch");

    p.guest.want_preview(p.guest_session, item.id);
    p.guest.want_preview(p.guest_session, item.id);
    let end = Instant::now() + Duration::from_secs(10);
    while p.guest.preview(p.guest_session, item.id).is_none() {
        assert!(Instant::now() < end, "the preview never arrived");
        std::thread::sleep(Duration::from_millis(20));
    }
    let got = p.guest.preview(p.guest_session, item.id).unwrap();
    assert_eq!(*got, fake_preview(&file).unwrap());

    p.guest.get(p.guest_session, item.id).unwrap();
    let (path, meta, from) = wait(&p.guest_rx, |e| match e {
        Event::Received { path, meta, from } => Some((path, meta, from)),
        _ => None,
    });
    assert!(path.is_file());
    assert_eq!(from, "Host");
    assert_eq!(meta.tags, item.meta.tags);
    assert_eq!(meta.note, item.meta.note);

    // A pushed clip carries them too, and has a preview before the answer.
    p.host.offer(p.host_session, &file).unwrap();
    let xfer = wait(&p.guest_rx, |e| match e {
        Event::Offered { xfer, .. } => Some(xfer),
        _ => None,
    });
    assert_eq!(
        p.guest.offer_meta(p.guest_session, xfer).unwrap().game,
        "Valorant"
    );
    p.guest.want_preview(p.guest_session, xfer);
    let end = Instant::now() + Duration::from_secs(10);
    while p.guest.preview(p.guest_session, xfer).is_none() {
        assert!(Instant::now() < end, "the offer's preview never arrived");
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_long_list_with_long_descriptions_still_arrives_whole() {
    let dir = temp("bigpages");
    let p = pair(&dir, true);
    p.host.set_describer(sc_share::p2p::Describer {
        meta: |_| sc_share::vault::Meta {
            note: "\u{00e8}".repeat(2000),
            ..Default::default()
        },
        preview: |_| None,
    });
    let files: Vec<PathBuf> = (0..200)
        .map(|i| clip(&dir, &format!("clip number {i}.mp4"), 10))
        .collect();
    p.host.set_shares(&files);
    assert_eq!(listed(&p, 200).len(), 200);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn descriptions_stay_home_when_that_is_chosen() {
    let dir = temp("private");
    let p = pair(&dir, true);
    p.host.set_describer(sc_share::p2p::Describer {
        meta: fake_meta,
        preview: |_| None,
    });
    p.host.set_policy(Policy {
        name: "Host".into(),
        download_dir: dir.join("host-in"),
        keep_details: true,
        ..Default::default()
    });
    let file = clip(&dir, "mine.mp4", 100);
    p.host.set_shares(std::slice::from_ref(&file));
    let item = listed(&p, 1).remove(0);
    assert_eq!(item.meta.note, "");
    assert!(item.meta.tags.is_empty());
    assert_eq!(item.meta.game, "Valorant");
    p.host.offer(p.host_session, &file).unwrap();
    let xfer = wait(&p.guest_rx, |e| match e {
        Event::Offered { xfer, .. } => Some(xfer),
        _ => None,
    });
    let offered = p.guest.offer_meta(p.guest_session, xfer).unwrap();
    assert!(offered.note.is_empty() && offered.tags.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}
