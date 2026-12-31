use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, RecvTimeoutError};
use interprocess::local_socket::{prelude::*, GenericNamespaced, Stream};
use sc_core::ipc::{self, Envelope, Request, Response, IPC_VERSION};
use std::io::BufReader;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
const POLL_EVERY: Duration = Duration::from_secs(1);
const QUICK: Duration = Duration::from_secs(5);
const SAVING: Duration = Duration::from_secs(60);
const NOT_RUNNING: &str = "SimpleClip isn’t running. Start it from Home.";
const SILENT: &str =
    "SimpleClip isn’t answering. Quit it from the tray icon, then start it from Home.";

fn talk(socket: &str, req: Request) -> Result<Response> {
    let ns = socket.to_ns_name::<GenericNamespaced>()?;
    let stream = Stream::connect(ns).context(NOT_RUNNING)?;
    let mut writer = &stream;
    let mut reader = BufReader::new(&stream);
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    ipc::write_message(&mut writer, &Envelope::new(id, req))?;
    let env: Envelope<Response> =
        ipc::read_message(&mut reader, IPC_VERSION)?.context(NOT_RUNNING)?;
    Ok(env.payload)
}

/// How long an answer may take. Making a file is as slow as the file is long.
fn limit_of(req: &Request) -> Option<Duration> {
    match req {
        Request::Compress { .. }
        | Request::Trim { .. }
        | Request::Thumbnail { .. }
        | Request::Frame { .. } => None,
        Request::Save { .. } | Request::Screenshot => Some(SAVING),
        _ => Some(QUICK),
    }
}

/// Pipes have no timeouts of their own, so the wait happens on another thread.
fn start(socket: String, req: Request) -> Receiver<Result<Response>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send(talk(&socket, req));
    });
    rx
}

fn wait(rx: &Receiver<Result<Response>>, limit: Duration) -> Result<Response> {
    match rx.recv_timeout(limit) {
        Ok(got) => got,
        Err(_) => Err(anyhow::anyhow!(SILENT)),
    }
}

pub fn request(req: Request) -> Result<Response> {
    match limit_of(&req) {
        None => talk(&ipc::socket_name(), req),
        Some(limit) => wait(&start(ipc::socket_name(), req), limit),
    }
}

/// Asks without holding up the window. The answer arrives on the channel.
pub fn ask(req: Request, ctx: &egui::Context) -> Receiver<Result<Response, String>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(request(req).map_err(|e| e.to_string()));
        ctx.request_repaint();
    });
    rx
}

pub fn spawn_daemon() -> bool {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|p| {
            p.parent()
                .map(|d| d.join(format!("scd{}", std::env::consts::EXE_SUFFIX)))
        })
        .filter(|p| p.exists());
    let mut cmd = std::process::Command::new(sibling.unwrap_or_else(|| "scd".into()));
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    cmd.spawn().is_ok()
}

pub fn ensure_running() {
    if request(Request::Ping).is_err() {
        spawn_daemon();
    }
}

#[derive(Clone)]
pub enum Link {
    Connected(sc_core::ipc::StatusReport),
    Disconnected,
}

impl Link {
    /// The buffer is shown in whole percents, so smaller changes are dropped.
    fn from(got: Result<Response>) -> Self {
        match got {
            Ok(Response::Status(mut s)) => {
                s.buffer_fill = (s.buffer_fill * 100.0).round() / 100.0;
                Link::Connected(s)
            }
            _ => Link::Disconnected,
        }
    }

    /// What the window would show, to tell whether it has to be drawn again.
    fn seen(&self) -> Option<String> {
        match self {
            Link::Connected(s) => serde_json::to_string(s).ok(),
            Link::Disconnected => None,
        }
    }
}

pub fn spawn_status_poller(ctx: egui::Context, tx: crossbeam_channel::Sender<Link>) {
    std::thread::spawn(move || {
        let mut shown = None;
        let mut tell = |got| {
            let link = Link::from(got);
            let seen = Some(link.seen());
            if seen == shown {
                return true;
            }
            shown = seen;
            let open = tx.send(link).is_ok();
            // A minimised window reads it when it is opened again.
            if ctx.input(|i| i.viewport().minimized) != Some(true) {
                ctx.request_repaint();
            }
            open
        };
        loop {
            let rx = start(ipc::socket_name(), Request::Status);
            let got = match rx.recv_timeout(QUICK) {
                Ok(got) => got,
                Err(RecvTimeoutError::Timeout) => {
                    if !tell(Err(anyhow::anyhow!(SILENT))) {
                        break;
                    }
                    // The same question is waited for, not asked again and again.
                    match rx.recv() {
                        Ok(got) => got,
                        Err(_) => continue,
                    }
                }
                Err(RecvTimeoutError::Disconnected) => continue,
            };
            if !tell(got) {
                break;
            }
            std::thread::sleep(POLL_EVERY);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use interprocess::local_socket::{traits::ListenerExt, ListenerOptions};
    use std::time::Instant;

    fn socket(name: &str) -> String {
        format!("sc-gui-test-{name}-{}.sock", std::process::id())
    }

    #[test]
    fn a_service_that_never_answers_is_given_up_on() {
        let name = socket("silent");
        let ns = name.clone().to_ns_name::<GenericNamespaced>().unwrap();
        let listener = ListenerOptions::new().name(ns).create_sync().unwrap();
        std::thread::spawn(move || {
            let held: Vec<_> = listener.incoming().take(1).collect();
            std::thread::sleep(Duration::from_secs(5));
            drop(held);
        });
        let since = Instant::now();
        let got = wait(&start(name, Request::Status), Duration::from_millis(200));
        assert!(since.elapsed() < Duration::from_secs(2));
        assert_eq!(got.unwrap_err().to_string(), SILENT);
    }

    #[test]
    fn a_service_that_is_not_there_is_said_in_plain_words() {
        let got = wait(&start(socket("nobody"), Request::Ping), QUICK);
        assert_eq!(got.unwrap_err().to_string(), NOT_RUNNING);
    }
}
