//! Watching without downloading, for real: a video made by SimpleClip's
//! encoder, the real vault server, the relay and SimpleClip's decoder.
//! Needs Python and the FFmpeg libraries on PATH.

use sc_share::stream::Relay;
use sc_share::vault::{parse_key, Client, Meta};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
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

fn frames_from(url: &Path, start: f64, want: usize) -> Vec<f64> {
    let stop = Arc::new(AtomicBool::new(false));
    let rx = sc_ffmpeg::spawn_video(url, start, 320, stop.clone());
    let mut seen = Vec::new();
    while seen.len() < want {
        match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(frame) => seen.push(frame.pts),
            Err(_) => break,
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    seen
}

#[test]
fn a_vault_clip_plays_from_any_point_without_being_downloaded() {
    let dir = std::env::temp_dir().join(format!("sc-share-watch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let clip = dir.join("long.mp4");
    if !sc_ffmpeg::sample::make_clip(&clip, 40, 1280, 720, true) {
        eprintln!("no video encoder here, skipped");
        return;
    }
    // Forty megabytes of padding at the end, as an ordinary "free" box, so
    // there is something that should never need fetching.
    let padding = 40 * 1024 * 1024u32;
    let mut file = std::fs::File::options().append(true).open(&clip).unwrap();
    file.write_all(&(padding + 8).to_be_bytes()).unwrap();
    file.write_all(b"free").unwrap();
    file.write_all(&vec![0u8; padding as usize]).unwrap();
    drop(file);
    let size = std::fs::metadata(&clip).unwrap().len();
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
    let _server = Server(
        python(&root, &["serve", "--port", &port.to_string()])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (address, token) = parse_key(&key).unwrap();
    let client = Client::new(&address, &token).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while client.info().is_err() {
        assert!(Instant::now() < end, "the server never answered");
        std::thread::sleep(Duration::from_millis(200));
    }
    let go = AtomicBool::new(false);
    let name = client
        .upload(&clip, "shared", &Meta::default(), &go, &mut |_, _| {})
        .unwrap();

    // Reading only a little ahead, to show what must be fetched.
    let relay = Relay::start(client, &format!("shared/{name}"), 4 * 1024 * 1024).unwrap();
    let watch = PathBuf::from(&relay.url);
    assert!(
        !relay.url.contains(&token),
        "the key must stay out of the address"
    );
    let info = sc_ffmpeg::media_info(&watch).expect("the decoder couldn't open the stream");
    assert!((info.duration - 40.0).abs() < 1.0, "{}", info.duration);
    assert_eq!(
        (info.width, info.height, info.audio_streams),
        (1280, 720, 1)
    );

    let start = frames_from(&watch, 0.0, 30);
    assert_eq!(start.len(), 30);
    assert!(start[0] < 0.2);
    let late = frames_from(&watch, 30.0, 30);
    assert_eq!(late.len(), 30, "seeking failed");
    assert!((late[0] - 30.0).abs() < 0.2, "{}", late[0]);
    let sound = sc_ffmpeg::spawn_audio(&watch, 20.0, 0, Arc::new(AtomicBool::new(false)));
    assert!(
        sound.recv_timeout(Duration::from_secs(30)).is_ok(),
        "no sound"
    );
    println!("fetched {} of {size} bytes", relay.received());
    assert!(
        relay.received() < size / 2,
        "most of the file was downloaded"
    );

    // The relay answers only its own secret address.
    let at = relay
        .url
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    for path in ["/", "/clip.mp4", "/0000/clip.mp4", "/v1/info"] {
        let mut s = TcpStream::connect(&at).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut answer = String::new();
        s.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 404"), "{path}: {answer}");
    }
    drop(relay);

    // Played right through, picture and sound together, the clip crosses the
    // internet once and not once for each decoder.
    let whole = Relay::start(
        Client::new(&address, &token).unwrap(),
        &format!("shared/{name}"),
        sc_share::stream::AHEAD_ALL,
    )
    .unwrap();
    let url = PathBuf::from(&whole.url);
    let sound = sc_ffmpeg::spawn_audio(&url, 0.0, 0, Arc::new(AtomicBool::new(false)));
    let heard = std::thread::spawn(move || sound.iter().map(|c| c.len()).sum::<usize>());
    assert!(frames_from(&url, 0.0, usize::MAX).len() > 1000);
    assert!(
        heard.join().unwrap() > 48_000 * 2 * 35,
        "the sound was cut short"
    );
    let end = Instant::now() + Duration::from_secs(20);
    while whole.loaded_from(0) < size {
        assert!(Instant::now() < end, "the rest never loaded");
        std::thread::sleep(Duration::from_millis(50));
    }
    println!(
        "played it all: fetched {} of {size} bytes",
        whole.received()
    );
    assert_eq!(whole.received(), size, "parts were fetched more than once");
    drop(whole);

    // A "clip" that is really a playlist never reaches the decoder. The server
    // refuses to take one, so it is swapped on its disk, as an owner could.
    let stored = root.join("files").join("shared").join(&name);
    std::fs::write(
        &stored,
        "#EXTM3U
#EXTINF:1,
http://127.0.0.1:9/x.ts
",
    )
    .unwrap();
    let client = Client::new(&address, &token).unwrap();
    let tampered = Relay::start(client, &format!("shared/{name}"), 1024 * 1024).unwrap();
    assert!(sc_ffmpeg::media_info(Path::new(&tampered.url)).is_err());
    assert_eq!(tampered.received(), 0, "the playlist was passed on");
    drop(tampered);
    std::thread::sleep(Duration::from_millis(300));
    assert!(TcpStream::connect(&at).is_err(), "the relay stayed up");
    let _ = std::fs::remove_dir_all(dir);
}
