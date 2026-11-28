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

/// How a friend gets to you.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Way {
    #[default]
    Local,
    Router,
    Tunnel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Invite {
    pub key: [u8; 32],
    pub addrs: Vec<SocketAddrV4>,
    /// A Cloudflare quick tunnel to the same computer.
    pub tunnel: Option<String>,
}

fn check(body: &[u8]) -> [u8; 3] {
    let h = Sha256::digest(body);
    [h[0], h[1], h[2]]
}

pub fn encode(invite: &Invite) -> String {
    let addrs = &invite.addrs[..invite.addrs.len().min(MAX_ADDRS)];
    let mut body = vec![if invite.tunnel.is_some() { 2u8 } else { 1u8 }];
    body.extend_from_slice(&invite.key);
    body.push(addrs.len() as u8);
    for a in addrs {
        body.extend_from_slice(&a.ip().octets());
        body.extend_from_slice(&a.port().to_be_bytes());
    }
    if let Some(host) = &invite.tunnel {
        body.push(host.len().min(255) as u8);
        body.extend_from_slice(&host.as_bytes()[..host.len().min(255)]);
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
    if sum != check(body) || body.len() < 34 || !matches!(body[0], 1 | 2) {
        return None;
    }
    let key: [u8; 32] = body[1..33].try_into().ok()?;
    let count = body[33] as usize;
    let rest = &body[34..];
    if count > MAX_ADDRS || rest.len() < count * 6 {
        return None;
    }
    let (fixed, tail) = rest.split_at(count * 6);
    let tunnel = match (body[0], tail) {
        (1, []) => None,
        (2, [len, host @ ..]) if host.len() == *len as usize => {
            let host = std::str::from_utf8(host).ok()?;
            if !crate::tunnel::valid_host(host) {
                return None;
            }
            Some(host.to_string())
        }
        _ => return None,
    };
    // There has to be some way in.
    if count == 0 && tunnel.is_none() {
        return None;
    }
    let addrs = fixed
        .as_chunks::<6>()
        .0
        .iter()
        .map(|c| {
            SocketAddrV4::new(
                Ipv4Addr::new(c[0], c[1], c[2], c[3]),
                u16::from_be_bytes([c[4], c[5]]),
            )
        })
        .collect();
    Some(Invite { key, addrs, tunnel })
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
            tunnel: None,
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
        let through = Invite {
            key: [9; 32],
            addrs: vec![],
            tunnel: Some("some-four-words.trycloudflare.com".into()),
        };
        assert_eq!(decode(&encode(&through)), Some(through.clone()));
        for host in ["evil.example.com", "a.trycloudflare.com.evil.com"] {
            let bad = Invite {
                tunnel: Some(host.into()),
                ..through.clone()
            };
            assert_eq!(decode(&encode(&bad)), None, "{host}");
        }
        assert_eq!(decode("SC1-"), None);
        assert_eq!(decode("hello"), None);
    }
}
