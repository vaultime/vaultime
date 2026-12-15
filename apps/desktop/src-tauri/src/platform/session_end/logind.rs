// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! logind's delay lock on the system bus, which holds a shutdown or a
//! reboot up to its `InhibitDelayMaxSec`, 5 seconds unless set otherwise,
//! while Vaultime closes the running sessions. `PrepareForShutdown(true)`
//! comes as the shutdown begins, before systemd's SIGTERM, and Vaultime
//! lets go of the lock once the sessions are closed. A `false` after it
//! tells that the shutdown did not happen, and Vaultime takes a new lock
//! and tracks on. It covers every shutdown through logind, from any
//! desktop, Sway, Hyprland and niri included, and from Game Mode.
//! A delay lock never blocks: logind goes ahead once the time is up, and
//! only a signal of the owner of logind's name counts. A logind that
//! leaves the bus takes its locks along, so Vaultime takes a new one from
//! the logind that starts after it.

use std::sync::Arc;

use log::{info, warn};
use zbus::MatchRule;
use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;
use zbus::names::{BusName, OwnedUniqueName, WellKnownName};
use zbus::zvariant::OwnedFd;

use super::Shutdown;

/// logind's name on the system bus, and its manager.
const LOGIND: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
/// The bus itself, which tells when a name changes hands.
const BUS: &str = "org.freedesktop.DBus";
/// What the lock holds, and how: a shutdown or a reboot, for a while only.
const WHAT: &str = "shutdown";
const MODE: &str = "delay";
/// Who holds it and why, as `systemd-inhibit --list` shows it.
const WHO: &str = "Vaultime";
const WHY: &str = "Closes the running play sessions";

/// Why Vaultime does not hear logind.
#[derive(Debug)]
pub(super) enum Refused {
    /// None runs on the bus.
    NotServed,
    /// It runs, but the signal does not reach Vaultime.
    Failed(zbus::Error),
}

/// Holds a delay lock of the logind on `bus` and closes the running
/// sessions through `shutdown` as a shutdown begins, also with a logind
/// that started again, until the bus goes.
pub(super) fn listen(bus: &Connection, shutdown: &Arc<dyn Shutdown>) -> Result<(), Refused> {
    let dbus = DBusProxy::new(bus).map_err(Refused::Failed)?;
    // Before the owner is asked, so no handover goes unseen.
    let mut messages = MessageIterator::from(bus);
    dbus.add_match_rule(handovers().map_err(Refused::Failed)?)
        .map_err(|error| Refused::Failed(error.into()))?;
    let logind = BusName::WellKnown(WellKnownName::from_static_str_unchecked(LOGIND));
    let mut owner = match dbus.get_name_owner(logind) {
        Ok(owner) => owner,
        Err(zbus::fdo::Error::NameHasNoOwner(_)) => return Err(Refused::NotServed),
        Err(error) => return Err(Refused::Failed(error.into())),
    };
    loop {
        // Before the lock, so no shutdown begins unseen while it is held.
        let rule = shutdowns_of(&owner).map_err(Refused::Failed)?;
        dbus.add_match_rule(rule.clone())
            .map_err(|error| Refused::Failed(error.into()))?;
        let lock = take_lock(bus, &owner);
        if lock.is_some() {
            info!("logind holds a shutdown while Vaultime closes the running sessions");
        }
        let Some(next) = follow_shutdowns(bus, &mut messages, &owner, lock, shutdown) else {
            return Ok(());
        };
        if let Err(error) = dbus.remove_match_rule(rule) {
            warn!("the rule for the logind that left stays: {error}");
        }
        owner = next;
    }
}

/// The rule for logind's shutdowns, from `owner`.
fn shutdowns_of(owner: &OwnedUniqueName) -> zbus::Result<MatchRule<'static>> {
    Ok(MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(owner.to_string())?
        .path(MANAGER_PATH)?
        .interface(MANAGER)?
        .member("PrepareForShutdown")?
        .build())
}

/// The rule for logind's name changing hands.
fn handovers() -> zbus::Result<MatchRule<'static>> {
    Ok(MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BUS)?
        .interface(BUS)?
        .member("NameOwnerChanged")?
        .arg(0, LOGIND)?
        .build())
}

/// A delay lock of `owner`, held until it drops, or none where logind
/// refused it, as one that lets the user hold no shutdown. The sessions
/// still close as a shutdown begins then, only logind does not wait.
fn take_lock(bus: &Connection, owner: &OwnedUniqueName) -> Option<OwnedFd> {
    let lock = bus
        .call_method(
            Some(owner.as_str()),
            MANAGER_PATH,
            Some(MANAGER),
            "Inhibit",
            &(WHAT, WHO, WHY, MODE),
        )
        .and_then(|reply| reply.body().deserialize::<OwnedFd>());
    match lock {
        Ok(lock) => Some(lock),
        Err(error) => {
            warn!("logind holds no shutdown for Vaultime: {error}");
            None
        }
    }
}

/// Follows the shutdowns among `messages` that `owner` tells of, holding
/// `lock` between them, until logind leaves the bus. Returns the logind
/// that takes its name after, or None once the bus went.
fn follow_shutdowns(
    bus: &Connection,
    messages: &mut MessageIterator,
    owner: &OwnedUniqueName,
    mut lock: Option<OwnedFd>,
    shutdown: &Arc<dyn Shutdown>,
) -> Option<OwnedUniqueName> {
    let mut closed = false;
    let mut left = false;
    for message in messages {
        let Ok(message) = message else {
            continue;
        };
        if message.message_type() != Type::Signal {
            continue;
        }
        let header = message.header();
        let sender = header.sender().map(|sender| sender.as_str().to_owned());
        let member = header.member().map(|member| member.as_str().to_owned());
        if sender.as_deref() == Some(BUS) && member.as_deref() == Some("NameOwnerChanged") {
            let Ok((name, old, new)) = message.body().deserialize::<(String, String, String)>()
            else {
                continue;
            };
            if name != LOGIND {
                continue;
            }
            if old == owner.as_str() {
                info!("logind left the system bus, so Vaultime waits for the next");
                drop(lock.take());
                left = true;
            }
            if left && let Ok(next) = OwnedUniqueName::try_from(new) {
                info!("logind started again");
                return Some(next);
            }
            continue;
        }
        if left {
            continue;
        }
        let from_logind = sender.as_deref() == Some(owner.as_str())
            && header
                .path()
                .is_some_and(|path| path.as_str() == MANAGER_PATH)
            && header
                .interface()
                .is_some_and(|interface| interface.as_str() == MANAGER)
            && member.as_deref() == Some("PrepareForShutdown");
        if !from_logind {
            continue;
        }
        match message.body().deserialize::<bool>() {
            Ok(true) if !closed => {
                info!("the system shuts down, so the running sessions close");
                shutdown.close();
                closed = true;
                drop(lock.take());
            }
            Ok(false) if closed => {
                info!("the shutdown did not happen, so tracking goes on");
                lock = take_lock(bus, owner);
                shutdown.go_on();
                closed = false;
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::io::{ErrorKind, Read};
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::platform::session_end::tests::Recorded;
    use crate::test_support::Bus;

    /// How long a test waits for what it expects.
    const WAIT: Duration = Duration::from_secs(5);
    /// How long a test looks whether a lock is still held.
    const STILL_HELD: Duration = Duration::from_millis(50);

    /// A lock the fake logind handed out, with what it was asked for.
    struct Taken {
        asked: (String, String, String, String),
        /// The other end of the lock, which reads its end once Vaultime
        /// let go of every copy.
        end: UnixStream,
    }

    impl Taken {
        /// Whether Vaultime still holds the lock.
        fn held(&mut self, limit: Duration) -> bool {
            self.end.set_read_timeout(Some(limit)).unwrap();
            let mut byte = [0_u8; 1];
            match self.end.read(&mut byte) {
                Ok(0) => false,
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    true
                }
                other => panic!("the lock carried {other:?}"),
            }
        }

        /// Waits up to `WAIT` for Vaultime to let go of the lock. Returns
        /// when it did.
        fn released(&mut self) -> Instant {
            assert!(!self.held(WAIT), "the lock was let go of");
            Instant::now()
        }
    }

    struct FakeManager {
        locks: Sender<Taken>,
    }

    #[zbus::interface(name = "org.freedesktop.login1.Manager")]
    impl FakeManager {
        fn inhibit(
            &self,
            what: String,
            who: String,
            why: String,
            mode: String,
        ) -> zbus::fdo::Result<OwnedFd> {
            let (end, lock) =
                UnixStream::pair().map_err(|error| zbus::fdo::Error::Failed(error.to_string()))?;
            let _ = self.locks.send(Taken {
                asked: (what, who, why, mode),
                end,
            });
            Ok(OwnedFd::from(std::os::fd::OwnedFd::from(lock)))
        }
    }

    /// A logind of the test's own, with the locks it handed out.
    struct FakeLogind {
        connection: Connection,
        locks: Receiver<Taken>,
    }

    impl FakeLogind {
        fn serve(bus: &Bus) -> Self {
            let (locks_in, locks) = mpsc::channel();
            let connection = zbus::blocking::connection::Builder::address(bus.address())
                .unwrap()
                .name(LOGIND)
                .unwrap()
                .serve_at(MANAGER_PATH, FakeManager { locks: locks_in })
                .unwrap()
                .build()
                .unwrap();
            Self { connection, locks }
        }

        fn lock(&self) -> Taken {
            self.locks.recv_timeout(WAIT).expect("a lock")
        }

        fn prepare(&self, start: bool) {
            prepare_from(&self.connection, start);
        }
    }

    fn prepare_from(connection: &Connection, start: bool) {
        connection
            .emit_signal(
                None::<&str>,
                MANAGER_PATH,
                MANAGER,
                "PrepareForShutdown",
                &(start,),
            )
            .unwrap();
    }

    /// Vaultime following the shutdowns on `bus` as `recorded`, until the
    /// bus goes.
    fn following(bus: &Bus, recorded: &Arc<Recorded>) -> JoinHandle<()> {
        let connection = bus.connect();
        let shutdown: Arc<dyn Shutdown> = Arc::clone(recorded) as Arc<dyn Shutdown>;
        thread::spawn(move || listen(&connection, &shutdown).unwrap())
    }

    #[test]
    fn shutdown_waits_for_close() {
        let bus = Bus::start();
        let logind = FakeLogind::serve(&bus);
        let recorded = Arc::new(Recorded::default());
        let listener = following(&bus, &recorded);
        let mut lock = logind.lock();
        assert_eq!(
            lock.asked,
            (WHAT.into(), WHO.into(), WHY.into(), MODE.into())
        );
        assert!(lock.held(STILL_HELD));

        logind.prepare(true);
        let released = lock.released();
        assert!(recorded.at("close").unwrap() <= released);
        // Called off: a new lock, and tracking goes on.
        logind.prepare(false);
        let mut again = logind.lock();
        assert!(again.held(STILL_HELD));
        let deadline = Instant::now() + WAIT;
        while recorded.names() != ["close", "go_on"] {
            assert!(Instant::now() < deadline, "tracking went on");
            thread::sleep(STILL_HELD);
        }

        drop(logind);
        again.released();
        drop(bus);
        listener.join().unwrap();
    }

    #[test]
    fn follows_logind_restart() {
        let bus = Bus::start();
        let logind = FakeLogind::serve(&bus);
        let recorded = Arc::new(Recorded::default());
        let listener = following(&bus, &recorded);
        let mut lock = logind.lock();
        // Once it let go, the bus gave up logind's name.
        drop(logind);
        lock.released();

        let logind = FakeLogind::serve(&bus);
        let mut again = logind.lock();
        assert!(again.held(STILL_HELD));
        logind.prepare(true);
        let released = again.released();
        assert!(recorded.at("close").unwrap() <= released);
        drop(logind);
        drop(bus);
        listener.join().unwrap();
    }

    #[test]
    fn only_logind_counts() {
        let bus = Bus::start();
        let logind = FakeLogind::serve(&bus);
        let recorded = Arc::new(Recorded::default());
        let listener = following(&bus, &recorded);
        let mut lock = logind.lock();

        let intruder = bus.connect();
        prepare_from(&intruder, true);
        // The bus passed it on once it answers this.
        DBusProxy::new(&intruder).unwrap().get_id().unwrap();
        // logind's own end of a shutdown that never began changes nothing.
        logind.prepare(false);
        assert!(lock.held(STILL_HELD));
        // It went past both once it let go as logind left.
        drop(logind);
        lock.released();
        assert!(recorded.names().is_empty());
        drop(bus);
        listener.join().unwrap();
    }

    #[test]
    fn no_logind_no_lock() {
        let bus = Bus::start();
        let shutdown: Arc<dyn Shutdown> = Arc::new(Recorded::default());
        assert!(matches!(
            listen(&bus.connect(), &shutdown),
            Err(Refused::NotServed)
        ));
    }
}
