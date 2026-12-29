//! Which of this PC's addresses a phone on the same network can reach.
use std::net::{IpAddr, Ipv4Addr};

use serde::Serialize;
use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Adapter {
    pub ip: Ipv4Addr,
    pub name: String,
    /// wifi, ethernet, vpn, virtual or other
    pub kind: &'static str,
    pub gateway: bool,
}

/// Loopback, RFC 1918, link-local and carrier-grade NAT addresses (some hotspots hand those out).
pub fn is_local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local() || (v.octets()[0] == 100 && v.octets()[1] & 0xc0 == 64),
        IpAddr::V6(v) => v.is_loopback() || v.is_unicast_link_local() || v.is_unique_local(),
    }
}

fn kind(if_type: u32, text: &str) -> &'static str {
    let t = text.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&["wireguard", "openvpn", "tap-", "tailscale", "zerotier", "hamachi", "nordlynx", "vpn", "wintun", "fortinet", "anyconnect", "warp"]) {
        return "vpn";
    }
    if has(&["vmware", "virtualbox", "hyper-v", "vethernet", "docker", "wsl", "npcap", "bluetooth"]) {
        return "virtual";
    }
    match if_type {
        IF_TYPE_IEEE80211 => "wifi",
        IF_TYPE_ETHERNET_CSMACD => "ethernet",
        IF_TYPE_PPP | IF_TYPE_TUNNEL | IF_TYPE_PROP_VIRTUAL => "vpn",
        _ => "other",
    }
}

fn score(a: &Adapter) -> i32 {
    let by_kind = match a.kind {
        "ethernet" | "wifi" => 4,
        "other" => 2,
        _ => 0,
    };
    // A default gateway means a real network; VPN and VM adapters stay behind real ones even with one.
    by_kind * 4 + a.gateway as i32 * 2 + a.ip.is_private() as i32
}

/// For tests: `REPLAY_LOCAL_ONLY` in the environment keeps everything on 127.0.0.1.
pub fn local_only() -> bool {
    std::env::var_os("REPLAY_LOCAL_ONLY").is_some()
}

/// Usable IPv4 addresses, the most likely one first.
pub fn adapters() -> Vec<Adapter> {
    if local_only() {
        return vec![Adapter { ip: Ipv4Addr::LOCALHOST, name: "This PC only".into(), kind: "other", gateway: false }];
    }
    let mut out = Vec::new();
    let mut size = 16 * 1024u32;
    for _ in 0..4 {
        // u64 storage: the structures need 8-byte alignment.
        let mut buf = vec![0u64; size as usize / 8 + 1];
        let head = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let rc = unsafe { GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(head), &mut size) };
        if rc == ERROR_BUFFER_OVERFLOW.0 {
            continue;
        }
        if rc != 0 {
            break;
        }
        // SAFETY: on success the list and everything it points to lives inside `buf`.
        unsafe {
            let mut p = head as *const IP_ADAPTER_ADDRESSES_LH;
            while let Some(a) = p.as_ref() {
                p = a.Next;
                if a.OperStatus != IfOperStatusUp || a.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
                    continue;
                }
                let name = a.FriendlyName.to_string().unwrap_or_default();
                let text = format!("{name} {}", a.Description.to_string().unwrap_or_default());
                let mut u = a.FirstUnicastAddress;
                while let Some(addr) = u.as_ref() {
                    u = addr.Next;
                    let sin = &*addr.Address.lpSockaddr.cast::<SOCKADDR_IN>();
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                    if ip.is_link_local() || ip.is_loopback() {
                        continue; // 169.254: no DHCP answer, no phone there
                    }
                    out.push(Adapter { ip, name: name.clone(), kind: kind(a.IfType, &text), gateway: !a.FirstGatewayAddress.is_null() });
                }
            }
        }
        break;
    }
    out.sort_by_key(|a| -score(a));
    out
}

/// The chosen address while it exists, else the best one.
pub fn pick(list: &[Adapter], preferred: &str) -> Option<Ipv4Addr> {
    list.iter().find(|a| a.ip.to_string() == preferred).or(list.first()).map(|a| a.ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(ip: &str, k: &'static str, gateway: bool) -> Adapter {
        Adapter { ip: ip.parse().unwrap(), name: k.into(), kind: k, gateway }
    }

    #[test]
    fn a_vpn_never_beats_the_real_network() {
        let mut l = [a("10.8.0.2", "vpn", true), a("172.20.0.1", "virtual", false), a("192.168.1.5", "wifi", true)];
        l.sort_by_key(|x| -score(x));
        assert_eq!(l[0].kind, "wifi");
        assert_eq!(pick(&l, ""), Some("192.168.1.5".parse().unwrap()));
        assert_eq!(pick(&l, "10.8.0.2"), Some("10.8.0.2".parse().unwrap()));
        assert_eq!(pick(&l, "1.2.3.4"), Some("192.168.1.5".parse().unwrap()), "gone: fall back");
        assert_eq!(kind(IF_TYPE_ETHERNET_CSMACD, "Ethernet 3 TAP-Windows Adapter V9"), "vpn");
    }

    #[test]
    fn only_local_peers_count_as_local() {
        for ip in ["192.168.0.9", "10.1.1.1", "172.20.10.2", "127.0.0.1", "::ffff:192.168.0.9", "100.64.0.1", "fe80::1"] {
            assert!(is_local(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "172.32.0.1", "100.128.0.1", "2001:4860::1", "::ffff:8.8.8.8"] {
            assert!(!is_local(ip.parse().unwrap()), "{ip}");
        }
    }
}
