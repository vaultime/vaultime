// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sessions from the stretches in front, written into the history.

use std::collections::{BTreeMap, HashSet};

use chrono::DateTime;
use log::{info, warn};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::clock::{self, ClockLog, Following, Known, PhoneClock, Place, Shown};
use super::events::{RawUsageEvent, UsageKind};
use super::stretches::{self, InFront};
use crate::constants::{
    USAGE_CLOCK_GUESS_SETTING, USAGE_CLOCK_SET_MS, USAGE_FIRST_READ_MS, USAGE_JOIN_GAP_MS,
    USAGE_READ_PACKAGES_SETTING, USAGE_READ_UNTIL_SETTING, USAGE_REREAD_FOLLOWED_MS,
    USAGE_REREAD_MARGIN_MS,
};
use crate::db::connection::Database;
use crate::db::repo::settings;
use crate::error::{Result, VaultimeError};
use crate::integrity::{self, STATUS_LOCAL};
use crate::playtime::slices;

/// What the start of a session read from the usage history names as its
/// source.
pub const USAGE_SOURCE: &str = "android_usage";

/// The condition that `started`, the first event of a session, began a
/// session a phone's usage read wrote: the condition of
/// `idx_read_starts_by_app`, which a read names in full to use it, ahead of
/// every other term that reads the payload. A payload that is not JSON names
/// no source, so a damaged start fails no read.
pub const READ_START: &str = "started.sequence = 1
        AND CASE WHEN json_valid(started.payload_json)
            THEN json_extract(started.payload_json, '$.source') END = 'android_usage'";

/// The field of a read session's start with the phone's clock its times
/// count in, so a later read finds it where Android moved it since. A read
/// session lies in one clock: one that changes, by a set or a restart, ends
/// the session and the play goes on in a new one. A session written before
/// reads followed the clock to each event names the clock of the read,
/// whose times it kept.
pub(super) const READ_CLOCK_FIELD: &str = "read_clock";

/// The field of a read session's start with how far the phone's clock was
/// set since the play before it ended, which the session goes on from,
/// positive for ahead.
pub const CLOCK_SET_FIELD: &str = "clock_set_ms";

/// The field of a read session's start with where it began on the phone's
/// own timeline, see `clock::Place`, pinned with the session, or null where
/// the read cannot tell, see `Placing::placed`: play of an earlier start
/// before the clock log began, play under a count of starts that holds two
/// starts, and a line of the usage journal it cannot move into the clock
/// now. A read session lies in one clock, so on the timeline it runs on
/// from there as far as it runs in what the clock showed. Copies of one
/// play a phone read twice lie at one place, and the parts of one play,
/// which a read ends where the clock changed, one after another, see
/// `copies`. A session written before reads pinned it has none.
pub const TIMELINE_FIELD: &str = "timeline";

/// The field of the checkpoint or end of a stretch whose times the read could
/// only guess, as the clock log does not tell how far the phone's clock was
/// set around it.
pub const CLOCK_GUESSED_FIELD: &str = "clock_guessed";

/// The field of a read session's start with the id of the phone it was read
/// on, see `phone_id`, hashed and pinned with the session, so the play of
/// one phone counts once across its installs by what each session says of
/// itself.
pub const PHONE_ID_FIELD: &str = "phone_id";

/// The field of a read session's start that names the session it corrects:
/// one this phone never adds to again, as a restore brought it back open,
/// which a correction leaves as it is and writes a copy of instead, see
/// `corrections::write_copy`. Such a copy covers the play a later read finds
/// only up to where it ends, as the session it corrects does, see `covered`.
pub const CORRECTS_FIELD: &str = "corrects";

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
    /// Play this phone wrote with times it could only guess, which may show
    /// twice, until the player hides the line about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub clock_guess: Option<ClockGuess>,
}

/// Where play lies that a phone wrote with times it could only guess, as
/// when its clock may have been set while Vaultime was stopped, by what the
/// clock showed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ClockGuess {
    /// Each stretch of it, in order and apart, so play guessed on days far
    /// apart is named apart.
    pub plays: Vec<GuessedPlay>,
}

/// One stretch of play a phone wrote with times it could only guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct GuessedPlay {
    /// When it began, in milliseconds since 1970.
    pub from_ms: i64,
    /// When it ended, in milliseconds since 1970.
    pub until_ms: i64,
}

impl ClockGuess {
    /// The guess of `spans`, each a start and an end, those that meet joined.
    pub fn of(spans: impl IntoIterator<Item = (i64, i64)>) -> Self {
        let mut spans: Vec<(i64, i64)> = spans.into_iter().collect();
        spans.sort_unstable();
        let mut plays: Vec<GuessedPlay> = Vec::with_capacity(spans.len());
        for (from_ms, until_ms) in spans {
            match plays.last_mut() {
                Some(last) if from_ms <= last.until_ms => {
                    last.until_ms = last.until_ms.max(until_ms);
                }
                _ => plays.push(GuessedPlay { from_ms, until_ms }),
            }
        }
        Self { plays }
    }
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

/// The play this phone wrote with times it could only guess, until the
/// player hides the line about it.
pub fn clock_guess(db: &Database) -> Result<Option<ClockGuess>> {
    db.with_conn(clock_guess_in)
}

fn clock_guess_in(conn: &Connection) -> Result<Option<ClockGuess>> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [USAGE_CLOCK_GUESS_SETTING],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.and_then(|value| serde_json::from_str(&value).ok()))
}

/// Takes the line about guessed times away while it still names `shown`, the
/// play the page showed it for, so play a read named meanwhile keeps its
/// line. What the line names after.
pub fn hide_clock_guess(db: &Database, shown: ClockGuess) -> Result<Option<ClockGuess>> {
    db.with_transaction(|conn| {
        let named = clock_guess_in(conn)?;
        if named != Some(shown) {
            return Ok(named);
        }
        conn.execute(
            "DELETE FROM settings WHERE key = ?1",
            [USAGE_CLOCK_GUESS_SETTING],
        )?;
        Ok(None)
    })
}

/// Adds the play of `spans`, each a start and an end, to what the line
/// about guessed times names.
fn note_clock_guess(conn: &Connection, spans: &[(i64, i64)]) -> Result<ClockGuess> {
    let known = clock_guess_in(conn)?.map_or_else(Vec::new, |known| known.plays);
    let guess = ClockGuess::of(
        known
            .iter()
            .map(|play| (play.from_ms, play.until_ms))
            .chain(spans.iter().copied()),
    );
    let value = serde_json::to_string(&guess)
        .map_err(|error| VaultimeError::Tracking(error.to_string()))?;
    settings::put_setting(conn, USAGE_CLOCK_GUESS_SETTING, &value)?;
    Ok(guess)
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
    /// Whether the last read stopped past `now_ms`, moved the same way: a
    /// read with a later now went further, or the clock ran ahead and came
    /// back, which this read takes as no place, see `read_start`.
    ahead: bool,
    /// How far Android moved its stored history since the last read.
    moved_ms: i64,
    /// The phone's clock the read counts in.
    clock: Option<PhoneClock>,
    /// The phone's clock log, which follows the clock across restarts.
    log: ClockLog,
    /// Whether the log cannot follow the clock from where the last read
    /// stopped, so play read before may come again moved, and play before
    /// the log began may show at times Android moved it to.
    blind: bool,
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

    /// Whether the last read stopped past the now of this one.
    pub fn ahead(&self) -> bool {
        self.ahead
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
        self.known_moved_since(read_in).unwrap_or(self.moved_ms)
    }

    /// The same where the clock log tells, None where it does not. A phone
    /// that tells no clock tells nothing, which counts as nothing moved.
    pub fn known_moved_since(&self, read_in: Option<PhoneClock>) -> Option<i64> {
        match (self.clock, read_in) {
            (Some(clock), Some(read_in)) => clock.moved_since(read_in, &self.log),
            (Some(_), None) => None,
            (None, _) => Some(0),
        }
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
    let kept_read = clock::stored_in(conn)?;
    let kept = kept_read.map(|kept| kept.clock);
    let phone = clock;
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
    let place = read_until_in(conn)?.map(|place| place.saturating_add(moved_ms));
    let since = place.filter(|since| *since <= now_ms);
    let ahead = place.is_some() && since.is_none();
    let blind = match (since, phone, kept_read) {
        (Some(_), Some(phone), Some(kept)) => !log.follow(phone).follows(kept),
        // A place kept without the clock of its read.
        (Some(_), Some(_), None) => true,
        _ => false,
    };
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
        ahead,
        moved_ms,
        clock,
        log: log.clone(),
        blind,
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
                clock_guess: clock_guess_in(conn)?,
            });
        }
        let games = super::games::by_package(conn, Some(device_id))?;
        if games.is_empty() {
            return Ok(UsageRead {
                sessions: 0,
                read_until_ms: since,
                waiting: Vec::new(),
                clock_guess: clock_guess_in(conn)?,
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
        // In the clock the read counts in, as Android moves nothing for a
        // change it leaves alone.
        let following = current.clock.map(|now| current.log.follow(now));
        let placing = Placing::new(following.as_ref(), &events);
        go_on_with(
            conn, &reader, &current, &placing, &mut found, &mut tally, now_ms,
        )?;
        for session in &found {
            let Some(game_id) = games.get(&session.package) else {
                continue;
            };
            if session.waiting {
                tally.waits(session.as_waiting(game_id));
            }
            let rest;
            let (cover, blind) = covered(conn, &reader, session, &placing, &current)?;
            let session = match cover {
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
            let pieces = placing.pieces(&session.stretches);
            let blind = blind || current.blind;
            tally.guessed(&pieces, blind);
            let play = Play {
                game_id,
                package: &session.package,
                waiting: session.waiting,
            };
            let runs = placing.runs(&pieces);
            tally.changed += write_runs(conn, &reader, &play, &runs, None, blind, now_ms)?;
        }
        // Even before the place, as a read that follows the clock starts
        // only a minute before it.
        keep_place(conn, &current, tally.waiting_from, clock)?;
        let clock_guess = if tally.guessed.is_empty() {
            clock_guess_in(conn)?
        } else {
            for play in &ClockGuess::of(tally.guessed.iter().copied()).plays {
                warn!(
                    "the clock log cannot tell how far the phone's clock was set around play \
                     from {} to {}, which may show twice",
                    wall(play.from_ms)?,
                    wall(play.until_ms)?
                );
            }
            Some(note_clock_guess(conn, &tally.guessed)?)
        };
        Ok(UsageRead {
            sessions: tally.changed,
            read_until_ms: Some(tally.waiting_from),
            waiting: by_game(tally.waiting),
            clock_guess,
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

/// Keeps where the next read starts, the clock it counts in with when the
/// line that held `phone`, the phone's clock, was written, see
/// `clock::Kept`, and the games read since the place began. A game the
/// player removed stays read, so picking it again never brings back what
/// was removed with it.
fn keep_place(
    conn: &Connection,
    current: &ReadStart,
    read_until_ms: i64,
    phone: Option<PhoneClock>,
) -> Result<()> {
    settings::put_setting(conn, USAGE_READ_UNTIL_SETTING, &read_until_ms.to_string())?;
    let since_boot_ms = phone.map(|phone| current.log.noted_at(phone).unwrap_or(clock::UNNOTED_MS));
    let kept = current.clock.map(|clock| clock::Kept {
        clock,
        since_boot_ms,
    });
    clock::store_in(conn, kept)?;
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
    /// Where the play lies that it wrote with times it could only guess, by
    /// what the clock showed, each piece a start and an end.
    guessed: Vec<(i64, i64)>,
}

impl Tally {
    fn new(now_ms: i64) -> Self {
        Self {
            changed: 0,
            waiting_from: now_ms,
            waiting: Vec::new(),
            guessed: Vec::new(),
        }
    }

    fn waits(&mut self, play: WaitingPlay) {
        self.waiting_from = self.waiting_from.min(play.from_ms);
        self.waiting.push(play);
    }

    /// Notes the pieces of `pieces` the read writes with guessed times.
    fn guessed(&mut self, pieces: &[Piece], blind: bool) {
        for piece in pieces.iter().filter(|piece| piece.guessed(blind)) {
            let (from, until) = (
                piece.shown.0.min(piece.shown.1),
                piece.shown.0.max(piece.shown.1),
            );
            self.guessed.push((from, until));
        }
    }
}

/// Continues the sessions earlier reads hold open with the sessions of
/// `found` that follow them, where Android moved them since, and takes those
/// out of `found`. One that nothing follows any more ends where the read
/// that wrote it last counted it, once its game stayed away
/// `USAGE_JOIN_GAP_MS`. One whose play goes on in another clock ends at its
/// newest event, and the rest is a session of its own.
fn go_on_with(
    conn: &Connection,
    reader: &Reader,
    current: &ReadStart,
    placing: &Placing,
    found: &mut Vec<PhoneSession>,
    tally: &mut Tally,
    now_ms: i64,
) -> Result<()> {
    for held in held_in(conn, reader.device_id)? {
        let start = held
            .start_ms
            .saturating_add(current.moved_since(held.read_in));
        let tail = held.tail(current, start);
        // One read in a clock the log cannot follow may be met by its own
        // play, moved.
        let blind = current.blind || current.known_moved_since(tail.clock).is_none();
        let follows = found.iter().position(|session| {
            session.package == held.package
                && session.end_ms() >= start
                && session.start_ms() - tail.listed_ms < USAGE_JOIN_GAP_MS
        });
        let Some(index) = follows else {
            if now_ms - tail.listed_ms >= USAGE_JOIN_GAP_MS {
                go_on(conn, &held, tail, &[], true, false)?;
                tally.changed += 1;
            } else {
                tally.waits(held.as_waiting(start, tail.listed_ms));
            }
            continue;
        };
        let session = found.remove(index);
        let new = past(&placing.pieces(&session.stretches), tail.listed_ms);
        tally.guessed(&new, blind);
        // It goes on in the clock it counts in, never past a restart.
        let split = new
            .iter()
            .position(|piece| {
                !alike(piece.clock, tail.clock) || placing.restarted(tail.listed_ms, piece.listed.0)
            })
            .unwrap_or(new.len());
        let (same, rest) = new.split_at(split);
        if go_on(
            conn,
            &held,
            tail,
            same,
            !session.waiting || !rest.is_empty(),
            blind,
        )? {
            tally.changed += 1;
        }
        if let Some(next) = rest.first() {
            // Where the held play lies only as far as the log tells.
            let ended = same
                .last()
                .map_or(((tail.listed_ms, tail.shown_ms), !blind), |piece| {
                    ((piece.listed.1, piece.shown.1), piece.known == Known::Sure)
                });
            let play = Play {
                game_id: &held.game_id,
                package: &held.package,
                waiting: session.waiting,
            };
            let set = set_between(ended, next);
            let runs = placing.runs(rest);
            tally.changed += write_runs(conn, reader, &play, &runs, set, blind, now_ms)?;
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
/// could still come back. Its times are what the clock showed.
struct Held {
    id: String,
    game_id: String,
    package: String,
    start_ms: i64,
    /// The time of its newest event, up to which it counts.
    last_ms: i64,
    /// The runtime its newest event counted.
    counted_ms: i64,
    /// The clock it counts in.
    read_in: Option<PhoneClock>,
}

impl Held {
    /// The play it holds, from `from_ms` to `until_ms` in the clock now.
    fn as_waiting(&self, from_ms: i64, until_ms: i64) -> WaitingPlay {
        WaitingPlay {
            game_id: self.game_id.clone(),
            from_ms,
            until_ms,
            in_front_ms: self.counted_ms,
        }
    }

    /// Where its record stands for the read `current`, its start lying at
    /// `start_ms` in the clock now.
    fn tail(&self, current: &ReadStart, start_ms: i64) -> Tail {
        Tail {
            counted_ms: self.counted_ms,
            listed_ms: self
                .last_ms
                .saturating_add(current.moved_since(self.read_in)),
            shown_ms: self.last_ms,
            clock: self.read_in,
            began_ms: start_ms,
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
                json_extract(started.payload_json, '$.{READ_CLOCK_FIELD}')
           FROM sessions INDEXED BY idx_sessions_running
           JOIN session_events started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE sessions.ended_at_wall IS NULL AND sessions.device_id = ?1
            AND {READ_START}
          ORDER BY sessions.started_at_wall"
    ))?;
    let rows = stmt
        .query_map([device_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                clock_in(row.get(6)?),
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

/// A phone's clock in a payload, None where it holds none.
fn clock_in(json: Option<String>) -> Option<PhoneClock> {
    json.and_then(|json| serde_json::from_str(&json).ok())
}

/// Continues `held`, whose record stands at `tail`, with `pieces` of the
/// same play, and ends it when `ends`. Whether it changed. `blind` says the
/// read may meet play read before, see `Piece::guessed`.
fn go_on(
    conn: &Connection,
    held: &Held,
    tail: Tail,
    pieces: &[Piece],
    ends: bool,
    blind: bool,
) -> Result<bool> {
    let (tail, appended) = append_pieces(conn, &held.id, tail, pieces, ends, blind)?;
    if !appended {
        return Ok(false);
    }
    finish_row(
        conn,
        &held.id,
        tail.counted_ms,
        ends.then_some(tail.shown_ms),
    )?;
    Ok(true)
}

/// A stretch in front as a read writes it, in one clock of the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Piece {
    /// Where it lies in the clock now, as Android lists it.
    listed: (i64, i64),
    /// What the clock showed while it ran.
    shown: (i64, i64),
    /// The clock it ran in, None on a phone that tells none.
    clock: Option<PhoneClock>,
    /// How far the clock log tells that clock, as it does for sure on a
    /// phone that tells no clock, where nothing moves.
    known: Known,
    /// Whether the read knows where it lies on the phone's timeline, see
    /// `Placing::placed`: what the clock showed less when the phone started
    /// by that clock.
    placed: bool,
}

impl Piece {
    /// Whether the read writes it with times it can only guess: the clock
    /// was set around it at a moment the log missed, or it lies before the
    /// log began where the read cannot place it on the timeline, as in an
    /// earlier start, or while the read cannot follow the clock from play
    /// it read before, `blind`, so it may be that play, moved.
    fn guessed(&self, blind: bool) -> bool {
        match self.known {
            Known::Sure => false,
            Known::Unseen => true,
            Known::BeforeLog => blind || !self.placed,
        }
    }
}

/// How a read places what Android lists now.
struct Placing<'a> {
    /// What the clock log tells, None on a phone that tells no clock.
    following: Option<&'a Following>,
    /// From where in the clock now the history holds the start of the
    /// phone that runs now, see `current_start_in`.
    current_from: Option<i64>,
    /// When each event came that the read could not move into the clock
    /// now, in order, see `RawUsageEvent::unplaced`.
    unplaced: Vec<i64>,
    /// When the phone started each time the history tells, in the clock
    /// now, in order.
    restarts: Vec<i64>,
}

impl<'a> Placing<'a> {
    fn new(following: Option<&'a Following>, events: &[RawUsageEvent]) -> Self {
        let mut restarts: Vec<i64> = events
            .iter()
            .filter(|event| event.usage_kind() == Some(UsageKind::Startup))
            .map(|event| event.at_ms)
            .collect();
        restarts.sort_unstable();
        Self {
            following,
            current_from: current_start_in(events),
            unplaced: unplaced_in(events),
            restarts,
        }
    }

    /// Whether the phone started again from `from_ms` to `to_ms` in the
    /// clock now, so play on either side is no one session.
    fn restarted(&self, from_ms: i64, to_ms: i64) -> bool {
        let next = self.restarts.partition_point(|&at| at < from_ms);
        self.restarts.get(next).is_some_and(|&at| at <= to_ms)
    }

    /// `pieces` in the runs a read writes as one session each: a new one
    /// each time the clock they ran in changes or the phone started again,
    /// so no session reaches over a set of the clock or a restart, also one
    /// the clock does not tell, as before the clock log began.
    fn runs<'p>(&self, pieces: &'p [Piece]) -> Vec<&'p [Piece]> {
        pieces
            .chunk_by(|one, next| {
                alike(one.clock, next.clock) && !self.restarted(one.listed.1, next.listed.0)
            })
            .collect()
    }

    /// `stretches`, as Android lists them now, as the read writes them:
    /// each cut where the clock changed within it, at the time the clock
    /// showed, as `following` places it. On a phone that tells no clock, as
    /// Android lists them. A piece that reaches an unplaced event lies at a
    /// time the log cannot tell, like one around a set it missed, and at no
    /// place the read knows on the timeline.
    fn pieces(&self, stretches: &[(i64, i64)]) -> Vec<Piece> {
        let mut pieces = Vec::with_capacity(stretches.len());
        for &(from, to) in stretches {
            let Some(following) = self.following else {
                pieces.push(Piece {
                    listed: (from, to),
                    shown: (from, to),
                    clock: None,
                    known: Known::Sure,
                    placed: false,
                });
                continue;
            };
            let mut begins = from;
            for ends in following.cuts(from, to).into_iter().chain([to]) {
                let shown = following.shown(begins);
                let moved = begins.saturating_sub(shown.at_ms);
                let next = self.unplaced.partition_point(|&at| at < begins);
                let unplaced = self.unplaced.get(next).is_some_and(|&at| at <= ends);
                pieces.push(Piece {
                    listed: (begins, ends),
                    shown: (shown.at_ms, ends.saturating_sub(moved)),
                    clock: Some(shown.clock),
                    known: if unplaced { Known::Unseen } else { shown.known },
                    placed: !unplaced && self.placed(begins, &shown),
                });
                begins = ends;
            }
        }
        pieces
    }

    /// Whether the read knows where what Android lists at `listed_ms`,
    /// which the clock log places at `shown`, lies on the phone's timeline.
    /// It does wherever the log follows its start, also where the log
    /// missed when a set came, as that moves what the clock showed but
    /// never the time since the start. Before the log began it does only
    /// in the start that runs now, from its beginning on, where the time
    /// Android lists less when the phone started by its clock now is the
    /// time since the start. Never in a count that holds more than one
    /// start, whose places could meet those of play of an earlier start
    /// under it, see `Following::doubtful`.
    fn placed(&self, listed_ms: i64, shown: &Shown) -> bool {
        if self
            .following
            .is_some_and(|following| following.doubtful(shown.clock.boot))
        {
            return false;
        }
        match shown.known {
            Known::Sure | Known::Unseen => true,
            Known::BeforeLog => self.current_from.is_some_and(|from| listed_ms >= from),
        }
    }
}

/// When each of `events` came that a read could not move into the clock
/// now, in order.
fn unplaced_in(events: &[RawUsageEvent]) -> Vec<i64> {
    let mut times: Vec<i64> = events
        .iter()
        .filter(|event| event.unplaced)
        .map(|event| event.at_ms)
        .collect();
    times.sort_unstable();
    times
}

/// From where in the clock now the usage history `events` holds the start
/// of the phone that runs now: from its newest startup, and from any time
/// where it holds none, as then that start began before the first of
/// them. None where a shutdown came after that startup or without one
/// after it, as a clock that went back across a restart leaves the history
/// out of order.
fn current_start_in(events: &[RawUsageEvent]) -> Option<i64> {
    let newest = |kind| {
        events
            .iter()
            .filter(|event| event.usage_kind() == Some(kind))
            .map(|event| event.at_ms)
            .max()
    };
    match (newest(UsageKind::Startup), newest(UsageKind::Shutdown)) {
        (Some(startup), Some(shutdown)) if shutdown > startup => None,
        (None, Some(_)) => None,
        (Some(startup), _) => Some(startup),
        (None, None) => Some(i64::MIN),
    }
}

/// The start of the phone that runs now, by the clock now `now`, where every
/// piece of `pieces` lies there on the timeline, else None.
fn in_start_now(pieces: &[Piece], now: Option<PhoneClock>) -> Option<i64> {
    let boot = now?.boot;
    pieces
        .iter()
        .all(|piece| piece.placed && piece.clock.is_some_and(|clock| clock.boot == boot))
        .then_some(boot)
}

/// The parts of `pieces` after `listed_ms` in the clock now, a piece that
/// reaches over it cut there.
fn past(pieces: &[Piece], listed_ms: i64) -> Vec<Piece> {
    pieces
        .iter()
        .filter(|piece| piece.listed.1 > listed_ms)
        .map(|piece| {
            let mut piece = *piece;
            let read_before = listed_ms - piece.listed.0;
            if read_before > 0 {
                piece.listed.0 += read_before;
                piece.shown.0 += read_before;
            }
            piece
        })
        .collect()
}

/// How far the clock was set between play that ended at `(listed, shown)`,
/// where it lies in the clock now and what the clock showed then, and the
/// piece `next` in another clock: what Android moved since the first less
/// what it moved since the other began. None for a change Android leaves
/// alone, as across a restart, and unless the log tells for sure where both
/// lie, `sure` for the first, as play before the log began keeps the times
/// Android lists and would tell a set that never happened.
fn set_between(((listed, shown), sure): ((i64, i64), bool), next: &Piece) -> Option<i64> {
    let set =
        (listed.saturating_sub(shown)).saturating_sub(next.listed.0.saturating_sub(next.shown.0));
    (sure && next.known == Known::Sure && set.abs() > USAGE_CLOCK_SET_MS).then_some(set)
}

/// Whether two clocks are the same as far as Android moves its history. A
/// read on a phone that told no clock tells no change.
fn alike(one: Option<PhoneClock>, other: Option<PhoneClock>) -> bool {
    match (one, other) {
        (Some(one), Some(other)) => {
            one.boot == other.boot
                && one.started_ms.abs_diff(other.started_ms) <= USAGE_CLOCK_SET_MS.unsigned_abs()
        }
        _ => true,
    }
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
    /// those a restore brought back here, and the copies that correct such
    /// a session, up to their end there. Nothing ends them, and the play
    /// after it counts as the rest of this session.
    Until(i64),
}

/// Whether a session of its game read on this phone before already covers
/// part of the time of `session`, as when the same days are read again. A session read by this device counts, and one an earlier
/// install of Vaultime on the same phone read, whose start names the same
/// phone id, so a phone set up again never writes the days that one read,
/// whatever it is called. One that install left open covers only up to its
/// newest event, and so does one of this device that a restore brought
/// back open, and a copy that corrects such a session, see
/// `CORRECTS_FIELD`, up to its end there, as play read after it may join
/// that session's last stretch. It covers the span it was read with, from its
/// start to its first end, or to its newest event while a read holds it
/// open, so a correction that shortened it brings none of its time back,
/// and a session the player added or timed keeps no read play out. Only one
/// that passes its check covers, see `copies::sound`. The span
/// moves as far as Android moved its history since the clock each end of it
/// counts in, see `ReadStart::moved_since`, which is the same for both, as
/// a read session lies in one clock, and for a clock the log follows that is
/// where its place on the phone's timeline lies in the clock now. Where
/// `placing` puts the time on the timeline in the start that runs now, a
/// session read in another start covers none of it, as its play lies in
/// that start or before. Also whether a session read in a clock the log
/// cannot follow lies within `USAGE_FIRST_READ_MS` of the time, which may
/// then be that play, moved.
fn covered(
    conn: &Connection,
    reader: &Reader,
    session: &PhoneSession,
    placing: &Placing,
    current: &ReadStart,
) -> Result<(Cover, bool)> {
    let (package, start_ms, end_ms) = (&session.package, session.start_ms(), session.end_ms());
    let in_start = in_start_now(&placing.pieces(&session.stretches), current.clock);
    let mut stmt = conn.prepare(&format!(
        "SELECT started.event_time_wall, ending.event_time_wall,
                json_extract(started.payload_json, '$.{READ_CLOCK_FIELD}'),
                sessions.ended_at_wall IS NULL, sessions.device_id = ?2, sessions.id,
                json_extract(started.payload_json, '$.{CORRECTS_FIELD}') IS NOT NULL
           FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
           LEFT JOIN session_events AS ending
             ON ending.session_id = sessions.id AND ending.sequence = COALESCE(
                    (SELECT MIN(ended.sequence) FROM session_events ended
                      WHERE ended.session_id = sessions.id AND ended.event_type = 'ended'),
                    CASE WHEN sessions.ended_at_wall IS NULL THEN
                        (SELECT MAX(last.sequence) FROM session_events last
                          WHERE last.session_id = sessions.id)
                    END)
          WHERE {READ_START}
            AND json_extract(started.payload_json, '$.package') = ?1
            AND (sessions.device_id = ?2
                 OR json_extract(started.payload_json, '$.{PHONE_ID_FIELD}') = ?3)"
    ))?;
    let rows = stmt
        .query_map(params![package, reader.device_id, reader.phone_id], |row| {
            // Every install on one phone counts the same starts of it.
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                clock_in(row.get(2)?),
                (row.get::<_, bool>(3)?, row.get::<_, bool>(4)?),
                row.get::<_, String>(5)?,
                row.get::<_, bool>(6)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut until = None;
    let mut blind = false;
    for (started, ended, read_in, (open, own), id, corrects) in &rows {
        if let (Some(boot), Some(read_in)) = (in_start, read_in)
            && read_in.boot != boot
        {
            continue;
        }
        let left_open =
            *corrects || *open && (!own || integrity::ledger::pinned_before_a_handover(conn, id)?);
        let Some(from) = slices::wall_ms(started) else {
            continue;
        };
        blind |= current.known_moved_since(*read_in).is_none()
            && from.abs_diff(start_ms) <= USAGE_FIRST_READ_MS.unsigned_abs();
        let moved = current.moved_since(*read_in);
        let from = from.saturating_add(moved);
        let to = match ended.as_deref().and_then(slices::wall_ms) {
            Some(to) => to.saturating_add(moved),
            None => from,
        };
        if from < end_ms && to > start_ms {
            // Only a session that passes its check covers, so a read writes
            // its own copy beside one that does not, and the copy that
            // ranks higher counts, see `copies::Rank`.
            if !super::copies::sound(conn, id)? {
                continue;
            }
            if !left_open {
                return Ok((Cover::Whole, blind));
            }
            until = until.max(Some(to));
        }
    }
    let cover = match until {
        Some(until) if until < end_ms => Cover::Until(until),
        Some(_) => Cover::Whole,
        None => Cover::None,
    };
    Ok((cover, blind))
}

fn wall(ms: i64) -> Result<String> {
    DateTime::from_timestamp_millis(ms)
        .map(integrity::format_timestamp)
        .ok_or_else(|| VaultimeError::Tracking(format!("a usage time out of range: {ms}")))
}

/// Play of one game a read writes, and whether a later stretch may still
/// join it.
struct Play<'a> {
    game_id: &'a str,
    package: &'a str,
    waiting: bool,
}

/// Writes the `runs` of `play`, see `Placing::runs`, as sessions. Each
/// names how far the clock was set since the one before, the first `set`,
/// from play before it a session ended at. The last stays open while the
/// play waits. `blind` says the read may meet play read before, see
/// `Piece::guessed`. How many sessions it wrote.
fn write_runs(
    conn: &Connection,
    reader: &Reader,
    play: &Play,
    runs: &[&[Piece]],
    mut set: Option<i64>,
    blind: bool,
    now_ms: i64,
) -> Result<usize> {
    for (index, run) in runs.iter().enumerate() {
        let last = index + 1 == runs.len();
        let writing = Writing {
            waits: play.waiting && last,
            set,
            blind,
        };
        write_session(conn, reader, play, run, &writing, now_ms)?;
        if let (Some(ended), Some(next)) = (
            run.last(),
            runs.get(index + 1).and_then(|next| next.first()),
        ) {
            set = set_between(
                ((ended.listed.1, ended.shown.1), ended.known == Known::Sure),
                next,
            );
        }
    }
    Ok(runs.len())
}

/// How a read writes one session: whether it stays open, how far the clock
/// was set since the play before it, and whether the read may meet play
/// read before, see `Piece::guessed`.
struct Writing {
    waits: bool,
    set: Option<i64>,
    blind: bool,
}

/// Writes `pieces`, which lie in one clock, as the tracker would have: a
/// start, a checkpoint at the end of each stretch, a gap that counts nowhere
/// before each one after the first, and an end unless it waits, all at the
/// times the clock showed. One that waits stays open up to its last
/// checkpoint. A phone tells no app about touches, so all of it is active
/// time. The start notes the phone's clock, the phone's id, where the
/// session began on the phone's timeline, known only where it is for every
/// piece, and how far the clock was set since the play before it.
fn write_session(
    conn: &Connection,
    reader: &Reader,
    play: &Play,
    pieces: &[Piece],
    writing: &Writing,
    now_ms: i64,
) -> Result<()> {
    let Some(first) = pieces.first().copied() else {
        return Ok(());
    };
    let game_id = play.game_id;
    let id = uuid::Uuid::new_v4().to_string();
    let start_ms = first.shown.0;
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
        "package": play.package,
        "read_at_wall": wall(now_ms)?,
    });
    integrity::ledger::note_start(&mut start)?;
    if let Some(clock) = first.clock {
        start[READ_CLOCK_FIELD] = json!(clock);
    }
    if let Some(phone_id) = reader.phone_id {
        start[PHONE_ID_FIELD] = json!(phone_id);
    }
    if let Some(set) = writing.set {
        start[CLOCK_SET_FIELD] = json!(set);
    }
    let place = first
        .clock
        .filter(|_| pieces.iter().all(|piece| piece.placed))
        .map(|clock| Place {
            boot: clock.boot,
            since_boot_ms: start_ms.saturating_sub(clock.started_ms),
        })
        // A time before the start of that clock lies in an earlier one.
        .filter(|place| place.since_boot_ms >= 0);
    if !older::writing() {
        start[TIMELINE_FIELD] = json!(place);
    }
    append(conn, &id, "started", start_ms, 0, &start)?;
    let ends = !writing.waits;
    let tail = Tail {
        counted_ms: 0,
        listed_ms: first.listed.0,
        shown_ms: start_ms,
        clock: first.clock,
        began_ms: first.listed.0,
    };
    let (tail, _) = append_pieces(conn, &id, tail, pieces, ends, writing.blind)?;
    finish_row(conn, &id, tail.counted_ms, ends.then_some(tail.shown_ms))
}

/// Reads as Vaultime wrote them before reads pinned `TIMELINE_FIELD`, which
/// tests of such sessions turn on for their thread.
pub(crate) mod older {
    #[cfg(test)]
    thread_local! {
        static ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Whether a read writes as before.
    #[cfg(test)]
    pub(super) fn writing() -> bool {
        ON.get()
    }

    /// Whether a read writes as before, never outside tests.
    #[cfg(not(test))]
    pub(super) fn writing() -> bool {
        false
    }

    /// Runs `read` with reads that write as before.
    #[cfg(test)]
    pub(crate) fn reads<T>(read: impl FnOnce() -> T) -> T {
        ON.set(true);
        let done = read();
        ON.set(false);
        done
    }
}

/// Where a read session's record stands: what its newest event counted,
/// where that event lies in the clock now and what the clock showed then,
/// the clock it counts in and where the session began in the clock now.
#[derive(Debug, Clone, Copy)]
struct Tail {
    counted_ms: i64,
    listed_ms: i64,
    shown_ms: i64,
    clock: Option<PhoneClock>,
    began_ms: i64,
}

/// Appends the parts of `pieces`, which lie in the session's clock, past
/// `tail` to a session: a gap that counts nowhere before each piece that
/// begins after it, and a checkpoint at the end of each, the last an end
/// when `ends`. Lengths and gaps go by the clock now, the times written by
/// what the clock showed. The checkpoint or end of a piece with guessed
/// times says so, see `Piece::guessed`. A session that ends with nothing
/// new ends at its newest event. Where the record stands after it, and
/// whether it appended any.
fn append_pieces(
    conn: &Connection,
    session_id: &str,
    mut tail: Tail,
    pieces: &[Piece],
    ends: bool,
    blind: bool,
) -> Result<(Tail, bool)> {
    // A stretch read before in part goes on from the newest event.
    let new = past(pieces, tail.listed_ms);
    for (index, piece) in new.iter().enumerate() {
        if piece.listed.0 > tail.listed_ms {
            let gap = json!({ "wall_gap_ms": piece.listed.0 - tail.listed_ms });
            append(
                conn,
                session_id,
                "tracking_gap",
                piece.shown.0,
                tail.counted_ms,
                &gap,
            )?;
        }
        tail.counted_ms += piece.listed.1 - piece.listed.0;
        tail.listed_ms = piece.listed.1;
        tail.shown_ms = piece.shown.1;
        let guessed = piece.guessed(blind);
        if ends && index + 1 == new.len() {
            append_end(conn, session_id, tail.shown_ms, tail.counted_ms, guessed)?;
        } else {
            let mut checkpoint = json!({
                "runtime_ms": tail.counted_ms,
                "active_ms": tail.counted_ms,
                "idle_ms": 0,
                "wall_elapsed_ms": tail.listed_ms - tail.began_ms,
                "drift_ms": 0,
                "integrity_status": STATUS_LOCAL,
            });
            if guessed {
                checkpoint[CLOCK_GUESSED_FIELD] = json!(true);
            }
            append(
                conn,
                session_id,
                "heartbeat",
                tail.shown_ms,
                tail.counted_ms,
                &checkpoint,
            )?;
        }
    }
    if ends && new.is_empty() {
        append_end(conn, session_id, tail.shown_ms, tail.counted_ms, false)?;
    }
    Ok((tail, ends || !new.is_empty()))
}

fn append_end(
    conn: &Connection,
    session_id: &str,
    at_ms: i64,
    counted: i64,
    guessed: bool,
) -> Result<()> {
    let mut end = json!({
        "runtime_ms": counted,
        "active_ms": counted,
        "idle_ms": 0,
        "integrity_status": STATUS_LOCAL,
        "closed_cleanly": true,
    });
    if guessed {
        end[CLOCK_GUESSED_FIELD] = json!(true);
    }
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
