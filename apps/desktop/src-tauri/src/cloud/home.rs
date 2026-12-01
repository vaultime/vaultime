// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether a server stands in the network at home, which Android 17 lets an
//! app reach only once the player allowed it. Android counts the private
//! and link-local ranges, the shared range of carrier networks and the
//! routes a phone reaches directly, which for IPv6 at home are unique local.

use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};

use crate::backup::server::typed_address;

/// The shared address range of RFC 6598, which mesh VPNs hand out too.
const SHARED_RANGE: Ipv4Addr = Ipv4Addr::new(100, 64, 0, 0);
const SHARED_RANGE_PREFIX_BITS: u32 = 10;
/// Names that mDNS answers in the network at home.
const MDNS_SUFFIX: &str = ".local";

/// Whether the server at `address`, as the player typed it, stands in the
/// network at home. A name is looked up, as a router may answer it
/// with an address at home.
pub fn at_home(address: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(&typed_address(address)) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    if let Ok(ip) = host.trim_start_matches('[').trim_end_matches(']').parse() {
        return home_ip(ip);
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    if name.ends_with(MDNS_SUFFIX) {
        return true;
    }
    let port = url.port_or_known_default().unwrap_or_default();
    (name.as_str(), port)
        .to_socket_addrs()
        .is_ok_and(|mut found| found.any(|found| home_ip(found.ip())))
}

fn home_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let shared = u32::from(ip) >> (u32::BITS - SHARED_RANGE_PREFIX_BITS)
                == u32::from(SHARED_RANGE) >> (u32::BITS - SHARED_RANGE_PREFIX_BITS);
            ip.is_private() || ip.is_link_local() || shared
        }
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(ip) => home_ip(IpAddr::V4(ip)),
            None => ip.is_unicast_link_local() || ip.is_unique_local(),
        },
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
            assert!(at_home(address), "{address} is at home");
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
            assert!(!at_home(address), "{address} is not at home");
        }
    }
}
