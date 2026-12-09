//! The Windows client against the real vault server. Needs Python on PATH.

use sc_share::media::Tag;
use sc_share::vault::{parse_key, Client, Meta};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn python(root: &Path, args: &[&str]) -> Command {
    // SC_VAULT_SERVER points at another copy, such as an older release.
    let script = std::env::var_os("SC_VAULT_SERVER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("vault")
                .join("server.py")
        });
    let mut c = Command::new("python");
    c.env("PYTHONDONTWRITEBYTECODE", "1")
        .arg(script)
        .arg("--root")
        .arg(root)
        .args(args);
    c
}

#[test]
fn upload_browse_and_download_through_the_real_server() {
    let dir = std::env::temp_dir().join(format!("sc-share-vault-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let root = dir.join("vault");
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}");

    let init = python(&root, &["init", "--quota-gb", "1", "--url", &url])
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let made = python(&root, &["add-user", "ann"]).output().unwrap();
    let key = String::from_utf8_lossy(&made.stdout)
        .trim()
        .lines()
        .last()
        .unwrap()
        .to_string();
    let _server = Server(
        python(&root, &["serve", "--port", &port.to_string()])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let (address, token) = parse_key(&key).unwrap();
    let client = Client::new(&address, &token).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    let info = loop {
        match client.info() {
            Ok(i) => break i,
            Err(e) => assert!(Instant::now() < end, "{e}"),
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(info.user, "ann");

    // Bigger than one chunk, with a name that needs encoding.
    let mut bytes = b"\0\0\0\x18ftypmp42".to_vec();
    bytes.extend((0..9_000_000).map(|i| (i % 253) as u8));
    let clip = dir.join("ace & clutch #1 è.mp4");
    std::fs::write(&clip, &bytes).unwrap();

    let go = AtomicBool::new(false);
    let meta = Meta {
        note: "line one\nline two".into(),
        tags: vec![Tag {
            name: "Clutch".into(),
            color: [48, 209, 88],
        }],
        game: "Valorant".into(),
        taken: 1_700_000_000,
    };
    client.mkdir("shared/best of").unwrap();
    let mut seen = 0;
    let saved = client
        .upload(&clip, "shared/best of", &meta, &go, &mut |done, _| {
            seen = done
        })
        .unwrap();
    assert_eq!(seen, bytes.len() as u64);
    let list = client.list("shared/best of").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, saved);
    assert_eq!(list[0].meta, meta);
    assert!(list[0].sha.len() == 64);
    let inside = format!("shared/best of/{saved}");
    let picture = b"\x89PNG\r\n\x1a\nnot much of a picture".to_vec();
    client.put_thumb(&inside, &picture).unwrap();
    assert_eq!(client.thumb(&inside).unwrap(), picture);
    let tree = client.all("shared").unwrap();
    assert!(tree
        .iter()
        .any(|e| e.path == format!("best of/{saved}") && e.thumb));
    client.move_to(&inside, "mine").unwrap();
    assert_eq!(client.list("mine").unwrap().len(), 1);
    client
        .copy_to(&format!("mine/{saved}"), "shared/best of")
        .unwrap();
    client.delete(&format!("mine/{saved}")).unwrap();

    let got = client
        .download(
            &format!("shared/best of/{saved}"),
            &dir.join("in"),
            &go,
            &mut |_, _| {},
        )
        .unwrap();
    assert_eq!(std::fs::read(got).unwrap(), bytes);

    client
        .rename(&format!("shared/best of/{saved}"), "renamed.mp4")
        .unwrap();
    client.delete("shared/best of/renamed.mp4").unwrap();
    assert!(client.list("shared/best of").unwrap().is_empty());

    // Who is sharing: you see the others, never yourself.
    let made = python(&root, &["add-user", "ben"]).output().unwrap();
    let ben = String::from_utf8_lossy(&made.stdout)
        .trim()
        .lines()
        .last()
        .unwrap()
        .to_string();
    let (address_b, token_b) = parse_key(&ben).unwrap();
    let other = Client::new(&address_b, &token_b).unwrap();
    let code = format!("SC1-{}", "A".repeat(60));
    client.say_sharing(&code).unwrap();
    assert!(client.who_is_sharing().unwrap().is_empty());
    assert_eq!(other.who_is_sharing().unwrap(), [("ann".to_string(), code)]);
    client.stop_sharing().unwrap();
    assert!(other.who_is_sharing().unwrap().is_empty());

    let wrong = Client::new(&address, "wrong-wrong-wrong-wrong").unwrap();
    assert_eq!(wrong.info().unwrap_err(), "wrong vault key");

    // A chosen name is used, and a taken one is numbered without a space.
    let named = |c: &Client| {
        c.upload_as(
            &clip,
            "triple-kill.mp4",
            "shared",
            &Meta::default(),
            &go,
            &mut |_, _| {},
        )
        .unwrap()
    };
    assert_eq!(named(&client), "triple-kill.mp4");
    assert_eq!(named(&client), "triple-kill-2.mp4");

    let stop = AtomicBool::new(true);
    assert_eq!(
        client
            .upload(&clip, "shared", &Meta::default(), &stop, &mut |_, _| {})
            .unwrap_err(),
        "cancelled"
    );
    let _ = std::fs::remove_dir_all(PathBuf::from(&dir));
}

/// A running vault with one member, for the tests below.
fn running(name: &str) -> (PathBuf, Client, Server) {
    let dir = std::env::temp_dir().join(format!("sc-share-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let root = dir.join("vault");
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}");
    assert!(python(&root, &["init", "--quota-gb", "1", "--url", &url])
        .output()
        .unwrap()
        .status
        .success());
    let made = python(&root, &["add-user", "ann"]).output().unwrap();
    let key = String::from_utf8_lossy(&made.stdout)
        .trim()
        .lines()
        .last()
        .unwrap()
        .to_string();
    let server = Server(
        python(&root, &["serve", "--port", &port.to_string()])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (address, token) = parse_key(&key).unwrap();
    let client = Client::new(&address, &token).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while client.info().is_err() {
        assert!(Instant::now() < end, "the vault did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    (dir, client, server)
}

#[test]
fn a_big_download_arrives_whole_in_parts() {
    let (dir, client, _server) = running("parts");
    // Five parts and a bit, so several workers each take more than one.
    let mut bytes = b"\0\0\0\x18ftypmp42".to_vec();
    bytes.extend((0..41_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8));
    let clip = dir.join("big.mp4");
    std::fs::write(&clip, &bytes).unwrap();
    let go = AtomicBool::new(false);
    let saved = client
        .upload(&clip, "shared", &Meta::default(), &go, &mut |_, _| {})
        .unwrap();
    let mut last = 0;
    let mut backwards = false;
    let got = client
        .download(
            &format!("shared/{saved}"),
            &dir.join("in"),
            &go,
            &mut |d, t| {
                backwards |= d < last;
                assert_eq!(t, bytes.len() as u64);
                last = d;
            },
        )
        .unwrap();
    assert_eq!(std::fs::read(got).unwrap(), bytes);
    assert_eq!(last, bytes.len() as u64, "progress ends at the full size");
    assert!(!backwards, "progress never goes back");
    // Nothing half done is left behind.
    let left: Vec<_> = std::fs::read_dir(dir.join("in"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");

    // Stopping part way ends cleanly and leaves no part file.
    let stop = AtomicBool::new(true);
    let err = client
        .download(
            &format!("shared/{saved}"),
            &dir.join("in2"),
            &stop,
            &mut |_, _| {},
        )
        .unwrap_err();
    assert_eq!(err, "cancelled");
    let leftovers = std::fs::read_dir(dir.join("in2"))
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(leftovers, 0);
}

#[test]
fn the_home_network_shortcut_needs_the_vault_to_prove_itself() {
    let (_dir, client, _server) = running("lan");
    let info = client.info().unwrap();
    assert_eq!(info.id.len(), 32, "a vault of this version has an id");
    let at = client.url().to_string();
    assert!(!client.on_lan());

    // The right machine with the right id is used from then on.
    client.try_lan(&info.id, std::slice::from_ref(&at));
    assert!(client.on_lan());
    // Calls work over it, and asking again follows what the vault offers now.
    // This one offers none, since only a private non-loopback address counts.
    assert_eq!(client.info().unwrap().user, "ann");
    assert!(!client.on_lan());
    client.try_lan(&info.id, std::slice::from_ref(&at));
    assert!(client.on_lan());

    // Nothing is sent to a machine that cannot prove it, whatever it offers.
    client.try_lan(&"0".repeat(32), std::slice::from_ref(&at));
    assert!(!client.on_lan());
    // Nor to anything that is not a plain private address.
    for bad in [
        "https://127.0.0.1:1",
        "http://example.com:80",
        "http://8.8.8.8:80",
        "http://127.0.0.1",
        "http://127.0.0.1:80/x",
        "http://user@127.0.0.1:80",
    ] {
        client.try_lan(&info.id, &[bad.to_string()]);
        assert!(!client.on_lan(), "{bad}");
    }
    // An address that goes nowhere falls back, and a vault that left the
    // network is not stuck on it.
    client.try_lan(&info.id, std::slice::from_ref(&at));
    assert!(client.on_lan());
    client.try_lan(&info.id, &["http://127.0.0.1:9".to_string()]);
    assert!(!client.on_lan());
}
