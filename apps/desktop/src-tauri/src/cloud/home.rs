// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether a server stands in the network at home, which Android 17 lets an
//! app reach only once the player allowed it. Android counts the private
//! and link-local ranges, the shared range of carrier networks and the
//! prefixes a phone reaches directly, which for IPv6 at home are unique
//! local or the global prefix a router hands out, see `OnLink`.

use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};

use crate::backup::server::typed_address;

/// The shared address range of RFC 6598, which mesh VPNs hand out too.
const SHARED_RANGE: Ipv4Addr = Ipv4Addr::new(100, 64, 0, 0);
const SHARED_RANGE_PREFIX_BITS: u32 = 10;
/// Names that mDNS answers in the network at home.
const MDNS_SUFFIX: &str = ".local";

/// A prefix the phone reaches directly, without a router between, on Wi-Fi
/// or Ethernet, as Android tells it. Android counts every address in it as
/// at home, whatever its range, as a NAS at a global IPv6 address beside
/// the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnLink {
    network: IpAddr,
    prefix_bits: u8,
}

impl OnLink {
    /// The prefix of the first `prefix_bits` bits of `address`, as Android
    /// writes it, if it names a network: none of no bits, which a route to
    /// everywhere without a router has on some links.
    pub fn new(address: &str, prefix_bits: u8) -> Option<Self> {
        // Android may name the link after an address of it.
        let network: IpAddr = address.split('%').next()?.parse().ok()?;
        let bits = match network {
            IpAddr::V4(_) => u32::BITS,
            IpAddr::V6(_) => u128::BITS,
        };
        (prefix_bits > 0 && u32::from(prefix_bits) <= bits).then_some(Self {
            network,
            prefix_bits,
        })
    }

    fn holds(&self, ip: IpAddr) -> bool {
        let bits = u32::from(self.prefix_bits);
        match (self.network, ip) {
            (IpAddr::V4(network), IpAddr::V4(ip)) => {
                let shift = u32::BITS - bits;
                u32::from(network) >> shift == u32::from(ip) >> shift
            }
            (IpAddr::V6(network), IpAddr::V6(ip)) => {
                let shift = u128::BITS - bits;
                u128::from(network) >> shift == u128::from(ip) >> shift
            }
            _ => false,
        }
    }
}

/// Whether the server at `address`, as the player typed it, stands in the
/// network at home, where the phone reaches the prefixes `on_link`
/// directly. A name is looked up, as a router may answer it with an
/// address at home.
pub fn at_home(address: &str, on_link: &[OnLink]) -> bool {
    let Ok(url) = reqwest::Url::parse(&typed_address(address)) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    if let Ok(ip) = host.trim_start_matches('[').trim_end_matches(']').parse() {
        return home_ip(ip, on_link);
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    if name.ends_with(MDNS_SUFFIX) {
        return true;
    }
    let port = url.port_or_known_default().unwrap_or_default();
    (name.as_str(), port)
        .to_socket_addrs()
        .is_ok_and(|mut found| found.any(|found| home_ip(found.ip(), on_link)))
}

fn home_ip(ip: IpAddr, on_link: &[OnLink]) -> bool {
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    };
    on_link.iter().any(|prefix| prefix.holds(ip))
        || match ip {
            IpAddr::V4(ip) => {
                let shared = u32::from(ip) >> (u32::BITS - SHARED_RANGE_PREFIX_BITS)
                    == u32::from(SHARED_RANGE) >> (u32::BITS - SHARED_RANGE_PREFIX_BITS);
                ip.is_private() || ip.is_link_local() || shared
            }
            IpAddr::V6(ip) => ip.is_unicast_link_local() || ip.is_unique_local(),
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_at_home_are_told_from_the_internet() {
        for address in [
            "https://10.0.0.5",
            "https://172.16.0.1:8443",
            "https://172.31.255.254",
            "https://192.168.1.20/vaultime",
            "https://169.254.10.1",
            "https://100.64.0.1",
            "https://100.127.255.254",
            "https://[fe80::1]",
            "https://[fd12:3456::1]:8443",
            "https://[::ffff:192.168.0.2]",
            "https://nas.local",
            "https://NAS.Local.",
            "nas.local:8443",
            "192.168.1.20",
        ] {
            assert!(at_home(address, &[]), "{address} is at home");
        }
        for address in [
            "https://172.15.255.255",
            "https://172.32.0.1",
            "https://100.63.255.255",
            "https://100.128.0.1",
            "https://8.8.8.8",
            "https://[2001:db8::1]",
            "https://[::ffff:8.8.8.8]",
            // The phone itself, which needs no permission.
            "http://127.0.0.1:8080",
            "http://localhost:8080",
            "not an address",
        ] {
            assert!(!at_home(address, &[]), "{address} is not at home");
        }
    }

    #[test]
    fn prefixes_on_link_are_home() {
        // As Android writes a router's global prefix and a public one.
        let on_link = [
            OnLink::new("2001:db8:1:0:0:0:0:0", 64).unwrap(),
            OnLink::new("203.0.113.0", 24).unwrap(),
        ];
        for address in [
            "https://[2001:db8:1::20]:8443",
            "https://[2001:db8:1:0:ffff::1]",
            "https://203.0.113.7",
            "https://[::ffff:203.0.113.7]",
        ] {
            assert!(at_home(address, &on_link), "{address} is at home");
            assert!(!at_home(address, &[]), "{address} is not without it");
        }
        for address in ["https://[2001:db8:2::20]", "https://203.0.114.7"] {
            assert!(!at_home(address, &on_link), "{address} is not at home");
        }
    }

    #[test]
    fn prefix_without_bits_names_nothing() {
        assert_eq!(OnLink::new("::", 0), None);
        assert_eq!(OnLink::new("0.0.0.0", 0), None);
        assert_eq!(OnLink::new("10.0.0.0", 33), None);
        assert_eq!(OnLink::new("not an address", 24), None);
        let link = OnLink::new("fe80:0:0:0:0:0:0:0%wlan0", 64).unwrap();
        assert!(link.holds("fe80::1".parse().unwrap()));
    }
}
