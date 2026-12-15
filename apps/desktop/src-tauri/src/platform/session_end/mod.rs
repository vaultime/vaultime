// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The notices a Linux desktop gives before the login session ends, so the
//! running sessions close while Vaultime still runs: GTK ends the process
//! once the display goes, and an `AppImage`'s mount goes with the session's
//! SIGTERM. gnome-session's client interface on the session bus tells
//! GNOME's end, and Budgie's, Cinnamon's and MATE's, which serve it too.
//! The X session management protocol tells KDE Plasma's and XFCE's, and
//! Vaultime speaks it only where no gnome-session took it, as the older
//! ones and Cinnamon's and MATE's speak both, and a client registers once.
//!
//! Vaultime asks for nothing and shows nothing: it answers each notice at
//! once and holds the end up no longer than the close takes. A desktop
//! without any of them leaves only debug lines in the log.

use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use log::{debug, info, warn};

use crate::constants::SESSION_MANAGER_CALL_TIMEOUT;

mod gnome;
mod xsmp;

/// What Vaultime does at the notices.
pub trait Ending: Send + Sync + 'static {
    /// Stores a fresh checkpoint of the running sessions, as the end may
    /// come soon or be called off.
    fn checkpoint(&self);
    /// Closes the running sessions and holds tracking, as the end comes.
    fn close(&self);
    /// Quits, once the end came.
    fn quit(&self);
}

/// Hears the session manager of this login session on a thread of its own,
/// registered as the app `app_id`, until it leaves or the session ends.
pub fn watch(app_id: &str, ending: Arc<dyn Ending>) {
    let app_id = app_id.to_owned();
    let started = thread::Builder::new()
        .name("vaultime-session-end".into())
        .spawn(move || {
            if registered_with_gnome(&app_id, &ending) {
                return;
            }
            match xsmp::listen(&ending) {
                Ok(why) => {
                    info!("the X session manager no longer tells of the session's end: {why}");
                }
                Err(xsmp::Refused::NotServed(why)) => {
                    debug!("{why}, so no session manager tells of the session's end");
                }
                Err(xsmp::Refused::Failed(why)) => {
                    warn!(
                        "the X session manager does not tell Vaultime of the session's end: {why}"
                    );
                }
            }
        });
    if let Err(error) = started {
        warn!("the end of the login session goes unheard: {error}");
    }
}

/// Hears gnome-session as the app `app_id` until it leaves or the session
/// ends. Returns whether it took Vaultime as a client.
fn registered_with_gnome(app_id: &str, ending: &Arc<dyn Ending>) -> bool {
    let bus = match zbus::blocking::connection::Builder::session()
        .and_then(|builder| builder.method_timeout(SESSION_MANAGER_CALL_TIMEOUT).build())
    {
        Ok(bus) => bus,
        Err(error) => {
            debug!("no session bus, so no gnome-session tells of the session's end: {error}");
            return false;
        }
    };
    match gnome::listen(&bus, app_id, ending) {
        Ok(why) => {
            info!("gnome-session no longer tells of the session's end: {why}");
            true
        }
        Err(gnome::Refused::NotServed) => false,
        Err(gnome::Refused::Failed(error)) => {
            warn!("gnome-session does not tell Vaultime of the session's end: {error}");
            false
        }
    }
}

/// Runs `step` on a thread of its own and waits up to `limit` for it, so a
/// session manager gets its answer in time. Returns whether it finished,
/// while one that did not carries on.
fn within(limit: Duration, step: impl FnOnce() + Send + 'static) -> bool {
    let (done, finished) = mpsc::channel();
    let started = thread::Builder::new()
        .name("vaultime-session-end-step".into())
        .spawn(move || {
            step();
            let _ = done.send(());
        });
    match started {
        Ok(_) => finished.recv_timeout(limit).is_ok(),
        Err(error) => {
            warn!("could not run a step at the session's end: {error}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Instant;

    use super::*;

    /// What a test's Vaultime did at the notices, each with when.
    #[derive(Default)]
    pub(super) struct Recorded {
        pub(super) steps: Mutex<Vec<(&'static str, Instant)>>,
        /// Holds each checkpoint until it gets a message, as a stuck one.
        pub(super) stuck: Mutex<Option<mpsc::Receiver<()>>>,
    }

    impl Recorded {
        fn note(&self, step: &'static str) {
            self.steps.lock().unwrap().push((step, Instant::now()));
        }

        /// The steps so far.
        pub(super) fn names(&self) -> Vec<&'static str> {
            self.steps
                .lock()
                .unwrap()
                .iter()
                .map(|(step, _)| *step)
                .collect()
        }

        /// When `step` came first.
        pub(super) fn at(&self, step: &str) -> Option<Instant> {
            self.steps
                .lock()
                .unwrap()
                .iter()
                .find(|(name, _)| *name == step)
                .map(|(_, at)| *at)
        }
    }

    impl Ending for Recorded {
        fn checkpoint(&self) {
            let stuck = self.stuck.lock().unwrap().take();
            if let Some(stuck) = stuck {
                let _ = stuck.recv();
            }
            self.note("checkpoint");
        }

        fn close(&self) {
            self.note("close");
        }

        fn quit(&self) {
            self.note("quit");
        }
    }

    #[test]
    fn slow_step_carries_on() {
        let (release, held) = mpsc::channel::<()>();
        let (ended, end) = mpsc::channel();
        assert!(!within(Duration::from_millis(20), move || {
            let _ = held.recv();
            let _ = ended.send(());
        }));
        release.send(()).unwrap();
        end.recv().unwrap();
        assert!(within(Duration::from_secs(5), || {}));
    }
}
