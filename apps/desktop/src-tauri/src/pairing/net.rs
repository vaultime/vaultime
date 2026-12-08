// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! How the systems write the tables this device's networks at home are
//! read from: the default routes and the neighbors of Linux, and the
//! routing tables of macOS.

use std::net::Ipv4Addr;

/// A default route, through the router at `gateway` on `link`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Route {
    link: u32,
    gateway: Ipv4Addr,
}

/// A device the system knows the hardware address of on `link`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Neighbor {
    link: u32,
    address: Ipv4Addr,
    hardware: [u8; 6],
}

/// The prefix length of `netmask`, none for one whose ones do not lead.
#[cfg(any(all(unix, desktop), test))]
fn prefix_of(netmask: Ipv4Addr) -> Option<u8> {
    let bits = u32::from(netmask);
    let ones = bits.leading_ones();
    (bits.checked_shl(ones).unwrap_or(0) == 0).then(|| u8::try_from(ones).unwrap_or(0))
}

/// The default routes in `/proc/net/route`, whose addresses are the four
/// bytes of the network's order read as a number of the machine's order,
/// hexadecimal. `link` gives a link's index by its name.
#[cfg(any(target_os = "linux", test))]
fn linux_routes(text: &str, link: impl Fn(&str) -> Option<u32>) -> Vec<Route> {
    const UP_THROUGH_A_GATEWAY: u32 = 0x1 | 0x2;
    let address = |hex: &str| {
        u32::from_str_radix(hex, 16)
            .ok()
            .map(|number| Ipv4Addr::from(number.to_ne_bytes()))
    };
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [name, destination, gateway, flags, _, _, _, netmask, ..] = fields[..] else {
                return None;
            };
            let flags = u32::from_str_radix(flags, 16).ok()?;
            let default =
                address(destination)?.is_unspecified() && address(netmask)?.is_unspecified();
            (default && flags & UP_THROUGH_A_GATEWAY == UP_THROUGH_A_GATEWAY).then_some(())?;
            Some(Route {
                link: link(name)?,
                gateway: address(gateway)?,
            })
        })
        .collect()
}

/// The neighbors in `/proc/net/arp` whose hardware address is complete.
#[cfg(any(target_os = "linux", test))]
fn linux_neighbors(text: &str, link: impl Fn(&str) -> Option<u32>) -> Vec<Neighbor> {
    const COMPLETE: u32 = 0x2;
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [address, _, flags, hardware, _, name] = fields[..] else {
                return None;
            };
            let flags = u32::from_str_radix(flags.trim_start_matches("0x"), 16).ok()?;
            (flags & COMPLETE != 0).then_some(())?;
            let bytes: Vec<u8> = hardware
                .split(':')
                .map(|byte| u8::from_str_radix(byte, 16).ok())
                .collect::<Option<_>>()?;
            Some(Neighbor {
                link: link(name)?,
                address: address.parse().ok()?,
                hardware: bytes.try_into().ok()?,
            })
        })
        .collect()
}

/// The size of a message header of the routing tables of macOS.
#[cfg(any(target_os = "macos", test))]
const ROUTE_HEADER_BYTES: usize = 92;
#[cfg(target_os = "macos")]
const _: () = assert!(ROUTE_HEADER_BYTES == size_of::<libc::rt_msghdr>());

/// Where a route of a BSD routing table leads.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    Address(Ipv4Addr),
    Hardware([u8; 6]),
    Nothing,
}

/// One route of a BSD routing table, as its message says.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BsdRoute {
    link: u32,
    destination: Option<Ipv4Addr>,
    /// Whether it names a mask of no ones, as a default route does.
    default_mask: bool,
    next: Next,
}

/// The routes in a dump of a BSD routing table: messages of a header and
/// the addresses its bits name, each padded to four bytes.
#[cfg(any(target_os = "macos", test))]
fn bsd_routes(dump: &[u8]) -> Vec<BsdRoute> {
    const INET: u8 = 2;
    const LINK: u8 = 18;
    const DESTINATION: i32 = 0x1;
    const GATEWAY: i32 = 0x2;
    const NETMASK: i32 = 0x4;
    const ADDRESSES: u32 = 8;
    let word =
        |bytes: &[u8], at: usize| -> Option<[u8; 4]> { bytes.get(at..at + 4)?.try_into().ok() };
    let mut routes = Vec::new();
    let mut at = 0;
    while let Some(length) = dump.get(at..at + 2) {
        let length = usize::from(u16::from_ne_bytes([length[0], length[1]]));
        let Some(message) = dump
            .get(at..at + length)
            .filter(|_| length >= ROUTE_HEADER_BYTES)
        else {
            break;
        };
        at += length;
        let (Some(link), Some(bits)) = (message.get(4..6), word(message, 12)) else {
            break;
        };
        let bits = i32::from_ne_bytes(bits);
        let mut route = BsdRoute {
            link: u32::from(u16::from_ne_bytes([link[0], link[1]])),
            destination: None,
            default_mask: false,
            next: Next::Nothing,
        };
        let mut cursor = ROUTE_HEADER_BYTES;
        for bit in (0..ADDRESSES)
            .map(|place| 1 << place)
            .filter(|bit| bits & bit != 0)
        {
            let Some(&size) = message.get(cursor) else {
                break;
            };
            let size = usize::from(size);
            let address = &message[cursor..(cursor + size).min(message.len())];
            let family = address.get(1).copied();
            let ipv4 = (family == Some(INET))
                .then(|| word(address, 4))
                .flatten()
                .map(Ipv4Addr::from);
            match bit {
                DESTINATION => route.destination = ipv4,
                GATEWAY if family == Some(LINK) => {
                    let (Some(&name), Some(&length)) = (address.get(5), address.get(6)) else {
                        continue;
                    };
                    let start = 8 + usize::from(name);
                    if let Some(hardware) = address
                        .get(start..start + usize::from(length))
                        .and_then(|bytes| bytes.try_into().ok())
                    {
                        route.next = Next::Hardware(hardware);
                    }
                }
                GATEWAY => route.next = ipv4.map_or(Next::Nothing, Next::Address),
                NETMASK => route.default_mask = address.iter().skip(4).all(|byte| *byte == 0),
                _ => {}
            }
            cursor += if size == 0 { 4 } else { 1 + ((size - 1) | 3) };
        }
        routes.push(route);
    }
    routes
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTER: [u8; 6] = [0x3c, 0xa6, 0x2f, 0x10, 0x20, 0x30];

    fn route(link: u32, gateway: [u8; 4]) -> Route {
        Route {
            link,
            gateway: Ipv4Addr::from(gateway),
        }
    }

    #[test]
    fn a_netmask_reads_as_its_prefix() {
        assert_eq!(prefix_of(Ipv4Addr::new(255, 255, 252, 0)), Some(22));
        assert_eq!(prefix_of(Ipv4Addr::new(255, 0, 255, 0)), None);
        assert_eq!(prefix_of(Ipv4Addr::UNSPECIFIED), Some(0));
    }

    #[test]
    fn linux_tables_read_as_the_kernel_writes_them() {
        let link = |name: &str| {
            ["", "lo", "wlan0", "wg0"]
                .iter()
                .position(|known| *known == name)
                .and_then(|at| u32::try_from(at).ok())
        };
        let routes = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
            wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
            wlan0\t0001A8C0\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0\n\
            wg0\t00000000\t00000000\t0001\t0\t0\t0\t00000000\t0\t0\t0\n\
            eth9\t00000000\t0100000A\t0003\t0\t0\t100\t00000000\t0\t0\t0\n";
        assert_eq!(linux_routes(routes, link), [route(2, [192, 168, 1, 1])]);
        let neighbors = "IP address       HW type     Flags       HW address            Mask     Device\n\
            192.168.1.1      0x1         0x2         3c:a6:2f:10:20:30     *        wlan0\n\
            192.168.1.9      0x1         0x0         00:00:00:00:00:00     *        wlan0\n";
        assert_eq!(
            linux_neighbors(neighbors, link),
            [Neighbor {
                link: 2,
                address: Ipv4Addr::new(192, 168, 1, 1),
                hardware: ROUTER,
            }]
        );
    }

    /// A message of a BSD routing table on `link` with `addresses`, each
    /// under the bit that names it.
    fn bsd_message(link: u16, addresses: &[(i32, Vec<u8>)]) -> Vec<u8> {
        let mut message = vec![0; ROUTE_HEADER_BYTES];
        message[4..6].copy_from_slice(&link.to_ne_bytes());
        let bits = addresses.iter().fold(0, |bits, (bit, _)| bits | bit);
        message[12..16].copy_from_slice(&bits.to_ne_bytes());
        for (_, address) in addresses {
            message.extend_from_slice(address);
            while !message.len().is_multiple_of(4) {
                message.push(0);
            }
            if address.is_empty() {
                message.extend_from_slice(&[0; 4]);
            }
        }
        let length = u16::try_from(message.len()).unwrap();
        message[..2].copy_from_slice(&length.to_ne_bytes());
        message
    }

    fn inet(address: [u8; 4]) -> Vec<u8> {
        let mut sockaddr = vec![16, 2, 0, 0];
        sockaddr.extend_from_slice(&address);
        sockaddr.extend_from_slice(&[0; 8]);
        sockaddr
    }

    #[test]
    fn a_bsd_routing_table_reads_as_the_kernel_writes_it() {
        // A default route through a router, its mask cut to no bytes.
        let default = bsd_message(
            4,
            &[
                (0x1, inet([0; 4])),
                (0x2, inet([192, 168, 1, 1])),
                (0x4, Vec::new()),
            ],
        );
        // A neighbor, whose gateway is the link address with its name.
        let mut link = vec![20, 18, 4, 0, 6, 3, 6, 0];
        link.extend_from_slice(b"en0");
        link.extend_from_slice(&ROUTER);
        link.resize(20, 0);
        let neighbor = bsd_message(4, &[(0x1, inet([192, 168, 1, 1])), (0x2, link)]);
        // A route of a network, whose mask has ones.
        let network = bsd_message(
            4,
            &[
                (0x1, inet([192, 168, 1, 0])),
                (0x2, inet([192, 168, 1, 30])),
                (0x4, vec![7, 0, 0, 0, 255, 255, 255]),
            ],
        );
        let dump = [default, neighbor, network].concat();
        assert_eq!(
            bsd_routes(&dump),
            [
                BsdRoute {
                    link: 4,
                    destination: Some(Ipv4Addr::UNSPECIFIED),
                    default_mask: true,
                    next: Next::Address(Ipv4Addr::new(192, 168, 1, 1)),
                },
                BsdRoute {
                    link: 4,
                    destination: Some(Ipv4Addr::new(192, 168, 1, 1)),
                    default_mask: false,
                    next: Next::Hardware(ROUTER),
                },
                BsdRoute {
                    link: 4,
                    destination: Some(Ipv4Addr::new(192, 168, 1, 0)),
                    default_mask: false,
                    next: Next::Address(Ipv4Addr::new(192, 168, 1, 30)),
                },
            ]
        );
        // A dump cut short ends with the last whole message.
        assert_eq!(bsd_routes(&dump[..dump.len() - 1]).len(), 2);
    }
}
