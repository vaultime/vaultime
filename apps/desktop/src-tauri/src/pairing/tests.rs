// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use super::code::{ScanCode, TypedCode};
use super::pair::{self, Codes, End, Introduction, Ledger, Status};
use super::pins::{self, Role};
use super::wire::{self, Key, Pattern};
use crate::error::Result;
use crate::integrity::ledger::{Proof, Side};
use crate::test_support::{Scratch, scratch};

const SOON: Duration = Duration::from_secs(10);
const HOST_KEY: Key = [1; 32];
const GUEST_KEY: Key = [2; 32];

thread_local! {
    /// The pairing key of the device a test thread plays.
    pub(super) static TEST_KEY: std::cell::Cell<Option<Key>> = const { std::cell::Cell::new(None) };
}

/// A ledger that knows the devices it was told about.
#[derive(Default)]
struct FakeLedger {
    known: HashMap<String, Option<HashSet<String>>>,
    trusted: Mutex<Vec<(String, HashSet<String>)>>,
    /// Held by a backup until the time given has passed.
    busy: bool,
    /// Fails to write.
    broken: bool,
    /// Signs nothing, as while the ledger's key waits.
    fails_proof: bool,
    /// Keys a merge brings for an id while the player decides, which it
    /// knows from its second read on.
    learns: Option<(String, HashSet<String>)>,
    reads: std::sync::atomic::AtomicUsize,
    /// The code of the host that reads it, which a read leaves unlocked.
    codes: Option<Arc<Codes>>,
}

impl Ledger for FakeLedger {
    fn known(&self, device_id: &str) -> Result<Option<HashSet<String>>> {
        // The ledger may wait for the database, which must hold up neither
        // the page nor the listener asking how the code goes.
        if let Some(codes) = self.codes.clone() {
            let (sent, asked) = mpsc::channel();
            thread::spawn(move || sent.send(codes.status()));
            assert!(
                asked.recv_timeout(SOON).is_ok(),
                "the code stayed locked while the ledger was read"
            );
        }
        let read = self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some((id, keys)) = &self.learns
            && read > 0
            && id == device_id
        {
            return Ok(Some(keys.clone()));
        }
        Ok(self
            .known
            .get(device_id)
            .cloned()
            .unwrap_or_default()
            .or(Some(HashSet::new())))
    }

    fn trust(&self, device_id: &str, keys: &HashSet<String>, until: Instant) -> Result<()> {
        if self.busy {
            assert!(
                until > Instant::now(),
                "the wait is bounded by the time left"
            );
            return Err(crate::error::VaultimeError::Busy(
                "a backup holds it".into(),
            ));
        }
        if self.broken {
            return Err(crate::error::VaultimeError::Database("disk full".into()));
        }
        self.trusted
            .lock()
            .unwrap()
            .push((device_id.into(), keys.clone()));
        Ok(())
    }

    fn prove(&self, side: Side, me: &Introduction, transcript: &[u8]) -> Result<Vec<Proof>> {
        if self.fails_proof {
            return Err(crate::integrity::ledger::key_waits());
        }
        crate::integrity::ledger::prove(side, &me.device_id, &me.ledger_keys, transcript)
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
        proofs: Vec::new(),
    }
}

fn folder(name: &str) -> Scratch {
    let folder = scratch(name);
    fs::create_dir_all(&*folder).unwrap();
    folder
}

/// A host with the code of `codes` that answers one dial and serves a
/// pairing with `ledger`.
fn host(
    codes: &Arc<Codes>,
    app_dir: &Scratch,
    mut ledger: FakeLedger,
) -> (SocketAddr, thread::JoinHandle<(Result<()>, FakeLedger)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let app_dir = app_dir.to_path_buf();
    ledger.codes = Some(Arc::clone(codes));
    let codes = Arc::clone(codes);
    let handle = thread::spawn(move || {
        let (mut stream, peer) = listener.accept().unwrap();
        stream.set_read_timeout(Some(SOON)).unwrap();
        let opening = wire::read_opening(&mut stream).unwrap();
        let sender = peer.ip();
        let code = codes.secret_for(opening.pattern, sender);
        let secret = code.map(|(_, secret)| secret);
        let answered = wire::answer(stream, &opening, &HOST_KEY, secret.as_ref(), |_| true);
        let served = match answered {
            Ok(channel) => pair::serve(
                &codes,
                channel,
                sender,
                &app_dir,
                &ledger,
                code.unwrap().0,
                || Ok(()),
            ),
            Err(error) => {
                codes.failed_try(sender, &error);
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
    guest_accepting(address, (pattern, host, psk), app_dir, ledger, || Ok(()))
}

/// The same, with `accept` run before the guest accepts the host.
fn guest_accepting(
    address: SocketAddr,
    (pattern, host, psk): (Pattern, Option<&Key>, &Key),
    app_dir: &std::path::Path,
    ledger: &FakeLedger,
    accept: impl FnOnce() -> Result<()>,
) -> Result<pins::Pin> {
    let stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(SOON)).unwrap();
    let opening = wire::Opening::pairing(pattern);
    let channel = wire::dial(stream, &opening, &GUEST_KEY, host, Some(psk))?;
    pair::ask(
        channel,
        &introduction("phone", "phone-key"),
        (address, None),
        app_dir,
        ledger,
        accept,
    )
}

/// Answers the first device that asks for the code of `codes` with `allow`.
fn player(codes: &Arc<Codes>, allow: bool) -> thread::JoinHandle<Option<Status>> {
    let codes = Arc::clone(codes);
    thread::spawn(move || {
        let until = Instant::now() + SOON;
        while Instant::now() < until {
            if let Some(Status::Asking { .. }) = codes.status() {
                let asked = codes.status();
                codes.answer(allow).unwrap();
                return asked;
            }
            thread::sleep(Duration::from_millis(5));
        }
        None
    })
}

#[test]
fn phone_pairs_by_scanned_code() {
    // Once the player allows it, and both sides pin and trust each other.
    let codes = Arc::new(Codes::default());
    let (host_dir, guest_dir) = (folder("pair-host"), folder("pair-guest"));
    let (address, served) = host(&codes, &host_dir, FakeLedger::default());
    let shown = codes
        .open(
            vec![address],
            wire::public_of(&HOST_KEY),
            introduction("pc", "pc-key"),
        )
        .unwrap();
    // A code that names a loopback address does not read, as codes send
    // devices only to addresses at home.
    assert!(ScanCode::parse(&shown.scan.text()).is_none());
    let code = shown.scan;
    let player = player(&codes, true);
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
            platform: "android".into(),
            unproven: false,
        })
    );
    let (served, host_ledger) = served.join().unwrap();
    served.unwrap();
    assert_eq!(
        codes.status(),
        Some(Status::Paired {
            name: "phone name".into()
        })
    );
    assert_eq!((pin.role, pin.device_id.as_str()), (Role::Host, "pc"));
    assert_eq!(pin.key(), Some(wire::public_of(&HOST_KEY)));
    // Where it dialed, without the port, which each answer names.
    assert_eq!(pin.addresses, [address.ip().to_string()]);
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
    assert_eq!(codes.secret_for(Pattern::Scanned, address.ip()), None);
}

/// Pairs a guest the player lets in with a host whose `ledger` fails to
/// trust it, and checks that neither side pinned the other.
fn pair_failing_on(
    codes: &Arc<Codes>,
    name: &str,
    ledger: FakeLedger,
) -> (Result<()>, Result<pins::Pin>) {
    let (host_dir, guest_dir) = (
        folder(&format!("{name}-host")),
        folder(&format!("{name}-guest")),
    );
    let (address, served) = host(codes, &host_dir, ledger);
    let shown = codes
        .open(
            vec![address],
            wire::public_of(&HOST_KEY),
            introduction("pc", "pc-key"),
        )
        .unwrap();
    let code = shown.scan;
    let player = player(codes, true);
    let guest_ledger = FakeLedger::default();
    let joined = guest(
        address,
        Pattern::Scanned,
        Some(&code.host),
        &code.secret,
        &guest_dir,
        &guest_ledger,
    );
    player.join().unwrap();
    let (served, _) = served.join().unwrap();
    assert_eq!(pins::load(&host_dir).unwrap().guests().count(), 0);
    assert_eq!(pins::load(&guest_dir).unwrap().hosts().count(), 0);
    assert!(guest_ledger.trusted.lock().unwrap().is_empty());
    (served, joined)
}

#[test]
fn busy_ledger_fails_before_pinning() {
    let codes = Arc::new(Codes::default());
    let busy = FakeLedger {
        busy: true,
        ..FakeLedger::default()
    };
    let (served, joined) = pair_failing_on(&codes, "busy", busy);

    assert!(matches!(served, Err(crate::error::VaultimeError::Busy(_))));
    assert_eq!(codes.status(), Some(Status::Ended { reason: End::Busy }));
    let Err(error) = joined else {
        panic!("the guest pairs not");
    };
    assert!(error.user_message().contains("busy"), "{error}");
}

#[test]
fn failing_ledger_not_called_busy() {
    // A ledger that fails ends the pairing.
    let codes = Arc::new(Codes::default());
    let broken = FakeLedger {
        broken: true,
        ..FakeLedger::default()
    };
    let (served, joined) = pair_failing_on(&codes, "broken", broken);

    assert!(matches!(
        served,
        Err(crate::error::VaultimeError::Database(_))
    ));
    // The page says what failed here, never that the device went.
    assert_eq!(
        codes.status(),
        Some(Status::Failed {
            message: "Disk full".into()
        })
    );
    let Err(error) = joined else {
        panic!("the guest pairs not");
    };
    assert!(matches!(error, crate::error::VaultimeError::Invalid(_)));
    assert!(!error.user_message().contains("busy"), "{error}");
}

#[test]
fn ledger_wait_ends_at_deadline() {
    // A pairing waits for a held ledger only until its time runs out.
    let db = crate::db::connection::Database::open_in_memory().unwrap();
    let keys = HashSet::from([crate::hex::encode(&[3; 32])]);
    let held = crate::backup::ledger_moves(&db);
    let asked = Instant::now();
    let soon = asked + Duration::from_millis(100);
    let waited = Ledger::trust(&db, "phone", &keys, soon);
    assert!(matches!(waited, Err(crate::error::VaultimeError::Busy(_))));
    assert!(asked.elapsed() >= Duration::from_millis(100));
    drop(held);
    Ledger::trust(&db, "phone", &keys, Instant::now() + SOON).unwrap();
}

#[test]
fn own_failure_reaches_guest() {
    // A proof that fails, before the welcome, and a pin that does not
    // write, after the guest accepted.
    for (name, fails_proof) in [("own-proof", true), ("own-pin", false)] {
        let codes = Arc::new(Codes::default());
        let (host_dir, guest_dir) = (
            folder(&format!("{name}-host")),
            folder(&format!("{name}-guest")),
        );
        if !fails_proof {
            fs::create_dir(host_dir.join(format!("{}.new", pins::PINS_FILE))).unwrap();
        }
        let ledger = FakeLedger {
            fails_proof,
            ..FakeLedger::default()
        };
        let (address, served) = host(&codes, &host_dir, ledger);
        let shown = codes
            .open(
                vec![address],
                wire::public_of(&HOST_KEY),
                introduction("pc", "pc-key"),
            )
            .unwrap();
        let player = player(&codes, true);
        let joined = guest(
            address,
            Pattern::Scanned,
            Some(&shown.scan.host),
            &shown.scan.secret,
            &guest_dir,
            &FakeLedger::default(),
        );
        let said = joined.unwrap_err().user_message();
        assert_eq!(said, pair::FAILED_THERE, "{name}");
        player.join().unwrap();
        assert!(served.join().unwrap().0.is_err());
        assert!(
            matches!(codes.status(), Some(Status::Failed { .. })),
            "{name}"
        );
        assert_eq!(pins::load(&guest_dir).unwrap().hosts().count(), 0);
    }
}

#[test]
fn pc_pairs_by_typed_code() {
    // The guest learns the host's key from the handshake alone.
    let codes = Arc::new(Codes::default());
    let (host_dir, guest_dir) = (folder("typed-host"), folder("typed-guest"));
    let (address, served) = host(&codes, &host_dir, FakeLedger::default());
    let shown = codes
        .open(
            vec![address],
            wire::public_of(&HOST_KEY),
            introduction("pc", "pc-key"),
        )
        .unwrap();
    let typed = TypedCode::parse(&shown.typed.shown()).unwrap();
    let player = player(&codes, true);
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
}

#[test]
fn turned_away_device_pins_nothing() {
    // Neither the host nor the guest keeps a pin.
    let codes = Arc::new(Codes::default());
    let (host_dir, guest_dir) = (folder("away-host"), folder("away-guest"));
    let (address, served) = host(&codes, &host_dir, FakeLedger::default());
    let shown = codes
        .open(
            vec![address],
            wire::public_of(&HOST_KEY),
            introduction("pc", "pc-key"),
        )
        .unwrap();
    let player = player(&codes, false);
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
        codes.status(),
        Some(Status::Ended {
            reason: End::TurnedAway
        })
    );
    assert_eq!(pins::load(&host_dir).unwrap(), pins::Pins::default());
    assert_eq!(pins::load(&guest_dir).unwrap(), pins::Pins::default());
}

/// What a pairing of the guest "phone" came to.
struct Claimed {
    /// What the player saw, none when it was never asked.
    asked: Option<Status>,
    served: Result<()>,
    joined: Result<pins::Pin>,
    host: FakeLedger,
    guest: FakeLedger,
}

/// Pairs the guest "phone" with a host whose ledger trusts `known` for it,
/// where `pinned` already pinned another device as "phone", while the guest
/// trusts `known_host` for the host. The player lets it in when asked.
fn pair_claiming(
    codes: &Arc<Codes>,
    name: &str,
    known: &[&str],
    pinned: bool,
    known_host: &[&str],
) -> Claimed {
    let keys = |keys: &[&str]| Some(keys.iter().map(|key| (*key).to_owned()).collect());
    let (host_dir, guest_dir) = (
        folder(&format!("{name}-host")),
        folder(&format!("{name}-guest")),
    );
    if pinned {
        pins::update(&host_dir, |pins| {
            pins.pin(pins::Pin {
                role: Role::Guest,
                device_id: "phone".into(),
                name: "Another phone".into(),
                platform: "android".into(),
                key: pins::key_text(&[9; 32]),
                addresses: Vec::new(),
                paired_at: "2026-12-03T01:00:00Z".into(),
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
    let host_ledger = FakeLedger {
        known: HashMap::from([("phone".to_owned(), keys(known))]),
        ..FakeLedger::default()
    };
    let (address, served) = host(codes, &host_dir, host_ledger);
    let shown = codes
        .open(
            vec![address],
            wire::public_of(&HOST_KEY),
            introduction("pc", "pc-key"),
        )
        .unwrap();
    let watching = thread::spawn({
        let codes = Arc::clone(codes);
        move || {
            let until = Instant::now() + SOON;
            while Instant::now() < until {
                match codes.status() {
                    Some(asked @ Status::Asking { .. }) => {
                        codes.answer(true).unwrap();
                        return Some(asked);
                    }
                    Some(Status::Ended { .. }) => return None,
                    _ => thread::sleep(Duration::from_millis(5)),
                }
            }
            None
        }
    });
    let guest_ledger = FakeLedger {
        known: HashMap::from([("pc".to_owned(), keys(known_host))]),
        ..FakeLedger::default()
    };
    let joined = guest(
        address,
        Pattern::Scanned,
        Some(&shown.scan.host),
        &shown.scan.secret,
        &guest_dir,
        &guest_ledger,
    );
    let (served, host_ledger) = served.join().unwrap();
    Claimed {
        asked: watching.join().unwrap(),
        served,
        joined,
        host: host_ledger,
        guest: guest_ledger,
    }
}

#[test]
fn unproven_id_only_claims() {
    let codes = Arc::new(Codes::default());
    // It knows the public keys the phone uses, which every backup names.
    let claimed = pair_claiming(&codes, "unproven", &["older-key"], false, &["older-pc-key"]);
    assert_eq!(
        claimed.asked,
        Some(Status::Asking {
            name: "phone name".into(),
            platform: "android".into(),
            unproven: true,
        })
    );
    claimed.served.unwrap();
    claimed.joined.unwrap();
    // Each side pinned the other, while the keys wait for the player.
    assert!(claimed.host.trusted.lock().unwrap().is_empty());
    assert!(claimed.guest.trusted.lock().unwrap().is_empty());
    codes.close();

    // It never takes the place of the phone paired here.
    let claimed = pair_claiming(&codes, "unproven-pinned", &["older-key"], true, &[]);
    assert_eq!(claimed.asked, None);
    claimed.served.unwrap();
    assert!(claimed.joined.is_err());
    assert_eq!(
        codes.status(),
        Some(Status::Ended {
            reason: End::KnownDevice
        })
    );
}

#[test]
fn known_host_needs_forget() {
    let codes = Arc::new(Codes::default());
    let (host_dir, guest_dir) = (folder("known-host-host"), folder("known-host-guest"));
    // The guest paired with the computer before its store lost its keys.
    pins::update(&guest_dir, |pins| {
        pins.pin(pins::Pin {
            role: Role::Host,
            ..guest_pin("pc")
        });
    })
    .unwrap();
    let (address, served) = host(&codes, &host_dir, FakeLedger::default());
    let shown = codes
        .open(
            vec![address],
            wire::public_of(&HOST_KEY),
            introduction("pc", "pc-key"),
        )
        .unwrap();
    let player = player(&codes, true);
    let older = HashSet::from(["older-pc-key".to_owned()]);
    let guest_ledger = FakeLedger {
        known: HashMap::from([("pc".to_owned(), Some(older))]),
        ..FakeLedger::default()
    };
    let joined = guest(
        address,
        Pattern::Scanned,
        Some(&shown.scan.host),
        &shown.scan.secret,
        &guest_dir,
        &guest_ledger,
    );
    // It says how to let go of the pairing that holds the old key.
    assert!(joined.unwrap_err().user_message().contains("Forget now"));
    player.join().unwrap();
    served.join().unwrap().0.unwrap();
    assert_eq!(
        codes.status(),
        Some(Status::Ended {
            reason: End::KnownDevice
        })
    );
}

#[test]
fn trusted_signature_proves_id() {
    let codes = Arc::new(Codes::default());
    let phone = crate::integrity::ledger::test_pc("phone");
    crate::integrity::ledger::act_as(Some(&phone));
    let key = crate::hex::encode(phone.0.verifying_key().as_bytes());
    // Also in place of the pin of a phone it was before a new install.
    let claimed = pair_claiming(&codes, "proven", &[&key], true, &[]);
    crate::integrity::ledger::act_as(None);
    assert!(matches!(
        claimed.asked,
        Some(Status::Asking {
            unproven: false,
            ..
        })
    ));
    claimed.served.unwrap();
    claimed.joined.unwrap();
    assert_eq!(
        *claimed.host.trusted.lock().unwrap(),
        [("phone".to_owned(), HashSet::from(["phone-key".to_owned()]))]
    );
}

#[test]
fn claim_weighed_again_before_trust() {
    let codes = Arc::new(Codes::default());
    let (host_dir, guest_dir) = (folder("reweigh-host"), folder("reweigh-guest"));
    let ledger = FakeLedger {
        learns: Some(("phone".to_owned(), HashSet::from(["older-key".to_owned()]))),
        ..FakeLedger::default()
    };
    let (address, served) = host(&codes, &host_dir, ledger);
    let shown = codes
        .open(
            vec![address],
            wire::public_of(&HOST_KEY),
            introduction("pc", "pc-key"),
        )
        .unwrap();
    let player = player(&codes, true);
    guest(
        address,
        Pattern::Scanned,
        Some(&shown.scan.host),
        &shown.scan.secret,
        &guest_dir,
        &FakeLedger::default(),
    )
    .unwrap();
    // Nothing was known of it when the player was asked.
    assert!(matches!(
        player.join().unwrap(),
        Some(Status::Asking {
            unproven: false,
            ..
        })
    ));
    let (served, host_ledger) = served.join().unwrap();
    served.unwrap();
    // It cannot sign with the keys that came in meanwhile, so it pairs
    // with its keys left for the player.
    assert!(host_ledger.trusted.lock().unwrap().is_empty());
    let pins = pins::load(&host_dir).unwrap();
    assert!(pins.guest_with(&wire::public_of(&GUEST_KEY)).is_some());
}

#[test]
fn seen_keyless_device_may_pair() {
    // A device never pairs with one that claims its own id.
    let codes = Arc::new(Codes::default());
    let (host_dir, guest_dir) = (folder("seen-host"), folder("seen-guest"));
    // The phone's play came in through another PC, without its keys.
    let ledger = FakeLedger {
        known: HashMap::from([("phone".to_owned(), None)]),
        ..FakeLedger::default()
    };
    let (address, served) = host(&codes, &host_dir, ledger);
    let shown = codes
        .open(
            vec![address],
            wire::public_of(&HOST_KEY),
            introduction("pc", "pc-key"),
        )
        .unwrap();
    let player = player(&codes, true);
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

    let (address, served) = host(&codes, &host_dir, FakeLedger::default());
    let shown = codes
        .open(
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
        codes.status(),
        Some(Status::Ended {
            reason: End::KnownDevice
        })
    );
}

#[test]
fn wrong_codes_shut_sender_out() {
    let codes = Arc::new(Codes::default());
    let (host_dir, guest_dir) = (folder("tries-host"), folder("tries-guest"));
    let shown = codes
        .open(
            vec!["127.0.0.1:1".parse().unwrap()],
            wire::public_of(&HOST_KEY),
            introduction("pc", "pc-key"),
        )
        .unwrap();
    let loopback = std::net::Ipv4Addr::LOCALHOST.into();
    for _ in 0..crate::constants::PAIRING_CODE_TRIES {
        let (address, served) = host(&codes, &host_dir, FakeLedger::default());
        // A wrong code, or junk, which the host cannot tell apart.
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
    assert_eq!(codes.status(), Some(Status::Open));
    assert_eq!(codes.secret_for(Pattern::Typed, loopback), None);
    // Even with the right code, that address tries no more.
    let (address, served) = host(&codes, &host_dir, FakeLedger::default());
    let typed = TypedCode::parse(&shown.typed.shown()).unwrap();
    assert!(
        guest(
            address,
            Pattern::Typed,
            None,
            &typed.psk(),
            &guest_dir,
            &FakeLedger::default()
        )
        .is_err()
    );
    assert!(served.join().unwrap().0.is_err());
    // Every other device still pairs with it.
    let other = std::net::Ipv4Addr::new(192, 168, 1, 31).into();
    assert_eq!(
        codes
            .secret_for(Pattern::Typed, other)
            .map(|(_, secret)| secret),
        Some(typed.psk())
    );
    codes.close();
    assert_eq!(codes.status(), None);
}

#[test]
fn logs_name_no_device() {
    let (pc, phone) = (super::log_name("DESKTOP-4KQ2"), super::log_name("pixel-8"));
    assert_eq!(pc, super::log_name("DESKTOP-4KQ2"));
    assert_ne!(pc, phone);
    for (name, id) in [(&pc, "DESKTOP-4KQ2"), (&phone, "pixel-8")] {
        assert!(!name.contains(id), "{name}");
        assert!(name.starts_with("device "), "{name}");
    }
}

#[test]
fn background_never_makes_pairing_key() {
    // Nor does it ask a locked store for one.
    use super::{KeyTrouble, Reading, forget_key, own_key};
    use crate::secure_storage;
    // The store of this thread is empty, as after a reset of the keyring.
    assert!(matches!(
        own_key(Reading::Background),
        Err(KeyTrouble::Missing)
    ));
    assert!(matches!(own_key(Reading::Player), Err(KeyTrouble::Missing)));
    assert_eq!(secure_storage::load_pairing_key().unwrap(), None);
    // Only pairing makes one, which every reading finds then.
    let made = own_key(Reading::Pairing).unwrap();
    forget_key();
    assert_eq!(own_key(Reading::Background).unwrap(), made);
    // In a new run, a keyring the player did not unlock keeps it from the
    // background, while the player's own action may ask for it, and the
    // key read then serves the background for the rest of the run.
    forget_key();
    secure_storage::lock_quietly(true);
    assert!(matches!(
        own_key(Reading::Background),
        Err(KeyTrouble::Locked)
    ));
    assert_eq!(own_key(Reading::Player).unwrap(), made);
    assert_eq!(own_key(Reading::Background).unwrap(), made);
    secure_storage::lock_quietly(false);
    forget_key();
}

/// A guest pinned as pairing would.
fn guest_pin(device_id: &str) -> pins::Pin {
    pins::Pin {
        role: Role::Guest,
        device_id: device_id.into(),
        name: "Pixel".into(),
        platform: "android".into(),
        key: pins::key_text(&[7; 32]),
        addresses: Vec::new(),
        paired_at: "2026-12-03T01:00:00Z".into(),
        last_sync: None,
        last_error: None,
        waiting: None,
        networks: Vec::new(),
        locked: false,
        removal: None,
    }
}

#[test]
fn new_key_ends_old_pairings() {
    // Made anew after the store lost the old one, it is noted in the pins.
    use super::{KEY_MISSING, Reading, own_key_noted};
    let dir = scratch("own-noted");
    fs::create_dir_all(&*dir).unwrap();
    TEST_KEY.set(Some(HOST_KEY));
    own_key_noted(&dir, Reading::Pairing).unwrap();
    assert_eq!(
        pins::load(&dir).unwrap().own_key(),
        Some(wire::public_of(&HOST_KEY))
    );
    pins::update(&dir, |pins| pins.pin(guest_pin("phone"))).unwrap();
    // Read again unchanged, it changes nothing.
    own_key_noted(&dir, Reading::Background).unwrap();
    assert_eq!(pins::load(&dir).unwrap().devices[0].last_error, None);
    // A key made after the store lost the old one is no pairing's.
    TEST_KEY.set(Some(GUEST_KEY));
    own_key_noted(&dir, Reading::Pairing).unwrap();
    let pins = pins::load(&dir).unwrap();
    assert_eq!(pins.own_key(), Some(wire::public_of(&GUEST_KEY)));
    assert_eq!(pins.devices[0].last_error.as_deref(), Some(KEY_MISSING));
    TEST_KEY.set(None);
}

#[test]
fn unlock_clears_locked_pin_notes() {
    // It reads the key as the player and keeps other errors.
    use super::{KEY_LOCKED, KeyTrouble, Reading, forget_key, own_key, unlock};
    use crate::secure_storage;
    let dir = scratch("unlock");
    fs::create_dir_all(&*dir).unwrap();
    let made = own_key(Reading::Pairing).unwrap();
    let mut locked = guest_pin("phone");
    locked.last_error = Some(KEY_LOCKED.into());
    locked.locked = true;
    let mut failed = guest_pin("tablet");
    failed.key = pins::key_text(&[8; 32]);
    failed.last_error = Some("The other device stopped answering.".into());
    pins::update(&dir, |pins| {
        pins.pin(locked);
        pins.pin(failed);
    })
    .unwrap();
    // A new run whose store stays locked to the background.
    forget_key();
    secure_storage::lock_quietly(true);
    assert!(matches!(
        own_key(Reading::Background),
        Err(KeyTrouble::Locked)
    ));
    unlock(&dir).unwrap();
    // The key read then serves the syncs in the background.
    assert_eq!(own_key(Reading::Background).unwrap(), made);
    secure_storage::lock_quietly(false);
    forget_key();
    let pins = pins::load(&dir).unwrap();
    assert_eq!(pins.own_key(), Some(wire::public_of(&made)));
    let notes: Vec<_> = pins
        .devices
        .iter()
        .map(|pin| (pin.locked, pin.last_error.as_deref()))
        .collect();
    assert_eq!(
        notes,
        [
            (false, None),
            (false, Some("The other device stopped answering."))
        ]
    );
}

#[test]
fn pairs_only_from_reachable_home() {
    // From a network at home it can look in again, not through a VPN.
    use std::net::Ipv4Addr;

    use super::device::reachable_from_home;
    use super::net::HomeNet;
    use super::pins::KnownNet;
    let home = HomeNet {
        address: Ipv4Addr::new(192, 168, 1, 30),
        prefix: 24,
        router: None,
    };
    let addresses = ["192.168.1.20:52417".to_owned(), "10.0.0.5:52417".to_owned()];
    let at_home = |_: SocketAddr| Some(home.address);
    let reachable = reachable_from_home(&addresses, &[home], at_home).unwrap();
    assert_eq!(reachable.len(), 2);
    assert!(reachable.iter().all(|(_, net)| *net == KnownNet::of(&home)));
    // Through a VPN that takes the way to one of them, only the other.
    let through = |to: SocketAddr| match to.ip() {
        std::net::IpAddr::V4(ip) if ip.octets()[0] == 10 => Some(Ipv4Addr::new(10, 8, 0, 2)),
        _ => Some(home.address),
    };
    let reachable = reachable_from_home(&addresses, &[home], through).unwrap();
    assert_eq!(reachable[0].0, addresses[0].parse().unwrap());
    assert_eq!(reachable.len(), 1);
    // Through one that takes every way, or in no network at home, none.
    let away = |_: SocketAddr| Some(Ipv4Addr::new(10, 8, 0, 2));
    let refused = reachable_from_home(&addresses, &[home], away).unwrap_err();
    assert!(refused.user_message().contains("VPN"), "{refused}");
    let refused = reachable_from_home(&addresses, &[], at_home).unwrap_err();
    assert!(
        refused.user_message().contains("no network at home"),
        "{refused}"
    );
}

/// Opens a code on a host that serves one pairing in `host_dir` and lets a
/// guest in `guest_dir` dial it, the player answering yes, with `accept`
/// run before the guest accepts. Hands back how each side ended.
fn pair_deciding(
    codes: &Arc<Codes>,
    host_dir: &Scratch,
    guest_dir: &std::path::Path,
    accept: impl FnOnce() -> Result<()>,
) -> (Result<()>, Result<pins::Pin>) {
    let (address, served) = host(codes, host_dir, FakeLedger::default());
    let shown = codes
        .open(
            vec![address],
            wire::public_of(&HOST_KEY),
            introduction("pc", "pc-key"),
        )
        .unwrap();
    let player = thread::spawn({
        let codes = Arc::clone(codes);
        move || {
            let until = Instant::now() + SOON;
            while Instant::now() < until {
                if let Some(Status::Asking { .. }) = codes.status() {
                    codes.answer(true).unwrap();
                    // The first answer stands.
                    assert!(codes.answer(false).is_err());
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
            panic!("the player was never asked");
        }
    });
    let joined = guest_accepting(
        address,
        (Pattern::Scanned, Some(&shown.scan.host), &shown.scan.secret),
        guest_dir,
        &FakeLedger::default(),
        accept,
    );
    player.join().unwrap();
    (served.join().unwrap().0, joined)
}

#[test]
fn first_answer_stands() {
    let codes = Arc::new(Codes::default());
    let (host_dir, guest_dir) = (folder("decided-host"), folder("decided-guest"));
    let (served, joined) = pair_deciding(&codes, &host_dir, &guest_dir, || {
        assert!(matches!(codes.status(), Some(Status::Welcoming { .. })));
        Ok(())
    });
    served.unwrap();
    joined.unwrap();
    assert!(matches!(codes.status(), Some(Status::Paired { .. })));
}

#[test]
fn close_or_cancel_pairs_neither() {
    let codes = Arc::new(Codes::default());
    for (name, cancels) in [("closed", false), ("cancelled", true)] {
        let (host_dir, guest_dir) = (
            folder(&format!("{name}-host")),
            folder(&format!("{name}-guest")),
        );
        let (served, joined) = pair_deciding(&codes, &host_dir, &guest_dir, || {
            if cancels {
                return Err(crate::error::VaultimeError::Invalid("cancelled".into()));
            }
            // The player closes the dialog while the device pairs.
            codes.close();
            Ok(())
        });
        assert!(served.is_err() && joined.is_err(), "{name}");
        assert_eq!(pins::load(&host_dir).unwrap().guests().count(), 0);
        assert_eq!(pins::load(&guest_dir).unwrap().hosts().count(), 0);
        if cancels {
            assert_eq!(codes.status(), Some(Status::Ended { reason: End::Lost }));
        } else {
            assert_eq!(codes.status(), None);
        }
        codes.close();
    }
}

#[test]
fn unconfirmed_pin_taken_back() {
    let codes = Arc::new(Codes::default());
    let host_dir = folder("unconfirmed-host");
    // The guest paired before, and this pairing would replace that pin.
    let before = pins::update(&host_dir, |pins| {
        let mut pin = guest_pin("phone");
        pin.key = pins::key_text(&wire::public_of(&GUEST_KEY));
        pins.pin(pin.clone());
        pin
    })
    .unwrap();
    // A guest that cannot keep its pin sends no confirmation.
    let guest_dir = folder("unconfirmed-guest");
    let blocked = guest_dir.join(pins::PINS_FILE);
    let (served, joined) = pair_deciding(&codes, &host_dir, &guest_dir, || {
        fs::create_dir(&blocked).unwrap();
        Ok(())
    });
    assert!(served.is_err() && joined.is_err());
    assert_eq!(codes.status(), Some(Status::Ended { reason: End::Lost }));
    let kept: Vec<_> = pins::load(&host_dir).unwrap().guests().cloned().collect();
    assert_eq!(kept, [before]);
}

#[test]
fn busy_guest_ledger_still_confirms() {
    let codes = Arc::new(Codes::default());
    let (host_dir, guest_dir) = (folder("busy-guest-host"), folder("busy-guest-guest"));
    let (address, served) = host(&codes, &host_dir, FakeLedger::default());
    let shown = codes
        .open(
            vec![address],
            wire::public_of(&HOST_KEY),
            introduction("pc", "pc-key"),
        )
        .unwrap();
    let player = player(&codes, true);
    // A backup holds the guest's ledger longer than the host waits for the
    // confirmation, which comes first.
    let busy = FakeLedger {
        busy: true,
        ..FakeLedger::default()
    };
    let pin = guest(
        address,
        Pattern::Scanned,
        Some(&shown.scan.host),
        &shown.scan.secret,
        &guest_dir,
        &busy,
    )
    .unwrap();
    player.join().unwrap();
    served.join().unwrap().0.unwrap();
    assert_eq!(pin.device_id, "pc");
    assert_eq!(pins::load(&host_dir).unwrap().guests().count(), 1);
    assert_eq!(pins::load(&guest_dir).unwrap().hosts().count(), 1);
    assert!(busy.trusted.lock().unwrap().is_empty());
}
