// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sessions from the stretches in front, written into the history.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::DateTime;
use log::info;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

use super::clock::{self, PhoneClock};
use super::events::RawUsageEvent;
use super::stretches::{self, InFront};
use crate::constants::{
    CHECKPOINT_PIN_INTERVAL_SECS, USAGE_FIRST_READ_MS, USAGE_JOIN_GAP_MS, USAGE_READ_UNTIL_SETTING,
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

/// What a read of the usage history did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct UsageRead {
    /// The sessions it wrote.
    pub sessions: usize,
    /// Up to where the usage history is read, in milliseconds since 1970,
    /// None while no read counted yet.
    pub read_until_ms: Option<i64>,
    /// Play the read holds back, as it may still go on, by game, which the
    /// pages show until a later read writes it.
    pub waiting: Vec<WaitingPlay>,
}

/// Play of one game that a read holds back, as a later stretch may join it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct WaitingPlay {
    pub game_id: String,
    /// When it began, in milliseconds since 1970.
    pub from_ms: i64,
    /// When the game last left the front, the read for one still there,
    /// so a read `USAGE_JOIN_GAP_MS` later writes it.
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
/// stopped and how far the phone's clock was set since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadStart {
    /// Where the last read stopped, moved as Android moved its history
    /// since, None for a first read.
    since: Option<i64>,
    /// How far Android moved its stored history since the last read.
    moved_ms: i64,
    /// The phone's clock the read counts in.
    clock: Option<PhoneClock>,
    /// Where the history is fetched from.
    pub from_ms: i64,
}

/// Where a read at `now_ms` starts, with the phone's clock at `clock`. Within
/// one start of the phone the place the last read stopped moves as far as
/// the clock was set since, as Android moved its history, and the read
/// starts `USAGE_REREAD_FOLLOWED_MS` before it. Otherwise it starts
/// `reread_from` the place. A place past `now_ms`, left by a clock that ran
/// ahead, counts as none, so the play after the clock came back is read.
/// While the clock lies no more than `USAGE_CLOCK_SET_MS` from the one kept
/// with the place, the read counts in that one, as Android moves nothing
/// until the difference grows past it.
pub fn read_start(db: &Database, clock: Option<PhoneClock>, now_ms: i64) -> Result<ReadStart> {
    db.with_conn(|conn| read_start_in(conn, clock, now_ms))
}

fn read_start_in(conn: &Connection, clock: Option<PhoneClock>, now_ms: i64) -> Result<ReadStart> {
    let kept = clock::stored_in(conn)?;
    let followed = match (clock, kept) {
        (Some(clock), Some(earlier)) => clock.set_since(earlier),
        _ => None,
    };
    let clock = if followed == Some(0) { kept } else { clock };
    let moved_ms = followed.unwrap_or(0);
    let since = read_until_in(conn)?
        .map(|place| place.saturating_add(moved_ms))
        .filter(|since| *since <= now_ms);
    let from_ms = match (since, followed) {
        (None, _) => now_ms.saturating_sub(USAGE_FIRST_READ_MS),
        (Some(since), Some(_)) => since.saturating_sub(USAGE_REREAD_FOLLOWED_MS),
        (Some(since), None) => reread_from(since),
    };
    Ok(ReadStart {
        since,
        moved_ms,
        clock,
        from_ms,
    })
}

/// Writes the sessions of this device's phone games that `events` finish,
/// with where the next read starts and the clock it counts in, in one
/// transaction. `events` hold the usage history from `start` up to `now_ms`,
/// in the order the phone recorded them, from one source or more, so the
/// same event may come twice. A session is written once no later stretch
/// can join it: its last stretch ended `USAGE_JOIN_GAP_MS` before `now_ms`
/// and no stretch of its game that is still open began within
/// `USAGE_JOIN_GAP_MS` of that end. The next read starts
/// at the first stretch that waits, so none is cut in two, and a session
/// that one of its game already covers is never written again, nor play a
/// first read finds before `first_read_floors`. Without phone games nothing
/// moves, so the first games picked bring the history before them along.
/// `start` is what `read_start` gave for `clock` and `now_ms` when `events`
/// were fetched. Once a restore or another read changed it, nothing is
/// written and the next read starts over.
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
        let current = read_start_in(conn, clock, now_ms)?;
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
        let floors = if since.is_none() {
            first_read_floors(conn, device_id, now_ms)?
        } else {
            HashMap::new()
        };
        let mut seen = HashSet::new();
        let mut events: Vec<RawUsageEvent> = events
            .iter()
            .filter(|event| {
                (since.is_none() || event.at_ms >= current.from_ms)
                    && floors
                        .get(&event.package)
                        .is_none_or(|floor| event.at_ms >= *floor)
                    && event.at_ms <= now_ms
                    && DateTime::from_timestamp_millis(event.at_ms).is_some()
            })
            .filter(|event| seen.insert(*event))
            .cloned()
            .collect();
        events.sort_by_key(|event| event.at_ms);

        let (ready, waiting, waiting_from) =
            sessions_of(stretches::in_front(&events, &tracked), now_ms);
        let mut written = 0;
        for session in &ready {
            let Some(game_id) = games.get(&session.package) else {
                continue;
            };
            let span = (session.start_ms(), session.end_ms());
            if covered(
                conn,
                game_id,
                device_id,
                span,
                current.clock,
                current.moved_ms,
            )? {
                continue;
            }
            write_session(conn, game_id, device_id, session, current.clock, now_ms)?;
            written += 1;
        }
        // Even before the place, as a read that follows the clock starts
        // only a minute before it.
        let read_until_ms = waiting_from;
        settings::put_setting(conn, USAGE_READ_UNTIL_SETTING, &read_until_ms.to_string())?;
        clock::store_in(conn, current.clock)?;
        Ok(UsageRead {
            sessions: written,
            read_until_ms: Some(read_until_ms),
            waiting: waiting_plays(&waiting, &games),
        })
    })?;
    if read.sessions > 0 {
        info!("wrote {} sessions from the usage history", read.sessions);
    }
    Ok(read)
}

/// Where the first read of this device starts for each package: at the
/// newest end of a session read before of that package by a device of this
/// one's name, so a phone set up again under a new id never writes the days
/// its earlier install read once that one's backup came here. The name is
/// the maker and the model unless the player gave one, and a new install
/// starts with it again, so a tablet's play never hides this phone's own.
/// Two phones of one model and name count as one here, and a phone that was
/// given another name gets no floor until it takes that name again. Empty once this device read a session itself, as after a
/// restore, where `covered` keeps the restored sessions out. An end past
/// `now_ms` counts as none, like a place past it.
fn first_read_floors(
    conn: &Connection,
    device_id: &str,
    now_ms: i64,
) -> Result<HashMap<String, i64>> {
    let mut stmt = conn.prepare(
        "SELECT sessions.device_id, json_extract(started.payload_json, '$.package'),
                (SELECT ended.event_time_wall FROM session_events ended
                  WHERE ended.session_id = started.session_id AND ended.event_type = 'ended'
                  ORDER BY ended.sequence LIMIT 1)
           FROM session_events started
           JOIN sessions ON sessions.id = started.session_id
           JOIN devices ON devices.id = sessions.device_id
          WHERE started.event_type = 'started'
            AND json_extract(started.payload_json, '$.source') = ?1
            AND devices.name = (SELECT name FROM devices WHERE id = ?2)",
    )?;
    let rows = stmt
        .query_map(params![USAGE_SOURCE, device_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.iter().any(|(device, _, _)| device == device_id) {
        return Ok(HashMap::new());
    }
    let mut floors: HashMap<String, i64> = HashMap::new();
    for (_, package, ended) in rows {
        let (Some(package), Some(end)) = (package, ended.as_deref().and_then(slices::wall_ms))
        else {
            continue;
        };
        if end <= now_ms {
            let floor = floors.entry(package).or_insert(end);
            *floor = (*floor).max(end);
        }
    }
    Ok(floors)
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

/// The stretches of one game that make one session.
#[derive(Debug, PartialEq, Eq)]
struct PhoneSession {
    package: String,
    stretches: Vec<(i64, i64)>,
}

impl PhoneSession {
    fn start_ms(&self) -> i64 {
        self.stretches.first().map_or(0, |stretch| stretch.0)
    }

    fn end_ms(&self) -> i64 {
        self.stretches.last().map_or(0, |stretch| stretch.1)
    }
}

/// Joins the stretches of each game less than `USAGE_JOIN_GAP_MS` apart
/// into sessions. Returns those no later stretch can join, those that wait
/// with the stretches still open up to `now_ms`, and where the next read
/// starts so the waiting ones are read whole again.
fn sessions_of(in_front: InFront, now_ms: i64) -> (Vec<PhoneSession>, Vec<PhoneSession>, i64) {
    let InFront { closed, open } = in_front;
    let mut waiting: Vec<PhoneSession> = open
        .iter()
        .map(|(package, from)| PhoneSession {
            package: package.clone(),
            stretches: vec![(*from, now_ms.max(*from))],
        })
        .collect();
    let mut by_game: BTreeMap<String, Vec<(i64, i64)>> = BTreeMap::new();
    for stretch in closed {
        by_game
            .entry(stretch.package)
            .or_default()
            .push((stretch.from_ms, stretch.to_ms));
    }
    let mut ready = Vec::new();
    let mut waiting_from = open.values().copied().fold(now_ms, i64::min);
    for (package, mut stretches) in by_game {
        stretches.sort_unstable();
        let mut sessions: Vec<Vec<(i64, i64)>> = Vec::new();
        for stretch in stretches {
            match sessions.last_mut() {
                Some(session)
                    if session
                        .last()
                        .is_some_and(|last| stretch.0 - last.1 < USAGE_JOIN_GAP_MS) =>
                {
                    session.push(stretch);
                }
                _ => sessions.push(vec![stretch]),
            }
        }
        let still_open = open.get(&package).copied();
        for stretches in sessions {
            let session = PhoneSession {
                package: package.clone(),
                stretches,
            };
            let end = session.end_ms();
            let joinable = now_ms - end < USAGE_JOIN_GAP_MS
                || still_open.is_some_and(|from| from - end < USAGE_JOIN_GAP_MS);
            if joinable {
                waiting_from = waiting_from.min(session.start_ms());
                waiting.push(session);
            } else {
                ready.push(session);
            }
        }
    }
    (ready, waiting, waiting_from)
}

/// The play `waiting` holds back, one entry per game of `games`, which maps
/// packages to games, the earliest first.
fn waiting_plays(waiting: &[PhoneSession], games: &HashMap<String, String>) -> Vec<WaitingPlay> {
    let mut by_game: BTreeMap<&str, WaitingPlay> = BTreeMap::new();
    for session in waiting {
        let Some(game_id) = games.get(&session.package) else {
            continue;
        };
        let in_front_ms: i64 = session.stretches.iter().map(|(from, to)| to - from).sum();
        by_game
            .entry(game_id)
            .and_modify(|play| {
                play.from_ms = play.from_ms.min(session.start_ms());
                play.until_ms = play.until_ms.max(session.end_ms());
                play.in_front_ms += in_front_ms;
            })
            .or_insert_with(|| WaitingPlay {
                game_id: game_id.clone(),
                from_ms: session.start_ms(),
                until_ms: session.end_ms(),
                in_front_ms,
            });
    }
    let mut plays: Vec<WaitingPlay> = by_game.into_values().collect();
    plays.sort_by_key(|play| play.from_ms);
    plays
}

/// Whether a session read from the usage history before already covers part
/// of the time from `start_ms` to `end_ms`, as when the same days are read
/// again. It covers the span it was read with, from its start to its first
/// end, so a correction that shortened it brings none of its time back, and a
/// session the player added or timed keeps no read play out. The span moves
/// as far as Android moved its history since that session was read: by how
/// far `clock` lies from the clock this device read it in, within one start
/// of the phone, else by `moved_ms`, the change since the last read.
fn covered(
    conn: &Connection,
    game_id: &str,
    device_id: &str,
    (start_ms, end_ms): (i64, i64),
    clock: Option<PhoneClock>,
    moved_ms: i64,
) -> Result<bool> {
    let mut stmt = conn.prepare(&format!(
        "SELECT started.event_time_wall,
                (SELECT ended.event_time_wall FROM session_events ended
                  WHERE ended.session_id = started.session_id AND ended.event_type = 'ended'
                  ORDER BY ended.sequence LIMIT 1),
                sessions.device_id = ?3,
                json_extract(started.payload_json, '$.{READ_CLOCK_FIELD}.boot'),
                json_extract(started.payload_json, '$.{READ_CLOCK_FIELD}.started_ms')
           FROM session_events started
           JOIN sessions ON sessions.id = started.session_id
          WHERE sessions.game_id = ?1 AND started.event_type = 'started'
            AND json_extract(started.payload_json, '$.source') = ?2"
    ))?;
    let rows = stmt
        .query_map(params![game_id, USAGE_SOURCE, device_id], |row| {
            // Another device's count of starts tells nothing about this one's.
            let read_here: bool = row.get(2)?;
            let read_in = match (row.get::<_, Option<i64>>(3)?, row.get(4)?) {
                (Some(boot), Some(started_ms)) if read_here => {
                    Some(PhoneClock { boot, started_ms })
                }
                _ => None,
            };
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                read_in,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.iter().any(|(started, ended, read_in)| {
        let Some(from) = slices::wall_ms(started) else {
            return false;
        };
        let to = ended.as_deref().and_then(slices::wall_ms).unwrap_or(from);
        let moved = clock
            .zip(*read_in)
            .and_then(|(clock, read_in)| clock.moved_since(read_in))
            .unwrap_or(moved_ms);
        from.saturating_add(moved) < end_ms && to.saturating_add(moved) > start_ms
    }))
}

fn wall(ms: i64) -> Result<String> {
    DateTime::from_timestamp_millis(ms)
        .map(integrity::format_timestamp)
        .ok_or_else(|| VaultimeError::Tracking(format!("a usage time out of range: {ms}")))
}

/// Writes `session` as the tracker would have: a start, a checkpoint at the
/// end of each stretch, a gap that counts nowhere before each one after the
/// first, and an end, all at their own times. A phone tells no app about
/// touches, so all of it is active time. The start notes the phone's
/// `clock` it was read in.
fn write_session(
    conn: &Connection,
    game_id: &str,
    device_id: &str,
    session: &PhoneSession,
    clock: Option<PhoneClock>,
    now_ms: i64,
) -> Result<()> {
    let id = uuid::Uuid::new_v4().to_string();
    let start_ms = session.start_ms();
    let runtime_ms: i64 = session.stretches.iter().map(|(from, to)| to - from).sum();
    let started_at_wall = wall(start_ms)?;
    conn.execute(
        "INSERT INTO sessions
            (id, game_id, device_id, started_at_wall, ended_at_wall,
             elapsed_monotonic_ms, active_ms, idle_ms, runtime_ms,
             integrity_status, closed_cleanly)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, 0, ?6, ?7, 1)",
        params![
            id,
            game_id,
            device_id,
            started_at_wall,
            wall(session.end_ms())?,
            runtime_ms,
            STATUS_LOCAL
        ],
    )?;

    let mut start = json!({
        "game_id": game_id,
        "device_id": device_id,
        "integrity_status": STATUS_LOCAL,
        "source": USAGE_SOURCE,
        "package": session.package,
        "read_at_wall": wall(now_ms)?,
    });
    start[integrity::ledger::CHECKPOINT_PIN_FIELD] = json!(CHECKPOINT_PIN_INTERVAL_SECS);
    if let Some(clock) = clock {
        start[READ_CLOCK_FIELD] = json!(clock);
    }
    append(conn, &id, "started", start_ms, 0, &start)?;

    let mut counted = 0;
    let mut previous_end = start_ms;
    for (index, &(from, to)) in session.stretches.iter().enumerate() {
        if index > 0 {
            append(
                conn,
                &id,
                "tracking_gap",
                from,
                counted,
                &json!({ "wall_gap_ms": from - previous_end }),
            )?;
        }
        counted += to - from;
        previous_end = to;
        if index + 1 == session.stretches.len() {
            let end = json!({
                "runtime_ms": counted,
                "active_ms": counted,
                "idle_ms": 0,
                "integrity_status": STATUS_LOCAL,
                "closed_cleanly": true,
            });
            append(conn, &id, "ended", to, counted, &end)?;
        } else {
            let checkpoint = json!({
                "runtime_ms": counted,
                "active_ms": counted,
                "idle_ms": 0,
                "wall_elapsed_ms": to - start_ms,
                "drift_ms": 0,
                "integrity_status": STATUS_LOCAL,
            });
            append(conn, &id, "heartbeat", to, counted, &checkpoint)?;
        }
    }
    slices::rebuild_session_and_around(conn, &id)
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
