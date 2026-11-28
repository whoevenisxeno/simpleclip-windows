//! Watching a vault clip without downloading it. The video decoder is given an
//! address on this PC; we fetch just the parts it asks for from the vault.
//! The vault key stays with us and is never handed to the decoder.

use crate::safe;
use crate::vault::Client;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const MAX_AT_ONCE: usize = 12;
const MAX_HEAD: u64 = 8 * 1024;
const BLOCK: usize = 64 * 1024;
/// How many times a cut connection is picked up again with nothing gained.
const RETRIES: u32 = 4;

struct Shared {
    client: Client,
    clip: String,
    /// Only a request carrying this is answered, so nothing else on this PC
    /// can use the relay to read from the vault.
    wanted: String,
    ext: String,
    stop: AtomicBool,
    active: AtomicUsize,
    received: AtomicU64,
}

/// One clip being watched. Dropping it ends the relay.
pub struct Relay {
    shared: Arc<Shared>,
    pub url: String,
}

impl Relay {
    pub fn start(client: Client, clip: &str) -> Result<Self, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let ext = clip
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .filter(|e| safe::MEDIA.contains(&e.as_str()))
            .ok_or("that is not a clip")?;
        let secret = format!("{:016x}{:016x}", safe::random_u64(), safe::random_u64());
        let wanted = format!("/{secret}/clip.{ext}");
        let url = format!("http://127.0.0.1:{port}{wanted}");
        let shared = Arc::new(Shared {
            client,
            clip: clip.to_string(),
            wanted,
            ext,
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            received: AtomicU64::new(0),
        });
        let inner = shared.clone();
        std::thread::spawn(move || {
            while !inner.stop.load(Ordering::SeqCst) {
                let Ok((socket, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(15));
                    continue;
                };
                if inner.active.fetch_add(1, Ordering::SeqCst) >= MAX_AT_ONCE {
                    inner.active.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let one = inner.clone();
                std::thread::spawn(move || {
                    if socket.set_nonblocking(false).is_ok() {
                        let _ = serve(&one, socket);
                    }
                    one.active.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Ok(Self { shared, url })
    }

    /// Bytes fetched from the vault so far.
    pub fn received(&self) -> u64 {
        self.shared.received.load(Ordering::Relaxed)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }
}

/// "bytes=100-" gives (100, None).
fn parse_range(value: &str) -> Option<(u64, Option<u64>)> {
    let (first, last) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
    let start = first.parse().ok()?;
    match last {
        "" => Some((start, None)),
        l => Some((start, Some(l.parse().ok().filter(|l| *l >= start)?))),
    }
}

/// "bytes 100-199/1000" gives (100, 199, 1000).
fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
    let (span, total) = value.trim().strip_prefix("bytes ")?.split_once('/')?;
    let (a, b) = span.split_once('-')?;
    let (a, b, total) = (a.parse().ok()?, b.parse().ok()?, total.parse().ok()?);
    (a <= b && b < total).then_some((a, b, total))
}

fn refuse(mut socket: TcpStream, status: &str) -> std::io::Result<()> {
    write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

fn serve(shared: &Shared, socket: TcpStream) -> std::io::Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut head = BufReader::new(socket.try_clone()?).take(MAX_HEAD);
    let mut first = String::new();
    head.read_line(&mut first)?;
    let mut range = None;
    loop {
        let mut line = String::new();
        if head.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("range") {
                range = parse_range(value);
            }
        }
    }
    let mut words = first.split_whitespace();
    let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    if path != shared.wanted || !matches!(method, "GET" | "HEAD") {
        return refuse(socket, "404 Not Found");
    }
    relay(shared, socket, method == "HEAD", range)
}

fn relay(
    shared: &Shared,
    mut socket: TcpStream,
    head_only: bool,
    range: Option<(u64, Option<u64>)>,
) -> std::io::Result<()> {
    let (start, end) = range.unwrap_or((0, None));
    let Ok(first) = shared.client.part(&shared.clip, start, end) else {
        return refuse(socket, "502 Bad Gateway");
    };
    let Some((from, to, total)) = first.header("Content-Range").and_then(parse_content_range)
    else {
        return refuse(socket, "416 Range Not Satisfiable");
    };
    if from != start {
        return refuse(socket, "502 Bad Gateway");
    }
    let mut body = first.into_reader();
    // The same check a download gets. Without it a tampered vault could pass
    // the decoder a playlist dressed up as a clip, which can send it off to
    // other addresses.
    let mut opening = Vec::new();
    if from == 0 {
        let mut head = [0u8; 12];
        if to < 11 || body.read_exact(&mut head).is_err() || !safe::head_matches(&head, &shared.ext)
        {
            return refuse(socket, "502 Bad Gateway");
        }
        opening = head.to_vec();
    }
    let status = if range.is_some() {
        "206 Partial Content"
    } else {
        "200 OK"
    };
    let mut headers = format!(
        "HTTP/1.1 {status}\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\n\
         Content-Length: {}\r\nConnection: close\r\n",
        to - from + 1
    );
    if range.is_some() {
        headers.push_str(&format!("Content-Range: bytes {from}-{to}/{total}\r\n"));
    }
    headers.push_str("\r\n");
    socket.write_all(headers.as_bytes())?;
    if head_only {
        return Ok(());
    }
    socket.write_all(&opening)?;
    shared
        .received
        .fetch_add(opening.len() as u64, Ordering::Relaxed);
    let mut at = from + opening.len() as u64;
    let mut buf = vec![0u8; BLOCK];
    let mut failures = 0;
    while at <= to {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let want = (to - at + 1).min(BLOCK as u64) as usize;
        match body.read(&mut buf[..want]) {
            Ok(n) if n > 0 => {
                failures = 0;
                at += n as u64;
                shared.received.fetch_add(n as u64, Ordering::Relaxed);
                // Waits here while the player is paused or far enough ahead.
                socket.write_all(&buf[..n])?;
            }
            // A long pause can make the vault hang up, so carry on from here.
            _ => {
                failures += 1;
                if failures > RETRIES {
                    break;
                }
                std::thread::sleep(Duration::from_millis(300 * u64::from(failures)));
                if let Ok(again) = shared.client.part(&shared.clip, at, Some(to)) {
                    let right = again
                        .header("Content-Range")
                        .and_then(parse_content_range)
                        .is_some_and(|(a, _, _)| a == at);
                    if right {
                        body = again.into_reader();
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_read_both_ways() {
        assert_eq!(parse_range(" bytes=0-"), Some((0, None)));
        assert_eq!(parse_range("bytes=5-9"), Some((5, Some(9))));
        for bad in ["bytes=-5", "bytes=9-5", "items=1-2", "bytes=1-2,4-5", ""] {
            assert_eq!(parse_range(bad), None, "{bad}");
        }
        assert_eq!(parse_content_range("bytes 5-9/100"), Some((5, 9, 100)));
        for bad in ["bytes 5-100/100", "bytes */100", "bytes 9-5/100"] {
            assert_eq!(parse_content_range(bad), None, "{bad}");
        }
    }
}
