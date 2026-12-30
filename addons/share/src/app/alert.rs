//! Telling you that a friend is asking for something, when you aren't looking
//! at Sharing: SimpleClip's own popup card (it shows over a game), a sound and
//! a flashing taskbar button.
//!
//! This runs where events arrive, not where the window is drawn. Windows stops
//! drawing a window that is hidden or minimised, and that is exactly when a
//! notification matters.

use super::hosted::{self, Host};
use crate::data::Prefs;
use crate::media;
use crate::p2p::Event;
use crate::safe;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{
    FlashWindowEx, GetAncestor, GetForegroundWindow, GetWindowRect, IsIconic, IsWindowVisible,
    PostMessageW, FLASHWINFO, FLASHW_TIMERNOFG, FLASHW_TRAY, GA_ROOT, WM_PAINT,
};

impl Switches {
    pub fn set(&self, prefs: &Prefs) {
        self.popup.store(prefs.notify_popup, Ordering::Relaxed);
        self.sound.store(prefs.notify_sound, Ordering::Relaxed);
    }

    /// Which windows to look at and flash. Called while drawing, until known.
    pub fn find_windows(&self, host: Option<&Host>) {
        match host {
            Some(host) => {
                let (window, page) = host.windows();
                self.window.store(window, Ordering::Relaxed);
                self.page.store(page, Ordering::Relaxed);
                self.own.store(page, Ordering::Relaxed);
            }
            None => {
                if self.window.load(Ordering::Relaxed) == 0 {
                    let window = hosted::standalone_window();
                    self.window.store(window, Ordering::Relaxed);
                    self.own.store(window, Ordering::Relaxed);
                }
            }
        }
    }
}

/// How often a hidden window is looked after.
const ROUNDS: Duration = Duration::from_secs(1);
/// The same friend asking again this soon says nothing new.
const AGAIN_AFTER: Duration = Duration::from_secs(20);
/// However many ask, no more than this many notifications in a minute.
const PER_MINUTE: usize = 6;

/// What the window tells the notifier, kept up to date as things change.
#[derive(Default)]
pub struct Switches {
    pub popup: AtomicBool,
    pub sound: AtomicBool,
    /// SimpleClip's window when we are a page in it, otherwise ours.
    pub window: AtomicIsize,
    /// The window we draw in, page or not. 0 until it is known.
    pub own: AtomicIsize,
    /// Our page, when we are one.
    pub page: AtomicIsize,
    /// Whether the window did its rounds since `keep_going` last looked.
    pub drawn: AtomicBool,
}

impl Switches {
    /// Nobody can see the window: it, or SimpleClip's around it, is hidden or
    /// minimised.
    pub fn unseen(&self) -> bool {
        let own = self.own.load(Ordering::Relaxed);
        own != 0
            && unsafe {
                !IsWindowVisible(handle(own)).as_bool()
                    || IsIconic(GetAncestor(handle(own), GA_ROOT)).as_bool()
            }
    }
}

/// All the upkeep (closing the port after a while, renewing the router's rule,
/// starting the next upload) is done where the window is drawn, and Windows
/// doesn't draw one that is hidden or minimised. So a window that has not been
/// drawn lately is asked to by hand.
pub fn keep_going(switches: Arc<Switches>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(ROUNDS);
        if switches.drawn.swap(false, Ordering::Relaxed) {
            continue;
        }
        let window = switches.own.load(Ordering::Relaxed);
        if window != 0 {
            unsafe {
                let _ = PostMessageW(Some(handle(window)), WM_PAINT, WPARAM(0), LPARAM(0));
            }
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum About {
    Connect,
    Clip,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub about: About,
    pub session: u64,
    pub title: String,
    pub line: String,
}

/// Decides what is worth saying.
#[derive(Default)]
pub struct Filter {
    names: HashMap<u64, String>,
    said: HashMap<(About, String), Instant>,
    recent: Vec<Instant>,
}

impl Filter {
    pub fn notice(&mut self, event: &Event, now: Instant) -> Option<Notice> {
        let notice = match event {
            Event::Request { peer } => {
                self.names.insert(peer.session, peer.name.clone());
                Notice {
                    about: About::Connect,
                    session: peer.session,
                    title: format!("{} wants to connect", peer.name),
                    line: "Open Sharing in SimpleClip to answer".into(),
                }
            }
            Event::Connected { peer, incoming, .. } => {
                let asked = self.names.insert(peer.session, peer.name.clone()).is_some();
                // Someone on your Always allow list comes in without asking.
                if !incoming || asked {
                    return None;
                }
                Notice {
                    about: About::Connect,
                    session: peer.session,
                    title: format!("{} connected to you", peer.name),
                    line: "They are on your Always allow list".into(),
                }
            }
            Event::Offered { session, size, .. } => {
                let name = self.names.get(session).map_or("A friend", String::as_str);
                Notice {
                    about: About::Clip,
                    session: *session,
                    title: format!("{name} wants to send you a clip"),
                    line: format!(
                        "{}. Open Sharing to accept or decline",
                        safe::size_text(*size)
                    ),
                }
            }
            _ => return None,
        };
        // By name, so reconnecting doesn't get round the wait.
        let key = (notice.about, notice.title.clone());
        let lately = self
            .said
            .get(&key)
            .is_some_and(|at| now.duration_since(*at) < AGAIN_AFTER);
        self.recent
            .retain(|at| now.duration_since(*at) < Duration::from_secs(60));
        if lately || self.recent.len() >= PER_MINUTE {
            return None;
        }
        self.said
            .retain(|_, at| now.duration_since(*at) < AGAIN_AFTER);
        self.said.insert(key, now);
        self.recent.push(now);
        Some(notice)
    }
}

fn handle(raw: isize) -> HWND {
    HWND(raw as *mut core::ffi::c_void)
}

/// Is the person already looking at Sharing?
pub fn watching(switches: &Switches) -> bool {
    let window = switches.window.load(Ordering::Relaxed);
    if window == 0 || unsafe { GetForegroundWindow() } != handle(window) {
        return false;
    }
    let page = switches.page.load(Ordering::Relaxed);
    if page == 0 {
        return true;
    }
    // A page that is out of sight waits far off the window.
    let (mut mine, mut theirs) = (RECT::default(), RECT::default());
    unsafe {
        GetWindowRect(handle(page), &mut mine).is_ok()
            && GetWindowRect(handle(window), &mut theirs).is_ok()
            && mine.right > theirs.left
            && mine.bottom > theirs.top
    }
}

fn flash(window: isize) {
    if window == 0 {
        return;
    }
    let info = FLASHWINFO {
        cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
        hwnd: handle(window),
        // Until the window is brought to the front.
        dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
        uCount: 0,
        dwTimeout: 0,
    };
    unsafe {
        let _ = FlashWindowEx(&info);
    }
}

fn chime() {
    unsafe {
        let _ = PlaySoundW(
            w!("SystemNotification"),
            None,
            SND_ALIAS | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

/// Shows it by every way that is switched on. The popup is drawn by
/// SimpleClip's recorder; without it there is still the sound and the flash.
pub fn show(switches: &Switches, title: &str, line: &str) -> bool {
    flash(switches.window.load(Ordering::Relaxed));
    if switches.sound.load(Ordering::Relaxed) {
        chime();
    }
    !switches.popup.load(Ordering::Relaxed) || media::popup(title, line)
}

/// Passes events on to the window, notifying about those that need an answer.
/// `wake` asks the window to take a look.
pub fn watch(
    events: Receiver<Event>,
    switches: Arc<Switches>,
    wake: impl Fn() + Send + 'static,
) -> Receiver<Event> {
    let (send, passed_on) = mpsc::channel();
    std::thread::spawn(move || {
        let mut filter = Filter::default();
        for event in events {
            if let Some(notice) = filter.notice(&event, Instant::now()) {
                if !watching(&switches) {
                    let switches = switches.clone();
                    // The recorder may be slow to answer. Events must not wait.
                    std::thread::spawn(move || show(&switches, &notice.title, &notice.line));
                }
            }
            if send.send(event).is_err() {
                return;
            }
            wake();
        }
    });
    passed_on
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::p2p::Peer;

    fn peer(session: u64, name: &str) -> Peer {
        Peer {
            session,
            name: name.into(),
            addr: String::new(),
            key: [0; 32],
            safety: String::new(),
        }
    }

    fn offer(session: u64) -> Event {
        Event::Offered {
            session,
            xfer: 1,
            name: "a.mp4".into(),
            size: 2_000_000,
        }
    }

    /// A real friend connecting, through the notifier, to a stand-in for
    /// SimpleClip's recorder that notes what it was asked to show.
    #[test]
    fn a_real_connection_request_reaches_the_recorder_without_any_window() {
        use crate::p2p::{Node, Policy};
        use interprocess::local_socket::{prelude::*, GenericNamespaced, ListenerOptions};
        use sc_core::ipc::{self, Envelope, Request, Response, IPC_VERSION};

        let pipe = format!("sc-share-alert-test-{}", std::process::id());
        let name = pipe.clone().to_ns_name::<GenericNamespaced>().unwrap();
        let listener = ListenerOptions::new().name(name).create_sync().unwrap();
        std::env::set_var("SC_SOCKET", &pipe);
        let (shown, popups) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = std::io::BufReader::new(&stream);
                let asked: Option<Envelope<Request>> =
                    ipc::read_message(&mut reader, IPC_VERSION).ok().flatten();
                let mut writer = &stream;
                let _ = ipc::write_message(&mut writer, &Envelope::new(1, Response::Ok));
                if let Some(Request::Popup { title, line }) = asked.map(|e| e.payload) {
                    let _ = shown.send((title, line));
                }
            }
        });
        let policy = |name: &str| Policy {
            name: name.into(),
            download_dir: std::env::temp_dir(),
            ..Default::default()
        };
        let (host, events) = Node::new(crate::wire::generate_keys(), policy("Host"), || {});
        let switches = Arc::new(Switches::default());
        switches.popup.store(true, Ordering::Relaxed);
        let (woke, wakes) = mpsc::channel();
        // Nobody is drawing: the events are not even read yet.
        let passed_on = watch(events, switches, move || {
            let _ = woke.send(());
        });
        let port = host.open(std::net::Ipv4Addr::LOCALHOST, 0).unwrap();
        let (guest, _guest_events) = Node::new(crate::wire::generate_keys(), policy("Vin"), || {});
        guest.connect(vec![([127, 0, 0, 1], port).into()], None, false);
        let (title, line) = popups
            .recv_timeout(Duration::from_secs(15))
            .expect("no popup was asked for");
        assert_eq!(title, "Vin wants to connect");
        assert!(line.contains("Open Sharing"));
        // The window still gets the request, and is woken for it.
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(
            passed_on.recv_timeout(Duration::from_secs(5)),
            Ok(Event::Request { .. })
        ));
        std::env::remove_var("SC_SOCKET");
        host.close();
    }

    #[test]
    fn asking_to_connect_and_to_send_are_both_announced_by_name() {
        let mut f = Filter::default();
        let now = Instant::now();
        let ask = Event::Request {
            peer: peer(1, "Marco"),
        };
        let got = f.notice(&ask, now).unwrap();
        assert_eq!((got.about, got.session), (About::Connect, 1));
        assert_eq!(got.title, "Marco wants to connect");
        let got = f.notice(&offer(1), now).unwrap();
        assert_eq!(got.title, "Marco wants to send you a clip");
        assert!(got.line.starts_with("1.9 MB") || got.line.starts_with("2.0 MB"));
    }

    #[test]
    fn a_friend_we_joined_is_named_too_and_other_events_are_quiet() {
        let mut f = Filter::default();
        let now = Instant::now();
        let joined = Event::Connected {
            peer: peer(7, "Vin"),
            verified: true,
            incoming: false,
        };
        assert_eq!(f.notice(&joined, now), None);
        assert_eq!(f.notice(&Event::ConnectFailed("no".into()), now), None);
        let got = f.notice(&offer(7), now).unwrap();
        assert_eq!(got.title, "Vin wants to send you a clip");
    }

    #[test]
    fn someone_always_allowed_is_announced_when_they_come_in() {
        let mut f = Filter::default();
        let now = Instant::now();
        let came_in = |session, name: &str| Event::Connected {
            peer: peer(session, name),
            verified: true,
            incoming: true,
        };
        let got = f.notice(&came_in(3, "Icomak"), now).unwrap();
        assert_eq!(got.title, "Icomak connected to you");
        // After asking, being let in is no news.
        let ask = Event::Request {
            peer: peer(4, "Scali"),
        };
        assert!(f.notice(&ask, now).is_some());
        assert_eq!(f.notice(&came_in(4, "Scali"), now), None);
    }

    #[test]
    fn many_clips_or_a_pest_do_not_flood_the_screen() {
        let mut f = Filter::default();
        let start = Instant::now();
        assert!(f.notice(&offer(1), start).is_some());
        for i in 1..10 {
            assert!(f
                .notice(&offer(1), start + Duration::from_secs(i))
                .is_none());
        }
        assert!(f.notice(&offer(1), start + AGAIN_AFTER).is_some());
        // Many different names still stop at the limit for a minute.
        let later = start + Duration::from_secs(120);
        let shown = (0..30)
            .filter(|i| {
                let ask = Event::Request {
                    peer: peer(100 + i, &format!("guest {i}")),
                };
                f.notice(&ask, later).is_some()
            })
            .count();
        assert_eq!(shown, PER_MINUTE);
    }
}
