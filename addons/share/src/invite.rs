//! Invite codes: everything a friend needs to reach you, in one string.
//! The code carries your public key, so the connection cannot be silently
//! redirected to someone else. It holds no password: you still approve
//! every new person yourself.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use sha2::{Digest, Sha256};
use std::net::{Ipv4Addr, SocketAddrV4};

pub const PREFIX: &str = "SC1-";
pub const DEFAULT_PORT: u16 = 47813;
const MAX_ADDRS: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct Invite {
    pub key: [u8; 32],
    pub addrs: Vec<SocketAddrV4>,
}

fn check(body: &[u8]) -> [u8; 3] {
    let h = Sha256::digest(body);
    [h[0], h[1], h[2]]
}

pub fn encode(invite: &Invite) -> String {
    let addrs = &invite.addrs[..invite.addrs.len().min(MAX_ADDRS)];
    let mut body = vec![1u8];
    body.extend_from_slice(&invite.key);
    body.push(addrs.len() as u8);
    for a in addrs {
        body.extend_from_slice(&a.ip().octets());
        body.extend_from_slice(&a.port().to_be_bytes());
    }
    let sum = check(&body);
    body.extend_from_slice(&sum);
    format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(body))
}

pub fn decode(text: &str) -> Option<Invite> {
    let compact: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '`')
        .collect();
    let raw = URL_SAFE_NO_PAD.decode(compact.strip_prefix(PREFIX)?).ok()?;
    let (body, sum) = raw.split_at(raw.len().checked_sub(3)?);
    if sum != check(body) || body.len() < 34 || body[0] != 1 {
        return None;
    }
    let key: [u8; 32] = body[1..33].try_into().ok()?;
    let count = body[33] as usize;
    let rest = &body[34..];
    if count == 0 || count > MAX_ADDRS || rest.len() != count * 6 {
        return None;
    }
    let addrs = rest
        .chunks_exact(6)
        .map(|c| {
            SocketAddrV4::new(
                Ipv4Addr::new(c[0], c[1], c[2], c[3]),
                u16::from_be_bytes([c[4], c[5]]),
            )
        })
        .collect();
    Some(Invite { key, addrs })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_round_trips_and_a_damaged_one_is_refused() {
        let i = Invite {
            key: [7; 32],
            addrs: vec![
                "10.0.0.2:47813".parse().unwrap(),
                "203.0.113.9:5000".parse().unwrap(),
            ],
        };
        let code = encode(&i);
        assert_eq!(decode(&code), Some(i.clone()));
        assert_eq!(
            decode(&format!("  `{}\n{}`  ", &code[..20], &code[20..])),
            Some(i)
        );
        let mut broken = code.clone().into_bytes();
        broken[10] = if broken[10] == b'A' { b'B' } else { b'A' };
        assert_eq!(decode(std::str::from_utf8(&broken).unwrap()), None);
        assert_eq!(decode("SC1-"), None);
        assert_eq!(decode("hello"), None);
    }
}
