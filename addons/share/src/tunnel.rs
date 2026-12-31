//! A Cloudflare quick tunnel, for when a friend can't reach you directly. It
//! needs no account and no router setup.
//!
//! The tunnel only carries web traffic, so our connection travels inside a
//! WebSocket. What goes through it is the same end-to-end encrypted stream as
//! a direct connection: Cloudflare can see that two computers are talking and
//! how much, not what they send.
//!
//!   friend's app -> local bridge -> wss://….trycloudflare.com
//!     -> cloudflared on the host -> host bridge -> the sharing port

use crate::safe;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

const SUFFIX: &str = ".trycloudflare.com";
const RELEASES: &str = "https://api.github.com/repos/cloudflare/cloudflared/releases/latest";
const DOWNLOADS: &str = "https://github.com/cloudflare/cloudflared/releases/download/";
const ASSET: &str = "cloudflared-windows-amd64.exe";
const NO_WINDOW: u32 = 0x0800_0000;
const START_WITHIN: Duration = Duration::from_secs(45);
const OPEN_WITHIN: Duration = Duration::from_secs(15);
const ATTEMPTS: u32 = 8;
const BETWEEN_ATTEMPTS: Duration = Duration::from_secs(3);
const MAX_BRIDGES: usize = 16;
const BLOCK: usize = 32 * 1024;
const MAX_MESSAGE: usize = 1024 * 1024;

/// Only quick tunnel names are accepted from an invite code, so a code can't
/// send the app to any web server it likes.
pub fn valid_host(host: &str) -> bool {
    host.len() <= 100
        && host.strip_suffix(SUFFIX).is_some_and(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// The address cloudflared prints once the tunnel exists.
pub fn host_in(line: &str) -> Option<String> {
    let at = line.find("https://")?;
    let host: String = line[at + 8..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.')
        .collect();
    (valid_host(&host) && host != format!("api{SUFFIX}")).then_some(host)
}

// -- the program --------------------------------------------------------------

fn own_copy() -> PathBuf {
    crate::data::dir().join("bin").join("cloudflared.exe")
}

/// Our downloaded copy, or one already installed on this PC.
pub fn find() -> Option<PathBuf> {
    let mine = own_copy();
    if mine.is_file() {
        return Some(mine);
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join("cloudflared.exe"))
        .find(|p| p.is_file())
}

/// Downloads Cloudflare's program from its official GitHub release and checks
/// it against the checksum GitHub publishes for that file.
pub fn download(step: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(60))
        .user_agent("SimpleClip-share")
        .build();
    let release: serde_json::Value = agent
        .get(RELEASES)
        .call()
        .map_err(|_| "couldn't reach GitHub to find cloudflared".to_string())?
        .into_json()
        .map_err(|_| "GitHub's answer could not be read".to_string())?;
    let asset = release["assets"]
        .as_array()
        .and_then(|list| list.iter().find(|a| a["name"] == ASSET))
        .ok_or("the latest cloudflared release has no Windows program")?;
    let url = asset["browser_download_url"]
        .as_str()
        .filter(|u| u.starts_with(DOWNLOADS))
        .ok_or("the download address looks wrong, so nothing was downloaded")?;
    let want = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .ok_or("GitHub published no checksum, so nothing was downloaded")?
        .to_ascii_lowercase();
    let size = asset["size"].as_u64().unwrap_or(0);
    let target = own_copy();
    let folder = target.parent().ok_or("no data folder")?;
    safe::prepare_dir(folder, size)?;
    let part = folder.join("cloudflared.part");
    let mut get = || -> Result<(), String> {
        let mut body = agent
            .get(url)
            .call()
            .map_err(|_| "the download failed".to_string())?
            .into_reader()
            .take(300 * 1024 * 1024);
        let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        let (mut buf, mut hash, mut done) = (vec![0u8; 256 * 1024], Sha256::new(), 0u64);
        loop {
            let n = body
                .read(&mut buf)
                .map_err(|_| "the download was cut off".to_string())?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            hash.update(&buf[..n]);
            done += n as u64;
            step(done, size.max(done));
        }
        drop(out);
        if safe::hex(&hash.finalize()) != want {
            return Err("the download did not match its checksum, so it was deleted".into());
        }
        std::fs::rename(&part, &target).map_err(|e| e.to_string())
    };
    let result = get();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result.map(|()| target)
}

/// Makes Windows end the program when we end, even if we crash, so a tunnel
/// can never outlive the app.
struct Job(windows::Win32::Foundation::HANDLE);

// The handle is only ever closed, once, by whoever drops this.
unsafe impl Send for Job {}

impl Job {
    fn holding(child: &Child) -> Option<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        unsafe {
            let job = Self(CreateJobObjectW(None, None).ok()?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const core::ffi::c_void,
                std::mem::size_of_val(&limits) as u32,
            )
            .ok()?;
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())).ok()?;
            Some(job)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

// -- carrying bytes -------------------------------------------------------------

fn would_block(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

/// How long a quiet connection takes to notice it should stop.
const LOOK_UP: Duration = Duration::from_millis(250);

/// Sleeps until one of these sockets can be read or written as asked, or for
/// `LOOK_UP`.
fn wait_for(sockets: [(&TcpStream, bool, bool); 2]) {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{
        WSAPoll, POLLIN, POLLOUT, SOCKET, WSAPOLLFD, WSAPOLL_EVENT_FLAGS,
    };
    let mut asked: Vec<WSAPOLLFD> = sockets
        .into_iter()
        .filter(|(_, read, write)| *read || *write)
        .map(|(socket, read, write)| {
            let mut events = WSAPOLL_EVENT_FLAGS(0);
            if read {
                events |= POLLIN;
            }
            if write {
                events |= POLLOUT;
            }
            WSAPOLLFD {
                fd: SOCKET(socket.as_raw_socket() as usize),
                events,
                revents: WSAPOLL_EVENT_FLAGS(0),
            }
        })
        .collect();
    let count = asked.len() as u32;
    if count == 0 || unsafe { WSAPoll(asked.as_mut_ptr(), count, LOOK_UP.as_millis() as i32) } < 0 {
        std::thread::sleep(Duration::from_millis(3));
    }
}

/// Moves bytes both ways until either side ends. Both sockets must already be
/// non-blocking. `line` is the socket under `web`. Nothing is read faster than
/// the other side takes it.
fn pump<S: Read + Write>(
    mut web: WebSocket<S>,
    line: &TcpStream,
    mut local: TcpStream,
    stop: &AtomicBool,
) {
    let mut buf = vec![0u8; BLOCK];
    // Bytes from the web side still waiting to go into the local socket.
    let mut held: Vec<u8> = Vec::new();
    // Whether the web side still has bytes of ours to push out.
    let mut unsent = false;
    while !stop.load(Ordering::SeqCst) {
        let mut moved = false;
        if unsent {
            match web.flush() {
                Ok(()) => unsent = false,
                Err(tungstenite::Error::Io(e)) if would_block(&e) => {}
                Err(_) => break,
            }
        }
        if !held.is_empty() {
            match local.write(&held) {
                Ok(0) => break,
                Ok(n) => {
                    held.drain(..n);
                    moved = true;
                }
                Err(e) if would_block(&e) => {}
                Err(_) => break,
            }
        }
        if held.is_empty() {
            match web.read() {
                Ok(Message::Binary(bytes)) => {
                    held = bytes;
                    moved = true;
                }
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if would_block(&e) => {}
                Err(_) => break,
            }
        }
        if !unsent {
            match local.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    moved = true;
                    match web.send(Message::Binary(buf[..n].to_vec())) {
                        Ok(()) => {}
                        Err(tungstenite::Error::Io(e)) if would_block(&e) => unsent = true,
                        Err(_) => break,
                    }
                }
                Err(e) if would_block(&e) => {}
                Err(_) => break,
            }
        }
        if !moved {
            wait_for([
                (line, held.is_empty(), unsent),
                (&local, !unsent, !held.is_empty()),
            ]);
        }
    }
    let _ = web.close(None);
    let _ = web.flush();
    let _ = local.shutdown(std::net::Shutdown::Both);
}

/// Whole messages are kept in memory, and we send blocks far below this.
fn limits() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(MAX_MESSAGE),
        max_frame_size: Some(MAX_MESSAGE),
        ..Default::default()
    }
}

struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Accepts what cloudflared forwards and joins each connection to the sharing
/// port on this PC.
pub fn host_bridge(sharing_port: u16, stop: Arc<AtomicBool>) -> Result<u16, String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let active = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            let Ok((stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            if active.fetch_add(1, Ordering::SeqCst) >= MAX_BRIDGES {
                active.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let (guard, stop) = (Counted(active.clone()), stop.clone());
            std::thread::spawn(move || {
                let _guard = guard;
                if stream.set_nonblocking(false).is_err()
                    || stream.set_read_timeout(Some(OPEN_WITHIN)).is_err()
                {
                    return;
                }
                let Ok(web) = tungstenite::accept_with_config(stream, Some(limits())) else {
                    return;
                };
                let Ok(local) = TcpStream::connect((Ipv4Addr::LOCALHOST, sharing_port)) else {
                    return;
                };
                let Ok(line) = web.get_ref().try_clone() else {
                    return;
                };
                if line.set_nonblocking(true).is_err() || local.set_nonblocking(true).is_err() {
                    return;
                }
                pump(web, &line, local, &stop);
            });
        }
    });
    Ok(port)
}

fn local_pair() -> Result<(TcpListener, u16), String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    Ok((listener, port))
}

fn take_one(listener: TcpListener) -> Option<TcpStream> {
    listener.set_nonblocking(true).ok()?;
    let end = Instant::now() + OPEN_WITHIN;
    while Instant::now() < end {
        if let Ok((stream, _)) = listener.accept() {
            return Some(stream);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

type Web = WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>;

fn open_websocket(host: &str) -> Result<(Web, TcpStream), ()> {
    use std::net::ToSocketAddrs;
    let address = (host, 443)
        .to_socket_addrs()
        .map_err(|_| ())?
        .next()
        .ok_or(())?;
    let stream = TcpStream::connect_timeout(&address, OPEN_WITHIN).map_err(|_| ())?;
    stream.set_read_timeout(Some(OPEN_WITHIN)).map_err(|_| ())?;
    let socket = stream.try_clone().map_err(|_| ())?;
    let url = format!("wss://{host}/");
    let (web, _) =
        tungstenite::client_tls_with_config(url, stream, Some(limits()), None).map_err(|_| ())?;
    Ok((web, socket))
}

/// Opens the way to a friend's tunnel and returns a port on this PC that
/// leads to it. Connect to that port as if it were the friend.
pub fn dial(host: &str) -> Result<u16, String> {
    if !valid_host(host) {
        return Err("that is not a Cloudflare quick tunnel address".into());
    }
    // A new tunnel's name takes a few seconds to work everywhere, and a code
    // is often pasted the moment it arrives.
    let mut attempt = 1;
    let (web, socket) = loop {
        match open_websocket(host) {
            Ok(open) => break open,
            Err(()) if attempt < ATTEMPTS => {
                attempt += 1;
                std::thread::sleep(BETWEEN_ATTEMPTS);
            }
            Err(()) => {
                return Err(
                    "couldn't reach their tunnel. It only works while their sharing is on".into(),
                )
            }
        }
    };
    let (listener, port) = local_pair()?;
    std::thread::spawn(move || {
        let Some(local) = take_one(listener) else {
            return;
        };
        if socket.set_nonblocking(true).is_ok() && local.set_nonblocking(true).is_ok() {
            pump(web, &socket, local, &AtomicBool::new(false));
        }
    });
    Ok(port)
}

// -- the tunnel -----------------------------------------------------------------

pub struct Tunnel {
    pub host: String,
    child: Child,
    stop: Arc<AtomicBool>,
    _job: Option<Job>,
}

impl Tunnel {
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts a quick tunnel that leads to the sharing port on this PC.
pub fn start(program: &Path, sharing_port: u16, cancel: &AtomicBool) -> Result<Tunnel, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let bridge = host_bridge(sharing_port, stop.clone())?;
    // An empty settings file, so a tunnel set up on this PC for something else
    // is left alone and not picked up.
    let folder = crate::data::dir().join("bin");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let empty = folder.join("quick-tunnel.yml");
    std::fs::write(&empty, "{}\n").map_err(|e| e.to_string())?;
    let mut child = Command::new(program)
        .arg("tunnel")
        .arg("--config")
        .arg(&empty)
        .args(["--no-autoupdate", "--url"])
        .arg(format!("http://127.0.0.1:{bridge}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .creation_flags(NO_WINDOW)
        .spawn()
        .map_err(|e| format!("couldn't start cloudflared: {e}"))?;
    let job = Job::holding(&child);
    let log = child.stderr.take().ok_or("couldn't read cloudflared")?;
    let (tx, rx) = mpsc::channel();
    // Keeps reading for as long as it runs, or it would stall on a full pipe.
    std::thread::spawn(move || {
        let (mut host, mut told) = (None, false);
        for line in BufReader::new(log).lines().map_while(Result::ok) {
            if host.is_none() {
                host = host_in(&line);
            }
            if !told && line.contains("Registered tunnel connection") {
                if let Some(h) = host.clone() {
                    told = true;
                    let _ = tx.send(h);
                }
            }
        }
    });
    let mut tunnel = Tunnel {
        host: String::new(),
        child,
        stop,
        _job: job,
    };
    let end = Instant::now() + START_WITHIN;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(host) => {
                tunnel.host = host;
                return Ok(tunnel);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("cloudflared stopped before the tunnel was ready".into())
            }
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() > end => {
                return Err(
                    "Cloudflare didn't set up a tunnel in time. Try again in a minute".into(),
                )
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if !tunnel.alive() {
            return Err("cloudflared stopped before the tunnel was ready".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_quick_tunnel_addresses_are_believed() {
        assert!(valid_host("some-four-words.trycloudflare.com"));
        for bad in [
            "trycloudflare.com",
            ".trycloudflare.com",
            "evil.com",
            "a.trycloudflare.com.evil.com",
            "a.b.trycloudflare.com",
            "user@a.trycloudflare.com",
            "a.trycloudflare.com:8080",
            "A.trycloudflare.com",
        ] {
            assert!(!valid_host(bad), "{bad}");
        }
        let line = "INF |  https://some-four-words.trycloudflare.com    |";
        assert_eq!(
            host_in(line).as_deref(),
            Some("some-four-words.trycloudflare.com")
        );
        assert_eq!(host_in("see https://api.trycloudflare.com/tunnel"), None);
        assert_eq!(host_in("see https://developers.cloudflare.com/x"), None);
    }

    /// Anyone who has the tunnel's address can send this, before any approval.
    #[test]
    fn a_huge_message_is_refused_instead_of_kept_in_memory() {
        let sharing = TcpListener::bind("127.0.0.1:0").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let bridge = host_bridge(sharing.local_addr().unwrap().port(), stop.clone()).unwrap();
        let outer = TcpStream::connect(("127.0.0.1", bridge)).unwrap();
        outer
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let (mut web, _) = tungstenite::client(format!("ws://127.0.0.1:{bridge}/"), outer).unwrap();
        // A binary message said to be 8 MB, of which little ever comes.
        let mut head = vec![0x82, 0xff];
        head.extend((8u64 << 20).to_be_bytes());
        head.extend([0; 1024]);
        web.get_mut().write_all(&head).unwrap();
        let answer = web.read();
        let waited = matches!(&answer, Err(tungstenite::Error::Io(e)) if would_block(e));
        assert!(!waited, "it waits for the whole message");
        stop.store(true, Ordering::SeqCst);
    }

    /// The whole path without Cloudflare: a WebSocket client stands where the
    /// internet would be, and a plain server where the sharing port is.
    #[test]
    fn bytes_cross_the_bridge_both_ways_in_bulk() {
        let sharing = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = sharing.local_addr().unwrap().port();
        let echo = std::thread::spawn(move || {
            let (mut s, _) = sharing.accept().unwrap();
            let mut buf = vec![0u8; 8192];
            while let Ok(n) = s.read(&mut buf) {
                if n == 0 || s.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
        });
        let stop = Arc::new(AtomicBool::new(false));
        let bridge = host_bridge(port, stop.clone()).unwrap();
        let outer = TcpStream::connect(("127.0.0.1", bridge)).unwrap();
        let (mut web, _) = tungstenite::client(format!("ws://127.0.0.1:{bridge}/"), outer).unwrap();
        let sent: Vec<u8> = (0..3_000_000u32).map(|i| (i % 249) as u8).collect();
        let mut got = Vec::new();
        let start = Instant::now();
        for (i, chunk) in sent.chunks(60_000).enumerate() {
            web.send(Message::Binary(chunk.to_vec())).unwrap();
            // Reading as we go. A real connection reads on its own thread; here
            // one thread does both, so it never leaves much unread. How much
            // the sockets can hold varies, and a full one would wait for ever.
            while got.len() + 64_000 < (i + 1) * 60_000 {
                if let Message::Binary(b) = web.read().unwrap() {
                    got.extend_from_slice(&b);
                }
            }
        }
        while got.len() < sent.len() {
            if let Message::Binary(b) = web.read().unwrap() {
                got.extend_from_slice(&b);
            }
        }
        assert!(got == sent, "bytes changed on the way");
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "too slow: {:?}",
            start.elapsed()
        );
        // A quiet connection still ends when sharing does.
        stop.store(true, Ordering::SeqCst);
        let end = Instant::now();
        while web.read().is_ok() {}
        assert!(end.elapsed() < Duration::from_secs(5), "it did not stop");
        echo.join().unwrap();
    }
}
