use anyhow::{bail, Context, Result};
use interprocess::local_socket::{prelude::*, GenericNamespaced, Stream};
use sc_core::ipc::{self, Envelope, Request, Response, IPC_VERSION};
use std::io::{BufReader, Read};
use std::time::Duration;

/// A little longer than the service waits for a clip being saved.
const CLOSING: Duration = Duration::from_secs(30);

pub fn request(req: Request) -> Result<Response> {
    talk(&ipc::socket_name(), req, CLOSING)
}

/// Asked to quit, it comes back once the service is gone, or after `most`.
fn talk(socket: &str, req: Request, most: Duration) -> Result<Response> {
    let ns = socket.to_ns_name::<GenericNamespaced>()?;
    let Ok(stream) = Stream::connect(ns) else {
        bail!("SimpleClip isn't running. Open it and try again");
    };
    let quitting = matches!(req, Request::Shutdown);
    ipc::write_message(&mut &stream, &Envelope::new(1, req))?;
    let mut reader = BufReader::new(stream);
    let env: Envelope<Response> = ipc::read_message(&mut reader, IPC_VERSION)?
        .context("SimpleClip stopped before it answered")?;
    if quitting && matches!(env.payload, Response::Ok) && !closed_within(reader, most) {
        bail!("SimpleClip is taking too long to close");
    }
    Ok(env.payload)
}

/// The connection ends when the other side does. A pipe can't time out by itself.
fn closed_within(mut pipe: impl Read + Send + 'static, most: Duration) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = pipe.read(&mut [0]);
        let _ = tx.send(());
    });
    rx.recv_timeout(most).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use interprocess::local_socket::{traits::ListenerExt, ListenerOptions};
    use std::time::Instant;

    #[test]
    fn quitting_waits_until_the_service_is_gone_but_not_for_ever() {
        let name = format!("sc-quit-test-{}.sock", std::process::id());
        let ns = name.clone().to_ns_name::<GenericNamespaced>().unwrap();
        let listener = ListenerOptions::new().name(ns).create_sync().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(&stream);
                let asked: Envelope<Request> = ipc::read_message(&mut reader, IPC_VERSION)
                    .unwrap()
                    .unwrap();
                ipc::write_message(&mut &stream, &Envelope::new(asked.id, Response::Ok)).unwrap();
                std::thread::sleep(Duration::from_millis(600));
            }
        });
        let began = Instant::now();
        let quit = |most| talk(&name, Request::Shutdown, most);
        assert!(quit(Duration::from_millis(100)).is_err());
        assert!(matches!(
            quit(Duration::from_secs(10)).unwrap(),
            Response::Ok
        ));
        assert!(began.elapsed() >= Duration::from_millis(1000));
        assert!(talk(&name, Request::Pause, Duration::ZERO).is_ok());
    }
}
