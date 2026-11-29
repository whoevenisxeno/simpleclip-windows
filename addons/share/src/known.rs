//! Friends you have connected with before, so getting back to them is one
//! click. A friend is known by their key. Where to find them is remembered
//! too, but only as a place to try: a connection made from here is accepted
//! only from the computer holding that key, whoever else may be at the address.

use crate::invite::{Invite, DEFAULT_PORT};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr, SocketAddrV4};

const MOST: usize = 30;
const MOST_ADDRS: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    pub name: String,
    pub key: String,
    pub addrs: Vec<SocketAddrV4>,
    /// Their Cloudflare tunnel last time. A new one is made each time they
    /// start sharing, so it only helps while they haven't stopped.
    pub tunnel: Option<String>,
    /// When you were last connected, in Unix seconds.
    pub last: u64,
}

/// How a connection that worked was made.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reach {
    pub addrs: Vec<SocketAddrV4>,
    pub tunnel: Option<String>,
    /// We dialled these and got through. Otherwise they connected to us, and
    /// this is only a guess at where they could be found.
    pub dialled: bool,
}

impl Reach {
    pub fn invite(invite: &Invite) -> Self {
        Self {
            addrs: invite.addrs.clone(),
            tunnel: invite.tunnel.clone(),
            dialled: true,
        }
    }

    pub fn typed(addrs: &[SocketAddr]) -> Self {
        Self {
            addrs: addrs
                .iter()
                .filter_map(|a| match a {
                    SocketAddr::V4(a) => Some(*a),
                    SocketAddr::V6(_) => None,
                })
                .collect(),
            tunnel: None,
            dialled: true,
        }
    }

    /// For someone who connected to us: the address they came from, on the
    /// usual port. Someone who came through our tunnel looks like this PC,
    /// which says nothing about where they are.
    pub fn came_from(address: &str) -> Self {
        let addrs = match address.parse() {
            Ok(IpAddr::V4(ip)) if !ip.is_loopback() && !ip.is_unspecified() => {
                vec![SocketAddrV4::new(ip, DEFAULT_PORT)]
            }
            _ => Vec::new(),
        };
        Self {
            addrs,
            tunnel: None,
            dialled: false,
        }
    }
}

impl Known {
    pub fn can_be_tried(&self) -> bool {
        !self.addrs.is_empty() || self.tunnel.is_some()
    }
}

/// Notes a connection. The list stays newest first.
pub fn remember(list: &mut Vec<Known>, key: &str, name: &str, reach: Reach, now: u64) {
    let mut friend = match list.iter().position(|f| f.key == key) {
        Some(at) => list.remove(at),
        None => Known {
            key: key.to_string(),
            ..Default::default()
        },
    };
    friend.name = name.to_string();
    friend.last = now;
    if reach.dialled {
        friend.addrs = reach.addrs;
        friend.tunnel = reach.tunnel;
    } else if friend.addrs.is_empty() {
        // A guess never replaces an address that worked.
        friend.addrs = reach.addrs;
    }
    friend.addrs.truncate(MOST_ADDRS);
    list.insert(0, friend);
    list.truncate(MOST);
}

/// A code from the vault's list was written by another member, so it may point
/// anywhere. Addresses that can't be a friend's PC are dropped: this PC, and
/// ones that mean "everyone" or only "this cable". None if nothing is left.
pub fn from_vault(mut invite: Invite) -> Option<Invite> {
    invite.addrs.retain(|a| {
        let ip = a.ip();
        !(ip.is_loopback()
            || ip.is_unspecified()
            || ip.is_broadcast()
            || ip.is_multicast()
            || ip.is_link_local()
            || ip.octets()[0] == 0
            || a.port() < 1024)
    });
    (!invite.addrs.is_empty() || invite.tunnel.is_some()).then_some(invite)
}

/// "just now", "3 h ago", "2 days ago".
pub fn ago(then: u64, now: u64) -> String {
    let s = now.saturating_sub(then);
    match s {
        0..=89 => "just now".into(),
        90..=5399 => format!("{} min ago", (s + 30) / 60),
        5400..=129_599 => format!("{} h ago", (s + 1800) / 3600),
        _ => format!("{} days ago", (s + 43_200) / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> SocketAddrV4 {
        text.parse().unwrap()
    }

    #[test]
    fn the_newest_comes_first_and_nobody_is_listed_twice() {
        let mut list = Vec::new();
        remember(&mut list, "a", "Marco", Reach::default(), 1);
        remember(&mut list, "b", "Vin", Reach::default(), 2);
        remember(&mut list, "a", "Marco R", Reach::default(), 3);
        let names: Vec<&str> = list.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Marco R", "Vin"]);
        for i in 0..50 {
            remember(&mut list, &format!("k{i}"), "x", Reach::default(), 4);
        }
        assert_eq!(list.len(), MOST);
    }

    #[test]
    fn an_address_that_worked_is_not_replaced_by_a_guess() {
        let mut list = Vec::new();
        let worked = Reach {
            addrs: vec![at("203.0.113.7:5000")],
            tunnel: None,
            dialled: true,
        };
        remember(&mut list, "a", "Marco", worked, 1);
        remember(&mut list, "a", "Marco", Reach::came_from("198.51.100.2"), 2);
        assert_eq!(list[0].addrs, [at("203.0.113.7:5000")]);
        // Dialling again, by tunnel this time, replaces what was there.
        let tunnel = Reach {
            addrs: Vec::new(),
            tunnel: Some("some-words.trycloudflare.com".into()),
            dialled: true,
        };
        remember(&mut list, "a", "Marco", tunnel, 3);
        assert!(list[0].addrs.is_empty() && list[0].tunnel.is_some());
    }

    #[test]
    fn where_someone_came_from_is_guessed_only_when_it_means_something() {
        assert_eq!(
            Reach::came_from("192.168.1.50").addrs,
            [at("192.168.1.50:47813")]
        );
        for nothing in ["127.0.0.1", "0.0.0.0", "::1", "through a tunnel", ""] {
            assert!(Reach::came_from(nothing).addrs.is_empty(), "{nothing}");
        }
        let mut list = Vec::new();
        remember(&mut list, "a", "x", Reach::came_from("127.0.0.1"), 1);
        assert!(!list[0].can_be_tried());
    }

    #[test]
    fn a_code_from_the_vault_cannot_point_just_anywhere() {
        let invite = |addrs: &[&str], tunnel: Option<&str>| Invite {
            key: [1; 32],
            addrs: addrs.iter().map(|a| at(a)).collect(),
            tunnel: tunnel.map(str::to_string),
        };
        let mixed = invite(
            &[
                "127.0.0.1:47813",
                "0.0.0.0:47813",
                "255.255.255.255:47813",
                "224.0.0.1:47813",
                "169.254.1.1:47813",
                "192.168.1.9:22",
                "192.168.1.9:47813",
                "203.0.113.5:5000",
            ],
            None,
        );
        assert_eq!(
            from_vault(mixed).unwrap().addrs,
            [at("192.168.1.9:47813"), at("203.0.113.5:5000")]
        );
        assert_eq!(from_vault(invite(&["127.0.0.1:47813"], None)), None);
        let tunnel = from_vault(invite(&[], Some("a-b.trycloudflare.com"))).unwrap();
        assert!(tunnel.tunnel.is_some());
    }

    #[test]
    fn times_since_read_naturally() {
        assert_eq!(ago(100, 130), "just now");
        assert_eq!(ago(0, 600), "10 min ago");
        assert_eq!(ago(0, 3 * 3600), "3 h ago");
        assert_eq!(ago(0, 3 * 86_400), "3 days ago");
        assert_eq!(ago(500, 100), "just now");
    }
}
