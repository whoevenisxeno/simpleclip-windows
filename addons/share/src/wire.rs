//! The encrypted channel between two friends: Noise XX over TCP. Both sides
//! prove who they are with a long-term key, and each connection gets fresh
//! keys. Every message on the wire is a 2-byte length and one Noise message.

use crate::safe::hex;
use crate::vault::Meta;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use snow::{Builder, HandshakeState, StatelessTransportState};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"SimpleClip-Share/3";
const MAX_WIRE: usize = 65535;
pub const CHUNK: usize = 60_000;
pub const HANDSHAKE_TIME: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub name: String,
    pub size: u64,
    /// Bookmarks, description, game and date.
    #[serde(default)]
    pub meta: Meta,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "kebab-case")]
pub enum Msg {
    Hello {
        name: String,
    },
    Welcome {
        name: String,
    },
    Denied {
        reason: String,
    },
    List {
        first: bool,
        items: Vec<Item>,
    },
    Get {
        id: u64,
        xfer: u64,
    },
    Offer {
        xfer: u64,
        name: String,
        size: u64,
        #[serde(default)]
        meta: Meta,
    },
    Accept {
        xfer: u64,
    },
    Decline {
        xfer: u64,
        reason: String,
    },
    Start {
        xfer: u64,
        size: u64,
    },
    End {
        xfer: u64,
        sha256: String,
    },
    Cancel {
        xfer: u64,
    },
    /// Asks for the preview picture of a shared or offered clip.
    GetPreview {
        id: u64,
    },
    /// One piece of a preview picture, as base64.
    Preview {
        id: u64,
        part: u8,
        parts: u8,
        data: String,
    },
    Ping,
}

#[derive(Debug)]
pub enum Frame {
    Msg(Msg),
    Chunk(u64, Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct Keys {
    pub private: Vec<u8>,
    pub public: [u8; 32],
}

pub fn generate_keys() -> Keys {
    let pair = Builder::new(PATTERN.parse().expect("fixed pattern"))
        .generate_keypair()
        .expect("key generation failed");
    Keys {
        private: pair.private,
        public: pair.public.try_into().expect("25519 keys are 32 bytes"),
    }
}

/// A short name for a public key, for friends to recognise each other by.
pub fn fingerprint(key: &[u8; 32]) -> String {
    group(&hex(&Sha256::digest(key)[..6]).to_uppercase())
}

fn group(s: &str) -> String {
    s.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

pub struct Reader {
    stream: TcpStream,
    state: Arc<StatelessTransportState>,
    nonce: u64,
}

pub struct Writer {
    stream: TcpStream,
    state: Arc<StatelessTransportState>,
    nonce: u64,
}

pub struct Link {
    pub reader: Reader,
    pub writer: Writer,
    pub remote: [u8; 32],
    /// The same on both ends only when nobody sits in the middle.
    pub safety: String,
}

fn bad(what: impl std::fmt::Display) -> String {
    what.to_string()
}

fn read_exact_by(stream: &mut TcpStream, buf: &mut [u8], deadline: Instant) -> Result<(), String> {
    let mut done = 0;
    while done < buf.len() {
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or("timed out")?;
        stream.set_read_timeout(Some(left)).map_err(bad)?;
        match stream.read(&mut buf[done..]) {
            Ok(0) => return Err("the connection closed".into()),
            Ok(n) => done += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(bad(e)),
        }
    }
    Ok(())
}

fn read_wire(stream: &mut TcpStream, deadline: Instant) -> Result<Vec<u8>, String> {
    let mut len = [0u8; 2];
    read_exact_by(stream, &mut len, deadline)?;
    let mut body = vec![0u8; u16::from_be_bytes(len) as usize];
    read_exact_by(stream, &mut body, deadline)?;
    Ok(body)
}

fn write_wire(stream: &mut TcpStream, body: &[u8]) -> Result<(), String> {
    let mut out = Vec::with_capacity(body.len() + 2);
    out.extend_from_slice(&(body.len() as u16).to_be_bytes());
    out.extend_from_slice(body);
    stream.write_all(&out).map_err(bad)
}

fn builder(keys: &Keys) -> Builder<'_> {
    Builder::new(PATTERN.parse().expect("fixed pattern"))
        .prologue(PROLOGUE)
        .local_private_key(&keys.private)
}

fn send_step(hs: &mut HandshakeState, stream: &mut TcpStream) -> Result<(), String> {
    let mut buf = [0u8; 1024];
    let n = hs.write_message(&[], &mut buf).map_err(bad)?;
    write_wire(stream, &buf[..n])
}

fn recv_step(hs: &mut HandshakeState, stream: &mut TcpStream, by: Instant) -> Result<(), String> {
    let msg = read_wire(stream, by)?;
    if msg.len() > 1024 {
        return Err("not a SimpleClip connection".into());
    }
    let mut buf = [0u8; 1024];
    hs.read_message(&msg, &mut buf)
        .map_err(|_| "not a SimpleClip connection".to_string())?;
    Ok(())
}

fn random32() -> Result<[u8; 32], String> {
    let mut out = [0u8; 32];
    getrandom::getrandom(&mut out).map_err(bad)?;
    Ok(out)
}

pub fn commitment(nonce: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"SimpleClip safety code commitment");
    h.update(nonce);
    h.finalize().into()
}

fn exactly32(bytes: Vec<u8>) -> Result<[u8; 32], String> {
    bytes
        .try_into()
        .map_err(|_| "not a SimpleClip connection".to_string())
}

/// The safety code mixes a random value from each side. The dialling side is
/// locked into its value before it sees the other one, and reveals it only
/// afterwards. So someone in the middle cannot try values until the codes on
/// the two screens match: they get one blind guess.
fn safety_code(
    reader: &mut Reader,
    writer: &mut Writer,
    transcript: &[u8],
    dialling: bool,
    by: Instant,
) -> Result<String, String> {
    let mine = random32()?;
    let (first, second) = if dialling {
        writer.seal(&commitment(&mine))?;
        let theirs = exactly32(reader.open(by)?)?;
        writer.seal(&mine)?;
        (mine, theirs)
    } else {
        let promised = exactly32(reader.open(by)?)?;
        writer.seal(&mine)?;
        let theirs = exactly32(reader.open(by)?)?;
        if commitment(&theirs) != promised {
            return Err(
                "the other side changed its safety value: someone may be in between".into(),
            );
        }
        (theirs, mine)
    };
    let mut h = Sha256::new();
    h.update(transcript);
    h.update(first);
    h.update(second);
    Ok(group(&hex(&h.finalize()[..6]).to_uppercase()))
}

fn finish(
    hs: HandshakeState,
    stream: TcpStream,
    dialling: bool,
    by: Instant,
) -> Result<Link, String> {
    let remote: [u8; 32] = hs
        .get_remote_static()
        .and_then(|k| k.try_into().ok())
        .ok_or("the other side sent no key")?;
    let transcript = hs.get_handshake_hash().to_vec();
    let state = Arc::new(hs.into_stateless_transport_mode().map_err(bad)?);
    let clone = stream.try_clone().map_err(bad)?;
    let mut reader = Reader {
        stream: clone,
        state: state.clone(),
        nonce: 0,
    };
    let mut writer = Writer {
        stream,
        state,
        nonce: 0,
    };
    let safety = safety_code(&mut reader, &mut writer, &transcript, dialling, by)?;
    Ok(Link {
        reader,
        writer,
        remote,
        safety,
    })
}

fn tune(stream: &TcpStream) -> Result<(), String> {
    stream.set_nodelay(true).map_err(bad)?;
    stream
        .set_write_timeout(Some(Duration::from_secs(60)))
        .map_err(bad)
}

/// The side that dials. With `pin`, any other key ends the connection before
/// we reveal our own.
pub fn initiate(mut stream: TcpStream, keys: &Keys, pin: Option<[u8; 32]>) -> Result<Link, String> {
    tune(&stream)?;
    let by = Instant::now() + HANDSHAKE_TIME;
    let mut hs = builder(keys).build_initiator().map_err(bad)?;
    send_step(&mut hs, &mut stream)?;
    recv_step(&mut hs, &mut stream, by)?;
    if let Some(want) = pin {
        if hs.get_remote_static() != Some(&want[..]) {
            return Err("this is not the computer that made the invite code".into());
        }
    }
    send_step(&mut hs, &mut stream)?;
    finish(hs, stream, true, by)
}

pub fn respond(mut stream: TcpStream, keys: &Keys) -> Result<Link, String> {
    tune(&stream)?;
    let by = Instant::now() + HANDSHAKE_TIME;
    let mut hs = builder(keys).build_responder().map_err(bad)?;
    recv_step(&mut hs, &mut stream, by)?;
    send_step(&mut hs, &mut stream)?;
    recv_step(&mut hs, &mut stream, by)?;
    finish(hs, stream, false, by)
}

impl Writer {
    /// A second handle on the socket, used to hang up from another thread.
    pub fn socket(&self) -> Option<TcpStream> {
        self.stream.try_clone().ok()
    }

    fn seal(&mut self, plain: &[u8]) -> Result<(), String> {
        let mut out = vec![0u8; plain.len() + 16];
        if out.len() > MAX_WIRE {
            return Err("message too large".into());
        }
        let n = self
            .state
            .write_message(self.nonce, plain, &mut out)
            .map_err(bad)?;
        self.nonce += 1;
        write_wire(&mut self.stream, &out[..n])
    }

    pub fn send(&mut self, msg: &Msg) -> Result<(), String> {
        let mut plain = vec![0u8];
        serde_json::to_writer(&mut plain, msg).map_err(bad)?;
        self.seal(&plain)
    }

    pub fn chunk(&mut self, xfer: u64, data: &[u8]) -> Result<(), String> {
        let mut plain = Vec::with_capacity(data.len() + 9);
        plain.push(1);
        plain.extend_from_slice(&xfer.to_be_bytes());
        plain.extend_from_slice(data);
        self.seal(&plain)
    }
}

impl Reader {
    fn open(&mut self, by: Instant) -> Result<Vec<u8>, String> {
        let body = read_wire(&mut self.stream, by)?;
        let mut plain = vec![0u8; body.len()];
        let n = self
            .state
            .read_message(self.nonce, &body, &mut plain)
            .map_err(|_| "a damaged message arrived".to_string())?;
        self.nonce += 1;
        plain.truncate(n);
        Ok(plain)
    }

    /// Waits at most `wait` for one whole message.
    pub fn recv(&mut self, wait: Duration) -> Result<Frame, String> {
        let mut plain = self.open(Instant::now() + wait)?;
        match plain.first() {
            Some(0) => serde_json::from_slice(&plain[1..])
                .map(Frame::Msg)
                .map_err(|_| "an unknown message arrived".into()),
            Some(1) if plain.len() > 9 => {
                let xfer = u64::from_be_bytes(plain[1..9].try_into().map_err(bad)?);
                Ok(Frame::Chunk(xfer, plain.split_off(9)))
            }
            _ => Err("an unknown message arrived".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn pair() -> (Result<Link, String>, Result<Link, String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        let host =
            std::thread::spawn(move || respond(listener.accept().unwrap().0, &generate_keys()));
        let guest = initiate(TcpStream::connect(at).unwrap(), &generate_keys(), None);
        (guest, host.join().unwrap())
    }

    #[test]
    fn both_ends_get_the_same_code_and_every_connection_a_new_one() {
        let (a, b) = pair();
        let (c, _d) = pair();
        let first = a.unwrap().safety;
        assert_eq!(first, b.unwrap().safety);
        assert_ne!(first, c.unwrap().safety);
    }

    #[test]
    fn a_value_other_than_the_promised_one_ends_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        let host =
            std::thread::spawn(move || respond(listener.accept().unwrap().0, &generate_keys()));
        // A dialler that waits to see the host's value and then picks its own.
        let mut stream = TcpStream::connect(at).unwrap();
        let by = Instant::now() + HANDSHAKE_TIME;
        let keys = generate_keys();
        let mut hs = builder(&keys).build_initiator().unwrap();
        send_step(&mut hs, &mut stream).unwrap();
        recv_step(&mut hs, &mut stream, by).unwrap();
        send_step(&mut hs, &mut stream).unwrap();
        let state = Arc::new(hs.into_stateless_transport_mode().unwrap());
        let mut reader = Reader {
            stream: stream.try_clone().unwrap(),
            state: state.clone(),
            nonce: 0,
        };
        let mut writer = Writer {
            stream,
            state,
            nonce: 0,
        };
        writer.seal(&commitment(&[1; 32])).unwrap();
        reader.open(by).unwrap();
        writer.seal(&[2; 32]).unwrap();
        let why = host.join().unwrap().err().expect("the host accepted it");
        assert!(why.contains("someone may be in between"), "{why}");
    }
}
