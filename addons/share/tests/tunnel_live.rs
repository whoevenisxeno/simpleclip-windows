//! The real thing, over Cloudflare. Not run by default because it needs the
//! internet and downloads cloudflared:
//!
//!     cargo test --test tunnel_live -- --ignored --nocapture

use sc_share::p2p::{Event, Node, Policy};
use sc_share::{tunnel, wire};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

fn wait<T>(rx: &Receiver<Event>, seconds: u64, mut pick: impl FnMut(Event) -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(seconds);
    loop {
        let e = rx
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .expect("the expected event never came");
        if let Some(t) = pick(e) {
            return t;
        }
    }
}

fn node(name: &str, downloads: PathBuf) -> (Node, Receiver<Event>) {
    let policy = Policy {
        name: name.into(),
        download_dir: downloads,
        ..Default::default()
    };
    Node::new(wire::generate_keys(), policy, || {})
}

#[test]
#[ignore = "needs the internet"]
fn a_clip_crosses_a_real_quick_tunnel_both_ways() {
    let dir = std::env::temp_dir().join(format!("sc-share-tunnel-{}", std::process::id()));
    std::env::set_var("SC_SHARE_DATA", dir.join("data"));
    std::fs::create_dir_all(&dir).unwrap();
    let t = Instant::now();
    let program = match tunnel::find() {
        Some(p) => p,
        None => tunnel::download(&mut |_, _| {}).expect("download"),
    };
    println!("cloudflared ready in {:.1?}", t.elapsed());

    let (host, host_rx) = node("Host", dir.join("host-in"));
    let (guest, guest_rx) = node("Guest", dir.join("guest-in"));
    let port = host.open(Ipv4Addr::LOCALHOST, 0).unwrap();
    let t = Instant::now();
    let link = tunnel::start(&program, port, &AtomicBool::new(false)).expect("tunnel");
    println!("tunnel ready in {:.1?}", t.elapsed());

    // One press of Join, straight away: the retries are the app's job.
    guest.connect_through(Vec::new(), link.host.clone(), host.public_key(), true);
    let t = Instant::now();
    let asked = wait(&host_rx, 90, |e| match e {
        Event::Request { peer } => Some(peer),
        _ => None,
    });
    println!("guest reached the host in {:.1?}", t.elapsed());
    host.answer(asked.session, true);
    let (session, verified) = wait(&guest_rx, 60, |e| match e {
        Event::Connected { peer, verified, .. } => Some((peer.session, verified)),
        _ => None,
    });
    assert!(verified, "an invite code pins the host");
    wait(&host_rx, 30, |e| {
        matches!(e, Event::Connected { .. }).then_some(())
    });

    let mut bytes = b"\0\0\0\x18ftypmp42".to_vec();
    bytes.extend((0..5_000_000u32).map(|i| (i % 251) as u8));
    let clip = dir.join("over the internet.mp4");
    std::fs::write(&clip, &bytes).unwrap();

    let fetched = |rx: &Receiver<Event>| {
        wait(rx, 120, |e| match e {
            Event::Done {
                sending: false,
                result,
                ..
            } => Some(result),
            _ => None,
        })
        .unwrap()
        .unwrap()
    };
    // Host to guest, from the share list.
    host.set_shares(std::slice::from_ref(&clip));
    let end = Instant::now() + Duration::from_secs(30);
    while guest.remote_list(session).is_empty() {
        assert!(Instant::now() < end, "the list never arrived");
        std::thread::sleep(Duration::from_millis(100));
    }
    let t = Instant::now();
    guest
        .get(session, guest.remote_list(session)[0].id)
        .unwrap();
    assert!(std::fs::read(fetched(&guest_rx)).unwrap() == bytes);
    println!("5 MB to the guest in {:.1?}", t.elapsed());

    // Guest to host, offered and accepted.
    let t = Instant::now();
    guest.offer(session, &clip).unwrap();
    let xfer = wait(&host_rx, 30, |e| match e {
        Event::Offered { xfer, .. } => Some(xfer),
        _ => None,
    });
    host.answer_offer(asked.session, xfer, true);
    assert!(std::fs::read(fetched(&host_rx)).unwrap() == bytes);
    println!("5 MB to the host in {:.1?}", t.elapsed());

    host.close();
    drop(link);
    let _ = std::fs::remove_dir_all(dir);
}
