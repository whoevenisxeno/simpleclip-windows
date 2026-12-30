//! Friend to friend sharing. One side opens a port, the other connects, the
//! host says yes or no, and from then on both can offer clips to each other.
//!
//! Rules this module enforces, whatever the other side sends:
//! - nothing is shared with a connection that has not been approved
//!   (host) or verified (the side that dialled);
//! - a friend can only fetch files you put on your share list, by number,
//!   never by path;
//! - a file is only written if you asked for it or said yes to it.

use crate::safe;
use crate::vault::{tidy_meta, Meta};
use crate::wire::{self, Frame, Item, Keys, Link, Msg, CHUNK};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const PING_EVERY: Duration = Duration::from_secs(20);
const SILENCE_LIMIT: Duration = Duration::from_secs(75);
const ANSWER_TIME: Duration = Duration::from_secs(90);
const CONNECT_TIME: Duration = Duration::from_secs(4);
const MAX_HANDSHAKES: usize = 8;
const MAX_WAITING: usize = 3;
const MAX_SESSIONS: usize = 8;
const MAX_SHARES: usize = 400;
/// How much of a share list goes in one message.
const PAGE_BYTES: usize = 40_000;
/// Descriptions in a share list are shortened to this.
const LIST_NOTE: usize = 400;
const PREVIEW_PART: usize = 40_000;
const PREVIEW_PARTS: usize = 8;
pub const MAX_PREVIEW: usize = 200 * 1024;
/// Preview pictures kept for, or made for, one friend on one connection.
const MAX_PREVIEWS: usize = 500;
const MAX_QUEUE: usize = 32;
const MAX_OFFERS: usize = 20;
/// Offers one friend can make on one connection, answered or not.
const MAX_OFFERS_EVER: usize = 500;
/// How long an address that was turned away has to wait before asking again.
const COOL_OFF: Duration = Duration::from_secs(60);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// How the app describes its own clips. Without one, clips are sent bare.
#[derive(Clone, Copy)]
pub struct Describer {
    pub meta: fn(&Path) -> Meta,
    pub preview: fn(&Path) -> Option<Vec<u8>>,
}

impl Default for Describer {
    fn default() -> Self {
        Self {
            meta: |_| Meta::default(),
            preview: |_| None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Policy {
    pub name: String,
    pub download_dir: PathBuf,
    /// Keys the user chose to always let in.
    pub trusted: HashSet<[u8; 32]>,
    pub blocked: HashSet<[u8; 32]>,
    /// Leave bookmarks and descriptions out of what we send.
    pub keep_details: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Peer {
    pub session: u64,
    pub name: String,
    pub addr: String,
    pub key: [u8; 32],
    pub safety: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Someone wants in. Answer with `Node::answer`.
    Request {
        peer: Peer,
    },
    RequestGone {
        session: u64,
    },
    /// We dialled and are waiting for the host to say yes.
    Waiting {
        session: u64,
        safety: String,
    },
    /// `verified` false means the user must compare safety codes first.
    Connected {
        peer: Peer,
        verified: bool,
        incoming: bool,
    },
    ConnectFailed(String),
    Disconnected {
        session: u64,
        why: String,
    },
    /// A friend's clip arrived, with what they wrote about it. Sent just
    /// before `Done`.
    Received {
        path: PathBuf,
        meta: Meta,
        /// The friend's name.
        from: String,
    },
    RemoteList {
        session: u64,
    },
    /// The friend withdrew an offer, so its question has to go.
    OfferGone {
        session: u64,
        xfer: u64,
    },
    Offered {
        session: u64,
        xfer: u64,
        name: String,
        size: u64,
    },
    Done {
        name: String,
        sending: bool,
        result: Result<Option<PathBuf>, String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub name: String,
    pub done: u64,
    pub size: u64,
    pub sending: bool,
}

#[derive(Debug, Clone)]
pub struct Share {
    pub item: Item,
    pub path: PathBuf,
}

enum Out {
    Msg(Msg),
    Send {
        xfer: u64,
        path: PathBuf,
        name: String,
        size: u64,
    },
    Cancel(u64),
    Close,
}

struct Incoming {
    meta: Meta,
    name: String,
    size: u64,
    done: u64,
    part: PathBuf,
    file: File,
    hash: Sha256,
}

#[derive(Default)]
struct State {
    verified: bool,
    remote: Vec<Item>,
    /// Files we asked for or accepted and that have not started yet.
    expected: HashMap<u64, (String, u64, Meta)>,
    /// Offers from the friend waiting for the user.
    offered: HashMap<u64, (String, u64, Meta)>,
    /// Previews we asked for, and the pieces that have come so far.
    asked_previews: HashSet<u64>,
    preview_parts: HashMap<u64, Vec<Option<String>>>,
    previews: HashMap<u64, Arc<Vec<u8>>>,
    /// Previews the friend has already had from us.
    served: HashSet<u64>,
    /// Every offer number the friend has used. None can be used again, so what
    /// the user is shown cannot be swapped before they answer.
    seen_offers: HashSet<u64>,
    /// Our offers waiting for the friend.
    offers_out: HashMap<u64, (PathBuf, String, u64)>,
    receiving: HashMap<u64, Incoming>,
    sending: usize,
}

/// Someone asking to connect: their key, and where the answer goes.
type Waiting = ([u8; 32], Sender<bool>);

struct Session {
    /// Previews waiting to be made for this friend.
    jobs: Sender<Job>,
    peer: Peer,
    incoming: bool,
    out: Sender<Out>,
    stream: TcpStream,
    state: Mutex<State>,
}

struct Listening {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
    port: u16,
}

struct Inner {
    keys: Keys,
    policy: Mutex<Policy>,
    shares: Mutex<Vec<Share>>,
    describer: Mutex<Describer>,
    sessions: Mutex<HashMap<u64, Arc<Session>>>,
    waiting: Mutex<HashMap<u64, Waiting>>,
    progress: Mutex<BTreeMap<(u64, u64), Progress>>,
    listening: Mutex<Option<Listening>>,
    handshakes: AtomicUsize,
    refused: Mutex<HashMap<IpAddr, Instant>>,
    /// Bumped on every close, so a late "yes" cannot revive a closed port.
    generation: AtomicU64,
    events: Mutex<Sender<Event>>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Inner {
    fn emit(&self, e: Event) {
        let _ = lock(&self.events).send(e);
        (self.wake)();
    }

    fn session(&self, id: u64) -> Option<Arc<Session>> {
        lock(&self.sessions).get(&id).cloned()
    }

    fn note(&self, key: (u64, u64), p: Progress) {
        lock(&self.progress).insert(key, p);
        (self.wake)();
    }

    fn done(
        &self,
        key: (u64, u64),
        name: String,
        sending: bool,
        result: Result<Option<PathBuf>, String>,
    ) {
        lock(&self.progress).remove(&key);
        self.emit(Event::Done {
            name,
            sending,
            result,
        });
    }

    /// What goes with a clip of ours, as the settings allow.
    fn meta_to_send(&self, path: &Path) -> Meta {
        let mut meta = (lock(&self.describer).meta)(path);
        if lock(&self.policy).keep_details {
            meta.keep_private();
        }
        meta
    }

    fn share_pages(&self) -> Vec<Msg> {
        let items: Vec<Item> = lock(&self.shares).iter().map(|s| s.item.clone()).collect();
        let mut pages: Vec<Vec<Item>> = vec![Vec::new()];
        let mut size = 0;
        for item in items {
            let bytes = serde_json::to_vec(&item).map_or(0, |b| b.len()) + 1;
            if size + bytes > PAGE_BYTES && size > 0 {
                pages.push(Vec::new());
                size = 0;
            }
            size += bytes;
            if let Some(page) = pages.last_mut() {
                page.push(item);
            }
        }
        pages
            .into_iter()
            .enumerate()
            .map(|(i, items)| Msg::List {
                first: i == 0,
                items,
            })
            .collect()
    }

    fn send_list(&self, s: &Session) {
        for m in self.share_pages() {
            let _ = s.out.send(Out::Msg(m));
        }
    }
}

#[derive(Clone)]
pub struct Node {
    inner: Arc<Inner>,
}

impl Node {
    pub fn new(
        keys: Keys,
        policy: Policy,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> (Self, Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        let inner = Inner {
            keys,
            policy: Mutex::new(policy),
            shares: Mutex::default(),
            describer: Mutex::default(),
            sessions: Mutex::default(),
            waiting: Mutex::default(),
            progress: Mutex::default(),
            listening: Mutex::default(),
            handshakes: AtomicUsize::new(0),
            refused: Mutex::default(),
            generation: AtomicU64::new(0),
            events: Mutex::new(tx),
            wake: Box::new(wake),
        };
        (
            Self {
                inner: Arc::new(inner),
            },
            rx,
        )
    }

    pub fn public_key(&self) -> [u8; 32] {
        self.inner.keys.public
    }

    pub fn set_policy(&self, policy: Policy) {
        let blocked = policy.blocked.clone();
        *lock(&self.inner.policy) = policy;
        let kicked: Vec<u64> = lock(&self.inner.sessions)
            .values()
            .filter(|s| blocked.contains(&s.peer.key))
            .map(|s| s.peer.session)
            .collect();
        for id in kicked {
            self.disconnect(id);
        }
    }

    pub fn set_describer(&self, describer: Describer) {
        *lock(&self.inner.describer) = describer;
    }

    /// The preview of a friend's clip, once it has arrived.
    pub fn preview(&self, session: u64, id: u64) -> Option<Arc<Vec<u8>>> {
        lock(&self.inner.session(session)?.state)
            .previews
            .get(&id)
            .cloned()
    }

    /// Asks for the preview of a clip the friend shares or offers. Asking
    /// again does nothing.
    pub fn want_preview(&self, session: u64, id: u64) {
        let Some(s) = self.inner.session(session) else {
            return;
        };
        let mut st = lock(&s.state);
        let new = st.verified
            && st.previews.len() < MAX_PREVIEWS
            && !st.previews.contains_key(&id)
            && st.asked_previews.insert(id);
        if new {
            let _ = s.out.send(Out::Msg(Msg::GetPreview { id }));
        }
    }

    pub fn port(&self) -> Option<u16> {
        lock(&self.inner.listening).as_ref().map(|l| l.port)
    }

    /// Starts accepting connections. Port 0 picks any free port.
    pub fn open(&self, bind: Ipv4Addr, port: u16) -> Result<u16, String> {
        let mut slot = lock(&self.inner.listening);
        if let Some(l) = slot.as_ref() {
            return Ok(l.port);
        }
        let listener = TcpListener::bind((bind, port))
            .map_err(|e| format!("couldn't open port {port}: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let (inner, flag) = (self.inner.clone(), stop.clone());
        let generation = inner.generation.load(Ordering::SeqCst);
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, addr)) => accept(&inner, stream, addr, generation),
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        });
        *slot = Some(Listening { stop, thread, port });
        Ok(port)
    }

    /// Closes the port, turns away anyone waiting and drops everyone who came
    /// in through it.
    pub fn close(&self) {
        let was = lock(&self.inner.listening).take();
        if let Some(l) = was {
            l.stop.store(true, Ordering::SeqCst);
            let _ = l.thread.join();
        }
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        for (_, (_, answer)) in lock(&self.inner.waiting).drain() {
            let _ = answer.send(false);
        }
        let ids: Vec<u64> = lock(&self.inner.sessions)
            .values()
            .filter(|s| s.incoming)
            .map(|s| s.peer.session)
            .collect();
        for id in ids {
            self.disconnect(id);
        }
    }

    pub fn answer(&self, session: u64, yes: bool) {
        if let Some((_, tx)) = lock(&self.inner.waiting).remove(&session) {
            let _ = tx.send(yes);
        }
    }

    /// Connects through a friend's Cloudflare quick tunnel. `settled` as in
    /// `connect`.
    pub fn connect_through(
        &self,
        direct: Vec<SocketAddr>,
        host: String,
        pin: [u8; 32],
        settled: bool,
    ) {
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            // The same network or VPN is faster, so that is tried first.
            if !direct.is_empty() && dial(&inner, &direct, Some(pin), settled).is_ok() {
                return;
            }
            let result = crate::tunnel::dial(&host).and_then(|port| {
                let local = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
                dial(&inner, &[local], Some(pin), settled)
            });
            if let Err(why) = result {
                inner.emit(Event::ConnectFailed(why));
            }
        });
    }

    /// Tries each address in turn. `pin` is the key the other end must hold.
    /// `settled` when it came from the friend, so there is no safety code to
    /// compare. A key a vault passed on is not settled: the vault could have
    /// put another one in its place.
    pub fn connect(&self, addrs: Vec<SocketAddr>, pin: Option<[u8; 32]>, settled: bool) {
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            if let Err(why) = dial(&inner, &addrs, pin, settled) {
                inner.emit(Event::ConnectFailed(why));
            }
        });
    }

    /// The user compared safety codes and they matched.
    pub fn verify(&self, session: u64) {
        if let Some(s) = self.inner.session(session) {
            lock(&s.state).verified = true;
            self.inner.send_list(&s);
        }
    }

    pub fn disconnect(&self, session: u64) {
        if let Some(s) = self.inner.session(session) {
            let _ = s.out.send(Out::Close);
            let _ = s.stream.shutdown(Shutdown::Both);
        }
    }

    pub fn disconnect_all(&self) {
        let ids: Vec<u64> = lock(&self.inner.sessions).keys().copied().collect();
        for id in ids {
            self.disconnect(id);
        }
    }

    /// Replaces the share list and tells every verified friend.
    pub fn set_shares(&self, paths: &[PathBuf]) {
        let mut next: Vec<Share> = Vec::new();
        {
            let old = lock(&self.inner.shares);
            for p in paths.iter().take(MAX_SHARES) {
                let Some((name, size)) = describe(p) else {
                    continue;
                };
                let id = old
                    .iter()
                    .find(|s| &s.path == p)
                    .map_or_else(safe::random_u64, |s| s.item.id);
                let mut meta = self.inner.meta_to_send(p);
                meta.note = meta.note.chars().take(LIST_NOTE).collect();
                next.push(Share {
                    item: Item {
                        id,
                        name,
                        size,
                        meta,
                    },
                    path: p.clone(),
                });
            }
        }
        *lock(&self.inner.shares) = next;
        let all: Vec<Arc<Session>> = lock(&self.inner.sessions).values().cloned().collect();
        for s in all {
            if lock(&s.state).verified {
                self.inner.send_list(&s);
            }
        }
    }

    pub fn shares(&self) -> Vec<Share> {
        lock(&self.inner.shares).clone()
    }

    pub fn remote_list(&self, session: u64) -> Vec<Item> {
        self.inner
            .session(session)
            .map(|s| lock(&s.state).remote.clone())
            .unwrap_or_default()
    }

    /// Downloads one file from the friend's share list.
    pub fn get(&self, session: u64, item: u64) -> Result<(), String> {
        let s = self.inner.session(session).ok_or("not connected")?;
        let mut st = lock(&s.state);
        if !st.verified {
            return Err("compare the safety codes first".into());
        }
        if st.expected.len() + st.receiving.len() >= MAX_QUEUE {
            return Err("too many downloads at once".into());
        }
        let found = st
            .remote
            .iter()
            .find(|i| i.id == item)
            .ok_or("that clip is gone")?;
        let name = safe::clean_name(&found.name).ok_or("that is not a clip")?;
        let size = found.size;
        let meta = found.meta.clone();
        let xfer = safe::random_u64();
        st.expected.insert(xfer, (name, size, meta));
        let _ = s.out.send(Out::Msg(Msg::Get { id: item, xfer }));
        Ok(())
    }

    /// Asks the friend to take a file. Nothing moves until they accept.
    pub fn offer(&self, session: u64, path: &Path) -> Result<(), String> {
        let s = self.inner.session(session).ok_or("not connected")?;
        let (name, size) = describe(path).ok_or("only clips and screenshots can be sent")?;
        let mut st = lock(&s.state);
        if !st.verified {
            return Err("compare the safety codes first".into());
        }
        if st.offers_out.len() >= MAX_OFFERS {
            return Err("wait for your friend to answer the earlier ones".into());
        }
        let xfer = safe::random_u64();
        st.offers_out
            .insert(xfer, (path.to_path_buf(), name.clone(), size));
        let meta = self.inner.meta_to_send(path);
        let _ = s.out.send(Out::Msg(Msg::Offer {
            xfer,
            name,
            size,
            meta,
        }));
        Ok(())
    }

    pub fn answer_offer(&self, session: u64, xfer: u64, yes: bool) {
        let Some(s) = self.inner.session(session) else {
            return;
        };
        let mut st = lock(&s.state);
        let Some(offer) = st.offered.remove(&xfer) else {
            return;
        };
        let msg = if yes && st.verified {
            st.expected.insert(xfer, offer);
            Msg::Accept { xfer }
        } else {
            Msg::Decline {
                xfer,
                reason: "declined".into(),
            }
        };
        let _ = s.out.send(Out::Msg(msg));
    }

    /// What the friend wrote about a clip they are offering.
    pub fn offer_meta(&self, session: u64, xfer: u64) -> Option<Meta> {
        lock(&self.inner.session(session)?.state)
            .offered
            .get(&xfer)
            .map(|o| o.2.clone())
    }

    pub fn progress(&self) -> Vec<((u64, u64), Progress)> {
        lock(&self.inner.progress)
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect()
    }

    pub fn cancel(&self, session: u64, xfer: u64) {
        let Some(s) = self.inner.session(session) else {
            return;
        };
        let got = {
            let mut st = lock(&s.state);
            st.expected.remove(&xfer);
            st.receiving.remove(&xfer)
        };
        match got {
            Some(r) => {
                let name = r.name.clone();
                discard(r);
                let _ = s.out.send(Out::Msg(Msg::Cancel { xfer }));
                self.inner
                    .done((session, xfer), name, false, Err("cancelled".into()));
            }
            None => {
                let _ = s.out.send(Out::Cancel(xfer));
            }
        }
    }
}

fn describe(path: &Path) -> Option<(String, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let name = safe::clean_name(path.file_name()?.to_str()?)?;
    (meta.is_file() && meta.len() > 0 && meta.len() <= safe::MAX_FILE).then_some((name, meta.len()))
}

fn discard(r: Incoming) {
    drop(r.file);
    let _ = std::fs::remove_file(r.part);
}

struct Slot(Arc<Inner>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.handshakes.fetch_sub(1, Ordering::SeqCst);
    }
}

fn accept(inner: &Arc<Inner>, stream: TcpStream, addr: SocketAddr, generation: u64) {
    if inner.handshakes.fetch_add(1, Ordering::SeqCst) >= MAX_HANDSHAKES {
        inner.handshakes.fetch_sub(1, Ordering::SeqCst);
        return;
    }
    let slot = Slot(inner.clone());
    let inner = inner.clone();
    std::thread::spawn(move || {
        if stream.set_nonblocking(false).is_err() {
            return;
        }
        let Ok(mut link) = wire::respond(stream, &inner.keys) else {
            return;
        };
        let Ok(Frame::Msg(Msg::Hello { name })) = link.reader.recv(wire::HANDSHAKE_TIME) else {
            return;
        };
        drop(slot);
        let name = match safe::clean_text(&name, 40) {
            n if n.is_empty() => "Someone".to_string(),
            n => n,
        };
        let (blocked, trusted, my_name) = {
            let p = lock(&inner.policy);
            (
                p.blocked.contains(&link.remote),
                p.trusted.contains(&link.remote),
                p.name.clone(),
            )
        };
        if blocked {
            let _ = link.writer.send(&Msg::Denied {
                reason: "not allowed".into(),
            });
            return;
        }
        if lock(&inner.sessions).len() >= MAX_SESSIONS {
            let _ = link.writer.send(&Msg::Denied {
                reason: "the host is full".into(),
            });
            return;
        }
        let peer = Peer {
            session: safe::random_u64(),
            name,
            addr: addr.ip().to_string(),
            key: link.remote,
            safety: link.safety.clone(),
        };
        let yes = trusted || {
            let cooling = lock(&inner.refused)
                .get(&addr.ip())
                .is_some_and(|t| t.elapsed() < COOL_OFF);
            let yes = !cooling && ask(&inner, &peer);
            if !yes && !cooling {
                let mut refused = lock(&inner.refused);
                refused.retain(|_, t| t.elapsed() < COOL_OFF);
                refused.insert(addr.ip(), Instant::now());
            }
            yes
        };
        if !yes || inner.generation.load(Ordering::SeqCst) != generation {
            let _ = link.writer.send(&Msg::Denied {
                reason: "the host said no".into(),
            });
            return;
        }
        if link.writer.send(&Msg::Welcome { name: my_name }).is_err() {
            return;
        }
        run(&inner, link, peer, Some(generation), true);
    });
}

/// Puts the request in front of the user and waits for the answer. One
/// question per key and a few at a time, so nobody can flood the screen.
fn ask(inner: &Arc<Inner>, peer: &Peer) -> bool {
    let (tx, rx) = mpsc::channel();
    {
        let mut waiting = lock(&inner.waiting);
        if waiting.len() >= MAX_WAITING || waiting.values().any(|(k, _)| *k == peer.key) {
            return false;
        }
        waiting.insert(peer.session, (peer.key, tx));
    }
    inner.emit(Event::Request { peer: peer.clone() });
    let yes = rx.recv_timeout(ANSWER_TIME).unwrap_or(false);
    lock(&inner.waiting).remove(&peer.session);
    inner.emit(Event::RequestGone {
        session: peer.session,
    });
    yes
}

fn dial(
    inner: &Arc<Inner>,
    addrs: &[SocketAddr],
    pin: Option<[u8; 32]>,
    settled: bool,
) -> Result<(), String> {
    let mut why = "no address to try".to_string();
    let mut link: Option<(Link, SocketAddr)> = None;
    for addr in addrs {
        let got = TcpStream::connect_timeout(addr, CONNECT_TIME)
            .map_err(|_| {
                format!(
                    "couldn't reach {addr}. Is their port open and allowed through the firewall?"
                )
            })
            .and_then(|s| wire::initiate(s, &inner.keys, pin));
        match got {
            Ok(l) => {
                link = Some((l, *addr));
                break;
            }
            Err(e) => why = e,
        }
    }
    let (mut link, addr) = link.ok_or(why)?;
    let (name, trusted) = {
        let p = lock(&inner.policy);
        if p.blocked.contains(&link.remote) {
            return Err("you blocked this person".into());
        }
        (p.name.clone(), p.trusted.contains(&link.remote))
    };
    link.writer.send(&Msg::Hello { name })?;
    let session = safe::random_u64();
    inner.emit(Event::Waiting {
        session,
        safety: link.safety.clone(),
    });
    let host = match link.reader.recv(ANSWER_TIME + Duration::from_secs(10))? {
        Frame::Msg(Msg::Welcome { name }) => safe::clean_text(&name, 40),
        Frame::Msg(Msg::Denied { reason }) => {
            return Err(format!("not let in: {}", safe::clean_text(&reason, 80)))
        }
        _ => return Err("unexpected answer".into()),
    };
    let peer = Peer {
        session,
        name: host,
        addr: addr.ip().to_string(),
        key: link.remote,
        safety: link.safety.clone(),
    };
    let verified = (settled && pin.is_some()) || trusted;
    let inner = inner.clone();
    std::thread::spawn(move || run(&inner, link, peer, None, verified));
    Ok(())
}

/// `through` is set for a guest: the opening of the port they came in by.
fn run(inner: &Arc<Inner>, link: Link, peer: Peer, through: Option<u64>, verified: bool) {
    let incoming = through.is_some();
    let Link {
        mut reader, writer, ..
    } = link;
    let (tx, rx) = mpsc::channel();
    let Some(stream) = writer.socket() else {
        return;
    };
    let (jobs, waiting_jobs) = mpsc::channel();
    let previews_out = tx.clone();
    std::thread::spawn(move || preview_worker(waiting_jobs, previews_out));
    let session = Arc::new(Session {
        jobs,
        peer: peer.clone(),
        incoming,
        out: tx,
        stream,
        state: Mutex::new(State {
            verified,
            ..Default::default()
        }),
    });
    let id = peer.session;
    lock(&inner.sessions).insert(id, session.clone());
    // The port may have closed while this guest was being let in. Checked
    // after the insert, so either this or `close` is sure to drop them.
    if through.is_some_and(|g| inner.generation.load(Ordering::SeqCst) != g) {
        let _ = session.stream.shutdown(Shutdown::Both);
    }
    inner.emit(Event::Connected {
        peer,
        verified,
        incoming,
    });
    if verified {
        inner.send_list(&session);
    }
    let (i2, s2) = (inner.clone(), session.clone());
    let sender = std::thread::spawn(move || send_loop(&i2, &s2, writer, rx));
    let why = loop {
        let frame = match reader.recv(SILENCE_LIMIT) {
            Ok(f) => f,
            Err(e) => break e,
        };
        if let Err(e) = receive(inner, &session, frame) {
            break e;
        }
    };
    let _ = session.out.send(Out::Close);
    let _ = session.stream.shutdown(Shutdown::Both);
    let _ = sender.join();
    let half: Vec<(u64, Incoming)> = lock(&session.state).receiving.drain().collect();
    for (xfer, r) in half {
        let name = r.name.clone();
        discard(r);
        inner.done(
            (id, xfer),
            name,
            false,
            Err("the connection dropped".into()),
        );
    }
    lock(&inner.progress).retain(|k, _| k.0 != id);
    lock(&inner.sessions).remove(&id);
    inner.emit(Event::Disconnected { session: id, why });
}

fn receive(inner: &Arc<Inner>, s: &Arc<Session>, frame: Frame) -> Result<(), String> {
    let id = s.peer.session;
    let reply = |m: Msg| {
        let _ = s.out.send(Out::Msg(m));
    };
    let msg = match frame {
        Frame::Chunk(xfer, data) => return take_chunk(inner, s, xfer, &data),
        Frame::Msg(m) => m,
    };
    match msg {
        Msg::Ping => {}
        Msg::List { first, items } => {
            let mut st = lock(&s.state);
            if first {
                st.remote.clear();
            }
            for i in items {
                if st.remote.len() >= MAX_SHARES {
                    break;
                }
                if let Some(name) = safe::clean_name(&i.name).filter(|_| i.size <= safe::MAX_FILE) {
                    let mut meta = i.meta;
                    tidy_meta(&mut meta);
                    st.remote.push(Item {
                        id: i.id,
                        name,
                        size: i.size,
                        meta,
                    });
                }
            }
            drop(st);
            inner.emit(Event::RemoteList { session: id });
        }
        Msg::Get { id: item, xfer } => {
            let share = lock(&inner.shares)
                .iter()
                .find(|x| x.item.id == item)
                .cloned();
            let mut st = lock(&s.state);
            match share {
                Some(x) if st.verified && st.sending < MAX_QUEUE => {
                    st.sending += 1;
                    let _ = s.out.send(Out::Send {
                        xfer,
                        path: x.path,
                        name: x.item.name,
                        size: x.item.size,
                    });
                }
                _ => reply(Msg::Decline {
                    xfer,
                    reason: "not available".into(),
                }),
            }
        }
        Msg::Offer {
            xfer,
            name,
            size,
            mut meta,
        } => {
            tidy_meta(&mut meta);
            let name = safe::clean_name(&name);
            let mut st = lock(&s.state);
            match name {
                Some(name)
                    if st.verified
                        && size > 0
                        && size <= safe::MAX_FILE
                        && st.offered.len() < MAX_OFFERS
                        && !st.expected.contains_key(&xfer)
                        && !st.receiving.contains_key(&xfer)
                        && st.seen_offers.len() < MAX_OFFERS_EVER
                        && st.seen_offers.insert(xfer) =>
                {
                    st.offered.insert(xfer, (name.clone(), size, meta));
                    drop(st);
                    inner.emit(Event::Offered {
                        session: id,
                        xfer,
                        name,
                        size,
                    });
                }
                _ => reply(Msg::Decline {
                    xfer,
                    reason: "not accepted".into(),
                }),
            }
        }
        Msg::Accept { xfer } => {
            let mut st = lock(&s.state);
            if let Some((path, name, size)) = st.offers_out.remove(&xfer) {
                st.sending += 1;
                let _ = s.out.send(Out::Send {
                    xfer,
                    path,
                    name,
                    size,
                });
            }
        }
        Msg::Decline { xfer, reason } => {
            let name = {
                let mut st = lock(&s.state);
                st.offers_out
                    .remove(&xfer)
                    .map(|o| (o.1, true))
                    .or_else(|| st.expected.remove(&xfer).map(|e| (e.0, false)))
            };
            if let Some((name, sending)) = name {
                let why = safe::clean_text(&reason, 80);
                inner.done((id, xfer), name, sending, Err(why));
            }
        }
        Msg::Start { xfer, size } => {
            let mut st = lock(&s.state);
            // The name and size are the ones the user saw and agreed to.
            let Some((name, want, meta)) = st.expected.remove(&xfer) else {
                return Ok(());
            };
            let started = if size == want {
                start_file(inner, &name, size)
            } else {
                Err("the file changed, ask for it again".to_string())
            };
            match started {
                Ok((part, file)) => {
                    inner.note(
                        (id, xfer),
                        Progress {
                            name: name.clone(),
                            done: 0,
                            size,
                            sending: false,
                        },
                    );
                    st.receiving.insert(
                        xfer,
                        Incoming {
                            meta,
                            name,
                            size,
                            done: 0,
                            part,
                            file,
                            hash: Sha256::new(),
                        },
                    );
                }
                Err(e) => {
                    drop(st);
                    reply(Msg::Cancel { xfer });
                    inner.done((id, xfer), name, false, Err(e));
                }
            }
        }
        Msg::End { xfer, sha256 } => {
            let got = lock(&s.state).receiving.remove(&xfer);
            if let Some(r) = got {
                let name = r.name.clone();
                let meta = r.meta.clone();
                let dir = lock(&inner.policy).download_dir.clone();
                let result = keep(r, &dir, &sha256).map(Some);
                if let Ok(Some(path)) = &result {
                    inner.emit(Event::Received {
                        path: path.clone(),
                        meta,
                        from: s.peer.name.clone(),
                    });
                }
                inner.done((id, xfer), name, false, result);
            }
        }
        Msg::Cancel { xfer } => {
            let got = {
                let mut st = lock(&s.state);
                if st.offered.remove(&xfer).is_some() {
                    inner.emit(Event::OfferGone { session: id, xfer });
                }
                st.expected.remove(&xfer);
                st.receiving.remove(&xfer)
            };
            match got {
                Some(r) => {
                    let name = r.name.clone();
                    discard(r);
                    inner.done(
                        (id, xfer),
                        name,
                        false,
                        Err("cancelled by your friend".into()),
                    );
                }
                None => {
                    let _ = s.out.send(Out::Cancel(xfer));
                }
            }
        }
        Msg::GetPreview { id: wanted } => {
            let shared = lock(&inner.shares)
                .iter()
                .find(|x| x.item.id == wanted)
                .map(|x| x.path.clone());
            let mut st = lock(&s.state);
            let path = shared.or_else(|| st.offers_out.get(&wanted).map(|o| o.0.clone()));
            // The same rule as for the clip itself, once for each clip.
            if let Some(path) = path {
                if st.verified && st.served.len() < MAX_PREVIEWS && st.served.insert(wanted) {
                    let describer = *lock(&inner.describer);
                    let _ = s.jobs.send((wanted, path, describer));
                }
            }
        }
        Msg::Preview {
            id: about,
            part,
            parts,
            data,
        } => {
            if take_preview(&mut lock(&s.state), about, part, parts, data) {
                inner.emit(Event::RemoteList { session: id });
            }
        }
        Msg::Hello { .. } | Msg::Welcome { .. } | Msg::Denied { .. } => {
            return Err("unexpected message".into())
        }
    }
    Ok(())
}

/// Collects the pieces of a preview we asked for. True once it is whole.
fn take_preview(st: &mut State, id: u64, part: u8, parts: u8, data: String) -> bool {
    let (part, parts) = (usize::from(part), usize::from(parts));
    if !st.asked_previews.contains(&id)
        || st.previews.contains_key(&id)
        || parts == 0
        || parts > PREVIEW_PARTS
        || part >= parts
        || data.len() > PREVIEW_PART
    {
        return false;
    }
    let pieces = st
        .preview_parts
        .entry(id)
        .or_insert_with(|| vec![None; parts]);
    if pieces.len() != parts {
        return false;
    }
    pieces[part] = Some(data);
    if pieces.iter().any(Option::is_none) {
        return false;
    }
    let whole: String = st
        .preview_parts
        .remove(&id)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    match base64::engine::general_purpose::STANDARD.decode(whole) {
        Ok(bytes) if bytes.len() <= MAX_PREVIEW && bytes.starts_with(b"\x89PNG") => {
            st.previews.insert(id, Arc::new(bytes));
            true
        }
        _ => false,
    }
}

/// A preview to make: its number, the file and how to picture it.
type Job = (u64, PathBuf, Describer);

/// Makes previews one at a time, away from the connection.
fn preview_worker(jobs: Receiver<Job>, out: Sender<Out>) {
    for (id, path, describer) in jobs {
        let Some(bytes) = (describer.preview)(&path).filter(|b| b.len() <= MAX_PREVIEW) else {
            continue;
        };
        let text = base64::engine::general_purpose::STANDARD.encode(bytes);
        let pieces: Vec<&[u8]> = text.as_bytes().chunks(PREVIEW_PART).collect();
        let parts = pieces.len() as u8;
        for (part, piece) in pieces.into_iter().enumerate() {
            let data = String::from_utf8_lossy(piece).into_owned();
            let msg = Msg::Preview {
                id,
                part: part as u8,
                parts,
                data,
            };
            if out.send(Out::Msg(msg)).is_err() {
                return;
            }
        }
    }
}

fn start_file(inner: &Inner, name: &str, size: u64) -> Result<(PathBuf, File), String> {
    let dir = lock(&inner.policy).download_dir.clone();
    safe::prepare_dir(&dir, size)?;
    let part = dir.join(format!("{name}.{:016x}.part", safe::random_u64()));
    let file = File::options()
        .write(true)
        .create_new(true)
        .open(&part)
        .map_err(|e| format!("couldn't create the file: {e}"))?;
    Ok((part, file))
}

fn take_chunk(inner: &Inner, s: &Session, xfer: u64, data: &[u8]) -> Result<(), String> {
    let id = s.peer.session;
    let mut st = lock(&s.state);
    let Some(r) = st.receiving.get_mut(&xfer) else {
        return Ok(());
    };
    if r.done + data.len() as u64 > r.size {
        return Err("your friend sent more than they said they would".into());
    }
    if let Err(e) = r.file.write_all(data) {
        if let Some(r) = st.receiving.remove(&xfer) {
            let name = r.name.clone();
            discard(r);
            drop(st);
            let _ = s.out.send(Out::Msg(Msg::Cancel { xfer }));
            inner.done((id, xfer), name, false, Err(format!("couldn't save: {e}")));
        }
        return Ok(());
    }
    r.hash.update(data);
    r.done += data.len() as u64;
    let p = Progress {
        name: r.name.clone(),
        done: r.done,
        size: r.size,
        sending: false,
    };
    drop(st);
    inner.note((id, xfer), p);
    Ok(())
}

fn keep(r: Incoming, dir: &Path, sha256: &str) -> Result<PathBuf, String> {
    let Incoming {
        meta: _,
        name,
        size,
        done,
        part,
        mut file,
        hash,
    } = r;
    let flushed = file.flush();
    drop(file);
    let check = || {
        flushed.map_err(|e| format!("couldn't save: {e}"))?;
        if done != size || safe::hex(&hash.finalize()) != sha256 {
            return Err("the file arrived damaged".to_string());
        }
        if !safe::looks_like_media(&part, &name) {
            return Err("it is not really a video or picture, so it was deleted".to_string());
        }
        let to = safe::settle(&part, dir, &name).map_err(|e| format!("couldn't save: {e}"))?;
        safe::mark_from_internet(&to);
        Ok(to)
    };
    let out = check();
    if out.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    out
}

struct Upload {
    xfer: u64,
    name: String,
    size: u64,
    done: u64,
    file: File,
    hash: Sha256,
}

fn send_loop(inner: &Inner, s: &Session, mut writer: wire::Writer, rx: Receiver<Out>) {
    let id = s.peer.session;
    let mut queue: VecDeque<Upload> = VecDeque::new();
    let mut buf = vec![0u8; CHUNK];
    let mut last = Instant::now();
    let finished = |name: String, xfer: u64, result: Result<Option<PathBuf>, String>| {
        let mut st = lock(&s.state);
        st.sending = st.sending.saturating_sub(1);
        drop(st);
        inner.done((id, xfer), name, true, result);
    };
    'outer: loop {
        let mut next = if queue.is_empty() {
            match rx.recv_timeout(PING_EVERY) {
                Ok(o) => Some(o),
                Err(RecvTimeoutError::Timeout) => Some(Out::Msg(Msg::Ping)),
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            rx.try_recv().ok()
        };
        while let Some(order) = next {
            let sent = match order {
                Out::Close => break 'outer,
                Out::Msg(m) => {
                    last = Instant::now();
                    writer.send(&m)
                }
                Out::Send {
                    xfer,
                    path,
                    name,
                    size,
                } => {
                    let opened = File::open(&path)
                        .ok()
                        .filter(|f| f.metadata().is_ok_and(|m| m.len() == size));
                    match opened {
                        Some(file) => {
                            queue.push_back(Upload {
                                xfer,
                                name,
                                size,
                                done: 0,
                                file,
                                hash: Sha256::new(),
                            });
                            writer.send(&Msg::Start { xfer, size })
                        }
                        None => {
                            finished(name, xfer, Err("the file moved or changed".into()));
                            writer.send(&Msg::Decline {
                                xfer,
                                reason: "not available".into(),
                            })
                        }
                    }
                }
                Out::Cancel(xfer) => {
                    if let Some(at) = queue.iter().position(|u| u.xfer == xfer) {
                        if let Some(u) = queue.remove(at) {
                            finished(u.name, xfer, Err("cancelled".into()));
                        }
                        writer.send(&Msg::Cancel { xfer })
                    } else {
                        Ok(())
                    }
                }
            };
            if sent.is_err() {
                break 'outer;
            }
            next = rx.try_recv().ok();
        }
        if last.elapsed() >= PING_EVERY {
            last = Instant::now();
            if writer.send(&Msg::Ping).is_err() {
                break;
            }
        }
        let Some(mut u) = queue.pop_front() else {
            continue;
        };
        let want = (u.size - u.done).min(CHUNK as u64) as usize;
        if u.file.read_exact(&mut buf[..want]).is_err() {
            finished(u.name, u.xfer, Err("couldn't read the file".into()));
            if writer.send(&Msg::Cancel { xfer: u.xfer }).is_err() {
                break;
            }
            continue;
        }
        u.hash.update(&buf[..want]);
        u.done += want as u64;
        if writer.chunk(u.xfer, &buf[..want]).is_err() {
            break;
        }
        inner.note(
            (id, u.xfer),
            Progress {
                name: u.name.clone(),
                done: u.done,
                size: u.size,
                sending: true,
            },
        );
        if u.done < u.size {
            queue.push_back(u);
        } else {
            let sha256 = safe::hex(&u.hash.finalize());
            if writer
                .send(&Msg::End {
                    xfer: u.xfer,
                    sha256,
                })
                .is_err()
            {
                break;
            }
            finished(u.name, u.xfer, Ok(None));
        }
    }
    let _ = s.stream.shutdown(Shutdown::Both);
}
