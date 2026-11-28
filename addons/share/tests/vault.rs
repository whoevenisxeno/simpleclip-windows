//! The Windows client against the real vault server. Needs Python on PATH.

use sc_share::vault::{parse_key, Client};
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
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("vault")
        .join("server.py");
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
    client.mkdir("shared/best of").unwrap();
    let mut seen = 0;
    let saved = client
        .upload(&clip, "shared/best of", &go, &mut |done, _| seen = done)
        .unwrap();
    assert_eq!(seen, bytes.len() as u64);
    let list = client.list("shared/best of").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, saved);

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

    let wrong = Client::new(&address, "wrong-wrong-wrong-wrong").unwrap();
    assert_eq!(wrong.info().unwrap_err(), "wrong vault key");

    let stop = AtomicBool::new(true);
    assert_eq!(
        client
            .upload(&clip, "shared", &stop, &mut |_, _| {})
            .unwrap_err(),
        "cancelled"
    );
    let _ = std::fs::remove_dir_all(PathBuf::from(&dir));
}
