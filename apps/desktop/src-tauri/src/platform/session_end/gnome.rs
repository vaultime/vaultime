// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! gnome-session's client interface on the session bus, which GNOME,
//! Budgie, Cinnamon and MATE serve. A client that registers gets
//! `QueryEndSession` as a logout begins, which it answers within a second,
//! `EndSession` once the logout goes ahead, with up to 10 seconds to answer,
//! `CancelEndSession` when it was called off and `Stop` at the very end.
//! gnome-session sends them on the client's own path, MATE to the client's
//! name alone, and only those of the owner of gnome-session's name count.

use std::fmt;
use std::sync::Arc;

use log::{info, warn};
use zbus::MatchRule;
use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;
use zbus::names::{BusName, OwnedUniqueName, WellKnownName};
use zbus::zvariant::OwnedObjectPath;

use super::{Ending, within};
use crate::constants::{SESSION_END_CHECKPOINT_WAIT, SESSION_END_CLOSE_WAIT};

/// gnome-session's name on the session bus, and its interface.
const MANAGER: &str = "org.gnome.SessionManager";
const MANAGER_PATH: &str = "/org/gnome/SessionManager";
/// The interface of a registered client, on the path its registration
/// hands back.
const CLIENT_PRIVATE: &str = "org.gnome.SessionManager.ClientPrivate";
/// The bus itself, which tells when a name changes hands.
const BUS: &str = "org.freedesktop.DBus";

/// Why Vaultime is no client of gnome-session.
#[derive(Debug)]
pub(super) enum Refused {
    /// None runs on the bus.
    NotServed,
    /// It runs but did not take Vaultime.
    Failed(zbus::Error),
}

/// How Vaultime's time as a client of gnome-session ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Over {
    /// The session ended, and Vaultime quit.
    Ended,
    /// gnome-session asked Vaultime to stop, and it quit.
    Stopped,
    /// gnome-session left the bus.
    Left,
    /// The bus went.
    Disconnected,
}

impl fmt::Display for Over {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Ended => "the session ended",
            Self::Stopped => "it asked Vaultime to stop",
            Self::Left => "it left the session bus",
            Self::Disconnected => "the session bus went",
        })
    }
}

/// Registers with the gnome-session on `bus` as the app `app_id` and does
/// what each notice asks through `ending`, until the session ended,
/// gnome-session asked Vaultime to stop or left the bus.
pub(super) fn listen(
    bus: &Connection,
    app_id: &str,
    ending: &Arc<dyn Ending>,
) -> Result<Over, Refused> {
    let dbus = DBusProxy::new(bus).map_err(Refused::Failed)?;
    let manager = BusName::WellKnown(WellKnownName::from_static_str_unchecked(MANAGER));
    let owner = match dbus.get_name_owner(manager) {
        Ok(owner) => owner,
        Err(zbus::fdo::Error::NameHasNoOwner(_)) => return Err(Refused::NotServed),
        Err(error) => return Err(Refused::Failed(error.into())),
    };
    // Before the registration, so no notice comes ahead of the stream.
    let messages = MessageIterator::from(bus);
    for rule in [notices_of(&owner), handovers()] {
        dbus.add_match_rule(rule.map_err(Refused::Failed)?)
            .map_err(|error| Refused::Failed(error.into()))?;
    }
    let client: OwnedObjectPath = bus
        .call_method(
            Some(owner.as_str()),
            MANAGER_PATH,
            Some(MANAGER),
            "RegisterClient",
            // gnome-session makes up the startup id of a client that names none.
            &(app_id, ""),
        )
        .and_then(|reply| reply.body().deserialize())
        .map_err(Refused::Failed)?;
    info!(
        "gnome-session tells Vaultime of the session's end, as {}",
        client.as_str()
    );
    Ok(answer_notices(bus, messages, &owner, &client, ending))
}

/// The rule for the notices of the client interface from `owner`.
fn notices_of(owner: &OwnedUniqueName) -> zbus::Result<MatchRule<'static>> {
    Ok(MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(owner.to_string())?
        .interface(CLIENT_PRIVATE)?
        .build())
}

/// The rule for gnome-session's name changing hands.
fn handovers() -> zbus::Result<MatchRule<'static>> {
    Ok(MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BUS)?
        .interface(BUS)?
        .member("NameOwnerChanged")?
        .arg(0, MANAGER)?
        .build())
}

/// Answers the notices among `messages` that `owner` sends the client at
/// `client`, until the session ended, gnome-session asked Vaultime to stop
/// or left the bus.
fn answer_notices(
    bus: &Connection,
    messages: MessageIterator,
    owner: &OwnedUniqueName,
    client: &OwnedObjectPath,
    ending: &Arc<dyn Ending>,
) -> Over {
    for message in messages {
        let Ok(message) = message else {
            continue;
        };
        let header = message.header();
        if message.message_type() != Type::Signal {
            continue;
        }
        let member = header.member().map(|member| member.as_str().to_owned());
        let from_bus = header.sender().is_some_and(|sender| sender.as_str() == BUS);
        if from_bus && member.as_deref() == Some("NameOwnerChanged") {
            let left = message
                .body()
                .deserialize::<(String, String, String)>()
                .is_ok_and(|(name, old, _)| name == MANAGER && old == owner.as_str());
            if left {
                return Over::Left;
            }
            continue;
        }
        let from_manager = header
            .sender()
            .is_some_and(|sender| sender.as_str() == owner.as_str());
        let to_client = header
            .path()
            .is_some_and(|path| path.as_str() == client.as_str())
            && header
                .interface()
                .is_some_and(|interface| interface.as_str() == CLIENT_PRIVATE);
        if !from_manager || !to_client {
            continue;
        }
        match member.as_deref() {
            Some("QueryEndSession") => {
                // A logout that is called off must not split a session, so
                // only a checkpoint goes now.
                let noting = Arc::clone(ending);
                if !within(SESSION_END_CHECKPOINT_WAIT, move || noting.checkpoint()) {
                    warn!(
                        "the checkpoint took longer than gnome-session waits, so it goes on alone"
                    );
                }
                respond(bus, owner, client);
            }
            Some("EndSession") => {
                let closing = Arc::clone(ending);
                if !within(SESSION_END_CLOSE_WAIT, move || closing.close()) {
                    warn!("the sessions took longer to close than the end of the session waits");
                }
                respond(bus, owner, client);
                ending.quit();
                return Over::Ended;
            }
            Some("CancelEndSession") => info!("the end of the session was called off"),
            Some("Stop") => {
                ending.quit();
                return Over::Stopped;
            }
            _ => {}
        }
    }
    Over::Disconnected
}

/// Tells `owner` that the client at `client` is ready for the end.
fn respond(bus: &Connection, owner: &OwnedUniqueName, client: &OwnedObjectPath) {
    if let Err(error) = bus.call_method(
        Some(owner.as_str()),
        client.as_str(),
        Some(CLIENT_PRIVATE),
        "EndSessionResponse",
        &(true, ""),
    ) {
        warn!("could not answer gnome-session: {error}");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::platform::session_end::tests::Recorded;
    use crate::test_support::Bus;

    /// Where the fake gnome-session puts its one client.
    const CLIENT_PATH: &str = "/org/gnome/SessionManager/Client7";
    /// The app the tests register as.
    const APP: &str = "com.vaultime.test";
    /// How long a test waits for what it expects.
    const WAIT: Duration = Duration::from_secs(5);
    /// How long gnome-session waits for the answer to `QueryEndSession`.
    const QUERY_WAIT: Duration = Duration::from_secs(1);

    struct FakeManager {
        apps: Sender<(String, String)>,
    }

    #[zbus::interface(name = "org.gnome.SessionManager")]
    impl FakeManager {
        fn register_client(&self, app_id: &str, client_startup_id: &str) -> OwnedObjectPath {
            let _ = self.apps.send((app_id.into(), client_startup_id.into()));
            OwnedObjectPath::try_from(CLIENT_PATH).unwrap()
        }
    }

    struct FakeClient {
        answers: Sender<(bool, String, Instant)>,
    }

    #[zbus::interface(name = "org.gnome.SessionManager.ClientPrivate")]
    impl FakeClient {
        fn end_session_response(&self, is_ok: bool, reason: String) {
            let _ = self.answers.send((is_ok, reason, Instant::now()));
        }
    }

    /// A gnome-session of the test's own, with the registrations and the
    /// answers it got.
    struct FakeSession {
        connection: Connection,
        apps: Receiver<(String, String)>,
        answers: Receiver<(bool, String, Instant)>,
    }

    impl FakeSession {
        fn serve(bus: &Bus) -> Self {
            let (apps_in, apps) = mpsc::channel();
            let (answers_in, answers) = mpsc::channel();
            let connection = zbus::blocking::connection::Builder::address(bus.address())
                .unwrap()
                .name(MANAGER)
                .unwrap()
                .serve_at(MANAGER_PATH, FakeManager { apps: apps_in })
                .unwrap()
                .serve_at(
                    CLIENT_PATH,
                    FakeClient {
                        answers: answers_in,
                    },
                )
                .unwrap()
                .build()
                .unwrap();
            Self {
                connection,
                apps,
                answers,
            }
        }

        /// Sends the notice `member` to the client, to all who listen or
        /// to the name `to` alone, as MATE does.
        fn send(&self, member: &str, to: Option<&str>) {
            send_from(&self.connection, member, to);
        }

        fn answer(&self) -> (bool, String, Instant) {
            self.answers.recv_timeout(WAIT).expect("an answer")
        }
    }

    /// Sends the notice `member` from `connection`, see `FakeSession::send`.
    fn send_from(connection: &Connection, member: &str, to: Option<&str>) {
        let flags = 0_u32;
        if matches!(member, "QueryEndSession" | "EndSession") {
            connection
                .emit_signal(to, CLIENT_PATH, CLIENT_PRIVATE, member, &(flags,))
                .unwrap();
        } else {
            connection
                .emit_signal(to, CLIENT_PATH, CLIENT_PRIVATE, member, &())
                .unwrap();
        }
    }

    /// Vaultime listening on `bus` as `ending`, with its name on the bus.
    fn listening(bus: &Bus, ending: &Arc<Recorded>) -> (JoinHandle<Over>, String) {
        let connection = bus.connect();
        let name = connection.unique_name().unwrap().to_string();
        let ending: Arc<dyn Ending> = Arc::clone(ending) as Arc<dyn Ending>;
        let listener = thread::spawn(move || listen(&connection, APP, &ending).unwrap());
        (listener, name)
    }

    #[test]
    fn answers_each_notice() {
        let bus = Bus::start();
        let fake = FakeSession::serve(&bus);
        let recorded = Arc::new(Recorded::default());
        let (listener, name) = listening(&bus, &recorded);
        assert_eq!(
            fake.apps.recv_timeout(WAIT).unwrap(),
            (APP.into(), String::new())
        );

        let asked = Instant::now();
        fake.send("QueryEndSession", None);
        let (ready, reason, at) = fake.answer();
        assert!(ready && reason.is_empty());
        assert!(at - asked < QUERY_WAIT);
        assert!(recorded.at("checkpoint").unwrap() <= at);
        fake.send("CancelEndSession", None);
        fake.send("QueryEndSession", Some(&name));
        fake.answer();
        fake.send("EndSession", None);
        let (ready, _, at) = fake.answer();
        assert!(ready);
        assert!(recorded.at("close").unwrap() <= at);

        assert_eq!(listener.join().unwrap(), Over::Ended);
        assert_eq!(
            recorded.names(),
            ["checkpoint", "checkpoint", "close", "quit"]
        );
    }

    #[test]
    fn stuck_checkpoint_answers_in_time() {
        let bus = Bus::start();
        let fake = FakeSession::serve(&bus);
        let (release, stuck) = mpsc::channel();
        let recorded = Arc::new(Recorded {
            stuck: std::sync::Mutex::new(Some(stuck)),
            ..Recorded::default()
        });
        let (listener, _) = listening(&bus, &recorded);
        fake.apps.recv_timeout(WAIT).unwrap();

        let asked = Instant::now();
        fake.send("QueryEndSession", None);
        let (ready, _, at) = fake.answer();
        assert!(ready);
        assert!(at - asked < QUERY_WAIT);
        release.send(()).unwrap();
        drop(fake);
        assert_eq!(listener.join().unwrap(), Over::Left);
    }

    #[test]
    fn only_manager_counts() {
        let bus = Bus::start();
        let fake = FakeSession::serve(&bus);
        let recorded = Arc::new(Recorded::default());
        let (listener, name) = listening(&bus, &recorded);
        fake.apps.recv_timeout(WAIT).unwrap();

        let intruder = bus.connect();
        for to in [None, Some(name.as_str())] {
            send_from(&intruder, "EndSession", to);
            send_from(&intruder, "Stop", to);
        }
        // The bus passed those on once it answers this.
        DBusProxy::new(&intruder).unwrap().get_id().unwrap();
        fake.send("Stop", None);
        assert_eq!(listener.join().unwrap(), Over::Stopped);
        assert_eq!(recorded.names(), ["quit"]);
        assert!(fake.answers.try_recv().is_err());
    }

    #[test]
    fn no_manager_no_client() {
        let bus = Bus::start();
        let ending: Arc<dyn Ending> = Arc::new(Recorded::default());
        assert!(matches!(
            listen(&bus.connect(), APP, &ending),
            Err(Refused::NotServed)
        ));
    }
}
