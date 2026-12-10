// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where each session's time fell on the clock, as stretches and a quarter
//! hour at a time.
//!
//! Both are worked out from the session events, which stay the record.
//! Between two checkpoints a session's time is all active or all idle, so
//! each stretch between them places both exactly. Sessions from before
//! checkpoints, and sessions added by hand, spread the same way over the
//! points they have. Slices are the stretches spread over the quarter hours
//! they cover, so the two always agree.

use std::borrow::Cow;
use std::collections::BTreeMap;

use chrono::DateTime;
use rusqlite::{Connection, OptionalExtension, params};

use crate::constants::{
    PLAY_SLICE_MS, PLAY_SLICES_TRUST_SETTING, PLAY_SLICES_VERSION, PLAY_SLICES_VERSION_SETTING,
    SESSION_SPREAD_MAX_MS, SESSION_TIME_MAX_MS, SPAN_JOIN_MAX_DENSITY_GAP_PER_MILLE,
};
use crate::db::connection::Database;
use crate::db::models::{Session, SessionEvent};
use crate::db::repo::map_db;
use crate::db::repo::sessions::stored_session;
use crate::error::Result;
use crate::integrity;
use crate::tracking::live::LiveCounters;
use crate::tracking::usage::USAGE_SOURCE;
use crate::tracking::usage::copies::{self, Cuts};

/// A session's time in one quarter hour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slice {
    /// Start of the quarter hour, milliseconds since 1970 in UTC.
    pub start_ms: i64,
    pub runtime_ms: i64,
    pub active_ms: i64,
    pub idle_ms: i64,
}

/// The counters of a session at one moment.
#[derive(Debug, Clone, Copy)]
struct Point {
    wall_ms: i64,
    counters: [i64; MEASURES],
}

/// Runtime, active and idle time, in that order.
const MEASURES: usize = 3;

pub(crate) fn wall_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.timestamp_millis())
}

/// The fields of an event payload that place time, read without building
/// the whole payload, since every checkpoint is read on each rebuild.
#[derive(Default, serde::Deserialize)]
struct Placing<'a> {
    runtime_ms: Option<i64>,
    active_ms: Option<i64>,
    idle_ms: Option<i64>,
    #[serde(borrow)]
    started_at_wall: Option<Cow<'a, str>>,
    #[serde(borrow)]
    ended_at_wall: Option<Cow<'a, str>>,
}

impl Placing<'_> {
    fn counters(&self) -> Option<[i64; MEASURES]> {
        Some(within_range([
            self.runtime_ms?,
            self.active_ms?,
            self.idle_ms?,
        ]))
    }
}

/// A session event as far as placing time reads it.
pub trait TimedEvent {
    fn event_type(&self) -> &str;
    fn event_time_wall(&self) -> &str;
    fn payload_json(&self) -> &str;
}

impl TimedEvent for SessionEvent {
    fn event_type(&self) -> &str {
        &self.event_type
    }

    fn event_time_wall(&self) -> &str {
        &self.event_time_wall
    }

    fn payload_json(&self) -> &str {
        &self.payload_json
    }
}

/// The fields of a stored session event that place time. A rebuild reads
/// every event of every session, and leaving out the hashes and signatures
/// makes that several times faster.
pub struct StoredEvent {
    event_type: String,
    event_time_wall: String,
    payload_json: String,
}

impl TimedEvent for StoredEvent {
    fn event_type(&self) -> &str {
        &self.event_type
    }

    fn event_time_wall(&self) -> &str {
        &self.event_time_wall
    }

    fn payload_json(&self) -> &str {
        &self.payload_json
    }
}

/// The events of a session as far as placing time reads them, oldest first.
pub(crate) fn placing_events(conn: &Connection, session_id: &str) -> Result<Vec<StoredEvent>> {
    let mut stmt = conn.prepare_cached(
        "SELECT event_type, event_time_wall, payload_json FROM session_events
             WHERE session_id = ?1 ORDER BY sequence ASC",
    )?;
    let rows = stmt.query_map([session_id], |row| {
        Ok(StoredEvent {
            event_type: row.get(0)?,
            event_time_wall: row.get(1)?,
            payload_json: row.get(2)?,
        })
    })?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

/// Where an open session no tracker counts on stands: at its last event,
/// with its record. None without events.
pub(crate) fn last_point(
    session: &Session,
    events: &[impl TimedEvent],
) -> Option<(i64, LiveCounters)> {
    Some((
        wall_ms(events.last()?.event_time_wall())?,
        LiveCounters {
            runtime_ms: session.runtime_ms,
            active_ms: session.active_ms,
            idle_ms: session.idle_ms,
        },
    ))
}

/// Counters held between zero and `SESSION_TIME_MAX_MS`, so a damaged or
/// made up record cannot overflow the sums.
fn within_range(counters: [i64; MEASURES]) -> [i64; MEASURES] {
    counters.map(|value| value.clamp(0, SESSION_TIME_MAX_MS))
}

/// The counters at every event that records them, in the order they were
/// written. A tracking gap is a point where the counters stood still, so the
/// time after a sleep stays after it. A correction is left out, the end of
/// the session row cuts the points instead.
fn points(events: &[impl TimedEvent]) -> Vec<Point> {
    let mut points = Vec::new();
    for event in events {
        let payload: Placing = serde_json::from_str(event.payload_json()).unwrap_or_default();
        let at = wall_ms(event.event_time_wall());
        let counters = payload.counters();
        match event.event_type() {
            "started" => points.extend(at.map(|wall_ms| Point {
                wall_ms,
                counters: [0; MEASURES],
            })),
            "heartbeat" | "ended" => {
                if let (Some(wall_ms), Some(counters)) = (at, counters) {
                    points.push(Point { wall_ms, counters });
                }
            }
            "tracking_gap" => {
                if let (Some(wall_ms), Some(last)) = (at, points.last()) {
                    let counters = last.counters;
                    points.push(Point { wall_ms, counters });
                }
            }
            "recovered" => {
                if let (Some(wall_ms), Some(counters)) = (
                    payload.ended_at_wall.as_deref().and_then(wall_ms).or(at),
                    counters,
                ) {
                    points.push(Point { wall_ms, counters });
                }
            }
            "added_manually" => {
                if let (Some(start), Some(end), Some(counters)) = (
                    payload.started_at_wall.as_deref().and_then(wall_ms),
                    payload.ended_at_wall.as_deref().and_then(wall_ms),
                    counters,
                ) {
                    points.push(Point {
                        wall_ms: start,
                        counters: [0; MEASURES],
                    });
                    points.push(Point {
                        wall_ms: end,
                        counters,
                    });
                }
            }
            _ => {}
        }
    }
    points
}

/// A session's runtime, active and idle time at `wall_ms`, worked out from
/// the points around it. Between two checkpoints the time is all of one
/// kind, so this is exact for tracked sessions. None for a session without
/// checkpoints, like one added by hand, and before a session's start.
pub(crate) fn counters_at(events: &[impl TimedEvent], wall_ms: i64) -> Option<[i64; MEASURES]> {
    if !events.iter().any(|event| event.event_type() == "heartbeat") {
        return None;
    }
    let points = points(events);
    let after = points.iter().position(|point| point.wall_ms > wall_ms);
    match after {
        Some(0) => None,
        None => points.last().map(|point| point.counters),
        Some(index) => {
            let (from, to) = (points[index - 1], points[index]);
            let span = i128::from(to.wall_ms - from.wall_ms);
            let into = i128::from(wall_ms - from.wall_ms);
            let mut counters = from.counters;
            for (value, (start, end)) in counters
                .iter_mut()
                .zip(from.counters.iter().zip(to.counters))
            {
                let grown = i128::from(end - start) * into / span.max(1);
                *value = start + i64::try_from(grown).unwrap_or(0);
            }
            Some(counters)
        }
    }
}

/// The start of the quarter hour `wall_ms` falls in.
pub(crate) fn slice_of(wall_ms: i64) -> i64 {
    wall_ms.div_euclid(PLAY_SLICE_MS) * PLAY_SLICE_MS
}

/// Runtime, active and idle time of `slices` added up.
pub(crate) fn sum_of(slices: &[Slice]) -> [i64; MEASURES] {
    slices.iter().fold([0; MEASURES], |sum, slice| {
        [
            sum[0] + slice.runtime_ms,
            sum[1] + slice.active_ms,
            sum[2] + slice.idle_ms,
        ]
    })
}

/// Splits `amount` in proportion to `weights`, in whole milliseconds that
/// add up to `amount`. Leftovers go to the largest remainders, the earlier
/// part first on a tie.
pub(crate) fn apportion(weights: &[i64], amount: i64) -> Vec<i64> {
    let sum: i128 = weights.iter().map(|weight| i128::from(*weight)).sum();
    if amount <= 0 || sum <= 0 {
        return vec![0; weights.len()];
    }
    if weights.len() == 1 {
        return vec![amount];
    }
    let products: Vec<i128> = weights
        .iter()
        .map(|weight| i128::from(*weight) * i128::from(amount))
        .collect();
    let mut parts: Vec<i64> = products
        .iter()
        .map(|product| i64::try_from(product / sum).unwrap_or(i64::MAX))
        .collect();
    let mut left = amount - parts.iter().sum::<i64>();
    let mut order: Vec<usize> = (0..weights.len()).collect();
    order.sort_by(|&a, &b| {
        (products[b] % sum)
            .cmp(&(products[a] % sum))
            .then(a.cmp(&b))
    });
    // Each part lost less than a millisecond, so one round is enough.
    for index in order {
        if left <= 0 {
            break;
        }
        parts[index] += 1;
        left -= 1;
    }
    parts
}

fn add(placed: &mut BTreeMap<i64, [i64; MEASURES]>, slice: i64, amounts: [i64; MEASURES]) {
    let entry = placed.entry(slice).or_default();
    for (value, amount) in entry.iter_mut().zip(amounts) {
        *value += amount;
    }
}

/// Adds `amounts`, none below zero, spread evenly over the clock from
/// `from` to `to`. Time without a stretch of clock, as when the clock went
/// backwards or past `SESSION_SPREAD_MAX_MS`, lands in the quarter hour it
/// ended in.
fn spread(
    placed: &mut BTreeMap<i64, [i64; MEASURES]>,
    from: i64,
    to: i64,
    amounts: [i64; MEASURES],
) {
    if to <= from {
        add(placed, slice_of(to), amounts);
        return;
    }
    let first = slice_of(from);
    if to <= first + PLAY_SLICE_MS {
        add(placed, first, amounts);
        return;
    }
    let mut overlaps = Vec::new();
    let mut cursor = from;
    while cursor < to {
        let slice = slice_of(cursor);
        let stop = (slice + PLAY_SLICE_MS).min(to);
        overlaps.push((slice, stop - cursor));
        cursor = stop;
    }
    let weights: Vec<i64> = overlaps.iter().map(|(_, overlap)| *overlap).collect();
    for (index, amount) in amounts.into_iter().enumerate() {
        for ((slice, _), part) in overlaps.iter().zip(apportion(&weights, amount)) {
            placed.entry(*slice).or_default()[index] += part;
        }
    }
}

/// Splits the clock from `from` to `to` where it enters and leaves the
/// stretches of `aside`, sorted and apart. Each piece says whether it lies
/// in one. A moment without length belongs to the stretch it ends in.
fn split_by(from: i64, to: i64, aside: &[(i64, i64)]) -> Vec<(i64, i64, bool)> {
    if to <= from {
        let inside = aside.iter().any(|&(start, end)| start < to && to <= end);
        return vec![(from, to, inside)];
    }
    let mut pieces = Vec::new();
    let mut cursor = from;
    for &(start, end) in aside {
        if end <= cursor {
            continue;
        }
        if start >= to {
            break;
        }
        if start > cursor {
            pieces.push((cursor, start, false));
        }
        let stop = end.min(to);
        pieces.push((start.max(cursor), stop, true));
        cursor = stop;
    }
    if cursor < to {
        pieces.push((cursor, to, false));
    }
    pieces
}

/// A stretch of a session's time on the clock, all of one kind, its time
/// spread evenly over it. One without length holds time whose clock went
/// backwards, or that lies past `SESSION_SPREAD_MAX_MS`, at the moment it
/// ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Milliseconds since 1970 in UTC.
    pub start_ms: i64,
    pub end_ms: i64,
    pub runtime_ms: i64,
    pub active_ms: i64,
    pub idle_ms: i64,
}

impl Span {
    fn new(from: i64, to: i64, amounts: [i64; MEASURES]) -> Self {
        // Time without a stretch of clock lands where it ended.
        Self {
            start_ms: from.min(to),
            end_ms: to,
            runtime_ms: amounts[0],
            active_ms: amounts[1],
            idle_ms: amounts[2],
        }
    }

    pub(crate) fn amounts(&self) -> [i64; MEASURES] {
        [self.runtime_ms, self.active_ms, self.idle_ms]
    }

    /// Its length on the clock, zero for time without a place on it.
    pub(crate) fn length_ms(&self) -> i64 {
        self.end_ms - self.start_ms
    }

    /// Whether `next` goes on from it in the same way, so the two can be one.
    fn joins(&self, next: &Self) -> bool {
        if self.end_ms != next.start_ms {
            return false;
        }
        let (length, next_length) = (self.length_ms(), next.length_ms());
        if length == 0 || next_length == 0 {
            return length == next_length;
        }
        // Each measure per millisecond on the clock, compared without
        // division, so active time never joins idle time.
        self.amounts()
            .iter()
            .zip(next.amounts())
            .all(|(&own, other)| {
                let gap = (i128::from(own) * i128::from(next_length)
                    - i128::from(other) * i128::from(length))
                .abs();
                gap * i128::from(PER_MILLE)
                    <= i128::from(SPAN_JOIN_MAX_DENSITY_GAP_PER_MILLE)
                        * i128::from(length)
                        * i128::from(next_length)
            })
    }
}

/// Parts per thousand.
const PER_MILLE: i64 = 1_000;

/// Where `session`'s time fell, from its events, as stretches in clock order.
/// For a running session, `live` holds the time of the latest tick and the
/// counters at it. Time in the stretches of `aside`, when other games ran
/// beside a game that steps aside for them, is left out. The stretches and
/// the time left out add up to the session's totals exactly.
pub fn spans_of(
    session: &Session,
    events: &[impl TimedEvent],
    live: Option<(i64, LiveCounters)>,
    aside: &[(i64, i64)],
) -> Vec<Span> {
    let live = live.map(|(now, counters)| {
        (
            now,
            within_range([counters.runtime_ms, counters.active_ms, counters.idle_ms]),
        )
    });
    let totals = match live {
        Some((_, counters)) => counters,
        None => within_range([session.runtime_ms, session.active_ms, session.idle_ms]),
    };
    let Some(start) = wall_ms(&session.started_at_wall) else {
        return Vec::new();
    };
    if totals.iter().all(|total| *total <= 0) {
        return Vec::new();
    }
    let end = match live {
        Some((now, _)) => now,
        None => session
            .ended_at_wall
            .as_deref()
            .and_then(wall_ms)
            .unwrap_or(start),
    };

    // A correction that moved the end earlier cuts the record there. A clock
    // set back within the session leaves points later on the clock than its
    // end, which stay while a point after them lies within it.
    let mut points = points(events);
    let within = points
        .iter()
        .rposition(|point| point.wall_ms <= end)
        .map_or(0, |last| last + 1);
    points.truncate(within);
    if let Some((wall_ms, counters)) = live {
        points.push(Point { wall_ms, counters });
    } else if !points.iter().any(|point| point.wall_ms == end) {
        // A correction that moved the end before the last point ends the
        // record where it says, with what it left.
        points.push(Point {
            wall_ms: end,
            counters: totals,
        });
    }

    let mut spans: Vec<Span> = Vec::new();
    let mut set_aside = [0_i64; MEASURES];
    let mut spread_left = SESSION_SPREAD_MAX_MS;
    // Where a stretch that ends at `to` starts: at `to` itself once the
    // session used up `spread_left`.
    let mut within_reach = |from: i64, to: i64| -> i64 {
        let span = to.saturating_sub(from);
        if span > spread_left {
            return to;
        }
        spread_left -= span.max(0);
        from
    };
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let mut amounts = [0; MEASURES];
        for (index, amount) in amounts.iter_mut().enumerate() {
            *amount = (to.counters[index] - from.counters[index]).max(0);
        }
        if amounts.iter().all(|amount| *amount == 0) {
            continue;
        }
        // Between two points the time is all of one kind, so it splits by
        // how long each piece lasted.
        let pieces = split_by(within_reach(from.wall_ms, to.wall_ms), to.wall_ms, aside);
        if let [(piece_start, piece_end, false)] = pieces[..] {
            spans.push(Span::new(piece_start, piece_end, amounts));
            continue;
        }
        let lengths: Vec<i64> = pieces
            .iter()
            .map(|&(start, end, _)| (end - start).max(1))
            .collect();
        let parts: Vec<Vec<i64>> = amounts
            .iter()
            .map(|amount| apportion(&lengths, *amount))
            .collect();
        for (slot, &(piece_start, piece_end, beside)) in pieces.iter().enumerate() {
            let piece = [parts[0][slot], parts[1][slot], parts[2][slot]];
            if beside {
                for (total, part) in set_aside.iter_mut().zip(piece) {
                    *total += part;
                }
            } else {
                spans.push(Span::new(piece_start, piece_end, piece));
            }
        }
    }
    // Time the points cannot place, like a record cut short, spreads over
    // the whole session.
    for (index, total) in totals.iter().enumerate() {
        if *total > 0
            && set_aside[index] == 0
            && spans.iter().all(|span| span.amounts()[index] <= 0)
        {
            let mut amounts = [0; MEASURES];
            amounts[index] = *total;
            spans.push(Span::new(within_reach(start, end), end, amounts));
        }
    }
    joined(scaled_to_totals(spans, set_aside, totals))
}

/// `spans` scaled so they and the time `set_aside` add up to `totals`.
fn scaled_to_totals(
    mut spans: Vec<Span>,
    set_aside: [i64; MEASURES],
    totals: [i64; MEASURES],
) -> Vec<Span> {
    for index in 0..MEASURES {
        let weights: Vec<i64> = spans.iter().map(|span| span.amounts()[index]).collect();
        // What counts keeps its share of the session's total, so a
        // correction that cut the record short scales both alike.
        let counted: i64 = weights.iter().sum();
        let whole = i128::from(counted) + i128::from(set_aside[index]);
        let target = if whole == 0 {
            0
        } else {
            i64::try_from(i128::from(totals[index]) * i128::from(counted) / whole).unwrap_or(0)
        };
        for (span, part) in spans.iter_mut().zip(apportion(&weights, target)) {
            match index {
                0 => span.runtime_ms = part,
                1 => span.active_ms = part,
                _ => span.idle_ms = part,
            }
        }
    }
    spans.retain(|span| span.amounts() != [0; MEASURES]);
    spans
}

/// Neighboring stretches that go on in the same way, as one, so a session
/// keeps a few stretches rather than one per checkpoint. Out of order ones,
/// from a clock that went backwards, stay apart.
fn joined(spans: Vec<Span>) -> Vec<Span> {
    let mut joined: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans {
        match joined.last_mut() {
            Some(last) if last.joins(&span) => {
                last.end_ms = span.end_ms;
                last.runtime_ms += span.runtime_ms;
                last.active_ms += span.active_ms;
                last.idle_ms += span.idle_ms;
            }
            _ => joined.push(span),
        }
    }
    joined
}

/// The quarter hours `spans` fall in, each spread evenly over its stretch.
pub fn slices_from(spans: &[Span]) -> Vec<Slice> {
    let mut placed: BTreeMap<i64, [i64; MEASURES]> = BTreeMap::new();
    for span in spans {
        spread(&mut placed, span.start_ms, span.end_ms, span.amounts());
    }
    placed
        .into_iter()
        .map(|(start_ms, [runtime_ms, active_ms, idle_ms])| Slice {
            start_ms,
            runtime_ms,
            active_ms,
            idle_ms,
        })
        .filter(|slice| slice.runtime_ms != 0 || slice.active_ms != 0 || slice.idle_ms != 0)
        .collect()
}

/// Where `session`'s time fell, a quarter hour at a time, from the stretches
/// `spans_of` places it in.
#[cfg(test)]
pub fn slices_of(
    session: &Session,
    events: &[impl TimedEvent],
    live: Option<(i64, LiveCounters)>,
    aside: &[(i64, i64)],
) -> Vec<Slice> {
    slices_from(&spans_of(session, events, live, aside))
}

/// Games whose switch makes them step aside, read from their metadata, or
/// from the game a linked game is linked to, as the switch belongs to the
/// game shown. A game whose metadata is no JSON does not step aside.
pub(crate) const STEPS_ASIDE: &str = "COALESCE((SELECT CASE WHEN json_valid(shown.metadata_json)
         THEN json_extract(shown.metadata_json, '$.steps_aside') END
     FROM games shown WHERE shown.id = COALESCE(
         (SELECT linked_game_id FROM game_links WHERE game_links.game_id = games.id),
         games.id)), 0) = 1";

/// Whether a game counts only while no other game runs.
pub fn steps_aside(conn: &Connection, game_id: &str) -> Result<bool> {
    conn.query_row(
        &format!("SELECT {STEPS_ASIDE} FROM games WHERE id = ?1"),
        [game_id],
        |row| row.get(0),
    )
    .optional()
    .map(Option::unwrap_or_default)
    .map_err(map_db)
}

/// The stretches of `session`'s time in which a game that does not step
/// aside ran beside it on the same PC, sorted and joined, up to `now_ms` for
/// running ones of this PC and up to their last event for those another PC
/// left running. A launcher on one PC never steps aside for a game on
/// another. A session added by hand also sets aside the time another
/// device recorded play, see `recorded_elsewhere`. Empty otherwise.
pub fn aside_stretches(
    conn: &Connection,
    session: &Session,
    now_ms: i64,
) -> Result<Vec<(i64, i64)>> {
    aside_stretches_within(conn, session, now_ms, None)
}

/// The sessions a game that steps aside makes room for on one PC, as far as
/// they bound which of them can reach a moment: the longest a closed one
/// lasted on the clock and the earliest start of an open one. None when a
/// time of theirs is not in the stored form, so text order is no clock order.
#[derive(Debug, Clone, Copy, Default)]
struct Reach {
    longest_closed_ms: i64,
    first_open_ms: Option<i64>,
}

/// `Reach` per PC, read once for a batch of rebuilds, during which the
/// sessions stay as they are.
#[derive(Debug, Default)]
struct LongestBeside(std::collections::HashMap<String, Option<Reach>>);

impl LongestBeside {
    fn on(&mut self, conn: &Connection, device: &str) -> Result<Option<Reach>> {
        if let Some(reach) = self.0.get(device) {
            return Ok(*reach);
        }
        let reach = reach_on(conn, device)?;
        self.0.insert(device.to_owned(), reach);
        Ok(reach)
    }
}

/// `Reach` of the sessions on `device` that `aside_stretches` reads.
fn reach_on(conn: &Connection, device: &str) -> Result<Option<Reach>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.started_at_wall, sessions.ended_at_wall
             FROM sessions JOIN games ON games.id = sessions.game_id
             WHERE sessions.device_id = ?1 AND NOT ({STEPS_ASIDE})
               AND (sessions.ended_at_wall IS NULL OR sessions.runtime_ms > 0)"
    ))?;
    let rows = stmt.query_map([device], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?;
    let stored = |text: &str| {
        wall_ms(text).filter(|ms| {
            DateTime::from_timestamp_millis(*ms)
                .is_some_and(|time| integrity::format_timestamp(time) == text)
        })
    };
    let mut reach = Reach::default();
    for row in rows {
        let (start, end) = row?;
        let Some(start_ms) = stored(&start) else {
            return Ok(None);
        };
        match end {
            Some(end) => {
                let Some(end_ms) = stored(&end) else {
                    return Ok(None);
                };
                reach.longest_closed_ms = reach.longest_closed_ms.max(end_ms - start_ms);
            }
            None => {
                reach.first_open_ms = Some(
                    reach
                        .first_open_ms
                        .map_or(start_ms, |first| first.min(start_ms)),
                );
            }
        }
    }
    Ok(Some(reach))
}

/// `aside_stretches`, with `longest` to read only the sessions that started
/// late enough to reach the session. A session added by hand also sets
/// aside the time another device recorded play, see `recorded_elsewhere`.
fn aside_stretches_within(
    conn: &Connection,
    session: &Session,
    now_ms: i64,
    longest: Option<&mut LongestBeside>,
) -> Result<Vec<(i64, i64)>> {
    let beside = if steps_aside(conn, &session.game_id)? {
        beside_on_its_device(conn, session, now_ms, longest)?
    } else {
        Vec::new()
    };
    if !added_by_hand(conn, &session.id)? {
        return Ok(beside);
    }
    let mut stretches = beside;
    stretches.extend(recorded_elsewhere(conn, session)?);
    Ok(join_stretches(stretches))
}

/// `stretches` in clock order, those that meet or overlap joined, as
/// `spans_of` takes the time to leave out.
pub(crate) fn join_stretches(mut stretches: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    stretches.sort_unstable();
    let mut joined: Vec<(i64, i64)> = Vec::with_capacity(stretches.len());
    for (from, to) in stretches {
        match joined.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => joined.push((from, to)),
        }
    }
    joined
}

/// What the stored `session` keeps when it yields nothing to copies of its
/// play: its runtime, active and idle time without only the time set aside,
/// an open one up to its last event, see `place_session`.
pub(crate) fn kept_unyielded(
    conn: &Connection,
    session: &Session,
    now_ms: i64,
) -> Result<[i64; 3]> {
    let events = placing_events(conn, &session.id)?;
    let aside = aside_stretches_within(conn, session, now_ms, None)?;
    let until = if session.ended_at_wall.is_none() {
        last_point(session, &events)
    } else {
        None
    };
    Ok(sum_of(&slices_from(&spans_of(
        session, &events, until, &aside,
    ))))
}

/// Whether the stored slices follow the current counting and the trust
/// that decides which copy of phone play counts as it stands now, see
/// `usage::copies::trust_fingerprint`, the chains of the copies checked
/// side by side.
fn current(db: &Database) -> Result<bool> {
    let built = db.with_conn(|conn| {
        let stored = |key: &str| -> Result<Option<String>> {
            Ok(conn
                .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                    row.get(0)
                })
                .optional()?)
        };
        if stored(PLAY_SLICES_VERSION_SETTING)?.as_deref()
            != Some(PLAY_SLICES_VERSION.to_string().as_str())
        {
            return Ok(None);
        }
        stored(PLAY_SLICES_TRUST_SETTING)
    })?;
    match built {
        Some(trust) => Ok(trust == copies::trust_fingerprint(db)?),
        None => Ok(false),
    }
}

/// Whether the player added `session_id` by hand.
fn added_by_hand(conn: &Connection, session_id: &str) -> Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM session_events
             WHERE session_id = ?1 AND event_type = 'added_manually')",
    )?
    .query_row([session_id], |row| row.get(0))
    .map_err(map_db)
}

/// The stretches of `session`, added by hand, in which another device than
/// the one it was added on recorded active play of the game it shows as,
/// or a phone's usage read on any device read it, this one's own included:
/// where the active time of its sessions of that game and the games linked
/// with it fell, those of games that step aside and those added by hand
/// left out. Two games at once can both be real play. That play was seen, so time added by hand counts only
/// around it, the same on every device. A game left running idle there is
/// no play. Every session but those the tracker here runs keeps its
/// stretches, an open one up to its last event without what it yields to
/// copies of its play, see `place_session`. One the tracker here runs is
/// placed as a read without the tracker's counters places it, see
/// `totals::running_spans`: its active stretches up to its last
/// checkpoint, which lies at most `CHECKPOINT_INTERVAL` behind, and its
/// close builds the session added by hand again.
fn recorded_elsewhere(conn: &Connection, session: &Session) -> Result<Vec<(i64, i64)>> {
    let (Some(start), Some(end)) = (
        wall_ms(&session.started_at_wall),
        session.ended_at_wall.as_deref().and_then(wall_ms),
    ) else {
        return Ok(Vec::new());
    };
    let format = |ms: i64| {
        chrono::DateTime::from_timestamp_millis(ms)
            .map_or_else(String::new, integrity::format_timestamp)
    };
    let running: std::collections::HashSet<String> = crate::db::repo::sessions::running_here(conn)?
        .into_iter()
        .map(|open| open.id)
        .collect();
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.id
             FROM sessions JOIN games ON games.id = sessions.game_id
             WHERE (sessions.device_id != ?1 OR EXISTS (SELECT 1 FROM session_events read
                       WHERE read.session_id = sessions.id AND read.sequence = 1
                         AND json_extract(read.payload_json, '$.source') = '{USAGE_SOURCE}'))
               AND NOT ({STEPS_ASIDE})
               AND (sessions.ended_at_wall IS NULL OR sessions.runtime_ms > 0)
               AND sessions.started_at_wall < ?3
               AND (sessions.ended_at_wall IS NULL OR sessions.ended_at_wall > ?2)
               AND NOT EXISTS (SELECT 1 FROM session_events first
                   WHERE first.session_id = sessions.id
                     AND first.event_type = 'added_manually')
               AND COALESCE((SELECT linked_game_id FROM game_links
                       WHERE game_links.game_id = sessions.game_id), sessions.game_id)
                   = COALESCE((SELECT linked_game_id FROM game_links
                       WHERE game_links.game_id = ?4), ?4)"
    ))?;
    let others = stmt
        .query_map(
            params![
                session.device_id,
                format(start),
                format(end),
                session.game_id
            ],
            |row| row.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut spans_of_session = conn.prepare_cached(
        "SELECT span_start, span_end FROM play_spans
             WHERE session_id = ?1 AND span_end > span_start AND active_ms > 0",
    )?;
    let mut stretches = Vec::new();
    for id in others {
        if running.contains(&id) {
            let running = stored_session(conn, &id)?;
            let events = placing_events(conn, &id)?;
            let placed = spans_of(&running, &events, last_point(&running, &events), &[]);
            stretches.extend(
                placed
                    .iter()
                    .filter(|span| span.active_ms > 0 && span.end_ms > span.start_ms)
                    .map(|span| (span.start_ms, span.end_ms)),
            );
            continue;
        }
        // Its active stretches, so a sleep it left out and idle time are no
        // play, as the time between two checkpoints is all of one kind.
        let rows = spans_of_session.query_map([&id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        for row in rows {
            stretches.push(row?);
        }
    }
    Ok(stretches
        .into_iter()
        .map(|(from, to): (i64, i64)| (from.max(start), to.min(end)))
        .filter(|(from, to)| from < to)
        .collect())
}

/// The stretches of `session`, of a game that steps aside, in which a game
/// that does not ran beside it on the same PC, see `aside_stretches`.
fn beside_on_its_device(
    conn: &Connection,
    session: &Session,
    now_ms: i64,
    longest: Option<&mut LongestBeside>,
) -> Result<Vec<(i64, i64)>> {
    let Some(start) = wall_ms(&session.started_at_wall) else {
        return Ok(Vec::new());
    };
    let ends = OpenEnds::of(conn, &session.device_id, now_ms)?;
    let open_end = |id: &str, from: i64| ends.end(conn, id, from);
    let end = match session.ended_at_wall.as_deref().and_then(wall_ms) {
        Some(end) => end,
        None => open_end(&session.id, start)?,
    };
    // A closed session that started before `start` minus the longest one
    // ended before `start`. An empty bound leaves out nothing.
    let earliest = match longest {
        Some(longest) => longest.on(conn, &session.device_id)?.map(|reach| {
            let closed = start.saturating_sub(reach.longest_closed_ms);
            reach.first_open_ms.map_or(closed, |open| open.min(closed))
        }),
        None => None,
    };
    // The PC is left out of the index choice, so the bounds on the start
    // pick the sessions.
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.id, sessions.started_at_wall, sessions.ended_at_wall
             FROM sessions JOIN games ON games.id = sessions.game_id
             WHERE sessions.game_id != ?1 AND NOT ({STEPS_ASIDE})
               AND +sessions.device_id = ?4
               AND (sessions.ended_at_wall IS NULL OR sessions.runtime_ms > 0)
               AND sessions.started_at_wall >= ?5 AND sessions.started_at_wall < ?3
               AND (sessions.ended_at_wall IS NULL OR sessions.ended_at_wall > ?2)
             ORDER BY sessions.started_at_wall"
    ))?;
    let format = |ms: i64| {
        chrono::DateTime::from_timestamp_millis(ms)
            .map_or_else(String::new, integrity::format_timestamp)
    };
    let rows = stmt.query_map(
        params![
            session.game_id,
            format(start),
            format(end),
            session.device_id,
            earliest.map_or_else(String::new, format)
        ],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )?;
    let mut stretches: Vec<(i64, i64)> = Vec::new();
    for row in rows {
        let (other_id, other_start, other_end) = row?;
        let Some(other_start) = wall_ms(&other_start) else {
            continue;
        };
        let other_end = match other_end.as_deref().and_then(wall_ms) {
            Some(end) => end,
            None => open_end(&other_id, other_start)?,
        };
        let (from, to) = (other_start.max(start), other_end.min(end));
        if to <= from {
            continue;
        }
        match stretches.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => stretches.push((from, to)),
        }
    }
    Ok(stretches)
}

/// Where the open sessions of one PC end for the sessions that step aside
/// for them: now while one runs there on this PC, else where it ends as it
/// counts, see `copies::counted_end`, which one another PC left running,
/// one the PC this one took over left running and one a phone's usage read
/// holds open all do.
struct OpenEnds {
    elsewhere: bool,
    left: std::collections::HashSet<String>,
    now_ms: i64,
}

impl OpenEnds {
    fn of(conn: &Connection, device: &str, now_ms: i64) -> Result<Self> {
        let elsewhere = integrity::ledger::this_device().is_ok_and(|me| me != device);
        let left = if elsewhere {
            std::collections::HashSet::new()
        } else {
            integrity::ledger::left_by_takeover(conn, device)?
        };
        Ok(Self {
            elsewhere,
            left,
            now_ms,
        })
    }

    /// Where the open session `session_id`, which started at `start_ms`, ends.
    fn end(&self, conn: &Connection, session_id: &str, start_ms: i64) -> Result<i64> {
        if !self.elsewhere
            && !self.left.contains(session_id)
            && !crate::db::repo::sessions::read_from_usage(conn, session_id)?
        {
            return Ok(self.now_ms);
        }
        Ok(
            crate::tracking::usage::copies::counted_end(conn, session_id)?
                .as_deref()
                .and_then(wall_ms)
                .unwrap_or(start_ms),
        )
    }
}

/// Sessions whose time set aside depends on play on `device` between `from`
/// and `to`: those of games that step aside on that PC, as only those on the
/// same PC step aside, open ones too, and those added by hand on any device,
/// as they step aside for play read on their own too, see
/// `recorded_elsewhere`.
fn aside_sessions_around(
    conn: &Connection,
    from: &str,
    to: &str,
    device: &str,
) -> Result<Vec<String>> {
    // Read from the games that step aside, which are few, through the index
    // of their sessions, so neither the PC nor the times pick a read of every
    // session there.
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.id FROM games CROSS JOIN sessions ON sessions.game_id = games.id
             WHERE {STEPS_ASIDE} AND +sessions.device_id = ?3
               AND sessions.started_at_wall < ?2
               AND (sessions.ended_at_wall IS NULL OR sessions.ended_at_wall > ?1)"
    ))?;
    let rows = stmt.query_map([from, to, device], |row| row.get(0))?;
    let mut ids: Vec<String> = rows.collect::<rusqlite::Result<_>>()?;
    // Sessions added by hand are few, found through their first event.
    let mut by_hand = conn.prepare_cached(
        "SELECT sessions.id FROM session_events first
             JOIN sessions ON sessions.id = first.session_id
             WHERE first.event_type = 'added_manually'
               AND sessions.ended_at_wall IS NOT NULL
               AND sessions.started_at_wall < ?2 AND sessions.ended_at_wall > ?1",
    )?;
    for row in by_hand.query_map([from, to], |row| row.get::<_, String>(0))? {
        let id = row?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Builds again the slices of sessions of games that step aside and ran on
/// `device` at some point between `from` and `to`, after a session there
/// changed.
pub fn rebuild_aside_around(conn: &Connection, from: &str, to: &str, device: &str) -> Result<()> {
    for id in &aside_sessions_around(conn, from, to, device)? {
        rebuild_session(conn, id)?;
    }
    Ok(())
}

/// A session's start, end, game and PC.
type Bounds = (String, Option<String>, String, String);

fn span_of(conn: &Connection, session_id: &str) -> Result<Option<Bounds>> {
    conn.query_row(
        "SELECT started_at_wall, ended_at_wall, game_id, device_id FROM sessions WHERE id = ?1",
        [session_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )
    .optional()
    .map_err(map_db)
}

/// Works out the slices of a session again, and of the sessions that step
/// aside around it, around an open one up to where it ends for them, see
/// `spans_beside_sessions`. One the tracker here runs keeps none, see
/// `place_session`. Games that step aside never set time aside for each
/// other, so a session of one leaves the others as they are.
pub fn rebuild_session_and_around(conn: &Connection, session_id: &str) -> Result<()> {
    rebuild_session(conn, session_id)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    rebuild_aside_around_spans_in(conn, &spans_beside_sessions(conn, &[session_id], now_ms)?)
}

/// Works out, in a merge's transaction, the slices of the sessions `ids` it
/// took in, of the copies of their play beside them, see
/// `usage::copies::cut`, and of the sessions that step aside around all
/// those on the same PC, around open ones up to where they end for them,
/// and around `before`, the spans and PCs where sessions that grew lay
/// before the merge. Sessions it vouched for now, `vouched`, keep their
/// slices, but a copy of phone play among them ranks anew, so it and the
/// copies beside it are worked out again too.
pub fn rebuild_merged_in(
    conn: &Connection,
    ids: &[&str],
    vouched: &[&str],
    before: &[(String, String, String)],
) -> Result<()> {
    let mut around = std::collections::BTreeSet::new();
    for (from, to, device) in before {
        around.extend(aside_sessions_around(conn, from, to, device)?);
    }
    // The copies of phone play among them and beside them weighed at once,
    // each app read once.
    let asked: Vec<String> = ids
        .iter()
        .chain(vouched)
        .map(|id| (*id).to_owned())
        .collect();
    let cuts = copies::cuts_for(conn, Some(&asked))?;
    let mut changed: Vec<&str> = ids.to_vec();
    changed.extend(vouched.iter().copied().filter(|id| cuts.met.contains(*id)));
    changed.extend(cuts.beside.iter().map(String::as_str));
    // Time added by hand counts around play recorded elsewhere, so it is
    // placed once the recorded sessions of the same merge have their spans.
    let mut by_hand = std::collections::HashSet::new();
    for id in ids {
        if added_by_hand(conn, id)? {
            by_hand.insert(*id);
        }
    }
    changed.sort_by_key(|id| by_hand.contains(id));
    let mut longest = LongestBeside::default();
    for id in &changed {
        rebuild_session_with(conn, id, Some(&mut longest), &cuts)?;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    for (start, end, device) in spans_beside_sessions(conn, &changed, now_ms)? {
        around.extend(aside_sessions_around(conn, &start, &end, &device)?);
    }
    let changed: std::collections::HashSet<&str> = changed.into_iter().collect();
    let around: Vec<String> = around
        .into_iter()
        .filter(|id| !changed.contains(id.as_str()))
        .collect();
    let cuts = copies::cuts_for(conn, Some(&around))?;
    for id in &around {
        rebuild_session_with(conn, id, Some(&mut longest), &cuts)?;
    }
    Ok(())
}

/// The clock spans and PCs of the sessions of a game and of the games
/// linked to it, open ones up to where they end for the sessions around
/// them, so the sessions that stepped aside for them can be built again
/// once they are gone. Games that step aside are left out, since those
/// never set time aside for each other.
#[cfg(test)]
pub fn spans_beside(db: &Database, game_id: &str) -> Result<Vec<(String, String, String)>> {
    db.with_conn(|conn| spans_beside_in(conn, game_id))
}

/// `spans_beside` on `conn`, as in a transaction of the caller.
pub(crate) fn spans_beside_in(
    conn: &Connection,
    game_id: &str,
) -> Result<Vec<(String, String, String)>> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut spans = Vec::new();
    for id in crate::db::repo::games::with_linked(conn, game_id)? {
        if steps_aside(conn, &id)? {
            continue;
        }
        for (_, start, end, device) in counted_sessions(conn, &id, now_ms)? {
            spans.push((start, end, device));
        }
    }
    Ok(spans)
}

/// The sessions of the game `game_id` alone, each with its id, start, end
/// and PC, an open one up to where it ends for the sessions around it, see
/// `OpenEnds`.
fn counted_sessions(
    conn: &Connection,
    game_id: &str,
    now_ms: i64,
) -> Result<Vec<(String, String, String, String)>> {
    let rows: Vec<(String, String, Option<String>, String)> = conn
        .prepare_cached(
            "SELECT id, started_at_wall, ended_at_wall, device_id FROM sessions
                 WHERE game_id = ?1",
        )?
        .query_map([game_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut sessions = Vec::with_capacity(rows.len());
    for (id, start, end, device) in rows {
        let end = match end {
            Some(end) => end,
            None => open_end_of(conn, &id, &start, &device, now_ms)?,
        };
        sessions.push((id, start, end, device));
    }
    Ok(sessions)
}

/// Where the open session `id`, which started at `start` on `device`, ends
/// for the sessions around it, see `OpenEnds`.
fn open_end_of(
    conn: &Connection,
    id: &str,
    start: &str,
    device: &str,
    now_ms: i64,
) -> Result<String> {
    let start_ms = wall_ms(start).unwrap_or(now_ms);
    let end_ms = OpenEnds::of(conn, device, now_ms)?.end(conn, id, start_ms)?;
    Ok(DateTime::from_timestamp_millis(end_ms)
        .map_or_else(|| start.to_owned(), integrity::format_timestamp))
}

/// The clock spans and PCs of the sessions among `ids` whose games do not
/// step aside, so the sessions that stepped aside for them there can be
/// built again once they changed. An open session ends where the sessions
/// that step aside for it end it, see `OpenEnds`.
pub fn spans_beside_sessions(
    conn: &Connection,
    ids: &[&str],
    now_ms: i64,
) -> Result<Vec<(String, String, String)>> {
    let mut spans = Vec::new();
    for id in ids {
        let Some((start, end, game_id, device)) = span_of(conn, id)? else {
            continue;
        };
        if steps_aside(conn, &game_id)? {
            continue;
        }
        let end = match end {
            Some(end) => end,
            None => open_end_of(conn, id, &start, &device, now_ms)?,
        };
        spans.push((start, end, device));
    }
    Ok(spans)
}

/// Builds again, once each, the slices of the sessions that step aside
/// around any of `spans`, each a start, an end and a PC.
pub fn rebuild_aside_around_spans(db: &Database, spans: &[(String, String, String)]) -> Result<()> {
    db.with_transaction(|conn| rebuild_aside_around_spans_in(conn, spans))
}

/// `rebuild_aside_around_spans` on `conn`, as in a transaction of the
/// caller.
pub(crate) fn rebuild_aside_around_spans_in(
    conn: &Connection,
    spans: &[(String, String, String)],
) -> Result<()> {
    let mut ids = std::collections::BTreeSet::new();
    for (from, to, device) in spans {
        ids.extend(aside_sessions_around(conn, from, to, device)?);
    }
    for id in &ids {
        rebuild_session(conn, id)?;
    }
    Ok(())
}

/// The copies of phone play of other games beside the sessions of the
/// games `game_ids`, whose cuts change once those go, see
/// `usage::copies::cut`.
pub(crate) fn copies_beside_games(conn: &Connection, game_ids: &[String]) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    let mut stmt = conn.prepare_cached("SELECT id FROM sessions WHERE game_id = ?1")?;
    for game in game_ids {
        for id in stmt.query_map([game], |row| row.get::<_, String>(0))? {
            ids.push(id?);
        }
    }
    Ok(copies::cuts_for(conn, Some(&ids))?
        .beside
        .into_iter()
        .collect())
}

/// Works out the slices of the sessions `ids` again, the copies of phone
/// play among them weighed at once, see `usage::copies::cuts_for`.
pub(crate) fn rebuild_sessions_in(conn: &Connection, ids: &[String]) -> Result<()> {
    let cuts = copies::cuts_for(conn, Some(ids))?;
    let mut longest = LongestBeside::default();
    for id in ids {
        rebuild_session_with(conn, id, Some(&mut longest), &cuts)?;
    }
    Ok(())
}

/// Works out the slices of a session again, and of the copies of its play
/// beside it, whose cuts change with it, see `usage::copies::cut`. One the
/// tracker here runs keeps none, see `place_session`.
pub fn rebuild_session(conn: &Connection, session_id: &str) -> Result<()> {
    let cuts = copies::cuts_for(conn, Some(&[session_id.to_owned()]))?;
    rebuild_session_with(conn, session_id, None, &cuts)?;
    for id in &cuts.beside {
        rebuild_session_with(conn, id, None, &cuts)?;
    }
    Ok(())
}

/// `rebuild_session` of one session, in a batch that may share `longest`,
/// with what the copies of its play leave it in `cuts`.
fn rebuild_session_with(
    conn: &Connection,
    session_id: &str,
    longest: Option<&mut LongestBeside>,
    cuts: &Cuts,
) -> Result<()> {
    clear_session(conn, session_id)?;
    place_session(conn, session_id, longest, cuts.of(session_id))
}

/// Removes the slices and stretches of a session.
fn clear_session(conn: &Connection, session_id: &str) -> Result<()> {
    for statement in [
        "DELETE FROM play_slices WHERE session_id = ?1",
        "DELETE FROM play_spans WHERE session_id = ?1",
    ] {
        conn.prepare_cached(statement)?.execute([session_id])?;
    }
    Ok(())
}

/// Stores the slices and stretches of a session that has none, without the
/// time it yields to copies of its play, `yielded`, see
/// `usage::copies::cut`, which stays in its record but counts nowhere. An
/// open session is stored up to its last event, as no tracker here adds to
/// it, but for one the tracker here runs, which keeps none, as every read
/// places it up to the latest tick, see `sessions::running_here`.
fn place_session(
    conn: &Connection,
    session_id: &str,
    longest: Option<&mut LongestBeside>,
    yielded: &[(i64, i64)],
) -> Result<()> {
    let Some(session) = stored_session(conn, session_id).optional()? else {
        return Ok(());
    };
    if crate::db::repo::sessions::runs_here(conn, &session)? {
        return Ok(());
    }
    let events = placing_events(conn, session_id)?;
    let mut aside = aside_stretches_within(
        conn,
        &session,
        chrono::Utc::now().timestamp_millis(),
        longest,
    )?;
    if !yielded.is_empty() {
        aside.extend_from_slice(yielded);
        aside = join_stretches(aside);
    }
    let until = if session.ended_at_wall.is_none() {
        last_point(&session, &events)
    } else {
        None
    };
    let spans = spans_of(&session, &events, until, &aside);
    let mut insert_span = conn.prepare_cached(
        "INSERT INTO play_spans (session_id, span_start, span_end, runtime_ms, active_ms, idle_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for span in &spans {
        insert_span.execute(params![
            session_id,
            span.start_ms,
            span.end_ms,
            span.runtime_ms,
            span.active_ms,
            span.idle_ms
        ])?;
    }
    let mut insert = conn.prepare_cached(
        "INSERT INTO play_slices (session_id, slice_start, runtime_ms, active_ms, idle_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for slice in slices_from(&spans) {
        insert.execute(params![
            session_id,
            slice.start_ms,
            slice.runtime_ms,
            slice.active_ms,
            slice.idle_ms
        ])?;
    }
    Ok(())
}

/// Builds again the slices that depend on whether `game_id` steps aside:
/// its own sessions and those of the games linked to it, and those of games
/// that step aside around them, open ones up to where they end for those.
pub fn rebuild_for_game(db: &Database, game_id: &str) -> Result<()> {
    db.with_transaction(|conn| rebuild_for_game_in(conn, game_id))
}

/// `rebuild_for_game` on `conn`, as in a transaction of the caller.
pub(crate) fn rebuild_for_game_in(conn: &Connection, game_id: &str) -> Result<()> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    // Time added by hand counts around play recorded elsewhere, so it is
    // placed once the recorded sessions of these games have their spans.
    let (mut spans, mut by_hand) = (Vec::new(), Vec::new());
    for id in crate::db::repo::games::with_linked(conn, game_id)? {
        for session in counted_sessions(conn, &id, now_ms)? {
            if added_by_hand(conn, &session.0)? {
                by_hand.push(session);
            } else {
                spans.push(session);
            }
        }
    }
    spans.append(&mut by_hand);
    // A launcher session around several of them is built once.
    let mut longest = LongestBeside::default();
    let mut around = std::collections::BTreeSet::new();
    for (_, start, end, device) in &spans {
        around.extend(aside_sessions_around(conn, start, end, device)?);
    }
    for (id, ..) in &spans {
        around.remove(id);
    }
    let ids: Vec<String> = spans
        .iter()
        .map(|(id, ..)| id.clone())
        .chain(around)
        .collect();
    // Whether a game steps aside changes no copy's cut.
    let cuts = copies::cuts_for(conn, Some(&ids))?;
    for id in &ids {
        rebuild_session_with(conn, id, Some(&mut longest), &cuts)?;
    }
    Ok(())
}

/// Builds the slices of every session again but those the tracker here
/// runs, see `place_session`. Returns how many sessions it went through.
pub fn rebuild_all(db: &Database) -> Result<usize> {
    db.with_transaction(rebuild_all_in)
}

/// `rebuild_all` on `conn`, as in a transaction of the caller.
pub(crate) fn rebuild_all_in(conn: &Connection) -> Result<usize> {
    conn.execute_batch("DELETE FROM play_slices; DELETE FROM play_spans;")?;
    // Sessions added by hand last, as their time set aside follows where
    // the time of other devices' sessions fell.
    let ids: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT id FROM sessions
             ORDER BY EXISTS(SELECT 1 FROM session_events first
                 WHERE first.session_id = sessions.id
                   AND first.event_type = 'added_manually')",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // The copies of phone play weighed once for all, each app at a time.
    let cuts = copies::cuts_for(conn, None)?;
    let mut longest = LongestBeside::default();
    for id in &ids {
        place_session(conn, id, Some(&mut longest), cuts.of(id))?;
    }
    let built = [
        (PLAY_SLICES_VERSION_SETTING, PLAY_SLICES_VERSION.to_string()),
        (PLAY_SLICES_TRUST_SETTING, cuts.trust.unwrap_or_default()),
    ];
    for (key, value) in built {
        conn.execute(
            "INSERT INTO settings (key, value, updated_at)
             VALUES (?1, ?2, datetime('now'))
             ON CONFLICT(key) DO UPDATE SET value = ?2, updated_at = datetime('now')",
            params![key, value],
        )?;
    }
    Ok(ids.len())
}

/// The look of the upkeep: builds every slice again when they were made
/// another way or are missing, like after an update that counts another
/// way, or when the choice of copies of phone play moved since, as when a
/// ledger broke, a key came to be trusted or this device's keys changed,
/// see `usage::copies::trust_fingerprint`. It runs at a start and each
/// time a write asks for it, see `Database::ask_look`, and one that failed
/// runs again until it succeeds, see `boot::start_upkeep`. Returns how many
/// sessions it went through.
pub fn ensure_current(db: &Database) -> Result<usize> {
    if current(db)? {
        return Ok(0);
    }
    rebuild_all(db)
}

/// Builds every slice again where the stored ones follow the counting of
/// another version, see `PLAY_SLICES_VERSION`, as stored results of
/// another version may leave sessions out, like those left open before
/// version 6. It reads the version in the transaction that builds, and a
/// start runs it before anything reads or writes slices, so no read meets
/// slices of another version. Returns how many sessions it went through, 0
/// where the version is current.
pub fn ensure_version(db: &Database) -> Result<usize> {
    db.with_transaction(|conn| {
        let stored: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [PLAY_SLICES_VERSION_SETTING],
                |row| row.get(0),
            )
            .optional()?;
        if stored.as_deref() == Some(PLAY_SLICES_VERSION.to_string().as_str()) {
            return Ok(0);
        }
        rebuild_all_in(conn)
    })
}

/// Looks for writes of another program since the last look, see
/// `Database::notice_outside_writes`, and asks the upkeep to look at the
/// slices where one wrote, see `ensure_current`.
pub fn notice_outside_writes(db: &Database) -> Result<()> {
    if db.notice_outside_writes()? {
        db.ask_look();
    }
    Ok(())
}

/// `notice_outside_writes` on `conn`, the app's own connection of `db`, as
/// in the transaction of the page that looks.
pub fn notice_outside_writes_in(db: &Database, conn: &Connection) -> Result<()> {
    if db.notice_outside_writes_in(conn)? {
        db.ask_look();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    use crate::test_support::MINUTE;

    fn at(hour: u32, minute: u32, second: u32) -> String {
        format!("2026-10-02T{hour:02}:{minute:02}:{second:02}.000Z")
    }

    fn ms(value: &str) -> i64 {
        wall_ms(value).unwrap()
    }

    fn event(sequence: i64, event_type: &str, wall: &str, payload: &Value) -> SessionEvent {
        SessionEvent {
            id: format!("event-{sequence}"),
            session_id: "session".into(),
            sequence,
            event_type: event_type.into(),
            event_time_wall: wall.into(),
            event_time_monotonic: None,
            payload_json: payload.to_string(),
            hash_prev: None,
            hash_self: None,
            signature: None,
        }
    }

    fn counters(runtime: i64, active: i64, idle: i64) -> Value {
        serde_json::json!({ "runtime_ms": runtime, "active_ms": active, "idle_ms": idle })
    }

    fn session(start: &str, end: Option<&str>, totals: [i64; 3]) -> Session {
        Session {
            id: "session".into(),
            game_id: "game".into(),
            device_id: "device".into(),
            started_at_wall: start.into(),
            ended_at_wall: end.map(Into::into),
            elapsed_monotonic_ms: totals[0],
            active_ms: totals[1],
            idle_ms: totals[2],
            runtime_ms: totals[0],
            integrity_status: "local".into(),
            closed_cleanly: true,
            set_aside_ms: 0,
            set_aside_active_ms: 0,
            set_aside_idle_ms: 0,
            copy_overlap_ms: 0,
            copy_overlap_active_ms: 0,
            copy_overlap_idle_ms: 0,
            copy_overlap_device: None,
            counted_runtime_ms: 0,
            counted_active_ms: 0,
            counted_idle_ms: 0,
            counts_as_play: false,
            recorded_game_id: None,
            still_running_on: None,
            held_on: None,
            left_open_on: None,
            left_by_a_restore: false,
        }
    }

    #[test]
    fn active_and_idle_land_in_the_quarter_hours_they_happened() {
        // Active from 18:10 to 18:20, then idle until 18:40.
        let events = [
            event(1, "started", &at(18, 10, 0), &serde_json::json!({})),
            event(
                2,
                "heartbeat",
                &at(18, 20, 0),
                &counters(10 * MINUTE, 10 * MINUTE, 0),
            ),
            event(
                3,
                "ended",
                &at(18, 40, 0),
                &counters(30 * MINUTE, 10 * MINUTE, 20 * MINUTE),
            ),
        ];
        let slices = slices_of(
            &session(
                &at(18, 10, 0),
                Some(&at(18, 40, 0)),
                [30 * MINUTE, 10 * MINUTE, 20 * MINUTE],
            ),
            &events,
            None,
            &[],
        );

        assert_eq!(
            slices,
            vec![
                Slice {
                    start_ms: ms(&at(18, 0, 0)),
                    runtime_ms: 5 * MINUTE,
                    active_ms: 5 * MINUTE,
                    idle_ms: 0
                },
                Slice {
                    start_ms: ms(&at(18, 15, 0)),
                    runtime_ms: 15 * MINUTE,
                    active_ms: 5 * MINUTE,
                    idle_ms: 10 * MINUTE
                },
                Slice {
                    start_ms: ms(&at(18, 30, 0)),
                    runtime_ms: 10 * MINUTE,
                    active_ms: 0,
                    idle_ms: 10 * MINUTE
                },
            ]
        );
    }

    #[test]
    fn checkpoints_of_one_kind_join_into_one_stretch() {
        // Active from 18:00 to 18:10, then idle until 18:20, a checkpoint
        // every 30 seconds.
        let mut events = vec![event(1, "started", &at(18, 0, 0), &serde_json::json!({}))];
        for step in 1..40_u32 {
            let (minute, second) = (step / 2, step % 2 * 30);
            let elapsed = i64::from(step) * 30_000;
            let active = elapsed.min(10 * MINUTE);
            events.push(event(
                i64::from(step) + 1,
                "heartbeat",
                &at(18, minute, second),
                &counters(elapsed, active, elapsed - active),
            ));
        }
        events.push(event(
            41,
            "ended",
            &at(18, 20, 0),
            &counters(20 * MINUTE, 10 * MINUTE, 10 * MINUTE),
        ));
        let session = session(
            &at(18, 0, 0),
            Some(&at(18, 20, 0)),
            [20 * MINUTE, 10 * MINUTE, 10 * MINUTE],
        );

        let spans = spans_of(&session, &events, None, &[]);
        assert_eq!(
            spans,
            vec![
                Span {
                    start_ms: ms(&at(18, 0, 0)),
                    end_ms: ms(&at(18, 10, 0)),
                    runtime_ms: 10 * MINUTE,
                    active_ms: 10 * MINUTE,
                    idle_ms: 0
                },
                Span {
                    start_ms: ms(&at(18, 10, 0)),
                    end_ms: ms(&at(18, 20, 0)),
                    runtime_ms: 10 * MINUTE,
                    active_ms: 0,
                    idle_ms: 10 * MINUTE
                },
            ]
        );
        assert_eq!(
            sum_of(&slices_from(&spans)),
            [20 * MINUTE, 10 * MINUTE, 10 * MINUTE]
        );
    }

    #[test]
    fn a_record_spanning_years_lands_where_it_ended() {
        // An hour whose end was moved five years on, as a damaged or made
        // up record could have it.
        let end = "2031-10-02T19:00:00.000Z";
        let totals = [60 * MINUTE, 60 * MINUTE, 0];
        let events = [
            event(1, "started", &at(18, 0, 0), &serde_json::json!({})),
            event(2, "ended", end, &counters(totals[0], totals[1], totals[2])),
        ];
        let slices = slices_of(
            &session(&at(18, 0, 0), Some(end), totals),
            &events,
            None,
            &[],
        );
        assert_eq!(slices.len(), 1);
        assert_eq!(slices[0].start_ms, slice_of(ms(end)));
        assert_eq!(sum_of(&slices), totals);

        // Without checkpoints, spread over the whole session, the same.
        let bare = [event(1, "started", &at(18, 0, 0), &serde_json::json!({}))];
        let slices = slices_of(&session(&at(18, 0, 0), Some(end), totals), &bare, None, &[]);
        assert_eq!(slices.len(), 1);
        assert_eq!(sum_of(&slices), totals);
    }

    #[test]
    fn absurd_counters_never_overflow() {
        let events = [
            event(1, "started", &at(18, 0, 0), &serde_json::json!({})),
            event(
                2,
                "heartbeat",
                &at(18, 10, 0),
                &counters(i64::MIN, i64::MIN, 0),
            ),
            event(
                3,
                "heartbeat",
                &at(18, 20, 0),
                &counters(i64::MAX, i64::MAX, i64::MAX),
            ),
            event(4, "ended", &at(18, 30, 0), &counters(i64::MIN, 0, i64::MAX)),
        ];
        for totals in [[i64::MAX; 3], [i64::MIN; 3], [i64::MAX, i64::MIN, 0]] {
            let session = session(&at(18, 0, 0), Some(&at(18, 30, 0)), totals);
            let slices = slices_of(&session, &events, None, &[]);
            assert!(
                sum_of(&slices)
                    .iter()
                    .all(|sum| (0..=SESSION_TIME_MAX_MS).contains(sum))
            );
            let live = LiveCounters {
                runtime_ms: i64::MAX,
                active_ms: i64::MIN,
                idle_ms: i64::MAX,
            };
            slices_of(&session, &events, Some((ms(&at(18, 40, 0)), live)), &[]);
        }
        assert!(counters_at(&events, ms(&at(18, 15, 0))).is_some());
    }

    #[test]
    fn a_sleep_gap_gets_no_time() {
        // Played 18:00 to 18:10, slept until 20:00, played until 20:05.
        let events = [
            event(1, "started", &at(18, 0, 0), &serde_json::json!({})),
            event(
                2,
                "heartbeat",
                &at(18, 10, 0),
                &counters(10 * MINUTE, 10 * MINUTE, 0),
            ),
            event(
                3,
                "tracking_gap",
                &at(20, 0, 0),
                &serde_json::json!({ "wall_gap_ms": 110 * MINUTE }),
            ),
            event(
                4,
                "ended",
                &at(20, 5, 0),
                &counters(15 * MINUTE, 15 * MINUTE, 0),
            ),
        ];
        let slices = slices_of(
            &session(
                &at(18, 0, 0),
                Some(&at(20, 5, 0)),
                [15 * MINUTE, 15 * MINUTE, 0],
            ),
            &events,
            None,
            &[],
        );

        assert_eq!(
            slices,
            vec![
                Slice {
                    start_ms: ms(&at(18, 0, 0)),
                    runtime_ms: 10 * MINUTE,
                    active_ms: 10 * MINUTE,
                    idle_ms: 0
                },
                Slice {
                    start_ms: ms(&at(20, 0, 0)),
                    runtime_ms: 5 * MINUTE,
                    active_ms: 5 * MINUTE,
                    idle_ms: 0
                },
            ]
        );
    }

    #[test]
    fn clock_set_back_keeps_earlier_play() {
        // Played 20:00 to 20:30, the clock set an hour back in a pause, then
        // played from 19:32 to 19:50 on it.
        let events = [
            event(1, "started", &at(20, 0, 0), &serde_json::json!({})),
            event(
                2,
                "heartbeat",
                &at(20, 30, 0),
                &counters(30 * MINUTE, 30 * MINUTE, 0),
            ),
            event(
                3,
                "tracking_gap",
                &at(19, 32, 0),
                &serde_json::json!({ "wall_gap_ms": 2 * MINUTE }),
            ),
            event(
                4,
                "ended",
                &at(19, 50, 0),
                &counters(48 * MINUTE, 48 * MINUTE, 0),
            ),
        ];
        let totals = [48 * MINUTE, 48 * MINUTE, 0];
        let session = session(&at(20, 0, 0), Some(&at(19, 50, 0)), totals);
        let spans = spans_of(&session, &events, None, &[]);
        let placed: Vec<(i64, i64, i64)> = spans
            .iter()
            .map(|span| (span.start_ms, span.end_ms, span.runtime_ms))
            .collect();
        assert_eq!(
            placed,
            [
                (ms(&at(20, 0, 0)), ms(&at(20, 30, 0)), 30 * MINUTE),
                (ms(&at(19, 32, 0)), ms(&at(19, 50, 0)), 18 * MINUTE),
            ]
        );
    }

    #[test]
    fn a_corrected_session_ends_where_the_correction_says() {
        // Ran 18:00 to 20:00, corrected to end at 19:00 with an hour.
        let events = [
            event(1, "started", &at(18, 0, 0), &serde_json::json!({})),
            event(
                2,
                "heartbeat",
                &at(19, 0, 0),
                &counters(60 * MINUTE, 60 * MINUTE, 0),
            ),
            event(
                3,
                "ended",
                &at(20, 0, 0),
                &counters(120 * MINUTE, 60 * MINUTE, 60 * MINUTE),
            ),
            event(
                4,
                "corrected",
                &at(21, 0, 0),
                &counters(60 * MINUTE, 60 * MINUTE, 0),
            ),
        ];
        let slices = slices_of(
            &session(
                &at(18, 0, 0),
                Some(&at(19, 0, 0)),
                [60 * MINUTE, 60 * MINUTE, 0],
            ),
            &events,
            None,
            &[],
        );

        assert_eq!(sum_of(&slices), [60 * MINUTE, 60 * MINUTE, 0]);
        assert!(
            slices
                .iter()
                .all(|slice| slice.start_ms < ms(&at(19, 0, 0)))
        );
    }

    #[test]
    fn a_trimmed_session_added_by_hand_still_steps_aside() {
        // Added from 18:00 to 21:00, trimmed to 20:30, a game beside it
        // from 19:00 to 20:00.
        let events = [event(
            1,
            "added_manually",
            &at(21, 5, 0),
            &serde_json::json!({
                "started_at_wall": at(18, 0, 0),
                "ended_at_wall": at(21, 0, 0),
                "runtime_ms": 180 * MINUTE,
                "active_ms": 180 * MINUTE,
                "idle_ms": 0,
            }),
        )];
        let trimmed = session(
            &at(18, 0, 0),
            Some(&at(20, 30, 0)),
            [150 * MINUTE, 150 * MINUTE, 0],
        );
        let aside = [(ms(&at(19, 0, 0)), ms(&at(20, 0, 0)))];

        let slices = slices_of(&trimmed, &events, None, &aside);
        assert_eq!(sum_of(&slices), [90 * MINUTE, 90 * MINUTE, 0]);
        assert!(slices.iter().all(|slice| {
            slice.start_ms < ms(&at(19, 0, 0)) || slice.start_ms >= ms(&at(20, 0, 0))
        }));
    }

    #[test]
    fn a_session_trimmed_between_checkpoints_keeps_its_time_where_it_fell() {
        // Active from 18:00 to 19:00, then idle until 20:00, trimmed to 19:30.
        let events = [
            event(1, "started", &at(18, 0, 0), &serde_json::json!({})),
            event(
                2,
                "heartbeat",
                &at(19, 0, 0),
                &counters(60 * MINUTE, 60 * MINUTE, 0),
            ),
            event(
                3,
                "ended",
                &at(20, 0, 0),
                &counters(120 * MINUTE, 60 * MINUTE, 60 * MINUTE),
            ),
            event(
                4,
                "corrected",
                &at(21, 0, 0),
                &counters(90 * MINUTE, 60 * MINUTE, 30 * MINUTE),
            ),
        ];
        let trimmed = session(
            &at(18, 0, 0),
            Some(&at(19, 30, 0)),
            [90 * MINUTE, 60 * MINUTE, 30 * MINUTE],
        );

        let spans = spans_of(&trimmed, &events, None, &[]);
        assert_eq!(
            spans.last(),
            Some(&Span {
                start_ms: ms(&at(19, 0, 0)),
                end_ms: ms(&at(19, 30, 0)),
                runtime_ms: 30 * MINUTE,
                active_ms: 0,
                idle_ms: 30 * MINUTE
            })
        );
        assert_eq!(
            sum_of(&slices_from(&spans)),
            [90 * MINUTE, 60 * MINUTE, 30 * MINUTE]
        );
    }

    #[test]
    fn a_session_added_by_hand_spreads_evenly() {
        let events = [event(
            1,
            "added_manually",
            &at(21, 0, 0),
            &serde_json::json!({
                "started_at_wall": at(19, 0, 0),
                "ended_at_wall": at(20, 0, 0),
                "runtime_ms": 60 * MINUTE,
                "active_ms": 60 * MINUTE,
                "idle_ms": 0,
            }),
        )];
        let slices = slices_of(
            &session(
                &at(19, 0, 0),
                Some(&at(20, 0, 0)),
                [60 * MINUTE, 60 * MINUTE, 0],
            ),
            &events,
            None,
            &[],
        );

        assert_eq!(slices.len(), 4);
        assert!(slices.iter().all(|slice| slice.runtime_ms == 15 * MINUTE));
    }

    #[test]
    fn a_running_session_places_time_up_to_the_latest_tick() {
        let events = [
            event(1, "started", &at(18, 0, 0), &serde_json::json!({})),
            event(
                2,
                "heartbeat",
                &at(18, 10, 0),
                &counters(10 * MINUTE, 10 * MINUTE, 0),
            ),
        ];
        let live = LiveCounters {
            runtime_ms: 20 * MINUTE,
            active_ms: 15 * MINUTE,
            idle_ms: 5 * MINUTE,
        };
        let slices = slices_of(
            &session(&at(18, 0, 0), None, [10 * MINUTE, 10 * MINUTE, 0]),
            &events,
            Some((ms(&at(18, 20, 0)), live)),
            &[],
        );

        assert_eq!(sum_of(&slices), [20 * MINUTE, 15 * MINUTE, 5 * MINUTE]);
        assert_eq!(slices.last().unwrap().start_ms, ms(&at(18, 15, 0)));
    }

    #[test]
    fn rounding_keeps_the_totals_exact() {
        // A minute of runtime over three quarter hours does not divide evenly.
        let events = [
            event(1, "started", &at(18, 10, 0), &serde_json::json!({})),
            event(2, "ended", &at(18, 40, 0), &counters(60_001, 60_001, 0)),
        ];
        let slices = slices_of(
            &session(&at(18, 10, 0), Some(&at(18, 40, 0)), [60_001, 60_001, 0]),
            &events,
            None,
            &[],
        );

        assert_eq!(sum_of(&slices), [60_001, 60_001, 0]);
    }

    #[test]
    fn ending_a_session_stores_its_slices_and_a_new_version_rebuilds_them() {
        use crate::db::models::CreateGame;
        use crate::db::repo::{devices, games, sessions, settings};

        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Slice Game".into(),
                executable_path: Some("game.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let session = sessions::create_session(&db, &game.id, "device").unwrap();
        sessions::end_session(&db, &session.id, 90_000, 60_000, 30_000, "local").unwrap();
        let stored = |db: &Database| -> (i64, i64) {
            db.with_conn(|conn| {
                conn.query_row(
                    "SELECT COUNT(*), COALESCE(SUM(runtime_ms), 0) FROM play_slices",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(map_db)
            })
            .unwrap()
        };
        let stored_spans = |db: &Database| -> i64 {
            db.with_conn(|conn| {
                conn.query_row(
                    "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_spans",
                    [],
                    |row| row.get(0),
                )
                .map_err(map_db)
            })
            .unwrap()
        };
        assert_eq!(stored(&db).1, 90_000);
        assert_eq!(stored_spans(&db), 90_000);

        db.with_conn(|conn| {
            conn.execute_batch("DELETE FROM play_slices; DELETE FROM play_spans;")
                .map_err(map_db)
        })
        .unwrap();
        settings::set_setting(&db, PLAY_SLICES_VERSION_SETTING, "0").unwrap();
        assert_eq!(ensure_current(&db).unwrap(), 1);
        assert_eq!(stored(&db).1, 90_000);
        assert_eq!(stored_spans(&db), 90_000);
        // Current now, so the next start does nothing.
        assert_eq!(ensure_current(&db).unwrap(), 0);
    }

    #[test]
    fn failed_look_builds_next_time() {
        use crate::db::repo::settings;
        use crate::playtime::testing::{database, game, played};

        let db = database();
        let one = game(&db, "One");
        played(&db, &one, "2026-10-01T18:00:00Z", 30);
        ensure_current(&db).unwrap();
        // As after a write that moved what the slices follow.
        settings::set_setting(&db, PLAY_SLICES_VERSION_SETTING, "0").unwrap();
        // As when the disk is full.
        let failing = |on: bool| {
            db.with_conn(|conn| {
                conn.execute_batch(if on {
                    "CREATE TEMP TRIGGER full BEFORE INSERT ON play_slices
                     BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
                } else {
                    "DROP TRIGGER full;"
                })
                .map_err(map_db)
            })
            .unwrap();
        };
        failing(true);
        assert!(ensure_current(&db).is_err());
        failing(false);
        // The slices stay as they were, and the look is still owed.
        let kept: i64 = db
            .with_conn(|conn| {
                conn.query_row("SELECT SUM(runtime_ms) FROM play_slices", [], |row| {
                    row.get(0)
                })
                .map_err(map_db)
            })
            .unwrap();
        assert_eq!(kept, 30 * MINUTE);
        assert_eq!(ensure_current(&db).unwrap(), 1);
        assert_eq!(ensure_current(&db).unwrap(), 0);
    }

    #[test]
    fn slices_of_version_3_build_again() {
        use crate::db::repo::settings;
        use crate::playtime::testing::{database, game, played};

        let db = database();
        let one = game(&db, "One");
        played(&db, &one, "2026-10-01T18:00:00Z", 30);
        ensure_current(&db).unwrap();
        // Version 3 dropped play from before a clock set back.
        settings::set_setting(&db, PLAY_SLICES_VERSION_SETTING, "3").unwrap();
        assert_eq!(ensure_current(&db).unwrap(), 1);
    }

    #[test]
    fn held_read_spans_beside() {
        use crate::integrity::ledger;
        use crate::playtime::testing::{database, game};

        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        let drift = game(&db, "Drift");
        // Held open by a read of this device's usage history, its last event at 17:30.
        let held = uuid::Uuid::new_v4().to_string();
        db.with_transaction(|conn| {
            conn.execute(
                "INSERT INTO sessions (id, game_id, device_id, started_at_wall)
                     VALUES (?1, ?2, 'device', '2026-10-02T16:30:00.000Z')",
                params![held, drift],
            )?;
            let payload = serde_json::json!({ "game_id": drift, "device_id": "device", "source": USAGE_SOURCE });
            integrity::append_session_event(
                conn,
                &held,
                "started",
                "2026-10-02T16:30:00.000Z",
                Some(0),
                &payload.to_string(),
            )?;
            integrity::append_session_event(
                conn,
                &held,
                "heartbeat",
                "2026-10-02T17:30:00.000Z",
                Some(60 * MINUTE),
                &counters(60 * MINUTE, 60 * MINUTE, 0).to_string(),
            )
        })
        .unwrap();

        let now = crate::playtime::testing::utc("2026-10-03T12:00:00Z").timestamp_millis();
        let spans = db
            .with_conn(|conn| spans_beside_sessions(conn, &[held.as_str()], now))
            .unwrap();
        assert_eq!(spans[0].1, "2026-10-02T17:30:00.000Z");
        ledger::act_as(None);
    }

    #[test]
    fn open_session_rebuilds_around() {
        use crate::db::repo::sessions;
        use crate::integrity::ledger;
        use crate::playtime::testing::{Mark, database, game, recorded, utc};

        type Rebuild = fn(&Connection, &str) -> Result<()>;
        let rebuilds: [(&str, Rebuild); 2] = [
            ("merge", |conn, id| rebuild_merged_in(conn, &[id], &[], &[])),
            ("read", rebuild_session_and_around),
        ];
        for (name, rebuild) in rebuilds {
            let db = database();
            ledger::act_as(Some(&ledger::test_pc("device")));
            let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
            crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
            let launcher = recorded(
                &db,
                &client,
                "laptop",
                "2026-10-02T17:10:00Z",
                &[Mark::Check(30, 30, 30)],
            );
            // Then a session the laptop left open comes in, its last event at 17:30.
            let open = sessions::create_session_at(
                &db,
                &match_game,
                "laptop",
                utc("2026-10-02T16:30:00Z"),
            )
            .unwrap();
            let counted = || {
                db.with_conn(|conn| {
                    conn.query_row(
                        "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices
                             WHERE session_id = ?1",
                        [&launcher],
                        |row| row.get::<_, i64>(0),
                    )
                    .map_err(map_db)
                })
                .unwrap()
            };
            db.with_transaction(|conn| {
                integrity::append_session_event(
                    conn,
                    &open.id,
                    "heartbeat",
                    "2026-10-02T17:30:00.000Z",
                    Some(60 * MINUTE),
                    &counters(60 * MINUTE, 60 * MINUTE, 0).to_string(),
                )?;
                conn.execute(
                    "UPDATE sessions SET runtime_ms = ?1, active_ms = ?1 WHERE id = ?2",
                    params![60 * MINUTE, open.id],
                )?;
                Ok(())
            })
            .unwrap();
            assert_eq!(counted(), 30 * MINUTE, "{name}");

            db.with_transaction(|conn| rebuild(conn, &open.id)).unwrap();
            assert_eq!(counted(), 10 * MINUTE, "{name}");
            ledger::act_as(None);
        }
    }

    #[test]
    fn open_game_spans_end_where_counted() {
        use crate::db::repo::sessions;
        use crate::integrity::ledger;
        use crate::playtime::testing::{database, game, utc};

        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        let match_game = game(&db, "Match");
        let open =
            sessions::create_session_at(&db, &match_game, "laptop", utc("2026-10-02T16:30:00Z"))
                .unwrap();
        db.with_conn(|conn| {
            integrity::append_session_event(
                conn,
                &open.id,
                "heartbeat",
                "2026-10-02T17:30:00.000Z",
                Some(60 * MINUTE),
                &counters(60 * MINUTE, 60 * MINUTE, 0).to_string(),
            )
        })
        .unwrap();
        // Up to its last event, not to now, as no tracker here runs it.
        let spans = db
            .with_conn(|conn| spans_beside_in(conn, &match_game))
            .unwrap();
        assert_eq!(
            spans,
            [(
                "2026-10-02T16:30:00.000Z".to_owned(),
                "2026-10-02T17:30:00.000Z".to_owned(),
                "laptop".to_owned()
            )]
        );
        ledger::act_as(None);
    }

    #[test]
    fn open_session_spans_beside() {
        use crate::db::repo::sessions;
        use crate::integrity::ledger;
        use crate::playtime::testing::{Mark, database, game, recorded, utc};

        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
        // Left open on the laptop, its last event at 17:30.
        let open =
            sessions::create_session_at(&db, &match_game, "laptop", utc("2026-10-02T16:30:00Z"))
                .unwrap();
        db.with_conn(|conn| {
            integrity::append_session_event(
                conn,
                &open.id,
                "heartbeat",
                "2026-10-02T17:30:00.000Z",
                Some(60 * MINUTE),
                &counters(60 * MINUTE, 60 * MINUTE, 0).to_string(),
            )?;
            conn.execute(
                "UPDATE sessions SET runtime_ms = ?1, active_ms = ?1 WHERE id = ?2",
                params![60 * MINUTE, open.id],
            )?;
            Ok(())
        })
        .unwrap();
        // The launcher on the laptop from 17:10 to 17:40 stepped aside up to 17:30.
        let launcher = recorded(
            &db,
            &client,
            "laptop",
            "2026-10-02T17:10:00Z",
            &[Mark::Check(30, 30, 30)],
        );
        let counted = |db: &Database| {
            db.with_conn(|conn| {
                conn.query_row(
                    "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices WHERE session_id = ?1",
                    [&launcher],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(map_db)
            })
            .unwrap()
        };
        assert_eq!(counted(&db), 10 * MINUTE);

        let now = utc("2026-10-03T12:00:00Z").timestamp_millis();
        let before = db
            .with_conn(|conn| spans_beside_sessions(conn, &[open.id.as_str()], now))
            .unwrap();
        assert_eq!(
            before,
            [(
                "2026-10-02T16:30:00.000Z".to_owned(),
                "2026-10-02T17:30:00.000Z".to_owned(),
                "laptop".to_owned()
            )]
        );
        // A merge brings its end at 17:00, so the launcher counts in full.
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET ended_at_wall = '2026-10-02T17:00:00.000Z', runtime_ms = ?1,
                     active_ms = ?1 WHERE id = ?2",
                params![30 * MINUTE, open.id],
            )?;
            Ok(())
        })
        .unwrap();
        rebuild_aside_around_spans(&db, &before).unwrap();
        assert_eq!(counted(&db), 30 * MINUTE);
        ledger::act_as(None);
    }

    #[test]
    fn metadata_that_is_no_json_does_not_stop_a_session_from_ending() {
        use crate::db::models::CreateGame;
        use crate::db::repo::{devices, games, sessions};

        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Damaged".into(),
                executable_path: Some("damaged.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET metadata_json = 'not json' WHERE id = ?1",
                [&game.id],
            )
            .map_err(map_db)
        })
        .unwrap();
        let session = sessions::create_session(&db, &game.id, "device").unwrap();
        sessions::end_session(&db, &session.id, 60_000, 60_000, 0, "local").unwrap();
        assert!(!db.with_conn(|conn| steps_aside(conn, &game.id)).unwrap());
    }

    #[test]
    fn counters_at_a_moment_come_from_the_points_around_it() {
        let events = [
            event(1, "started", &at(18, 0, 0), &serde_json::json!({})),
            event(
                2,
                "heartbeat",
                &at(18, 30, 0),
                &counters(30 * MINUTE, 30 * MINUTE, 0),
            ),
            event(
                3,
                "heartbeat",
                &at(19, 0, 0),
                &counters(60 * MINUTE, 30 * MINUTE, 30 * MINUTE),
            ),
            event(
                4,
                "tracking_gap",
                &at(21, 0, 0),
                &serde_json::json!({ "wall_gap_ms": 120 * MINUTE }),
            ),
            event(
                5,
                "ended",
                &at(21, 30, 0),
                &counters(90 * MINUTE, 30 * MINUTE, 60 * MINUTE),
            ),
        ];
        assert_eq!(
            counters_at(&events, ms(&at(18, 15, 0))),
            Some([15 * MINUTE, 15 * MINUTE, 0])
        );
        assert_eq!(
            counters_at(&events, ms(&at(18, 45, 0))),
            Some([45 * MINUTE, 30 * MINUTE, 15 * MINUTE])
        );
        // Asleep from 19:00 to 21:00, so nothing grew in between.
        assert_eq!(
            counters_at(&events, ms(&at(20, 0, 0))),
            Some([60 * MINUTE, 30 * MINUTE, 30 * MINUTE])
        );
        assert_eq!(counters_at(&events, ms(&at(17, 0, 0))), None);
        // Without checkpoints nothing tells where the time fell.
        assert_eq!(
            counters_at(&[events[0].clone(), events[4].clone()], ms(&at(18, 15, 0))),
            None
        );
    }

    #[test]
    fn by_hand_after_linked_play() {
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        use crate::playtime::testing::{Mark, database, game, recorded};

        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        let (here, there, other) = (game(&db, "Here"), game(&db, "There"), game(&db, "Other"));
        // On the laptop, There steps aside by its own switch for Other.
        crate::db::repo::games::set_steps_aside(&db, &there, true).unwrap();
        recorded(
            &db,
            &other,
            "laptop",
            "2026-10-02T16:00:00Z",
            &[Mark::Check(60, 60, 60)],
        );
        recorded(
            &db,
            &there,
            "laptop",
            "2026-10-02T16:00:00Z",
            &[Mark::Check(60, 60, 60)],
        );
        let added = corrections::add_manual_session(
            &db,
            &here,
            "device",
            "2026-10-02T16:00:00.000Z",
            60 * MINUTE,
            "On the laptop",
            None,
        )
        .unwrap()
        .id;
        let counted = || {
            db.with_conn(|conn| {
                conn.query_row(
                    "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices WHERE session_id = ?1",
                    [&added],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(map_db)
            })
            .unwrap()
        };
        assert_eq!(counted(), 60 * MINUTE);

        // Linked to Here, There takes its switch, so its play counts and the
        // time added by hand steps back from it.
        crate::library::link_game(&db, &there, Some(&here)).unwrap();
        assert_eq!(counted(), 0);
        rebuild_all(&db).unwrap();
        assert_eq!(counted(), 0);
        ledger::act_as(None);
    }

    #[test]
    fn by_hand_beside_running_idle_counts() {
        use crate::db::repo::corrections;
        use crate::db::repo::sessions::{self, Checkpoint};
        use crate::integrity::ledger;
        use crate::playtime::testing::{database, game, utc};

        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        let one = game(&db, "One");
        // The laptop's hour of One from 18:00, added by hand there.
        let added = corrections::add_manual_session(
            &db,
            &one,
            "laptop",
            "2026-10-02T18:00:00.000Z",
            60 * MINUTE,
            "On the laptop",
            None,
        )
        .unwrap()
        .id;
        // This PC runs One from 18:00, active for 20 minutes, then idle.
        let start = utc("2026-10-02T18:00:00Z");
        let running = sessions::create_session_at(&db, &one, "device", start).unwrap();
        for (minutes, active) in [(20, 20), (60, 20)] {
            let checkpoint = Checkpoint {
                runtime_ms: minutes * MINUTE,
                active_ms: active * MINUTE,
                idle_ms: (minutes - active) * MINUTE,
                wall_elapsed_ms: minutes * MINUTE,
                drift_ms: 0,
            };
            let at = start + chrono::TimeDelta::minutes(minutes);
            sessions::record_checkpoint(&db, &running.id, &checkpoint, "local", at).unwrap();
        }
        // Built again while it runs, as a merge that brings it does.
        rebuild_all(&db).unwrap();
        let counted: i64 = db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices WHERE session_id = ?1",
                    [&added],
                    |row| row.get(0),
                )
                .map_err(map_db)
            })
            .unwrap();
        // It steps back only where the game here was active.
        assert_eq!(counted, 40 * MINUTE);
        ledger::act_as(None);
    }

    #[test]
    fn a_discarded_session_has_no_slices() {
        let events = [
            event(1, "started", &at(18, 0, 0), &serde_json::json!({})),
            event(
                2,
                "ended",
                &at(19, 0, 0),
                &counters(60 * MINUTE, 60 * MINUTE, 0),
            ),
            event(3, "corrected", &at(20, 0, 0), &counters(0, 0, 0)),
        ];
        let discarded = session(&at(18, 0, 0), Some(&at(18, 0, 0)), [0, 0, 0]);
        assert!(slices_of(&discarded, &events, None, &[]).is_empty());
    }
}
