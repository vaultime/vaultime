// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Play time per day, month, year or hour of the week, added up from the
//! slices, and clock time with a game running, from the stretches beside
//! them. A session's record splits into parts that add up to it, see
//! `show_counted_in`: the time set aside (`set_aside_*`), the time counted
//! with another copy of its game (`copy_overlap_*`, `copy_overlap_device`)
//! and the time counted (`counted_*`), with whether it is play
//! (`counts_as_play`). The record reaches the pages as `record_*`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Datelike, NaiveDate, TimeDelta, TimeZone, Timelike, Utc};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::constants::PLAY_SLICE_MS;
use crate::db::connection::Database;
use crate::db::models::Session;
use crate::db::repo::games;
use crate::db::repo::map_db;
use crate::error::Result;
use crate::playtime::extent;
use crate::playtime::games::counts_as_play;
use crate::playtime::slices::{
    STEPS_ASIDE, Slice, Span, apportion, aside_stretches, last_point, placing_events, same_start,
    scaled, slice_of, slices_from, span_columns, span_from, spans_with_aside, stepping_games,
    sum_of, wall_ms,
};
use crate::tracking::live::LiveSessions;
use crate::tracking::usage::copies;

/// What one total covers, in local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "PlayBucket"))]
pub enum Bucket {
    Day,
    Month,
    Year,
    /// An hour of the week, the same hour of every week added up.
    HourOfWeek,
}

/// A game's time in one bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct PlayTotal {
    /// "2026-10-02" for a day, "2026-10" for a month, "2026" for a year, and
    /// the weekday from Monday as 0 and the hour for an hour of the week,
    /// "4-21".
    pub bucket: String,
    pub game_id: String,
    pub runtime_ms: i64,
    pub active_ms: i64,
    pub idle_ms: i64,
}

/// Where the first play lies, of all or of `game_id` and the games linked
/// to it, in milliseconds: the first stored quarter hour that counts time,
/// or the start of a session before it that is play (`counts_as_play`), as
/// one whose time counts only from later on or one that just started, or
/// where the counted play of a session the tracker here runs begins, which
/// a clock set back may place before its start and no stored slice holds.
/// Running sessions count as of `live`. The stats and a game's history reach back
/// to there. None without play.
pub(crate) fn first_play_ms(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    game_id: Option<&str>,
    now_ms: i64,
) -> Result<Option<i64>> {
    let slice = first_stored_play_ms(conn, game_id)?;
    // Read with a day to spare, as stored times may differ in form, then
    // weighed on the clock, or past every stored time, which all start with
    // a four digit year.
    let margin = TimeDelta::days(1).num_milliseconds();
    let before = slice
        .and_then(|slice| DateTime::from_timestamp_millis(slice + margin))
        .map_or_else(|| "~".to_owned(), crate::integrity::format_timestamp);
    // The sessions that start before it, weighed at once with the running
    // ones. A finished one without time is never play, and most start in or
    // after the quarter hour of their first play, so few come.
    let mut weighed: Vec<Session> = conn
        .prepare_cached(
            "SELECT * FROM sessions
             WHERE started_at_wall < ?1 AND (ended_at_wall IS NULL OR runtime_ms > 0)
               AND (?2 IS NULL OR sessions.game_id = ?2 OR sessions.game_id IN
                   (SELECT game_id FROM game_links WHERE linked_game_id = ?2))",
        )?
        .query_map(
            params![before, game_id],
            crate::db::repo::sessions::row_to_session,
        )?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_db)?;
    let running = running_sessions(conn, game_id)?;
    let running_ids: HashSet<&str> = running.iter().map(|session| session.id.as_str()).collect();
    weighed.retain(|session| !running_ids.contains(session.id.as_str()));
    weighed.extend(running.iter().cloned());
    if weighed.is_empty() {
        return Ok(slice);
    }
    for session in &mut weighed {
        live.apply(session);
    }
    show_counted_in(conn, live, &mut weighed, now_ms)?;
    let mut first = slice;
    for session in weighed.iter().filter(|session| session.counts_as_play) {
        let start = if running_ids.contains(session.id.as_str()) {
            running_counted_start(conn, live, session, now_ms)?
        } else {
            wall_ms(&session.started_at_wall)
        };
        first = first.into_iter().chain(start).min();
    }
    Ok(first)
}

/// Where the journal reaches back to: the start of the first session, as it
/// lists sessions that count nothing too, or play before it, a stored
/// quarter hour or the play of a session the tracker here runs, which a
/// clock set back placed earlier. None without sessions.
pub(crate) fn first_line_ms(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
) -> Result<Option<i64>> {
    let first_as_text: Option<String> = conn
        .query_row("SELECT MIN(started_at_wall) FROM sessions", [], |row| {
            row.get(0)
        })
        .map_err(map_db)?;
    // The starts within a day of the first as text, as stored times may
    // differ in form, weighed on the clock, or every start where that one
    // does not read.
    let margin = TimeDelta::days(1).num_milliseconds();
    let bound = first_as_text
        .as_deref()
        .and_then(wall_ms)
        .and_then(|first| DateTime::from_timestamp_millis(first + margin))
        .map_or_else(|| "~".to_owned(), crate::integrity::format_timestamp);
    let start = match first_as_text {
        None => None,
        Some(_) => conn
            .prepare_cached("SELECT started_at_wall FROM sessions WHERE started_at_wall < ?1")?
            .query_map([bound], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_db)?
            .iter()
            .filter_map(|start| wall_ms(start))
            .min(),
    };
    let mut first = start
        .into_iter()
        .chain(first_stored_play_ms(conn, None)?)
        .min();
    for session in running_sessions(conn, None)? {
        first = first
            .into_iter()
            .chain(running_record_start(conn, live, &session)?)
            .min();
    }
    Ok(first)
}

/// Where the counted play of a session the tracker here runs begins: its
/// start, or its first stretch that counts time where a clock set back
/// while it ran placed that earlier, so time a launcher set aside there
/// reaches back to nothing.
fn running_counted_start(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    session: &Session,
    now_ms: i64,
) -> Result<Option<i64>> {
    let counted = running_spans(conn, live, session, now_ms)?
        .into_iter()
        .filter(|span| span.runtime_ms > 0)
        .map(|span| span.start_ms)
        .min();
    Ok(counted
        .into_iter()
        .chain(wall_ms(&session.started_at_wall))
        .min())
}

/// Where the record of a session the tracker here runs begins, which the
/// journal lists it from: its start, or earlier where a clock set back
/// while it ran placed some of it there.
fn running_record_start(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    session: &Session,
) -> Result<Option<i64>> {
    let extent = running_extent(conn, live, session)?.map(|(start, _)| start);
    Ok(extent
        .into_iter()
        .chain(wall_ms(&session.started_at_wall))
        .min())
}

/// The first stored quarter hour that counts time, of all or of `game_id`
/// and the games linked to it. Sessions the tracker here runs store none.
fn first_stored_play_ms(conn: &rusqlite::Connection, game_id: Option<&str>) -> Result<Option<i64>> {
    match game_id {
        None => conn.query_row(
            "SELECT MIN(slice_start) FROM play_slices WHERE runtime_ms > 0",
            [],
            |row| row.get(0),
        ),
        Some(game_id) => conn.query_row(
            "SELECT MIN(play_slices.slice_start)
             FROM sessions CROSS JOIN play_slices
                 ON play_slices.session_id = sessions.id
             WHERE (sessions.game_id = ?1 OR sessions.game_id IN
                 (SELECT game_id FROM game_links WHERE linked_game_id = ?1))
               AND play_slices.runtime_ms > 0",
            [game_id],
            |row| row.get(0),
        ),
    }
    .map_err(map_db)
}

/// Whether a stored quarter hour with time, of all or of `game_id` as
/// shown, starts before `before_ms`, so the first play does too, see
/// `first_play_ms`, without weighing it.
pub(crate) fn stored_play_before(
    conn: &rusqlite::Connection,
    game_id: Option<&str>,
    before_ms: i64,
) -> Result<bool> {
    match game_id {
        None => conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM play_slices
                 WHERE slice_start < ?1 AND runtime_ms > 0)",
            [before_ms],
            |row| row.get(0),
        ),
        Some(game_id) => conn.query_row(
            "SELECT EXISTS (SELECT 1
                 FROM sessions CROSS JOIN play_slices
                     ON play_slices.session_id = sessions.id
                 WHERE (sessions.game_id = ?1 OR sessions.game_id IN
                     (SELECT game_id FROM game_links WHERE linked_game_id = ?1))
                   AND play_slices.slice_start < ?2 AND play_slices.runtime_ms > 0)",
            params![game_id, before_ms],
            |row| row.get(0),
        ),
    }
    .map_err(map_db)
}

/// Where the first play lies, of all or of `game_id` as shown, see
/// `first_play_ms`, as a timestamp, so a page reaches back to its year.
pub fn first_play(
    db: &Database,
    live: &LiveSessions,
    game_id: Option<&str>,
    now_ms: i64,
) -> Result<Option<String>> {
    // One copy of the counters, so a tick meanwhile moves no part of it.
    let live = &live.snapshot();
    db.with_transaction(|conn| {
        Ok(first_play_ms(conn, live, game_id, now_ms)?
            .and_then(DateTime::from_timestamp_millis)
            .map(crate::integrity::format_timestamp))
    })
}

/// The first moment of the local day `date`, in milliseconds. Where the
/// clocks jump forward at midnight, the day starts at the first hour that
/// exists.
pub fn day_start_ms<Tz: TimeZone>(tz: &Tz, date: NaiveDate) -> i64 {
    (0..2)
        .filter_map(|hour| date.and_hms_opt(hour, 0, 0))
        .find_map(|start| tz.from_local_datetime(&start).earliest())
        .map_or_else(
            || {
                date.and_time(chrono::NaiveTime::MIN)
                    .and_utc()
                    .timestamp_millis()
            },
            |start| start.timestamp_millis(),
        )
}

fn bucket_of<Tz: TimeZone>(tz: &Tz, start_ms: i64, bucket: Bucket) -> Option<String> {
    let local = DateTime::<Utc>::from_timestamp_millis(start_ms)?.with_timezone(tz);
    let date = local.date_naive();
    Some(match bucket {
        Bucket::Day => date.format("%Y-%m-%d").to_string(),
        Bucket::Month => date.format("%Y-%m").to_string(),
        Bucket::Year => date.format("%Y").to_string(),
        Bucket::HourOfWeek => format!("{}-{}", date.weekday().num_days_from_monday(), local.hour()),
    })
}

/// The sessions the tracker here runs, see `sessions::running_here`, or
/// those of `game_id` and the games linked to it. Each read places them,
/// as they keep no slices.
pub(crate) fn running_sessions(
    conn: &rusqlite::Connection,
    game_id: Option<&str>,
) -> Result<Vec<Session>> {
    let running = crate::db::repo::sessions::running_here(conn)?;
    let Some(game_id) = game_id else {
        return Ok(running);
    };
    let mut linked = conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM game_links WHERE game_id = ?1 AND linked_game_id = ?2)",
    )?;
    let mut of_game = Vec::new();
    for session in running {
        if session.game_id == game_id
            || linked.query_row(params![session.game_id, game_id], |row| row.get(0))?
        {
            of_game.push(session);
        }
    }
    Ok(of_game)
}

/// The ids of the sessions the tracker here runs, whose stored rows no read
/// takes, see `sessions::running_here`.
pub(crate) fn running_ids(conn: &rusqlite::Connection) -> Result<HashSet<String>> {
    Ok(crate::db::repo::sessions::running_here(conn)?
        .into_iter()
        .map(|session| session.id)
        .collect())
}

/// The stretches of a session the tracker here runs, placed up to its
/// latest tick, or up to its last event before the tracker resumed it,
/// like a session left over from a crash.
pub(crate) fn running_spans(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    session: &Session,
    now_ms: i64,
) -> Result<Vec<Span>> {
    let events = placing_events(conn, &session.id)?;
    // The counters belong where their tick counted them, which lies behind
    // now when the tracker has not ticked since the PC woke.
    let latest = live
        .counted(&session.id)
        .or_else(|| last_point(session, &events));
    let stepping = stepping_games(conn)?;
    spans_with_aside(session, &events, latest, |extent| {
        aside_stretches(conn, session, extent, now_ms, &stepping)
    })
}

/// The stretches of a stored session in the order its record was written,
/// as `slices::place_session` places them, up to its last event while it is
/// open. The stored ones lie in the order of the clock, which is not the
/// order of play once the clock was set back, see `extent::strays`. A copy
/// of phone play never strays and time added by hand never does, so no
/// yield or placement by hand is left out.
pub(crate) fn record_spans(
    conn: &rusqlite::Connection,
    session: &Session,
    now_ms: i64,
) -> Result<Vec<Span>> {
    let events = placing_events(conn, &session.id)?;
    let until = if session.ended_at_wall.is_none() {
        last_point(session, &events)
    } else {
        None
    };
    let stepping = stepping_games(conn)?;
    spans_with_aside(session, &events, until, |extent| {
        aside_stretches(conn, session, extent, now_ms, &stepping)
    })
}

/// Where the play of a session the tracker here runs lies on the clock, in
/// order: from its start up to its latest tick, else its last event or,
/// without one, its start, and past the two where its clock was set back,
/// see `extent::extent_until`. None for a start that does not read.
fn running_extent(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    session: &Session,
) -> Result<Option<(i64, i64)>> {
    let end = match live.counted(&session.id) {
        Some((counted_at_ms, _)) => Some(counted_at_ms),
        None => extent::newest_event_ms(conn, &session.id)?
            .or_else(|| wall_ms(&session.started_at_wall)),
    };
    match end {
        Some(end) => extent::extent_until(conn, session, end),
        None => Ok(None),
    }
}

/// The moment `running_spans` places a session the tracker here runs up
/// to, which none of its stretches goes past, see `running_extent`. None
/// when nothing is placed.
pub(crate) fn placed_until(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    session: &Session,
) -> Result<Option<i64>> {
    Ok(running_extent(conn, live, session)?.map(|(_, until)| until))
}

/// What was played between two moments, running sessions up to the latest
/// tick.
struct RangePlay {
    /// Each slice with its session and the game that recorded it.
    slices: Vec<(String, String, Slice)>,
    /// Each stretch with the game it counts as. Empty unless asked for.
    spans: Vec<(String, Span)>,
    /// The stretches of the sessions in quarter hours that copies of one
    /// game share, by session, which tell how long the copies ran at once.
    copies: HashMap<String, Vec<Span>>,
}

/// A read of `table`, the slices or the stretches, in `range` from `?1` up
/// to `?2`. The read of a game, `?3` with the games linked to it, starts
/// from their sessions, as the range alone would read the rows of every game.
fn range_sql(table: &str, columns: &str, range: &str, of_game: bool) -> String {
    if of_game {
        format!(
            "SELECT sessions.game_id, {columns}
             FROM sessions CROSS JOIN {table} ON {table}.session_id = sessions.id
             WHERE (sessions.game_id = ?3 OR sessions.game_id IN
                    (SELECT game_id FROM game_links WHERE linked_game_id = ?3))
               AND {range}"
        )
    } else {
        format!(
            "SELECT sessions.game_id, {columns}
             FROM {table} JOIN sessions ON sessions.id = {table}.session_id
             WHERE {range}"
        )
    }
}

/// The rows of a `range_sql` read, of every game or of `game_id`.
fn range_rows<T>(
    stmt: &mut rusqlite::Statement<'_>,
    (from_ms, to_ms): (i64, i64),
    game_id: Option<&str>,
    row: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let rows = match game_id {
        Some(game) => stmt.query_map(params![from_ms, to_ms, game], row),
        None => stmt.query_map(params![from_ms, to_ms], row),
    };
    rows?.collect::<rusqlite::Result<_>>().map_err(map_db)
}

/// The slices of the quarter hours from `from_ms` up to `to_ms`, and with
/// `spans_from` the stretches with time from then up to `to_ms`, of every
/// game or of `game_id` and the games linked to it, the sessions the
/// tracker here runs placed up to the latest tick, read on `conn` in the
/// transaction of the page that asks, so a session that ends in between
/// counts once, as running or as stored.
#[expect(clippy::too_many_arguments)]
fn range_play(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    links: &HashMap<String, String>,
    from_ms: i64,
    to_ms: i64,
    game_id: Option<&str>,
    now_ms: i64,
    spans_from: Option<i64>,
) -> Result<RangePlay> {
    let mut stmt = conn.prepare_cached(&range_sql(
        "play_slices",
        "play_slices.session_id, play_slices.slice_start, play_slices.runtime_ms,
             play_slices.active_ms, play_slices.idle_ms",
        "play_slices.slice_start >= ?1 AND play_slices.slice_start < ?2",
        game_id.is_some(),
    ))?;
    let mut slices: Vec<(String, String, Slice)> =
        range_rows(&mut stmt, (from_ms, to_ms), game_id, |row| {
            Ok((
                row.get::<_, String>(1)?,
                row.get::<_, String>(0)?,
                Slice {
                    start_ms: row.get(2)?,
                    runtime_ms: row.get(3)?,
                    active_ms: row.get(4)?,
                    idle_ms: row.get(5)?,
                },
            ))
        })?;
    let shown = |game: String| links.get(&game).cloned().unwrap_or(game);
    let running = running_sessions(conn, game_id)?;
    let unstored = running_ids(conn)?;
    slices.retain(|(session, ..)| !unstored.contains(session));
    let mut spans = Vec::new();
    if let Some(spans_from) = spans_from {
        let mut stmt = conn.prepare_cached(&range_sql(
            "play_spans",
            &format!("play_spans.session_id, {}", span_columns("play_spans")),
            "play_spans.span_end >= ?1 AND play_spans.span_start < ?2
                 AND play_spans.runtime_ms > 0",
            game_id.is_some(),
        ))?;
        let rows = range_rows(&mut stmt, (spans_from, to_ms), game_id, |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                span_from(row, 2)?,
            ))
        })?;
        spans.extend(
            rows.into_iter()
                .filter(|(_, session, _)| !unstored.contains(session))
                .map(|(game, _, span)| (shown(game), span)),
        );
    }
    let mut open = HashMap::new();
    for session in running {
        if placed_until(conn, live, &session)?.is_none_or(|until| until < from_ms) {
            continue;
        }
        let placed = running_spans(conn, live, &session, now_ms)?;
        slices.extend(
            slices_from(&placed)
                .into_iter()
                .filter(|slice| slice.start_ms >= from_ms && slice.start_ms < to_ms)
                .map(|slice| (session.id.clone(), session.game_id.clone(), slice)),
        );
        if let Some(spans_from) = spans_from {
            let game = shown(session.game_id.clone());
            spans.extend(
                placed
                    .iter()
                    .filter(|span| span.end_ms >= spans_from && span.start_ms < to_ms)
                    .map(|span| (game.clone(), *span)),
            );
        }
        open.insert(session.id, placed);
    }
    let copies = copy_spans(conn, &by_shown_game(&slices, links), open)?;
    Ok(RangePlay {
        slices,
        spans,
        copies,
    })
}

/// A slice as `counted_once` takes it: the game it counts as, its session,
/// the game that recorded it and the slice.
type CopyCell<'a> = (&'a str, &'a str, &'a str, Slice);

/// `slices`, each a session, the game that recorded it and a slice, as
/// `counted_once` takes them.
fn by_shown_game<'a>(
    slices: &'a [(String, String, Slice)],
    links: &'a HashMap<String, String>,
) -> Vec<CopyCell<'a>> {
    slices
        .iter()
        .map(|(session, game, slice)| {
            (
                links.get(game).map_or(game.as_str(), String::as_str),
                session.as_str(),
                game.as_str(),
                *slice,
            )
        })
        .collect()
}

/// The quarter hours that copies of one game share, each as the indexes of
/// their slices in `slices`. Only copies two games recorded share one: the
/// sessions of one game never ran at once, and where they show at one time
/// its device's clock was set back, so it played them both.
fn shared_cells(slices: &[CopyCell]) -> Vec<Vec<usize>> {
    let mut cells: HashMap<(&str, i64), Vec<usize>> = HashMap::new();
    for (index, (game, _, _, slice)) in slices.iter().enumerate() {
        cells.entry((game, slice.start_ms)).or_default().push(index);
    }
    cells
        .into_values()
        .filter(|indices| {
            indices
                .iter()
                .any(|&index| slices[index].2 != slices[indices[0]].2)
        })
        .collect()
}

/// The stretches `counted_once` needs for `slices`, those of the sessions
/// in quarter hours that copies of one game share, by session: running
/// ones as `open` placed them, the others as stored.
fn copy_spans(
    conn: &rusqlite::Connection,
    slices: &[CopyCell],
    mut open: HashMap<String, Vec<Span>>,
) -> Result<HashMap<String, Vec<Span>>> {
    let mut sessions: BTreeSet<&str> = BTreeSet::new();
    let (mut from_ms, mut to_ms) = (i64::MAX, i64::MIN);
    for indices in shared_cells(slices) {
        for index in indices {
            let (_, session, _, slice) = &slices[index];
            sessions.insert(session);
            from_ms = from_ms.min(slice.start_ms);
            to_ms = to_ms.max(slice.start_ms + PLAY_SLICE_MS);
        }
    }
    let mut spans: HashMap<String, Vec<Span>> = HashMap::new();
    let stored: Vec<&str> = sessions
        .iter()
        .copied()
        .filter(|session| !open.contains_key(*session))
        .collect();
    if !stored.is_empty() {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT play_spans.session_id, {} FROM play_spans
                 WHERE session_id IN (SELECT value FROM json_each(?1))
                   AND span_end >= ?2 AND span_start < ?3 AND runtime_ms > 0",
            span_columns("play_spans")
        ))?;
        let ids = serde_json::to_string(&stored).unwrap_or_default();
        let rows = stmt.query_map(params![ids, from_ms, to_ms], |row| {
            Ok((row.get::<_, String>(0)?, span_from(row, 1)?))
        })?;
        for row in rows {
            let (session, span) = row?;
            spans.entry(session).or_default().push(span);
        }
    }
    for session in sessions {
        if let Some(placed) = open.remove(session) {
            spans.insert(session.to_owned(), placed);
        }
    }
    Ok(spans)
}

/// Where `Span::amounts` and the sums of this module keep the runtime.
const RUNTIME: usize = 0;
/// Where they keep the active time.
const ACTIVE: usize = 1;
/// Where they keep the idle time.
const IDLE: usize = 2;

/// A piece of a stretch in one quarter hour: a start, an end and its share
/// of the stretch's runtime, active and idle time, spread evenly.
type Piece = (i64, i64, [f64; 3]);

/// The part of `span` in the quarter hour from `cell`, if any. A stretch
/// without length lies where it ended.
#[allow(
    clippy::cast_precision_loss,
    reason = "milliseconds of play fit f64 exactly"
)]
fn piece_in(span: &Span, cell: i64) -> Option<Piece> {
    let length = span.length_ms();
    if length == 0 {
        return (slice_of(span.end_ms) == cell).then(|| {
            (
                span.start_ms,
                span.end_ms,
                span.amounts().map(|ms| ms as f64),
            )
        });
    }
    let (from, to) = (
        span.start_ms.max(cell),
        span.end_ms.min(cell + PLAY_SLICE_MS),
    );
    (to > from).then(|| {
        let part = (to - from) as f64 / length as f64;
        (from, to, span.amounts().map(|ms| ms as f64 * part))
    })
}

/// Where a piece lay on its PC's timeline, see `slices::SpanPlace`: the
/// start of the PC, the machine it ran on and its bounds in milliseconds
/// since that start.
type OnTimeline = (i64, i64, i64, i64);

/// A piece with where it lay on its PC's timeline, see `placed_piece`.
type PlacedPiece = (Piece, Option<OnTimeline>);

/// The part of `span` in the quarter hour from `cell`, see `piece_in`, with
/// where it lay on its PC's timeline, its share of the stretch's place. A
/// piece without length has no place there.
fn placed_piece(span: &Span, cell: i64) -> Option<PlacedPiece> {
    let piece = piece_in(span, cell)?;
    let length = span.length_ms();
    let place = span
        .place
        .filter(|_| piece.1 > piece.0 && length > 0)
        .map(|place| {
            let timeline_ms = place.to_ms - place.from_ms;
            let at = |ms: i64| place.from_ms + scaled(timeline_ms, ms - span.start_ms, length);
            (place.start, place.machine, at(piece.0), at(piece.1))
        });
    Some((piece, place))
}

/// A pass of the clock of one machine, see `layered`: the machine and its
/// number among the passes of all its starts.
type Pass = (i64, usize);

/// The pieces of one quarter hour, each with its group and the pass of the
/// clock it lies in, None for one that compares on the clock alone, see
/// `layered`.
struct Layered {
    pieces: Vec<(usize, Piece, Option<Pass>)>,
    groups: usize,
}

impl Layered {
    /// How much of `measure` the groups share, see `real_once`: what each
    /// counts on its own, added up, minus what all count at once.
    fn overlap(&self, measure: usize) -> i64 {
        let each: f64 = (0..self.groups)
            .map(|group| {
                real_once(
                    self.pieces.iter().filter(|piece| piece.0 == group),
                    Some(measure),
                )
            })
            .sum();
        (each - real_once(self.pieces.iter(), Some(measure)))
            .max(0.0)
            .round() as i64
    }

    /// The real time the timed pieces cover, each moment once.
    fn covered_ms(&self) -> i64 {
        real_once(self.pieces.iter(), None).round() as i64
    }
}

/// The `groups` of pieces of one quarter hour, each piece with where it lay
/// on its PC's timeline, with the pass each lies in, see `passes_of`. The
/// passes of one machine are numbered across its starts, as two starts of
/// one machine never ran together, also two that one name of a start holds
/// where it missed a restart, which `passes_of` tells apart.
fn layered(groups: Vec<Vec<PlacedPiece>>) -> Layered {
    let count = groups.len();
    let pieces: Vec<(usize, Piece, Option<OnTimeline>)> = groups
        .into_iter()
        .enumerate()
        .flat_map(|(group, pieces)| {
            pieces
                .into_iter()
                .map(move |(piece, place)| (group, piece, place))
        })
        .collect();
    let mut machines: BTreeMap<i64, BTreeMap<i64, Vec<usize>>> = BTreeMap::new();
    for (index, (_, _, place)) in pieces.iter().enumerate() {
        if let Some((start, machine, ..)) = place {
            machines
                .entry(*machine)
                .or_default()
                .entry(*start)
                .or_default()
                .push(index);
        }
    }
    let mut passes: Vec<Option<Pass>> = vec![None; pieces.len()];
    for (machine, starts) in machines {
        let mut numbered = 0;
        for (_, indices) in starts {
            let kept = passes_of(&pieces, indices);
            let count = kept.iter().map(|&(_, pass)| pass + 1).max().unwrap_or(0);
            for (index, number) in kept {
                passes[index] = Some((machine, numbered + number));
            }
            numbered += count;
        }
    }
    Layered {
        pieces: pieces
            .into_iter()
            .zip(passes)
            .map(|((group, piece, _), pass)| (group, piece, pass))
            .collect(),
        groups: count,
    }
}

/// The passes of the clock among the pieces at `indices` of `pieces`, all
/// of one start of a PC, each piece with the number of its pass. A pass is
/// a stretch of the clock between two of its steps: pieces whose clocks
/// agree, see `slices::same_start`, over the time between them on the
/// timeline lie in one, and so does a piece and one it met there that
/// agrees. A piece whose clock disagrees with one it met lay in another
/// start that the name missed, so it never lies in that one's pass.
fn passes_of(
    pieces: &[(usize, Piece, Option<OnTimeline>)],
    mut indices: Vec<usize>,
) -> Vec<(usize, usize)> {
    let bounds = |index: usize| {
        let (_, piece, place) = &pieces[index];
        let (_, _, from, to) = place.unwrap_or_default();
        (piece.0 - from, from, to)
    };
    // The latest first, in the order a missed restart's later start comes.
    indices.sort_by_key(|&index| {
        let (lag, from, to) = bounds(index);
        (std::cmp::Reverse(to), std::cmp::Reverse(from), lag, index)
    });
    let mut kept: Vec<(usize, usize)> = Vec::with_capacity(indices.len());
    // Each pass by the lag of its first piece and where that piece ended.
    let mut passes: Vec<(i64, i64)> = Vec::new();
    for index in indices {
        let (lag, from, to) = bounds(index);
        let mut met = None;
        let mut apart = Vec::new();
        for &(other, pass) in &kept {
            let (other_lag, other_from, other_to) = bounds(other);
            let (meets, parts) = (from.max(other_from), to.min(other_to));
            if meets < parts {
                if same_start(lag, other_lag, parts) {
                    met.get_or_insert(pass);
                } else {
                    apart.push(pass);
                }
            }
        }
        let pass = met
            .or_else(|| {
                (0..passes.len()).find(|pass| {
                    let (pass_lag, pass_to) = passes[*pass];
                    !apart.contains(pass) && same_start(lag, pass_lag, (to - pass_to).abs())
                })
            })
            .unwrap_or_else(|| {
                passes.push((lag, to));
                passes.len() - 1
            });
        kept.push((index, pass));
    }
    kept
}

/// What `pieces` hold of `measure` once in real time, or the real time
/// their timed pieces cover without one. At each moment of the clock, the
/// passes of one machine that cover it, of all its starts, ran at as many
/// moments of real time, each counting its densest piece there, and the
/// passes of other machines and the pieces on the clock alone, as one more,
/// count as the same moments, the densest of each first, as the clock
/// cannot tell which pass another machine's play met. Without passes that
/// is the densest piece at each moment of the clock. A piece without length
/// counts in full.
#[allow(
    clippy::cast_precision_loss,
    reason = "milliseconds of play fit f64 exactly"
)]
fn real_once<'a>(
    pieces: impl Iterator<Item = &'a (usize, Piece, Option<Pass>)>,
    measure: Option<usize>,
) -> f64 {
    let (timed, untimed): (Vec<_>, Vec<_>) =
        pieces.partition(|(_, (start, end, _), _)| end > start);
    let untimed: f64 = measure.map_or(0.0, |measure| {
        untimed
            .iter()
            .map(|(_, (_, _, amounts), _)| amounts[measure])
            .sum()
    });
    let mut bounds: Vec<i64> = timed
        .iter()
        .flat_map(|(_, (start, end, _), _)| [*start, *end])
        .collect();
    bounds.sort_unstable();
    bounds.dedup();
    let mut real = 0.0;
    let mut layers: BTreeMap<Option<i64>, BTreeMap<usize, f64>> = BTreeMap::new();
    for pair in bounds.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        layers.clear();
        for (_, (start, end, amounts), pass) in &timed {
            if *start > from || *end < to {
                continue;
            }
            let density = measure.map_or(1.0, |measure| amounts[measure] / (end - start) as f64);
            let (of, number) = pass.map_or((None, 0), |(of, number)| (Some(of), number));
            let densest = layers.entry(of).or_default().entry(number).or_insert(0.0);
            *densest = densest.max(density);
        }
        // The densest of each machine's passes meet first.
        let mut ranks: Vec<f64> = Vec::new();
        for passes in layers.values() {
            let mut densities: Vec<f64> = passes.values().copied().collect();
            densities.sort_by(|a, b| b.total_cmp(a));
            for (rank, density) in densities.into_iter().enumerate() {
                match ranks.get_mut(rank) {
                    Some(best) => *best = best.max(density),
                    None => ranks.push(density),
                }
            }
        }
        real += ranks.iter().sum::<f64>() * (to - from) as f64;
    }
    untimed + real
}

/// Clock time with a game running in each quarter hour, games side by side
/// counted once, and how much of it some game was played actively and how
/// much the games only ran idle. `once` holds each shown game's time per
/// quarter hour and `spans` the stretches it was placed from. Where one game
/// ran, that is its time in the slices exactly. Where several did, the
/// stretches tell how much of their time overlapped in real time, see
/// `Layered`, which is taken out.
fn played_by_slice(
    once: &BTreeMap<(String, i64), [i64; 3]>,
    spans: &[(String, Span)],
) -> BTreeMap<i64, [i64; 3]> {
    // The sums, the largest and the count of the games in each quarter hour.
    let mut cells: BTreeMap<i64, ([i64; 3], [i64; 3], usize)> = BTreeMap::new();
    for ((_, start_ms), amounts) in once {
        if amounts[RUNTIME] <= 0 {
            continue;
        }
        let cell = cells.entry(*start_ms).or_default();
        for (index, amount) in amounts.iter().enumerate() {
            cell.0[index] += amount;
            cell.1[index] = cell.1[index].max(*amount);
        }
        cell.2 += 1;
    }
    let shared: BTreeSet<i64> = cells
        .iter()
        .filter(|(_, (_, _, games))| *games > 1)
        .map(|(start_ms, _)| *start_ms)
        .collect();
    // The pieces of each game in each quarter hour that games share.
    let mut pieces: HashMap<i64, BTreeMap<&str, Vec<PlacedPiece>>> = HashMap::new();
    for (game, span) in spans {
        if span.runtime_ms <= 0 || shared.is_empty() {
            continue;
        }
        let first = slice_of(span.start_ms);
        for &cell in shared.range(first..=slice_of(span.end_ms)) {
            if let Some(piece) = placed_piece(span, cell) {
                pieces
                    .entry(cell)
                    .or_default()
                    .entry(game.as_str())
                    .or_default()
                    .push(piece);
            }
        }
    }
    cells
        .into_iter()
        .map(|(start_ms, (sum, largest, _))| {
            let Some(games) = pieces.get(&start_ms) else {
                return (start_ms, sum);
            };
            let layered = layered(games.values().cloned().collect());
            let once = |measure: usize| {
                (sum[measure] - layered.overlap(measure)).clamp(largest[measure], sum[measure])
            };
            let played = once(RUNTIME);
            let active = once(ACTIVE).min(played);
            // A moment one game was played in and another sat idle is active.
            let idle = (played - active).clamp(0, sum[IDLE]);
            (start_ms, [played, active, idle])
        })
        .collect()
}

/// Time played in one period, games side by side counted once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct PeriodPlay {
    /// The period, as `PlayTotal::bucket` names it.
    pub bucket: String,
    /// Clock time with a game running.
    pub played_ms: i64,
    /// Of that, the time some game was played actively.
    pub active_ms: i64,
    /// And the time the games only ran idle.
    pub idle_ms: i64,
}

/// The time played of each bucket with play in `played`, quarter hours as
/// `played_by_slice` gives them, oldest bucket first.
fn periods_of<Tz: TimeZone>(
    tz: &Tz,
    played: &BTreeMap<i64, [i64; 3]>,
    bucket: Bucket,
) -> Vec<PeriodPlay> {
    let mut periods: BTreeMap<String, [i64; 3]> = BTreeMap::new();
    for (start_ms, amounts) in played {
        if amounts[RUNTIME] <= 0 {
            continue;
        }
        if let Some(key) = bucket_of(tz, *start_ms, bucket) {
            let total = periods.entry(key).or_default();
            for (sum, amount) in total.iter_mut().zip(amounts) {
                *sum += amount;
            }
        }
    }
    periods
        .into_iter()
        .map(|(bucket, [played_ms, active_ms, idle_ms])| PeriodPlay {
            bucket,
            played_ms,
            active_ms,
            idle_ms,
        })
        .collect()
}

/// Fills in the time set aside of sessions whose game steps aside for
/// others, and of sessions added by hand where another device recorded
/// play: what the session holds minus what its slices count and what its
/// stretches yield to copies of its play. Running sessions, already brought
/// up to the latest tick, are placed up to it.
#[cfg(test)]
pub fn fill_set_aside(
    db: &Database,
    live: &LiveSessions,
    sessions: &mut [Session],
    now_ms: i64,
) -> Result<()> {
    db.with_transaction(|conn| fill_set_aside_in(conn, live, sessions, now_ms))
}

/// `fill_set_aside` on `conn`, as in a transaction of the caller.
fn fill_set_aside_in(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    sessions: &mut [Session],
    now_ms: i64,
) -> Result<()> {
    {
        let stepping: HashSet<String> = {
            let mut stmt =
                conn.prepare_cached(&format!("SELECT id FROM games WHERE {STEPS_ASIDE}"))?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        // Found through the index of first events added by hand.
        let by_hand: HashSet<String> = {
            let mut stmt = conn.prepare_cached(
                "SELECT session_id FROM session_events WHERE event_type = 'added_manually'",
            )?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if stepping.is_empty() && by_hand.is_empty() {
            return Ok(());
        }
        let sets_aside = |session: &Session| {
            stepping.contains(&session.game_id) || by_hand.contains(&session.id)
        };
        // Stored sessions read what their slices count, which the running
        // sessions the live bar asks for every few seconds do not need.
        let running = if sessions
            .iter()
            .any(|session| session.ended_at_wall.is_none())
        {
            running_ids(conn)?
        } else {
            HashSet::new()
        };
        let stored: Vec<&str> = sessions
            .iter()
            .filter(|session| !running.contains(&session.id) && sets_aside(session))
            .map(|session| session.id.as_str())
            .collect();
        // What a stored session keeps is what its slices count and what its
        // stretches yield to copies of its play, which is no time set
        // aside, see `fill_yielded_in`.
        let mut kept: HashMap<String, [i64; 3]> = HashMap::new();
        if !stored.is_empty() {
            let ids = serde_json::to_string(&stored).unwrap_or_default();
            for sums in [
                "SELECT session_id, SUM(runtime_ms), SUM(active_ms), SUM(idle_ms)
                     FROM play_slices
                     WHERE session_id IN (SELECT value FROM json_each(?1))
                     GROUP BY session_id",
                "SELECT session_id,
                        SUM(yielded_runtime_ms), SUM(yielded_active_ms), SUM(yielded_idle_ms)
                     FROM play_spans
                     WHERE session_id IN (SELECT value FROM json_each(?1))
                     GROUP BY session_id",
            ] {
                let mut stmt = conn.prepare_cached(sums)?;
                let rows = stmt.query_map([&ids], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        [row.get::<_, i64>(1)?, row.get(2)?, row.get(3)?],
                    ))
                })?;
                for row in rows {
                    let (id, part) = row?;
                    let total = kept.entry(id).or_default();
                    for (total, part) in total.iter_mut().zip(part) {
                        *total += part;
                    }
                }
            }
        }
        for session in sessions.iter_mut().filter(|session| sets_aside(session)) {
            let kept = if running.contains(&session.id) {
                sum_of(&slices_from(&running_spans(conn, live, session, now_ms)?))
            } else {
                kept.get(&session.id).copied().unwrap_or_default()
            };
            session.set_aside_ms = session.runtime_ms.saturating_sub(kept[0]).max(0);
            session.set_aside_active_ms = session.active_ms.saturating_sub(kept[1]).max(0);
            session.set_aside_idle_ms = session.idle_ms.saturating_sub(kept[2]).max(0);
        }
        Ok(())
    }
}

/// Each slice as it counts, in the order given. One game cannot be played
/// twice at once, so where copies of it that two games recorded ran at the
/// same time, like linked installs, two PCs or two installs on one phone,
/// the time their stretches in `spans` overlap in real time, see
/// `Layered`, counts once, shared by what each copy ran. A quarter
/// hour holds no more than it lasts or than the real time its pieces
/// cover, which reach past it where a PC showed it twice, or than the game
/// that put the most in it put there, as a device whose clock was set back
/// while it played showed that quarter hour twice and played it both
/// times. A moment one copy was played in while another sat idle counts as
/// active. Time without a stretch of clock has no place on the clock to
/// share and counts in full.
fn counted_once(slices: &[CopyCell], spans: &HashMap<String, Vec<Span>>) -> Vec<Slice> {
    let mut counted: Vec<Slice> = slices.iter().map(|(.., slice)| *slice).collect();
    for indices in shared_cells(slices) {
        let cell = slices[indices[0]].3.start_ms;
        let measure = |pick: fn(&Slice) -> i64| -> Vec<i64> {
            indices
                .iter()
                .map(|&index| pick(&slices[index].3))
                .collect()
        };
        // Each recording game's pieces of clock in the quarter hour, and
        // what it put there in all and without a stretch of clock.
        let mut makers: BTreeMap<&str, (Vec<PlacedPiece>, [i64; 3], i64)> = BTreeMap::new();
        let mut seen = HashSet::new();
        for &index in &indices {
            let (_, session, recorded, slice) = &slices[index];
            let maker = makers.entry(recorded).or_default();
            maker.1[RUNTIME] += slice.runtime_ms;
            maker.1[ACTIVE] += slice.active_ms;
            maker.1[IDLE] += slice.idle_ms;
            if !seen.insert(*session) {
                continue;
            }
            for piece in spans
                .get(*session)
                .into_iter()
                .flatten()
                .filter_map(|span| placed_piece(span, cell))
            {
                if piece.0.1 <= piece.0.0 {
                    maker.2 += piece.0.2[RUNTIME].round() as i64;
                }
                maker.0.push(piece);
            }
        }
        // The most one recording game put in the quarter hour, in all, of
        // active time and on the clock, and the time without a place there.
        let (mut most, mut most_active, mut most_timed, mut untimed) = (0, 0, 0, 0);
        let mut placed: Vec<Vec<PlacedPiece>> = Vec::new();
        for (pieces, sums, without_clock) in makers.into_values() {
            let without_clock = without_clock.min(sums[RUNTIME]);
            most = most.max(sums[RUNTIME]);
            most_active = most_active.max(sums[ACTIVE]);
            most_timed = most_timed.max(sums[RUNTIME] - without_clock);
            untimed += without_clock;
            placed.push(pieces);
        }
        let layered = layered(placed);
        let runtimes = measure(|slice| slice.runtime_ms);
        let whole: i64 = runtimes.iter().sum();
        let lasts = PLAY_SLICE_MS.max(layered.covered_ms());
        let kept = (whole - layered.overlap(RUNTIME))
            .min(most_timed.max(lasts) + untimed)
            .max(most);
        if kept >= whole {
            continue;
        }
        // Active where any copy was, as with games side by side.
        let actives = measure(|slice| slice.active_ms);
        let idles = measure(|slice| slice.idle_ms);
        let active_sum: i64 = actives.iter().sum();
        let kept_active = (active_sum - layered.overlap(ACTIVE))
            .clamp(most_active, active_sum)
            .min(kept);
        let kept_idle = (kept - kept_active).clamp(0, idles.iter().sum::<i64>());
        let runtime = apportion(&runtimes, kept);
        let active = apportion(&actives, kept_active);
        let idle = apportion(&idles, kept_idle);
        for (part, &index) in indices.iter().enumerate() {
            counted[index].runtime_ms = runtime[part];
            counted[index].active_ms = active[part];
            counted[index].idle_ms = idle[part];
        }
    }
    counted
}

/// Brings sessions to the tracker's latest tick and to what counts of them,
/// each shown as the game it counts as, the way every page gets them.
#[cfg(test)]
pub fn as_shown(
    db: &Database,
    live: &LiveSessions,
    sessions: &mut [Session],
    now_ms: i64,
) -> Result<()> {
    db.with_transaction(|conn| as_shown_in(conn, live, sessions, now_ms).map(|_| ()))
}

/// `as_shown` on `conn`, as in the transaction of the page that asks, with
/// the time each session shares, see `show_counted_in`.
pub(crate) fn as_shown_in(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    sessions: &mut [Session],
    now_ms: i64,
) -> Result<Sharing> {
    for session in sessions.iter_mut() {
        live.apply(session);
    }
    let sharing = show_counted_in(conn, live, sessions, now_ms)?;
    name_holders(conn, sessions, &sharing)?;
    show_linked_games(conn, sessions)?;
    Ok(sharing)
}

/// Shows a session of a linked game, another install here or a game of
/// another PC, as one of the game it is linked to, and says which game
/// recorded it. Only the shown game changes, the session's history keeps
/// the game it was recorded with.
pub(crate) fn show_linked_games(
    conn: &rusqlite::Connection,
    sessions: &mut [Session],
) -> Result<()> {
    let links = games::links_in(conn)?;
    if links.is_empty() {
        return Ok(());
    }
    for session in sessions {
        if let Some(linked) = links.get(&session.game_id) {
            let recorded = std::mem::replace(&mut session.game_id, linked.clone());
            session.recorded_game_id = Some(recorded);
        }
    }
    Ok(())
}

/// Brings sessions to what pages show: each keeps its record, and gets the
/// parts of it that count elsewhere, the time set aside in `set_aside_*`
/// and the time counted with another copy of its game in
/// `copy_overlap_*`, and what it adds to totals in `counted_*`, which those
/// parts add up to the record with, and whether it is play. Running
/// sessions, already brought up to the latest tick, are placed up to it.
/// It reads all of it in one transaction, so a write between its parts
/// never makes them disagree.
#[cfg(test)]
pub fn show_counted(
    db: &Database,
    live: &LiveSessions,
    sessions: &mut [Session],
    now_ms: i64,
) -> Result<()> {
    db.with_transaction(|conn| show_counted_in(conn, live, sessions, now_ms).map(|_| ()))
}

/// `show_counted` on `conn`, as in a transaction of the caller.
/// Returns with which sessions each one shares time, which `name_holders`
/// turns into the device of a line's note.
pub(crate) fn show_counted_in(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    sessions: &mut [Session],
    now_ms: i64,
) -> Result<Sharing> {
    fill_set_aside_in(conn, live, sessions, now_ms)?;
    let (beside, shared_at) = fill_copy_overlap_in(conn, live, sessions, now_ms)?;
    let yielding = fill_yielded_in(conn, sessions)?;
    for session in sessions {
        let record = [session.runtime_ms, session.active_ms, session.idle_ms].map(|ms| ms.max(0));
        let mut aside = [
            session.set_aside_ms,
            session.set_aside_active_ms,
            session.set_aside_idle_ms,
        ];
        let mut overlap = [
            session.copy_overlap_ms,
            session.copy_overlap_active_ms,
            session.copy_overlap_idle_ms,
        ];
        // No part holds more than the record leaves it, so the parts and
        // what counts add up to the record.
        let mut counted = [0; 3];
        for measure in [RUNTIME, ACTIVE, IDLE] {
            aside[measure] = aside[measure].clamp(0, record[measure]);
            overlap[measure] = overlap[measure].clamp(0, record[measure] - aside[measure]);
            counted[measure] = record[measure] - aside[measure] - overlap[measure];
        }
        [
            session.set_aside_ms,
            session.set_aside_active_ms,
            session.set_aside_idle_ms,
        ] = aside;
        [
            session.copy_overlap_ms,
            session.copy_overlap_active_ms,
            session.copy_overlap_idle_ms,
        ] = overlap;
        [
            session.counted_runtime_ms,
            session.counted_active_ms,
            session.counted_idle_ms,
        ] = counted;
        session.counts_as_play = counts_as_play(session);
    }
    Ok(Sharing {
        beside,
        yielding,
        shared_at,
    })
}

/// The sessions each session shared its quarter hours with, by session.
type Beside = HashMap<String, BTreeSet<String>>;

/// Where each session's time counted with another copy fell, see
/// `Sharing::shared_at`.
pub(crate) type SharedAt = HashMap<String, Vec<(i64, i64)>>;

/// With which sessions each session that counts time with another copy of
/// its game shares it, as `show_counted_in` finds them.
#[derive(Debug, Default)]
pub(crate) struct Sharing {
    /// The sessions in the quarter hours each shared, by session.
    beside: Beside,
    /// The copies of phone play that yield time to copies above them.
    yielding: Vec<String>,
    /// Where the time each session counts with another copy of its game
    /// running beside it fell: the start of each quarter hour with the
    /// runtime it shares there. The time a copy of phone play yields its
    /// stretches already leave out.
    pub(crate) shared_at: SharedAt,
}

/// Names on each of `sessions` the device whose copy holds the time it
/// counts with another copy, where one device other than its own holds it
/// all, see `Session::copy_overlap_device`, from `sharing` as
/// `show_counted_in` gave it. Only the pages that show a line's note ask,
/// as finding the copies of phone play reads every copy of an app.
pub(crate) fn name_holders(
    conn: &rusqlite::Connection,
    sessions: &mut [Session],
    sharing: &Sharing,
) -> Result<()> {
    let copies = copies::copies_of(conn, &sharing.yielding)?;
    name_holders_among(conn, sessions, sharing, &copies)
}

/// `name_holders` with `copies`, the copies of the play of at least each
/// session that yields, by session, as a page that read them already
/// holds them.
pub(crate) fn name_holders_among(
    conn: &rusqlite::Connection,
    sessions: &mut [Session],
    sharing: &Sharing,
    copies: &HashMap<String, Vec<String>>,
) -> Result<()> {
    let mut holders: HashMap<String, BTreeSet<String>> = HashMap::new();
    let devices = devices_of(conn, sharing.beside.values().flatten().map(String::as_str))?;
    for (id, others) in &sharing.beside {
        holders.entry(id.clone()).or_default().extend(
            others
                .iter()
                .filter_map(|other| devices.get(other).cloned()),
        );
    }
    // Of the copies beside one that yields, those that hold time.
    let copies: Vec<(&String, &Vec<String>)> = sharing
        .yielding
        .iter()
        .filter_map(|id| Some((id, copies.get(id)?)))
        .collect();
    let holding = holding_devices(
        conn,
        copies
            .iter()
            .flat_map(|(_, beside)| beside.iter().map(String::as_str)),
    )?;
    for (id, beside) in copies {
        holders
            .entry(id.clone())
            .or_default()
            .extend(beside.iter().filter_map(|copy| holding.get(copy).cloned()));
    }
    for session in sessions {
        session.copy_overlap_device = match holders.get(&session.id) {
            Some(devices) if session.copy_overlap_ms > 0 && devices.len() == 1 => devices
                .first()
                .filter(|device| **device != session.device_id)
                .cloned(),
            _ => None,
        };
    }
    Ok(())
}

/// The devices that recorded those of the copies of phone play `ids` that
/// hold time in their slices, by session. No tracker runs those.
fn holding_devices<'a>(
    conn: &rusqlite::Connection,
    ids: impl IntoIterator<Item = &'a str>,
) -> Result<HashMap<String, String>> {
    let ids: BTreeSet<&str> = ids.into_iter().collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT id, device_id FROM sessions
             WHERE id IN (SELECT value FROM json_each(?1))
               AND EXISTS (SELECT 1 FROM play_slices
                   WHERE play_slices.session_id = sessions.id AND play_slices.runtime_ms > 0)",
    )?;
    let rows = stmt.query_map([serde_json::to_string(&ids).unwrap_or_default()], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

/// The devices that recorded the sessions `ids`, by session.
fn devices_of<'a>(
    conn: &rusqlite::Connection,
    ids: impl IntoIterator<Item = &'a str>,
) -> Result<HashMap<String, String>> {
    let ids: BTreeSet<&str> = ids.into_iter().collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT id, device_id FROM sessions WHERE id IN (SELECT value FROM json_each(?1))",
    )?;
    let rows = stmt.query_map([serde_json::to_string(&ids).unwrap_or_default()], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

/// Adds to the time each session a phone's usage read wrote shares with
/// copies of its play what it yields to those ranked above it, see
/// `usage::copies::cut`, which stays in its record but counts nowhere, as
/// the copy above holds it: what its slices leave out but for the time
/// set aside, so it agrees with the totals. No tracker runs such a session,
/// so one held open keeps its slices too. Returns those that yield.
fn fill_yielded_in(conn: &rusqlite::Connection, sessions: &mut [Session]) -> Result<Vec<String>> {
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    {
        let ids: Vec<&str> = sessions.iter().map(|session| session.id.as_str()).collect();
        let read: HashSet<String> = {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT started.session_id FROM session_events AS started
                     WHERE {}
                       AND started.session_id IN (SELECT value FROM json_each(?1))",
                crate::tracking::usage::READ_START
            ))?;
            let rows = stmt
                .query_map([serde_json::to_string(&ids).unwrap_or_default()], |row| {
                    row.get(0)
                })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if read.is_empty() {
            return Ok(Vec::new());
        }
        let stored: Vec<&str> = sessions
            .iter()
            .filter(|session| read.contains(&session.id))
            .map(|session| session.id.as_str())
            .collect();
        let kept: HashMap<String, [i64; 3]> = {
            let mut stmt = conn.prepare_cached(
                "SELECT session_id, SUM(runtime_ms), SUM(active_ms), SUM(idle_ms)
                     FROM play_slices
                     WHERE session_id IN (SELECT value FROM json_each(?1))
                     GROUP BY session_id",
            )?;
            let rows = stmt.query_map(
                [serde_json::to_string(&stored).unwrap_or_default()],
                |row| Ok((row.get(0)?, [row.get(1)?, row.get(2)?, row.get(3)?])),
            )?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut yielding = Vec::new();
        for session in sessions
            .iter_mut()
            .filter(|session| read.contains(&session.id))
        {
            let kept = kept.get(&session.id).copied().unwrap_or_default();
            let lost = [
                session.runtime_ms - session.set_aside_ms - kept[0],
                session.active_ms - session.set_aside_active_ms - kept[1],
                session.idle_ms - session.set_aside_idle_ms - kept[2],
            ];
            session.copy_overlap_ms += lost[0].max(0);
            session.copy_overlap_active_ms += lost[1].max(0);
            session.copy_overlap_idle_ms += lost[2].max(0);
            if lost[0] > 0 {
                yielding.push(session.id.clone());
            }
        }
        Ok(yielding)
    }
}

/// Each shown game's time per quarter hour, its copies running at the same
/// time counted once.
fn once_at_a_time(
    range: &RangePlay,
    links: &HashMap<String, String>,
) -> BTreeMap<(String, i64), [i64; 3]> {
    let shown = by_shown_game(&range.slices, links);
    let mut summed: BTreeMap<(String, i64), [i64; 3]> = BTreeMap::new();
    for ((game, ..), slice) in shown.iter().zip(counted_once(&shown, &range.copies)) {
        let total = summed
            .entry(((*game).to_owned(), slice.start_ms))
            .or_default();
        total[0] += slice.runtime_ms;
        total[1] += slice.active_ms;
        total[2] += slice.idle_ms;
    }
    summed
}

/// Stored slices from `from_ms` on in quarter hours that copies of one shown
/// game share, each with its session, its shown game and the game that
/// recorded it.
fn stored_shared_slices(conn: &rusqlite::Connection, from_ms: i64) -> Result<Vec<CopySlice>> {
    // Only a quarter hour that holds two slices or more can be shared, and
    // the index of slice starts finds those alone.
    let mut stmt = conn.prepare_cached(
        "WITH crowded AS (
                 SELECT slice_start FROM play_slices
                 WHERE slice_start >= ?1
                 GROUP BY slice_start HAVING COUNT(*) > 1),
             placed AS (
                 SELECT play_slices.session_id, play_slices.slice_start, play_slices.runtime_ms,
                        play_slices.active_ms, play_slices.idle_ms,
                        COALESCE(game_links.linked_game_id, sessions.game_id) AS game,
                        sessions.game_id AS recorded
                 FROM crowded
                 JOIN play_slices ON play_slices.slice_start = crowded.slice_start
                 JOIN sessions ON sessions.id = play_slices.session_id
                 LEFT JOIN game_links ON game_links.game_id = sessions.game_id
                 WHERE play_slices.slice_start >= ?1),
             shared AS (
                 SELECT game, slice_start FROM placed
                 GROUP BY game, slice_start HAVING COUNT(DISTINCT recorded) > 1)
             SELECT placed.session_id, placed.game, placed.recorded, placed.slice_start,
                    placed.runtime_ms, placed.active_ms, placed.idle_ms
             FROM placed JOIN shared USING (game, slice_start)",
    )?;
    let rows = stmt.query_map([from_ms], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            Slice {
                start_ms: row.get(3)?,
                runtime_ms: row.get(4)?,
                active_ms: row.get(5)?,
                idle_ms: row.get(6)?,
            },
        ))
    })?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

/// The first stored quarter hour of the sessions `ids`.
fn first_stored_slice(conn: &rusqlite::Connection, ids: &[&str]) -> Result<Option<i64>> {
    if ids.is_empty() {
        return Ok(None);
    }
    let ids = serde_json::to_string(ids).unwrap_or_default();
    conn.prepare_cached(
        "SELECT MIN(slice_start) FROM play_slices
         WHERE session_id IN (SELECT value FROM json_each(?1))",
    )
    .and_then(|mut stmt| stmt.query_row([ids], |row| row.get(0)))
    .map_err(map_db)
}

/// Stored slices of the games `game_ids` from `from_ms` on, each with its
/// session and the game that recorded it.
fn stored_slices_since(
    conn: &rusqlite::Connection,
    game_ids: &[String],
    from_ms: i64,
) -> Result<Vec<(String, String, Slice)>> {
    let ids = serde_json::to_string(game_ids).unwrap_or_default();
    let mut stmt = conn.prepare_cached(
        "SELECT play_slices.session_id, sessions.game_id, play_slices.slice_start,
                    play_slices.runtime_ms, play_slices.active_ms, play_slices.idle_ms
             FROM play_slices JOIN sessions ON sessions.id = play_slices.session_id
             WHERE play_slices.slice_start >= ?1
               AND sessions.game_id IN (SELECT value FROM json_each(?2))",
    )?;
    let rows = stmt.query_map(params![from_ms, ids], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            Slice {
                start_ms: row.get(2)?,
                runtime_ms: row.get(3)?,
                active_ms: row.get(4)?,
                idle_ms: row.get(5)?,
            },
        ))
    })?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

/// Sessions the tracker here runs that another session of the same shown
/// game ran beside, each with the games that count as that game, the shown
/// one first, and where its play begins on the clock, see
/// `running_extent`. Another session counts where its play reaches past
/// that, by its end or its stored stretches.
fn running_beside_copies(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
) -> Result<Vec<(Session, Vec<String>, i64)>> {
    let mut beside = Vec::new();
    for session in running_sessions(conn, None)? {
        let Some((from_ms, _)) = running_extent(conn, live, &session)? else {
            continue;
        };
        let set = games::linked_set(conn, &session.game_id)?;
        let ids = serde_json::to_string(&set).unwrap_or_default();
        let from = chrono::DateTime::from_timestamp_millis(from_ms).map_or_else(
            || session.started_at_wall.clone(),
            crate::integrity::format_timestamp,
        );
        let other: bool = conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM sessions
                     WHERE id != ?1 AND game_id IN (SELECT value FROM json_each(?2))
                       AND (ended_at_wall IS NULL OR ended_at_wall > ?3
                           OR EXISTS (SELECT 1 FROM play_spans
                               WHERE play_spans.session_id = sessions.id AND span_end > ?4
                                 AND play_spans.runtime_ms > 0)))",
            )
            .and_then(|mut stmt| {
                stmt.query_row(params![session.id, ids, from, from_ms], |row| row.get(0))
            })?;
        if other {
            beside.push((session, set, from_ms));
        }
    }
    Ok(beside)
}

/// Fills in the time each session shares with another copy of its game in
/// the same quarter hours, which the totals count once. Running sessions,
/// already brought up to the latest tick, are placed up to it.
#[cfg(test)]
pub fn fill_copy_overlap(
    db: &Database,
    live: &LiveSessions,
    sessions: &mut [Session],
    now_ms: i64,
) -> Result<()> {
    db.with_transaction(|conn| fill_copy_overlap_in(conn, live, sessions, now_ms))
        .map(|_| ())
}

/// `fill_copy_overlap` on `conn`, as in a transaction of the caller.
/// Returns the sessions each one that shares time shared its quarter hours
/// with, and where its shared time fell, see `Sharing::shared_at`.
fn fill_copy_overlap_in(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    sessions: &mut [Session],
    now_ms: i64,
) -> Result<(Beside, SharedAt)> {
    if sessions.is_empty() {
        return Ok(Default::default());
    }
    let (slices, spans) = copy_slices(conn, live, sessions, now_ms)?;
    if slices.is_empty() {
        return Ok(Default::default());
    }
    let cells = copy_cells(&slices);
    let counted = counted_once(&cells, &spans);
    let mut shared: HashMap<&str, [i64; 3]> = HashMap::new();
    let mut shared_at = SharedAt::new();
    for ((session, .., slice), counted) in slices.iter().zip(&counted) {
        let lost = [
            slice.runtime_ms - counted.runtime_ms,
            slice.active_ms - counted.active_ms,
            slice.idle_ms - counted.idle_ms,
        ];
        if lost != [0; 3] {
            let sum = shared.entry(session.as_str()).or_default();
            for (total, part) in sum.iter_mut().zip(lost) {
                *total += part;
            }
        }
        if lost[0] > 0 {
            shared_at
                .entry(session.clone())
                .or_default()
                .push((slice.start_ms, lost[0]));
        }
    }
    // The sessions each that shares time ran beside in those quarter hours.
    let mut beside: HashMap<&str, BTreeSet<&str>> = HashMap::new();
    for indices in shared_cells(&cells) {
        for &index in &indices {
            if slices[index].3 == counted[index] {
                continue;
            }
            let own = cells[index].1;
            beside.entry(own).or_default().extend(
                indices
                    .iter()
                    .map(|&other| cells[other].1)
                    .filter(|other| *other != own),
            );
        }
    }
    for session in sessions.iter_mut() {
        if let Some([runtime_ms, active_ms, idle_ms]) = shared.get(session.id.as_str()) {
            session.copy_overlap_ms = *runtime_ms;
            session.copy_overlap_active_ms = *active_ms;
            session.copy_overlap_idle_ms = *idle_ms;
        }
    }
    let beside = beside
        .into_iter()
        .map(|(id, others)| {
            let others = others.into_iter().map(str::to_owned).collect();
            (id.to_owned(), others)
        })
        .collect();
    Ok((beside, shared_at))
}

/// A slice with its session, its shown game and the game that recorded it.
type CopySlice = (String, String, String, Slice);

/// `slices` as `counted_once` takes them.
fn copy_cells(slices: &[CopySlice]) -> Vec<CopyCell<'_>> {
    slices
        .iter()
        .map(|(session, game, recorded, slice)| {
            (game.as_str(), session.as_str(), recorded.as_str(), *slice)
        })
        .collect()
}

/// The slices `fill_copy_overlap` shares out for `sessions`, and the
/// stretches of those that share a quarter hour.
type CopySlices = (Vec<CopySlice>, HashMap<String, Vec<Span>>);

/// `CopySlices` for `sessions`, read in one snapshot.
fn copy_slices(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    sessions: &[Session],
    now_ms: i64,
) -> Result<CopySlices> {
    let unstored = running_ids(conn)?;
    let any_stored = sessions
        .iter()
        .any(|session| !unstored.contains(&session.id));
    let beside = running_beside_copies(conn, live)?;
    // Only quarter hours with time of the given sessions matter, so
    // nothing before the first of them is read or placed.
    let asked: HashSet<&str> = sessions.iter().map(|session| session.id.as_str()).collect();
    let mut placed: HashMap<String, Vec<Span>> = HashMap::new();
    for (running, ..) in &beside {
        if asked.contains(running.id.as_str()) {
            placed.insert(
                running.id.clone(),
                running_spans(conn, live, running, now_ms)?,
            );
        }
    }
    let stored: Vec<&str> = sessions
        .iter()
        .filter(|session| !unstored.contains(&session.id))
        .map(|session| session.id.as_str())
        .collect();
    let Some(from_ms) = placed
        .values()
        .flat_map(|spans| slices_from(spans))
        .map(|slice| slice.start_ms)
        .chain(first_stored_slice(conn, &stored)?)
        .min()
    else {
        return Ok((Vec::new(), HashMap::new()));
    };
    let mut slices = Vec::new();
    let mut open = HashMap::new();
    {
        let mut seen: HashSet<(String, i64)> = HashSet::new();
        // A running session counts as placed now, never by a stored row.
        let mut add = |session: String, game: String, recorded: String, slice: Slice| {
            if seen.insert((session.clone(), slice.start_ms)) {
                slices.push((session, game, recorded, slice));
            }
        };
        let stored = |session: &String| !unstored.contains(session);
        if any_stored {
            for (session, game, recorded, slice) in stored_shared_slices(conn, from_ms)? {
                if stored(&session) {
                    add(session, game, recorded, slice);
                }
            }
        }
        for (running, set, play_from_ms) in beside {
            let game = set[0].clone();
            let start_ms = slice_of(play_from_ms);
            for (session, recorded, slice) in
                stored_slices_since(conn, &set, start_ms.max(from_ms))?
            {
                if stored(&session) {
                    add(session, game.clone(), recorded, slice);
                }
            }
            let own = match placed.remove(&running.id) {
                Some(own) => own,
                None if placed_until(conn, live, &running)?
                    .is_some_and(|until| until >= from_ms) =>
                {
                    running_spans(conn, live, &running, now_ms)?
                }
                None => Vec::new(),
            };
            for slice in slices_from(&own) {
                add(
                    running.id.clone(),
                    game.clone(),
                    running.game_id.clone(),
                    slice,
                );
            }
            open.insert(running.id, own);
        }
    }
    let spans = copy_spans(conn, &copy_cells(&slices), open)?;
    Ok((slices, spans))
}

/// Each game's time per bucket in `once`, oldest bucket first.
fn bucketed<Tz: TimeZone>(
    tz: &Tz,
    once: &BTreeMap<(String, i64), [i64; 3]>,
    bucket: Bucket,
) -> Vec<PlayTotal> {
    let mut totals: BTreeMap<(String, String), [i64; 3]> = BTreeMap::new();
    for ((game, start_ms), [runtime_ms, active_ms, idle_ms]) in once {
        let Some(key) = bucket_of(tz, *start_ms, bucket) else {
            continue;
        };
        let total = totals.entry((key, game.clone())).or_default();
        total[0] += runtime_ms;
        total[1] += active_ms;
        total[2] += idle_ms;
    }
    totals
        .into_iter()
        .map(
            |((bucket, game_id), [runtime_ms, active_ms, idle_ms])| PlayTotal {
                bucket,
                game_id,
                runtime_ms,
                active_ms,
                idle_ms,
            },
        )
        .collect()
}

/// Each game's time per bucket, from the local day `from` up to but not
/// including `to`, oldest bucket first. Running sessions count up to the
/// tracker's latest tick, at `now_ms`.
#[expect(clippy::too_many_arguments)]
pub fn play_totals<Tz: TimeZone>(
    db: &Database,
    live: &LiveSessions,
    tz: &Tz,
    from: NaiveDate,
    to: NaiveDate,
    bucket: Bucket,
    game_id: Option<&str>,
    now_ms: i64,
) -> Result<Vec<PlayTotal>> {
    // One copy of the counters, so a tick meanwhile moves no part of it.
    let live = &live.snapshot();
    db.with_transaction(|conn| play_totals_in(conn, live, tz, (from, to), bucket, game_id, now_ms))
}

/// `play_totals` on `conn`, as in the transaction of the page that asks.
pub(crate) fn play_totals_in<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    tz: &Tz,
    (from, to): (NaiveDate, NaiveDate),
    bucket: Bucket,
    game_id: Option<&str>,
    now_ms: i64,
) -> Result<Vec<PlayTotal>> {
    // A linked game, another install here or a game of another PC, counts
    // as the game it is linked to.
    let links = games::links_in(conn)?;
    let range = range_play(
        conn,
        live,
        &links,
        day_start_ms(tz, from),
        day_start_ms(tz, to),
        game_id,
        now_ms,
        None,
    )?;
    Ok(bucketed(tz, &once_at_a_time(&range, &links), bucket))
}

/// One launcher's part of the time played in a stretch of days.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct LauncherPlay {
    /// Where the copies came from as their game names it, like `steam` or
    /// `folder_scan`, none for a game added by hand, see
    /// `games::launchers_in`.
    pub launcher: Option<String>,
    /// Its part of the time played, which with the other launchers' parts
    /// adds up to it.
    pub runtime_ms: i64,
    /// Each game's part of that, the most first.
    pub games: Vec<LauncherGame>,
}

/// A game's part of a launcher's part of the time played.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct LauncherGame {
    /// The game shown, which installs linked to it count as.
    pub game_id: String,
    pub runtime_ms: i64,
}

/// Each launcher's part of the time played in `range`, the most first.
/// Each shown game's part of a quarter hour, from `cells` as
/// `split_by_cell` gives them, goes to the launchers of the copies that
/// recorded it there in proportion to the time each copy counts, copies
/// running at the same time counted once as in `play_totals`. So the parts
/// of all launchers add up to the time played, and two games side by side
/// count that time once for their launchers too.
fn launchers_of(
    conn: &rusqlite::Connection,
    range: &RangePlay,
    links: &HashMap<String, String>,
    cells: &BTreeMap<(String, i64), [i64; 3]>,
) -> Result<Vec<LauncherPlay>> {
    let launcher_of = games::launchers_in(conn)?;
    let shown = by_shown_game(&range.slices, links);
    // What each launcher's copies of a shown game count in a quarter hour.
    let mut copies: BTreeMap<(&str, i64), BTreeMap<Option<String>, i64>> = BTreeMap::new();
    for ((game, _, recorded, _), slice) in shown.iter().zip(counted_once(&shown, &range.copies)) {
        let launcher = launcher_of.get(*recorded).cloned().flatten();
        *copies
            .entry((*game, slice.start_ms))
            .or_default()
            .entry(launcher)
            .or_default() += slice.runtime_ms;
    }
    let mut parts: BTreeMap<Option<String>, BTreeMap<&str, i64>> = BTreeMap::new();
    for ((game, start_ms), part) in cells {
        let Some(launchers) = copies.get(&(game.as_str(), *start_ms)) else {
            continue;
        };
        let weights: Vec<i64> = launchers.values().copied().collect();
        for (launcher, ms) in launchers.keys().zip(apportion(&weights, part[RUNTIME])) {
            *parts
                .entry(launcher.clone())
                .or_default()
                .entry(game.as_str())
                .or_default() += ms;
        }
    }
    let mut play: Vec<LauncherPlay> = parts
        .into_iter()
        .map(|(launcher, by_game)| {
            let mut games: Vec<LauncherGame> = by_game
                .into_iter()
                .filter(|(_, runtime_ms)| *runtime_ms > 0)
                .map(|(game_id, runtime_ms)| LauncherGame {
                    game_id: game_id.to_owned(),
                    runtime_ms,
                })
                .collect();
            games.sort_by_key(|game| std::cmp::Reverse(game.runtime_ms));
            LauncherPlay {
                launcher,
                runtime_ms: games.iter().map(|game| game.runtime_ms).sum(),
                games,
            }
        })
        .filter(|play| play.runtime_ms > 0)
        .collect();
    play.sort_by_key(|play| std::cmp::Reverse(play.runtime_ms));
    Ok(play)
}

/// Each launcher's part of the time played from the local day `from` up to
/// but not including `to`, see `launchers_of`. Running sessions count up to
/// the tracker's latest tick, at `now_ms`.
pub(crate) fn launcher_play<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    tz: &Tz,
    links: &HashMap<String, String>,
    (from, to): (NaiveDate, NaiveDate),
    now_ms: i64,
) -> Result<Vec<LauncherPlay>> {
    let from_ms = day_start_ms(tz, from);
    let range = range_play(
        conn,
        live,
        links,
        from_ms,
        day_start_ms(tz, to),
        None,
        now_ms,
        Some(from_ms),
    )?;
    let once = once_at_a_time(&range, links);
    let played = played_by_slice(&once, &range.spans);
    launchers_of(conn, &range, links, &split_by_cell(&once, &played))
}

/// The runtime of `span` that falls between `from` and `to`, spread evenly.
/// One without length counts where it ended.
fn runtime_within(span: &Span, from: i64, to: i64) -> i128 {
    let length = span.length_ms();
    if length <= 0 {
        return if span.end_ms >= from && span.end_ms < to {
            i128::from(span.runtime_ms)
        } else {
            0
        };
    }
    let overlap = span.end_ms.min(to) - span.start_ms.max(from);
    if overlap <= 0 {
        return 0;
    }
    i128::from(span.runtime_ms) * i128::from(overlap) / i128::from(length)
}

/// The runtime `game_id` counts before `moment_ms`, the game shown with the
/// games linked to it, as the totals count it. The quarter hour the moment
/// falls in counts the share of its time placed before the moment. Running
/// sessions count up to the tracker's latest tick, at `now_ms`.
pub(crate) fn counted_until(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    links: &HashMap<String, String>,
    game_id: &str,
    moment_ms: i64,
    now_ms: i64,
) -> Result<i64> {
    let quarter = slice_of(moment_ms);
    let end = quarter + PLAY_SLICE_MS;
    // Only the stretches in the quarter hour of the moment are read.
    let range = range_play(
        conn,
        live,
        links,
        i64::MIN,
        end,
        Some(game_id),
        now_ms,
        Some(quarter),
    )?;
    let (mut whole, mut cut) = (0, 0);
    for ((_, start_ms), [runtime_ms, _, _]) in once_at_a_time(&range, links) {
        if start_ms < quarter {
            whole += runtime_ms;
        } else {
            cut += runtime_ms;
        }
    }
    let (before, within) = range
        .spans
        .iter()
        .fold((0, 0), |(before, within), (_, span)| {
            (
                before + runtime_within(span, quarter, moment_ms),
                within + runtime_within(span, quarter, end),
            )
        });
    let part = if within > 0 {
        i64::try_from(i128::from(cut) * before.min(within) / within).unwrap_or(0)
    } else {
        0
    };
    Ok(whole + part)
}

/// Each game's time per local day, and the clock time with a game running on
/// each, games side by side counted once.
#[derive(Debug, Clone)]
pub struct DayTotals {
    /// By day, oldest first, as `play_totals` gives them.
    pub games: Vec<PlayTotal>,
    /// Clock time with a game running, by day, days without play left out.
    pub played: BTreeMap<String, i64>,
    /// Each game's part of the time played over all the days, as
    /// `split_by_game` gives it, by game.
    pub split: BTreeMap<String, [i64; 3]>,
}

impl DayTotals {
    /// Days with time played, oldest first.
    pub fn days_played(&self) -> BTreeSet<&str> {
        self.games
            .iter()
            .filter(|total| total.runtime_ms > 0)
            .map(|total| total.bucket.as_str())
            .collect()
    }

    /// Clock time with a game running over all the days.
    pub fn played_ms(&self) -> i64 {
        self.played.values().sum()
    }
}

/// `DayTotals` from the local day `from` up to but not including `to`.
/// Running sessions count up to the tracker's latest tick, at `now_ms`.
#[cfg(test)]
pub fn day_totals<Tz: TimeZone>(
    db: &Database,
    live: &LiveSessions,
    tz: &Tz,
    from: NaiveDate,
    to: NaiveDate,
    now_ms: i64,
) -> Result<DayTotals> {
    db.with_transaction(|conn| day_totals_in(conn, live, tz, from, to, now_ms))
}

/// `day_totals` on `conn`, as in the transaction of the page that asks.
pub(crate) fn day_totals_in<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    tz: &Tz,
    from: NaiveDate,
    to: NaiveDate,
    now_ms: i64,
) -> Result<DayTotals> {
    let links = games::links_in(conn)?;
    let from_ms = day_start_ms(tz, from);
    let range = range_play(
        conn,
        live,
        &links,
        from_ms,
        day_start_ms(tz, to),
        None,
        now_ms,
        Some(from_ms),
    )?;
    let once = once_at_a_time(&range, &links);
    Ok(days_of(tz, &once, &played_by_slice(&once, &range.spans)))
}

/// `DayTotals` of `once`, each shown game's time per quarter hour, and of
/// `played`, the time played in each, as `played_by_slice` gives it.
fn days_of<Tz: TimeZone>(
    tz: &Tz,
    once: &BTreeMap<(String, i64), [i64; 3]>,
    played: &BTreeMap<i64, [i64; 3]>,
) -> DayTotals {
    days_split(tz, once, played, &split_by_cell(once, played))
}

/// `days_of` with `cells`, the split of each quarter hour, worked out
/// already.
fn days_split<Tz: TimeZone>(
    tz: &Tz,
    once: &BTreeMap<(String, i64), [i64; 3]>,
    played: &BTreeMap<i64, [i64; 3]>,
    cells: &BTreeMap<(String, i64), [i64; 3]>,
) -> DayTotals {
    DayTotals {
        games: bucketed(tz, once, Bucket::Day),
        played: periods_of(tz, played, Bucket::Day)
            .into_iter()
            .map(|day| (day.bucket, day.played_ms))
            .collect(),
        split: game_parts(cells),
    }
}

/// Each shown game's part of the time played, games side by side counted
/// once. In each quarter hour the active time counted once goes to the
/// games in proportion to their own active time there, the idle time to
/// those that sat idle the same way, and a game's part of the time played
/// is its active and idle part, so a game that sat idle while another was
/// played gets only its share of the quarter hour's idle time. Parts are
/// whole milliseconds that add up to
/// the quarter hour's time exactly, so the parts of all games add up to the
/// time played, its active and its idle time. `once` holds each shown
/// game's time per quarter hour and `played` the time played in each, as
/// `played_by_slice` gives it. Every game with time has a part, which may
/// round to nothing in quarter hours it shared.
#[cfg(test)]
fn split_by_game(
    once: &BTreeMap<(String, i64), [i64; 3]>,
    played: &BTreeMap<i64, [i64; 3]>,
) -> BTreeMap<String, [i64; 3]> {
    game_parts(&split_by_cell(once, played))
}

/// Each game's part of all the quarter hours of `cells`.
fn game_parts(cells: &BTreeMap<(String, i64), [i64; 3]>) -> BTreeMap<String, [i64; 3]> {
    let mut split: BTreeMap<String, [i64; 3]> = BTreeMap::new();
    for ((game, _), part) in cells {
        let total = split.entry(game.clone()).or_default();
        for measure in [RUNTIME, ACTIVE, IDLE] {
            total[measure] += part[measure];
        }
    }
    split
}

/// Each shown game's part of each quarter hour it ran in, the split of
/// `split_by_game` before it adds the quarter hours up.
fn split_by_cell(
    once: &BTreeMap<(String, i64), [i64; 3]>,
    played: &BTreeMap<i64, [i64; 3]>,
) -> BTreeMap<(String, i64), [i64; 3]> {
    // Each quarter hour's games, by id, as `played_by_slice` counts them.
    let mut cells: BTreeMap<i64, Vec<(&str, [i64; 3])>> = BTreeMap::new();
    for ((game, start_ms), amounts) in once {
        if amounts[RUNTIME] > 0 {
            cells
                .entry(*start_ms)
                .or_default()
                .push((game.as_str(), *amounts));
        }
    }
    let mut split: BTreeMap<(String, i64), [i64; 3]> = BTreeMap::new();
    for (start_ms, games) in cells {
        let [runtime, active, idle] = played.get(&start_ms).copied().unwrap_or_default();
        let own = |measure: usize| -> Vec<i64> {
            games.iter().map(|(_, amounts)| amounts[measure]).collect()
        };
        let actives = apportion(&own(ACTIVE), active);
        let idles = apportion(&own(IDLE), idle);
        // Time a record holds as neither active nor idle, or as both, by
        // each game's own time, so the parts still add up to the time played.
        let left = runtime - active - idle;
        let rest = apportion(&own(RUNTIME), left.abs());
        for (index, (game, _)) in games.iter().enumerate() {
            split.insert(
                ((*game).to_owned(), start_ms),
                [
                    actives[index] + idles[index] + left.signum() * rest[index],
                    actives[index],
                    idles[index],
                ],
            );
        }
    }
    split
}

/// What the stats page shows for the local days `from` up to but not
/// including `to`, from one read: each game's time per day and per
/// `period`, the time played per day, per `period` and per hour of the
/// week, and the launchers.
pub(crate) struct StatsTotals {
    pub days: DayTotals,
    pub launchers: Vec<LauncherPlay>,
    /// Each game's time per month or year.
    pub period_games: Vec<PlayTotal>,
    /// The time played on each day with play.
    pub played_days: Vec<PeriodPlay>,
    /// The same per month or year.
    pub periods: Vec<PeriodPlay>,
    /// The same per hour of the week, the same hour of every week added up.
    pub week: Vec<PeriodPlay>,
}

/// `StatsTotals` from the local day `from` up to but not including `to`,
/// with `period` the months or the years. Running sessions count up to the
/// tracker's latest tick, at `now_ms`.
pub(crate) fn stats_totals<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    tz: &Tz,
    links: &HashMap<String, String>,
    (from, to): (NaiveDate, NaiveDate),
    period: Bucket,
    now_ms: i64,
) -> Result<StatsTotals> {
    let from_ms = day_start_ms(tz, from);
    let range = range_play(
        conn,
        live,
        links,
        from_ms,
        day_start_ms(tz, to),
        None,
        now_ms,
        Some(from_ms),
    )?;
    let once = once_at_a_time(&range, links);
    let played = played_by_slice(&once, &range.spans);
    let cells = split_by_cell(&once, &played);
    Ok(StatsTotals {
        days: days_split(tz, &once, &played, &cells),
        launchers: launchers_of(conn, &range, links, &cells)?,
        period_games: bucketed(tz, &once, period),
        played_days: periods_of(tz, &played, Bucket::Day),
        periods: periods_of(tz, &played, period),
        week: periods_of(tz, &played, Bucket::HourOfWeek),
    })
}

#[cfg(test)]
mod tests {
    use chrono::{FixedOffset, TimeDelta};
    use chrono_tz::{
        America::{New_York, Santiago},
        Asia::Kathmandu,
        Europe::Berlin,
    };

    use super::*;
    use crate::db::models::CreateGame;
    use crate::db::repo::{devices, games, sessions};
    use crate::integrity;
    use crate::playtime::slices::rebuild_session_and_around;
    use crate::playtime::testing;
    use crate::tracking::live::LiveCounters;

    use crate::test_support::MINUTE;

    fn date(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    fn utc(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn linked_session_shows_as_target() {
        // A session of a linked install shows as the game it counts as.
        let db = testing::database();
        let (steam, gog) = (
            testing::game(&db, "Steam copy"),
            testing::game(&db, "GOG copy"),
        );
        testing::played(&db, &gog, "2026-09-28T16:00:00Z", 60);
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        let mut all = sessions::list_all_sessions(&db).unwrap();
        as_shown(
            &db,
            &LiveSessions::default(),
            &mut all,
            utc("2026-09-30T12:00:00Z").timestamp_millis(),
        )
        .unwrap();
        assert_eq!(all[0].game_id, steam);
        assert_eq!(all[0].recorded_game_id.as_deref(), Some(gog.as_str()));
        assert_eq!(all[0].counted_runtime_ms, 60 * MINUTE);
    }

    struct Library {
        db: Database,
        game_id: String,
    }

    fn library() -> Library {
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Totals Game".into(),
                executable_path: Some("game.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        Library {
            db,
            game_id: game.id,
        }
    }

    /// A tracked session from `start` that ran all active for `minutes`,
    /// closed and sliced.
    fn played(library: &Library, start: &str, minutes: i64) {
        played_game(&library.db, &library.game_id, start, minutes);
    }

    /// A tracked session of `game_id`, closed and sliced along with the
    /// sessions that step aside around it. Returns its id.
    fn played_game(db: &Database, game_id: &str, start: &str, minutes: i64) -> String {
        let session = sessions::create_session_at(db, game_id, "device", utc(start)).unwrap();
        let runtime = minutes * MINUTE;
        db.with_conn(|conn| {
            let end = utc(start) + TimeDelta::milliseconds(runtime);
            integrity::append_session_event(
                conn,
                &session.id,
                "ended",
                &integrity::format_timestamp(end),
                Some(runtime),
                &serde_json::json!({
                    "runtime_ms": runtime,
                    "active_ms": runtime,
                    "idle_ms": 0,
                    "integrity_status": "local",
                    "closed_cleanly": true,
                })
                .to_string(),
            )?;
            conn.execute(
                "UPDATE sessions SET ended_at_wall = ?1, runtime_ms = ?2,
                         elapsed_monotonic_ms = ?2, active_ms = ?2, closed_cleanly = 1
                     WHERE id = ?3",
                params![integrity::format_timestamp(end), runtime, session.id],
            )?;
            rebuild_session_and_around(conn, &session.id)
        })
        .unwrap();
        session.id
    }

    fn by_bucket(totals: &[PlayTotal]) -> Vec<(String, i64)> {
        totals
            .iter()
            .map(|total| (total.bucket.clone(), total.runtime_ms / MINUTE))
            .collect()
    }

    #[test]
    fn split_adds_up_exactly() {
        // Two games in one quarter hour, counted once in twelve minutes of
        // which five were active, and a third alone in the next.
        let once = BTreeMap::from([
            (("a".to_owned(), 0), [10 * MINUTE, 5 * MINUTE, 5 * MINUTE]),
            (("b".to_owned(), 0), [6 * MINUTE, 0, 6 * MINUTE]),
            (("c".to_owned(), PLAY_SLICE_MS), [MINUTE, MINUTE, 0]),
            // A record that holds more active and idle time than it ran.
            (
                ("d".to_owned(), 2 * PLAY_SLICE_MS),
                [MINUTE, MINUTE, MINUTE],
            ),
        ]);
        let played = BTreeMap::from([
            (0, [12 * MINUTE, 5 * MINUTE, 7 * MINUTE]),
            (PLAY_SLICE_MS, [MINUTE, MINUTE, 0]),
            (2 * PLAY_SLICE_MS, [MINUTE, MINUTE, MINUTE]),
        ]);
        let split = split_by_game(&once, &played);
        // The active time to a alone, the idle time in the ratio 5 to 6,
        // the millisecond left over to the larger remainder.
        assert_eq!(split["a"], [490_909, 5 * MINUTE, 190_909]);
        assert_eq!(split["b"], [229_091, 0, 229_091]);
        assert_eq!(split["c"], [MINUTE, MINUTE, 0]);
        assert_eq!(split["d"], [MINUTE, MINUTE, MINUTE]);
        for measure in [RUNTIME, ACTIVE, IDLE] {
            let parts: i64 = split.values().map(|amounts| amounts[measure]).sum();
            let counted: i64 = played.values().map(|amounts| amounts[measure]).sum();
            assert_eq!(parts, counted);
        }
    }

    #[test]
    fn splits_session_at_local_midnight() {
        let library = library();
        // 23:00 to 02:00 in Berlin, summer time (UTC+2).
        played(&library, "2026-07-10T21:00:00Z", 180);
        let live = LiveSessions::default();

        let days = play_totals(
            &library.db,
            &live,
            &Berlin,
            date("2026-07-01"),
            date("2026-08-01"),
            Bucket::Day,
            None,
            0,
        )
        .unwrap();
        assert_eq!(
            by_bucket(&days),
            vec![("2026-07-10".into(), 60), ("2026-07-11".into(), 120)]
        );
    }

    #[test]
    fn days_follow_daylight_saving() {
        let library = library();
        // New York's clocks go back at 02:00 on 2026-11-01, a 25 hour day.
        // Played 00:30 to 03:30 local, four hours on the clock.
        played(&library, "2026-11-01T04:30:00Z", 240);
        let live = LiveSessions::default();

        let days = play_totals(
            &library.db,
            &live,
            &New_York,
            date("2026-10-31"),
            date("2026-11-03"),
            Bucket::Day,
            None,
            0,
        )
        .unwrap();
        assert_eq!(by_bucket(&days), vec![("2026-11-01".into(), 240)]);
    }

    #[test]
    fn quarter_hour_offset_splits_midnight() {
        let library = library();
        // Kathmandu is UTC+5:45. 23:45 to 00:45 local.
        played(&library, "2026-03-04T18:00:00Z", 60);
        let live = LiveSessions::default();

        let days = play_totals(
            &library.db,
            &live,
            &Kathmandu,
            date("2026-03-01"),
            date("2026-03-10"),
            Bucket::Day,
            None,
            0,
        )
        .unwrap();
        assert_eq!(
            by_bucket(&days),
            vec![("2026-03-04".into(), 15), ("2026-03-05".into(), 45)]
        );
    }

    #[test]
    fn skipped_midnight_starts_first_hour() {
        // Santiago's clocks jump from midnight to 01:00 on this day.
        let start = day_start_ms(&Santiago, date("2026-09-06"));
        assert_eq!(start, utc("2026-09-06T04:00:00Z").timestamp_millis());
        assert_eq!(
            day_start_ms(&Santiago, date("2026-09-05")),
            utc("2026-09-05T04:00:00Z").timestamp_millis()
        );
        let next = day_start_ms(&Santiago, date("2026-09-07"));
        assert_eq!(next - start, 23 * 60 * MINUTE);
    }

    #[test]
    fn groups_months_years_week_hours() {
        let library = library();
        let utc_zone = FixedOffset::east_opt(0).unwrap();
        // A Friday evening and the Monday after.
        played(&library, "2026-10-02T20:00:00Z", 60);
        played(&library, "2026-10-05T20:00:00Z", 30);
        let live = LiveSessions::default();
        let totals = |bucket| {
            by_bucket(
                &play_totals(
                    &library.db,
                    &live,
                    &utc_zone,
                    date("2026-01-01"),
                    date("2027-01-01"),
                    bucket,
                    None,
                    0,
                )
                .unwrap(),
            )
        };

        assert_eq!(totals(Bucket::Month), vec![("2026-10".into(), 90)]);
        assert_eq!(totals(Bucket::Year), vec![("2026".into(), 90)]);
        assert_eq!(
            totals(Bucket::HourOfWeek),
            vec![("0-20".into(), 30), ("4-20".into(), 60)]
        );
    }

    #[test]
    fn running_counts_to_latest_tick() {
        let library = library();
        let start = "2026-10-02T20:00:00Z";
        // The tracker here runs it.
        let here = crate::integrity::ledger::this_device().unwrap();
        crate::db::repo::devices::ensure_device(&library.db, &here, "test", "0.1.0").unwrap();
        let session =
            sessions::create_session_at(&library.db, &library.game_id, &here, utc(start)).unwrap();
        let live = LiveSessions::default();
        live.update(
            &session.id,
            LiveCounters {
                runtime_ms: 40 * MINUTE,
                active_ms: 40 * MINUTE,
                idle_ms: 0,
            },
            utc(start) + TimeDelta::minutes(40),
        );
        let now = (utc(start) + TimeDelta::minutes(40)).timestamp_millis();

        let days = play_totals(
            &library.db,
            &live,
            &FixedOffset::east_opt(0).unwrap(),
            date("2026-10-02"),
            date("2026-10-03"),
            Bucket::Day,
            Some(&library.game_id),
            now,
        )
        .unwrap();
        assert_eq!(by_bucket(&days), vec![("2026-10-02".into(), 40)]);

        // Asked after the PC slept into the next day, before the tracker's
        // first tick, the time stays where its tick counted it.
        let woke = (utc(start) + TimeDelta::hours(14)).timestamp_millis();
        let hours = play_totals(
            &library.db,
            &live,
            &FixedOffset::east_opt(0).unwrap(),
            date("2026-10-02"),
            date("2026-10-04"),
            Bucket::HourOfWeek,
            Some(&library.game_id),
            woke,
        )
        .unwrap();
        assert_eq!(by_bucket(&hours), vec![("4-20".into(), 40)]);

        // A rebuild stores nothing of it, and a row stored of it anyway,
        // as by an older build, never counts beside its tick.
        crate::playtime::slices::rebuild_all(&library.db).unwrap();
        library
            .db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO play_slices (session_id, slice_start, runtime_ms, active_ms, idle_ms)
                         VALUES (?1, ?2, ?3, ?3, 0)",
                    params![session.id, utc(start).timestamp_millis(), 15 * MINUTE],
                )?;
                Ok(())
            })
            .unwrap();
        let days = play_totals(
            &library.db,
            &live,
            &FixedOffset::east_opt(0).unwrap(),
            date("2026-10-02"),
            date("2026-10-03"),
            Bucket::Day,
            Some(&library.game_id),
            now,
        )
        .unwrap();
        assert_eq!(by_bucket(&days), vec![("2026-10-02".into(), 40)]);
    }

    fn game(db: &Database, title: &str) -> String {
        games::create_game(
            db,
            &CreateGame {
                title: title.into(),
                executable_path: Some(format!("{title}.exe")),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap()
        .id
    }

    fn day_minutes(db: &Database, game_id: &str) -> i64 {
        let totals = play_totals(
            db,
            &LiveSessions::default(),
            &FixedOffset::east_opt(0).unwrap(),
            date("2026-10-02"),
            date("2026-10-03"),
            Bucket::Day,
            Some(game_id),
            0,
        )
        .unwrap();
        totals.iter().map(|total| total.runtime_ms).sum::<i64>() / MINUTE
    }

    #[test]
    fn game_stepping_aside_counts_alone() {
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        // The client from 18:00 to 21:00, a match inside it from 19:00 to 20:00.
        let client_session = played_game(&db, &client, "2026-10-02T18:00:00Z", 180);
        played_game(&db, &match_game, "2026-10-02T19:00:00Z", 60);

        assert_eq!(day_minutes(&db, &client), 120);
        assert_eq!(day_minutes(&db, &match_game), 60);
        let mut listed = sessions::list_all_sessions(&db).unwrap();
        fill_set_aside(&db, &LiveSessions::default(), &mut listed, 0).unwrap();
        let client_row = listed
            .iter()
            .find(|session| session.id == client_session)
            .unwrap();
        assert_eq!(client_row.set_aside_ms, 60 * MINUTE);
        assert_eq!(client_row.set_aside_active_ms, 60 * MINUTE);
        // The record itself keeps all three hours.
        assert_eq!(client_row.runtime_ms, 180 * MINUTE);

        // Switched off, it counts in full again.
        games::set_steps_aside(&db, &client, false).unwrap();
        crate::playtime::slices::rebuild_all(&db).unwrap();
        assert_eq!(day_minutes(&db, &client), 180);
    }

    #[test]
    fn deleting_game_returns_set_aside() {
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        played_game(&db, &client, "2026-10-02T18:00:00Z", 180);
        played_game(&db, &match_game, "2026-10-02T19:00:00Z", 60);
        assert_eq!(day_minutes(&db, &client), 120);

        let spans = crate::playtime::slices::spans_beside(&db, &match_game).unwrap();
        games::delete_game(&db, &match_game).unwrap();
        crate::playtime::slices::rebuild_aside_around_spans(&db, &spans).unwrap();
        assert_eq!(day_minutes(&db, &client), 180);
        // A game that steps aside sets no time aside for others, but its
        // record places time added by hand around it.
        assert_eq!(
            crate::playtime::slices::spans_beside(&db, &client)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn linked_install_counts_once() {
        // It counts for the game shown, also while both copies run.
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        played_game(&db, &gog, "2026-10-02T15:00:00Z", 60);
        assert_eq!(day_minutes(&db, &steam), 0);

        games::link_game(&db, &gog, Some(&steam)).unwrap();
        assert_eq!(day_minutes(&db, &steam), 60);
        // Both copies left running at once count as one game playing.
        played_game(&db, &steam, "2026-10-02T18:00:00Z", 60);
        played_game(&db, &gog, "2026-10-02T18:30:00Z", 60);
        assert_eq!(day_minutes(&db, &steam), 60 + 90);
        let all = play_totals(
            &db,
            &LiveSessions::default(),
            &FixedOffset::east_opt(0).unwrap(),
            date("2026-10-02"),
            date("2026-10-03"),
            Bucket::Day,
            None,
            0,
        )
        .unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].game_id, steam);
        assert_eq!(all[0].active_ms, all[0].runtime_ms);

        // Apart again, each has its own.
        games::link_game(&db, &gog, None).unwrap();
        assert_eq!(day_minutes(&db, &steam), 60);
        assert_eq!(day_minutes(&db, &gog), 120);
    }

    /// Each listed session's runtime, active and idle time without what it
    /// shares with another copy of its game.
    fn counted_once_by_session(db: &Database, live: &LiveSessions, now_ms: i64) -> Vec<[i64; 3]> {
        let mut listed = sessions::list_all_sessions(db).unwrap();
        for session in &mut listed {
            live.apply(session);
        }
        fill_copy_overlap(db, live, &mut listed, now_ms).unwrap();
        listed
            .iter()
            .map(|session| {
                [
                    session.runtime_ms - session.copy_overlap_ms,
                    session.active_ms - session.copy_overlap_active_ms,
                    session.idle_ms - session.copy_overlap_idle_ms,
                ]
            })
            .collect()
    }

    #[test]
    fn set_back_play_shares_quarter() {
        // Sessions of one quarter hour by id: the game that recorded them
        // and their stretches of play, each as minutes from its start and
        // the time it holds.
        type Played<'a> = (&'a str, &'a str, &'a [(i64, i64, i64)]);
        let counted = |played: &[Played]| -> Vec<i64> {
            let mut spans: HashMap<String, Vec<Span>> = HashMap::new();
            let mut slices = Vec::new();
            for &(session, recorded, stretches) in played {
                let mut held = 0;
                for &(from, to, minutes) in stretches {
                    held += minutes * MINUTE;
                    spans.entry(session.to_owned()).or_default().push(Span {
                        start_ms: from * MINUTE,
                        end_ms: to * MINUTE,
                        runtime_ms: minutes * MINUTE,
                        active_ms: minutes * MINUTE,
                        idle_ms: 0,
                        place: None,
                    });
                }
                let slice = Slice {
                    start_ms: 0,
                    runtime_ms: held,
                    active_ms: held,
                    idle_ms: 0,
                };
                slices.push(("game", session, recorded, slice));
            }
            counted_once(&slices, &spans)
                .iter()
                .map(|slice| slice.runtime_ms)
                .collect()
        };
        let minutes = |played: &[Played]| counted(played).iter().sum::<i64>() / MINUTE;
        // A phone whose clock was set back played 15 minutes and then 5 at
        // times it had shown, which the quarter hour holds whole.
        let phone: [Played; 2] = [("s1", "a", &[(0, 15, 15)]), ("s2", "a", &[(5, 10, 5)])];
        assert_eq!(minutes(&phone), 20);
        // A copy of it from another install, or a linked copy beside it,
        // shares that time.
        let copies = [
            phone[0],
            phone[1],
            ("s3", "b", &[(0, 15, 15)]),
            ("s4", "b", &[(5, 10, 5)]),
        ];
        assert_eq!(minutes(&copies), 20);
        let beside = [phone[0], phone[1], ("pc", "pc", &[(0, 10, 10)])];
        assert_eq!(minutes(&beside), 20);
        // The 10 minutes it holds less come off each session by its share,
        // the PC's copy too.
        assert_eq!(
            counted(&beside),
            [10 * MINUTE, 10 * MINUTE / 3, 20 * MINUTE / 3]
        );
        // So does one session that showed the quarter hour twice.
        let twice: [Played; 2] = [
            ("s1", "a", &[(0, 15, 15), (5, 15, 10)]),
            ("pc", "pc", &[(0, 10, 10)]),
        ];
        assert_eq!(minutes(&twice), 25);
        // Time without a stretch of clock counts in full, beside play that
        // showed the quarter hour twice too.
        assert_eq!(
            minutes(&[("s1", "x", &[(5, 5, 20)]), ("s2", "y", &[(0, 10, 10)])]),
            30
        );
        assert_eq!(minutes(&[twice[0], ("s2", "x", &[(5, 5, 10)])]), 35);
    }

    #[test]
    fn set_back_copies_count_apart() {
        use crate::playtime::testing::Mark::{Check, Step};
        // Linked installs of one game: the Steam copy from 17:00, two hours
        // after the PC started, set back an hour at 18:00 and on up to 17:02,
        // then the GOG copy from 17:10 to 17:40 by the clock. They never ran
        // together.
        for (placed, played) in [(true, 92), (false, 62)] {
            let db = testing::database();
            let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
            games::link_game(&db, &gog, Some(&steam)).unwrap();
            let record = |game_id: &str, start: &str, since: i64, marks: &[testing::Mark]| {
                if placed {
                    testing::placed(&db, game_id, "device", (start, since * MINUTE), marks);
                } else {
                    testing::recorded(&db, game_id, "device", start, marks);
                }
            };
            record(
                &steam,
                "2026-10-02T17:00:00Z",
                120,
                &[Check(60, 60, 60), Step(60, -60), Check(62, 62, 62)],
            );
            record(&gog, "2026-10-02T17:10:00Z", 190, &[Check(30, 30, 30)]);
            // By the clock alone, as older versions name no place, the GOG
            // copy lies on the Steam copy's first hour and counts once.
            assert_eq!(played_that_day(&db).0, played, "placed {placed}");
        }
    }

    #[test]
    fn long_drift_counts_once() {
        use crate::playtime::testing::Mark::Check;
        let db = testing::database();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        // Linked installs of one game: the Steam copy runs ten days on a PC
        // that never sleeps, an hour after it started, and its clock runs
        // 100 millionths ahead of the PC's timeline, 86 seconds in all, too
        // little to note. Its checkpoints place it where it ran, so the GOG
        // copy from 17:50 to 18:01 on the tenth day meets it there.
        let ten_days = 10 * 24 * 60;
        let ppm = 100;
        testing::placed_as(
            &db,
            &steam,
            "device",
            "2026-09-22T18:00:00Z",
            &[
                Check(ten_days - 10, ten_days - 10, ten_days - 10),
                Check(ten_days + 15, ten_days + 15, ten_days + 15),
            ],
            testing::Began {
                ppm,
                ..testing::Began::at(60 * MINUTE)
            },
        );
        let ran = (ten_days - 10) * MINUTE;
        let since = 60 * MINUTE + ran - ran * ppm / crate::constants::PER_MILLION;
        testing::placed(
            &db,
            &gog,
            "device",
            ("2026-10-02T17:50:00Z", since),
            &[Check(11, 11, 11)],
        );
        // No time counts twice: the Steam copy's day up to 18:15.
        assert_eq!(played_that_day(&db).0, 18 * 60 + 15);
    }

    #[test]
    fn step_between_sessions_keeps_both() {
        use crate::playtime::testing::Mark::Check;
        let db = testing::database();
        let (one, other) = (game(&db, "One"), game(&db, "Other"));
        // One from 17:00 to 17:30, then the clock set back an hour while no
        // game ran, and the other from 16:40 to 17:10 by the clock.
        testing::placed(
            &db,
            &one,
            "device",
            ("2026-10-02T17:00:00Z", 60 * MINUTE),
            &[Check(30, 30, 30)],
        );
        testing::placed(
            &db,
            &other,
            "device",
            ("2026-10-02T16:40:00Z", 100 * MINUTE),
            &[Check(30, 30, 30)],
        );
        assert_eq!(played_that_day(&db).0, 60);
    }

    #[test]
    #[allow(
        clippy::cast_precision_loss,
        reason = "minutes of play fit f64 exactly"
    )]
    fn missed_restart_keeps_own_pass() {
        // One name of a start holds two starts. A game from 0:04 to 0:08 by
        // the clock in the later, and two side by side from 0:00 in the
        // earlier, whose clock lay two minutes apart, one to 0:04 and one to
        // 0:01, which meet in one pass of their own.
        let piece = |from: i64, to: i64, timeline_from: i64| -> PlacedPiece {
            let ms = ((to - from) * MINUTE) as f64;
            (
                (from * MINUTE, to * MINUTE, [ms, ms, 0.0]),
                Some((
                    7,
                    1,
                    timeline_from * MINUTE,
                    (timeline_from + to - from) * MINUTE,
                )),
            )
        };
        let layered = layered(vec![
            vec![piece(4, 8, 10)],
            vec![piece(0, 4, 8)],
            vec![piece(0, 1, 8)],
        ]);
        assert_eq!(layered.covered_ms(), 8 * MINUTE);
        assert_eq!(layered.overlap(RUNTIME), MINUTE);
    }

    #[test]
    fn by_hand_takes_later_pass() {
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        use crate::playtime::testing::Mark::{Check, Step};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = testing::database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        // Added by hand from 17:10 to 17:40, which takes its place in the
        // later pass of a launcher from 17:00, set back an hour at 18:00 and
        // on up to 17:50, which steps aside for it there.
        corrections::add_manual_session(
            &db,
            &match_game,
            "device",
            "2026-10-02T17:10:00.000Z",
            30 * MINUTE,
            "Played",
            None,
        )
        .unwrap();
        testing::placed(
            &db,
            &client,
            "device",
            ("2026-10-02T17:00:00Z", 60 * MINUTE),
            &[Check(60, 60, 60), Step(60, -60), Check(110, 110, 110)],
        );
        let totals = day_totals(
            &db,
            &LiveSessions::default(),
            &FixedOffset::east_opt(0).unwrap(),
            date("2026-10-02"),
            date("2026-10-03"),
            0,
        )
        .unwrap();
        let part = |game: &str| totals.split[game][RUNTIME] / MINUTE;
        assert_eq!(
            (
                totals.played_ms() / MINUTE,
                part(&client),
                part(&match_game)
            ),
            (110, 80, 30)
        );
        ledger::act_as(None);
    }

    #[test]
    fn by_hand_follows_trim() {
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        use crate::playtime::testing::Mark::{Check, Step};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = testing::database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        corrections::add_manual_session(
            &db,
            &match_game,
            "device",
            "2026-10-02T17:10:00.000Z",
            30 * MINUTE,
            "Played",
            None,
        )
        .unwrap();
        let launcher = testing::placed(
            &db,
            &client,
            "device",
            ("2026-10-02T17:00:00Z", 60 * MINUTE),
            &[Check(60, 60, 60), Step(60, -60), Check(110, 110, 110)],
        );
        // Cut at 17:05 in its later pass, which leaves the time added by
        // hand to the first, where the launcher steps aside for it.
        corrections::trim_session(&db, &launcher, "2026-10-02T17:05:00.000Z", "Fell asleep")
            .unwrap();
        let totals = day_totals(
            &db,
            &LiveSessions::default(),
            &FixedOffset::east_opt(0).unwrap(),
            date("2026-10-02"),
            date("2026-10-03"),
            0,
        )
        .unwrap();
        let part = |game: &str| totals.split[game][RUNTIME] / MINUTE;
        assert_eq!(
            (
                totals.played_ms() / MINUTE,
                part(&client),
                part(&match_game)
            ),
            (65, 35, 30)
        );
        ledger::act_as(None);
    }

    #[test]
    fn by_hand_takes_one_start() {
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        use crate::playtime::testing::Began;
        use crate::playtime::testing::Mark::Check;

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = testing::database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        corrections::add_manual_session(
            &db,
            &match_game,
            "device",
            "2026-10-02T17:10:00.000Z",
            30 * MINUTE,
            "Played",
            None,
        )
        .unwrap();
        // A launcher from 17:00 to 18:00, and again after a restart with the
        // clock an hour behind, both around the time added by hand, which
        // takes one of the two starts, so only one launcher steps aside.
        let start = "2026-10-02T17:00:00Z";
        let first = testing::placed(
            &db,
            &client,
            "device",
            (start, 60 * MINUTE),
            &[Check(60, 60, 60)],
        );
        let restarted = Began {
            boot: "1122334455667788",
            ..Began::at(5 * MINUTE)
        };
        let second = testing::placed_as(
            &db,
            &client,
            "device",
            start,
            &[Check(60, 60, 60)],
            restarted,
        );
        let check = || {
            let mut listed = sessions::list_all_sessions(&db).unwrap();
            show_counted(&db, &LiveSessions::default(), &mut listed, 0).unwrap();
            let mut launchers: Vec<i64> = listed
                .iter()
                .filter(|row| row.id == first || row.id == second)
                .map(|row| row.counted_runtime_ms / MINUTE)
                .collect();
            launchers.sort_unstable();
            assert_eq!(launchers, [30, 60]);
            let totals = day_totals(
                &db,
                &LiveSessions::default(),
                &FixedOffset::east_opt(0).unwrap(),
                date("2026-10-02"),
                date("2026-10-03"),
                0,
            )
            .unwrap();
            let part = |game: &str| totals.split[game][RUNTIME] / MINUTE;
            assert_eq!(
                (
                    totals.played_ms() / MINUTE,
                    part(&client),
                    part(&match_game)
                ),
                (120, 90, 30)
            );
        };
        check();
        // Built again at once, as a start does, the launchers last.
        crate::playtime::slices::rebuild_all(&db).unwrap();
        check();
        ledger::act_as(None);
    }

    #[test]
    fn restart_behind_counts_both() {
        use crate::playtime::testing::Mark::Check;
        use crate::playtime::testing::{Began, MACHINE};
        // One game from 17:00 to 17:15, then a restart after which the clock
        // stood an hour behind, as with a hardware clock left in UTC, and
        // another from 17:00 to 17:15 by that clock. Two starts of one
        // machine never ran together, so both count, as copies of one game
        // too. Another machine that took the PC over compares on the clock.
        for (linked, machine, played) in [
            (false, MACHINE, 30),
            (true, MACHINE, 30),
            (false, "99aabbccddeeff00", 15),
            (true, "99aabbccddeeff00", 15),
        ] {
            let db = testing::database();
            let (one, other) = (game(&db, "One"), game(&db, "Other"));
            if linked {
                games::link_game(&db, &other, Some(&one)).unwrap();
            }
            let start = "2026-10-02T17:00:00Z";
            testing::placed(
                &db,
                &one,
                "device",
                (start, 60 * MINUTE),
                &[Check(15, 15, 15)],
            );
            let restarted = Began {
                boot: "1122334455667788",
                machine,
                ..Began::at(5 * MINUTE)
            };
            testing::placed_as(
                &db,
                &other,
                "device",
                start,
                &[Check(15, 15, 15)],
                restarted,
            );
            assert_eq!(played_that_day(&db).0, played, "{linked} {machine}");
        }
    }

    #[test]
    fn missed_restart_copies_count_apart() {
        use crate::playtime::testing::Mark::Check;
        let db = testing::database();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        // The Steam copy from 17:00 to 17:20, an hour after the PC started.
        testing::placed(
            &db,
            &steam,
            "device",
            ("2026-10-02T17:00:00Z", 60 * MINUTE),
            &[Check(20, 20, 20)],
        );
        // Windows' count of starts missed a restart, after which the clock
        // stood behind, so the GOG copy from 17:10 to 17:15 names the same
        // start and a place the Steam copy's first quarter hour covered.
        // Their clocks, five minutes apart there, tell the two starts apart,
        // which never ran together, so both count in full.
        testing::placed(
            &db,
            &gog,
            "device",
            ("2026-10-02T17:10:00Z", 65 * MINUTE),
            &[Check(5, 5, 5)],
        );
        assert_eq!(played_that_day(&db).0, 25);
    }

    #[test]
    fn laptop_copy_compares_on_clock() {
        // A copy from another PC lies on the first pass of a copy set back here.
        use crate::playtime::testing::Mark::{Check, Step};
        let db = testing::database();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        // The Steam copy here from 20:00, set back ten minutes at 20:10 and
        // on up to 20:05.
        testing::placed(
            &db,
            &steam,
            "device",
            ("2026-10-02T20:00:00Z", 60 * MINUTE),
            &[Check(10, 10, 10), Step(10, -10), Check(15, 15, 15)],
        );
        // The GOG copy on the laptop from 20:05 to 20:10, which compares on
        // the clock, where it lies on the Steam copy's first pass.
        testing::placed(
            &db,
            &gog,
            "laptop",
            ("2026-10-02T20:05:00Z", 30 * MINUTE),
            &[Check(5, 5, 5)],
        );
        assert_eq!(played_that_day(&db).0, 15);
    }

    #[test]
    fn copies_together_count_exactly() {
        use crate::playtime::testing::Mark::Check;
        let db = testing::database();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        // Both from 17:00 to 17:15 on one clock, their places half a second
        // apart, as each read the timeline at its own start.
        for (copy, since) in [(&steam, 60 * MINUTE), (&gog, 60 * MINUTE + 500)] {
            testing::placed(
                &db,
                copy,
                "device",
                ("2026-10-02T17:00:00Z", since),
                &[Check(15, 15, 15)],
            );
        }
        let played = day_totals(
            &db,
            &LiveSessions::default(),
            &FixedOffset::east_opt(0).unwrap(),
            date("2026-10-02"),
            date("2026-10-03"),
            0,
        )
        .unwrap()
        .played_ms();
        assert_eq!(played, 15 * MINUTE);
    }

    #[test]
    fn long_uptime_keeps_showings_apart() {
        use crate::playtime::testing::Mark::Check;
        const DAY: i64 = 24 * 60 * MINUTE;
        let db = testing::database();
        let (one, other) = (game(&db, "One"), game(&db, "Other"));
        // A month after the PC started, one from 17:00 to 17:30, then the
        // clock set back a quarter hour while no game ran, and the other
        // from 17:15 to 17:30 by the clock.
        testing::placed(
            &db,
            &one,
            "device",
            ("2026-10-02T17:00:00Z", 30 * DAY),
            &[Check(30, 30, 30)],
        );
        testing::placed(
            &db,
            &other,
            "device",
            ("2026-10-02T17:15:00Z", 30 * DAY + 30 * MINUTE),
            &[Check(15, 15, 15)],
        );
        assert_eq!(played_that_day(&db).0, 45);
    }

    #[test]
    fn set_back_pcs_compare_clocks() {
        use crate::playtime::testing::Mark::Check;
        let db = testing::database();
        crate::db::repo::devices::ensure_device(&db, "desk", "test", "0.1.0").unwrap();
        // A game here with its copies on the laptop and the desk.
        let shown = |title: &str| {
            let first = game(&db, title);
            let copies = ["laptop", "desk"].map(|pc| {
                let copy = game(&db, &format!("{title} on the {pc}"));
                games::link_game(&db, &copy, Some(&first)).unwrap();
                copy
            });
            (first, copies)
        };
        let (one, [one_laptop, one_desk]) = shown("One");
        let (other, [other_laptop, _]) = shown("Other");
        let third = game(&db, "Third");
        // Here and on the laptop, one from 20:00 to 20:10, then the clock
        // set back ten minutes while no game ran, and the other from 20:00
        // to 20:10 by the clock.
        for (pc, one_copy, other_copy) in [
            ("device", &one, &other),
            ("laptop", &one_laptop, &other_laptop),
        ] {
            testing::placed(
                &db,
                one_copy,
                pc,
                ("2026-10-02T20:00:00Z", 60 * MINUTE),
                &[Check(10, 10, 10)],
            );
            testing::placed(
                &db,
                other_copy,
                pc,
                ("2026-10-02T20:00:00Z", 70 * MINUTE),
                &[Check(10, 10, 10)],
            );
        }
        // On the desk the first beside a third from 20:10 to 20:15.
        testing::placed(
            &db,
            &one_desk,
            "desk",
            ("2026-10-02T20:10:00Z", 30 * MINUTE),
            &[Check(5, 5, 5)],
        );
        testing::placed(
            &db,
            &third,
            "desk",
            ("2026-10-02T20:10:00Z", 30 * MINUTE),
            &[Check(5, 5, 5)],
        );
        // Each PC played twenty minutes on the ten the clock showed twice,
        // which compare on the clock, and the desk five more.
        assert_eq!(played_that_day(&db).0, 25);
    }

    #[test]
    fn copies_share_by_real_time() {
        use crate::playtime::testing::Mark::{Check, Step};
        let db = testing::database();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        // From 18:40, set back half an hour at 18:45, on up to 18:50: the
        // quarter hour from 18:30 holds both of its passes.
        testing::placed(
            &db,
            &steam,
            "device",
            ("2026-10-02T18:40:00Z", 60 * MINUTE),
            &[Check(5, 5, 5), Step(5, -30), Check(40, 40, 40)],
        );
        // The other copy from 18:20 to 18:35 ran beside its second pass.
        testing::placed(
            &db,
            &gog,
            "device",
            ("2026-10-02T18:20:00Z", 70 * MINUTE),
            &[Check(15, 15, 15)],
        );
        let mut listed = sessions::list_all_sessions(&db).unwrap();
        fill_copy_overlap(&db, &LiveSessions::default(), &mut listed, 0).unwrap();
        let shared: i64 = listed.iter().map(|session| session.copy_overlap_ms).sum();
        assert_eq!(shared, 15 * MINUTE);
    }

    #[test]
    fn played_apart_from_other_pass() {
        use crate::playtime::testing::Mark::{Check, Step};
        let db = testing::database();
        let (one, other) = (game(&db, "One"), game(&db, "Other"));
        // From 17:55 to 18:05, before the other game ran.
        testing::placed(
            &db,
            &one,
            "device",
            ("2026-10-02T17:55:00Z", 60 * MINUTE),
            &[Check(10, 10, 10)],
        );
        // From 18:06, set back ten minutes at 18:10, on up to 18:08.
        testing::placed(
            &db,
            &other,
            "device",
            ("2026-10-02T18:06:00Z", 71 * MINUTE),
            &[Check(4, 4, 4), Step(4, -10), Check(12, 12, 12)],
        );
        assert_eq!(played_that_day(&db).0, 22);
    }

    #[test]
    fn placed_until_covers_set_back() {
        use crate::playtime::testing::Mark::{Check, Step};
        crate::integrity::ledger::act_as(Some(&crate::integrity::ledger::test_pc("device")));
        let db = testing::database();
        let match_game = testing::game(&db, "Match");
        // Running here, set back an hour at 18:40, its newest event at
        // 17:50 and its play up to 18:30 on the clock.
        let id = testing::running(
            &db,
            &match_game,
            "device",
            "2026-10-02T18:00:00Z",
            &[Check(30, 30, 30), Step(40, -60), Check(50, 50, 50)],
        );
        let session = db
            .with_conn(|conn| sessions::stored_session(conn, &id).map_err(crate::db::repo::map_db))
            .unwrap();
        let until = db
            .with_conn(|conn| placed_until(conn, &LiveSessions::default(), &session))
            .unwrap();
        assert_eq!(until, wall_ms("2026-10-02T18:30:00.000Z"));
        crate::integrity::ledger::act_as(None);
    }

    #[test]
    fn running_copy_shares_set_back() {
        use crate::playtime::testing::Mark::{Check, Step};
        crate::integrity::ledger::act_as(Some(&crate::integrity::ledger::test_pc("device")));
        let db = testing::database();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        // Running from 18:40, set back half an hour at 18:45 and on up to
        // 18:25, so the other copy from 18:16 to 18:24 ran beside it.
        testing::running(
            &db,
            &steam,
            "device",
            "2026-10-02T18:40:00Z",
            &[Check(5, 5, 5), Step(5, -30), Check(15, 15, 15)],
        );
        played_game(&db, &gog, "2026-10-02T18:16:00Z", 8);
        let mut listed = sessions::list_all_sessions(&db).unwrap();
        fill_copy_overlap(&db, &LiveSessions::default(), &mut listed, 0).unwrap();
        let shared: i64 = listed.iter().map(|session| session.copy_overlap_ms).sum();
        assert_eq!(shared, 8 * MINUTE);
        crate::integrity::ledger::act_as(None);
    }

    #[test]
    fn linked_sessions_sum_to_totals() {
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
        let (steam, gog, other) = (
            game(&db, "Steam copy"),
            game(&db, "GOG copy"),
            game(&db, "Other"),
        );
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        played_game(&db, &steam, "2026-10-02T18:00:00Z", 60);
        played_game(&db, &gog, "2026-10-02T18:30:00Z", 60);
        // A copy that starts and ends inside a quarter hour of the other.
        played_game(&db, &gog, "2026-10-02T21:05:00Z", 5);
        played_game(&db, &steam, "2026-10-02T21:00:00Z", 15);
        // Another game beside it is no copy and keeps all of its time.
        played_game(&db, &other, "2026-10-02T18:00:00Z", 90);

        let once = counted_once_by_session(&db, &LiveSessions::default(), 0);
        let sum = |index: usize| once.iter().map(|measures| measures[index]).sum::<i64>();
        let totals = play_totals(
            &db,
            &LiveSessions::default(),
            &FixedOffset::east_opt(0).unwrap(),
            date("2026-10-02"),
            date("2026-10-03"),
            Bucket::Day,
            None,
            0,
        )
        .unwrap();
        let total = |pick: fn(&PlayTotal) -> i64| totals.iter().map(pick).sum::<i64>();
        assert_eq!(sum(0), total(|total| total.runtime_ms));
        assert_eq!(sum(1), total(|total| total.active_ms));
        assert_eq!(sum(2), total(|total| total.idle_ms));
        assert_eq!(day_minutes(&db, &steam), 90 + 15);
        assert_eq!(day_minutes(&db, &other), 90);
        assert!(once.contains(&[90 * MINUTE, 90 * MINUTE, 0]));

        // Unlinked, nothing is shared.
        games::link_game(&db, &gog, None).unwrap();
        let apart = counted_once_by_session(&db, &LiveSessions::default(), 0);
        assert_eq!(
            apart.iter().map(|measures| measures[0]).sum::<i64>(),
            (60 + 60 + 5 + 15 + 90) * MINUTE
        );
    }

    #[test]
    fn running_copy_shares_its_time() {
        // A linked copy that ended ran beside it for half an hour.
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        played_game(&db, &steam, "2026-10-02T18:00:00Z", 60);
        let start = "2026-10-02T18:30:00Z";
        // The tracker here runs it.
        let here = crate::integrity::ledger::this_device().unwrap();
        crate::db::repo::devices::ensure_device(&db, &here, "test", "0.1.0").unwrap();
        let running = sessions::create_session_at(&db, &gog, &here, utc(start)).unwrap();
        let live = LiveSessions::default();
        live.update(
            &running.id,
            LiveCounters {
                runtime_ms: 60 * MINUTE,
                active_ms: 60 * MINUTE,
                idle_ms: 0,
            },
            utc(start) + TimeDelta::minutes(60),
        );
        let now = (utc(start) + TimeDelta::minutes(60)).timestamp_millis();

        let mut active = vec![running.clone()];
        live.apply(&mut active[0]);
        fill_copy_overlap(&db, &live, &mut active, now).unwrap();
        // Half of the half hour both ran is the running copy's.
        assert_eq!(active[0].copy_overlap_ms, 15 * MINUTE);
        let once = counted_once_by_session(&db, &live, now);
        assert_eq!(
            once.iter().map(|measures| measures[0]).sum::<i64>(),
            90 * MINUTE
        );
    }

    #[test]
    fn stepping_games_keep_their_time() {
        // Two games that step aside ran side by side.
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
        let (one, other) = (game(&db, "Launcher"), game(&db, "Store"));
        games::set_steps_aside(&db, &one, true).unwrap();
        games::set_steps_aside(&db, &other, true).unwrap();
        played_game(&db, &one, "2026-10-02T18:00:00Z", 60);
        played_game(&db, &other, "2026-10-02T18:30:00Z", 60);
        assert_eq!(day_minutes(&db, &one), 60);
        assert_eq!(day_minutes(&db, &other), 60);
    }

    /// Clock time with a game running on 2 October 2026 in UTC, in minutes,
    /// and each game's runtime added up.
    fn played_that_day(db: &Database) -> (i64, i64) {
        let totals = day_totals(
            db,
            &LiveSessions::default(),
            &FixedOffset::east_opt(0).unwrap(),
            date("2026-10-02"),
            date("2026-10-03"),
            0,
        )
        .unwrap();
        let games: i64 = totals.games.iter().map(|total| total.runtime_ms).sum();
        (totals.played_ms() / MINUTE, games / MINUTE)
    }

    #[test]
    fn side_by_side_counts_once() {
        let db = testing::database();
        let (a, b) = (game(&db, "A"), game(&db, "B"));
        testing::played(&db, &a, "2026-10-02T18:00:00Z", 120);
        testing::played(&db, &b, "2026-10-02T19:00:00Z", 120);
        assert_eq!(played_that_day(&db), (180, 240));
    }

    #[test]
    fn turns_in_quarter_count_fully() {
        let db = testing::database();
        let (a, b) = (game(&db, "A"), game(&db, "B"));
        testing::played(&db, &a, "2026-10-02T18:00:00Z", 5);
        testing::played(&db, &b, "2026-10-02T18:10:00Z", 4);
        assert_eq!(played_that_day(&db), (9, 9));
    }

    #[test]
    fn lone_game_plays_exact_time() {
        let db = testing::database();
        let a = game(&db, "A");
        testing::recorded(
            &db,
            &a,
            "device",
            "2026-10-02T18:07:00Z",
            &[
                testing::Mark::Check(20, 20, 5),
                testing::Mark::Check(61, 60, 40),
            ],
        );
        let totals = day_totals(
            &db,
            &LiveSessions::default(),
            &FixedOffset::east_opt(0).unwrap(),
            date("2026-10-02"),
            date("2026-10-03"),
            0,
        )
        .unwrap();
        assert_eq!(totals.played_ms(), 60 * MINUTE);
        assert_eq!(totals.games[0].runtime_ms, 60 * MINUTE);
    }

    #[test]
    fn sleep_through_both_left_out() {
        let db = testing::database();
        let (a, b) = (game(&db, "A"), game(&db, "B"));
        // Both on the clock from 10:00 to 12:00, the PC asleep from 10:30 to 11:30.
        let marks = [
            testing::Mark::Check(30, 30, 30),
            testing::Mark::Gap(90),
            testing::Mark::Check(120, 60, 60),
        ];
        testing::recorded(&db, &a, "device", "2026-10-02T10:00:00Z", &marks);
        testing::recorded(&db, &b, "device", "2026-10-02T10:00:00Z", &marks);
        assert_eq!(played_that_day(&db), (60, 120));
    }

    #[test]
    fn set_aside_time_counts_nowhere() {
        let db = testing::database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        testing::played(&db, &client, "2026-10-02T18:00:00Z", 180);
        testing::played(&db, &match_game, "2026-10-02T19:00:00Z", 60);
        assert_eq!(played_that_day(&db), (180, 180));
    }

    #[test]
    fn copies_count_once_in_played() {
        let db = testing::database();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        testing::played(&db, &steam, "2026-10-02T18:00:00Z", 60);
        testing::played(&db, &gog, "2026-10-02T18:30:00Z", 60);
        assert_eq!(played_that_day(&db), (90, 90));
    }

    #[test]
    fn copies_count_overlap_once() {
        let db = testing::database();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        // Seven minutes each, four of them at once, in one quarter hour.
        testing::played(&db, &steam, "2026-10-02T18:00:00Z", 7);
        testing::played(&db, &gog, "2026-10-02T18:03:00Z", 7);
        assert_eq!(day_minutes(&db, &steam), 10);
        assert_eq!(played_that_day(&db), (10, 10));
        let once = counted_once_by_session(&db, &LiveSessions::default(), 0);
        assert_eq!(
            once.iter().map(|measures| measures[0]).sum::<i64>(),
            10 * MINUTE
        );
    }

    #[test]
    fn alternating_copies_count_fully() {
        let db = testing::database();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        testing::played(&db, &steam, "2026-10-02T18:00:00Z", 6);
        testing::played(&db, &gog, "2026-10-02T18:06:00Z", 6);
        testing::played(&db, &steam, "2026-10-02T18:12:00Z", 3);
        assert_eq!(day_minutes(&db, &steam), 15);
        let once = counted_once_by_session(&db, &LiveSessions::default(), 0);
        assert!(once.iter().all(|measures| measures[0] == measures[1]));
        assert_eq!(
            once.iter().map(|measures| measures[0]).sum::<i64>(),
            15 * MINUTE
        );
    }

    #[test]
    fn idle_copy_beside_play_active() {
        use testing::Mark::Check;
        let db = testing::database();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        // One copy sat idle while the other was played.
        let start = "2026-10-02T18:00:00Z";
        testing::recorded(&db, &steam, "device", start, &[Check(6, 6, 0)]);
        testing::recorded(&db, &gog, "device", start, &[Check(6, 6, 6)]);
        let once = counted_once_by_session(&db, &LiveSessions::default(), 0);
        let sum = |measure: usize| once.iter().map(|measures| measures[measure]).sum::<i64>();
        assert_eq!([sum(0), sum(1), sum(2)], [6 * MINUTE, 6 * MINUTE, 0]);
    }

    #[test]
    fn pages_get_session_counted_parts() {
        // A launcher, a match and its linked copy that overlap.
        let db = testing::database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        let copy = game(&db, "Match copy");
        games::set_steps_aside(&db, &client, true).unwrap();
        games::link_game(&db, &copy, Some(&match_game)).unwrap();
        let launcher = testing::played(&db, &client, "2026-10-02T18:00:00Z", 180);
        testing::played(&db, &match_game, "2026-10-02T19:00:00Z", 60);
        testing::played(&db, &copy, "2026-10-02T19:30:00Z", 60);

        let mut listed = sessions::list_all_sessions(&db).unwrap();
        show_counted(&db, &LiveSessions::default(), &mut listed, 0).unwrap();
        let client_row = listed.iter().find(|row| row.id == launcher).unwrap();
        // The match and its copy ran from 19:00 to 20:30.
        assert_eq!(client_row.runtime_ms, 180 * MINUTE);
        assert_eq!(client_row.set_aside_ms, 90 * MINUTE);
        assert_eq!(client_row.counted_runtime_ms, 90 * MINUTE);
        // Each keeps its record, which its parts add up to, and the match
        // and its copy count their half hour together once.
        for row in &listed {
            let parts = row.set_aside_ms + row.copy_overlap_ms + row.counted_runtime_ms;
            assert_eq!(parts, row.runtime_ms);
            assert!(row.counts_as_play);
        }
        let shared: i64 = listed.iter().map(|row| row.copy_overlap_ms).sum();
        assert_eq!(shared, 30 * MINUTE);
        // Both ran on this device, so no other device holds that time.
        assert!(listed.iter().all(|row| row.copy_overlap_device.is_none()));
        let counted: i64 = listed.iter().map(|row| row.counted_runtime_ms).sum();
        assert_eq!(counted, played_that_day(&db).1 * MINUTE);
        assert_eq!(played_that_day(&db), (180, 180));
    }

    #[test]
    fn counted_reads_in_one_go() {
        let db = testing::database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        testing::played(&db, &client, "2026-10-02T18:00:00Z", 60);
        testing::played(&db, &match_game, "2026-10-02T18:30:00Z", 60);
        let mut listed = sessions::list_all_sessions(&db).unwrap();
        let before = db.takes();
        show_counted(&db, &LiveSessions::default(), &mut listed, 0).unwrap();
        assert_eq!(db.takes() - before, 1);
    }

    #[test]
    fn each_page_takes_database_once() {
        use crate::playtime::{journal, summaries};
        let db = testing::database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        testing::played(&db, &client, "2026-10-02T18:00:00Z", 60);
        testing::played(&db, &match_game, "2026-10-02T18:30:00Z", 60);
        // A game the tracker here runs, at its latest tick.
        let here = integrity::ledger::this_device().unwrap();
        devices::ensure_device(&db, &here, "test", "0.1.0").unwrap();
        let start = utc("2026-10-02T19:00:00Z");
        let running = sessions::create_session_at(&db, &match_game, &here, start).unwrap();
        let live = LiveSessions::default();
        let tick = start + TimeDelta::minutes(20);
        let counters = LiveCounters {
            runtime_ms: 20 * MINUTE,
            active_ms: 20 * MINUTE,
            idle_ms: 0,
        };
        live.update(&running.id, counters, tick);
        let now = tick.timestamp_millis();
        let tz = FixedOffset::east_opt(0).unwrap();
        let today = date("2026-10-02");
        // The first full listing checks after its read the chains it found
        // unchecked: the first on the app's connection, which works out the
        // ledgers once for all readers, and, as a database in memory has no
        // readers, the others there too. It remembers them for the next.
        // Other tests forget remembered checks at any time, so the steps
        // that hang on them assert only while none did.
        let generation = integrity::check_generation();
        let quick = crate::commands::sessions::session_list(&db, &live, 7, false).unwrap();
        assert!(!quick.unchecked.is_empty());
        let before = db.takes();
        crate::commands::sessions::session_list(&db, &live, 7, true).unwrap();
        if integrity::check_generation() == generation {
            assert_eq!(db.takes() - before, 1 + quick.unchecked.len());
        }
        let once = |page: &str, read: &mut dyn FnMut()| {
            let before = db.takes();
            read();
            assert_eq!(db.takes() - before, 1, "{page}");
        };
        // The stats check after their read the chains they did not know,
        // which the listing remembered while no other test forgot them.
        let once_checked = |page: &str, read: &mut dyn FnMut()| {
            let before = db.takes();
            read();
            if integrity::check_generation() == generation {
                assert_eq!(db.takes() - before, 1, "{page}");
            }
        };
        once("journal week", &mut || {
            journal::journal_week(&db, &live, &tz, date("2026-09-28"), now).unwrap();
        });
        once_checked("year", &mut || {
            summaries::year_play(&db, &live, &tz, 2026, today, now).unwrap();
        });
        once_checked("month", &mut || {
            summaries::month_play(&db, &live, &tz, (2026, 10), today, now).unwrap();
        });
        once_checked("all time", &mut || {
            summaries::all_time_play(&db, &live, &tz, today, now).unwrap();
        });
        once("launchers", &mut || {
            summaries::all_time_launchers(&db, &live, &tz, today, now).unwrap();
        });
        once_checked("recent play", &mut || {
            summaries::recent_play(&db, &live, &tz, 7, today, now).unwrap();
        });
        once("range of the stats", &mut || {
            let next = date("2026-10-03");
            play_totals(&db, &live, &tz, today, next, Bucket::Day, None, now).unwrap();
        });
        let before = db.takes();
        crate::commands::sessions::session_list(&db, &live, 7, true).unwrap();
        if integrity::check_generation() == generation {
            assert_eq!(db.takes() - before, 1, "sessions");
        }
        once("live bar", &mut || {
            crate::commands::sessions::active_sessions(&db, &live).unwrap();
        });
        once("steps-aside hint", &mut || {
            crate::playtime::beside::steps_aside_hint(&db, &match_game, &here, now).unwrap();
        });
        #[cfg(desktop)]
        once("tray", &mut || {
            crate::tray::status_lines(&db, &live, &here, tick).unwrap();
        });
    }
}
