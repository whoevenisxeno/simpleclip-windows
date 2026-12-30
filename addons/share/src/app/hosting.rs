//! Letting a friend in: on your network, through your router, or through a
//! Cloudflare quick tunnel. Everything opened here is closed together.

use super::{background, take, App, Slot};
use crate::invite::{self, Invite};
use crate::{net, tunnel};
use eframe::egui;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RENEW_EVERY: Duration = Duration::from_secs((net::LEASE_SECS / 2) as u64);

pub use crate::invite::Way;

#[derive(Default)]
pub enum Router {
    #[default]
    Off,
    Asking(Slot<Result<net::RouterPort, String>>),
    Open(net::RouterPort, Instant),
    Failed(String),
}

#[derive(Default)]
pub enum Cloud {
    #[default]
    Off,
    Starting {
        done: Slot<Result<tunnel::Tunnel, String>>,
        cancel: Arc<AtomicBool>,
        /// Bytes of cloudflared downloaded so far, and its size.
        step: Arc<Mutex<(u64, u64)>>,
    },
    Open(tunnel::Tunnel),
    Failed(String),
}

/// Asks the router for one thing at a time, in the order they were asked, so
/// removing the last rule can't take away the one just made.
pub struct Queue(Sender<Box<dyn FnOnce() + Send>>);

impl Default for Queue {
    fn default() -> Self {
        let (send, jobs) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        std::thread::spawn(move || jobs.into_iter().for_each(|job| job()));
        Self(send)
    }
}

impl Queue {
    fn ask<T: Send + 'static>(
        &self,
        ctx: &egui::Context,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Slot<T> {
        let slot: Slot<T> = Arc::default();
        let (out, ctx) = (slot.clone(), ctx.clone());
        let _ = self.0.send(Box::new(move || {
            let got = work();
            if let Ok(mut g) = out.lock() {
                *g = Some(got);
            }
            ctx.request_repaint();
        }));
        slot
    }
}

#[derive(Default)]
pub struct Hosting {
    pub way: Way,
    pub router: Router,
    pub cloud: Cloud,
    queue: Queue,
    /// Looked up when sharing starts: is this a Public network?
    looking: Option<Slot<bool>>,
    pub on_public: bool,
    /// Removing the router rule in the background; true when it worked.
    unmapping: Option<Slot<bool>>,
}

impl App {
    pub fn start_hosting(&mut self, ctx: &egui::Context, way: Way) {
        self.stop_hosting(ctx);
        self.addresses = net::local_addresses();
        // A tunnel only needs this PC to talk to itself, so nothing on the
        // network can knock and Windows Firewall has nothing to ask.
        let bind = if way == Way::Tunnel {
            Ipv4Addr::LOCALHOST
        } else {
            Ipv4Addr::UNSPECIFIED
        };
        let port = match self.node.open(bind, self.settings.port()) {
            Ok(p) => p,
            Err(e) => return self.note(false, e),
        };
        self.hosting.way = way;
        if self.settings.prefs.last_way != Some(way) {
            self.settings.prefs.last_way = Some(way);
            self.store();
        }
        self.idle_since = Instant::now();
        // Through a tunnel nothing on the network can reach the port.
        self.hosting.on_public = false;
        self.hosting.looking =
            (way != Way::Tunnel).then(|| background(ctx, net::on_public_network));
        match way {
            Way::Local => {}
            Way::Router => {
                // Written down first, so it gets cleaned up whatever happens next.
                self.settings.mapped_port = Some(port);
                self.store();
                self.hosting.router =
                    Router::Asking(self.hosting.queue.ask(ctx, move || net::open_router(port)));
            }
            Way::Tunnel => {
                let cancel = Arc::new(AtomicBool::new(false));
                let step = Arc::new(Mutex::new((0, 0)));
                let (stop, progress, repaint) = (cancel.clone(), step.clone(), ctx.clone());
                let done = background(ctx, move || {
                    let program = match tunnel::find() {
                        Some(p) => p,
                        None => tunnel::download(&mut |done, size| {
                            if let Ok(mut g) = progress.lock() {
                                *g = (done, size);
                            }
                            repaint.request_repaint();
                        })?,
                    };
                    if stop.load(Ordering::SeqCst) {
                        return Err("cancelled".into());
                    }
                    tunnel::start(&program, port, &stop)
                });
                self.hosting.cloud = Cloud::Starting { done, cancel, step };
            }
        }
    }

    /// Closes the port, the tunnel and the router rule, and drops guests.
    pub fn stop_hosting(&mut self, ctx: &egui::Context) {
        self.node.close();
        self.requests.clear();
        if let Cloud::Starting { cancel, .. } = &self.hosting.cloud {
            cancel.store(true, Ordering::SeqCst);
        }
        // Dropping a tunnel, finished or still starting, ends its program.
        self.hosting.cloud = Cloud::Off;
        self.hosting.router = Router::Off;
        self.unmap(ctx);
    }

    /// Removes our router rule. It stays written down until that works, so
    /// quitting, the next start or an uninstall can try again.
    pub fn unmap(&mut self, ctx: &egui::Context) {
        if let Some(port) = self.settings.mapped_port {
            let queue = &self.hosting.queue;
            self.hosting.unmapping = Some(queue.ask(ctx, move || net::close_router(port).is_ok()));
        }
    }

    /// The same at the end of the program, which waits for it.
    pub fn unmap_and_wait(&mut self) {
        let Some(port) = self.settings.mapped_port else {
            return;
        };
        let (done, wait) = mpsc::channel();
        let _ = self.hosting.queue.0.send(Box::new(move || {
            let _ = done.send(net::close_router(port).is_ok());
        }));
        // If it fails the port stays written down, so the next start or an
        // uninstall tries again.
        if wait.recv_timeout(Duration::from_secs(20)) == Ok(true) {
            self.settings.mapped_port = None;
        }
    }

    /// The code to send a friend, once there is a way in to put in it.
    pub fn invite_code(&self) -> Option<String> {
        let port = self.node.port()?;
        let key = self.node.public_key();
        if self.hosting.way == Way::Tunnel {
            let Cloud::Open(t) = &self.hosting.cloud else {
                return None;
            };
            // Only the tunnel: this PC's addresses are left out.
            return Some(invite::encode(&Invite {
                key,
                addrs: Vec::new(),
                tunnel: Some(t.host.clone()),
            }));
        }
        let outside = match &self.hosting.router {
            Router::Open(r, _) if !r.behind_another_router() => {
                Some(SocketAddrV4::new(r.external, port))
            }
            Router::Asking(_) => return None,
            _ => None,
        };
        let room = 8 - usize::from(outside.is_some());
        let mut addrs: Vec<SocketAddrV4> = self
            .addresses
            .iter()
            .map(|(_, ip)| SocketAddrV4::new(*ip, port))
            .take(room)
            .collect();
        addrs.extend(outside);
        (!addrs.is_empty()).then(|| {
            invite::encode(&Invite {
                key,
                addrs,
                tunnel: None,
            })
        })
    }

    pub fn poll_hosting(&mut self, ctx: &egui::Context) {
        if let Some(public) = take(&mut self.hosting.looking) {
            self.hosting.on_public = public;
        }
        if let Some(removed) = take(&mut self.hosting.unmapping) {
            if removed && self.node.port().is_none() {
                self.settings.mapped_port = None;
                self.store();
            }
        }
        let port = self.node.port();
        match &mut self.hosting.router {
            Router::Asking(slot) => match slot.lock().ok().and_then(|mut g| g.take()) {
                Some(Ok(r)) => self.hosting.router = Router::Open(r, Instant::now()),
                Some(Err(e)) => self.hosting.router = Router::Failed(e),
                None => {}
            },
            Router::Open(r, since) if !r.permanent && since.elapsed() >= RENEW_EVERY => {
                if let Some(port) = port {
                    let queue = &self.hosting.queue;
                    self.hosting.router =
                        Router::Asking(queue.ask(ctx, move || net::open_router(port)));
                }
            }
            _ => {}
        }
        match &mut self.hosting.cloud {
            Cloud::Starting { done, .. } => {
                let got = done.lock().ok().and_then(|mut g| g.take());
                match got {
                    Some(Ok(t)) => {
                        self.hosting.cloud = Cloud::Open(t);
                        self.tell(
                            "Your Cloudflare tunnel is ready. Copy the invite code in Sharing",
                        );
                    }
                    Some(Err(e)) => self.hosting.cloud = Cloud::Failed(e),
                    None => {}
                }
            }
            Cloud::Open(t) => {
                if !t.alive() {
                    self.hosting.cloud = Cloud::Failed("the tunnel stopped".into());
                }
            }
            _ => {}
        }
        if port.is_some() {
            if !self.conns.is_empty() || !self.requests.is_empty() {
                self.idle_since = Instant::now();
            } else if self.idle_since.elapsed() >= self.settings.prefs.close_after() {
                self.stop_hosting(ctx);
                let minutes = self.settings.prefs.close_after().as_secs() / 60;
                self.note(
                    false,
                    format!("Sharing was turned off after {minutes} minutes with nobody connected"),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sharing turned off and on again while the router is still busy.
    #[test]
    fn the_router_is_asked_in_order() {
        let ctx = egui::Context::default();
        let queue = Queue::default();
        let rule = Arc::new(Mutex::new(false));
        let set = |on: bool, wait: u64| {
            let rule = rule.clone();
            queue.ask(&ctx, move || {
                std::thread::sleep(Duration::from_millis(wait));
                *rule.lock().unwrap() = on;
            })
        };
        let _first = set(true, 100);
        let _off = set(false, 50);
        let again = set(true, 0);
        while again.lock().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(*rule.lock().unwrap(), "the old rule's removal came last");
    }
}
