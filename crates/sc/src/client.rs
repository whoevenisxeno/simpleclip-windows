use anyhow::{bail, Context, Result};
use interprocess::local_socket::{prelude::*, GenericNamespaced, Stream};
use sc_core::ipc::{self, Envelope, Request, Response, IPC_VERSION};
use std::io::BufReader;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn request(req: Request) -> Result<Response> {
    let ns = ipc::socket_name().to_ns_name::<GenericNamespaced>()?;
    let Ok(stream) = Stream::connect(ns) else {
        bail!("SimpleClip isn't running. Open it and try again");
    };
    let mut writer = &stream;
    let mut reader = BufReader::new(&stream);

    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    ipc::write_message(&mut writer, &Envelope::new(id, req))?;
    let env: Envelope<Response> = ipc::read_message(&mut reader, IPC_VERSION)?
        .context("SimpleClip stopped before it answered")?;
    Ok(env.payload)
}
