// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a guest looks for its host before a sync (`find`): only in a
//! network at home where the two met before, and only from its address
//! there, which a VPN that takes the network's traffic leaves it none of.
//! Each round goes straight to every address the host had, through the
//! router where one lies in another range, then by broadcast, as a firewall
//! on the guest relates an answer only to what went out straight.

use std::net::Ipv4Addr;

use super::answer::from_home;
use super::find::Answered;
use super::net::HomeNet;
use super::pins::KnownNet;

/// Where a look found the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    /// The answer, whose address and port the guest dials.
    pub answered: Answered,
    /// The network at home it was found from.
    pub net: HomeNet,
}

/// What a look came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Looked {
    Found(Found),
    /// This device is in no network at home now.
    NoHome,
    /// It is in none where it met the host.
    NotKnown,
    /// Its routes lead out of the network it met the host in, as through
    /// a VPN that takes all traffic.
    Elsewhere,
    /// No answer came.
    NoAnswer,
}

/// A probe's way: the address it goes from and the one it goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Route {
    net: HomeNet,
    to: Ipv4Addr,
}

/// The probes of one round, or why there are none: no network at home in
/// `current`, none of them `known`, or no route that stays in one.
fn ways(
    hosts: &[Ipv4Addr],
    known: &[KnownNet],
    current: &[HomeNet],
    toward: impl Fn(Ipv4Addr) -> Option<Ipv4Addr>,
) -> Result<Vec<Route>, Looked> {
    if current.is_empty() {
        return Err(Looked::NoHome);
    }
    let known_here: Vec<HomeNet> = current
        .iter()
        .filter(|net| known.iter().any(|known| known.matches(net)))
        .copied()
        .collect();
    if known_here.is_empty() {
        return Err(Looked::NotKnown);
    }
    let routes = routes(&known_here, hosts, toward);
    if routes.is_empty() {
        return Err(Looked::Elsewhere);
    }
    Ok(routes)
}

/// The probes of one round from the networks `known_here`: one straight to
/// each of `hosts` at home, then the broadcast of each network, those whose
/// route by `toward`, which gives the address that sends toward another,
/// leaves from the network's own address. The host's addresses go
/// whichever network they lie in, as a router may join two at home.
fn routes(
    known_here: &[HomeNet],
    hosts: &[Ipv4Addr],
    toward: impl Fn(Ipv4Addr) -> Option<Ipv4Addr>,
) -> Vec<Route> {
    let mut straight = Vec::new();
    let mut broadcast = Vec::new();
    for net in known_here {
        let stays = |to: Ipv4Addr| toward(to) == Some(net.address);
        for &host in hosts {
            let route = Route {
                net: *net,
                to: host,
            };
            if from_home(host.into()) && stays(host) && !straight.contains(&route) {
                straight.push(route);
            }
        }
        // The broadcast leaves the way the network's other devices do.
        let inside = Ipv4Addr::from(u32::from(net.network()).wrapping_add(1));
        if stays(inside) {
            broadcast.push(Route {
                net: *net,
                to: net.broadcast(),
            });
        }
    }
    straight.extend(broadcast);
    straight
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(address: [u8; 4], prefix: u8) -> HomeNet {
        HomeNet {
            address: Ipv4Addr::from(address),
            prefix,
            router: None,
        }
    }

    #[test]
    fn a_guest_looks_only_in_a_network_the_pairing_knows() {
        const ROUTER: [u8; 6] = [0x3c, 0xa6, 0x2f, 0x10, 0x20, 0x30];
        let home = HomeNet {
            router: Some(ROUTER),
            ..net([192, 168, 1, 30], 24)
        };
        let known = [KnownNet::of(&home)];
        let hosts = [Ipv4Addr::new(192, 168, 1, 20)];
        let stays = |_: Ipv4Addr| Some(Ipv4Addr::new(192, 168, 1, 31));
        // On mobile data, no network at home at all.
        assert_eq!(ways(&hosts, &known, &[], stays), Err(Looked::NoHome));
        // Another network, numbered alike but with another router, as in a
        // hotel, and one of another range.
        let hotel = HomeNet {
            router: Some([0x02; 6]),
            ..net([192, 168, 1, 31], 24)
        };
        for elsewhere in [hotel, net([10, 0, 0, 5], 24)] {
            assert_eq!(
                ways(&hosts, &known, &[elsewhere], stays),
                Err(Looked::NotKnown)
            );
        }
        // The same network after the router gave this device a new address.
        let again = HomeNet {
            address: Ipv4Addr::new(192, 168, 1, 31),
            ..home
        };
        assert!(ways(&hosts, &known, &[again], stays).is_ok());
        // A VPN that takes the network's traffic leaves it no route.
        let taken = |_: Ipv4Addr| Some(Ipv4Addr::new(10, 8, 0, 2));
        assert_eq!(
            ways(&hosts, &known, &[again], taken),
            Err(Looked::Elsewhere)
        );
    }

    #[test]
    fn a_guest_sends_straight_first_then_by_broadcast_each_within_its_network() {
        let home = net([192, 168, 1, 30], 24);
        let mesh = net([192, 168, 68, 9], 22);
        // The host had an address behind the mesh's router, one on the
        // internet and one of a network a VPN takes.
        let hosts = [
            Ipv4Addr::new(192, 168, 1, 20),
            Ipv4Addr::new(203, 0, 113, 9),
            Ipv4Addr::new(10, 8, 0, 1),
        ];
        // In the mesh's network alone, all goes out from there but what a
        // VPN takes.
        let from_mesh = |to: Ipv4Addr| match to.octets() {
            [10, 8, ..] => Some(Ipv4Addr::new(10, 8, 0, 2)),
            _ => Some(mesh.address),
        };
        assert_eq!(
            routes(&[mesh], &hosts, from_mesh),
            [
                // Straight to the host behind the router, then by broadcast.
                Route {
                    net: mesh,
                    to: hosts[0]
                },
                Route {
                    net: mesh,
                    to: Ipv4Addr::new(192, 168, 71, 255)
                },
            ]
        );
        // A network whose own traffic a VPN takes sends nothing at all.
        let taken = |_: Ipv4Addr| Some(Ipv4Addr::new(10, 8, 0, 2));
        assert!(routes(&[home], &hosts, taken).is_empty());
        // In both, each sends what stays in it, all straight ones first.
        let in_both = |to: Ipv4Addr| match to.octets() {
            [192, 168, 1, _] => Some(home.address),
            _ => Some(mesh.address),
        };
        let both = routes(&[home, mesh], &hosts[..1], in_both);
        assert_eq!(
            both.iter().map(|route| route.to).collect::<Vec<_>>(),
            [
                hosts[0],
                Ipv4Addr::new(192, 168, 1, 255),
                Ipv4Addr::new(192, 168, 71, 255)
            ]
        );
    }
}
