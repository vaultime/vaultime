// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use super::code::{ScanCode, TypedCode};
use super::pair::{self, End, Introduction, Ledger, Status};
use super::pins::{self, Role};
use super::wire::{self, Key, Pattern};
use crate::error::Result;
use crate::test_support::{Scratch, scratch};

const SOON: Duration = Duration::from_secs(10);
const HOST_KEY: Key = [1; 32];
const GUEST_KEY: Key = [2; 32];

thread_local! {
    /// The pairing key of the device a test thread plays.
    pub(super) static TEST_KEY: std::cell::Cell<Option<Key>> = const { std::cell::Cell::new(None) };
}

/// The open code is one for the whole app, so its tests take turns.
static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A ledger that knows the devices it was told about.
#[derive(Default)]
struct FakeLedger {
    known: HashMap<String, Option<HashSet<String>>>,
    trusted: Mutex<Vec<(String, HashSet<String>)>>,
}

impl Ledger for FakeLedger {
    fn known(&self, device_id: &str) -> Result<Option<HashSet<String>>> {
        // The ledger may wait for the database, which must hold up neither
        // the page nor the listener asking how the code goes.
        let (sent, asked) = mpsc::channel();
        thread::spawn(move || sent.send(pair::status()));
        assert!(
            asked.recv_timeout(SOON).is_ok(),
            "the code stayed locked while the ledger was read"
        );
        Ok(self
            .known
            .get(device_id)
            .cloned()
            .unwrap_or_default()
            .or(Some(HashSet::new())))
    }

    fn trust(&self, device_id: &str, keys: &HashSet<String>) -> Result<()> {
        self.trusted
            .lock()
            .unwrap()
            .push((device_id.into(), keys.clone()));
        Ok(())
    }
}

fn introduction(device_id: &str, key: &str) -> Introduction {
    Introduction {
        device_id: device_id.into(),
        name: format!("{device_id} name"),
        platform: "android".into(),
        app_version: "0.8.0".into(),
        ledger_keys: vec![key.into()],
        addresses: Vec::new(),
    }
}

fn folder(name: &str) -> Scratch {
    let folder = scratch(name);
    fs::create_dir_all(&*folder).unwrap();
    folder
}

/// A host that answers one dial and serves a pairing with `ledger`.
fn host(
    app_dir: &Scratch,
    ledger: FakeLedger,
) -> (SocketAddr, thread::JoinHandle<(Result<()>, FakeLedger)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let app_dir = app_dir.to_path_buf();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(SOON)).unwrap();
        let mut code = None;
        let answered = wire::answer(
            stream,
            &HOST_KEY,
            |pattern| {
                pair::secret_for(pattern).map(|(open, secret)| {
                    code = Some(open);
                    secret
                })
            },
            |_, _| true,
        );
        let served = match answered {
            Ok((_, channel)) => pair::serve(channel, &app_dir, &ledger, code.unwrap(), || Ok(())),
            Err(error) => {
                pair::failed_try(&error);
                Err(error)
            }
        };
        (served, ledger)
    });
    (address, handle)
}

fn guest(
    address: SocketAddr,
    pattern: Pattern,
    host: Option<&Key>,
    psk: &Key,
    app_dir: &Scratch,
    ledger: &FakeLedger,
) -> Result<pins::Pin> {
    let stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(SOON)).unwrap();
    let channel = wire::dial(stream, pattern, &GUEST_KEY, host, Some(psk))?;
    pair::ask(
        channel,
        &introduction("phone", "phone-key"),
        address,
        app_dir,
        ledger,
    )
}

/// Answers the first device that asks with `allow`.
fn player(allow: bool) -> thread::JoinHandle<Option<Status>> {
    thread::spawn(move || {
        let until = Instant::now() + SOON;
        while Instant::now() < until {
            if let Some(Status::Asking { .. }) = pair::status() {
                let asked = pair::status();
                pair::answer(allow).unwrap();
                return asked;
            }
            thread::sleep(Duration::from_millis(5));
        }
        None
    })
}

#[test]
fn a_phone_pairs_by_the_scanned_code_once_the_player_allows_it() {
    let _turn = turn();
    let (host_dir, guest_dir) = (folder("pair-host"), folder("pair-guest"));
    let (address, served) = host(&host_dir, FakeLedger::default());
    let shown = pair::open(
        vec![address],
        wire::public_of(&HOST_KEY),
        introduction("pc", "pc-key"),
    )
    .unwrap();
    // A code that names a loopback address does not read, as codes send
    // devices only to addresses at home.
    assert!(ScanCode::parse(&shown.scan.text()).is_none());
    let code = shown.scan;
    let player = player(true);
    let guest_ledger = FakeLedger::default();
    let pin = guest(
        address,
        Pattern::Scanned,
        Some(&code.host),
        &code.secret,
        &guest_dir,
        &guest_ledger,
    )
    .unwrap();

    let asked = player.join().unwrap();
    assert_eq!(
        asked,
        Some(Status::Asking {
            name: "phone name".into(),
            platform: "android".into()
        })
    );
    let (served, host_ledger) = served.join().unwrap();
    served.unwrap();
    assert_eq!(
        pair::status(),
        Some(Status::Paired {
            name: "phone name".into()
        })
    );
    assert_eq!((pin.role, pin.device_id.as_str()), (Role::Host, "pc"));
    assert_eq!(pin.key(), Some(wire::public_of(&HOST_KEY)));
    assert_eq!(pin.addresses, [address.to_string()]);
    assert_eq!(pins::load(&guest_dir).unwrap().hosts().count(), 1);
    let host_pins = pins::load(&host_dir).unwrap();
    let guest_pin = host_pins.guest_with(&wire::public_of(&GUEST_KEY)).unwrap();
    assert_eq!(guest_pin.device_id, "phone");
    assert_eq!(
        *host_ledger.trusted.lock().unwrap(),
        [("phone".to_owned(), HashSet::from(["phone-key".to_owned()]))]
    );
    assert_eq!(
        *guest_ledger.trusted.lock().unwrap(),
        [("pc".to_owned(), HashSet::from(["pc-key".to_owned()]))]
    );
    // The code pairs once.
    assert_eq!(pair::secret_for(Pattern::Scanned), None);
    pair::close();
}

#[test]
fn a_pc_pairs_by_the_typed_code_and_learns_the_hosts_key() {
    let _turn = turn();
    let (host_dir, guest_dir) = (folder("typed-host"), folder("typed-guest"));
    let (address, served) = host(&host_dir, FakeLedger::default());
    let shown = pair::open(
        vec![address],
        wire::public_of(&HOST_KEY),
        introduction("pc", "pc-key"),
    )
    .unwrap();
    let typed = TypedCode::parse(&shown.typed.shown()).unwrap();
    let player = player(true);
    let pin = guest(
        address,
        Pattern::Typed,
        None,
        &typed.psk(),
        &guest_dir,
        &FakeLedger::default(),
    )
    .unwrap();
    player.join().unwrap();
    served.join().unwrap().0.unwrap();
    assert_eq!(pin.key(), Some(wire::public_of(&HOST_KEY)));
    pair::close();
}

#[test]
fn a_device_the_player_turns_away_pins_nothing_on_either_side() {
    let _turn = turn();
    let (host_dir, guest_dir) = (folder("away-host"), folder("away-guest"));
    let (address, served) = host(&host_dir, FakeLedger::default());
    let shown = pair::open(
        vec![address],
        wire::public_of(&HOST_KEY),
        introduction("pc", "pc-key"),
    )
    .unwrap();
    let player = player(false);
    let asked = guest(
        address,
        Pattern::Scanned,
        Some(&shown.scan.host),
        &shown.scan.secret,
        &guest_dir,
        &FakeLedger::default(),
    );
    assert!(
        asked
            .unwrap_err()
            .to_string()
            .contains("did not let this device pair")
    );
    player.join().unwrap();
    served.join().unwrap().0.unwrap();
    assert_eq!(
        pair::status(),
        Some(Status::Ended {
            reason: End::TurnedAway
        })
    );
    assert_eq!(pins::load(&host_dir).unwrap(), pins::Pins::default());
    assert_eq!(pins::load(&guest_dir).unwrap(), pins::Pins::default());
    pair::close();
}

#[test]
fn a_device_known_by_other_keys_never_reaches_the_player() {
    let _turn = turn();
    let (host_dir, guest_dir) = (folder("known-host"), folder("known-guest"));
    let ledger = FakeLedger {
        known: HashMap::from([(
            "phone".to_owned(),
            Some(HashSet::from(["older-key".to_owned()])),
        )]),
        ..FakeLedger::default()
    };
    let (address, served) = host(&host_dir, ledger);
    let shown = pair::open(
        vec![address],
        wire::public_of(&HOST_KEY),
        introduction("pc", "pc-key"),
    )
    .unwrap();
    let asked = guest(
        address,
        Pattern::Scanned,
        Some(&shown.scan.host),
        &shown.scan.secret,
        &guest_dir,
        &FakeLedger::default(),
    );
    assert!(asked.is_err());
    served.join().unwrap().0.unwrap();
    assert_eq!(
        pair::status(),
        Some(Status::Ended {
            reason: End::KnownDevice
        })
    );
    pair::close();
}

#[test]
fn a_device_seen_without_keys_may_pair_and_this_one_never_with_itself() {
    let _turn = turn();
    let (host_dir, guest_dir) = (folder("seen-host"), folder("seen-guest"));
    // The phone's play came in through another PC, without its keys.
    let ledger = FakeLedger {
        known: HashMap::from([("phone".to_owned(), None)]),
        ..FakeLedger::default()
    };
    let (address, served) = host(&host_dir, ledger);
    let shown = pair::open(
        vec![address],
        wire::public_of(&HOST_KEY),
        introduction("pc", "pc-key"),
    )
    .unwrap();
    let player = player(true);
    guest(
        address,
        Pattern::Scanned,
        Some(&shown.scan.host),
        &shown.scan.secret,
        &guest_dir,
        &FakeLedger::default(),
    )
    .unwrap();
    player.join().unwrap();
    served.join().unwrap().0.unwrap();

    let (address, served) = host(&host_dir, FakeLedger::default());
    let shown = pair::open(
        vec![address],
        wire::public_of(&HOST_KEY),
        introduction("phone", "pc-key"),
    )
    .unwrap();
    assert!(
        guest(
            address,
            Pattern::Scanned,
            Some(&shown.scan.host),
            &shown.scan.secret,
            &guest_dir,
            &FakeLedger::default()
        )
        .is_err()
    );
    served.join().unwrap().0.unwrap();
    assert_eq!(
        pair::status(),
        Some(Status::Ended {
            reason: End::KnownDevice
        })
    );
    pair::close();
}

#[test]
fn wrong_codes_end_the_code_after_a_few_tries() {
    let _turn = turn();
    let (host_dir, guest_dir) = (folder("tries-host"), folder("tries-guest"));
    pair::open(
        vec!["127.0.0.1:1".parse().unwrap()],
        wire::public_of(&HOST_KEY),
        introduction("pc", "pc-key"),
    )
    .unwrap();
    for _ in 0..crate::constants::PAIRING_CODE_TRIES {
        let (address, served) = host(&host_dir, FakeLedger::default());
        assert!(
            guest(
                address,
                Pattern::Typed,
                None,
                &[9; 32],
                &guest_dir,
                &FakeLedger::default()
            )
            .is_err()
        );
        assert!(served.join().unwrap().0.is_err());
    }
    assert_eq!(pair::status(), Some(Status::Ended { reason: End::Tries }));
    assert_eq!(pair::secret_for(Pattern::Typed), None);
    pair::close();
    assert_eq!(pair::status(), None);
}
