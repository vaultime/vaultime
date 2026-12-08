// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sessions from the stretches in front, written into the history.

use std::collections::{BTreeMap, HashSet};

use chrono::DateTime;
use log::info;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

use super::clock::{self, ClockLog, PhoneClock};
use super::events::RawUsageEvent;
use super::stretches::{self, InFront};
use crate::constants::{
    USAGE_FIRST_READ_MS, USAGE_JOIN_GAP_MS, USAGE_READ_PACKAGES_SETTING, USAGE_READ_UNTIL_SETTING,
    USAGE_REREAD_FOLLOWED_MS, USAGE_REREAD_MARGIN_MS,
};
use crate::db::connection::Database;
use crate::db::repo::settings;
use crate::error::{Result, VaultimeError};
use crate::integrity::{self, STATUS_LOCAL};
use crate::playtime::slices;

/// What the start of a session read from the usage history names as its
/// source.
pub const USAGE_SOURCE: &str = "android_usage";

/// The field of a read session's start with the phone's clock it was read
/// in, so a later read finds it where Android moved it since.
const READ_CLOCK_FIELD: &str = "read_clock";

/// The field of a read session's start with the id of the phone it was read
/// on, see `phone_id`, hashed and pinned with the session, so the play of
/// one phone counts once across its installs by what each session says of
/// itself.
pub const PHONE_ID_FIELD: &str = "phone_id";

/// What a read of the usage history did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct UsageRead {
    /// The sessions it wrote, continued or ended.
    pub sessions: usize,
    /// Up to where the usage history is read, in milliseconds since 1970,
    /// None while no read counted yet.
    pub read_until_ms: Option<i64>,
    /// Play the read holds open, as it may still go on, by game. The
    /// history has it as a session up to the read already, and a read
    /// `USAGE_JOIN_GAP_MS` after the game left ends it.
    pub waiting: Vec<WaitingPlay>,
}

/// Play of one game that a read holds open, as a later stretch may join it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct WaitingPlay {
    pub game_id: String,
    /// When it began, in milliseconds since 1970.
    pub from_ms: i64,
    /// When the game last left the front, the read for one still there,
    /// so a read `USAGE_JOIN_GAP_MS` later ends it.
    pub until_ms: i64,
    /// How long the game was in front, up to the read for one still there.
    pub in_front_ms: i64,
}

/// Up to where this device read its usage history, in milliseconds since
/// 1970, None before the first read. The next read starts a little before
/// it, see `read_start`.
pub fn read_until(db: &Database) -> Result<Option<i64>> {
    db.with_conn(read_until_in)
}

/// Where a read starts again after one that stopped at `read_until_ms`
/// when it cannot tell how far the phone's clock was set since: a margin
/// before it, as Android moves its stored history when the clock is set. A
/// session read before in that margin is covered already.
pub fn reread_from(read_until_ms: i64) -> i64 {
    read_until_ms.saturating_sub(USAGE_REREAD_MARGIN_MS)
}

/// Where a read of the usage history starts, from where the last read
/// stopped and how far the phone's clock was set since, and which games
/// it reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadStart {
    /// Where the last read stopped, moved as Android moved its history
    /// since, None for a first read.
    since: Option<i64>,
    /// How far Android moved its stored history since the last read.
    moved_ms: i64,
    /// The phone's clock the read counts in.
    clock: Option<PhoneClock>,
    /// The phone's clock log, which follows the clock across restarts.
    log: ClockLog,
    /// Where the history of the games read before is fetched from.
    pub from_ms: i64,
    /// The packages of this device's games, each once, in order.
    packages: Vec<String>,
    /// Those of them no read since the place began read yet, whose first
    /// read goes back as far as Android keeps the history.
    first_reads: Vec<String>,
    /// Where the first reads go back to.
    first_from_ms: i64,
}

impl ReadStart {
    /// The packages whose history the read takes.
    pub fn packages(&self) -> &[String] {
        &self.packages
    }

    /// Where the history is fetched from, for the games read before and
    /// those read the first time.
    pub fn fetch_from_ms(&self) -> i64 {
        if self.first_reads.is_empty() {
            self.from_ms
        } else {
            self.from_ms.min(self.first_from_ms)
        }
    }

    /// How far Android moved what this device recorded in the clock
    /// `read_in`: every change since, also across restarts the clock log
    /// follows, else `moved_ms`, the change since the last read.
    fn moved_since(&self, read_in: Option<PhoneClock>) -> i64 {
        self.clock
            .zip(read_in)
            .and_then(|(clock, read_in)| clock.moved_since(read_in, &self.log))
            .unwrap_or(self.moved_ms)
    }
}

/// Where a read at `now_ms` starts, with the phone's clock at `clock` and its
/// clock log `log`. The place the last read stopped moves as far as the
/// clock was set since, as Android moved its history, within one start of
/// the phone and across the restarts the log follows, and the read starts
/// `USAGE_REREAD_FOLLOWED_MS` before it. Otherwise it starts `reread_from`
/// the place. A place past `now_ms`, left by a clock that ran ahead, counts
/// as none, so the play after the clock came back is read. While the clock
/// lies no more than `USAGE_CLOCK_SET_MS` from the one kept with the place
/// in the same start, the read counts in that one, as Android moves nothing
/// until the difference grows past it. A game picked since the last read is
/// read back as far as Android keeps the history, `USAGE_FIRST_READ_MS`,
/// like every game at the first read.
pub fn read_start(
    db: &Database,
    clock: Option<PhoneClock>,
    log: &ClockLog,
    now_ms: i64,
) -> Result<ReadStart> {
    db.with_conn(|conn| read_start_in(conn, clock, log, now_ms))
}

fn read_start_in(
    conn: &Connection,
    clock: Option<PhoneClock>,
    log: &ClockLog,
    now_ms: i64,
) -> Result<ReadStart> {
    let kept = clock::stored_in(conn)?;
    let followed = match (clock, kept) {
        (Some(clock), Some(earlier)) => clock.set_since(earlier, log),
        _ => None,
    };
    // A new start of the phone counts in its own clock, as Android does.
    let clock = match (clock, kept) {
        (Some(clock), Some(kept)) if followed == Some(0) && kept.boot == clock.boot => Some(kept),
        _ => clock,
    };
    let moved_ms = followed.unwrap_or(0);
    let since = read_until_in(conn)?
        .map(|place| place.saturating_add(moved_ms))
        .filter(|since| *since <= now_ms);
    let first_from_ms = now_ms.saturating_sub(USAGE_FIRST_READ_MS);
    let from_ms = match (since, followed) {
        (None, _) => first_from_ms,
        (Some(since), Some(_)) => since.saturating_sub(USAGE_REREAD_FOLLOWED_MS),
        (Some(since), None) => reread_from(since),
    };
    let this = crate::integrity::ledger::this_device().ok();
    let mut packages: Vec<String> = super::games::by_package(conn, this.as_deref())?
        .into_keys()
        .collect();
    packages.sort();
    // Without a list, as after an older Vaultime read, every game counts as
    // read before.
    let first_reads = match (since, read_packages_in(conn)?) {
        (Some(_), Some(read)) => packages
            .iter()
            .filter(|package| !read.contains(*package))
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    Ok(ReadStart {
        since,
        moved_ms,
        clock,
        log: log.clone(),
        from_ms,
        packages,
        first_reads,
        first_from_ms,
    })
}

/// The packages the reads since the place began read, None when no read
/// kept the list.
fn read_packages_in(conn: &Connection) -> Result<Option<HashSet<String>>> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [USAGE_READ_PACKAGES_SETTING],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.and_then(|value| serde_json::from_str(&value).ok()))
}

/// Writes the sessions of this device's phone games that `events` hold,
/// with where the next read starts and the clock it counts in, in one
/// transaction. `events` hold the usage history from `start` up to `now_ms`,
/// in the order the phone recorded them, from one source or more, so the
/// same event may come twice. A session no later stretch can join is
/// written whole: its last stretch ended `USAGE_JOIN_GAP_MS` before
/// `now_ms` and no stretch of its game that is still open began within
/// `USAGE_JOIN_GAP_MS` of that end. One that may still go on is written
/// open, up to where the read counted it, and the next read continues it
/// and ends it once nothing can join it any more, with the totals it would
/// have had written whole. The next read starts at the first session that
/// stays open, so it reads it whole again. Play that a session read on
/// this phone before covers is never written again, see `covered`. Without
/// phone games nothing moves, so the first games picked bring the history
/// before them along. `start` is what
/// `read_start` gave for `clock` and `now_ms` when `events` were fetched.
/// Once a restore, another read or a game picked meanwhile changed it,
/// nothing is written and the next read starts over.
pub fn read(
    db: &Database,
    device_id: &str,
    start: ReadStart,
    clock: Option<PhoneClock>,
    events: &[RawUsageEvent],
    now_ms: i64,
) -> Result<UsageRead> {
    // The sessions are pinned with this device's key, which a restore swaps
    // and gives up again when it fails.
    let _ledger = crate::backup::ledger_moves(db);
    let read = db.with_transaction(|conn| {
        let current = read_start_in(conn, clock, &start.log, now_ms)?;
        let since = current.since;
        if current != start {
            return Ok(UsageRead {
                sessions: 0,
                read_until_ms: since,
                waiting: Vec::new(),
            });
        }
        let games = super::games::by_package(conn, Some(device_id))?;
        if games.is_empty() {
            return Ok(UsageRead {
                sessions: 0,
                read_until_ms: since,
                waiting: Vec::new(),
            });
        }
        if current.moved_ms != 0 {
            info!(
                "the phone's clock was set by {} s since the last read, which follows it",
                current.moved_ms / 1000
            );
        }
        let tracked: HashSet<String> = games.keys().cloned().collect();
        let phone_id = crate::db::repo::devices::phone_id_in(conn, device_id)?;
        let reader = Reader {
            device_id,
            phone_id: phone_id.as_deref(),
        };
        let events = to_count(events, &current, &tracked, now_ms);
        let mut found = sessions_of(stretches::in_front(&events, &tracked), now_ms);
        let mut tally = Tally::new(now_ms);
        go_on_with(conn, device_id, &current, &mut found, &mut tally, now_ms)?;
        for session in &found {
            let Some(game_id) = games.get(&session.package) else {
                continue;
            };
            if session.waiting {
                tally.waits(session.as_waiting(game_id));
            }
            let span = (session.start_ms(), session.end_ms());
            let rest;
            let session = match covered(conn, &session.package, &reader, span, &current)? {
                Cover::Whole => continue,
                Cover::None => session,
                Cover::Until(until) => match session.after(until) {
                    Some(after) => {
                        rest = after;
                        &rest
                    }
                    None => continue,
                },
            };
            write_session(conn, game_id, &reader, session, current.clock, now_ms)?;
            tally.changed += 1;
        }
        // Even before the place, as a read that follows the clock starts
        // only a minute before it.
        let read_until_ms = tally.waiting_from;
        keep_place(conn, &current, read_until_ms)?;
        Ok(UsageRead {
            sessions: tally.changed,
            read_until_ms: Some(read_until_ms),
            waiting: by_game(tally.waiting),
        })
    })?;
    if read.sessions > 0 {
        info!(
            "wrote, continued or ended {} sessions from the usage history",
            read.sessions
        );
    }
    Ok(read)
}

/// The events of `events` a read counts, each once and in order: those
/// from where the games read before start, and before that, back to where
/// Android's history begins, those of the games read the first time with
/// the phone's own events that end stretches. None past `now_ms`.
fn to_count(
    events: &[RawUsageEvent],
    current: &ReadStart,
    tracked: &HashSet<String>,
    now_ms: i64,
) -> Vec<RawUsageEvent> {
    let reads_back = |event: &RawUsageEvent| {
        !current.first_reads.is_empty()
            && event.at_ms >= current.first_from_ms
            && (current.first_reads.contains(&event.package) || !tracked.contains(&event.package))
    };
    let mut seen = HashSet::new();
    let mut events: Vec<RawUsageEvent> = events
        .iter()
        .filter(|event| {
            (current.since.is_none() || event.at_ms >= current.from_ms || reads_back(event))
                && event.at_ms <= now_ms
                && DateTime::from_timestamp_millis(event.at_ms).is_some()
        })
        .filter(|event| seen.insert(*event))
        .cloned()
        .collect();
    events.sort_by_key(|event| event.at_ms);
    events
}

/// Keeps where the next read starts, the clock it counts in and the games
/// read since the place began. A game the player removed stays read, so
/// picking it again never brings back what was removed with it.
fn keep_place(conn: &Connection, current: &ReadStart, read_until_ms: i64) -> Result<()> {
    settings::put_setting(conn, USAGE_READ_UNTIL_SETTING, &read_until_ms.to_string())?;
    clock::store_in(conn, current.clock)?;
    let mut read = read_packages_in(conn)?.unwrap_or_default();
    read.extend(current.packages.iter().cloned());
    let mut read: Vec<String> = read.into_iter().collect();
    read.sort();
    let read =
        serde_json::to_string(&read).map_err(|error| VaultimeError::Tracking(error.to_string()))?;
    settings::put_setting(conn, USAGE_READ_PACKAGES_SETTING, &read)
}

/// What a read changed and the play it holds open.
struct Tally {
    changed: usize,
    /// Where the next read starts, at the first play held open.
    waiting_from: i64,
    waiting: Vec<WaitingPlay>,
}

impl Tally {
    fn new(now_ms: i64) -> Self {
        Self {
            changed: 0,
            waiting_from: now_ms,
            waiting: Vec::new(),
        }
    }

    fn waits(&mut self, play: WaitingPlay) {
        self.waiting_from = self.waiting_from.min(play.from_ms);
        self.waiting.push(play);
    }
}

/// Continues the sessions earlier reads hold open with the sessions of
/// `found` that follow them, in the clock each was read in, and takes those
/// out of `found`. One that nothing follows any more ends where the read
/// that wrote it last counted it, once its game stayed away
/// `USAGE_JOIN_GAP_MS`.
fn go_on_with(
    conn: &Connection,
    device_id: &str,
    current: &ReadStart,
    found: &mut Vec<PhoneSession>,
    tally: &mut Tally,
    now_ms: i64,
) -> Result<()> {
    for held in held_in(conn, device_id)? {
        let moved = current.moved_since(held.read_in);
        let follows = found.iter().position(|session| {
            session.package == held.package
                && session.end_ms() >= held.start_ms.saturating_add(moved)
                && session.start_ms() - held.last_ms.saturating_add(moved) < USAGE_JOIN_GAP_MS
        });
        let Some(index) = follows else {
            if now_ms - held.last_ms.saturating_add(moved) >= USAGE_JOIN_GAP_MS {
                go_on(conn, &held, &[], true)?;
                tally.changed += 1;
            } else {
                tally.waits(held.as_waiting(moved));
            }
            continue;
        };
        let session = found.remove(index);
        let stretches: Vec<(i64, i64)> = session
            .stretches
            .iter()
            .map(|(from, to)| (from - moved, to - moved))
            .collect();
        if go_on(conn, &held, &stretches, !session.waiting)? {
            tally.changed += 1;
        }
        if session.waiting {
            tally.waits(session.as_waiting(&held.game_id));
        }
    }
    Ok(())
}

fn read_until_in(conn: &Connection) -> Result<Option<i64>> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [USAGE_READ_UNTIL_SETTING],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.and_then(|value| value.trim().parse().ok()))
}

/// The stretches of one game that make one session, and whether a later
/// stretch may still join it.
#[derive(Debug, PartialEq, Eq)]
struct PhoneSession {
    package: String,
    stretches: Vec<(i64, i64)>,
    waiting: bool,
}

impl PhoneSession {
    fn start_ms(&self) -> i64 {
        self.stretches.first().map_or(0, |stretch| stretch.0)
    }

    fn end_ms(&self) -> i64 {
        self.stretches.last().map_or(0, |stretch| stretch.1)
    }

    /// The part of it after `until_ms`, None when nothing is left.
    fn after(&self, until_ms: i64) -> Option<Self> {
        let stretches: Vec<(i64, i64)> = self
            .stretches
            .iter()
            .filter(|(_, to)| *to > until_ms)
            .map(|(from, to)| ((*from).max(until_ms), *to))
            .collect();
        (!stretches.is_empty()).then(|| Self {
            package: self.package.clone(),
            stretches,
            waiting: self.waiting,
        })
    }

    fn as_waiting(&self, game_id: &str) -> WaitingPlay {
        WaitingPlay {
            game_id: game_id.to_owned(),
            from_ms: self.start_ms(),
            until_ms: self.end_ms(),
            in_front_ms: self.stretches.iter().map(|(from, to)| to - from).sum(),
        }
    }
}

/// Joins the stretches of each game less than `USAGE_JOIN_GAP_MS` apart
/// into sessions, a stretch still open up to `now_ms`. The last session of
/// a game waits while its game is still in front or left it less than
/// `USAGE_JOIN_GAP_MS` before `now_ms`.
fn sessions_of(in_front: InFront, now_ms: i64) -> Vec<PhoneSession> {
    let InFront { closed, open } = in_front;
    let mut by_game: BTreeMap<String, Vec<(i64, i64)>> = BTreeMap::new();
    for stretch in closed {
        by_game
            .entry(stretch.package)
            .or_default()
            .push((stretch.from_ms, stretch.to_ms));
    }
    for (package, from) in &open {
        by_game
            .entry(package.clone())
            .or_default()
            .push((*from, now_ms.max(*from)));
    }
    let mut sessions = Vec::new();
    for (package, mut stretches) in by_game {
        stretches.sort_unstable();
        let mut joined: Vec<Vec<(i64, i64)>> = Vec::new();
        for stretch in stretches {
            match joined.last_mut() {
                Some(session)
                    if session
                        .last()
                        .is_some_and(|last| stretch.0 - last.1 < USAGE_JOIN_GAP_MS) =>
                {
                    session.push(stretch);
                }
                _ => joined.push(vec![stretch]),
            }
        }
        let still_open = open.contains_key(&package);
        let count = joined.len();
        for (index, stretches) in joined.into_iter().enumerate() {
            let end = stretches.last().map_or(now_ms, |last| last.1);
            let waiting = index + 1 == count && (still_open || now_ms - end < USAGE_JOIN_GAP_MS);
            sessions.push(PhoneSession {
                package: package.clone(),
                stretches,
                waiting,
            });
        }
    }
    sessions
}

/// The play that waits, one entry per game, the earliest first.
fn by_game(waiting: Vec<WaitingPlay>) -> Vec<WaitingPlay> {
    let mut by_game: BTreeMap<String, WaitingPlay> = BTreeMap::new();
    for play in waiting {
        by_game
            .entry(play.game_id.clone())
            .and_modify(|known| {
                known.from_ms = known.from_ms.min(play.from_ms);
                known.until_ms = known.until_ms.max(play.until_ms);
                known.in_front_ms += play.in_front_ms;
            })
            .or_insert(play);
    }
    let mut plays: Vec<WaitingPlay> = by_game.into_values().collect();
    plays.sort_by_key(|play| play.from_ms);
    plays
}

/// A session of this device that an earlier read wrote open, as its game
/// could still come back. Its times lie in the clock it was read in.
struct Held {
    id: String,
    game_id: String,
    package: String,
    start_ms: i64,
    /// The time of its newest event, up to which it counts.
    last_ms: i64,
    /// The runtime its newest event counted.
    counted_ms: i64,
    read_in: Option<PhoneClock>,
}

impl Held {
    /// The play it holds, its times moved by `moved` into the clock now.
    fn as_waiting(&self, moved: i64) -> WaitingPlay {
        WaitingPlay {
            game_id: self.game_id.clone(),
            from_ms: self.start_ms.saturating_add(moved),
            until_ms: self.last_ms.saturating_add(moved),
            in_front_ms: self.counted_ms,
        }
    }
}

/// The sessions of `device_id` that its reads hold open, without those a
/// restore brought back, see `integrity::ledger::pinned_before_a_handover`.
/// Those stay as they are and cover their play up to their newest event, see
/// `covered`.
fn held_in(conn: &Connection, device_id: &str) -> Result<Vec<Held>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT sessions.id, sessions.game_id,
                json_extract(started.payload_json, '$.package'),
                started.event_time_wall,
                (SELECT last.event_time_wall FROM session_events last
                  WHERE last.session_id = sessions.id ORDER BY last.sequence DESC LIMIT 1),
                sessions.runtime_ms,
                json_extract(started.payload_json, '$.{READ_CLOCK_FIELD}.boot'),
                json_extract(started.payload_json, '$.{READ_CLOCK_FIELD}.started_ms')
           FROM sessions INDEXED BY idx_sessions_running
           JOIN session_events started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE sessions.ended_at_wall IS NULL AND sessions.device_id = ?1
            AND json_extract(started.payload_json, '$.source') = ?2
          ORDER BY sessions.started_at_wall"
    ))?;
    let rows = stmt
        .query_map(params![device_id, USAGE_SOURCE], |row| {
            let read_in = match (row.get::<_, Option<i64>>(6)?, row.get(7)?) {
                (Some(boot), Some(started_ms)) => Some(PhoneClock { boot, started_ms }),
                _ => None,
            };
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                read_in,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut held = Vec::with_capacity(rows.len());
    for row in rows {
        if !integrity::ledger::pinned_before_a_handover(conn, &row.0)? {
            held.push(row);
        }
    }
    held.into_iter()
        .map(
            |(id, game_id, package, started, last, counted_ms, read_in)| {
                let (Some(start_ms), Some(last_ms)) =
                    (slices::wall_ms(&started), slices::wall_ms(&last))
                else {
                    return Err(VaultimeError::Tracking(format!(
                        "the open session {id} holds a time that does not read"
                    )));
                };
                Ok(Held {
                    id,
                    game_id,
                    package: package.unwrap_or_default(),
                    start_ms,
                    last_ms,
                    counted_ms,
                    read_in,
                })
            },
        )
        .collect()
}

/// Continues `held` with `stretches` of the same play, in its own clock,
/// and ends it when `ends`. Whether it changed.
fn go_on(conn: &Connection, held: &Held, stretches: &[(i64, i64)], ends: bool) -> Result<bool> {
    let (counted, last, appended) = append_stretches(
        conn,
        &held.id,
        held.start_ms,
        (held.counted_ms, held.last_ms),
        stretches,
        ends,
    )?;
    if !appended {
        return Ok(false);
    }
    finish_row(conn, &held.id, counted, ends.then_some(last))?;
    Ok(true)
}

/// The device a read runs on, and the phone it is, where it noted one.
struct Reader<'a> {
    device_id: &'a str,
    phone_id: Option<&'a str>,
}

/// How much of a session sessions read before cover.
#[derive(Debug, PartialEq, Eq)]
enum Cover {
    None,
    Whole,
    /// Only sessions left open for good, up to this moment, their newest
    /// event: those an earlier install on the phone left, which is gone, and
    /// those a restore brought back here. Nothing ends them, and the play
    /// after it counts as the rest of this session.
    Until(i64),
}

/// Whether a session of `package` read on this phone before already covers
/// part of the time from `start_ms` to `end_ms`, as when the same days are
/// read again. A session read by this device counts, and one an earlier
/// install of Vaultime on the same phone read, whose start names the same
/// phone id, so a phone set up again never writes the days that one read,
/// whatever it is called. One that install left open covers only up to its
/// newest event, and so does one of this device that a restore brought
/// back open. It covers the span it was read with, from its
/// start to its first end, or to its newest event while a read holds it
/// open, so a correction that shortened it brings none of its time back,
/// and a session the player added or timed keeps no read play out. The span
/// moves as far as Android moved its history since that session was read,
/// see `ReadStart::moved_since`.
fn covered(
    conn: &Connection,
    package: &str,
    reader: &Reader,
    (start_ms, end_ms): (i64, i64),
    current: &ReadStart,
) -> Result<Cover> {
    let mut stmt = conn.prepare(&format!(
        "SELECT started.event_time_wall,
                COALESCE(
                    (SELECT ended.event_time_wall FROM session_events ended
                      WHERE ended.session_id = started.session_id AND ended.event_type = 'ended'
                      ORDER BY ended.sequence LIMIT 1),
                    CASE WHEN sessions.ended_at_wall IS NULL THEN
                        (SELECT last.event_time_wall FROM session_events last
                          WHERE last.session_id = started.session_id
                          ORDER BY last.sequence DESC LIMIT 1)
                    END),
                json_extract(started.payload_json, '$.{READ_CLOCK_FIELD}.boot'),
                json_extract(started.payload_json, '$.{READ_CLOCK_FIELD}.started_ms'),
                sessions.ended_at_wall IS NULL, sessions.device_id = ?3, sessions.id
           FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE json_extract(started.payload_json, '$.source') = ?2
            AND json_extract(started.payload_json, '$.package') = ?1
            AND (sessions.device_id = ?3
                 OR json_extract(started.payload_json, '$.{PHONE_ID_FIELD}') = ?4)"
    ))?;
    let rows = stmt
        .query_map(
            params![package, USAGE_SOURCE, reader.device_id, reader.phone_id],
            |row| {
                // Every install on one phone counts the same starts of it.
                let read_in = match (row.get::<_, Option<i64>>(2)?, row.get(3)?) {
                    (Some(boot), Some(started_ms)) => Some(PhoneClock { boot, started_ms }),
                    _ => None,
                };
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    read_in,
                    (row.get::<_, bool>(4)?, row.get::<_, bool>(5)?),
                    row.get::<_, String>(6)?,
                ))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut until = None;
    for (started, ended, read_in, (open, own), id) in &rows {
        let left_open = *open && (!own || integrity::ledger::pinned_before_a_handover(conn, id)?);
        let Some(from) = slices::wall_ms(started) else {
            continue;
        };
        let to = ended.as_deref().and_then(slices::wall_ms).unwrap_or(from);
        let moved = current.moved_since(*read_in);
        let (from, to) = (from.saturating_add(moved), to.saturating_add(moved));
        if from < end_ms && to > start_ms {
            if !left_open {
                return Ok(Cover::Whole);
            }
            until = until.max(Some(to));
        }
    }
    Ok(match until {
        Some(until) if until < end_ms => Cover::Until(until),
        Some(_) => Cover::Whole,
        None => Cover::None,
    })
}

fn wall(ms: i64) -> Result<String> {
    DateTime::from_timestamp_millis(ms)
        .map(integrity::format_timestamp)
        .ok_or_else(|| VaultimeError::Tracking(format!("a usage time out of range: {ms}")))
}

/// Writes `session` as the tracker would have: a start, a checkpoint at the
/// end of each stretch, a gap that counts nowhere before each one after the
/// first, and an end once nothing can join it, all at their own times. One
/// that waits stays open up to its last checkpoint. A phone tells no app
/// about touches, so all of it is active time. The start notes the phone's
/// `clock` it was read in and the phone's id.
fn write_session(
    conn: &Connection,
    game_id: &str,
    reader: &Reader,
    session: &PhoneSession,
    clock: Option<PhoneClock>,
    now_ms: i64,
) -> Result<()> {
    let id = uuid::Uuid::new_v4().to_string();
    let start_ms = session.start_ms();
    conn.execute(
        "INSERT INTO sessions
            (id, game_id, device_id, started_at_wall, integrity_status, closed_cleanly)
         VALUES (?1, ?2, ?3, ?4, ?5, 0)",
        params![id, game_id, reader.device_id, wall(start_ms)?, STATUS_LOCAL],
    )?;

    let mut start = json!({
        "game_id": game_id,
        "device_id": reader.device_id,
        "integrity_status": STATUS_LOCAL,
        "source": USAGE_SOURCE,
        "package": session.package,
        "read_at_wall": wall(now_ms)?,
    });
    integrity::ledger::note_start(&mut start)?;
    if let Some(clock) = clock {
        start[READ_CLOCK_FIELD] = json!(clock);
    }
    if let Some(phone_id) = reader.phone_id {
        start[PHONE_ID_FIELD] = json!(phone_id);
    }
    append(conn, &id, "started", start_ms, 0, &start)?;
    let ends = !session.waiting;
    let (counted, last, _) =
        append_stretches(conn, &id, start_ms, (0, start_ms), &session.stretches, ends)?;
    finish_row(conn, &id, counted, ends.then_some(last))
}

/// Appends the parts of `stretches` past `last_ms` to a session that began
/// at `start_ms` and whose newest event, at `last_ms`, counted `counted_ms`:
/// a gap that counts nowhere before each stretch that begins after it, and a
/// checkpoint at the end of each, the last an end when `ends`. A session
/// that ends with nothing new ends at `last_ms`. The counted time and the
/// newest event's time after it, and whether it appended any.
fn append_stretches(
    conn: &Connection,
    session_id: &str,
    start_ms: i64,
    (mut counted, mut last): (i64, i64),
    stretches: &[(i64, i64)],
    ends: bool,
) -> Result<(i64, i64, bool)> {
    let new: Vec<(i64, i64)> = stretches
        .iter()
        .copied()
        .filter(|(_, to)| *to > last)
        .collect();
    for (index, &(from, to)) in new.iter().enumerate() {
        if from > last {
            append(
                conn,
                session_id,
                "tracking_gap",
                from,
                counted,
                &json!({ "wall_gap_ms": from - last }),
            )?;
            counted += to - from;
        } else {
            counted += to - last;
        }
        last = to;
        if ends && index + 1 == new.len() {
            append_end(conn, session_id, last, counted)?;
        } else {
            let checkpoint = json!({
                "runtime_ms": counted,
                "active_ms": counted,
                "idle_ms": 0,
                "wall_elapsed_ms": to - start_ms,
                "drift_ms": 0,
                "integrity_status": STATUS_LOCAL,
            });
            append(conn, session_id, "heartbeat", to, counted, &checkpoint)?;
        }
    }
    if ends && new.is_empty() {
        append_end(conn, session_id, last, counted)?;
    }
    Ok((counted, last, ends || !new.is_empty()))
}

fn append_end(conn: &Connection, session_id: &str, at_ms: i64, counted: i64) -> Result<()> {
    let end = json!({
        "runtime_ms": counted,
        "active_ms": counted,
        "idle_ms": 0,
        "integrity_status": STATUS_LOCAL,
        "closed_cleanly": true,
    });
    append(conn, session_id, "ended", at_ms, counted, &end)
}

/// Gives a session's row the totals of its newest event, and its end at
/// `end_ms` once it has one, then places its time again.
fn finish_row(
    conn: &Connection,
    session_id: &str,
    counted: i64,
    end_ms: Option<i64>,
) -> Result<()> {
    let ended_at_wall = end_ms.map(wall).transpose()?;
    let updated = conn.execute(
        "UPDATE sessions
             SET ended_at_wall = ?1, elapsed_monotonic_ms = ?2, active_ms = ?2, idle_ms = 0,
                 runtime_ms = ?2, closed_cleanly = ?3
             WHERE id = ?4 AND ended_at_wall IS NULL",
        params![ended_at_wall, counted, end_ms.is_some(), session_id],
    )?;
    if updated != 1 {
        return Err(VaultimeError::Tracking(format!(
            "the read session {session_id} is gone or ended already"
        )));
    }
    slices::rebuild_session_and_around(conn, session_id)
}

fn append(
    conn: &Connection,
    session_id: &str,
    event_type: &str,
    at_ms: i64,
    counted_ms: i64,
    payload: &Value,
) -> Result<()> {
    integrity::append_session_event(
        conn,
        session_id,
        event_type,
        &wall(at_ms)?,
        Some(counted_ms),
        &payload.to_string(),
    )
}
