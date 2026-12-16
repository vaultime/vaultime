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
//! they cover, so the two always agree. Each stretch of a PC session also
//! keeps where it lay on the PC's own timeline, so what compares the play
//! of two sessions of one start of the PC goes by when they really ran.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use chrono::DateTime;
use rusqlite::{Connection, OptionalExtension, params};

use crate::constants::{
    BOOT_KEY_BYTES, CLOCK_DRIFT_PPM, PER_MILLION, PLACE_MAX_MS, PLAY_SLICE_MS,
    PLAY_SLICES_TRUST_SETTING, PLAY_SLICES_VERSION, PLAY_SLICES_VERSION_SETTING,
    SAME_START_SLACK_MS, SESSION_SPREAD_MAX_MS, SESSION_TIME_MAX_MS,
    SPAN_JOIN_MAX_DENSITY_GAP_PER_MILLE,
};
use crate::db::connection::Database;
use crate::db::models::{Session, SessionEvent};
use crate::db::repo::map_db;
use crate::db::repo::sessions::stored_session;
use crate::error::Result;
use crate::integrity;
use crate::playtime::extent;
use crate::tracking::live::LiveCounters;
use crate::tracking::timeline::{self, Place};
use crate::tracking::usage::READ_START;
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
    /// The clock jumped from the point before to this one, a step of it.
    skipped: bool,
    /// Where it lies on its PC's timeline, see `place_of`. None where the
    /// record does not tell.
    place: Option<OnTimeline>,
    /// The steps of the clock the session noted up to here, in all, the
    /// sum `check_clock_steps` checks, which tells apart the times a moment
    /// the clock showed twice, see `cut_index_at`. The stretch from here to
    /// the next point lies at it, so a pause holds the offset before a step
    /// inside it.
    offset_ms: i64,
}

impl Point {
    fn at(wall_ms: i64, counters: [i64; MEASURES]) -> Self {
        Self {
            wall_ms,
            counters,
            skipped: false,
            place: None,
            offset_ms: 0,
        }
    }

    /// The point at `wall_ms` with `counters` that follows `before`, at
    /// `place` where its event names one, as every checkpoint does, else as
    /// far on from `before` as the clock moved since. A session notes every
    /// step of the clock and every pause with its own place, so in between
    /// the clock runs with the time that passes, sleep too, but for steps
    /// too small to note, which add up to no more than a checkpoint's worth
    /// of drift, while the runtime leaves out a short sleep and counts a
    /// jump of the monotonic clock.
    fn after(
        before: Option<&Self>,
        wall_ms: i64,
        counters: [i64; MEASURES],
        place: Option<OnTimeline>,
    ) -> Self {
        Self {
            place: place.or_else(|| before.and_then(|before| before.place_at(wall_ms))),
            offset_ms: before.map_or(0, |before| before.offset_ms),
            ..Self::at(wall_ms, counters)
        }
    }

    /// Where the moment `wall_ms` of the clock lies on the timeline from here.
    fn place_at(&self, wall_ms: i64) -> Option<OnTimeline> {
        let grown = wall_ms.saturating_sub(self.wall_ms).max(0);
        let place = self.place?;
        Some(OnTimeline {
            ms: place
                .ms
                .checked_add(grown)
                .filter(|ms| *ms <= PLACE_MAX_MS)?,
            ..place
        })
    }
}

/// Where a moment lies on its PC's timeline, see `timeline::Place`: the
/// keys of the start of the PC and of the machine it ran on, as numbers,
/// and the milliseconds since that start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OnTimeline {
    boot: i64,
    machine: i64,
    ms: i64,
}

/// Where the event with `payload` lies on its PC's timeline. None without
/// a place that reads, as one past `PLACE_MAX_MS` or without its machine.
fn place_of(payload: &str) -> Option<OnTimeline> {
    #[derive(serde::Deserialize)]
    struct Placed {
        place: Option<Place>,
    }
    let place = serde_json::from_str::<Placed>(payload).ok()?.place?;
    let key = |hex: &str| -> Option<i64> {
        let bytes: [u8; BOOT_KEY_BYTES] = crate::hex::decode(hex)?.try_into().ok()?;
        Some(i64::from_be_bytes(bytes))
    };
    let (boot, machine) = (key(&place.boot)?, key(&place.machine)?);
    (0..=PLACE_MAX_MS)
        .contains(&place.ms)
        .then_some(OnTimeline {
            boot,
            machine,
            ms: place.ms,
        })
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
    /// The size of a noted step of the clock.
    step_ms: Option<i64>,
    /// The size of a step of the clock inside a pause.
    clock_step_ms: Option<i64>,
    /// The clock offset a correction's new end lies at, see `Point`.
    ended_at_offset_ms: Option<i64>,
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
/// written. A tracking gap and a step of the clock are points where the
/// counters stood still, so the time after a sleep stays after it and the
/// time after a step lies on the clock that showed it. A correction is left
/// out, `record_points` cuts the points where it ended the session.
fn points(events: &[impl TimedEvent]) -> Vec<Point> {
    let mut points = Vec::new();
    for event in events {
        let payload: Placing = serde_json::from_str(event.payload_json()).unwrap_or_default();
        let at = wall_ms(event.event_time_wall());
        let counters = payload.counters();
        match event.event_type() {
            "started" => points.extend(at.map(|wall_ms| Point {
                place: place_of(event.payload_json()),
                ..Point::at(wall_ms, [0; MEASURES])
            })),
            "heartbeat" => {
                if let (Some(wall_ms), Some(counters)) = (at, counters) {
                    let place = place_of(event.payload_json());
                    points.push(Point::after(points.last(), wall_ms, counters, place));
                }
            }
            "ended" => {
                if let (Some(wall_ms), Some(counters)) = (at, counters) {
                    end_at(&mut points, wall_ms, counters);
                }
            }
            "tracking_gap" | "clock_step" => {
                if let (Some(wall_ms), Some(last)) = (at, points.last()) {
                    let skipped = event.event_type() == "clock_step";
                    // A pause moves the timeline by as long as it lasted,
                    // which only its own place tells. A step lies at the
                    // last tick before it.
                    let place = place_of(event.payload_json());
                    let step = if skipped {
                        payload.step_ms
                    } else {
                        payload.clock_step_ms
                    };
                    points.push(Point {
                        skipped,
                        place: if skipped { place.or(last.place) } else { place },
                        offset_ms: last.offset_ms.saturating_add(step.unwrap_or(0)),
                        ..Point::at(wall_ms, last.counters)
                    });
                }
            }
            "recovered" => {
                if let (Some(wall_ms), Some(counters)) = (
                    payload.ended_at_wall.as_deref().and_then(wall_ms).or(at),
                    counters,
                ) {
                    end_at(&mut points, wall_ms, counters);
                }
            }
            "added_manually" => {
                if let (Some(start), Some(end), Some(counters)) = (
                    payload.started_at_wall.as_deref().and_then(wall_ms),
                    payload.ended_at_wall.as_deref().and_then(wall_ms),
                    counters,
                ) {
                    points.push(Point::at(start, [0; MEASURES]));
                    points.push(Point::at(end, counters));
                }
            }
            _ => {}
        }
    }
    points
}

/// Ends the record `points` at `wall_ms` with `counters`. An end before its
/// last point, as of a recovery capped where the ledger last vouched for the
/// session, with checkpoints past it, cuts it at the last time the clock
/// showed that end with no more runtime than the end's, see `cut_index_until`,
/// with the counters there, which the session's totals scale.
fn end_at(points: &mut Vec<Point>, wall_ms: i64, counters: [i64; MEASURES]) {
    if points
        .last()
        .is_some_and(|last| wall_ms < last.wall_ms || counters[0] < last.counters[0])
        && let Some((index, at)) = cut_index_until(points, wall_ms, counters[0])
    {
        points.truncate(index + 1);
        if points[index].wall_ms != wall_ms {
            points.push(Point::after(points.get(index), wall_ms, at, None));
        }
        return;
    }
    points.push(Point::after(points.last(), wall_ms, counters, None));
}

/// Where the clock of the record `points` showed `wall_ms` for the last
/// time: the index of the point it follows and the counters then, between
/// two points at its share of the way. The clock moves back only at a step,
/// between two points, so a moment it showed twice lies between two pairs
/// of them. None when the clock never showed it there, also where it jumped
/// ahead past it.
fn cut_index(points: &[Point], wall_ms: i64) -> Option<(usize, [i64; MEASURES])> {
    showings(points, wall_ms).next()
}

/// `cut_index` at the time the clock showed `wall_ms` with the offset
/// `offset_ms`, see `Point`, which names one of the times a moment the
/// clock showed twice, without one the last time. None where it never
/// showed it at that offset.
fn cut_index_at(
    points: &[Point],
    wall_ms: i64,
    offset_ms: Option<i64>,
) -> Option<(usize, [i64; MEASURES])> {
    let Some(offset) = offset_ms else {
        return cut_index(points, wall_ms);
    };
    showings(points, wall_ms).find(|(index, _)| points[*index].offset_ms == offset)
}

/// Each time the clock of the record `points` showed `wall_ms`, the latest
/// first, as `cut_index` reads it.
fn showings(points: &[Point], wall_ms: i64) -> impl Iterator<Item = (usize, [i64; MEASURES])> + '_ {
    let last = points.len().checked_sub(1);
    let at_last = last
        .filter(|last| points[*last].wall_ms == wall_ms)
        .map(|last| (last, points[last].counters));
    let pairs = (0..last.unwrap_or(0)).rev().filter_map(move |index| {
        let (from, to) = (points[index], points[index + 1]);
        (!to.skipped && from.wall_ms <= wall_ms && wall_ms <= to.wall_ms).then(|| {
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
            (index, counters)
        })
    });
    at_last.into_iter().chain(pairs)
}

/// `cut_index` among the times the clock showed `wall_ms` at which the runtime
/// had not passed `runtime_ms`, so an end the runtime reached before a later
/// step back showed its time again cuts where it was reached. The last time
/// the clock showed it where none qualifies.
fn cut_index_until(
    points: &[Point],
    wall_ms: i64,
    runtime_ms: i64,
) -> Option<(usize, [i64; MEASURES])> {
    showings(points, wall_ms)
        .find(|(_, counters)| counters[0] <= runtime_ms)
        .or_else(|| cut_index(points, wall_ms))
}

/// Where the runtime of `events`' record first reached `runtime_ms`, as the
/// clock showed it then, between two points at its share of the way. The
/// record's order is the order of real time, so this holds across sleep and
/// steps of the clock. The record's first moment for a runtime it starts
/// past, None for one it never reaches.
pub(crate) fn wall_at_runtime(events: &[impl TimedEvent], runtime_ms: i64) -> Option<i64> {
    let points = record_points(events);
    let first = points.first()?;
    if runtime_ms <= first.counters[0] {
        return Some(first.wall_ms);
    }
    points.windows(2).find_map(|pair| {
        let (from, to) = (pair[0], pair[1]);
        let grown = to.counters[0] - from.counters[0];
        (!to.skipped && from.counters[0] < runtime_ms && runtime_ms <= to.counters[0]).then(|| {
            let into = i128::from(runtime_ms - from.counters[0])
                * i128::from(to.wall_ms - from.wall_ms)
                / i128::from(grown.max(1));
            from.wall_ms + i64::try_from(into).unwrap_or(0)
        })
    })
}

/// The points of a session's record as its corrections left it: each cuts
/// the record where it ended the session, at the last time the clock showed
/// that end in what was left, see `cut_index`. The counters there stay as
/// recorded, the totals of the session row scale them.
fn record_points(events: &[impl TimedEvent]) -> Vec<Point> {
    let mut points = points(events);
    for event in events
        .iter()
        .filter(|event| event.event_type() == "corrected")
    {
        let payload: Placing = serde_json::from_str(event.payload_json()).unwrap_or_default();
        let Some(end) = payload.ended_at_wall.as_deref().and_then(wall_ms) else {
            continue;
        };
        // An offset no showing has, which the chain check fails, cuts at
        // the last.
        let Some((index, counters)) = cut_index_at(&points, end, payload.ended_at_offset_ms)
            .or_else(|| cut_index(&points, end))
        else {
            continue;
        };
        points.truncate(index + 1);
        if points[index].wall_ms != end {
            points.push(Point::after(points.get(index), end, counters, None));
        }
    }
    points
}

/// A session's runtime, active and idle time at `wall_ms`, the last time its
/// clock showed it in the record as its corrections left it, or the time it
/// showed it at the clock offset `offset_ms`, see `cut_index_at`. Between
/// two checkpoints the time is all of one kind, so this is exact for
/// tracked sessions. None for a session without checkpoints, like one added
/// by hand, and for a moment its clock never showed.
pub(crate) fn counters_at(
    events: &[impl TimedEvent],
    wall_ms: i64,
    offset_ms: Option<i64>,
) -> Option<[i64; MEASURES]> {
    if !events.iter().any(|event| event.event_type() == "heartbeat") {
        return None;
    }
    cut_index_at(&record_points(events), wall_ms, offset_ms).map(|(_, counters)| counters)
}

/// The stretches of the clock a session's record as its corrections left it
/// showed, each with the clock offset it lies at, that of the point it
/// starts at, see `Point`, sorted and joined where they lie at one offset,
/// so a pause whose clock was set ends at the offset before and the stretch
/// after it begins there, the moments `counters_at` reads,
/// which may lie before its start and past its end once its clock was set
/// back. None for a session without checkpoints, whose moments it does not
/// read.
pub(crate) fn record_stretches(events: &[impl TimedEvent]) -> Option<Vec<(i64, i64, i64)>> {
    if !events.iter().any(|event| event.event_type() == "heartbeat") {
        return None;
    }
    let points = record_points(events);
    let mut shown: Vec<(i64, i64, i64)> = points
        .windows(2)
        .filter(|pair| !pair[1].skipped && pair[0].wall_ms <= pair[1].wall_ms)
        .map(|pair| (pair[0].offset_ms, pair[0].wall_ms, pair[1].wall_ms))
        .chain(
            points
                .last()
                .map(|last| (last.offset_ms, last.wall_ms, last.wall_ms)),
        )
        .collect();
    // Joined by the offset each lies at, so the times a moment the clock
    // showed twice stay apart.
    shown.sort_unstable();
    let mut joined: Vec<(i64, i64, i64)> = Vec::with_capacity(shown.len());
    for (offset, from, to) in shown {
        match joined.last_mut() {
            Some(last) if last.2 == offset && from <= last.1 => last.1 = last.1.max(to),
            _ => joined.push((from, to, offset)),
        }
    }
    joined.sort_unstable();
    Some(joined)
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

/// The pieces of the clock from `from` to `to` in each quarter hour, each
/// as its quarter hour, where it starts and how long it is, the weight time
/// spread evenly over them takes. Time without a stretch of clock, as when
/// the clock went backwards, is one piece at `to`, in the quarter hour it
/// ended in.
pub(crate) fn quarters(from: i64, to: i64) -> impl Iterator<Item = (i64, i64, i64)> {
    let without = (to <= from).then(|| (slice_of(to), to, 1));
    let mut cursor = from;
    without.into_iter().chain(std::iter::from_fn(move || {
        if to <= from || cursor >= to {
            return None;
        }
        let slice = slice_of(cursor);
        let stop = (slice + PLAY_SLICE_MS).min(to);
        let piece = (slice, cursor, stop - cursor);
        cursor = stop;
        Some(piece)
    }))
}

/// Adds `amounts`, none below zero, spread evenly over the clock from
/// `from` to `to`, see `quarters`. Time without a stretch of clock, as when
/// the clock went backwards or past `SESSION_SPREAD_MAX_MS`, lands in the
/// quarter hour it ended in.
fn spread(
    placed: &mut BTreeMap<i64, [i64; MEASURES]>,
    from: i64,
    to: i64,
    amounts: [i64; MEASURES],
) {
    let mut pieces = quarters(from, to);
    let Some(first) = pieces.next() else {
        return;
    };
    let Some(second) = pieces.next() else {
        // Most stretches lie in one quarter hour, which takes it all.
        add(placed, first.0, amounts);
        return;
    };
    let pieces: Vec<(i64, i64, i64)> = [first, second].into_iter().chain(pieces).collect();
    let weights: Vec<i64> = pieces.iter().map(|(.., length)| *length).collect();
    for (index, amount) in amounts.into_iter().enumerate() {
        for ((slice, ..), part) in pieces.iter().zip(apportion(&weights, amount)) {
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

/// What a piece of a session's time between two points goes to, see
/// `pieces_of`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Share {
    Counted,
    SetAside,
    Yielded,
}

/// The pieces from `from` to `to` on the clock, see `split_by`, each with
/// what it goes to: set aside where `left_out` holds it, else yielded to a
/// copy where `yielded` holds it, else counted.
fn pieces_of(
    from: i64,
    to: i64,
    left_out: &[(i64, i64)],
    yielded: &[(i64, i64)],
) -> Vec<(i64, i64, Share)> {
    let mut pieces = Vec::new();
    for (start, end, out) in split_by(from, to, left_out) {
        if out {
            pieces.push((start, end, Share::SetAside));
        } else if yielded.is_empty() {
            pieces.push((start, end, Share::Counted));
        } else {
            for (piece_start, piece_end, yields) in split_by(start, end, yielded) {
                let share = if yields {
                    Share::Yielded
                } else {
                    Share::Counted
                };
                pieces.push((piece_start, piece_end, share));
            }
        }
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
    /// Where it lay on its PC's own timeline, None where its session names
    /// no place or it has no stretch of clock.
    pub place: Option<SpanPlace>,
}

/// Where a stretch lay on its PC's own timeline, see `tracking::timeline`:
/// the start of the PC it lay in, the machine that start ran on and its
/// bounds in milliseconds since that start. The start and the machine are
/// the keys its session's place names bound to the session's PC, see
/// `timeline::start_of` and `timeline::machine_of`, so two stretches with
/// one start are of one PC and one start of it, and two with one machine
/// but two starts never ran at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanPlace {
    pub start: i64,
    pub machine: i64,
    pub from_ms: i64,
    pub to_ms: i64,
}

impl SpanPlace {
    /// The place of the piece from `piece_start` to `piece_end` of the clock
    /// between the points `from` and `to`, which it spans, at the piece's
    /// share of it. None for a piece without length.
    fn of_piece(
        self,
        from: &Point,
        to: &Point,
        (piece_start, piece_end): (i64, i64),
    ) -> Option<Self> {
        let clock_ms = to.wall_ms - from.wall_ms;
        if piece_end <= piece_start || clock_ms <= 0 {
            return None;
        }
        let timeline_ms = self.to_ms - self.from_ms;
        let at = |ms: i64| self.from_ms + scaled(timeline_ms, ms - from.wall_ms, clock_ms);
        Some(Self {
            from_ms: at(piece_start),
            to_ms: at(piece_end),
            ..self
        })
    }
}

/// Whether two stretches of play of one start of a PC whose clocks stood
/// `lag_ms` and `other_lag_ms` ahead of its timeline, see `SpanPlace`, read
/// one clock, which may have drifted from the one that counts through sleep
/// for `drift_ms`. All sessions of one start read one clock, so theirs
/// differ only by `CLOCK_DRIFT_PPM` of that time and the small steps no
/// session noted, see `SAME_START_SLACK_MS`. Two that met and differ more
/// count as of two starts, as the name of the start missed a restart, as
/// Windows' count of starts may.
pub(crate) fn same_start(lag_ms: i64, other_lag_ms: i64, drift_ms: i64) -> bool {
    let drift = i128::from(drift_ms.max(0)) * i128::from(CLOCK_DRIFT_PPM) / i128::from(PER_MILLION);
    i128::from(lag_ms.abs_diff(other_lag_ms)) <= i128::from(SAME_START_SLACK_MS) + drift
}

/// `amount` times `share` over `whole`, rounded toward zero, all of
/// `amount` for an empty `whole`.
pub(crate) fn scaled(amount: i64, share: i64, whole: i64) -> i64 {
    if whole == 0 {
        return amount;
    }
    i64::try_from(i128::from(amount) * i128::from(share) / i128::from(whole)).unwrap_or(amount)
}

/// The columns of `table`, `play_spans` or a name for it, that `span_from`
/// reads.
pub(crate) fn span_columns(table: &str) -> String {
    [
        "span_start",
        "span_end",
        "runtime_ms",
        "active_ms",
        "idle_ms",
        "timeline_boot",
        "timeline_machine",
        "timeline_start",
        "timeline_end",
    ]
    .map(|column| format!("{table}.{column}"))
    .join(", ")
}

/// The stretch of a row of `span_columns`, from the column `first` on.
pub(crate) fn span_from(row: &rusqlite::Row<'_>, first: usize) -> rusqlite::Result<Span> {
    let place = match (
        row.get::<_, Option<i64>>(first + 5)?,
        row.get::<_, Option<i64>>(first + 6)?,
        row.get::<_, Option<i64>>(first + 7)?,
        row.get::<_, Option<i64>>(first + 8)?,
    ) {
        // Only a place the stats wrote, which a damaged file may not hold.
        (Some(start), Some(machine), Some(from_ms), Some(to_ms))
            if 0 <= from_ms && from_ms <= to_ms && to_ms <= PLACE_MAX_MS =>
        {
            Some(SpanPlace {
                start,
                machine,
                from_ms,
                to_ms,
            })
        }
        _ => None,
    };
    Ok(Span {
        start_ms: row.get(first)?,
        end_ms: row.get(first + 1)?,
        runtime_ms: row.get(first + 2)?,
        active_ms: row.get(first + 3)?,
        idle_ms: row.get(first + 4)?,
        place,
    })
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
            place: None,
        }
    }

    /// It at `place` on its PC's timeline.
    fn placed(self, place: Option<SpanPlace>) -> Self {
        Self { place, ..self }
    }

    pub(crate) fn amounts(&self) -> [i64; MEASURES] {
        [self.runtime_ms, self.active_ms, self.idle_ms]
    }

    /// Its length on the clock, zero for time without a place on it.
    pub(crate) fn length_ms(&self) -> i64 {
        self.end_ms.saturating_sub(self.start_ms)
    }

    /// Whether `next` goes on from it in the same way, so the two can be one.
    fn joins(&self, next: &Self) -> bool {
        let goes_on = match (self.place, next.place) {
            (None, None) => true,
            (Some(own), Some(other)) => {
                (own.start, own.machine) == (other.start, other.machine)
                    && own.to_ms == other.from_ms
            }
            _ => false,
        };
        if self.end_ms != next.start_ms || !goes_on {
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

/// Time a session leaves out of its stretches, see `spans_of`: stretches of
/// the clock, sorted and apart, and stretches of the play of other
/// sessions of its PC, which it leaves out where they ran at the same time,
/// see `Aside::for_pair`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Aside {
    pub clock: Vec<(i64, i64)>,
    /// Stretches of the clock it yields to copies of its play ranked above
    /// it, see `usage::copies::cut`, sorted and apart. It leaves them out
    /// too, and keeps their time apart where nothing else leaves it out,
    /// see `Placed::yielded`.
    pub yielded: Vec<(i64, i64)>,
    pub beside: Vec<Beside>,
}

/// A stretch of another session's play, from `start_ms` to `end_ms` on the
/// clock, and where it lay on its PC's timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beside {
    pub start_ms: i64,
    pub end_ms: i64,
    pub place: SpanPlace,
}

impl Aside {
    /// Time left out on the clock alone.
    pub(crate) fn on_clock(clock: Vec<(i64, i64)>) -> Self {
        Self {
            clock,
            ..Self::default()
        }
    }

    /// The stretches of the clock a session leaves out between the points
    /// `from` and `to` of its record, at `place` on its PC's timeline, sorted
    /// and apart: those of `clock`, and each stretch `beside` it that ran at
    /// the same time, compared on the clock. Two stretches of one machine
    /// never ran together where they lie in two starts of it, or in one
    /// start but never met on its timeline, also where the clock showed
    /// their time twice, or met but read clocks that disagree, as where the
    /// name of a start missed a restart, see `same_start`. Two that met and
    /// agree read one clock, which tells where they ran together.
    fn for_pair(
        &self,
        from: &Point,
        to: &Point,
        place: Option<SpanPlace>,
    ) -> Cow<'_, [(i64, i64)]> {
        if self.beside.is_empty() {
            return Cow::Borrowed(self.clock.as_slice());
        }
        let on_clock = to.wall_ms > from.wall_ms;
        let mut stretches = self.clock.clone();
        for beside in &self.beside {
            let apart = place.is_some_and(|own| {
                let other = beside.place;
                let (meets, parts) = (own.from_ms.max(other.from_ms), own.to_ms.min(other.to_ms));
                on_clock
                    && own.machine == other.machine
                    && (own.start != other.start
                        || meets >= parts
                        || !same_start(
                            from.wall_ms - own.from_ms,
                            beside.start_ms - other.from_ms,
                            parts,
                        ))
            });
            if !apart {
                stretches.push((beside.start_ms, beside.end_ms));
            }
        }
        Cow::Owned(join_stretches(stretches))
    }
}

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
    spans_from_points(
        session,
        record_points(events),
        live,
        &Aside::on_clock(aside.to_vec()),
    )
    .spans
}

/// Where a session's time fell, see `spans_of`, and where the time lies
/// that it yields to copies of its play, see `Aside::yielded`. The two and
/// the time set aside add up to the session's totals exactly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Placed {
    pub spans: Vec<Span>,
    /// Stretches of the time it yields, which count nowhere.
    pub yielded: Vec<Span>,
}

/// `spans_of` with the time left out that `aside` works out from the
/// stretch of the clock the record covers, see `clock_extent`, so its
/// events are read once.
pub(crate) fn spans_with_aside(
    session: &Session,
    events: &[impl TimedEvent],
    live: Option<(i64, LiveCounters)>,
    aside: impl FnOnce(Option<(i64, i64)>) -> Result<Aside>,
) -> Result<Vec<Span>> {
    Ok(placed_with_aside(session, events, live, aside)?.spans)
}

/// `spans_with_aside` with the stretches of the time it yields.
fn placed_with_aside(
    session: &Session,
    events: &[impl TimedEvent],
    live: Option<(i64, LiveCounters)>,
    aside: impl FnOnce(Option<(i64, i64)>) -> Result<Aside>,
) -> Result<Placed> {
    let points = record_points(events);
    let end_ms = match live {
        Some((now, _)) => Some(now),
        None => session.ended_at_wall.as_deref().and_then(wall_ms),
    };
    let extent = end_ms.and_then(|end_ms| clock_extent(session, &points, end_ms));
    let aside = aside(extent)?;
    Ok(spans_from_points(session, points, live, &aside))
}

/// The points of a record up to where its session ends, with its start and
/// end and its totals, see `record_until`.
type Record = (Vec<Point>, (i64, i64), [i64; MEASURES]);

/// The `points` of a record up to where `session` ends, or for a running
/// one up to `live`, with its start, its end and its totals. None for a
/// session without time or whose start does not read.
fn record_until(
    session: &Session,
    mut points: Vec<Point>,
    live: Option<(i64, LiveCounters)>,
) -> Option<Record> {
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
    let start = wall_ms(&session.started_at_wall)?;
    if totals.iter().all(|total| *total <= 0) {
        return None;
    }
    let end = match live {
        Some((now, _)) => now,
        None => session
            .ended_at_wall
            .as_deref()
            .and_then(wall_ms)
            .unwrap_or(start),
    };

    // The end cuts the record as a correction does, at the last time the
    // clock showed it, else after the last point the clock showed at or
    // before it, as when the record ends short of it. Points before it past
    // the end lie before a step back of the clock and stay.
    let kept = match cut_index(&points, end) {
        Some((index, _)) if live.is_none() => index + 1,
        _ => points
            .iter()
            .rposition(|point| point.wall_ms <= end)
            .map_or(0, |last| last + 1),
    };
    points.truncate(kept);
    if let Some((wall_ms, counters)) = live {
        points.push(Point::after(points.last(), wall_ms, counters, None));
    } else if points.last().is_none_or(|point| point.wall_ms != end) {
        // A correction that moved the end before the last point ends the
        // record where it says, with what it left.
        points.push(Point::after(points.last(), end, totals, None));
    }
    Some((points, (start, end), totals))
}

/// The keys of the starts of a PC and of their machines that the points of
/// a session name, each pair bound to its PC once, see `bind`.
struct Starts<'a> {
    device_id: &'a str,
    bound: Vec<((i64, i64), (i64, i64))>,
}

impl Starts<'_> {
    /// Where the stretch between the points `from` and `to` lay on its PC's
    /// timeline, where both name a place in one start and the second lies
    /// on from the first.
    fn between(&mut self, from: &Point, to: &Point) -> Option<SpanPlace> {
        let (from, to) = (from.place?, to.place?);
        if (from.boot, from.machine) != (to.boot, to.machine) || to.ms < from.ms {
            return None;
        }
        let keys = (from.boot, from.machine);
        let known = self.bound.iter().find(|(known, _)| *known == keys);
        let (start, machine) = if let Some(&(_, bound)) = known {
            bound
        } else {
            let bound = bind(keys, self.device_id);
            self.bound.push((keys, bound));
            bound
        };
        Some(SpanPlace {
            start,
            machine,
            from_ms: from.ms,
            to_ms: to.ms,
        })
    }
}

/// The keys of a start and of its machine, `boot` and `machine`, bound to
/// the PC `device_id`, see `timeline::start_of` and `timeline::machine_of`.
fn bind((boot, machine): (i64, i64), device_id: &str) -> (i64, i64) {
    (
        timeline::start_of(boot, device_id),
        timeline::machine_of(machine, device_id),
    )
}

/// `placed_with_aside` from the `points` of the record, each stretch at
/// its place on its PC's timeline where both points around it name one.
fn spans_from_points(
    session: &Session,
    points: Vec<Point>,
    live: Option<(i64, LiveCounters)>,
    aside: &Aside,
) -> Placed {
    let Some((points, (start, end), totals)) = record_until(session, points, live) else {
        return Placed::default();
    };
    let mut starts = Starts {
        device_id: &session.device_id,
        bound: Vec::new(),
    };
    let mut spans: Vec<Span> = Vec::new();
    let mut yielded: Vec<Span> = Vec::new();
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
        let place = starts.between(&from, &to);
        let placed = |piece_start: i64, piece_end: i64| {
            place.and_then(|place| place.of_piece(&from, &to, (piece_start, piece_end)))
        };
        // Between two points the time is all of one kind, so it splits by
        // how long each piece lasted.
        let left_out = aside.for_pair(&from, &to, place);
        let pieces = pieces_of(
            within_reach(from.wall_ms, to.wall_ms),
            to.wall_ms,
            &left_out,
            &aside.yielded,
        );
        if let [(piece_start, piece_end, Share::Counted)] = pieces[..] {
            spans.push(
                Span::new(piece_start, piece_end, amounts).placed(placed(piece_start, piece_end)),
            );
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
        for (slot, &(piece_start, piece_end, share)) in pieces.iter().enumerate() {
            let piece = [parts[0][slot], parts[1][slot], parts[2][slot]];
            let span =
                || Span::new(piece_start, piece_end, piece).placed(placed(piece_start, piece_end));
            match share {
                Share::SetAside => {
                    for (total, part) in set_aside.iter_mut().zip(piece) {
                        *total += part;
                    }
                }
                Share::Counted => spans.push(span()),
                Share::Yielded => yielded.push(span()),
            }
        }
    }
    // Time the points cannot place, like a record cut short, spreads over
    // the whole session.
    for (index, total) in totals.iter().enumerate() {
        if *total > 0
            && set_aside[index] == 0
            && spans
                .iter()
                .chain(&yielded)
                .all(|span| span.amounts()[index] <= 0)
        {
            let mut amounts = [0; MEASURES];
            amounts[index] = *total;
            spans.push(Span::new(within_reach(start, end), end, amounts));
        }
    }
    let (spans, yielded) = scaled_to_totals(spans, yielded, set_aside, totals);
    Placed {
        spans: joined(spans),
        yielded: joined(yielded),
    }
}

/// `spans` and the stretches of the time yielded to copies, `yielded`,
/// scaled so they and the time `set_aside` add up to `totals`.
fn scaled_to_totals(
    mut spans: Vec<Span>,
    mut yielded: Vec<Span>,
    set_aside: [i64; MEASURES],
    totals: [i64; MEASURES],
) -> (Vec<Span>, Vec<Span>) {
    for index in 0..MEASURES {
        let weights: Vec<i64> = spans
            .iter()
            .chain(&yielded)
            .map(|span| span.amounts()[index])
            .collect();
        // What counts or yields keeps its share of the session's total, so
        // a correction that cut the record short scales both alike.
        let kept: i64 = weights.iter().sum();
        let whole = i128::from(kept) + i128::from(set_aside[index]);
        let target = if whole == 0 {
            0
        } else {
            i64::try_from(i128::from(totals[index]) * i128::from(kept) / whole).unwrap_or(0)
        };
        let parts = apportion(&weights, target);
        for (span, part) in spans.iter_mut().chain(yielded.iter_mut()).zip(parts) {
            match index {
                0 => span.runtime_ms = part,
                1 => span.active_ms = part,
                _ => span.idle_ms = part,
            }
        }
    }
    spans.retain(|span| span.amounts() != [0; MEASURES]);
    yielded.retain(|span| span.amounts() != [0; MEASURES]);
    (spans, yielded)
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
                if let (Some(own), Some(other)) = (last.place.as_mut(), span.place) {
                    own.to_ms = other.to_ms;
                }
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

/// The games that step aside, see `STEPS_ASIDE`, read once for a batch of
/// sessions.
pub(crate) type Stepping = std::collections::HashSet<String>;

/// The games that step aside, see `STEPS_ASIDE`.
pub(crate) fn stepping_games(conn: &Connection) -> Result<Stepping> {
    let mut stmt = conn.prepare_cached(&format!("SELECT id FROM games WHERE {STEPS_ASIDE}"))?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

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
/// aside ran beside it on the same PC, sorted and joined, see
/// `beside_on_its_device`, one the tracker here runs up to `now_ms`. A
/// launcher, a game among `stepping`, reads them in `extent`, the stretch
/// of the clock its record covers, see `clock_extent`, and on one PC only:
/// a launcher never steps aside for a game on another. A session added by
/// hand also sets aside the time another device recorded play, see
/// `recorded_elsewhere`. Empty otherwise.
pub fn aside_stretches(
    conn: &Connection,
    session: &Session,
    extent: Option<(i64, i64)>,
    now_ms: i64,
    stepping: &Stepping,
) -> Result<Aside> {
    let beside = match extent.filter(|_| stepping.contains(&session.game_id)) {
        Some(extent) => beside_on_its_device(conn, session, extent, now_ms, stepping)?,
        None => Aside::default(),
    };
    if !added_by_hand(conn, &session.id)? {
        return Ok(beside);
    }
    let mut aside = beside;
    aside.clock.extend(recorded_elsewhere(conn, session)?);
    aside.clock = join_stretches(aside.clock);
    Ok(aside)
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

/// The stretch of the clock `session`'s record covers up to `end_ms`: its
/// start, its end and every moment its `points` name, which lie past the
/// two once its clock was set back.
fn clock_extent(session: &Session, points: &[Point], end_ms: i64) -> Option<(i64, i64)> {
    let start = wall_ms(&session.started_at_wall)?;
    let (mut from, mut to) = (start.min(end_ms), start.max(end_ms));
    for point in points {
        from = from.min(point.wall_ms);
        to = to.max(point.wall_ms);
    }
    Some((from, to))
}

/// The stretch of the clock `session`'s `events` cover up to `end_ms`, see
/// `clock_extent`.
pub(crate) fn extent_of(
    session: &Session,
    events: &[impl TimedEvent],
    end_ms: i64,
) -> Option<(i64, i64)> {
    clock_extent(session, &record_points(events), end_ms)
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

/// The sessions with slices between `?1` and `?2`, each once, read from
/// the index of slice starts before anything of the sessions, as `placed`.
const PLACED_SESSIONS: &str = "(SELECT DISTINCT session_id FROM play_slices
         WHERE slice_start >= ?1 AND slice_start < ?2) placed";

/// The stretches of the session `running`, which the tracker here runs,
/// that `keep` takes, each on the clock and at its place on the PC's
/// timeline: up to its last checkpoint, which lies at most
/// `CHECKPOINT_INTERVAL` behind, as a read without the tracker's counters
/// places it, see `totals::running_spans`, and on from its newest event up
/// to `until_ms` where given, on the timeline as far on from its last point
/// as on the clock. Its close builds again what depends on it.
fn running_stretches(
    conn: &Connection,
    running: &Session,
    keep: impl Fn(&Span) -> bool,
    until_ms: Option<i64>,
) -> Result<Vec<(i64, i64, Option<SpanPlace>)>> {
    let events = placing_events(conn, &running.id)?;
    let last = last_point(running, &events);
    let spans = spans_of(running, &events, last, &[]);
    let mut stretches: Vec<(i64, i64, Option<SpanPlace>)> = spans
        .iter()
        .filter(|span| keep(span) && span.end_ms > span.start_ms)
        .map(|span| (span.start_ms, span.end_ms, span.place))
        .collect();
    if let (Some((at, _)), Some(until_ms)) = (last, until_ms) {
        let place = record_points(&events)
            .last()
            .and_then(|point| point.place_at(at))
            .map(|place| {
                let (start, machine) = bind((place.boot, place.machine), &running.device_id);
                SpanPlace {
                    start,
                    machine,
                    from_ms: place.ms,
                    to_ms: place.ms.saturating_add(until_ms.saturating_sub(at).max(0)),
                }
            });
        stretches.push((at, until_ms, place));
    }
    Ok(stretches)
}

/// The stretches of `session`, added by hand, in which another device than
/// the one it was added on recorded active play of the game it shows as,
/// or a phone's usage read on any device read it, this one's own included:
/// where the active time of its sessions of that game and the games linked
/// with it fell, those of games that step aside and those added by hand
/// left out. Two games at once can both be real play. That play was seen,
/// so time added by hand counts only around it, the same on every device.
/// A game left running idle there is no play. Every session but those the
/// tracker here runs is found by its slices, an open one up to its last
/// event without what it yields to copies of its play, see `place_session`,
/// so play placed past a session's end after a step of its clock counts
/// too. One the tracker here runs counts up to its last checkpoint, see
/// `running_stretches`.
fn recorded_elsewhere(conn: &Connection, session: &Session) -> Result<Vec<(i64, i64)>> {
    let (Some(start), Some(end)) = (
        wall_ms(&session.started_at_wall),
        session.ended_at_wall.as_deref().and_then(wall_ms),
    ) else {
        return Ok(Vec::new());
    };
    // Recorded play of the game it shows as, never play added by hand, of
    // another device or read from a phone's usage history.
    let same_play = format!(
        "(sessions.device_id != ?1 OR EXISTS (SELECT 1 FROM session_events started
                 WHERE started.session_id = sessions.id AND {READ_START}))
             AND NOT ({STEPS_ASIDE})
             AND NOT EXISTS (SELECT 1 FROM session_events first
                 WHERE first.session_id = sessions.id
                   AND first.event_type = 'added_manually')
             AND COALESCE((SELECT linked_game_id FROM game_links
                     WHERE game_links.game_id = sessions.game_id), sessions.game_id)
                 = COALESCE((SELECT linked_game_id FROM game_links
                     WHERE game_links.game_id = ?2), ?2)"
    );
    // Found by their slices, read from the index of slice starts.
    let mut stored = conn.prepare_cached(&format!(
        "SELECT sessions.id FROM (SELECT DISTINCT session_id FROM play_slices
                 WHERE slice_start >= ?3 AND slice_start < ?4) placed
             CROSS JOIN sessions ON sessions.id = placed.session_id
             CROSS JOIN games ON games.id = sessions.game_id
             WHERE {same_play}"
    ))?;
    let stored: Vec<String> = stored
        .query_map(
            params![session.device_id, session.game_id, slice_of(start), end],
            |row| row.get(0),
        )?
        .collect::<rusqlite::Result<_>>()?;
    let mut spans_of_session = conn.prepare_cached(
        "SELECT span_start, span_end FROM play_spans
             WHERE session_id = ?1 AND span_end > span_start AND active_ms > 0",
    )?;
    let running = crate::db::repo::sessions::running_here(conn)?;
    // Its active stretches, so a sleep it left out and idle time are no
    // play, as the time between two checkpoints is all of one kind. The
    // stored rows of a session the tracker here runs are no read's.
    let mut stretches = Vec::new();
    for id in &stored {
        if running.iter().any(|open| open.id == *id) {
            continue;
        }
        for row in spans_of_session.query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))? {
            stretches.push(row?);
        }
    }
    // The tracker's running sessions place their active stretches up to
    // their last checkpoint, as the kind of time since then is not known.
    let mut same = conn.prepare_cached(&format!(
        "SELECT EXISTS(SELECT 1 FROM sessions CROSS JOIN games ON games.id = sessions.game_id
             WHERE sessions.id = ?3 AND {same_play})"
    ))?;
    for running in running {
        let beside: bool = same.query_row(
            params![session.device_id, session.game_id, running.id],
            |row| row.get(0),
        )?;
        if beside {
            stretches.extend(
                running_stretches(conn, &running, |span| span.active_ms > 0, None)?
                    .into_iter()
                    .map(|(from, to, _)| (from, to)),
            );
        }
    }
    Ok(stretches
        .into_iter()
        .map(|(from, to): (i64, i64)| (from.max(start), to.min(end)))
        .filter(|(from, to)| from < to)
        .collect())
}

/// The stretches of `session`, of a game that steps aside, in which a game
/// that does not ran beside it on the same PC within `extent`, see
/// `aside_stretches`: where the time of its sessions that no tracker here
/// runs fell, found by their slices, an open one up to its last event, so
/// play placed past a session's end after a step of the clock counts too,
/// and those the tracker here runs up to `now_ms`, as all of their time
/// past their last checkpoint is runtime, see `running_stretches`. Those
/// with a place on the PC's timeline it leaves out where they ran at the
/// same time, see `Aside::for_pair`, and the rest where the clock showed
/// them.
fn beside_on_its_device(
    conn: &Connection,
    session: &Session,
    (from, to): (i64, i64),
    now_ms: i64,
    stepping: &Stepping,
) -> Result<Aside> {
    let mut stored = conn.prepare_cached(&format!(
        "SELECT sessions.id, sessions.game_id FROM {PLACED_SESSIONS}
             CROSS JOIN sessions ON sessions.id = placed.session_id
             WHERE sessions.game_id != ?3 AND sessions.device_id = ?4"
    ))?;
    let rows = stored.query_map(
        params![slice_of(from), to, session.game_id, session.device_id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    // The stored rows of a session the tracker here runs are no read's.
    let running = crate::db::repo::sessions::running_here(conn)?;
    let mut beside = Vec::new();
    for row in rows {
        let (id, game_id) = row?;
        if !stepping.contains(&game_id) && !running.iter().any(|open| open.id == id) {
            beside.push(id);
        }
    }
    let mut spans_of_session = conn.prepare_cached(&format!(
        "SELECT {} FROM play_spans
             WHERE session_id = ?1 AND span_end > span_start AND runtime_ms > 0",
        span_columns("play_spans")
    ))?;
    let mut stretches: Vec<(i64, i64, Option<SpanPlace>)> = Vec::new();
    for id in &beside {
        for row in spans_of_session.query_map([id], |row| span_from(row, 0))? {
            let span = row?;
            stretches.push((span.start_ms, span.end_ms, span.place));
        }
    }
    for running in running {
        if running.device_id == session.device_id
            && running.game_id != session.game_id
            && !stepping.contains(&running.game_id)
        {
            stretches.extend(running_stretches(
                conn,
                &running,
                |span| span.runtime_ms > 0,
                Some(now_ms),
            )?);
        }
    }
    let mut aside = Aside::default();
    for (start_ms, end_ms, place) in stretches {
        match place {
            Some(place) => aside.beside.push(Beside {
                start_ms,
                end_ms,
                place,
            }),
            None if start_ms.max(from) < end_ms.min(to) => {
                aside.clock.push((start_ms.max(from), end_ms.min(to)));
            }
            None => {}
        }
    }
    aside.clock = join_stretches(aside.clock);
    Ok(aside)
}

/// Sessions whose time set aside depends on play in `spans`, each a start,
/// an end and a PC: those of games that step aside on that PC, as only
/// those on the same PC step aside, open ones too, see `launchers_around`,
/// and those added by hand on any device, as they step aside for play read
/// on their own too, see `recorded_elsewhere`.
fn aside_sessions_around(
    conn: &Connection,
    spans: &[(String, String, String)],
    stepping: &Stepping,
) -> Result<std::collections::BTreeSet<String>> {
    let mut ids = launchers_around(conn, spans, stepping)?;
    if spans.is_empty() {
        return Ok(ids);
    }
    // Sessions added by hand are few, read once through their first event.
    let mut by_hand = conn.prepare_cached(
        "SELECT sessions.id, sessions.started_at_wall, sessions.ended_at_wall
             FROM session_events first JOIN sessions ON sessions.id = first.session_id
             WHERE first.event_type = 'added_manually' AND sessions.ended_at_wall IS NOT NULL",
    )?;
    let rows = by_hand.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (id, start, end) = row?;
        if spans.iter().any(|(from, to, _)| start < *to && end > *from) {
            ids.insert(id);
        }
    }
    Ok(ids)
}

/// Sessions of games that step aside whose time lies around any of `spans`
/// on their PC. Each PC's are read once, for the stretch all its spans
/// cover, and matched to the spans by where their time lies.
fn launchers_around(
    conn: &Connection,
    spans: &[(String, String, String)],
    stepping: &Stepping,
) -> Result<std::collections::BTreeSet<String>> {
    let mut by_device: BTreeMap<&str, Vec<(i64, i64)>> = BTreeMap::new();
    for (from, to, device) in spans {
        if let (Some(from), Some(to)) = (wall_ms(from), wall_ms(to)) {
            by_device
                .entry(device.as_str())
                .or_default()
                .push((from.min(to), from.max(to)));
        }
    }
    let mut ids = std::collections::BTreeSet::new();
    for (device, stretches) in by_device {
        let joined = join_stretches(stretches);
        let (Some(&(low, _)), Some(&(_, high))) = (joined.first(), joined.last()) else {
            continue;
        };
        for (id, from, to) in launcher_extents(conn, device, (low, high), stepping)? {
            // The first stretch that ends after it begins.
            let at = joined.partition_point(|(_, end)| *end <= from);
            if joined.get(at).is_some_and(|(start, _)| *start < to) {
                ids.insert(id);
            }
        }
    }
    Ok(ids)
}

/// The sessions of games among `stepping` on `device` whose start and end
/// or slices lie between `low` and `high`, or that noted a step of the
/// clock, each with the stretch its play covers, see `extent::play_extent`.
/// A pass of a stray that stepped aside in full keeps no stretch, so a
/// stray covers every moment its record names, see `extent::record_extent`.
fn launcher_extents(
    conn: &Connection,
    device: &str,
    (low, high): (i64, i64),
    stepping: &Stepping,
) -> Result<Vec<(String, i64, i64)>> {
    let format = |ms: i64| {
        DateTime::from_timestamp_millis(ms).map_or_else(String::new, integrity::format_timestamp)
    };
    let mut found = std::collections::BTreeSet::new();
    // Read from the games that step aside, which are few, through the index
    // of their sessions, so neither the PC nor the times pick a read of every
    // session there.
    let mut by_window = conn.prepare_cached(&format!(
        "SELECT sessions.id FROM games CROSS JOIN sessions ON sessions.game_id = games.id
             WHERE {STEPS_ASIDE} AND +sessions.device_id = ?3
               AND sessions.started_at_wall < ?2
               AND (sessions.ended_at_wall IS NULL OR sessions.ended_at_wall > ?1)"
    ))?;
    for row in by_window.query_map(params![format(low), format(high), device], |row| {
        row.get::<_, String>(0)
    })? {
        found.insert(row?);
    }
    // And those whose time fell there past their start or end, as after a
    // step of the clock, found by their slices.
    let mut by_slices = conn.prepare_cached(&format!(
        "SELECT sessions.id, sessions.game_id
             FROM {PLACED_SESSIONS} CROSS JOIN sessions ON sessions.id = placed.session_id
             WHERE sessions.device_id = ?3"
    ))?;
    let rows = by_slices.query_map(params![slice_of(low), high, device], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (id, game_id) = row?;
        if stepping.contains(&game_id) {
            found.insert(id);
        }
    }
    // And those whose play lies there past their start and end where none
    // of it counted, as a pass after a step of the clock that stepped aside
    // in full, read from the few sessions that noted a step.
    let strays = extent::strays(conn)?;
    found.extend(strays.iter().cloned());
    let ends = extent::Ends::new(conn, chrono::Utc::now().timestamp_millis(), None)?;
    let mut extents = Vec::with_capacity(found.len());
    for id in found {
        let Some(session) = extent::session(conn, &id)? else {
            continue;
        };
        if session.device_id != device || !stepping.contains(&session.game_id) {
            continue;
        }
        let extent = if strays.contains(&id) {
            extent::record_extent(conn, &session, &ends)?
        } else {
            extent::play_extent(conn, &session, &ends)?
        };
        if let Some((from, to)) = extent {
            extents.push((id, from, to));
        }
    }
    Ok(extents)
}

/// Builds again, once each, the sessions `ids`, whose time set aside
/// depends on a change, see `aside_sessions_around`. Those added by hand of
/// games that do not step aside go first, and the launchers on their PC
/// around where they lay before and after join the rest, as those step
/// aside for them. The copies of phone play among them are weighed at
/// once, see `usage::copies::cuts_for`.
fn rebuild_around(
    conn: &Connection,
    ids: std::collections::BTreeSet<String>,
    stepping: &Stepping,
    strays: &Strays,
) -> Result<()> {
    let mut first = Vec::new();
    for id in &ids {
        if added_by_hand(conn, id)?
            && let Some((_, _, game_id, _)) = span_of(conn, id)?
            && !stepping.contains(&game_id)
        {
            first.push(id.clone());
        }
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let asked: Vec<&str> = first.iter().map(String::as_str).collect();
    let mut spans = spans_beside_sessions(conn, &asked, now_ms)?;
    let cuts = copies::cuts_for(conn, Some(&first))?;
    for id in &first {
        rebuild_session_with(conn, id, stepping, &cuts, strays)?;
    }
    spans.extend(spans_beside_sessions(conn, &asked, now_ms)?);
    let mut rest = ids;
    rest.extend(launchers_around(conn, &spans, stepping)?);
    let rest: Vec<String> = rest.into_iter().filter(|id| !first.contains(id)).collect();
    let cuts = copies::cuts_for(conn, Some(&rest))?;
    for id in &rest {
        rebuild_session_with(conn, id, stepping, &cuts, strays)?;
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

/// Works out the slices of a session again, and of the copies of its play
/// beside it, and of the sessions that step aside or were added by hand
/// around it, around an open one up to where it ends for them, see
/// `spans_beside_sessions`. One the tracker here runs keeps none, see
/// `place_session`. A launcher's record tells where time added by hand
/// around it lies too, see `place_by_hand`, so a change of a launcher
/// reaches those and the launchers around them.
pub fn rebuild_session_and_around(conn: &Connection, session_id: &str) -> Result<()> {
    let (stepping, strays) = (stepping_games(conn)?, Strays::default());
    rebuild_with(conn, session_id, &stepping, &strays)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let spans = spans_beside_sessions(conn, &[session_id], now_ms)?;
    let around = aside_sessions_around(conn, &spans, &stepping)?;
    rebuild_around(conn, around, &stepping, &strays)
}

/// Works out, in a merge's transaction, the slices of the sessions `ids` it
/// took in, of the copies of their play beside them, see
/// `usage::copies::cut`, and of the sessions that step aside around all
/// those on the same PC, around open ones up to where they end for them,
/// and around `before`, the spans and PCs where sessions that grew lay
/// before the merge. Sessions it vouched for now, `vouched`, keep their
/// slices, but a copy of phone play among them ranks anew, so it and the
/// copies beside it are worked out again too. Launchers step aside where
/// the games beside them placed their time, those added by hand included,
/// so they are placed after all of those.
pub fn rebuild_merged_in(
    conn: &Connection,
    ids: &[&str],
    vouched: &[&str],
    before: &[(String, String, String)],
) -> Result<()> {
    let (stepping, strays) = (stepping_games(conn)?, Strays::default());
    let mut around = aside_sessions_around(conn, before, &stepping)?;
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
    // placed once the recorded sessions of the same merge have their spans,
    // and launchers last.
    let mut order = std::collections::HashMap::new();
    for id in &changed {
        let launcher =
            span_of(conn, id)?.is_some_and(|(_, _, game_id, _)| stepping.contains(&game_id));
        order.insert(*id, (launcher, added_by_hand(conn, id)?));
    }
    changed.sort_by_key(|id| order.get(id).copied().unwrap_or_default());
    for id in &changed {
        rebuild_session_with(conn, id, &stepping, &cuts, &strays)?;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let after = spans_beside_sessions(conn, &changed, now_ms)?;
    around.extend(aside_sessions_around(conn, &after, &stepping)?);
    let changed: std::collections::HashSet<&str> = changed.into_iter().collect();
    let around = around
        .into_iter()
        .filter(|id| !changed.contains(id.as_str()))
        .collect();
    rebuild_around(conn, around, &stepping, &strays)
}

/// The clock spans and PCs of the sessions of a game and of the games
/// linked to it, open ones up to where they end for the sessions around
/// them, so the sessions that stepped aside for them, and time added by
/// hand that took its place from their records, see `place_by_hand`, can
/// be built again once they are gone.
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
        for (_, start, end, device) in counted_sessions(conn, &id, now_ms)? {
            spans.push((start, end, device));
        }
    }
    Ok(spans)
}

/// The sessions of the game `game_id` alone, each with its id, PC and the
/// stretch of the clock its play covers, see `extent::play_extent`.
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
    let ends = extent::Ends::new(conn, now_ms, None)?;
    let mut sessions = Vec::with_capacity(rows.len());
    for (id, start, end, device) in rows {
        let (start, end) = extent_bounds(conn, &id, start, end, &ends)?;
        sessions.push((id, start, end, device));
    }
    Ok(sessions)
}

/// The stretch of the clock the play of the session `id`, which `start`
/// and `end` bound as stored, covers, see `extent::play_extent`, or for a
/// stray every moment its record names, see `extent::record_extent`, as a
/// pass of it that stepped aside in full keeps no stretch, as stored times.
/// The two as they are where it is gone or does not read, an open one's
/// start for its end.
fn extent_bounds(
    conn: &Connection,
    id: &str,
    start: String,
    end: Option<String>,
    ends: &extent::Ends,
) -> Result<(String, String)> {
    let extent = match extent::session(conn, id)? {
        Some(session) if extent::is_stray(conn, id)? => {
            extent::record_extent(conn, &session, ends)?
        }
        Some(session) => extent::play_extent(conn, &session, ends)?,
        None => None,
    };
    let format = |ms: i64| DateTime::from_timestamp_millis(ms).map(integrity::format_timestamp);
    if let Some((Some(from), Some(to))) = extent.map(|(from, to)| (format(from), format(to))) {
        return Ok((from, to));
    }
    let end = end.unwrap_or_else(|| start.clone());
    Ok((start, end))
}

/// The clock spans and PCs of the sessions among `ids`, so the sessions
/// that stepped aside for them there, and time added by hand that took its
/// place from their records, see `place_by_hand`, can be built again once
/// they changed: the stretch each one's play covers, see
/// `extent::play_extent`.
pub fn spans_beside_sessions(
    conn: &Connection,
    ids: &[&str],
    now_ms: i64,
) -> Result<Vec<(String, String, String)>> {
    let ends = extent::Ends::new(conn, now_ms, None)?;
    let mut spans = Vec::new();
    for id in ids {
        let Some((start, end, _, device)) = span_of(conn, id)? else {
            continue;
        };
        let (start, end) = extent_bounds(conn, id, start, end, &ends)?;
        spans.push((start, end, device));
    }
    Ok(spans)
}

/// Builds again, once each, the slices of the sessions that step aside
/// around any of `spans`, each a start, an end and a PC.
#[cfg(test)]
pub fn rebuild_aside_around_spans(db: &Database, spans: &[(String, String, String)]) -> Result<()> {
    db.with_transaction(|conn| rebuild_aside_around_spans_in(conn, spans))
}

/// `rebuild_aside_around_spans` on `conn`, as in a transaction of the
/// caller.
pub(crate) fn rebuild_aside_around_spans_in(
    conn: &Connection,
    spans: &[(String, String, String)],
) -> Result<()> {
    let (stepping, strays) = (stepping_games(conn)?, Strays::default());
    let ids = aside_sessions_around(conn, spans, &stepping)?;
    rebuild_around(conn, ids, &stepping, &strays)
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
    let (stepping, strays) = (stepping_games(conn)?, Strays::default());
    let cuts = copies::cuts_for(conn, Some(ids))?;
    for id in ids {
        rebuild_session_with(conn, id, &stepping, &cuts, &strays)?;
    }
    Ok(())
}

/// Works out the slices of a session again, and of the copies of its play
/// beside it, whose cuts change with it, see `usage::copies::cut`. One the
/// tracker here runs keeps none, see `place_session`.
pub fn rebuild_session(conn: &Connection, session_id: &str) -> Result<()> {
    rebuild_with(conn, session_id, &stepping_games(conn)?, &Strays::default())
}

/// `rebuild_session` with the games that step aside, `stepping`, and what
/// the records of the sessions that noted a step of the clock show,
/// `strays`.
fn rebuild_with(
    conn: &Connection,
    session_id: &str,
    stepping: &Stepping,
    strays: &Strays,
) -> Result<()> {
    let cuts = copies::cuts_for(conn, Some(&[session_id.to_owned()]))?;
    rebuild_session_with(conn, session_id, stepping, &cuts, strays)?;
    for id in &cuts.beside {
        rebuild_session_with(conn, id, stepping, &cuts, strays)?;
    }
    Ok(())
}

/// `rebuild_session` of one session, with the games that step aside,
/// `stepping`, what the copies of its play leave it in `cuts` and what the
/// records of the sessions that noted a step of the clock show, `strays`.
fn rebuild_session_with(
    conn: &Connection,
    session_id: &str,
    stepping: &Stepping,
    cuts: &Cuts,
    strays: &Strays,
) -> Result<()> {
    clear_session(conn, session_id)?;
    place_session(conn, session_id, stepping, cuts.of(session_id), strays)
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

/// A stretch of the clock between two points of a record, with where it
/// lay on its PC's timeline, see `place_by_hand`.
type Showing = (Point, Point, SpanPlace);

/// The stretches of the records of a PC's sessions that noted a step of the
/// clock, see `record_showings`, by session.
type StrayShowings = BTreeMap<String, Vec<Showing>>;

/// The sessions of each PC that noted a step of the clock, with what their
/// records show, read once for a batch of sessions the first time it places
/// time added by hand on that PC, as each such session looks through all
/// of them, see `shown_on_device`, and no record changes while slices are
/// built.
#[derive(Default)]
struct Strays(RefCell<std::collections::HashMap<String, Rc<StrayShowings>>>);

impl Strays {
    /// Those of the PC `device_id`.
    fn on(&self, conn: &Connection, device_id: &str) -> Result<Rc<StrayShowings>> {
        if let Some(known) = self.0.borrow().get(device_id) {
            return Ok(Rc::clone(known));
        }
        let mut read = StrayShowings::new();
        for id in extent::strays(conn)? {
            if let Some(shown) = record_showings(conn, &id, device_id)? {
                read.insert(id, shown);
            }
        }
        let read = Rc::new(read);
        self.0
            .borrow_mut()
            .insert(device_id.to_owned(), Rc::clone(&read));
        Ok(read)
    }
}

/// Where the time `spans` of `session`, a session added by hand, which
/// names no place, lies on its PC's timeline: in each moment, where the PC
/// showed it last in one start, as the records of the PC's other sessions
/// tell, see `latest_showing`. So it meets the play of that pass of the
/// clock alone, for a launcher, see `Aside::for_pair`, and in the stats,
/// see `totals::Layered`. A moment that no start showed keeps no place and
/// compares on the clock. The sessions that noted a step of the clock come
/// from `strays`.
fn place_by_hand(
    conn: &Connection,
    session: &Session,
    spans: Vec<Span>,
    strays: &Strays,
) -> Result<Vec<Span>> {
    let low = spans.iter().map(|span| span.start_ms).min();
    let high = spans.iter().map(|span| span.end_ms).max();
    let (Some(low), Some(high)) = (low, high) else {
        return Ok(spans);
    };
    let shown = shown_on_device(conn, session, (low, high), strays)?;
    if shown.is_empty() {
        return Ok(spans);
    }
    let mut placed = Vec::with_capacity(spans.len());
    for span in spans {
        if span.end_ms <= span.start_ms {
            placed.push(span);
            continue;
        }
        // Each piece between two ends of what the PC showed lies in one
        // showing or none of each.
        let mut cuts: Vec<i64> = shown
            .iter()
            .flat_map(|(from, to, _)| [from.wall_ms, to.wall_ms])
            .filter(|ms| *ms > span.start_ms && *ms < span.end_ms)
            .chain([span.start_ms, span.end_ms])
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        let lengths: Vec<i64> = cuts.windows(2).map(|cut| cut[1] - cut[0]).collect();
        let parts: Vec<Vec<i64>> = span
            .amounts()
            .iter()
            .map(|amount| apportion(&lengths, *amount))
            .collect();
        for (slot, cut) in cuts.windows(2).enumerate() {
            let piece = [parts[0][slot], parts[1][slot], parts[2][slot]];
            let place = latest_showing(&shown, (cut[0], cut[1]));
            placed.push(Span::new(cut[0], cut[1], piece).placed(place));
        }
    }
    Ok(joined(placed))
}

/// Where the stretch from `from` to `to` of the clock lay where the PC
/// showed it last among `shown`, see `place_by_hand`: the latest on the
/// timeline of a start that showed all of it, and where two starts or two
/// machines did, in the one with the greater bound key, see `SpanPlace`,
/// as which came later the clock cannot tell, but every device picks that
/// one alike. Of two starts of one machine, one launcher steps aside for
/// it then, while a launcher on another machine compares on the clock, see
/// `Aside::for_pair`. None where none did.
fn latest_showing(shown: &[Showing], (from, to): (i64, i64)) -> Option<SpanPlace> {
    shown
        .iter()
        .filter(|(start, end, _)| start.wall_ms <= from && end.wall_ms >= to)
        .filter_map(|(start, end, place)| place.of_piece(start, end, (from, to)))
        .max_by_key(|place| (place.start, place.machine, place.to_ms))
}

/// The stretches of the clock between two points of the records of the
/// other sessions of `session`'s PC that name a place there and reach into
/// the clock from `low` to `high`, see `record_showings`: of those that began
/// before `high` and ended after `low` or have not ended, and of those that
/// noted a step of the clock, whose record may reach past their start and
/// end, see `extent::strays`, read once for the batch in `strays`.
fn shown_on_device(
    conn: &Connection,
    session: &Session,
    (low, high): (i64, i64),
    strays: &Strays,
) -> Result<Vec<Showing>> {
    let format = |ms: i64| {
        DateTime::from_timestamp_millis(ms).map_or_else(String::new, integrity::format_timestamp)
    };
    let mut ids: std::collections::BTreeSet<String> = conn
        .prepare_cached(
            "SELECT id FROM sessions
                 WHERE device_id = ?1 AND started_at_wall < ?3
                   AND (ended_at_wall IS NULL OR ended_at_wall > ?2)",
        )?
        .query_map(
            params![session.device_id, format(low), format(high)],
            |row| row.get(0),
        )?
        .collect::<rusqlite::Result<_>>()?;
    let stray_showings = strays.on(conn, &session.device_id)?;
    ids.extend(stray_showings.keys().cloned());
    ids.remove(&session.id);
    let mut shown = Vec::new();
    for id in ids {
        let read;
        let of_session = if let Some(known) = stray_showings.get(&id) {
            known
        } else {
            read = record_showings(conn, &id, &session.device_id)?.unwrap_or_default();
            &read
        };
        shown.extend(
            of_session
                .iter()
                .filter(|(from, to, _)| to.wall_ms > low && from.wall_ms < high),
        );
    }
    Ok(shown)
}

/// The stretches of the clock between two points of the record of the
/// session `id` that name a place in one start of the PC `device_id`, see
/// `Showing`. A stretch after a step of the clock or where it stood still
/// or went back shows nothing. None where the session is gone or of
/// another PC.
fn record_showings(conn: &Connection, id: &str, device_id: &str) -> Result<Option<Vec<Showing>>> {
    let Some(session) = stored_session(conn, id).optional()? else {
        return Ok(None);
    };
    if session.device_id != device_id {
        return Ok(None);
    }
    let events = placing_events(conn, id)?;
    let until = if session.ended_at_wall.is_none() {
        last_point(&session, &events)
    } else {
        None
    };
    let mut shown = Vec::new();
    let Some((points, ..)) = record_until(&session, record_points(&events), until) else {
        return Ok(Some(shown));
    };
    let mut starts = Starts {
        device_id: &session.device_id,
        bound: Vec::new(),
    };
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        if to.skipped || to.wall_ms <= from.wall_ms {
            continue;
        }
        if let Some(place) = starts.between(&from, &to) {
            shown.push((from, to, place));
        }
    }
    Ok(Some(shown))
}

/// Stores the slices and stretches of a session that has none, with the
/// games that step aside, `stepping`, without the time it yields to copies
/// of its play, `yielded`, see `usage::copies::cut`, which stays in its
/// record but counts nowhere. That time keeps stretches of its own, which
/// count nothing and hold what it yields (`yielded_*`), so a read tells it
/// from the time set aside without placing the session again. An open
/// session is stored up to its last event, as no tracker here adds to it,
/// but for one the tracker here runs, which keeps none, as every read
/// places it up to the latest tick, see `sessions::running_here`. Time
/// added by hand takes its place from the records of the PC's other
/// sessions, those that noted a step of the clock read once in `strays`,
/// see `place_by_hand`.
fn place_session(
    conn: &Connection,
    session_id: &str,
    stepping: &Stepping,
    yielded: &[(i64, i64)],
    strays: &Strays,
) -> Result<()> {
    let Some(session) = stored_session(conn, session_id).optional()? else {
        return Ok(());
    };
    if crate::db::repo::sessions::runs_here(conn, &session)? {
        return Ok(());
    }
    let events = placing_events(conn, session_id)?;
    let until = if session.ended_at_wall.is_none() {
        last_point(&session, &events)
    } else {
        None
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut placed = placed_with_aside(&session, &events, until, |extent| {
        let mut aside = aside_stretches(conn, &session, extent, now_ms, stepping)?;
        aside.yielded = join_stretches(yielded.to_vec());
        Ok(aside)
    })?;
    if added_by_hand(conn, session_id)? {
        placed.spans = place_by_hand(conn, &session, placed.spans, strays)?;
    }
    let mut insert_span = conn.prepare_cached(
        "INSERT INTO play_spans (session_id, span_start, span_end, runtime_ms, active_ms, idle_ms,
                 timeline_boot, timeline_machine, timeline_start, timeline_end,
                 yielded_runtime_ms, yielded_active_ms, yielded_idle_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?;
    // A stretch of yielded time counts nothing and holds what it yields.
    let mut store = |span: &Span, counts: [i64; MEASURES], yields: [i64; MEASURES]| {
        insert_span.execute(params![
            session_id,
            span.start_ms,
            span.end_ms,
            counts[0],
            counts[1],
            counts[2],
            span.place.map(|place| place.start),
            span.place.map(|place| place.machine),
            span.place.map(|place| place.from_ms),
            span.place.map(|place| place.to_ms),
            yields[0],
            yields[1],
            yields[2]
        ])
    };
    for span in &placed.spans {
        store(span, span.amounts(), [0; MEASURES])?;
    }
    for span in &placed.yielded {
        store(span, [0; MEASURES], span.amounts())?;
    }
    let spans = placed.spans;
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
    let (stepping, strays) = (stepping_games(conn)?, Strays::default());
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
    let ids: Vec<String> = spans.iter().map(|(id, ..)| id.clone()).collect();
    // Whether a game steps aside changes no copy's cut.
    let cuts = copies::cuts_for(conn, Some(&ids))?;
    for id in &ids {
        rebuild_session_with(conn, id, &stepping, &cuts, &strays)?;
    }
    // The sessions around all of them, where they lay before, read once.
    let placed: Vec<(String, String, String)> = spans
        .iter()
        .map(|(_, start, end, device)| (start.clone(), end.clone(), device.clone()))
        .collect();
    let mut around = aside_sessions_around(conn, &placed, &stepping)?;
    for id in &ids {
        around.remove(id);
    }
    rebuild_around(conn, around, &stepping, &strays)
}

/// Builds the slices of every session again but those the tracker here
/// runs, see `place_session`. Returns how many sessions it went through.
pub fn rebuild_all(db: &Database) -> Result<usize> {
    db.with_transaction(rebuild_all_in)
}

/// `rebuild_all` on `conn`, as in a transaction of the caller.
pub(crate) fn rebuild_all_in(conn: &Connection) -> Result<usize> {
    conn.execute_batch("DELETE FROM play_slices; DELETE FROM play_spans;")?;
    // Launchers last, as they step aside where the games beside them placed
    // their time, and before them sessions added by hand, as their time set
    // aside follows where the time of other devices' sessions fell, which
    // never reads a launcher's.
    let (stepping, strays) = (stepping_games(conn)?, Strays::default());
    let mut ids: Vec<(String, bool, bool)> = {
        let mut stmt = conn.prepare(
            "SELECT sessions.id, sessions.game_id, EXISTS(SELECT 1 FROM session_events first
                 WHERE first.session_id = sessions.id AND first.event_type = 'added_manually')
             FROM sessions",
        )?;
        let rows = stmt.query_map([], |row| {
            let game_id: String = row.get(1)?;
            Ok((row.get(0)?, stepping.contains(&game_id), row.get(2)?))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    ids.sort_by_key(|(_, steps, by_hand)| (*steps, *by_hand));
    // The copies of phone play weighed once for all, each app at a time.
    let cuts = copies::cuts_for(conn, None)?;
    for (id, ..) in &ids {
        place_session(conn, id, &stepping, cuts.of(id), &strays)?;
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
    use crate::tracking::usage::USAGE_SOURCE;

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
    fn active_idle_fill_their_quarters() {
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
    fn same_kind_checkpoints_join_stretch() {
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
                    idle_ms: 0,
                    place: None,
                },
                Span {
                    start_ms: ms(&at(18, 10, 0)),
                    end_ms: ms(&at(18, 20, 0)),
                    runtime_ms: 10 * MINUTE,
                    active_ms: 0,
                    idle_ms: 10 * MINUTE,
                    place: None,
                },
            ]
        );
        assert_eq!(
            sum_of(&slices_from(&spans)),
            [20 * MINUTE, 10 * MINUTE, 10 * MINUTE]
        );
    }

    #[test]
    fn damaged_record_lands_at_end() {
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
        assert!(counters_at(&events, ms(&at(18, 15, 0)), None).is_some());
    }

    #[test]
    fn sleep_gap_gets_no_time() {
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
    fn set_back_keeps_earlier_play() {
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

    /// Played 18:00 to 18:30, the clock set back half an hour, played from
    /// 18:00 again to 18:10.
    fn set_back_at_half_past() -> [SessionEvent; 5] {
        [
            event(1, "started", &at(18, 0, 0), &serde_json::json!({})),
            event(
                2,
                "heartbeat",
                &at(18, 30, 0),
                &counters(30 * MINUTE, 30 * MINUTE, 0),
            ),
            event(
                3,
                "clock_step",
                &at(18, 0, 0),
                &serde_json::json!({ "step_ms": -30 * MINUTE }),
            ),
            event(
                4,
                "heartbeat",
                &at(18, 5, 0),
                &counters(35 * MINUTE, 35 * MINUTE, 0),
            ),
            event(
                5,
                "ended",
                &at(18, 10, 0),
                &counters(40 * MINUTE, 40 * MINUTE, 0),
            ),
        ]
    }

    fn runtime_by_quarter(slices: &[Slice]) -> Vec<(i64, i64)> {
        slices
            .iter()
            .map(|slice| (slice.start_ms, slice.runtime_ms))
            .collect()
    }

    #[test]
    fn step_back_leaves_no_lump() {
        let slices = slices_of(
            &session(
                &at(18, 0, 0),
                Some(&at(18, 10, 0)),
                [40 * MINUTE, 40 * MINUTE, 0],
            ),
            &set_back_at_half_past(),
            None,
            &[],
        );
        // Each part where the clock showed it, the earlier one past the end.
        assert_eq!(
            runtime_by_quarter(&slices),
            [
                (ms(&at(18, 0, 0)), 25 * MINUTE),
                (ms(&at(18, 15, 0)), 15 * MINUTE)
            ]
        );
    }

    #[test]
    fn step_ahead_skips_its_stretch() {
        // Played 18:00 to 18:10, the clock set ahead to 18:40, played on to 18:50.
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
                "clock_step",
                &at(18, 40, 0),
                &serde_json::json!({ "step_ms": 30 * MINUTE }),
            ),
            event(
                4,
                "ended",
                &at(18, 50, 0),
                &counters(20 * MINUTE, 20 * MINUTE, 0),
            ),
        ];
        let slices = slices_of(
            &session(
                &at(18, 0, 0),
                Some(&at(18, 50, 0)),
                [20 * MINUTE, 20 * MINUTE, 0],
            ),
            &events,
            None,
            &[],
        );
        assert_eq!(
            runtime_by_quarter(&slices),
            [
                (ms(&at(18, 0, 0)), 10 * MINUTE),
                (ms(&at(18, 30, 0)), 5 * MINUTE),
                (ms(&at(18, 45, 0)), 5 * MINUTE)
            ]
        );
    }

    #[test]
    fn trim_takes_later_repeated_moment() {
        // The clock stepped back, so the trimmed end came twice.
        let events = set_back_at_half_past();
        // 18:05 came twice, and the later one counts.
        assert_eq!(
            counters_at(&events, ms(&at(18, 5, 0)), None),
            Some([35 * MINUTE, 35 * MINUTE, 0])
        );
        // 18:20 came only before the step.
        assert_eq!(
            counters_at(&events, ms(&at(18, 20, 0)), None),
            Some([20 * MINUTE, 20 * MINUTE, 0])
        );
        // Cut there, the record keeps the first half hour and five minutes.
        let slices = slices_of(
            &session(
                &at(18, 0, 0),
                Some(&at(18, 5, 0)),
                [35 * MINUTE, 35 * MINUTE, 0],
            ),
            &events,
            None,
            &[],
        );
        assert_eq!(
            runtime_by_quarter(&slices),
            [
                (ms(&at(18, 0, 0)), 20 * MINUTE),
                (ms(&at(18, 15, 0)), 15 * MINUTE)
            ]
        );
    }

    #[test]
    fn later_end_takes_the_rest() {
        // Set back at 18:30 to 18:00, ended at 18:25 and its row at 18:20,
        // which the clock showed before the step too.
        let events = [
            event(1, "started", &at(18, 0, 0), &serde_json::json!({})),
            event(
                2,
                "heartbeat",
                &at(18, 20, 0),
                &counters(20 * MINUTE, 20 * MINUTE, 0),
            ),
            event(
                3,
                "heartbeat",
                &at(18, 30, 0),
                &counters(30 * MINUTE, 30 * MINUTE, 0),
            ),
            event(
                4,
                "clock_step",
                &at(18, 0, 0),
                &serde_json::json!({ "step_ms": -30 * MINUTE }),
            ),
            event(
                5,
                "heartbeat",
                &at(18, 10, 0),
                &counters(40 * MINUTE, 40 * MINUTE, 0),
            ),
            event(
                6,
                "ended",
                &at(18, 25, 0),
                &counters(55 * MINUTE, 55 * MINUTE, 0),
            ),
        ];
        let slices = slices_of(
            &session(
                &at(18, 0, 0),
                Some(&at(18, 20, 0)),
                [50 * MINUTE, 50 * MINUTE, 0],
            ),
            &events,
            None,
            &[],
        );
        assert_eq!(
            runtime_by_quarter(&slices),
            [
                (ms(&at(18, 0, 0)), 30 * MINUTE),
                (ms(&at(18, 15, 0)), 20 * MINUTE)
            ]
        );
    }

    #[test]
    fn corrected_session_ends_at_correction() {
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
    fn trimmed_by_hand_steps_aside() {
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
    fn trim_between_checkpoints_keeps_place() {
        // The time kept stays in the stretch where it fell.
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
                idle_ms: 30 * MINUTE,
                place: None,
            })
        );
        assert_eq!(
            sum_of(&slices_from(&spans)),
            [90 * MINUTE, 60 * MINUTE, 30 * MINUTE]
        );
    }

    #[test]
    fn by_hand_session_spreads_evenly() {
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
    fn running_session_reaches_latest_tick() {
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
    fn ending_stores_slices_version_rebuilds() {
        // A new slices version builds the stored slices and spans again.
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
    fn version_3_slices_build_again() {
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
    fn version_7_spans_get_places() {
        use crate::db::repo::settings;
        use crate::playtime::testing::Mark::Check;
        use crate::playtime::testing::{database, game, placed};

        let db = database();
        let one = game(&db, "One");
        let id = placed(
            &db,
            &one,
            "device",
            ("2026-10-01T18:00:00Z", 60 * MINUTE),
            &[Check(20, 20, 20)],
        );
        let places = || {
            db.with_conn(|conn| {
                conn.query_row(
                    "SELECT COUNT(timeline_boot) FROM play_spans WHERE session_id = ?1",
                    [&id],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(map_db)
            })
            .unwrap()
        };
        assert_eq!(places(), 1);
        // Version 7 kept no place.
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE play_spans SET timeline_boot = NULL, timeline_start = NULL,
                     timeline_end = NULL",
                [],
            )
            .map_err(map_db)
        })
        .unwrap();
        settings::set_setting(&db, PLAY_SLICES_VERSION_SETTING, "7").unwrap();
        assert_eq!(ensure_version(&db).unwrap(), 1);
        assert_eq!(places(), 1);
    }

    #[test]
    fn version_6_slices_build_again() {
        use crate::db::repo::settings;
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        let db = database();
        let one = game(&db, "One");
        // Set back ten minutes at 18:20, so its play lies past its end.
        let id = recorded(
            &db,
            &one,
            "device",
            "2026-10-01T18:00:00Z",
            &[Check(20, 20, 20), Step(20, -10), Check(25, 25, 25)],
        );
        // Version 6 placed no step of the clock.
        db.with_conn(|conn| {
            conn.execute("DELETE FROM play_slices WHERE session_id = ?1", [&id])
                .map_err(map_db)
        })
        .unwrap();
        settings::set_setting(&db, PLAY_SLICES_VERSION_SETTING, "6").unwrap();
        assert_eq!(ensure_version(&db).unwrap(), 1);
        assert_eq!(counted(&db, &id), 25 * MINUTE);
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
    fn open_spans_end_where_counted() {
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
            // Stored up to its last event, as a merge that brings it stores it.
            rebuild_session(conn, &open.id)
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
            rebuild_session(conn, &open.id)
        })
        .unwrap();
        rebuild_aside_around_spans(&db, &before).unwrap();
        assert_eq!(counted(&db), 30 * MINUTE);
        ledger::act_as(None);
    }

    #[test]
    fn bad_metadata_never_blocks_ending() {
        // The game's stored metadata is not JSON.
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
    fn counters_read_from_surrounding_points() {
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
            counters_at(&events, ms(&at(18, 15, 0)), None),
            Some([15 * MINUTE, 15 * MINUTE, 0])
        );
        assert_eq!(
            counters_at(&events, ms(&at(18, 45, 0)), None),
            Some([45 * MINUTE, 30 * MINUTE, 15 * MINUTE])
        );
        // Asleep from 19:00 to 21:00, so nothing grew in between.
        assert_eq!(
            counters_at(&events, ms(&at(20, 0, 0)), None),
            Some([60 * MINUTE, 30 * MINUTE, 30 * MINUTE])
        );
        assert_eq!(counters_at(&events, ms(&at(17, 0, 0)), None), None);
        // Without checkpoints nothing tells where the time fell.
        assert_eq!(
            counters_at(
                &[events[0].clone(), events[4].clone()],
                ms(&at(18, 15, 0)),
                None
            ),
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
    fn by_hand_counts_beside_idle() {
        // Added by hand on a laptop beside a game running here, idle after 20 minutes.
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
    fn discarded_session_has_no_slices() {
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

    /// The runtime the slices of `session_id` count.
    fn counted(db: &Database, session_id: &str) -> i64 {
        db.with_conn(|conn| {
            conn.query_row(
                "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices WHERE session_id = ?1",
                [session_id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(map_db)
        })
        .unwrap()
    }

    /// A session of a launcher from 18:00 and those of games beside it on
    /// this PC, each a start, its place on the PC's timeline in minutes, see
    /// `testing::placed`, none as of an older version, and its marks. With
    /// what the launcher counts, recorded first and last and after a
    /// rebuild of all.
    fn launcher_counts(
        launcher: (Option<i64>, &[crate::playtime::testing::Mark]),
        games: &[(&str, Option<i64>, &[crate::playtime::testing::Mark])],
    ) -> Vec<i64> {
        use crate::integrity::ledger;
        use crate::playtime::testing::{database, game, placed, recorded};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let record = |db: &Database,
                      game_id: &str,
                      start: &str,
                      since: Option<i64>,
                      marks: &[crate::playtime::testing::Mark]| match since {
            Some(since) => placed(db, game_id, "device", (start, since * MINUTE), marks),
            None => recorded(db, game_id, "device", start, marks),
        };
        let mut counts = Vec::new();
        for launcher_first in [true, false] {
            let db = database();
            let client = game(&db, "Client");
            crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
            let start = "2026-10-02T18:00:00Z";
            let mut id = None;
            if launcher_first {
                id = Some(record(&db, &client, start, launcher.0, launcher.1));
            }
            for (index, &(game_start, since, marks)) in games.iter().enumerate() {
                let match_game = game(&db, &format!("Match {index}"));
                record(&db, &match_game, game_start, since, marks);
            }
            let id = id.unwrap_or_else(|| record(&db, &client, start, launcher.0, launcher.1));
            counts.push(counted(&db, &id) / MINUTE);
            rebuild_all(&db).unwrap();
            counts.push(counted(&db, &id) / MINUTE);
        }
        ledger::act_as(None);
        counts
    }

    #[test]
    fn launcher_yields_past_step_back() {
        use crate::playtime::testing::Mark::{Check, Step};
        // Both set back two minutes at 18:29. The game from 18:20 ends at
        // 18:28 with its play up to 18:29 before the step, where the
        // launcher steps aside once, as each pass of it ran beside the
        // game's pass of its time alone.
        let counts = launcher_counts(
            (
                Some(60),
                &[Check(29, 29, 29), Step(29, -2), Check(40, 40, 40)],
            ),
            &[(
                "2026-10-02T18:20:00Z",
                Some(80),
                &[Check(9, 9, 9), Step(9, -2), Check(10, 10, 10)],
            )],
        );
        assert_eq!(counts, [30; 4]);
    }

    #[test]
    fn unplaced_launcher_yields_by_clock() {
        use crate::playtime::testing::Mark::{Check, Step};
        // As above by older versions, which name no place: by the clock the
        // launcher's pass after the step steps aside for the game's pass
        // before it too, a minute it did not run beside.
        let counts = launcher_counts(
            (None, &[Check(29, 29, 29), Step(29, -2), Check(40, 40, 40)]),
            &[(
                "2026-10-02T18:20:00Z",
                None,
                &[Check(9, 9, 9), Step(9, -2), Check(10, 10, 10)],
            )],
        );
        assert_eq!(counts, [29; 4]);
    }

    #[test]
    fn launcher_yields_to_inverted_session() {
        use crate::playtime::testing::Mark::{Check, Step};
        // Both set back half an hour at 18:45. The game from 18:35 ends at
        // 18:17, before its start. Each pass of the launcher steps aside for
        // the pass of the game it ran beside, not for both passes of the
        // game between 18:15 and 18:17.
        let counts = launcher_counts(
            (
                Some(60),
                &[Check(45, 45, 45), Step(45, -30), Check(60, 60, 60)],
            ),
            &[(
                "2026-10-02T18:35:00Z",
                Some(95),
                &[Check(10, 10, 10), Step(10, -30), Check(12, 12, 12)],
            )],
        );
        assert_eq!(counts, [48; 4]);
    }

    #[test]
    fn launcher_yields_in_each_showing() {
        use crate::playtime::testing::Mark::{Check, Step};
        // Set back an hour at 19:00 and on up to 18:50. A game from 18:10 to
        // 18:25 ran in its first hour, another from 18:15 to 18:20 by the
        // clock in its second, so each lies wholly inside the stretch its
        // clock showed twice, and the launcher steps aside in each pass for
        // the game it ran beside alone.
        let counts = launcher_counts(
            (
                Some(60),
                &[Check(60, 60, 60), Step(60, -60), Check(110, 110, 110)],
            ),
            &[
                ("2026-10-02T18:10:00Z", Some(70), &[Check(15, 15, 15)]),
                ("2026-10-02T18:15:00Z", Some(135), &[Check(5, 5, 5)]),
            ],
        );
        assert_eq!(counts, [90; 4]);
    }

    #[test]
    fn missed_restart_never_steps_aside() {
        use crate::playtime::testing::Mark::Check;
        // The launcher ran from 18:00, an hour after the PC started. Windows'
        // count of starts missed a restart, after which the clock stood
        // behind, so a game from 18:25 by the clock names the same start and
        // a place the launcher's first ten minutes covered. Their clocks, 25
        // minutes apart there, tell the two starts apart, which never ran
        // together.
        let counts = launcher_counts(
            (Some(60), &[Check(30, 30, 30)]),
            &[("2026-10-02T18:25:00Z", Some(60), &[Check(10, 10, 10)])],
        );
        assert_eq!(counts, [30; 4]);
    }

    #[test]
    fn restart_never_steps_aside() {
        use crate::integrity::ledger;
        use crate::playtime::testing::Mark::Check;
        use crate::playtime::testing::{Began, database, game, placed, placed_as};

        ledger::act_as(Some(&ledger::test_pc("device")));
        // The launcher from 18:00 to 18:30, then a restart after which the
        // clock stood an hour behind, as with a hardware clock left in UTC,
        // and a game from 18:00 to 18:20 by that clock, `began` there.
        let launcher_counts = |began: Began| {
            let db = database();
            let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
            crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
            let start = ("2026-10-02T18:00:00Z", 60 * MINUTE);
            let id = placed(&db, &client, "device", start, &[Check(30, 30, 30)]);
            placed_as(
                &db,
                &match_game,
                "device",
                start.0,
                &[Check(20, 20, 20)],
                began,
            );
            let first = counted(&db, &id) / MINUTE;
            rebuild_all(&db).unwrap();
            assert_eq!(counted(&db, &id) / MINUTE, first);
            first
        };
        // Two starts of one machine never ran together.
        let restarted = Began {
            boot: "1122334455667788",
            ..Began::at(5 * MINUTE)
        };
        assert_eq!(launcher_counts(restarted), 30);
        // Another machine that took the PC over compares on the clock.
        let taken = Began {
            machine: "99aabbccddeeff00",
            ..restarted
        };
        assert_eq!(launcher_counts(taken), 10);
        ledger::act_as(None);
    }

    #[test]
    fn places_ignore_runtime_jumps() {
        use crate::playtime::testing::Mark::Check;
        use crate::playtime::testing::{database, game, placed};

        let db = database();
        let one = game(&db, "One");
        // From an hour after the PC started, its runtime ran five minutes
        // ahead of the clock between 18:10 and 18:20, as a monotonic clock
        // that jumped counts.
        let id = placed(
            &db,
            &one,
            "device",
            ("2026-10-02T18:00:00Z", 60 * MINUTE),
            &[Check(10, 10, 10), Check(20, 25, 25)],
        );
        let ends: Vec<Option<i64>> = db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT timeline_end FROM play_spans WHERE session_id = ?1 ORDER BY span_start",
                )?;
                let rows = stmt.query_map([&id], |row| row.get(0));
                rows?.collect::<rusqlite::Result<_>>().map_err(map_db)
            })
            .unwrap();
        assert_eq!(ends.last(), Some(&Some(80 * MINUTE)));
    }

    #[test]
    fn damaged_place_reads_none() {
        let read = |ms: i64| {
            place_of(
                &serde_json::json!({
                    "place": { "boot": "00112233aabbccdd", "machine": "8899aabbccddeeff", "ms": ms }
                })
                .to_string(),
            )
        };
        assert!(read(5).is_some());
        assert_eq!(read(-1), None);
        assert_eq!(read(PLACE_MAX_MS + 1), None);
        // Nor one without its machine, which compares on the clock.
        let without = serde_json::json!({ "place": { "boot": "00112233aabbccdd", "ms": 5 } });
        assert_eq!(place_of(&without.to_string()), None);
    }

    #[test]
    fn spans_keep_their_place() {
        use crate::playtime::testing::Mark::{Check, Gap};
        use crate::playtime::testing::{database, game, placed};

        let db = database();
        let one = game(&db, "One");
        // From an hour after the PC started, asleep from 18:20 to 19:20.
        let id = placed(
            &db,
            &one,
            "device",
            ("2026-10-02T18:00:00Z", 60 * MINUTE),
            &[Check(20, 20, 20), Gap(80), Check(90, 30, 30)],
        );
        let stored: Vec<(i64, i64, i64)> = db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT span_start, timeline_start, timeline_end FROM play_spans
                         WHERE session_id = ?1 ORDER BY span_start",
                )?;
                let rows = stmt.query_map([&id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)));
                rows?.collect::<rusqlite::Result<_>>().map_err(map_db)
            })
            .unwrap();
        // The sleep moves the timeline as far as the clock.
        assert_eq!(
            stored,
            [
                (ms(&at(18, 0, 0)), 60 * MINUTE, 80 * MINUTE),
                (ms(&at(19, 20, 0)), 140 * MINUTE, 150 * MINUTE),
            ]
        );
    }

    #[test]
    fn added_yields_past_step_back() {
        // Time added by hand here, covered by a laptop's play set back past its end.
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let match_game = game(&db, "Match");
        // Added here for half a minute, which the laptop's play covers
        // once its record comes in.
        let added = corrections::add_manual_session(
            &db,
            &match_game,
            "device",
            "2026-10-02T18:28:15.000Z",
            MINUTE / 2,
            "Played",
            None,
        )
        .unwrap()
        .id;
        // On the laptop from 18:20, set back two minutes at 18:29, so its
        // play reaches past its end at 18:28.
        recorded(
            &db,
            &match_game,
            "laptop",
            "2026-10-02T18:20:00Z",
            &[Check(9, 9, 9), Step(9, -2), Check(10, 10, 10)],
        );
        assert_eq!(counted(&db, &added), 0);
        // Built again with the recorded session first.
        rebuild_all(&db).unwrap();
        assert_eq!(counted(&db, &added), 0);
        ledger::act_as(None);
    }

    #[test]
    fn by_hand_meets_later_pass() {
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, placed};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
        // Added by hand from 17:10 to 17:40.
        let added = corrections::add_manual_session(
            &db,
            &match_game,
            "device",
            "2026-10-02T17:10:00.000Z",
            30 * MINUTE,
            "Played",
            None,
        )
        .unwrap()
        .id;
        // The launcher from 17:00, set back an hour at 18:00 and on up to
        // 17:50, the later pass of the clock the time added by hand takes
        // its place in, so the launcher steps aside for it there alone.
        let id = placed(
            &db,
            &client,
            "device",
            ("2026-10-02T17:00:00Z", 60 * MINUTE),
            &[Check(60, 60, 60), Step(60, -60), Check(110, 110, 110)],
        );
        let places = |db: &Database| -> Vec<(Option<i64>, Option<i64>)> {
            db.with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT timeline_start, timeline_end FROM play_spans WHERE session_id = ?1",
                )?;
                let rows = stmt.query_map([&added], |row| Ok((row.get(0)?, row.get(1)?)))?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            })
            .unwrap()
        };
        // Where the later pass showed it, 70 to 100 minutes into the
        // launcher, which began an hour into the start.
        let later = [(Some(130 * MINUTE), Some(160 * MINUTE))];
        assert_eq!(places(&db), later);
        assert_eq!(counted(&db, &id) / MINUTE, 80);
        rebuild_all(&db).unwrap();
        assert_eq!(places(&db), later);
        assert_eq!(counted(&db, &id) / MINUTE, 80);
        assert_eq!(counted(&db, &added) / MINUTE, 30);
        ledger::act_as(None);
    }

    #[test]
    fn stray_launcher_places_by_hand() {
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, placed};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
        // Added by hand from 15:30 to 16:00, where no session ran yet.
        let added = corrections::add_manual_session(
            &db,
            &match_game,
            "device",
            "2026-10-02T15:30:00.000Z",
            30 * MINUTE,
            "Played",
            None,
        )
        .unwrap()
        .id;
        // The launcher from 17:00, set back two hours at 17:30, on to 16:00,
        // set back half an hour and on to 16:00 again, whose last pass the
        // time added by hand takes. Its close places that time, so the
        // launcher steps aside in that pass alone, before any rebuild.
        let id = placed(
            &db,
            &client,
            "device",
            ("2026-10-02T17:00:00Z", 60 * MINUTE),
            &[
                Check(30, 30, 30),
                Step(30, -120),
                Check(60, 60, 60),
                Step(60, -30),
                Check(90, 90, 90),
            ],
        );
        assert_eq!(counted(&db, &id) / MINUTE, 60);
        assert_eq!(counted(&db, &added) / MINUTE, 30);
        rebuild_all(&db).unwrap();
        assert_eq!(counted(&db, &id) / MINUTE, 60);
        ledger::act_as(None);
    }

    #[test]
    fn merge_places_games_before_launchers() {
        use crate::integrity::ledger;
        use crate::playtime::testing::{database, game, played};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
        let launcher = played(&db, &client, "2026-10-02T18:00:00Z", 60);
        let session = played(&db, &match_game, "2026-10-02T18:20:00Z", 20);
        // A merge brings both, the launcher first.
        db.with_transaction(|conn| {
            conn.execute_batch("DELETE FROM play_slices; DELETE FROM play_spans;")?;
            rebuild_merged_in(conn, &[&launcher, &session], &[], &[])
        })
        .unwrap();
        assert_eq!(counted(&db, &launcher), 40 * MINUTE);
        ledger::act_as(None);
    }

    #[test]
    fn trim_rebuilds_launchers_beside_it() {
        // The trimmed game's play reached past its end as its clock stepped back.
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
        // From 18:20, set back five minutes at 18:29, ended at 18:25.
        let session = recorded(
            &db,
            &match_game,
            "device",
            "2026-10-02T18:20:00Z",
            &[Check(9, 9, 9), Step(9, -5), Check(10, 10, 10)],
        );
        // The launcher from 18:26 to 18:28, before the step, steps aside.
        let launcher = recorded(
            &db,
            &client,
            "device",
            "2026-10-02T18:26:00Z",
            &[Check(2, 2, 2)],
        );
        assert_eq!(counted(&db, &launcher), 0);
        // Cut to end at 18:22, the game no longer ran beside it.
        corrections::trim_session(&db, &session, "2026-10-02T18:22:00.000Z", "Left it on").unwrap();
        assert_eq!(counted(&db, &launcher), 2 * MINUTE);
        ledger::act_as(None);
    }

    #[test]
    fn launcher_yields_to_by_hand() {
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        use crate::playtime::testing::{database, game, played};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
        let launcher = played(&db, &client, "2026-10-02T18:00:00Z", 60);
        let added = corrections::add_manual_session(
            &db,
            &match_game,
            "device",
            "2026-10-02T18:20:00.000Z",
            20 * MINUTE,
            "Played",
            None,
        )
        .unwrap()
        .id;
        assert_eq!(counted(&db, &launcher), 40 * MINUTE);
        rebuild_all(&db).unwrap();
        assert_eq!(counted(&db, &launcher), 40 * MINUTE);
        // A merge that brings both, the launcher first.
        db.with_transaction(|conn| {
            conn.execute_batch("DELETE FROM play_slices; DELETE FROM play_spans;")?;
            rebuild_merged_in(conn, &[&launcher, &added], &[], &[])
        })
        .unwrap();
        assert_eq!(counted(&db, &launcher), 40 * MINUTE);
        ledger::act_as(None);
    }

    #[test]
    fn by_hand_aside_rebuilds_launchers() {
        // Time added by hand is set aside once a laptop recorded the same play.
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        use crate::playtime::testing::Mark::Check;
        use crate::playtime::testing::{database, game, played, recorded};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
        let launcher = played(&db, &client, "2026-10-02T18:00:00Z", 60);
        corrections::add_manual_session(
            &db,
            &match_game,
            "device",
            "2026-10-02T18:20:00.000Z",
            20 * MINUTE,
            "Played",
            None,
        )
        .unwrap();
        assert_eq!(counted(&db, &launcher), 40 * MINUTE);
        // The laptop recorded that play, so the time added here counts
        // nowhere, and the launcher here steps aside for no game.
        recorded(
            &db,
            &match_game,
            "laptop",
            "2026-10-02T18:20:00Z",
            &[Check(20, 20, 20)],
        );
        assert_eq!(counted(&db, &launcher), 60 * MINUTE);
        ledger::act_as(None);
    }

    #[test]
    fn capped_recovery_stops_at_end() {
        // Recovered at 18:20, where the ledger last vouched for it, with a
        // checkpoint at 18:30 past that.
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
                "heartbeat",
                &at(18, 30, 0),
                &counters(30 * MINUTE, 30 * MINUTE, 0),
            ),
            event(
                4,
                "recovered",
                &at(19, 0, 0),
                &serde_json::json!({
                    "ended_at_wall": at(18, 20, 0),
                    "runtime_ms": 20 * MINUTE,
                    "active_ms": 20 * MINUTE,
                    "idle_ms": 0,
                }),
            ),
        ];
        let recovered = session(
            &at(18, 0, 0),
            Some(&at(18, 20, 0)),
            [20 * MINUTE, 20 * MINUTE, 0],
        );
        let spans = spans_of(&recovered, &events, None, &[]);
        assert_eq!(
            spans.last().map(|span| span.end_ms),
            Some(ms(&at(18, 20, 0)))
        );
        assert_eq!(
            record_stretches(&events),
            Some(vec![(ms(&at(18, 0, 0)), ms(&at(18, 20, 0)), 0)])
        );
        assert_eq!(counters_at(&events, ms(&at(18, 25, 0)), None), None);
    }

    #[test]
    fn pause_keeps_offset_before() {
        // Asleep from 18:20 for twenty minutes, in which the clock was set a
        // minute ahead, so it woke at 18:41.
        let events = [
            event(1, "started", &at(18, 0, 0), &serde_json::json!({})),
            event(
                2,
                "heartbeat",
                &at(18, 20, 0),
                &counters(20 * MINUTE, 20 * MINUTE, 0),
            ),
            event(
                3,
                "tracking_gap",
                &at(18, 41, 0),
                &serde_json::json!({ "wall_gap_ms": 21 * MINUTE, "clock_step_ms": MINUTE }),
            ),
            event(
                4,
                "heartbeat",
                &at(19, 0, 0),
                &counters(39 * MINUTE, 39 * MINUTE, 0),
            ),
        ];
        // The pause lies at the offset before, so the two meet at 18:41.
        assert_eq!(
            record_stretches(&events),
            Some(vec![
                (ms(&at(18, 0, 0)), ms(&at(18, 41, 0)), 0),
                (ms(&at(18, 41, 0)), ms(&at(19, 0, 0)), MINUTE),
            ])
        );
        let twenty = [20 * MINUTE, 20 * MINUTE, 0];
        assert_eq!(
            counters_at(&events, ms(&at(18, 30, 0)), Some(0)),
            Some(twenty)
        );
        assert_eq!(counters_at(&events, ms(&at(18, 30, 0)), Some(MINUTE)), None);
    }

    #[test]
    fn steps_aside_for_running_strays() {
        use crate::integrity::ledger;
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded, running};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
        // Running from 18:40, set back half an hour at 18:50, so its play
        // reaches back to 18:20 and on.
        running(
            &db,
            &match_game,
            "device",
            "2026-10-02T18:40:00Z",
            &[Check(5, 5, 5), Step(10, -30), Check(11, 11, 11)],
        );
        // The launcher from 18:22 to 18:30 after the step ran beside it.
        let launcher = recorded(
            &db,
            &client,
            "device",
            "2026-10-02T18:22:00Z",
            &[Check(8, 8, 8)],
        );
        assert_eq!(counted(&db, &launcher), 0);
        ledger::act_as(None);
    }

    #[test]
    fn stray_launcher_rebuilt_on_trim() {
        // The launcher's set back pass ran beside a game whose session got trimmed.
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
        // The game from 18:10 to 18:30, in the launcher's second pass.
        let session = recorded(
            &db,
            &match_game,
            "device",
            "2026-10-02T18:10:00Z",
            &[Check(1, 1, 1), Check(20, 20, 20)],
        );
        // From 18:30, set back half an hour at 18:40, ended at 18:30: its
        // second pass from 18:10 steps aside in full.
        let launcher = recorded(
            &db,
            &client,
            "device",
            "2026-10-02T18:30:00Z",
            &[Check(10, 10, 10), Step(10, -30), Check(30, 30, 30)],
        );
        assert_eq!(counted(&db, &launcher), 10 * MINUTE);
        // Cut to end at 18:11, the game ran beside it a minute.
        corrections::trim_session(&db, &session, "2026-10-02T18:11:00.000Z", "Left it on").unwrap();
        assert_eq!(counted(&db, &launcher), 29 * MINUTE);
        ledger::act_as(None);
    }

    #[test]
    fn capped_end_cuts_where_reached() {
        // Capped at 10 minutes, reached at 18:10, which the clock showed
        // again after it was set back at 18:20.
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
                "heartbeat",
                &at(18, 20, 0),
                &counters(20 * MINUTE, 20 * MINUTE, 0),
            ),
            event(4, "clock_step", &at(18, 5, 0), &serde_json::json!({})),
            event(
                5,
                "heartbeat",
                &at(18, 15, 0),
                &counters(30 * MINUTE, 30 * MINUTE, 0),
            ),
            event(
                6,
                "recovered",
                &at(19, 0, 0),
                &serde_json::json!({
                    "ended_at_wall": at(18, 10, 0),
                    "runtime_ms": 10 * MINUTE,
                    "active_ms": 10 * MINUTE,
                    "idle_ms": 0,
                }),
            ),
        ];
        let recovered = session(
            &at(18, 0, 0),
            Some(&at(18, 10, 0)),
            [10 * MINUTE, 10 * MINUTE, 0],
        );
        let spans: Vec<(i64, i64)> = spans_of(&recovered, &events, None, &[])
            .iter()
            .map(|span| (span.start_ms, span.end_ms))
            .collect();
        assert_eq!(spans, [(ms(&at(18, 0, 0)), ms(&at(18, 10, 0)))]);
        assert_eq!(
            wall_at_runtime(&events[..5], 25 * MINUTE),
            Some(ms(&at(18, 10, 0)))
        );
    }
}
