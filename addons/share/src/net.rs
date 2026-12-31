//! Finding this PC's addresses and, only when the user asks, opening a port
//! on the home router with UPnP. No outside service is contacted.

use igd_next::{
    search_gateway, AddPortError, Gateway, PortMappingProtocol, RemovePortError, RequestError,
    SearchOptions,
};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Duration;

/// How long the router keeps the port if we never get to close it.
pub const LEASE_SECS: u32 = 2 * 3600;
const LABEL: &str = "SimpleClip sharing";
/// How many of the router's rules to look through for ours.
const MAX_RULES: u32 = 64;

/// Shared address space used by carriers and by Tailscale.
pub fn is_carrier_nat(ip: Ipv4Addr) -> bool {
    ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])
}

pub fn is_home_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            v.is_private() || v.is_loopback() || v.is_link_local() || is_carrier_nat(v)
        }
        IpAddr::V6(v) => v.is_loopback() || (v.segments()[0] & 0xfe00) == 0xfc00,
    }
}

/// Addresses a friend could try, with the name of the network adapter.
/// Virtual machine adapters go last.
pub fn local_addresses() -> Vec<(String, Ipv4Addr)> {
    let mut out: Vec<(String, Ipv4Addr)> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local() => Some((i.name, ip)),
            _ => None,
        })
        .collect();
    out.sort_by_key(|(name, ip)| {
        let n = name.to_ascii_lowercase();
        let virtual_adapter = [
            "vethernet",
            "virtualbox",
            "vmware",
            "wsl",
            "hyper-v",
            "docker",
        ]
        .iter()
        .any(|v| n.contains(v));
        (virtual_adapter, !ip.is_private(), *ip)
    });
    out
}

/// "192.168.1.5", "192.168.1.5:5000" or "name:5000".
pub fn parse_address(text: &str, default_port: u16) -> Result<Vec<SocketAddr>, String> {
    let text = text.trim();
    if text.is_empty() || text.len() > 255 {
        return Err("type an address or paste an invite code".into());
    }
    let with_port = if text.parse::<Ipv4Addr>().is_ok() || !text.contains(':') {
        format!("{text}:{default_port}")
    } else {
        text.to_string()
    };
    let found: Vec<SocketAddr> = with_port
        .to_socket_addrs()
        .map_err(|_| "that is not an invite code or an address".to_string())?
        .take(4)
        .collect();
    if found.is_empty() {
        Err("that address leads nowhere".into())
    } else {
        Ok(found)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouterPort {
    pub external: Ipv4Addr,
    /// The router refused a time limit, so only closing removes the port.
    pub permanent: bool,
}

impl RouterPort {
    /// A router whose outside address is private sits behind another router,
    /// so friends on the internet still cannot reach it.
    pub fn behind_another_router(&self) -> bool {
        is_home_address(IpAddr::V4(self.external))
    }
}

fn options() -> SearchOptions {
    SearchOptions {
        timeout: Some(Duration::from_secs(4)),
        ..Default::default()
    }
}

pub fn open_router(port: u16) -> Result<RouterPort, String> {
    let gateway = search_gateway(options()).map_err(|_| {
        "no router with UPnP answered. It may be switched off in the router".to_string()
    })?;
    let probe = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    probe.connect(gateway.addr).map_err(|e| e.to_string())?;
    let me = SocketAddr::new(probe.local_addr().map_err(|e| e.to_string())?.ip(), port);
    let external = match gateway.get_external_ip() {
        Ok(IpAddr::V4(ip)) => ip,
        _ => return Err("the router did not say what your outside address is".into()),
    };
    let permanent = add_rule(&gateway, port, me)?;
    Ok(RouterPort {
        external,
        permanent,
    })
}

/// True when the router only takes rules without an end. That is tried only
/// if it turned the time limit down, not after a line that went dead.
fn add_rule(gateway: &Gateway, port: u16, me: SocketAddr) -> Result<bool, String> {
    let add = |lease| gateway.add_port(PortMappingProtocol::TCP, port, me, lease, LABEL);
    let refused = |e| format!("the router refused to open the port: {e}");
    match add(LEASE_SECS) {
        Ok(()) => Ok(false),
        Err(AddPortError::PortInUse) => Err(format!(
            "another device on your network already uses port {port} there. Pick another port in Setup"
        )),
        Err(
            AddPortError::OnlyPermanentLeasesSupported
            | AddPortError::RequestError(RequestError::ErrorCode(..)),
        ) => add(0).map(|()| true).map_err(refused),
        Err(e) => Err(refused(e)),
    }
}

/// Asks the router for the outside address without opening anything.
pub fn check_router() -> Result<Ipv4Addr, String> {
    let gateway = search_gateway(options()).map_err(|_| {
        "no router with UPnP answered. It may be switched off in the router".to_string()
    })?;
    match gateway.get_external_ip() {
        Ok(IpAddr::V4(ip)) => Ok(ip),
        _ => Err("the router did not say what your outside address is".into()),
    }
}

pub fn close_router(port: u16) -> Result<(), String> {
    let gateway = search_gateway(options()).map_err(|e| e.to_string())?;
    remove_rule(&gateway, port)
}

/// Leaves the rule alone if it leads to another computer, which may have taken
/// the port since. Not every router can list its rules.
fn remove_rule(gateway: &Gateway, port: u16) -> Result<(), String> {
    let rule = (0..MAX_RULES)
        .map_while(|i| gateway.get_generic_port_mapping_entry(i).ok())
        .find(|r| r.external_port == port && r.protocol == PortMappingProtocol::TCP);
    let other = rule
        .and_then(|r| r.internal_client.parse::<Ipv4Addr>().ok())
        .is_some_and(|to| !local_addresses().iter().any(|(_, ip)| *ip == to));
    if other {
        return Ok(());
    }
    match gateway.remove_port(PortMappingProtocol::TCP, port) {
        Ok(()) | Err(RemovePortError::NoSuchPortMapping) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Whether Windows counts a network we are on as Public, such as in a cafe.
/// False when it can't tell. It talks to a Windows service, so keep it off the
/// window's thread.
pub fn on_public_network() -> bool {
    use windows::Win32::Networking::NetworkListManager::{
        INetworkListManager, NetworkListManager, NLM_ENUM_NETWORK_CONNECTED,
        NLM_NETWORK_CATEGORY_PUBLIC,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return false;
        }
        let found = (|| -> windows::core::Result<bool> {
            let manager: INetworkListManager =
                CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
            let networks = manager.GetNetworks(NLM_ENUM_NETWORK_CONNECTED)?;
            loop {
                let mut one = [None];
                let mut got = 0;
                networks.Next(&mut one, Some(&mut got))?;
                match one[0].take() {
                    Some(network) if got == 1 => {
                        if network.GetCategory()? == NLM_NETWORK_CATEGORY_PUBLIC {
                            return Ok(true);
                        }
                    }
                    _ => return Ok(false),
                }
            }
        })();
        CoUninitialize();
        found.unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_windows_about_the_network_does_not_fail() {
        // The answer depends on where this runs; asking twice must agree.
        assert_eq!(on_public_network(), on_public_network());
    }

    /// A router on this PC that answers with `reply(action)`: the inside of a
    /// good answer, or an error code. Also says what it was asked.
    fn router(
        reply: impl Fn(&str) -> Result<String, u16> + Send + 'static,
    ) -> (Gateway, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gateway = Gateway {
            addr: listener.local_addr().unwrap(),
            root_url: "/".into(),
            control_url: "/control".into(),
            control_schema_url: "/schema".into(),
            control_schema: ["AddPortMapping", "DeletePortMapping"]
                .map(|a| (a.to_string(), Vec::new()))
                .into(),
        };
        let (asked, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for mut socket in listener.incoming().flatten() {
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let (mut action, mut length, mut line) = (String::new(), 0, String::new());
                while reader.read_line(&mut line).unwrap_or(0) > 2 {
                    let (name, value) = line.split_once(':').unwrap_or_default();
                    match name.to_ascii_lowercase().as_str() {
                        "soapaction" => {
                            action = value
                                .rsplit('#')
                                .next()
                                .unwrap()
                                .trim_matches(['"', '\r', '\n'])
                                .into();
                        }
                        "content-length" => length = value.trim().parse().unwrap(),
                        _ => {}
                    }
                    line.clear();
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                let body = match reply(&action) {
                    Ok(inside) => format!("<{action}Response>{inside}</{action}Response>"),
                    Err(code) => format!(
                        "<Fault><detail><UPnPError><errorCode>{code}</errorCode>\
                         <errorDescription>no</errorDescription></UPnPError></detail></Fault>"
                    ),
                };
                let _ = asked.send(action);
                let text = format!("<Envelope><Body>{body}</Body></Envelope>");
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
            }
        });
        (gateway, heard)
    }

    #[test]
    fn a_router_rule_is_only_made_permanent_when_the_time_limit_is_refused() {
        let me = "192.168.1.5:47813".parse().unwrap();
        let tries = |code: u16| {
            let (gateway, heard) = router(move |_| Err(code));
            let got = add_rule(&gateway, 47813, me);
            (got, heard.try_iter().count())
        };
        assert_eq!(tries(725).1, 2);
        let (got, asked) = tries(718);
        assert!(got.unwrap_err().contains("Pick another port"));
        assert_eq!(asked, 1);
    }

    #[test]
    fn a_rule_that_leads_to_another_computer_is_left_alone() {
        let removed = |to: Option<String>, delete: Result<String, u16>| {
            let (gateway, heard) = router(move |action| match (action, &to) {
                ("DeletePortMapping", _) => delete.clone(),
                (_, Some(to)) => Ok(format!(
                    "<NewRemoteHost/><NewExternalPort>47813</NewExternalPort>\
                     <NewProtocol>TCP</NewProtocol><NewInternalPort>47813</NewInternalPort>\
                     <NewInternalClient>{to}</NewInternalClient><NewEnabled>1</NewEnabled>\
                     <NewPortMappingDescription>x</NewPortMappingDescription>\
                     <NewLeaseDuration>9</NewLeaseDuration>"
                )),
                (_, None) => Err(713),
            });
            let got = remove_rule(&gateway, 47813);
            (got, heard.try_iter().any(|a| a == "DeletePortMapping"))
        };
        let fine = || Ok(String::new());
        assert_eq!(removed(Some("203.0.113.7".into()), fine()), (Ok(()), false));
        if let Some((_, mine)) = local_addresses().first() {
            assert_eq!(removed(Some(mine.to_string()), fine()), (Ok(()), true));
        }
        // Routers that can't list their rules, and rules that are gone.
        assert_eq!(removed(None, fine()), (Ok(()), true));
        assert_eq!(removed(None, Err(714)), (Ok(()), true));
        assert!(removed(None, Err(501)).0.is_err());
    }

    #[test]
    fn typed_addresses_get_the_default_port() {
        assert_eq!(
            parse_address(" 192.168.0.9 ", 47813).unwrap()[0].to_string(),
            "192.168.0.9:47813"
        );
        assert_eq!(
            parse_address("10.1.2.3:9", 47813).unwrap()[0].to_string(),
            "10.1.2.3:9"
        );
        assert!(parse_address("", 1).is_err());
        assert!(parse_address("10.0.0.1:notaport", 1).is_err());
    }

    #[test]
    fn home_and_internet_addresses_are_told_apart() {
        for home in [
            "192.168.1.5",
            "10.0.0.1",
            "172.16.4.4",
            "100.100.1.1",
            "127.0.0.1",
        ] {
            assert!(is_home_address(home.parse().unwrap()), "{home}");
        }
        for out in ["8.8.8.8", "100.200.1.1", "172.32.0.1"] {
            assert!(!is_home_address(out.parse().unwrap()), "{out}");
        }
    }
}
