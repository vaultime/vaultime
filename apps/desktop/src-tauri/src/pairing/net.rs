// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The networks at home this device is in, as the system tells them
//! without a permission: its private address in each, the prefix of that
//! network and the hardware address of its router. A network counts only
//! where the system sends traffic for the internet through a router in it,
//! which leaves out tunnels, whose routes name no router, and the adapters
//! of virtual machines, which have no route of that kind.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

use crate::constants::PAIRING_ROUTER_WAIT_MS;

/// One network at home this device is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HomeNet {
    /// This device's address in it.
    pub address: Ipv4Addr,
    /// The length of the network's prefix.
    pub prefix: u8,
    /// The hardware address of its router, none where the system does not
    /// tell it without a permission.
    pub router: Option<[u8; 6]>,
}

/// The prefixes a network at home may have. Longer ones are links between
/// two devices, which send no broadcast.
const PREFIXES: std::ops::RangeInclusive<u8> = 1..=30;

fn mask(prefix: u8) -> u32 {
    u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0)
}

impl HomeNet {
    /// The network at home this device has `address` in, of the prefix
    /// `prefix`, none for an address that is no private one or a link
    /// between two devices.
    pub fn at_home(address: Ipv4Addr, prefix: u8, router: Option<[u8; 6]>) -> Option<Self> {
        (address.is_private() && PREFIXES.contains(&prefix)).then_some(Self {
            address,
            prefix,
            router,
        })
    }

    /// Whether `address` lies in this network.
    pub fn contains(&self, address: Ipv4Addr) -> bool {
        (u32::from(address) ^ u32::from(self.address)) & mask(self.prefix) == 0
    }

    /// The network's own address, its first.
    pub fn network(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.address) & mask(self.prefix))
    }

    /// The address that reaches every device of the network.
    pub fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.address) | !mask(self.prefix))
    }
}

/// An IPv4 address of a link of this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Interface {
    link: u32,
    address: Ipv4Addr,
    prefix: u8,
}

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

/// The default route on `link` that goes through a router in `net`.
fn route_in<'a>(net: &HomeNet, link: u32, routes: &'a [Route]) -> Option<&'a Route> {
    routes.iter().find(|route| {
        route.link == link
            && net.contains(route.gateway)
            && ![net.address, net.network(), net.broadcast()].contains(&route.gateway)
    })
}

/// The networks at home among `interfaces`: a private address on a link
/// whose default route goes through a router in its network.
fn home(interfaces: &[Interface], routes: &[Route], neighbors: &[Neighbor]) -> Vec<HomeNet> {
    let mut found = Vec::new();
    for interface in interfaces {
        let Some(net) = HomeNet::at_home(interface.address, interface.prefix, None) else {
            continue;
        };
        let Some(route) = route_in(&net, interface.link, routes) else {
            continue;
        };
        let hardware = neighbors
            .iter()
            .find(|neighbor| neighbor.link == route.link && neighbor.address == route.gateway)
            .map(|neighbor| neighbor.hardware)
            .filter(|hardware| *hardware != [0; 6] && hardware[0] & 1 == 0);
        let net = HomeNet {
            router: hardware,
            ..net
        };
        if !found.contains(&net) {
            found.push(net);
        }
    }
    found
}

/// The networks at home this device is in now.
pub fn home_networks() -> Vec<HomeNet> {
    let (interfaces, routes, neighbors) = system::read();
    home(&interfaces, &routes, &neighbors)
}

/// The routers of the networks at home among `interfaces` whose hardware
/// address the system does not know, with this device's address there.
fn unresolved(
    interfaces: &[Interface],
    routes: &[Route],
    neighbors: &[Neighbor],
) -> Vec<(Ipv4Addr, Ipv4Addr)> {
    home(interfaces, routes, neighbors)
        .iter()
        .filter(|net| net.router.is_none())
        .filter_map(|net| {
            let link = interfaces
                .iter()
                .find(|interface| interface.address == net.address)?
                .link;
            Some((net.address, route_in(net, link, routes)?.gateway))
        })
        .collect()
}

/// Has the system learn the hardware address of each router of a network
/// at home it does not know it of, as right after waking, by sending that
/// router one empty datagram, and waits `PAIRING_ROUTER_WAIT_MS` for it.
pub fn resolve_routers() {
    // A test never sends into the network it runs in.
    if cfg!(test) {
        return;
    }
    let (interfaces, routes, neighbors) = system::read();
    let mut sent = false;
    for (from, router) in unresolved(&interfaces, &routes, &neighbors) {
        if let Ok(socket) = UdpSocket::bind((from, 0)) {
            sent |= socket.send_to(&[], (router, DISCARD_PORT)).is_ok();
        }
    }
    if sent {
        std::thread::sleep(std::time::Duration::from_millis(PAIRING_ROUTER_WAIT_MS));
    }
}

/// The discard port, which a datagram may go to without doing anything.
pub(super) const DISCARD_PORT: u16 = 9;

/// An address in a range no network routes, to find the one this device
/// sends from toward the internet without sending anything.
const OUTSIDE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), DISCARD_PORT);

/// The address this device sends from to reach `to`, found without sending
/// anything.
pub fn source_toward(to: SocketAddr) -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect(to).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(address) => Some(address),
        IpAddr::V6(_) => None,
    }
}

/// This PC's address in the network at home a code names: the one it sends
/// from toward the internet where that lies in a network at home, as a
/// tunnel that takes all traffic does not, else that of the first one.
pub fn home_address() -> Option<Ipv4Addr> {
    let homes = home_networks();
    let outward = source_toward(OUTSIDE);
    homes
        .iter()
        .find(|net| Some(net.address) == outward)
        .or_else(|| homes.first())
        .map(|net| net.address)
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

/// The links, routes and neighbors of a Unix system's own interfaces.
#[cfg(all(unix, desktop))]
mod unix {
    use std::ffi::{CStr, CString};
    use std::net::Ipv4Addr;

    use super::{Interface, prefix_of};

    /// The index of the link named `name`.
    pub fn link(name: &str) -> Option<u32> {
        let name = CString::new(name).ok()?;
        // SAFETY: the name is a valid C string for the call.
        let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
        (index != 0).then_some(index)
    }

    fn ipv4(address: *const libc::sockaddr) -> Option<Ipv4Addr> {
        // SAFETY: the system hands out each address as a valid sockaddr or
        // none, and one of the IPv4 family as a sockaddr_in.
        unsafe {
            if address.is_null() || i32::from((*address).sa_family) != libc::AF_INET {
                return None;
            }
            let address = &*address.cast::<libc::sockaddr_in>();
            Some(Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr)))
        }
    }

    /// The IPv4 addresses of the links that are up, leaving out loopback and
    /// links between two devices.
    pub fn interfaces() -> Vec<Interface> {
        let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: the call fills `first` with a list it hands back below.
        if unsafe { libc::getifaddrs(&raw mut first) } != 0 {
            return Vec::new();
        }
        let mut found = Vec::new();
        let mut next = first;
        while !next.is_null() {
            // SAFETY: each entry of the list stays valid until it is freed.
            let entry = unsafe { &*next };
            next = entry.ifa_next;
            let flags = i32::try_from(entry.ifa_flags).unwrap_or(0);
            if flags & libc::IFF_UP == 0
                || flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) != 0
                || entry.ifa_name.is_null()
            {
                continue;
            }
            // SAFETY: the name is a valid C string while the list lives.
            let name = unsafe { CStr::from_ptr(entry.ifa_name) }.to_string_lossy();
            let (Some(address), Some(prefix), Some(link)) = (
                ipv4(entry.ifa_addr),
                ipv4(entry.ifa_netmask).and_then(prefix_of),
                link(&name),
            ) else {
                continue;
            };
            found.push(Interface {
                link,
                address,
                prefix,
            });
        }
        // SAFETY: the list came from getifaddrs and is freed once.
        unsafe { libc::freeifaddrs(first) };
        found
    }
}

/// A phone hosts no pairing and learns its networks from Android, which
/// says which of them are Wi-Fi (`phone/network.rs`).
#[cfg(target_os = "android")]
mod system {
    use super::{Interface, Neighbor, Route};

    pub fn read() -> (Vec<Interface>, Vec<Route>, Vec<Neighbor>) {
        (Vec::new(), Vec::new(), Vec::new())
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::{Interface, Neighbor, Route, linux_neighbors, linux_routes, unix};

    pub fn read() -> (Vec<Interface>, Vec<Route>, Vec<Neighbor>) {
        let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
        (
            unix::interfaces(),
            linux_routes(&read("/proc/net/route"), unix::link),
            linux_neighbors(&read("/proc/net/arp"), unix::link),
        )
    }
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

#[cfg(target_os = "macos")]
mod system {
    use super::{BsdRoute, Interface, Neighbor, Next, Route, bsd_routes, unix};

    /// The routes of the IPv4 table that carry `flags`.
    fn dump(flags: i32) -> Vec<BsdRoute> {
        let mut mib = [
            libc::CTL_NET,
            libc::PF_ROUTE,
            0,
            libc::AF_INET,
            libc::NET_RT_FLAGS,
            flags,
        ];
        let length = u32::try_from(mib.len()).expect("six names");
        let mut size = 0;
        // SAFETY: the first call only asks for the size of the dump.
        let asked = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                length,
                std::ptr::null_mut(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if asked != 0 {
            return Vec::new();
        }
        // Room for routes that come meanwhile.
        size += size / 2;
        let mut dump = vec![0u8; size];
        // SAFETY: the buffer holds `size` bytes, which the call writes at most.
        let read = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                length,
                dump.as_mut_ptr().cast(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if read != 0 {
            return Vec::new();
        }
        dump.truncate(size);
        bsd_routes(&dump)
    }

    pub fn read() -> (Vec<Interface>, Vec<Route>, Vec<Neighbor>) {
        let routes = dump(libc::RTF_GATEWAY)
            .into_iter()
            .filter_map(|route| match (route.destination, route.next) {
                (Some(destination), Next::Address(gateway))
                    if destination.is_unspecified() && route.default_mask =>
                {
                    Some(Route {
                        link: route.link,
                        gateway,
                    })
                }
                _ => None,
            })
            .collect();
        let neighbors = dump(libc::RTF_LLINFO)
            .into_iter()
            .filter_map(|route| match (route.destination, route.next) {
                (Some(address), Next::Hardware(hardware)) => Some(Neighbor {
                    link: route.link,
                    address,
                    hardware,
                }),
                _ => None,
            })
            .collect();
        (unix::interfaces(), routes, neighbors)
    }
}

#[cfg(windows)]
mod system {
    use std::net::Ipv4Addr;

    use windows_sys::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetIpForwardTable2, GetIpNetTable2, GetUnicastIpAddressTable,
        MIB_IPFORWARD_ROW2, MIB_IPFORWARD_TABLE2, MIB_IPNET_ROW2, MIB_IPNET_TABLE2,
        MIB_UNICASTIPADDRESS_ROW, MIB_UNICASTIPADDRESS_TABLE,
    };
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, IpDadStatePreferred, NlnsDelay, NlnsPermanent, NlnsProbe, NlnsReachable,
        NlnsStale, SOCKADDR_INET,
    };

    use super::{Interface, Neighbor, Route};

    fn ipv4(address: &SOCKADDR_INET) -> Option<Ipv4Addr> {
        // SAFETY: the family says which member of the union is set.
        unsafe {
            (address.si_family == AF_INET)
                .then(|| Ipv4Addr::from(u32::from_be(address.Ipv4.sin_addr.S_un.S_addr)))
        }
    }

    /// The rows of a table the system filled, freed once read. `rows` gives
    /// where its rows start and how many it holds, from the table's pointer,
    /// which reaches past the one row its type declares.
    fn rows<Table, Row: Copy, T>(
        fill: impl FnOnce(*mut *mut Table) -> u32,
        rows: impl FnOnce(*const Table) -> (*const Row, u32),
        read: impl FnMut(&Row) -> Option<T>,
    ) -> Vec<T> {
        let mut table: *mut Table = std::ptr::null_mut();
        if fill(&raw mut table) != 0 || table.is_null() {
            return Vec::new();
        }
        let (first, count) = rows(table);
        // SAFETY: the system filled the table with as many rows as it says,
        // which live until it is freed.
        let all = unsafe { std::slice::from_raw_parts(first, count as usize) };
        let read = all.iter().filter_map(read).collect();
        // SAFETY: the table came from the system and is freed once.
        unsafe { FreeMibTable(table.cast()) };
        read
    }

    pub fn read() -> (Vec<Interface>, Vec<Route>, Vec<Neighbor>) {
        let interfaces = rows(
            // SAFETY: the call fills the pointer with a table of its own.
            |table| unsafe { GetUnicastIpAddressTable(AF_INET, table) },
            |table: *const MIB_UNICASTIPADDRESS_TABLE| {
                // SAFETY: the system filled the table behind the pointer.
                unsafe {
                    (
                        std::ptr::addr_of!((*table).Table).cast::<MIB_UNICASTIPADDRESS_ROW>(),
                        (*table).NumEntries,
                    )
                }
            },
            |row| {
                (row.DadState == IpDadStatePreferred).then_some(())?;
                Some(Interface {
                    link: row.InterfaceIndex,
                    address: ipv4(&row.Address)?,
                    prefix: row.OnLinkPrefixLength,
                })
            },
        );
        let routes = rows(
            // SAFETY: as above.
            |table| unsafe { GetIpForwardTable2(AF_INET, table) },
            |table: *const MIB_IPFORWARD_TABLE2| {
                // SAFETY: as above.
                unsafe {
                    (
                        std::ptr::addr_of!((*table).Table).cast::<MIB_IPFORWARD_ROW2>(),
                        (*table).NumEntries,
                    )
                }
            },
            |row| {
                let destination = ipv4(&row.DestinationPrefix.Prefix)?;
                let gateway = ipv4(&row.NextHop)?;
                (row.DestinationPrefix.PrefixLength == 0
                    && destination.is_unspecified()
                    && !gateway.is_unspecified())
                .then_some(Route {
                    link: row.InterfaceIndex,
                    gateway,
                })
            },
        );
        let known = [
            NlnsReachable,
            NlnsStale,
            NlnsDelay,
            NlnsProbe,
            NlnsPermanent,
        ];
        let neighbors = rows(
            // SAFETY: as above.
            |table| unsafe { GetIpNetTable2(AF_INET, table) },
            |table: *const MIB_IPNET_TABLE2| {
                // SAFETY: as above.
                unsafe {
                    (
                        std::ptr::addr_of!((*table).Table).cast::<MIB_IPNET_ROW2>(),
                        (*table).NumEntries,
                    )
                }
            },
            |row| {
                (known.contains(&row.State) && row.PhysicalAddressLength == 6).then_some(())?;
                Some(Neighbor {
                    link: row.InterfaceIndex,
                    address: ipv4(&row.Address)?,
                    hardware: row.PhysicalAddress[..6].try_into().ok()?,
                })
            },
        );
        (interfaces, routes, neighbors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTER: [u8; 6] = [0x3c, 0xa6, 0x2f, 0x10, 0x20, 0x30];

    fn interface(link: u32, address: [u8; 4], prefix: u8) -> Interface {
        Interface {
            link,
            address: Ipv4Addr::from(address),
            prefix,
        }
    }

    fn route(link: u32, gateway: [u8; 4]) -> Route {
        Route {
            link,
            gateway: Ipv4Addr::from(gateway),
        }
    }

    #[test]
    fn a_network_knows_its_range() {
        let net = HomeNet {
            address: Ipv4Addr::new(192, 168, 68, 57),
            prefix: 22,
            router: None,
        };
        assert_eq!(net.network(), Ipv4Addr::new(192, 168, 68, 0));
        assert_eq!(net.broadcast(), Ipv4Addr::new(192, 168, 71, 255));
        assert!(net.contains(Ipv4Addr::new(192, 168, 70, 3)));
        assert!(!net.contains(Ipv4Addr::new(192, 168, 72, 3)));
        // A phone's addresses count as Android tells them, the same way.
        assert_eq!(HomeNet::at_home(net.address, net.prefix, None), Some(net));
        assert_eq!(
            HomeNet::at_home(Ipv4Addr::new(100, 64, 1, 2), 10, None),
            None
        );
        assert_eq!(HomeNet::at_home(net.address, 31, None), None);
        assert_eq!(prefix_of(Ipv4Addr::new(255, 255, 252, 0)), Some(22));
        assert_eq!(prefix_of(Ipv4Addr::new(255, 0, 255, 0)), None);
        assert_eq!(prefix_of(Ipv4Addr::UNSPECIFIED), Some(0));
    }

    #[test]
    fn home_needs_private_routed_link() {
        // A private link whose default route has a router in its own network.
        let interfaces = [
            interface(1, [192, 168, 1, 30], 24),
            // A tunnel that takes all traffic routes without a router.
            interface(2, [10, 8, 0, 2], 24),
            // A virtual machine's adapter has no default route.
            interface(3, [172, 22, 0, 1], 20),
            // A mesh network's address is no private one.
            interface(4, [100, 101, 102, 103], 10),
            interface(5, [10, 0, 0, 7], 8),
            // A router outside the link's network does not count.
            interface(6, [192, 168, 9, 4], 24),
        ];
        let routes = [
            route(1, [192, 168, 1, 1]),
            route(4, [100, 64, 0, 1]),
            route(5, [10, 0, 0, 1]),
            route(6, [192, 168, 10, 1]),
        ];
        let neighbors = [Neighbor {
            link: 1,
            address: Ipv4Addr::new(192, 168, 1, 1),
            hardware: ROUTER,
        }];
        let found = home(&interfaces, &routes, &neighbors);
        assert_eq!(
            found,
            [
                HomeNet {
                    address: Ipv4Addr::new(192, 168, 1, 30),
                    prefix: 24,
                    router: Some(ROUTER),
                },
                HomeNet {
                    address: Ipv4Addr::new(10, 0, 0, 7),
                    prefix: 8,
                    router: None,
                },
            ]
        );
    }

    #[test]
    fn router_needs_own_hardware_address() {
        // Not by a zero, broadcast or multicast address or a neighbor on another link.
        let interfaces = [interface(1, [192, 168, 1, 30], 24)];
        let routes = [route(1, [192, 168, 1, 1])];
        for hardware in [[0; 6], [0xff; 6], [0x01, 0, 0x5e, 0, 0, 1]] {
            let neighbors = [Neighbor {
                link: 1,
                address: Ipv4Addr::new(192, 168, 1, 1),
                hardware,
            }];
            assert_eq!(home(&interfaces, &routes, &neighbors)[0].router, None);
        }
        // Nor by a neighbor of the same address on another link.
        let neighbors = [Neighbor {
            link: 2,
            address: Ipv4Addr::new(192, 168, 1, 1),
            hardware: ROUTER,
        }];
        assert_eq!(home(&interfaces, &routes, &neighbors)[0].router, None);
        // A link between two devices is none at home.
        assert!(home(&[interface(1, [192, 168, 1, 30], 31)], &routes, &[]).is_empty());
    }

    #[test]
    fn unknown_router_is_asked_for() {
        // The system has no neighbor entry for it yet.
        let interfaces = [
            interface(1, [192, 168, 1, 30], 24),
            interface(2, [10, 0, 0, 7], 8),
        ];
        let routes = [route(1, [192, 168, 1, 1]), route(2, [10, 0, 0, 1])];
        let neighbors = [Neighbor {
            link: 1,
            address: Ipv4Addr::new(192, 168, 1, 1),
            hardware: ROUTER,
        }];
        assert_eq!(
            unresolved(&interfaces, &routes, &neighbors),
            [(Ipv4Addr::new(10, 0, 0, 7), Ipv4Addr::new(10, 0, 0, 1))]
        );
    }

    #[test]
    fn linux_tables_read_as_written() {
        // Route and neighbor tables in the kernel's own format.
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
    fn bsd_table_reads_as_written() {
        // A dump of the kernel's routing messages with a default route and a neighbor.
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

    #[test]
    fn reads_own_links_and_networks() {
        // Links and routes where it reaches outside, home networks without loopback.
        // A machine that reaches outside has a link and a route, which a
        // reader that fails reads as none. A phone reads its networks from
        // Android instead.
        if cfg!(not(target_os = "android")) && source_toward(OUTSIDE).is_some() {
            let (interfaces, routes, _) = system::read();
            assert!(!interfaces.is_empty(), "no link read");
            assert!(!routes.is_empty(), "no default route read");
        }
        // Whatever network the machine is in, none at home is loopback, and
        // the address a code names is one of them.
        let homes = home_networks();
        assert!(homes.iter().all(|net| net.address.is_private()));
        if let Some(address) = home_address() {
            assert!(homes.iter().any(|net| net.address == address));
        }
    }
}
