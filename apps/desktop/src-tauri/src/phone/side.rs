// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the core asks the phone about play and the network at home: the
//! plugins while the window runs, or a snapshot a pass in the background
//! took after the copy of the usage journal, and the read of play that
//! takes either.

use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::AppContext;
use crate::cloud::home::OnLink;
use crate::constants::USAGE_JOURNAL_DIR;
use crate::constants::{USAGE_CLOCK_LOG_FILE, USAGE_CLOCK_LOG_POLL_MS, USAGE_CLOCK_LOG_WAIT_MS};
use crate::db::connection::Database;
use crate::db::repo::devices;
use crate::error::Result;
use crate::pairing::net::HomeNet;
use crate::tracking::usage::{
    self, ClockLog, PhoneClock, RawUsageEvent, UsageRead, games, journal,
};

/// What the core asks the phone.
pub(crate) trait PhoneSide: Send + Sync {
    /// Whether the player gave Vaultime usage access.
    fn access(&self) -> Result<bool>;

    /// The id of this phone that every install of Vaultime on it shares,
    /// None where Android gives the app none.
    fn phone_id(&self) -> Result<Option<String>>;

    /// The phone's clock, None on a phone that keeps no count of its starts.
    fn clock(&self) -> Result<Option<PhoneClock>>;

    /// Has the phone note its clock in the clock log, where the log lacks it.
    fn note_clock(&self) -> Result<()>;

    /// The usage history Android holds of `packages` from `from_ms` to `to_ms`.
    fn events(&self, from_ms: i64, to_ms: i64, packages: &[String]) -> Result<Vec<RawUsageEvent>>;

    /// Up to when a read reads, in milliseconds since 1970.
    fn now_ms(&self) -> i64;

    /// Whether Vaultime may reach devices at home now, which Android 17 and
    /// later ask the player for, or why Android did not say.
    fn home_allowed(&self) -> Result<bool>;

    /// The phone's networks at home: its addresses on Wi-Fi or Ethernet,
    /// never on mobile data or through a VPN.
    fn home_networks(&self) -> Vec<HomeNet>;

    /// The prefixes the phone reaches directly on Wi-Fi or Ethernet, which
    /// tell whether a server stands at home, see `cloud::home::at_home`.
    fn on_link(&self) -> Vec<OnLink>;
}

/// The phone's clocks read together, as Android tells them.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Clocks {
    /// Android's count of the phone's starts, None on a phone that keeps none.
    pub(crate) boot: Option<i64>,
    pub(crate) wall_ms: i64,
    pub(crate) since_boot_ms: i64,
}

impl Clocks {
    pub(crate) fn clock(self) -> Option<PhoneClock> {
        self.boot
            .map(|boot| PhoneClock::new(boot, self.wall_ms, self.since_boot_ms))
    }
}

/// An address of the phone in a network, as Android tells it.
#[derive(Debug, Clone, Copy, Deserialize)]
pub(crate) struct Address {
    pub(crate) address: Ipv4Addr,
    pub(crate) prefix: u8,
}

/// The networks at home among `addresses`. Android tells no router without
/// the location permission, which Vaultime never asks for, so a phone knows
/// a network by its range alone.
pub(crate) fn at_home(addresses: &[Address]) -> Vec<HomeNet> {
    addresses
        .iter()
        .filter_map(|found| HomeNet::at_home(found.address, found.prefix, None))
        .collect()
}

/// A prefix the phone reaches directly, as Android writes it.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Prefix {
    address: String,
    prefix: u8,
}

/// The prefixes among `found` that name a network, see `OnLink::new`.
pub(crate) fn on_link(found: &[Prefix]) -> Vec<OnLink> {
    found
        .iter()
        .filter_map(|found| OnLink::new(&found.address, found.prefix))
        .collect()
}

/// What the phone told a pass in the background once the usage journal
/// held every event up to `now_ms`, as the copy before it just ran. Its
/// clock went into the clock log before it was taken.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    access: bool,
    #[serde(default)]
    phone_id: Option<String>,
    #[serde(default)]
    clock: Option<Clocks>,
    now_ms: i64,
    #[serde(default)]
    home_networks: Vec<Address>,
    #[serde(default)]
    on_link: Vec<Prefix>,
    home_allowed: bool,
}

impl PhoneSide for Snapshot {
    fn access(&self) -> Result<bool> {
        Ok(self.access)
    }

    fn phone_id(&self) -> Result<Option<String>> {
        Ok(self.phone_id.as_deref().and_then(usage::phone_id))
    }

    fn clock(&self) -> Result<Option<PhoneClock>> {
        Ok(self.clock.and_then(Clocks::clock))
    }

    fn note_clock(&self) -> Result<()> {
        Ok(())
    }

    /// None, as the journal holds them all.
    fn events(&self, _: i64, _: i64, _: &[String]) -> Result<Vec<RawUsageEvent>> {
        Ok(Vec::new())
    }

    fn now_ms(&self) -> i64 {
        self.now_ms
    }

    fn home_allowed(&self) -> Result<bool> {
        Ok(self.home_allowed)
    }

    fn home_networks(&self) -> Vec<HomeNet> {
        at_home(&self.home_networks)
    }

    fn on_link(&self) -> Vec<OnLink> {
        on_link(&self.on_link)
    }
}

/// The phone's clock log at `path` once it holds `clock`, the phone's clock
/// now. A set of the clock reaches the log a moment after Android told the
/// phone, so a read right after it waits up to `USAGE_CLOCK_LOG_WAIT_MS`,
/// then has the phone note the clock itself, at a moment the log cannot
/// tell, so that a later restart still finds where the clock stood.
fn clock_log(side: &dyn PhoneSide, path: &Path, clock: Option<PhoneClock>) -> ClockLog {
    let mut log = ClockLog::read(path);
    let Some(clock) = clock else {
        return log;
    };
    let waited = Instant::now();
    while !log.holds(clock) {
        if waited.elapsed() >= Duration::from_millis(USAGE_CLOCK_LOG_WAIT_MS) {
            log::warn!("the clock log lacks the phone's clock, which the phone notes now");
            if let Err(error) = side.note_clock() {
                log::warn!("{error}");
            }
            return ClockLog::read(path);
        }
        std::thread::sleep(Duration::from_millis(USAGE_CLOCK_LOG_POLL_MS));
        log = ClockLog::read(path);
    }
    log
}

/// Held through a read, so one that starts while another runs, like the
/// read at start and the page's first, reads after it from where it
/// stopped, instead of finding its start gone and reporting nothing held.
static READING: Mutex<()> = Mutex::new(());

/// Reads the usage history since the last read, from the journal and from
/// what Android holds, into sessions. Without usage access Android hands
/// over nothing, so nothing moves until the player gives it.
pub(crate) fn read_now(
    side: &dyn PhoneSide,
    db: &Database,
    context: &AppContext,
) -> Result<UsageRead> {
    let _reading = READING.lock().unwrap_or_else(PoisonError::into_inner);
    match read_held(side, db, context, false)? {
        Some(read) => Ok(read),
        // Never, as only a read in the background leaves a later place.
        None => unread(db),
    }
}

/// Reads as `read_now` does for a pass in the background, from the journal
/// the worker copied up to `side.now_ms()`, unless an earlier read stopped
/// past that, as the window's, which reads what Android holds while it is
/// in front and reads the rest itself. The reader would take such a place
/// for a clock that ran ahead and read all Android keeps again. A window
/// that left the front reads nothing, so after it the pass reads.
#[cfg(any(target_os = "android", test))]
pub(crate) fn read_in_background(
    side: &dyn PhoneSide,
    db: &Database,
    context: &AppContext,
) -> Result<Option<UsageRead>> {
    let _reading = READING.lock().unwrap_or_else(PoisonError::into_inner);
    read_held(side, db, context, true)
}

/// What a read that moved nothing says.
fn unread(db: &Database) -> Result<UsageRead> {
    Ok(UsageRead {
        sessions: 0,
        read_until_ms: usage::read_until(db)?,
        waiting: Vec::new(),
        clock_guess: usage::clock_guess(db)?,
    })
}

/// The read of `read_now`, while it holds `READING`, None where it runs
/// `in_background` and an earlier read stopped past its now.
fn read_held(
    side: &dyn PhoneSide,
    db: &Database,
    context: &AppContext,
    in_background: bool,
) -> Result<Option<UsageRead>> {
    let packages = games::packages(db)?;
    let journal_dir = context.app_dir.join(USAGE_JOURNAL_DIR);
    journal::leave_packages(&journal_dir, &packages);
    if packages.is_empty() || !side.access()? {
        return unread(db).map(Some);
    }
    // Without it the read still counts, its play only does not meet the
    // play an earlier install on this phone read.
    match side.phone_id() {
        Ok(Some(phone_id)) => devices::note_phone_id(db, &context.device_id, &phone_id)?,
        Ok(None) => log::warn!("Android gives Vaultime no id of this phone"),
        Err(error) => log::warn!("{error}"),
    }
    let now_ms = side.now_ms();
    // Without the clock the read still counts, it only follows no clock set
    // since the last one.
    let clock = side
        .clock()
        .inspect_err(|error| log::warn!("{error}"))
        .ok()
        .flatten();
    let log = clock_log(side, &context.app_dir.join(USAGE_CLOCK_LOG_FILE), clock);
    let start = usage::read_start(db, clock, &log, now_ms)?;
    if in_background && start.ahead() {
        return Ok(None);
    }
    let from_ms = start.fetch_from_ms();
    let live = side.events(from_ms, now_ms, start.packages())?;
    let events = journal::read_before(&journal_dir, (from_ms, now_ms), live, |copied_in| {
        start.known_moved_since(copied_in)
    });
    // The phone's tracker, whose pins wait while its key does.
    let read = crate::integrity::ledger::recording(|| {
        usage::read(db, &context.device_id, start, clock, &events, now_ms)
    })?;
    if let Some(read_until_ms) = read.read_until_ms {
        journal::prune(&journal_dir, usage::reread_from(read_until_ms));
    }
    Ok(Some(read))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::{ANDROID_SOURCE, USAGE_JOURNAL_EXTENSION};
    use crate::db::models::CreateGame;
    use crate::db::repo::{games as game_rows, sessions};
    use crate::integrity::ledger;
    use crate::tracking::usage::testing::{paused, resumed};

    const GAME: &str = "com.example.game";
    const MINUTE: i64 = 60_000;
    /// 2026-11-30 20:00 UTC.
    const EVENING: i64 = 1_796_068_800_000;

    /// A phone whose window hands over `events` as Android holds them now.
    struct Window {
        events: Vec<RawUsageEvent>,
        now_ms: i64,
    }

    impl PhoneSide for Window {
        fn access(&self) -> Result<bool> {
            Ok(true)
        }
        fn phone_id(&self) -> Result<Option<String>> {
            Ok(None)
        }
        fn clock(&self) -> Result<Option<PhoneClock>> {
            Ok(None)
        }
        fn note_clock(&self) -> Result<()> {
            Ok(())
        }
        fn events(&self, from_ms: i64, to_ms: i64, _: &[String]) -> Result<Vec<RawUsageEvent>> {
            Ok(self
                .events
                .iter()
                .filter(|event| (from_ms..=to_ms).contains(&event.at_ms))
                .cloned()
                .collect())
        }
        fn now_ms(&self) -> i64 {
            self.now_ms
        }
        fn home_allowed(&self) -> Result<bool> {
            Ok(true)
        }
        fn home_networks(&self) -> Vec<HomeNet> {
            Vec::new()
        }
        fn on_link(&self) -> Vec<OnLink> {
            Vec::new()
        }
    }

    /// A phone with one game in a data folder of its own.
    fn phone(name: &str) -> (crate::test_support::Scratch, AppContext, Database) {
        ledger::act_as(Some(&ledger::test_pc("phone")));
        let dir = crate::test_support::scratch(name);
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "phone", "android", "0.9.0").unwrap();
        let game = game_rows::create_game(
            &db,
            &CreateGame {
                title: "Game".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: Some(ANDROID_SOURCE.into()),
            },
        )
        .unwrap();
        game_rows::set_launcher_id(&db, &game.id, GAME).unwrap();
        let context = AppContext {
            app_dir: dir.to_path_buf(),
            device_id: "phone".into(),
            app_version: "0.9.0".into(),
        };
        (dir, context, db)
    }

    /// The sessions of `db` by start and runtime.
    fn played(db: &Database) -> Vec<(String, i64)> {
        let mut played: Vec<(String, i64)> = sessions::list_all_sessions(db)
            .unwrap()
            .into_iter()
            .map(|session| (session.started_at_wall, session.runtime_ms))
            .collect();
        played.sort();
        played
    }

    #[test]
    fn snapshot_reads_as_window() {
        let at = |minutes: i64| EVENING + minutes * MINUTE;
        let events = vec![
            resumed(at(0), GAME),
            paused(at(30), GAME),
            resumed(at(50), GAME),
            paused(at(95), GAME),
        ];
        let now_ms = at(120);

        let (_window_dir, context, window_db) = phone("side-window");
        let window = Window {
            events: events.clone(),
            now_ms,
        };
        let read = read_now(&window, &window_db, &context).unwrap();
        assert!(read.sessions > 0);

        // The journal the copy wrote just before holds the same events.
        let (_pass_dir, context, pass_db) = phone("side-snapshot");
        let journal_dir = context.app_dir.join(USAGE_JOURNAL_DIR);
        std::fs::create_dir_all(&journal_dir).unwrap();
        let lines: String = events
            .iter()
            .map(|event| serde_json::to_string(event).unwrap() + "\n")
            .collect();
        std::fs::write(
            journal_dir.join(format!("2026-11-30.{USAGE_JOURNAL_EXTENSION}")),
            lines,
        )
        .unwrap();
        let snapshot: Snapshot = serde_json::from_value(serde_json::json!({
            "access": true,
            "nowMs": now_ms,
            "homeAllowed": true,
        }))
        .unwrap();
        let from_journal = read_now(&snapshot, &pass_db, &context).unwrap();

        assert_eq!(from_journal.sessions, read.sessions);
        assert_eq!(from_journal.read_until_ms, read.read_until_ms);
        assert_eq!(played(&pass_db), played(&window_db));
        assert!(!played(&pass_db).is_empty());
        ledger::act_as(None);
    }

    #[test]
    fn snapshot_reads_kotlin_names() {
        let snapshot: Snapshot = serde_json::from_value(serde_json::json!({
            "access": false,
            "phoneId": "0123456789abcdef",
            "clock": { "boot": 4, "wallMs": 2_000, "sinceBootMs": 500 },
            "nowMs": 2_000,
            "homeNetworks": [
                { "address": "192.168.1.20", "prefix": 24 },
                { "address": "100.64.0.2", "prefix": 10 },
            ],
            "onLink": [
                { "address": "2001:db8:1:0:0:0:0:0", "prefix": 64 },
                { "address": "::", "prefix": 0 },
            ],
            "homeAllowed": false,
        }))
        .unwrap();
        assert!(!snapshot.access().unwrap());
        assert_eq!(
            snapshot.phone_id().unwrap(),
            usage::phone_id("0123456789abcdef")
        );
        assert_eq!(
            snapshot.clock().unwrap(),
            Some(PhoneClock::new(4, 2_000, 500))
        );
        // A carrier's range is no network at home.
        let nets = snapshot.home_networks();
        assert_eq!(nets.len(), 1);
        assert_eq!(nets[0].address, Ipv4Addr::new(192, 168, 1, 20));
        assert!(!snapshot.home_allowed().unwrap());
        // A route to everywhere names no network.
        assert_eq!(
            snapshot.on_link(),
            [OnLink::new("2001:db8:1::", 64).unwrap()]
        );
        assert!(snapshot.events(0, 2_000, &[]).unwrap().is_empty());
    }
}
