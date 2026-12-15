// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;

use super::device::{self, Local};
use super::find::GATE_BYTES;
use super::host;
use super::look::{self, TestFind};
use super::net::HomeNet;
use super::pair::Ledger;
use super::pins::{self, KnownNet, Pin, Removal, Removed, Role, key_text};
use super::tests::TEST_KEY;
use super::wire::{self, Key, Opening};
use super::{KEY_LOCKED, Reading, Step};
use crate::assets::AssetManager;
use crate::backup::paired;
use crate::backup::testing::Pc;
use crate::constants::{ASSET_CACHE_DIR, DATABASE_FILE, MERGED_BACKUPS_SETTING};
use crate::db::connection::Database;
use crate::db::repo::{map_db, settings};
use crate::error::VaultimeError;
use crate::secure_storage;

const HOST_KEY: Key = [5; 32];
const GUEST_KEY: Key = [6; 32];

/// One device of a sync test: a PC with its ledger, its pairing key and
/// what the listener hands a sync.
struct Device {
    /// Its device id, which its pins and the other side's name it by.
    id: String,
    key: Key,
    local: Arc<Local>,
    merges: Arc<AtomicUsize>,
    /// Where its host answers, as a test that is not about finding it has
    /// it.
    found: Mutex<Option<SocketAddrV4>>,
    /// Last, so the second connection to its database has closed when its
    /// folder goes.
    pc: Pc,
}

impl Device {
    fn new(id: &str, key: Key) -> Self {
        let pc = Pc::new(id);
        let merges = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&merges);
        let local = Arc::new(Local {
            db: Arc::new(Database::open(&pc.context.app_dir.join(DATABASE_FILE)).unwrap()),
            assets: AssetManager::new(pc.context.app_dir.join(ASSET_CACHE_DIR)),
            app: pc.context.clone(),
            merged: Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
            noted: Box::new(|| {}),
            home: Box::new(|| Ok(true)),
            networks: Box::new(Vec::new),
            pairing: Arc::default(),
        });
        Self {
            id: id.into(),
            key,
            local,
            merges,
            found: Mutex::new(None),
            pc,
        }
    }

    fn public(&self) -> Key {
        wire::public_of(&self.key)
    }

    fn act(&self) {
        self.pc.act();
        TEST_KEY.set(Some(self.key));
        let found = *self.found.lock().unwrap();
        look::TEST_FIND.set(found.map(TestFind::At));
    }

    fn sessions(&self) -> i64 {
        self.local
            .db
            .with_conn(|conn| {
                conn.query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
                    .map_err(map_db)
            })
            .unwrap()
    }

    /// Pins `other` as pairing would, trusting its ledger keys. A host
    /// answers at the first of `addresses`, a loopback address with its
    /// port, which its pin keeps without.
    fn pin(&self, other: &Self, role: Role, addresses: Vec<String>) {
        let at: Option<SocketAddrV4> = addresses.first().and_then(|address| address.parse().ok());
        if role == Role::Host {
            *self.found.lock().unwrap() = at;
        }
        let addresses = at.map_or_default(|at| vec![at.ip().to_string()]);
        other.act();
        let them = device::introduction(&other.local.db).unwrap();
        self.act();
        self.local
            .db
            .trust(
                &them.device_id,
                &them.ledger_keys.into_iter().collect(),
                std::time::Instant::now() + std::time::Duration::from_secs(10),
            )
            .unwrap();
        pins::update(&self.local.app.app_dir, |pins| {
            pins.pin(Pin {
                role,
                device_id: them.device_id,
                name: them.name,
                platform: them.platform,
                key: key_text(&wire::public_of(&other.key)),
                addresses,
                paired_at: Utc::now().to_rfc3339(),
                last_sync: None,
                last_error: None,
                waiting: None,
                networks: Vec::new(),
                locked: false,
                removal: None,
            });
        })
        .unwrap();
    }
}

/// A host id no other test uses, so nothing of one test's host is
/// mistaken for another's.
fn host_id() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!("host-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// How long a test waits for a device to reach the step it holds it back
/// at, far longer than it takes.
const REACHED: Duration = Duration::from_secs(10);

/// How long a test holds a step back to see that a device waits there, long
/// enough for one that does not to go on.
const HOLD_BACK: Duration = Duration::from_millis(200);

/// Lets `host` serve one connection on a loopback port and has `guest` sync
/// with it.
fn sync(host: &Device, guest: &Device, listener: &TcpListener) -> device::Synced {
    thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        guest.act();
        let synced = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap();
        served.join().unwrap().unwrap();
        synced
    })
}

#[test]
fn paired_devices_swap_new_play() {
    // All play on the first sync, then only what changed since.
    let host = Device::new(&host_id(), HOST_KEY);
    let guest = Device::new("guest", GUEST_KEY);
    host.act();
    let game = host.pc.game("Velvet Static", None);
    host.pc.play(&game, 40);
    guest.act();
    let other = guest.pc.game("Lantern Rows", None);
    guest.pc.play(&other, 25);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    host.pin(&guest, Role::Guest, Vec::new());
    guest.pin(&host, Role::Host, vec![address.clone()]);

    let first = sync(&host, &guest, &listener);
    let merged = first.merged.expect("the host handed over its play");
    assert_eq!((merged.outcome, merged.sessions_added), ("merged", 1));
    assert_eq!((host.sessions(), guest.sessions()), (2, 2));
    assert_eq!(host.merges.load(Ordering::SeqCst), 1);
    let kept = pins::load(&guest.local.app.app_dir).unwrap();
    let pin = kept.hosts().next().unwrap();
    assert!(pin.last_sync.is_some() && pin.last_error.is_none());
    // Where it answered first, then the host's addresses at home, each
    // without the port, and the network it was found from.
    assert_eq!(pin.addresses[0], "127.0.0.1");
    assert!(pin.addresses.iter().all(|address| !address.contains(':')));
    assert_eq!(pin.networks, [KnownNet::of(&look::LOOPBACK)]);

    // Nothing changed, so nothing goes either way.
    let second = sync(&host, &guest, &listener);
    assert_eq!(second.merged, None);
    assert_eq!(host.merges.load(Ordering::SeqCst), 1);

    // A new session of the guest reaches the host alone.
    guest.act();
    guest.pc.play(&other, 10);
    let third = sync(&host, &guest, &listener);
    assert_eq!(third.merged, None);
    assert_eq!((host.sessions(), guest.sessions()), (3, 3));
    assert_eq!(host.merges.load(Ordering::SeqCst), 2);
}

#[test]
fn unwritable_pins_still_show_play() {
    let host = Device::new(&host_id(), HOST_KEY);
    let guest = Device::new("guest", [8; 32]);
    host.act();
    let game = host.pc.game("Velvet Static", None);
    host.pc.play(&game, 40);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    host.pin(&guest, Role::Guest, Vec::new());
    guest.pin(
        &host,
        Role::Host,
        vec![listener.local_addr().unwrap().to_string()],
    );
    // A folder where the pins are staged, so they cannot be written.
    let staged = format!("{}.new", pins::PINS_FILE);
    std::fs::create_dir(guest.local.app.app_dir.join(staged)).unwrap();

    thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        guest.act();
        assert!(device::sync_with(&guest.local, &host.id, Reading::Background).is_err());
        served.join().unwrap().unwrap();
    });
    assert_eq!(guest.sessions(), 1);
    assert_eq!(guest.merges.load(Ordering::SeqCst), 1);
}

#[test]
fn guest_reads_database_before_dialing() {
    // Long enough for a dial to show, far below the host's handshake time.
    const HELD: Duration = Duration::from_millis(300);
    let host = Device::new(&host_id(), HOST_KEY);
    let guest = Device::new("guest", [7; 32]);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    host.pin(&guest, Role::Guest, Vec::new());
    guest.pin(
        &host,
        Role::Host,
        vec![listener.local_addr().unwrap().to_string()],
    );
    listener.set_nonblocking(true).unwrap();
    let (held, holding) = mpsc::channel();
    let steps = guest.local.pairing.watch();

    thread::scope(|scope| {
        let (guest, listener) = (&guest, &listener);
        // Holds the guest's database as an upkeep at start does, and takes
        // a dial that comes meanwhile, once the guest reached that read.
        let holder = scope.spawn(move || {
            guest
                .local
                .db
                .with_conn(|_| {
                    held.send(()).unwrap();
                    assert_eq!(
                        steps.recv_timeout(REACHED).ok(),
                        Some(Step::ReadsBeforeDial)
                    );
                    let until = Instant::now() + HELD;
                    while Instant::now() < until {
                        if let Ok((stream, _)) = listener.accept() {
                            return Ok(Some(stream));
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                    Ok(None)
                })
                .unwrap()
        });
        holding.recv().unwrap();
        let synced = scope.spawn(|| {
            guest.act();
            device::sync_with(&guest.local, &host.id, Reading::Background)
        });
        // Dropped at once, so a guest that dialed early fails fast.
        let dialed_early = holder.join().unwrap().is_some();
        assert!(
            !dialed_early,
            "the guest dialed while its database was held"
        );
        listener.set_nonblocking(false).unwrap();
        host.act();
        let (stream, _) = listener.accept().unwrap();
        stream.set_nonblocking(false).unwrap();
        host::serve_one(stream, &host.local, &guest.public()).unwrap();
        synced.join().unwrap().unwrap();
    });
}

#[test]
fn never_pinned_guest_hears_so() {
    // The guest notes the host's words on its pin.
    let host = Device::new(&host_id(), HOST_KEY);
    let guest = Device::new("guest", GUEST_KEY);
    host.act();
    let game = host.pc.game("Velvet Static", None);
    host.pc.play(&game, 40);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    guest.pin(
        &host,
        Role::Host,
        vec![listener.local_addr().unwrap().to_string()],
    );

    let failed = thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        guest.act();
        let failed = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap_err();
        assert!(served.join().unwrap().is_err());
        failed
    });
    assert_eq!(
        failed.user_message(),
        concat!(
            "The computer no longer has this ",
            device!(),
            " among its paired devices. Remove the computer under Devices at home and pair again."
        )
    );
    assert_eq!(guest.sessions(), 0);
    let kept = pins::load(&guest.local.app.app_dir).unwrap();
    // As the page says it.
    assert_eq!(
        kept.hosts().next().unwrap().last_error,
        Some(failed.user_message())
    );
}

/// A host with play, and a guest with the key `key` paired with it, the
/// host listening on the returned port.
fn paired(key: Key) -> (Device, Device, TcpListener) {
    let host = Device::new(&host_id(), HOST_KEY);
    let guest = Device::new("guest", key);
    host.act();
    let game = host.pc.game("Velvet Static", None);
    host.pc.play(&game, 40);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    host.pin(&guest, Role::Guest, Vec::new());
    guest.pin(
        &host,
        Role::Host,
        vec![listener.local_addr().unwrap().to_string()],
    );
    (host, guest, listener)
}

#[test]
fn next_sync_waits_its_turn() {
    // A sync of the same guest right behind one that still merges.
    let (host, guest, listener) = paired([9; 32]);
    // The turn of the sync before, which still merges.
    let merging = host::hold_turn(&host.local, wire::public_of(&guest.key));
    let steps = host.local.pairing.watch();
    let synced = thread::scope(|scope| {
        // Ends once the guest's sync asked for its turn and did not get it.
        scope.spawn(move || {
            assert_eq!(steps.recv_timeout(REACHED).ok(), Some(Step::AsksForTurn));
            assert!(
                steps.recv_timeout(HOLD_BACK).is_err(),
                "took a turn still held"
            );
            drop(merging);
            assert_eq!(steps.recv_timeout(REACHED).ok(), Some(Step::TookTurn));
        });
        sync(&host, &guest, &listener)
    });
    let merged = synced.merged.expect("the host handed over its play");
    assert_eq!(merged.sessions_added, 1);
    let kept = pins::load(&guest.local.app.app_dir).unwrap();
    assert_eq!(kept.hosts().next().unwrap().last_error, None);
}

#[test]
fn busy_host_notes_no_failure() {
    // The guest hears the host is busy on its last try.
    let (host, guest, listener) = paired([10; 32]);
    let _merging = host::hold_turn(&host.local, wire::public_of(&guest.key));
    let refused = thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            host::TEST_QUEUE.set(Some(Duration::from_millis(50)));
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        guest.act();
        // Its last try, as it tries a busy host a few times.
        device::TEST_BUSY.set(Some((1, Duration::ZERO)));
        let refused = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap_err();
        assert!(served.join().unwrap().is_err());
        refused
    });
    assert!(matches!(refused, VaultimeError::Busy(_)), "{refused}");
    assert_eq!(guest.sessions(), 0);
    let kept = pins::load(&guest.local.app.app_dir).unwrap();
    let pin = kept.hosts().next().unwrap();
    assert_eq!((&pin.last_sync, &pin.last_error), (&None, &None));
    let kept = pins::load(&host.local.app.app_dir).unwrap();
    assert_eq!(kept.guests().next().unwrap().last_error, None);
}

#[test]
fn busy_host_tried_again() {
    let (host, guest, listener) = paired([24; 32]);
    let merging = host::hold_turn(&host.local, wire::public_of(&guest.key));
    let synced = thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            host::TEST_QUEUE.set(Some(Duration::from_millis(50)));
            let (stream, _) = listener.accept().unwrap();
            let busy = host::serve_one(stream, &host.local, &guest.public());
            assert!(matches!(busy, Err(VaultimeError::Busy(_))), "{busy:?}");
            // The sync before it merged meanwhile.
            drop(merging);
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        guest.act();
        device::TEST_BUSY.set(Some((2, Duration::from_millis(50))));
        let synced = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap();
        served.join().unwrap().unwrap();
        synced
    });
    let merged = synced.merged.expect("the host handed over its play");
    assert_eq!(merged.sessions_added, 1);
}

#[test]
fn long_turn_wait_goes_through() {
    // It waits for its turn longer than a handshake may take.
    // Far below the wait, with room for the handshake on a busy machine.
    const SHAKE: Duration = Duration::from_secs(1);
    const HELD: Duration = Duration::from_secs(2);
    let (host, guest, listener) = paired([14; 32]);
    let merging = host::hold_turn(&host.local, wire::public_of(&guest.key));
    let synced = thread::scope(|scope| {
        scope.spawn(move || {
            thread::sleep(HELD);
            drop(merging);
        });
        let served = scope.spawn(|| {
            host.act();
            host::TEST_SHAKE.set(Some(SHAKE));
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        guest.act();
        let synced = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap();
        served.join().unwrap().unwrap();
        synced
    });
    let merged = synced.merged.expect("the host handed over its play");
    assert_eq!(merged.sessions_added, 1);
}

#[test]
fn unpinned_while_waiting_hears_so() {
    // The guest notes the host's words on its pin.
    let (host, guest, listener) = paired([15; 32]);
    let merging = host::hold_turn(&host.local, wire::public_of(&guest.key));
    let host_dir = host.local.app.app_dir.clone();
    let refused = thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        scope.spawn(move || {
            // Most likely while the guest waits for its turn, else before
            // it dialed, which ends the same way.
            thread::sleep(Duration::from_millis(200));
            pins::update(&host_dir, |pins| pins.devices.clear()).unwrap();
            drop(merging);
        });
        guest.act();
        let refused = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap_err();
        assert!(served.join().unwrap().is_err());
        refused
    });
    let told = concat!(
        "The computer no longer has this ",
        device!(),
        " among its paired devices. Remove the computer under Devices at home and pair again."
    );
    assert_eq!(refused.user_message(), told);
    assert_eq!(guest.sessions(), 0);
    let kept = pins::load(&guest.local.app.app_dir).unwrap();
    assert_eq!(
        kept.hosts().next().unwrap().last_error.as_deref(),
        Some(told)
    );
}

#[test]
fn moved_guest_still_takes_play() {
    // The guest continues as another PC after a restore, and both sides say why.
    let (host, guest, listener) = paired([16; 32]);
    guest.act();
    let other = guest.pc.game("Lantern Rows", None);
    guest.pc.play(&other, 20);
    // As after the guest restored a backup of another PC and continued as it.
    pins::update(&host.local.app.app_dir, |pins| {
        for pin in &mut pins.devices {
            pin.device_id = "before".into();
        }
    })
    .unwrap();
    let refused = thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        guest.act();
        let refused = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap_err();
        assert!(served.join().unwrap().is_err());
        refused
    });
    let told = concat!(
        "Since a restore, this ",
        device!(),
        " continues as another ",
        any_device!(),
        ", which the computer does not know. Remove the computer under Devices at home and pair again."
    );
    assert_eq!(refused.user_message(), told);
    // The host's play that came in first still counts.
    assert_eq!(guest.sessions(), 2);
    assert_eq!(guest.merges.load(Ordering::SeqCst), 1);
    let kept = pins::load(&guest.local.app.app_dir).unwrap();
    let pin = kept.hosts().next().unwrap();
    assert_eq!(pin.last_error.as_deref(), Some(told));
    assert!(pin.last_sync.is_some());
    assert_eq!(host.sessions(), 1);
    let kept = pins::load(&host.local.app.app_dir).unwrap();
    assert_eq!(
        kept.guests().next().unwrap().last_error.as_deref(),
        Some(paired::MOVED)
    );
}

#[test]
fn simultaneous_syncs_take_turns() {
    // Two syncs with one host asked for at once.
    let (host, guest, listener) = paired([11; 32]);
    let mut merged: Vec<Option<usize>> = thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                host::serve_one(stream, &host.local, &guest.public()).unwrap();
            }
        });
        let syncs: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    guest.act();
                    device::sync_with(&guest.local, &host.id, Reading::Background).unwrap()
                })
            })
            .collect();
        let merged = syncs
            .into_iter()
            .map(|sync| {
                let synced = sync.join().unwrap();
                synced.merged.map(|merged| merged.sessions_added)
            })
            .collect();
        served.join().unwrap();
        merged
    });
    // The one that followed knew what the first took, so nothing came twice.
    merged.sort();
    assert_eq!(merged, [None, Some(1)]);
    assert_eq!(guest.sessions(), 1);
}

#[test]
fn android_block_stops_dial() {
    type Home = Box<dyn Fn() -> crate::error::Result<bool> + Send + Sync>;
    let (host, guest, listener) = paired([12; 32]);
    let cases: [(Home, &str); 2] = [
        (Box::new(|| Ok(false)), "Allow Nearby devices"),
        (
            Box::new(|| Err(VaultimeError::Cloud("no answer".into()))),
            "Android did not say",
        ),
    ];
    for (home, says) in cases {
        let kept_away = Local {
            db: Arc::clone(&guest.local.db),
            assets: AssetManager::new(guest.local.app.app_dir.join(ASSET_CACHE_DIR)),
            app: guest.local.app.clone(),
            merged: Box::new(|| {}),
            noted: Box::new(|| {}),
            home,
            networks: Box::new(Vec::new),
            pairing: Arc::default(),
        };
        guest.act();
        let failed = device::sync_with(&kept_away, &host.id, Reading::Background).unwrap_err();
        assert!(failed.user_message().contains(says), "{failed}");
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err(), "the guest dialed");
        let kept = pins::load(&guest.local.app.app_dir).unwrap();
        assert_eq!(
            kept.hosts().next().unwrap().last_error,
            Some(failed.user_message())
        );
    }
}

#[test]
fn failing_database_stops_pairing() {
    let device = Device::new("nameless", [23; 32]);
    device.act();
    assert!(
        !device::introduction(&device.local.db)
            .unwrap()
            .name
            .is_empty()
    );
    device
        .local
        .db
        .with_conn(|conn| {
            conn.execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE devices;")
                .map_err(map_db)
        })
        .unwrap();
    assert!(device::introduction(&device.local.db).is_err());
}

#[test]
fn waiting_backup_cleared_elsewhere() {
    // What it holds came in as new another way, as through the cloud.
    let (host, guest, listener) = paired([13; 32]);
    sync(&host, &guest, &listener);
    pins::update(&guest.local.app.app_dir, |pins| {
        for pin in &mut pins.devices {
            pin.waiting = Some("new_key".into());
        }
    })
    .unwrap();
    let waiting = || {
        device::list(&guest.local.db, &guest.local.app).unwrap()[0]
            .waiting
            .clone()
    };
    // What it holds merged here, as when it came in through the cloud.
    assert_eq!(waiting(), None);
    settings::set_setting(&guest.local.db, MERGED_BACKUPS_SETTING, "{}").unwrap();
    assert_eq!(waiting().as_deref(), Some("new_key"));
}

#[test]
fn no_host_found_dials_nothing() {
    // The guest says what to check, by its networks and the host's system.
    let (host, guest, listener) = paired([14; 32]);
    // It met the host on loopback, which stands in for the network at home,
    // a host of a system without steps of its own.
    pins::update(&guest.local.app.app_dir, |pins| {
        for pin in &mut pins.devices {
            pin.networks = vec![KnownNet::of(&look::LOOPBACK)];
            pin.platform = "linux".into();
        }
    })
    .unwrap();
    *guest.found.lock().unwrap() = None;
    let elsewhere = HomeNet {
        address: Ipv4Addr::new(192, 168, 9, 4),
        prefix: 24,
        router: None,
    };
    for (networks, says) in [
        (Vec::new(), "in no network at home"),
        (
            vec![elsewhere],
            "in no network where it reached the computer",
        ),
        // Tests never send, so loopback hears nothing.
        (vec![look::LOOPBACK], "clocks of both devices"),
    ] {
        let local = Local {
            db: Arc::clone(&guest.local.db),
            assets: AssetManager::new(guest.local.app.app_dir.join(ASSET_CACHE_DIR)),
            app: guest.local.app.clone(),
            merged: Box::new(|| {}),
            noted: Box::new(|| {}),
            home: Box::new(|| Ok(true)),
            networks: Box::new(move || networks.clone()),
            pairing: Arc::default(),
        };
        guest.act();
        let failed = device::sync_with(&local, &host.id, Reading::Background).unwrap_err();
        assert!(failed.user_message().contains(says), "{failed}");
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err(), "the guest dialed");
        let kept = pins::load(&guest.local.app.app_dir).unwrap();
        let note = kept.hosts().next().unwrap().last_error.clone();
        assert!(note.is_some_and(|note| note.contains(says)));
        assert!(!failed.user_message().contains("Windows"), "{failed}");
    }
    // A computer that runs Windows gets the steps of its firewall.
    pins::update(&guest.local.app.app_dir, |pins| {
        for pin in &mut pins.devices {
            pin.platform = "windows".into();
        }
    })
    .unwrap();
    let local = Local {
        db: Arc::clone(&guest.local.db),
        assets: AssetManager::new(guest.local.app.app_dir.join(ASSET_CACHE_DIR)),
        app: guest.local.app.clone(),
        merged: Box::new(|| {}),
        noted: Box::new(|| {}),
        home: Box::new(|| Ok(true)),
        networks: Box::new(|| vec![look::LOOPBACK]),
        pairing: Arc::default(),
    };
    guest.act();
    let failed = device::sync_with(&local, &host.id, Reading::Background).unwrap_err();
    assert!(
        failed
            .user_message()
            .contains("Allow an app through firewall"),
        "{failed}"
    );
}

/// Serves the next connection to `listener` as `host`, whose store asks
/// before it gives the key, as a keyring the player did not unlock, with
/// the ticket of the look of `answered` if it names a guest.
fn serve_locked(
    host: &Device,
    listener: &TcpListener,
    answered: Option<&Key>,
) -> crate::error::Result<()> {
    host.act();
    let (stream, _) = listener.accept().unwrap();
    if let Some(guest) = answered {
        host::answer_dialed(&host.local, &stream, guest);
    }
    TEST_KEY.set(None);
    secure_storage::lock_quietly(true);
    let place = host::handshake_place(&host.local, host::test_sender()).unwrap();
    let served = host::serve(stream, &host.local, place);
    secure_storage::lock_quietly(false);
    served
}

#[test]
fn ungated_sync_ends_before_key() {
    // A sync without the gate of an answer, as one made up or replayed.
    let (host, guest, listener) = paired([17; 32]);
    let address = listener.local_addr().unwrap();
    let refused = thread::scope(|scope| {
        // Had it read the key, the locked store would have ended it.
        let served = scope.spawn(|| serve_locked(&host, &listener, None));
        // A gate this host never gave, as one made up or replayed.
        let stream = TcpStream::connect(address).unwrap();
        let opening = Opening::sync([7; GATE_BYTES]);
        let dialed = wire::dial(stream, &opening, &guest.key, Some(&host.public()), None);
        assert!(dialed.is_err());
        served.join().unwrap().unwrap_err()
    });
    assert_eq!(refused.user_message(), host::UNANSWERED);
    let kept = pins::load(&host.local.app.app_dir).unwrap();
    assert_eq!(kept.guests().next().unwrap().last_error, None);
}

#[test]
fn unproven_connection_leaves_pin() {
    let (host, guest, listener) = paired([22; 32]);
    let SocketAddr::V4(at) = listener.local_addr().unwrap() else {
        unreachable!("a loopback address of IPv4");
    };
    pins::update(&host.local.app.app_dir, |pins| {
        for pin in &mut pins.devices {
            pin.last_sync = Some("2026-12-01T10:00:00Z".into());
            pin.last_error = Some("An earlier note.".into());
        }
    })
    .unwrap();
    let before = pins::load(&host.local.app.app_dir).unwrap();
    let key = super::find::FindKey::new(&host.public(), &guest.public());
    let gate = key.gate(&look::test_answered(at));
    thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            let (stream, _) = listener.accept().unwrap();
            host::answer_dialed(&host.local, &stream, &guest.public());
            let place = host::handshake_place(&host.local, host::test_sender()).unwrap();
            host::serve(stream, &host.local, place)
        });
        // As a first message sent again, whose sender holds no key to go
        // on with: the handshake ends on the host's side, then nothing.
        let stream = TcpStream::connect(at).unwrap();
        let opening = Opening::sync(gate);
        let channel = wire::dial(stream, &opening, &guest.key, Some(&host.public()), None);
        drop(channel.unwrap());
        assert!(served.join().unwrap().is_err());
    });
    assert_eq!(pins::load(&host.local.app.app_dir).unwrap(), before);
}

#[test]
fn removal_during_queued_sync() {
    let (host, guest, listener) = paired([35; 32]);
    let merging = host::hold_turn(&host.local, wire::public_of(&guest.key));
    let host_dir = host.local.app.app_dir.clone();
    let refused = thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            loop {
                let (stream, _) = listener.accept().unwrap();
                match host::serve_one(stream, &host.local, &guest.public()) {
                    Err(VaultimeError::Busy(_)) => {}
                    done => return done,
                }
            }
        });
        scope.spawn(move || {
            // Most likely while the guest waits for its turn, else before
            // it dialed, which ends the same way.
            thread::sleep(Duration::from_millis(200));
            pins::update(&host_dir, |pins| {
                pins.devices[0].note_removed(Removed::Here);
            })
            .unwrap();
            drop(merging);
        });
        guest.act();
        device::TEST_BUSY.set(Some((2, Duration::from_millis(50))));
        let refused = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap_err();
        served.join().unwrap().unwrap();
        refused
    });
    assert_eq!(refused.user_message(), device::REMOVED_THERE);
    // Nothing of the computer's play came.
    assert_eq!(guest.sessions(), 0);
    assert!(
        pins::load(&host.local.app.app_dir)
            .unwrap()
            .devices
            .is_empty()
    );
}

/// Lets `host` serve one connection while `guest` runs `side`.
fn served_while<T>(
    host: &Device,
    guest: &Device,
    listener: &TcpListener,
    side: impl FnOnce() -> T,
) -> T {
    thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        guest.act();
        let done = side();
        served.join().unwrap().unwrap();
        done
    })
}

#[test]
fn guest_hears_its_removal() {
    let (host, guest, listener) = paired([30; 32]);
    guest.act();
    let other = guest.pc.game("Lantern Rows", None);
    guest.pc.play(&other, 20);
    sync(&host, &guest, &listener);
    let (host_dir, guest_dir) = (&host.local.app.app_dir, &guest.local.app.app_dir);
    assert!(paired::held(host_dir, "guest").is_some());
    assert!(paired::held(guest_dir, &host.id).is_some());
    host.act();
    let game = host.pc.game("Velvet Static", None);
    host.pc.play(&game, 15);

    assert!(!device::remove(&host.local, "guest", Role::Guest).unwrap());
    // Nothing it handed over stays once the pairing ended here.
    assert_eq!(paired::held(host_dir, "guest"), None);
    let refused = served_while(&host, &guest, &listener, || {
        device::sync_with(&guest.local, &host.id, Reading::Background).unwrap_err()
    });
    assert_eq!(refused.user_message(), device::REMOVED_THERE);
    // The computer's new play no longer comes, and nothing it handed over
    // before stays.
    assert_eq!(guest.sessions(), 2);
    assert_eq!(paired::held(guest_dir, &host.id), None);
    assert!(pins::load(host_dir).unwrap().devices.is_empty());
    let kept = pins::load(guest_dir).unwrap();
    let pin = kept.hosts().next().unwrap();
    assert_eq!(pin.removed(), Some(Removed::There));
    assert_eq!(pin.last_error, None);
    // It dials that computer no more, and Forget lets go of it.
    let again = device::sync_with(&guest.local, &host.id, Reading::Background);
    assert!(
        matches!(again, Err(VaultimeError::NotFound(_))),
        "{again:?}"
    );
    assert!(device::sync_all(&guest.local).unwrap().is_empty());
    let forgotten = device::forget(&guest.local.app, Role::Host, &host.id, |pin| {
        pin.removal.is_some()
    });
    assert!(forgotten.unwrap());
    assert!(pins::load(guest_dir).unwrap().devices.is_empty());
}

/// Notes on the pins in `app_dir` that the player removed them here.
fn remove_here(app_dir: &std::path::Path) {
    pins::update(app_dir, |pins| {
        for pin in &mut pins.devices {
            pin.note_removed(Removed::Here);
        }
    })
    .unwrap();
}

#[test]
fn computer_hears_removal_when_back() {
    let (host, guest, listener) = paired([31; 32]);
    let (host_dir, guest_dir) = (&host.local.app.app_dir, &guest.local.app.app_dir);
    guest.act();
    let other = guest.pc.game("Lantern Rows", None);
    guest.pc.play(&other, 20);
    sync(&host, &guest, &listener);
    assert!(paired::held(host_dir, "guest").is_some());
    // Away at first, so the guest keeps the removal and says why. The
    // computer answers the look at port 0, which takes no connection.
    let found = guest
        .found
        .lock()
        .unwrap()
        .replace(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));
    remove_here(guest_dir);
    guest.act();
    assert!(device::leave(&guest.local, &host.id, Reading::Background).is_err());
    let waits = pins::load(guest_dir).unwrap().devices[0].clone();
    assert_eq!(waits.removed(), Some(Removed::Here));
    let said = waits.last_error.clone().unwrap_or_default();
    assert!(said.starts_with(device::FOUND_CLOSED), "{said}");

    *guest.found.lock().unwrap() = found;
    let synced = served_while(&host, &guest, &listener, || {
        device::sync_all(&guest.local).unwrap()
    });
    assert!(synced.is_empty());
    assert!(pins::load(guest_dir).unwrap().devices.is_empty());
    // The computer keeps that the guest removed it, and nothing it handed
    // over.
    assert_eq!(paired::held(host_dir, "guest"), None);
    let kept = pins::load(host_dir).unwrap();
    assert_eq!(kept.devices[0].removed(), Some(Removed::There));

    // As when the computer's confirmation got lost: the guest says
    // farewell again and hears it again.
    pins::update(guest_dir, |pins| pins.pin(waits)).unwrap();
    served_while(&host, &guest, &listener, || {
        device::leave(&guest.local, &host.id, Reading::Background).unwrap();
    });
    assert!(pins::load(guest_dir).unwrap().devices.is_empty());
    assert_eq!(pins::load(host_dir).unwrap(), kept);
}

#[test]
fn mutual_removal_lets_go() {
    let (host, guest, listener) = paired([32; 32]);
    assert!(!device::remove(&host.local, "guest", Role::Guest).unwrap());
    // The player removed it here, so the guest tells the host at once.
    let removed = served_while(&host, &guest, &listener, || {
        device::remove(&guest.local, &host.id, Role::Host).unwrap()
    });
    assert!(removed);
    assert!(
        pins::load(&host.local.app.app_dir)
            .unwrap()
            .devices
            .is_empty()
    );
    assert!(
        pins::load(&guest.local.app.app_dir)
            .unwrap()
            .devices
            .is_empty()
    );
}

#[test]
fn removal_waits_for_merge() {
    // Long enough for the wait to show.
    const HELD: Duration = Duration::from_millis(200);
    let (host, guest, _listener) = paired([36; 32]);
    let merging = host::hold_turn(&host.local, wire::public_of(&guest.key));
    let (local, host_dir) = (&host.local, &host.local.app.app_dir);
    thread::scope(|scope| {
        let removing = scope.spawn(|| device::remove(local, "guest", Role::Guest).unwrap());
        thread::sleep(HELD);
        assert_eq!(pins::load(host_dir).unwrap().devices[0].removal, None);
        drop(merging);
        assert!(!removing.join().unwrap());
    });
    let pin = pins::load(host_dir).unwrap().devices.remove(0);
    assert_eq!(pin.removed(), Some(Removed::Here));
}

#[test]
fn unpinned_computer_lets_go() {
    let (host, guest, listener) = paired([33; 32]);
    // As when the computer forgot it right after it answered its look.
    pins::update(&host.local.app.app_dir, |pins| pins.devices.clear()).unwrap();
    remove_here(&guest.local.app.app_dir);
    thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        guest.act();
        device::leave(&guest.local, &host.id, Reading::Background).unwrap();
        // It turned the guest away as one it no longer pins.
        assert!(served.join().unwrap().is_err());
    });
    assert!(
        pins::load(&guest.local.app.app_dir)
            .unwrap()
            .devices
            .is_empty()
    );
}

#[test]
fn unheard_removal_expires() {
    let (host, guest, listener) = paired([34; 32]);
    let guest_dir = &guest.local.app.app_dir;
    sync(&host, &guest, &listener);
    assert!(paired::held(guest_dir, &host.id).is_some());
    // The removal is past its keep, which the sweep before any try lets go
    // of. The guest finds no host either way, so it dials nothing.
    *guest.found.lock().unwrap() = None;
    let keep = chrono::TimeDelta::seconds(crate::constants::PAIRING_REMOVAL_KEEP_SECS);
    let at = Utc::now() - keep - chrono::TimeDelta::hours(1);
    pins::update(guest_dir, |pins| {
        pins.devices[0].removal = Some(Removal {
            side: Removed::Here,
            at: at.to_rfc3339(),
        });
    })
    .unwrap();
    guest.act();
    assert!(device::sync_all(&guest.local).unwrap().is_empty());
    assert!(pins::load(guest_dir).unwrap().devices.is_empty());
    assert_eq!(paired::held(guest_dir, &host.id), None);
}

#[test]
fn locked_host_notes_guest_pin() {
    // The host's store stays locked after it answered the guest.
    let (host, guest, listener) = paired([18; 32]);
    let failed = thread::scope(|scope| {
        let served = scope.spawn(|| serve_locked(&host, &listener, Some(&guest.public())));
        guest.act();
        let failed = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap_err();
        assert_eq!(
            served.join().unwrap().unwrap_err().user_message(),
            KEY_LOCKED
        );
        failed
    });
    assert!(matches!(failed, VaultimeError::Offline(_)), "{failed}");
    let kept = pins::load(&host.local.app.app_dir).unwrap();
    let pin = kept.guests().next().unwrap();
    assert_eq!(pin.last_error.as_deref(), Some(KEY_LOCKED));
    assert!(pin.locked);
}

#[test]
fn locked_guest_waits_without_dialing() {
    // Its store stays locked until a later sync reads the key.
    let (host, guest, listener) = paired([21; 32]);
    guest.act();
    TEST_KEY.set(None);
    secure_storage::lock_quietly(true);
    let failed = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap_err();
    secure_storage::lock_quietly(false);
    assert_eq!(failed.user_message(), KEY_LOCKED);
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err(), "the guest dialed");
    let host_pin = || {
        pins::load(&guest.local.app.app_dir)
            .unwrap()
            .hosts()
            .next()
            .cloned()
            .unwrap()
    };
    assert!(host_pin().locked);
    listener.set_nonblocking(false).unwrap();
    sync(&host, &guest, &listener);
    let pin = host_pin();
    assert_eq!((pin.locked, pin.last_error), (false, None));
}

#[test]
fn answer_admits_its_guest_once() {
    // Another paired device that uses the guest's gate spends it.
    let (host, guest, listener) = paired([19; 32]);
    let other = Device::new("other", [20; 32]);
    host.pin(&other, Role::Guest, Vec::new());
    let address = listener.local_addr().unwrap();
    let SocketAddr::V4(at) = address else {
        unreachable!("a loopback address of IPv4");
    };
    let key = super::find::FindKey::new(&host.public(), &guest.public());
    let gate = key.gate(&look::test_answered(at));
    let dial = |device: &Device| {
        let stream = TcpStream::connect(address).unwrap();
        let opening = Opening::sync(gate);
        wire::dial(stream, &opening, &device.key, Some(&host.public()), None).map(drop)
    };
    // The host answered the guest once, so only the first dial finds a
    // ticket.
    let serve = |answered: bool| {
        host.act();
        let (stream, _) = listener.accept().unwrap();
        if answered {
            host::answer_dialed(&host.local, &stream, &guest.public());
        }
        let place = host::handshake_place(&host.local, host::test_sender()).unwrap();
        host::serve(stream, &host.local, place)
    };
    thread::scope(|scope| {
        // Another paired device that came by the guest's gate.
        let served = scope.spawn(|| serve(true));
        assert!(dial(&other).is_err());
        assert!(served.join().unwrap().is_err());
        // The ticket went with it, so the gate is spent.
        let served = scope.spawn(|| serve(false));
        assert!(dial(&guest).is_err());
        let refused = served.join().unwrap().unwrap_err();
        assert_eq!(refused.user_message(), host::UNANSWERED);
    });
}

/// What the row of the one device `on` paired with says went wrong.
fn noted(on: &Device) -> String {
    pins::load(&on.local.app.app_dir).unwrap().devices[0]
        .last_error
        .clone()
        .unwrap_or_default()
}

#[test]
fn waiting_key_noted_on_row() {
    let (host, guest, listener) = paired([40; 32]);
    guest.act();
    let other = guest.pc.game("Lantern Rows", None);
    guest.pc.play(&other, 20);
    let waits = crate::integrity::ledger::key_waits().user_message();
    // The host's key waits, so its play stays there, and it still takes
    // the guest's.
    let synced = thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            crate::integrity::ledger::let_key_wait();
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        guest.act();
        let synced = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap();
        let refused = served.join().unwrap().unwrap_err();
        assert_eq!(refused.user_message(), waits);
        synced
    });
    assert_eq!(synced.merged, None);
    assert!(noted(&host).contains(&waits), "{}", noted(&host));
    assert_eq!(noted(&guest), "");
    // Then the guest's waits, as its row says.
    guest.act();
    crate::integrity::ledger::let_key_wait();
    let refused = thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        let refused = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap_err();
        served.join().unwrap().unwrap();
        refused
    });
    assert_eq!(refused.user_message(), waits);
    assert!(noted(&guest).contains(&waits), "{}", noted(&guest));
    // Once the key reads, the row says so no more, though only the next
    // sync writes the pin again.
    crate::integrity::ledger::read_key(&guest.local.db, false).unwrap();
    let listed = device::list(&guest.local.db, &guest.local.app).unwrap();
    let said = listed[0].last_error.clone().unwrap_or_default();
    assert!(!said.contains(&waits), "{said}");
    assert!(noted(&guest).contains(&waits));
    crate::integrity::ledger::act_as(None);
}

#[test]
fn owed_repair_noted_on_row() {
    let (host, guest, listener) = paired([41; 32]);
    guest.act();
    // A row a restore of an older version left, whose removal fails, as on
    // a failing disk, once the key that waited reads.
    let execute = |sql: &str| {
        guest
            .local
            .db
            .with_conn(|conn| conn.execute_batch(sql).map_err(map_db))
            .unwrap();
    };
    execute(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO game_assets (id, game_id, asset_type, source, file_path)
             VALUES ('stray', 'gone', 'cover', 'local_import', 'cover.png');
         PRAGMA foreign_keys=ON;
         CREATE TRIGGER refused BEFORE DELETE ON game_assets
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
    crate::integrity::ledger::let_key_wait();
    crate::integrity::ledger::read_key(&guest.local.db, false).unwrap();
    let owed = crate::integrity::ledger::REPAIR_OWED;
    // Its play stays here, and the sync goes on.
    let refused = thread::scope(|scope| {
        let served = scope.spawn(|| {
            host.act();
            let (stream, _) = listener.accept().unwrap();
            host::serve_one(stream, &host.local, &guest.public())
        });
        let refused = device::sync_with(&guest.local, &host.id, Reading::Background).unwrap_err();
        served.join().unwrap().unwrap();
        refused
    });
    assert_eq!(refused.user_message(), owed);
    assert!(noted(&guest).contains(owed), "{}", noted(&guest));
    // Once the repair went through, the row says so no more.
    execute("DROP TRIGGER refused");
    crate::integrity::ledger::read_key(&guest.local.db, false).unwrap();
    assert!(crate::integrity::ledger::may_share().unwrap());
    let listed = device::list(&guest.local.db, &guest.local.app).unwrap();
    let said = listed[0].last_error.clone().unwrap_or_default();
    assert!(!said.contains(owed), "{said}");
    crate::integrity::ledger::act_as(None);
}
