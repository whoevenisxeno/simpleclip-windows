//! Watching a vault clip without downloading it. The video decoder is given an
//! address on this PC, and we fetch the clip from the vault. The vault key
//! stays with us and is never handed to the decoder.
//!
//! The player reads the same clip twice at once, one decoder for the picture
//! and one for the sound. So what comes from the vault is kept in memory and
//! both are served from it: every part crosses the internet once. We also read
//! ahead, which carries playback over a slow moment. Nothing goes to disk.

use crate::safe;
use crate::vault::Client;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const MAX_AT_ONCE: usize = 12;
const MAX_HEAD: u64 = 8 * 1024;
const CHUNK: u64 = 512 * 1024;
/// The most kept in memory: 384 MB.
const KEPT: usize = 768;
/// The start of a clip says what is in it and is read again after every jump,
/// so it is never dropped.
const PINNED: u64 = 8;
/// A reader this close ahead of a fetch will get its part soon enough.
const REACH: u64 = 4;
const FETCHERS: usize = 2;
/// How many failures in a row before giving up.
const RETRIES: u32 = 6;
const GIVE_UP: Duration = Duration::from_secs(60);

/// Reading ahead as far as memory allows: the whole of an ordinary clip.
pub const AHEAD_ALL: u64 = (KEPT as u64 - 64) * CHUNK;

#[derive(Default)]
struct Cache {
    chunks: HashMap<u64, Arc<Vec<u8>>>,
    /// The clip's size, once the vault has said.
    total: Option<u64>,
    /// Where each connection from the player is, in chunks, and whether it is
    /// waiting for that one.
    readers: HashMap<u64, (u64, bool)>,
    next_reader: u64,
    /// Where the last reader was, to carry on from between connections.
    last: u64,
    /// The chunk each fetch is on.
    fetching: [Option<u64>; FETCHERS],
    failures: u32,
    /// It is not the kind of file its name claims.
    refused: bool,
}

impl Cache {
    fn count(&self) -> Option<u64> {
        self.total.map(|t| t.div_ceil(CHUNK))
    }

    fn broken(&self) -> bool {
        self.refused || self.failures > RETRIES
    }

    fn covered(&self, chunk: u64, me: usize) -> bool {
        self.fetching
            .iter()
            .enumerate()
            .any(|(i, f)| i != me && f.is_some_and(|f| f <= chunk && chunk < f + REACH))
    }

    /// A chunk someone is waiting for that nobody is bringing.
    fn urgent(&self, me: usize) -> Option<u64> {
        self.readers
            .values()
            .filter(|(c, waiting)| *waiting && !self.chunks.contains_key(c))
            .map(|(c, _)| *c)
            .filter(|c| !self.covered(*c, me))
            .min()
    }

    fn positions(&self) -> Vec<u64> {
        if self.readers.is_empty() {
            vec![self.last]
        } else {
            self.readers.values().map(|r| r.0).collect()
        }
    }

    /// The nearest missing chunk ahead of a reader.
    fn ahead(&self, window: u64) -> Option<u64> {
        let Some(count) = self.count() else {
            return Some(0);
        };
        self.positions()
            .into_iter()
            .filter_map(|at| {
                (at..(at + window).min(count))
                    .find(|c| !self.chunks.contains_key(c))
                    .map(|c| (c - at, c))
            })
            .min()
            .map(|(_, c)| c)
    }

    fn next_job(&self, me: usize, window: u64) -> Option<u64> {
        if self.broken() {
            return None;
        }
        // One stream reads ahead. The other is for sudden jumps.
        let alone = self.fetching.iter().all(Option::is_none);
        let first = self.total.is_none();
        if first {
            return alone.then_some(0);
        }
        self.urgent(me).or_else(|| {
            alone
                .then(|| self.ahead(window))
                .flatten()
                .filter(|c| !self.covered(*c, me))
        })
    }

    /// Whether a running fetch should go on to `chunk`.
    fn carry_on(&self, chunk: u64, me: usize, window: u64) -> bool {
        if self.count().is_some_and(|n| chunk >= n)
            || self.chunks.contains_key(&chunk)
            || self.covered(chunk, me)
        {
            return false;
        }
        let wanted_here = self
            .readers
            .values()
            .any(|(c, waiting)| *waiting && *c <= chunk && chunk < c + REACH);
        if wanted_here {
            return true;
        }
        // Someone is waiting elsewhere and the other fetch is busy: go there.
        let others_busy = self
            .fetching
            .iter()
            .enumerate()
            .all(|(i, f)| i == me || f.is_some());
        if others_busy && self.urgent(me).is_some() {
            return false;
        }
        self.positions()
            .into_iter()
            .any(|at| at <= chunk && chunk < at + window)
    }

    /// Makes room, dropping what is least likely to be wanted again.
    fn trim(&mut self) {
        let positions = self.positions();
        while self.chunks.len() > KEPT {
            let far = self
                .chunks
                .keys()
                .copied()
                .filter(|c| *c >= PINNED)
                .max_by_key(|c| {
                    positions
                        .iter()
                        // What is behind is worth less than what is ahead.
                        .map(|at| if c >= at { c - at } else { (at - c) * 4 })
                        .min()
                        .unwrap_or(0)
                });
            match far {
                Some(c) => self.chunks.remove(&c),
                None => break,
            };
        }
    }

    /// Where the unbroken run of what we hold ends, starting at `offset`.
    fn held_from(&self, offset: u64) -> u64 {
        let first = offset / CHUNK;
        let mut c = first;
        while self.chunks.contains_key(&c) {
            c += 1;
        }
        if c == first {
            offset
        } else {
            (c * CHUNK).min(self.total.unwrap_or(0))
        }
    }
}

struct Shared {
    client: Client,
    clip: String,
    ext: String,
    /// Only a request carrying this is answered, so nothing else on this PC
    /// can use the relay to read from the vault.
    wanted: String,
    window: u64,
    cache: Mutex<Cache>,
    changed: Condvar,
    stop: AtomicBool,
    active: AtomicUsize,
    fetched: std::sync::atomic::AtomicU64,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, Cache>) -> MutexGuard<'a, Cache> {
        self.changed
            .wait_timeout(guard, Duration::from_millis(100))
            .unwrap_or_else(|e| e.into_inner())
            .0
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

/// One clip being watched. Dropping it ends the relay.
pub struct Relay {
    shared: Arc<Shared>,
    port: u16,
    pub url: String,
}

impl Relay {
    /// `ahead` is how many bytes to load beyond what is playing.
    pub fn start(client: Client, clip: &str, ahead: u64) -> Result<Self, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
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
            ext,
            wanted,
            window: (ahead.min(AHEAD_ALL) / CHUNK).max(REACH * 2),
            cache: Mutex::default(),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            fetched: Default::default(),
        });
        for me in 0..FETCHERS {
            let one = shared.clone();
            std::thread::spawn(move || fetcher(&one, me));
        }
        let inner = shared.clone();
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                if inner.stopped() {
                    return;
                }
                let Ok(socket) = socket else {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                if inner.active.fetch_add(1, Ordering::SeqCst) >= MAX_AT_ONCE {
                    inner.active.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let one = inner.clone();
                std::thread::spawn(move || {
                    let _ = serve(&one, socket);
                    one.active.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Ok(Self { shared, port, url })
    }

    /// Bytes fetched from the vault so far.
    pub fn received(&self) -> u64 {
        self.shared.fetched.load(Ordering::Relaxed)
    }

    /// How far the clip is loaded without a gap, starting at `offset`.
    pub fn loaded_from(&self, offset: u64) -> u64 {
        self.shared.lock().held_from(offset)
    }

    /// The vault stopped answering, or sent something that isn't the clip.
    pub fn broken(&self) -> bool {
        self.shared.lock().broken()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.changed.notify_all();
        // It waits for a caller, so it takes one to notice.
        let port = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let _ = TcpStream::connect_timeout(&port, Duration::from_millis(200));
    }
}

fn fetcher(shared: &Shared, me: usize) {
    while !shared.stopped() {
        let job = {
            let mut cache = shared.lock();
            match cache.next_job(me, shared.window) {
                Some(chunk) => {
                    cache.fetching[me] = Some(chunk);
                    Some(chunk)
                }
                None => {
                    drop(shared.wait(cache));
                    None
                }
            }
        };
        let Some(chunk) = job else {
            continue;
        };
        let good = fetch_from(shared, me, chunk);
        let failures = {
            let mut cache = shared.lock();
            cache.fetching[me] = None;
            if !good {
                cache.failures += 1;
            }
            cache.failures
        };
        shared.changed.notify_all();
        if !good {
            std::thread::sleep(Duration::from_millis(300 * u64::from(failures.min(8))));
        }
    }
}

/// Reads from `chunk` onwards for as long as it is useful. False when the
/// vault let us down.
fn fetch_from(shared: &Shared, me: usize, mut chunk: u64) -> bool {
    let start = chunk * CHUNK;
    let Ok(response) = shared.client.part(&shared.clip, start, None) else {
        return false;
    };
    let Some((from, _, total)) = response
        .header("Content-Range")
        .and_then(parse_content_range)
    else {
        return false;
    };
    {
        let mut cache = shared.lock();
        if from != start || cache.total.is_some_and(|t| t != total) {
            return false;
        }
        cache.total = Some(total);
    }
    let mut body = response.into_reader();
    loop {
        if shared.stopped() {
            return true;
        }
        let length = CHUNK.min(total.saturating_sub(chunk * CHUNK));
        let mut data = vec![0u8; length as usize];
        if body.read_exact(&mut data).is_err() {
            return false;
        }
        let mut cache = shared.lock();
        // The same check a download gets. Without it a tampered vault could
        // pass the decoder a playlist dressed up as a clip, which can send it
        // off to other addresses.
        if chunk == 0 {
            let right = data
                .first_chunk::<12>()
                .is_some_and(|head| safe::head_matches(head, &shared.ext));
            if !right {
                cache.refused = true;
                return true;
            }
        }
        shared.fetched.fetch_add(length, Ordering::Relaxed);
        cache.chunks.insert(chunk, Arc::new(data));
        cache.failures = 0;
        cache.trim();
        chunk += 1;
        let more = cache.carry_on(chunk, me, shared.window);
        cache.fetching[me] = more.then_some(chunk);
        drop(cache);
        shared.changed.notify_all();
        if !more {
            return true;
        }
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
    let id = {
        let mut cache = shared.lock();
        cache.next_reader += 1;
        let id = cache.next_reader;
        let at = range.map_or(0, |r| r.0 / CHUNK);
        cache.readers.insert(id, (at, false));
        cache.last = at;
        id
    };
    shared.changed.notify_all();
    let result = answer(shared, socket, id, method == "HEAD", range);
    shared.lock().readers.remove(&id);
    result
}

/// The chunk, waiting for it to arrive. None if it never will.
fn chunk_for(shared: &Shared, reader: u64, chunk: u64) -> Option<(Arc<Vec<u8>>, u64)> {
    let since = Instant::now();
    let mut cache = shared.lock();
    cache.last = chunk;
    loop {
        // Nothing is passed on until the start has been checked.
        let checked = cache.chunks.contains_key(&0);
        let found = cache.chunks.get(&chunk).cloned().filter(|_| checked);
        let waiting = found.is_none();
        cache.readers.insert(reader, (chunk, waiting));
        if let (Some(data), Some(total)) = (found, cache.total) {
            return Some((data, total));
        }
        let beyond = cache.count().is_some_and(|n| chunk >= n);
        if beyond || cache.broken() || shared.stopped() || since.elapsed() > GIVE_UP {
            return None;
        }
        shared.changed.notify_all();
        cache = shared.wait(cache);
    }
}

fn answer(
    shared: &Shared,
    mut socket: TcpStream,
    reader: u64,
    head_only: bool,
    range: Option<(u64, Option<u64>)>,
) -> std::io::Result<()> {
    let (start, end) = range.unwrap_or((0, None));
    let Some((mut data, total)) = chunk_for(shared, reader, start / CHUNK) else {
        let past = shared.lock().total.is_some_and(|t| start >= t);
        let status = if past {
            "416 Range Not Satisfiable"
        } else {
            "502 Bad Gateway"
        };
        return refuse(socket, status);
    };
    if start >= total {
        return refuse(socket, "416 Range Not Satisfiable");
    }
    let to = end.map_or(total - 1, |e| e.min(total - 1));
    let status = if range.is_some() {
        "206 Partial Content"
    } else {
        "200 OK"
    };
    let mut headers = format!(
        "HTTP/1.1 {status}\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\n\
         Content-Length: {}\r\nConnection: close\r\n",
        to - start + 1
    );
    if range.is_some() {
        headers.push_str(&format!("Content-Range: bytes {start}-{to}/{total}\r\n"));
    }
    headers.push_str("\r\n");
    socket.write_all(headers.as_bytes())?;
    if head_only {
        return Ok(());
    }
    let mut at = start;
    loop {
        let base = at / CHUNK * CHUNK;
        let from = (at - base) as usize;
        let until = ((to + 1 - base) as usize).min(data.len());
        // Waits here while the player is paused or far enough ahead.
        socket.write_all(&data[from..until])?;
        at = base + until as u64;
        if at > to {
            return Ok(());
        }
        match chunk_for(shared, reader, at / CHUNK) {
            Some((next, _)) => data = next,
            None => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_relay_stops_listening() {
        let client = Client::new("http://127.0.0.1:9", "token-token-token-token").unwrap();
        let relay = Relay::start(client, "shared/a.mp4", 0).unwrap();
        let port = SocketAddr::from((Ipv4Addr::LOCALHOST, relay.port));
        let reach = || TcpStream::connect_timeout(&port, Duration::from_millis(500)).is_ok();
        assert!(reach());
        drop(relay);
        let end = Instant::now() + Duration::from_secs(10);
        while reach() {
            assert!(Instant::now() < end, "still listening");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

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

    fn cache(total_chunks: u64, held: &[u64]) -> Cache {
        let mut c = Cache {
            total: Some(total_chunks * CHUNK),
            ..Default::default()
        };
        for &i in held {
            c.chunks.insert(i, Arc::new(Vec::new()));
        }
        c
    }

    #[test]
    fn one_stream_reads_ahead_and_the_other_serves_jumps() {
        let mut c = cache(100, &[0, 1]);
        c.readers.insert(1, (1, false));
        assert_eq!(c.next_job(0, 10), Some(2));
        c.fetching[0] = Some(2);
        assert_eq!(c.next_job(1, 10), None, "two streams doing one job");
        // Both decoders wanting what is already on its way start nothing.
        c.readers.insert(2, (3, true));
        assert_eq!(c.next_job(1, 10), None);
        // A jump far ahead does.
        c.readers.insert(3, (60, true));
        assert_eq!(c.next_job(1, 10), Some(60));
    }

    #[test]
    fn reading_ahead_stops_at_the_window_and_at_the_end() {
        let mut c = cache(100, &[0, 1, 2, 3]);
        c.readers.insert(1, (0, false));
        assert_eq!(c.next_job(0, 4), None);
        assert!(!c.carry_on(4, 0, 4));
        assert!(c.carry_on(4, 0, 8));
        let mut c = cache(3, &[0, 1, 2]);
        c.readers.insert(1, (1, false));
        assert_eq!(c.next_job(0, 50), None);
    }

    #[test]
    fn what_is_held_is_counted_up_to_the_first_gap() {
        let c = cache(10, &[0, 1, 2, 5]);
        assert_eq!(c.held_from(10), 3 * CHUNK);
        assert_eq!(c.held_from(4 * CHUNK), 4 * CHUNK);
        assert_eq!(c.held_from(5 * CHUNK + 7), 6 * CHUNK);
    }

    #[test]
    fn memory_is_limited_and_keeps_the_start_and_what_is_coming() {
        let held: Vec<u64> = (0..KEPT as u64 + 100).collect();
        let mut c = cache(2000, &held);
        c.readers.insert(1, (500, false));
        c.trim();
        assert_eq!(c.chunks.len(), KEPT);
        assert!((0..PINNED).all(|i| c.chunks.contains_key(&i)));
        assert!((500..600).all(|i| c.chunks.contains_key(&i)));
        assert!(!c.chunks.contains_key(&(PINNED + 1)));
    }
}
