// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The journal's week: each day's strip and time played, the part of every
//! session on each day it ran, the numbers of the week's sentence, its
//! status changes and its marks. Beside it what the other pages share with
//! it: the play before each line, see `before_lines`, the order play is
//! read in, see `play_order`, the folds of copies of a phone's play, see
//! `fold_listed`, and each game's time and part of a stretch, see
//! `game_times` and `split_times`, which the stats and a month take too.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Datelike, NaiveDate, TimeDelta, TimeZone, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::constants::{
    DAYS_PER_WEEK, SESSION_RECORD_MIN_MS, SESSION_SPREAD_MAX_MS, STORED_TIME_SLACK_MS,
};
use crate::db::connection::Database;
use crate::db::models::{EarlierPlaytime, Session};
use crate::db::repo::annotations::{STATUS_NONE, counted_changes};
use crate::db::repo::games;
use crate::db::repo::sessions::{check_read, row_to_session};
use crate::earlier::shown_earlier_playtime_in;
use crate::error::Result;
use crate::integrity;
use crate::playtime::extent::{Ends, play_ends};
use crate::playtime::milestones::{
    GameMilestones, Milestone, OnceRead, PlayRead, RecordRead, milestones_in, note_records,
    sort_marks,
};
use crate::playtime::slices::{Span, apportion, slice_of, span_columns, span_from, wall_ms};
use crate::playtime::strip::{PlayRun, SideBySideGroup, StripPart, play_runs, side_by_side};
use crate::playtime::totals::{
    DayTotals, SharedAt, Sharing, counted_until, day_start_ms, day_totals_in, first_line_ms,
    name_holders_among, running_ids, running_spans, show_counted_in, show_linked_games,
};
use crate::tracking::live::LiveSessions;
use crate::tracking::usage::copies::{CopiesRead, OwnCopy};

/// The part of a session that ran on one local day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct DayShare {
    /// "2026-10-05".
    pub day: String,
    /// Where the part starts and ends on the clock, inside the day, in
    /// milliseconds since 1970 in UTC.
    pub start_ms: i64,
    pub end_ms: i64,
    /// The session's time that counts on this day, from where it happened.
    pub runtime_ms: i64,
    /// The session counted time on an earlier day.
    pub from_before: bool,
    /// The session counts time on a later day.
    pub into_next: bool,
}

/// A game's time over some days.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct GameTime {
    pub game_id: String,
    pub runtime_ms: i64,
    pub active_ms: i64,
    pub idle_ms: i64,
}

/// The game played most over some days: the one with the most of their
/// active time, then of their time played, each game's part as
/// `DayTotals::split` gives it, then the smaller id. Hidden games count,
/// so a page that shares never names another game as played most.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct TopGame {
    pub game_id: String,
    /// The player hid it from the library.
    pub hidden: bool,
}

/// A status the player gave a game in the week.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct WeekStatusChange {
    pub id: String,
    /// The game shown.
    pub game_id: String,
    pub status: String,
    pub changed_at: String,
    /// The game's counted time up to the change, as the stats count it,
    /// with its playtime from before Vaultime.
    pub played_before_ms: i64,
}

/// One day of the journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "JournalDayPlay"))]
pub struct JournalDay {
    /// "2026-10-05".
    pub day: String,
    /// Clock time with a game running, games side by side counted once.
    pub played_ms: i64,
    /// Sessions that started on this day, in the order they started.
    pub session_ids: Vec<String>,
    /// Every session's parts on the strip, in the order they began.
    pub parts: Vec<StripPart>,
    pub runs: Vec<PlayRun>,
    pub side_by_side: Vec<SideBySideGroup>,
}

/// A week of the journal.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "JournalWeekPlay"))]
pub struct JournalWeek {
    /// Days with play or with sessions that started on them, newest first.
    pub days: Vec<JournalDay>,
    /// Each session with time in the week, cut at local midnights, a share
    /// for each day it counts time on and for the day it started, in the
    /// order of the days, so after a step back of its clock a day before the
    /// one it started on may come first.
    pub shares: BTreeMap<String, Vec<DayShare>>,
    /// Games that played in the week, in the order they first showed up.
    pub games: Vec<String>,
    /// Clock time with a game running, games side by side counted once.
    pub played_ms: i64,
    /// Each game's part of the week's time played, which adds up to it, the
    /// game played most first.
    pub split: Vec<GameTime>,
    /// The game played most in the week.
    pub top_game: Option<TopGame>,
    /// Sessions that started in the week.
    pub sessions_count: usize,
    pub days_played: usize,
    /// The day with the most time played, the latest on a tie.
    pub longest_day: Option<String>,
    /// Sessions that began in another week and counted in it: before it, or
    /// after it where their clock was set back into it.
    pub carried_over: usize,
    /// Copies of a phone's play that count nothing in the week, by the
    /// session whose line they fold into, the copy of their play that holds
    /// the most of their time there, see `usage::copies::cut`. They have no
    /// line of their own. One whose time no copy in the week holds folds
    /// into the line of a copy a correction pairs it with, see
    /// `fold_copies`, and else has none at all.
    pub copies: BTreeMap<String, Vec<String>>,
    /// By line, the copy this device read among those folded into it that
    /// covers all the line shows, which a correction from the line
    /// corrects, see `usage::copies::CopiesRead::own_copies`.
    pub own_copies: BTreeMap<String, OwnCopy>,
    /// Of a line and the copies folded into it, each a correction wrote of
    /// another of them, with the session it corrects, see
    /// `usage::copies::CopiesRead::corrections_in`.
    pub corrects: BTreeMap<String, String>,
    /// Statuses given in the week, oldest first, without cleared ones.
    pub status_changes: Vec<WeekStatusChange>,
    /// The sessions the week shows, the copies folded into a line among
    /// them, as every page shows a session: what counts of it with the
    /// parts that count elsewhere, its game as shown, its check and where
    /// another device holds it open. Read with the rest of the week, so its
    /// lines and its numbers agree.
    pub sessions: Vec<Session>,
    /// For each session with a line in the week, what the play of its game
    /// before it holds, which the line's wording compares it with, read
    /// with the rest, so a line never weighs its session against play of
    /// another read.
    pub before: BTreeMap<String, PlayBefore>,
    /// Where the journal reaches back to, which no week before reaches: the
    /// start of the first session, as it lists sessions that count nothing
    /// too, or play a clock set back placed before it, see
    /// `totals::first_line_ms`.
    pub first_start: Option<String>,
    /// The marks the week's sessions made on its days, oldest first, read
    /// with the rest, see `playtime::milestones`. A mark of a copy folded
    /// into another line shows under that line, see `copies`.
    pub milestones: Vec<Milestone>,
}

/// What the play of a session's game, as shown, held before the session
/// began, see `before_lines`: the sessions that are play and began
/// earlier, a first look where there are none and no playtime from before
/// Vaultime, or a return. Hour marks and records are marks of their own,
/// see `playtime::milestones`. The journal's lines and the list of every
/// session take it from the core.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct PlayBefore {
    pub sessions_count: usize,
    /// When the one that began last of them began.
    pub previous_start: Option<String>,
    /// Where the play of all of them ended at the latest, an open one's up
    /// to where it counts, see `extent::play_ends`, as one of another
    /// device may end after the one that began last.
    pub previous_end: Option<String>,
    /// The game's playtime from before Vaultime.
    pub earlier_ms: i64,
}

/// What a week reads in its one transaction, see `journal_week`.
struct WeekRead {
    placed: Vec<Placed>,
    copies: Folded,
    totals: DayTotals,
    status_changes: Vec<WeekStatusChange>,
    top_game: Option<TopGame>,
    sessions: Vec<Session>,
    sharing: Sharing,
    before: BTreeMap<String, PlayBefore>,
    first_start: Option<String>,
    /// None for a week without sessions.
    milestones: Option<WeekMarks>,
}

/// The marks of a week's sessions as read in its transaction, but for the
/// records, which wait for the checks of the sessions before them that the
/// read did not know, run after it, see `WeekMarks::checked`.
struct WeekMarks {
    found: BTreeMap<String, GameMilestones>,
    records: RecordRead,
    /// The sessions read before the week's, counted, with their checks as
    /// known, see `known_checks`.
    sessions: Vec<Session>,
    shown_as: HashMap<String, String>,
    earlier_ms: HashMap<String, i64>,
    before_vaultime: Vec<EarlierPlaytime>,
    shared_at: SharedAt,
    games: BTreeSet<String>,
    play_ends: HashMap<String, i64>,
    /// Those whose check was not known, the rows of those that may weigh
    /// against a record of the week as read, and the generation of the
    /// checks the read knew.
    unchecked: HashSet<String>,
    to_check: Vec<Session>,
    generation: u64,
    /// The week's sessions and its local days, whose marks it shows.
    ids: HashSet<String>,
    days: HashSet<String>,
}

impl WeekMarks {
    /// The marks with the records, once the sessions that may weigh against
    /// a record of the week are checked on the readers of `db`, by the local
    /// days of `tz`, oldest first.
    fn checked<Tz: TimeZone>(mut self, db: &Database, tz: &Tz) -> Result<Vec<Milestone>> {
        let reasons = check_read(db, &self.to_check, self.generation)?;
        for session in &mut self.sessions {
            let Some(reason) = reasons.get(&session.id) else {
                continue;
            };
            if reason.is_some() {
                session.integrity_status = integrity::STATUS_SUSPICIOUS.into();
            }
            self.unchecked.remove(&session.id);
        }
        let marked: HashSet<&str> = self.ids.iter().map(String::as_str).collect();
        let read = PlayRead {
            sessions: &self.sessions,
            shown_as: &self.shown_as,
            earlier_ms: &self.earlier_ms,
            before_vaultime: &self.before_vaultime,
            shared_at: &self.shared_at,
            games: Some(&self.games),
            marked: Some(&marked),
            play_ends: &self.play_ends,
        };
        note_records(&mut self.found, tz, &read, &self.records, &self.unchecked);
        let mut milestones: Vec<Milestone> = self
            .found
            .into_values()
            .flat_map(|game| game.reached)
            .filter(|mark| {
                mark.session_id
                    .as_deref()
                    .is_some_and(|id| self.ids.contains(id))
                    && mark.day.as_ref().is_some_and(|day| self.days.contains(day))
            })
            .collect();
        sort_marks(&mut milestones);
        Ok(milestones)
    }
}

/// A session as the journal places it.
struct Placed {
    session: Session,
    /// The game it counts as.
    game_id: String,
    start_ms: i64,
    /// Up to now for a session running here, up to its last event for one
    /// another PC left running.
    end_ms: i64,
    running_here: bool,
    counts: bool,
    /// Where the strip draws it: where its counted time fell, see
    /// `parts_of`, from its stored stretches, or for a session the tracker
    /// here runs from those placed now, so without what a game that steps
    /// aside set aside and what a copy of a phone's play yields to another
    /// copy.
    parts: Vec<(i64, i64)>,
    /// Where its counted time fell.
    spans: Vec<Span>,
}

/// The local day `ms` falls in.
pub(crate) fn local_day<Tz: TimeZone>(tz: &Tz, ms: i64) -> Option<NaiveDate> {
    Some(
        DateTime::<Utc>::from_timestamp_millis(ms)?
            .with_timezone(tz)
            .date_naive(),
    )
}

/// Whether a span on the clock falls between `from` and `to`. A span without
/// length counts where it starts.
fn touches(start: i64, end: i64, from: i64, to: i64) -> bool {
    if end <= start {
        return start >= from && start < to;
    }
    start.max(from) < end.min(to)
}

/// Where the strip draws a session with the stretches `spans`: those that
/// counted time, sorted, with those that overlap or touch as one. So a sleep
/// inside a session shows as a gap, as it counts nowhere, and after a step
/// back of the clock the session lies where the clock showed.
fn parts_of(spans: &[Span]) -> Vec<(i64, i64)> {
    let mut stretches: Vec<(i64, i64)> = spans
        .iter()
        .filter(|span| span.runtime_ms > 0)
        .map(|span| (span.start_ms, span.end_ms))
        .collect();
    stretches.sort_unstable();
    let mut parts: Vec<(i64, i64)> = Vec::with_capacity(stretches.len());
    for (start, end) in stretches {
        match parts.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => parts.push((start, end)),
        }
    }
    parts
}

fn format_ms(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms).map_or_else(String::new, integrity::format_timestamp)
}

/// Sessions that started between `from_ms` and `to_ms` or counted time on
/// the clock there, placed up to `now_ms`, with their parts and stretches,
/// and what counts of each.
fn placed_between(
    conn: &Connection,
    live: &LiveSessions,
    links: &HashMap<String, String>,
    (from_ms, to_ms): (i64, i64),
    now_ms: i64,
) -> Result<(Vec<Placed>, Sharing)> {
    let mut stored = sessions_around(conn, (from_ms, to_ms))?;
    // Checked as stored, before the latest tick moves a running one.
    crate::db::repo::sessions::show_checks_in(conn, &mut stored)?;
    for session in &mut stored {
        live.apply(session);
    }
    // What counts of each, as every page counts sessions.
    let sharing = show_counted_in(conn, live, &mut stored, now_ms)?;
    let running = running_ids(conn)?;
    let mut last_event = conn.prepare_cached(
        "SELECT event_time_wall FROM session_events
             WHERE session_id = ?1 ORDER BY sequence DESC LIMIT 1",
    )?;
    let mut placed = Vec::new();
    for session in stored {
        let Some(start_ms) = wall_ms(&session.started_at_wall) else {
            continue;
        };
        // An open session no tracker here runs, as one a phone's usage
        // read holds open, ends at its last event.
        let running_here = running.contains(&session.id);
        let end_ms = match session.ended_at_wall.as_deref() {
            Some(end) => wall_ms(end).unwrap_or(start_ms),
            None if running_here => now_ms,
            None => last_event
                .query_row([&session.id], |row| row.get::<_, String>(0))
                .optional()?
                .as_deref()
                .and_then(wall_ms)
                .unwrap_or(start_ms),
        };
        let counts = session.counts_as_play;
        // The tracker's running sessions are placed now. Every other one
        // reads below the stretches it keeps.
        let spans = if counts && running_here {
            running_spans(conn, live, &session, now_ms)?
        } else {
            Vec::new()
        };
        placed.push(Placed {
            game_id: links
                .get(&session.game_id)
                .cloned()
                .unwrap_or_else(|| session.game_id.clone()),
            session,
            start_ms,
            end_ms,
            running_here,
            counts,
            parts: Vec::new(),
            spans,
        });
    }
    // Every session the tracker here does not run reads the stretches it
    // keeps, and its strip shows only those, so it never works out again
    // what a launcher sets aside or a copy of phone play yields.
    let closed: Vec<&str> = placed
        .iter()
        .filter(|placed| placed.counts && !placed.running_here)
        .map(|placed| placed.session.id.as_str())
        .collect();
    let mut kept = stored_spans(conn, &closed)?;
    for each in placed.iter_mut().filter(|each| each.counts) {
        if !each.running_here {
            each.spans = kept.remove(&each.session.id).unwrap_or_default();
        }
        each.parts = parts_of(&each.spans);
    }
    // A session is in the week where it started and where it counted time,
    // and where its record lies, so a copy of a phone's play that counts
    // nothing in the week folds into the line of the copy beside it.
    placed.retain(|each| {
        (each.start_ms >= from_ms && each.start_ms < to_ms)
            || touches(each.start_ms, each.end_ms, from_ms, to_ms)
            || each
                .parts
                .iter()
                .any(|&(start, end)| touches(start, end, from_ms, to_ms))
    });
    Ok((placed, sharing))
}

/// Sessions that started between `from_ms` and `to_ms`, and those that may
/// have counted time on the clock there, in the order they started.
fn sessions_around(conn: &Connection, (from_ms, to_ms): (i64, i64)) -> Result<Vec<Session>> {
    // Read with time to spare, as stored times may differ in form, then
    // checked on the clock. The end picks the sessions, as the weeks looked
    // at are mostly recent, and the start would pick nearly all of them.
    let margin = STORED_TIME_SLACK_MS;
    let mut stmt = conn.prepare_cached(
        "SELECT * FROM sessions INDEXED BY idx_sessions_ended_at
             WHERE started_at_wall < ?2 AND (ended_at_wall IS NULL OR ended_at_wall >= ?1)",
    )?;
    let mut stored = stmt
        .query_map(
            params![format_ms(from_ms - margin), format_ms(to_ms + margin)],
            row_to_session,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // Play lies where the clock showed it, which past a step of the clock is
    // outside a session's start and end, so the sessions that counted time
    // in the week come by their slices too, and the tracker's running ones,
    // which keep none. Those are few.
    let mut known: HashSet<String> = stored.iter().map(|session| session.id.clone()).collect();
    for running in crate::db::repo::sessions::running_here(conn)? {
        if known.insert(running.id.clone()) {
            stored.push(running);
        }
    }
    let mut by_slices = conn.prepare_cached(
        "SELECT DISTINCT session_id FROM play_slices
             WHERE slice_start >= ?1 AND slice_start < ?2",
    )?;
    let mut ids: Vec<String> = by_slices
        .query_map(params![slice_of(from_ms), to_ms], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    ids.retain(|id| known.insert(id.clone()));
    if !ids.is_empty() {
        let mut more = conn.prepare_cached(
            "SELECT * FROM sessions WHERE id IN (SELECT value FROM json_each(?1))",
        )?;
        let rows = more.query_map(
            [serde_json::to_string(&ids).unwrap_or_default()],
            row_to_session,
        )?;
        for row in rows {
            stored.push(row?);
        }
    }
    stored.sort_by(|a, b| (&a.started_at_wall, &a.id).cmp(&(&b.started_at_wall, &b.id)));
    Ok(stored)
}

/// The copies of phone play among `placed` folded as `fold_copies` folds
/// them, with the copy of this device each line corrects, see
/// `JournalWeek::own_copies`, the copies a correction wrote among them, see
/// `JournalWeek::corrects`, and the copies of the play of each that may
/// yield, see `copies_beside`, read once for the folds and the notes.
fn fold_week(
    conn: &Connection,
    placed: &mut [Placed],
    week: (i64, i64),
) -> Result<(Folded, HashMap<String, Vec<String>>)> {
    let copies = copies_beside(conn, placed)?;
    let mut folded = fold_copies(placed, &copies, week);
    let this_device = integrity::ledger::this_device()?;
    folded.own = copies.own_copies(conn, &folded.lines, &this_device)?;
    folded.corrects = copies.corrections_in(&folded.lines);
    Ok((folded, copies.beside))
}

/// The copies of the play of each of `placed` that counts time with another
/// copy, by session, as only such a session may yield, which spares the
/// others the look.
fn copies_beside(conn: &Connection, placed: &[Placed]) -> Result<CopiesRead> {
    let short: Vec<String> = placed
        .iter()
        .filter(|each| each.session.copy_overlap_ms > 0)
        .map(|each| each.session.id.clone())
        .collect();
    if short.is_empty() {
        return Ok(CopiesRead::default());
    }
    CopiesRead::of(conn, &short)
}

/// Leaves out of the strip the stretches the copies of a phone's play among
/// `placed` yield to other copies, as their slices hold them, or for an
/// open one as the stats place it, and folds each that counts nothing in
/// the week `(from_ms, to_ms)` into the line of the copy of its play there
/// that holds the most of its time, see `JournalWeek::copies`. One whose
/// time no copy in the week holds folds into the line of a copy a
/// correction wrote of it, or of which it is one, see `CopiesRead::paired`,
/// as when a correction took out all its time, and else has no line at all.
/// Only a session that counts time with another copy may yield, which
/// spares the others the look.
/// `copies` holds the copies of the play of each, see `copies_beside`.
fn fold_copies(placed: &mut [Placed], copies: &CopiesRead, week: (i64, i64)) -> Folded {
    let mut folded = Folded::default();
    if copies.beside.is_empty() {
        return folded;
    }
    let index: HashMap<String, usize> = placed
        .iter()
        .enumerate()
        .map(|(at, each)| (each.session.id.clone(), at))
        .collect();
    let mut empty = Vec::new();
    for id in copies.beside.keys() {
        let each = &placed[index[id]];
        if counted_within(&each.spans, week) == 0 {
            empty.push(id.clone());
        } else if each.start_ms < week.0 && counted_within(&each.spans, (i64::MIN, week.0)) == 0 {
            // Every week before folded it, so it counts as a session here.
            folded.first_counting.insert(id.clone());
        }
    }
    empty.sort();
    let mut unheld = Vec::new();
    for id in &empty {
        let this = &placed[index[id]];
        let range = (this.start_ms, this.end_ms);
        let line = line_for(
            copies.beside[id]
                .iter()
                .filter(|other| !empty.contains(other))
                .filter_map(|other| Some((other, &placed[*index.get(other)?])))
                .filter(|(_, other)| other.counts && counted_within(&other.spans, week) > 0)
                .map(|(other, each)| (other, each.spans.as_slice())),
            range,
            week,
        )
        .cloned();
        placed[index[id]].counts = false;
        match line {
            Some(line) => folded.lines.entry(line).or_default().push(id.clone()),
            None => unheld.push(id),
        }
    }
    // A session with a line in the week: one that began in it or counts
    // time there.
    let shows = |other: &String| {
        index.get(other).is_some_and(|&at| {
            let each = &placed[at];
            each.start_ms >= week.0 && each.start_ms < week.1
                || counted_within(&each.spans, week) > 0
        })
    };
    for id in unheld {
        let line = paired_line(copies, &folded, id, |other| {
            !empty.contains(other) && shows(other)
        });
        folded.add(id, line);
    }
    folded
}

/// The line of the copies of the play of `id` in `copies` that a correction
/// wrote of it, or of which it is one, see `CopiesRead::paired`: of one
/// that `has_line`, its own, else the line it folds into in `folded`, of
/// those the first by id.
fn paired_line(
    copies: &CopiesRead,
    folded: &Folded,
    id: &str,
    has_line: impl Fn(&String) -> bool,
) -> Option<String> {
    copies
        .beside
        .get(id)?
        .iter()
        .filter(|other| copies.paired(id, other))
        .filter_map(|other| {
            if has_line(other) {
                Some(other)
            } else {
                folded.line_of(other)
            }
        })
        .min()
        .cloned()
}

/// The line a copy of a phone's play that counts nothing folds into, of
/// `candidates`, the copies of its play that count, each with its
/// stretches: the one that holds the most of its time `range`, then the
/// most of `window`, then the smaller id.
fn line_for<'a>(
    candidates: impl Iterator<Item = (&'a String, &'a [Span])>,
    range: (i64, i64),
    window: (i64, i64),
) -> Option<&'a String> {
    candidates
        .max_by(|(one, first), (two, second)| {
            let weight =
                |spans: &[Span]| (counted_within(spans, range), counted_within(spans, window));
            weight(first)
                .cmp(&weight(second))
                .then_with(|| two.cmp(one))
        })
        .map(|(id, _)| id)
}

/// The copies of a phone's play among `sessions`, as
/// `totals::show_counted` leaves them, that count nothing at all, each in
/// the line of the copy of its play that holds the most of its time, as
/// `fold_copies` folds those of a week, for the pages that list every
/// session.
pub(crate) fn fold_listed(conn: &Connection, sessions: &[Session]) -> Result<Folded> {
    let empty: Vec<String> = sessions
        .iter()
        .filter(|session| !session.counts_as_play && session.copy_overlap_ms > 0)
        .map(|session| session.id.clone())
        .collect();
    let mut folded = Folded::default();
    if empty.is_empty() {
        return Ok(folded);
    }
    let copies = CopiesRead::of(conn, &empty)?;
    let by_id: HashMap<&str, &Session> = sessions
        .iter()
        .map(|session| (session.id.as_str(), session))
        .collect();
    // The stretches of the copies that count, beside those that do not. No
    // tracker runs a copy of phone play, so each keeps its stretches.
    let counting: Vec<&str> = copies
        .beside
        .values()
        .flatten()
        .filter_map(|id| by_id.get(id.as_str()).copied())
        .filter(|session| session.counts_as_play)
        .map(|session| session.id.as_str())
        .collect();
    let spans = stored_spans(conn, &counting)?;
    let all_time = (i64::MIN, i64::MAX);
    let mut ids: Vec<&String> = copies.beside.keys().collect();
    ids.sort();
    let mut unheld = Vec::new();
    for id in ids {
        let beside = &copies.beside[id];
        let Some(this) = by_id.get(id.as_str()) else {
            continue;
        };
        let start = wall_ms(&this.started_at_wall).unwrap_or(0);
        let end = match this.ended_at_wall.as_deref() {
            Some(end) => wall_ms(end),
            None => crate::tracking::usage::copies::counted_end(conn, id)?
                .as_deref()
                .and_then(wall_ms),
        };
        let range = (start, end.unwrap_or(start).max(start));
        let holder = line_for(
            beside
                .iter()
                .filter_map(|other| Some((other, spans.get(other)?.as_slice()))),
            range,
            all_time,
        );
        match holder {
            Some(holder) => folded
                .lines
                .entry(holder.clone())
                .or_default()
                .push(id.clone()),
            None => unheld.push(id),
        }
    }
    // Each listed session that is no such copy has a line of its own.
    for id in unheld {
        let line = paired_line(&copies, &folded, id, |other| {
            by_id.contains_key(other.as_str()) && !copies.beside.contains_key(other)
        });
        folded.add(id, line);
    }
    let this_device = integrity::ledger::this_device()?;
    folded.own = copies.own_copies(conn, &folded.lines, &this_device)?;
    folded.corrects = copies.corrections_in(&folded.lines);
    Ok(folded)
}

/// The copies of a phone's play the journal shows no line of, see
/// `fold_copies`.
#[derive(Debug, Default)]
pub(crate) struct Folded {
    /// By the session whose line they fold into.
    pub(crate) lines: BTreeMap<String, Vec<String>>,
    /// Those no line shows: no copy in the week holds their time, and
    /// none a correction pairs them with has a line.
    pub(crate) unshown: HashSet<String>,
    /// Those that began before the week and count time first in it.
    first_counting: HashSet<String>,
    /// The copy this device read that covers each line whole, see
    /// `JournalWeek::own_copies`.
    pub(crate) own: BTreeMap<String, OwnCopy>,
    /// The copies a correction wrote among a line and those folded into
    /// it, see `JournalWeek::corrects`.
    pub(crate) corrects: BTreeMap<String, String>,
}

impl Folded {
    /// Whether `id` is a copy with no line of its own.
    pub(crate) fn contains(&self, id: &String) -> bool {
        self.unshown.contains(id) || self.lines.values().any(|folded| folded.contains(id))
    }

    /// The line the copy `id` folds into.
    fn line_of(&self, id: &String) -> Option<&String> {
        self.lines
            .iter()
            .find_map(|(line, folded)| folded.contains(id).then_some(line))
    }

    /// Folds the copy `id` into `line`, or where it has none leaves it
    /// without a line.
    fn add(&mut self, id: &str, line: Option<String>) {
        match line {
            Some(line) => self.lines.entry(line).or_default().push(id.into()),
            None => {
                self.unshown.insert(id.into());
            }
        }
    }
}

/// The time `spans` count from `from_ms` to `to_ms`, each by the share of
/// its stretch of the clock that lies there.
fn counted_within(spans: &[Span], (from_ms, to_ms): (i64, i64)) -> i64 {
    spans
        .iter()
        .filter(|span| span.runtime_ms > 0)
        .map(|span| {
            if span.length_ms() == 0 {
                return if (from_ms..to_ms).contains(&span.start_ms) {
                    span.runtime_ms
                } else {
                    0
                };
            }
            let overlap = span.end_ms.min(to_ms) - span.start_ms.max(from_ms);
            if overlap <= 0 {
                return 0;
            }
            let share =
                i128::from(span.runtime_ms) * i128::from(overlap) / i128::from(span.length_ms());
            i64::try_from(share).unwrap_or(span.runtime_ms)
        })
        .sum()
}

/// The stretches kept for the closed sessions `ids`, by session.
fn stored_spans(conn: &Connection, ids: &[&str]) -> Result<HashMap<String, Vec<Span>>> {
    let mut stored: HashMap<String, Vec<Span>> = HashMap::new();
    if ids.is_empty() {
        return Ok(stored);
    }
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT play_spans.session_id, {} FROM play_spans
             WHERE session_id IN (SELECT value FROM json_each(?1)) AND runtime_ms > 0
             ORDER BY session_id, span_start",
        span_columns("play_spans")
    ))?;
    let rows = stmt.query_map([serde_json::to_string(ids).unwrap_or_default()], |row| {
        Ok((row.get::<_, String>(0)?, span_from(row, 1)?))
    })?;
    for row in rows {
        let (id, span) = row?;
        stored.entry(id).or_default().push(span);
    }
    Ok(stored)
}

/// A session's counted time per local day, from where its stretches fell.
fn runtime_by_day<Tz: TimeZone>(tz: &Tz, spans: &[Span]) -> BTreeMap<NaiveDate, i64> {
    let mut by_day: BTreeMap<NaiveDate, i64> = BTreeMap::new();
    for span in spans.iter().filter(|span| span.runtime_ms > 0) {
        let Some(first) = local_day(tz, span.start_ms) else {
            continue;
        };
        if span.length_ms() == 0 {
            *by_day.entry(first).or_default() += span.runtime_ms;
            continue;
        }
        let mut days = Vec::new();
        let mut overlaps = Vec::new();
        let mut day = first;
        loop {
            let (from, to) = (
                day_start_ms(tz, day),
                day_start_ms(tz, day + TimeDelta::days(1)),
            );
            let overlap = span.end_ms.min(to) - span.start_ms.max(from);
            if overlap > 0 {
                days.push(day);
                overlaps.push(overlap);
            }
            if to >= span.end_ms {
                break;
            }
            day += TimeDelta::days(1);
        }
        for (day, part) in days.into_iter().zip(apportion(&overlaps, span.runtime_ms)) {
            *by_day.entry(day).or_default() += part;
        }
    }
    by_day
}

/// `shares_of` each of `placed` that counts, by session.
fn shares_by_session<Tz: TimeZone>(
    tz: &Tz,
    placed: &[Placed],
    sharing: &Sharing,
) -> BTreeMap<String, Vec<DayShare>> {
    placed
        .iter()
        .filter(|each| each.counts)
        .map(|each| {
            let elsewhere = sharing.shared_at.get(&each.session.id);
            let days = shares_of(tz, each, elsewhere.map_or(&[], Vec::as_slice));
            (each.session.id.clone(), days)
        })
        .collect()
}

/// A session cut at local midnights, first day first: the day it started,
/// and each day where the strip draws it or where it counted time, which
/// after a step back of the clock may come before the day it started. Each
/// day leaves out what it counted there with another copy of its game,
/// `elsewhere` as `Sharing::shared_at` gives it, so the days add up to what
/// the session counts.
fn shares_of<Tz: TimeZone>(tz: &Tz, placed: &Placed, elsewhere: &[(i64, i64)]) -> Vec<DayShare> {
    let Some(started) = local_day(tz, placed.start_ms) else {
        return Vec::new();
    };
    let mut by_day = runtime_by_day(tz, &placed.spans);
    for &(at_ms, runtime_ms) in elsewhere {
        if let Some(on) = local_day(tz, at_ms).and_then(|day| by_day.get_mut(&day)) {
            *on = (*on - runtime_ms).max(0);
        }
    }
    let mut days: BTreeSet<NaiveDate> = by_day.keys().copied().collect();
    days.insert(started);
    for &(start, end) in &placed.parts {
        // A damaged record can span years, its time is never spread wider.
        let end = end.min(start.saturating_add(SESSION_SPREAD_MAX_MS));
        let Some(mut day) = local_day(tz, start) else {
            continue;
        };
        loop {
            let (from, to) = (
                day_start_ms(tz, day),
                day_start_ms(tz, day + TimeDelta::days(1)),
            );
            if touches(start, end, from, to) {
                days.insert(day);
            }
            if to >= end {
                break;
            }
            day += TimeDelta::days(1);
        }
    }
    let last = days.len().saturating_sub(1);
    days.into_iter()
        .enumerate()
        .map(|(index, day)| {
            let (from, to) = (
                day_start_ms(tz, day),
                day_start_ms(tz, day + TimeDelta::days(1)),
            );
            let on_day: Vec<(i64, i64)> = placed
                .parts
                .iter()
                .filter(|&&(start, end)| touches(start, end, from, to))
                .map(|&(start, end)| (start.max(from), end.min(to).max(start.max(from))))
                .collect();
            let last_end = on_day.iter().map(|part| part.1).max();
            let (start_ms, end_ms) =
                if let (Some(&(start_ms, _)), Some(end_ms)) = (on_day.first(), last_end) {
                    (start_ms, end_ms)
                } else {
                    let start_ms = placed.start_ms.clamp(from, to);
                    (start_ms, start_ms.max(placed.end_ms.min(to)))
                };
            DayShare {
                day: day.format("%Y-%m-%d").to_string(),
                start_ms,
                end_ms,
                runtime_ms: by_day.get(&day).copied().unwrap_or(0),
                from_before: index > 0,
                into_next: index < last,
            }
        })
        .collect()
}

/// The parts of every session that counts on the day from `from` to `to`,
/// in the order they began.
fn parts_on_day(placed: &[Placed], from: i64, to: i64) -> Vec<StripPart> {
    let mut parts: Vec<(i64, StripPart)> = Vec::new();
    for each in placed.iter().filter(|each| each.counts) {
        for &(start, end) in &each.parts {
            if !touches(start, end, from, to) {
                continue;
            }
            let (start_ms, end_ms) = if end <= start {
                (start, end)
            } else {
                (start.max(from), end.min(to))
            };
            // A part that runs on past midnight, either way.
            parts.push((
                each.start_ms,
                StripPart {
                    session_id: each.session.id.clone(),
                    game_id: each.game_id.clone(),
                    start_ms,
                    end_ms,
                    open_start: start < from,
                    open_end: end > to,
                },
            ));
        }
    }
    // Parts cut at midnight keep the order their sessions began in, so games
    // side by side past midnight keep their order and stripes the next day.
    parts.sort_by(|(began, a), (other_began, b)| {
        (a.start_ms, began, &a.session_id).cmp(&(b.start_ms, other_began, &b.session_id))
    });
    parts.into_iter().map(|(_, part)| part).collect()
}

/// Each game's time over `totals`, the most first.
pub(crate) fn game_times(totals: &DayTotals) -> Vec<GameTime> {
    let mut by_game: BTreeMap<&str, [i64; 3]> = BTreeMap::new();
    for total in &totals.games {
        let sum = by_game.entry(&total.game_id).or_default();
        sum[0] += total.runtime_ms;
        sum[1] += total.active_ms;
        sum[2] += total.idle_ms;
    }
    let mut times: Vec<GameTime> = by_game
        .into_iter()
        .filter(|(_, [runtime_ms, _, _])| *runtime_ms > 0)
        .map(|(game_id, [runtime_ms, active_ms, idle_ms])| GameTime {
            game_id: game_id.to_owned(),
            runtime_ms,
            active_ms,
            idle_ms,
        })
        .collect();
    times.sort_by_key(|time| std::cmp::Reverse(time.runtime_ms));
    times
}

/// Each game's part of the time played over `totals`, the game played most
/// first, as `TopGame` picks it.
pub(crate) fn split_times(totals: &DayTotals) -> Vec<GameTime> {
    let mut times: Vec<GameTime> = totals
        .split
        .iter()
        .map(|(game_id, [runtime_ms, active_ms, idle_ms])| GameTime {
            game_id: game_id.clone(),
            runtime_ms: *runtime_ms,
            active_ms: *active_ms,
            idle_ms: *idle_ms,
        })
        .collect();
    times.sort_by(|a, b| {
        (b.active_ms, b.runtime_ms)
            .cmp(&(a.active_ms, a.runtime_ms))
            .then_with(|| a.game_id.cmp(&b.game_id))
    });
    times
}

/// The game played most of `split`, as `split_times` orders it.
pub(crate) fn top_game(conn: &Connection, split: &[GameTime]) -> Result<Option<TopGame>> {
    let Some(first) = split.first() else {
        return Ok(None);
    };
    let hidden = conn
        .query_row(
            "SELECT is_hidden FROM games WHERE id = ?1",
            [&first.game_id],
            |row| row.get::<_, bool>(0),
        )
        .optional()
        .map_err(crate::db::repo::map_db)?;
    Ok(Some(TopGame {
        game_id: first.game_id.clone(),
        // A game removed since is no game the player hid.
        hidden: hidden.unwrap_or(false),
    }))
}

/// The status changes from `from_ms` up to `to_ms`, each with the time its
/// game had counted by then, the games `links` shows as it included, and
/// its playtime from before Vaultime of `earlier`.
fn status_changes_between(
    conn: &Connection,
    live: &LiveSessions,
    (links, earlier): (&HashMap<String, String>, &HashMap<String, i64>),
    (from_ms, to_ms): (i64, i64),
    now_ms: i64,
) -> Result<Vec<WeekStatusChange>> {
    let changes: Vec<(i64, _)> = counted_changes(conn)?
        .into_iter()
        .filter(|change| change.status != STATUS_NONE)
        .filter_map(|change| Some((wall_ms(&change.changed_at)?, change)))
        .filter(|(at, _)| (from_ms..to_ms).contains(at))
        .collect();
    if changes.is_empty() {
        return Ok(Vec::new());
    }
    changes
        .into_iter()
        .map(|(at, change)| {
            let counted = counted_until(conn, live, links, &change.game_id, at, now_ms)?;
            Ok(WeekStatusChange {
                played_before_ms: counted + earlier.get(&change.game_id).copied().unwrap_or(0),
                id: change.id,
                game_id: change.game_id,
                status: change.status,
                changed_at: change.changed_at,
            })
        })
        .collect()
}

/// The sessions of `placed` as every page shows a session, see
/// `JournalWeek::sessions`, with `sharing` and `beside` as the week read
/// them, and an open one as the read of its marks' `records` shows it.
fn rows_of(
    conn: &Connection,
    placed: &[Placed],
    (sharing, beside): (&Sharing, &HashMap<String, Vec<String>>),
    records: Option<&RecordRead>,
) -> Result<Vec<Session>> {
    let mut sessions: Vec<Session> = placed.iter().map(|each| each.session.clone()).collect();
    name_holders_among(conn, &mut sessions, sharing, beside)?;
    show_linked_games(conn, &mut sessions)?;
    let here = integrity::ledger::this_device()?;
    match records {
        Some(records) => records.show_running_elsewhere(conn, &here, &mut sessions)?,
        None => crate::db::repo::sessions::show_running_elsewhere_in(conn, &here, &mut sessions)?,
    }
    Ok(sessions)
}

/// Everything `journal_week` reads of the week `week`, its local days
/// `dates` with the day after, in one transaction on `conn`.
fn read_week<Tz: TimeZone>(
    conn: &Connection,
    live: &LiveSessions,
    tz: &Tz,
    dates: &[NaiveDate],
    (week_start, week_end): (i64, i64),
    now_ms: i64,
) -> Result<WeekRead> {
    let links = games::links_in(conn)?;
    // Read once for the status changes and the lines.
    let before_vaultime = shown_earlier_playtime_in(conn)?;
    let earlier = earlier_by_game(&before_vaultime);
    let week = (week_start, week_end);
    let (mut placed, sharing) = placed_between(conn, live, &links, week, now_ms)?;
    let (copies, beside) = fold_week(conn, &mut placed, week)?;
    let totals = day_totals_in(conn, live, tz, dates[0], dates[dates.len() - 1], now_ms)?;
    let status_changes = status_changes_between(conn, live, (&links, &earlier), week, now_ms)?;
    let top_game = top_game(conn, &split_times(&totals))?;
    let started: Vec<&Session> = placed
        .iter()
        .filter(|each| each.start_ms >= week_start && each.start_ms < week_end)
        .filter(|each| !copies.contains(&each.session.id))
        .map(|each| &each.session)
        .collect();
    let around: Vec<&Session> = placed.iter().map(|each| &each.session).collect();
    let (before, milestones) = play_before(
        conn,
        live,
        tz,
        (&links, &before_vaultime),
        (&around, &started),
        &dates[..dates.len() - 1],
        now_ms,
    )?;
    let records = milestones.as_ref().map(|marks| &marks.records);
    let sessions = rows_of(conn, &placed, (&sharing, &beside), records)?;
    let first_start = first_line_ms(conn, live)?
        .and_then(DateTime::from_timestamp_millis)
        .map(integrity::format_timestamp);
    Ok(WeekRead {
        placed,
        copies,
        totals,
        status_changes,
        top_game,
        sessions,
        sharing,
        before,
        first_start,
        milestones,
    })
}

/// The week of the journal from the local day `from`, a Monday. Running
/// sessions count up to the tracker's latest tick, at `now_ms`.
pub fn journal_week<Tz: TimeZone>(
    db: &Database,
    live: &LiveSessions,
    tz: &Tz,
    from: NaiveDate,
    now_ms: i64,
) -> Result<JournalWeek> {
    // One copy of the counters, so a tick meanwhile moves no part of it.
    let live = &live.snapshot();
    let dates: Vec<NaiveDate> = (0..=DAYS_PER_WEEK)
        .map(|offset| from + TimeDelta::days(offset))
        .collect();
    let bounds: Vec<i64> = dates.iter().map(|date| day_start_ms(tz, *date)).collect();
    let (week_start, week_end) = (bounds[0], bounds[bounds.len() - 1]);
    // The whole week in one read, so a write between its parts never makes
    // them disagree.
    let WeekRead {
        placed,
        copies,
        totals,
        status_changes,
        top_game,
        sessions,
        sharing,
        before,
        first_start,
        milestones,
    } = db.with_transaction(|conn| {
        read_week(conn, live, tz, &dates, (week_start, week_end), now_ms)
    })?;
    // The checks the read did not know come after it, so the tracker never
    // waits for them.
    let milestones = milestones.map_or_else(|| Ok(Vec::new()), |marks| marks.checked(db, tz))?;
    let days_played = totals.days_played();

    let mut days = Vec::new();
    for (index, date) in dates[..dates.len() - 1].iter().enumerate() {
        let (from_ms, to_ms) = (bounds[index], bounds[index + 1]);
        let key = date.format("%Y-%m-%d").to_string();
        let session_ids: Vec<String> = placed
            .iter()
            .filter(|each| each.start_ms >= from_ms && each.start_ms < to_ms)
            .map(|each| each.session.id.clone())
            .filter(|id| !copies.contains(id))
            .collect();
        let parts = parts_on_day(&placed, from_ms, to_ms);
        if parts.is_empty() && session_ids.is_empty() {
            continue;
        }
        let runs = play_runs(&parts);
        days.push(JournalDay {
            played_ms: totals.played.get(&key).copied().unwrap_or(0),
            day: key,
            session_ids,
            side_by_side: side_by_side(&runs),
            parts,
            runs,
        });
    }

    let mut games: Vec<String> = Vec::new();
    for part in days.iter().flat_map(|day| &day.parts) {
        if !games.contains(&part.game_id) {
            games.push(part.game_id.clone());
        }
    }
    // A copy of phone play counts as a session in the first week it counts
    // time, which may come after the week it began in.
    let first_here = |each: &&Placed| {
        each.start_ms >= week_start && each.start_ms < week_end
            || copies.first_counting.contains(&each.session.id)
    };
    let sessions_count = placed
        .iter()
        .filter(first_here)
        .filter(|each| each.counts)
        .count();
    // Every other session with parts here is carried over, also one that
    // began after the week where its clock was set back into it.
    let carried_over = placed
        .iter()
        .filter(|each| each.counts && !first_here(each))
        .filter(|each| {
            each.parts
                .iter()
                .any(|&(start, end)| touches(start, end, week_start, week_end))
        })
        .count();
    days.reverse();
    let mut longest_day: Option<&JournalDay> = None;
    for day in &days {
        if day.played_ms > longest_day.map_or(0, |longest| longest.played_ms) {
            longest_day = Some(day);
        }
    }
    let shares = shares_by_session(tz, &placed, &sharing);
    let split = split_times(&totals);
    Ok(JournalWeek {
        longest_day: longest_day.map(|day| day.day.clone()),
        days_played: days_played.len(),
        played_ms: totals.played_ms(),
        split,
        top_game,
        days,
        shares,
        games,
        sessions_count,
        carried_over,
        status_changes,
        copies: copies.lines,
        own_copies: copies.own,
        corrects: copies.corrects,
        sessions,
        before,
        first_start,
        milestones,
    })
}

/// The sessions of `earlier` with their checks: those of the week's
/// `placed` as the week checked them, the others as their checks are
/// remembered. Returns those whose check is not known, which set no record
/// and are not among the earlier sessions one needs, with the rows of those
/// among them that may weigh against a record of the week, to check after
/// the read: of those that began by the last of the week's sessions that
/// may set one, the open ones, as no check of one is remembered, and those
/// at least as long as the shortest of them, as one may be Suspicious and
/// weigh nothing. The others are known once the list of every session
/// checked them.
fn known_checks(
    conn: &Connection,
    placed: &[&Session],
    earlier: &mut [Session],
) -> Result<(HashSet<String>, Vec<Session>)> {
    let checked: HashMap<&str, &str> = placed
        .iter()
        .map(|line| (line.id.as_str(), line.integrity_status.as_str()))
        .collect();
    let mut unchecked = HashSet::new();
    let remembered = integrity::remembered_checks(conn, earlier)?;
    for (session, remembered) in earlier.iter_mut().zip(remembered) {
        if let Some(status) = checked.get(session.id.as_str()) {
            session.integrity_status = (*status).to_owned();
        } else if let Some(failed) = remembered {
            if failed.is_some() {
                session.integrity_status = integrity::STATUS_SUSPICIOUS.into();
            }
        } else {
            unchecked.insert(session.id.clone());
        }
    }
    let candidates = || {
        placed
            .iter()
            .filter(|line| line.counted_runtime_ms >= SESSION_RECORD_MIN_MS)
    };
    let Some(shortest) = candidates().map(|line| line.counted_runtime_ms).min() else {
        return Ok((unchecked, Vec::new()));
    };
    let last_ms = candidates()
        .filter_map(|line| wall_ms(&line.started_at_wall))
        .max();
    let to_check = earlier
        .iter()
        .filter(|session| {
            unchecked.contains(&session.id)
                && (session.ended_at_wall.is_none() || session.runtime_ms >= shortest)
                && wall_ms(&session.started_at_wall)
                    .zip(last_ms)
                    .is_none_or(|(start, last)| start <= last)
        })
        .cloned()
        .collect();
    Ok((unchecked, to_check))
}

/// The week's lines weighed against the play before them: what the play of
/// the game of each of `started`, as shown by `links`, held before it began,
/// see `before_lines`, and the marks of the sessions `placed`, as checked,
/// made on the local days `days` of the week, see `JournalWeek::milestones`.
/// The sessions of those games that began before the last of `placed` are
/// read, and for the records of a year those of every game from 1 January
/// of the first year a session of `placed` began in, counted as every page
/// counts them, running ones up to the tracker's latest tick, with the
/// playtime from before Vaultime `before_vaultime`.
fn play_before<Tz: TimeZone>(
    conn: &Connection,
    live: &LiveSessions,
    tz: &Tz,
    (links, before_vaultime): (&HashMap<String, String>, &[EarlierPlaytime]),
    (placed, started): (&[&Session], &[&Session]),
    days: &[NaiveDate],
    now_ms: i64,
) -> Result<(BTreeMap<String, PlayBefore>, Option<WeekMarks>)> {
    let shown = |game: &str| links.get(game).map_or(game, String::as_str).to_owned();
    let games: BTreeSet<String> = placed.iter().map(|line| shown(&line.game_id)).collect();
    let starts = || {
        placed
            .iter()
            .filter_map(|line| wall_ms(&line.started_at_wall))
    };
    let (Some(first_ms), Some(last_ms)) = (starts().min(), starts().max()) else {
        return Ok((BTreeMap::new(), None));
    };
    let year_ms = local_day(tz, first_ms)
        .and_then(|day| day.with_ordinal(1))
        .map_or(first_ms, |day| day_start_ms(tz, day));
    // Read with time to spare, as stored times may differ in form, then
    // checked on the clock.
    let margin = STORED_TIME_SLACK_MS;
    // Every game that shows as one of them.
    let recorded: BTreeSet<&str> = links
        .iter()
        .filter(|(_, target)| games.contains(*target))
        .map(|(game, _)| game.as_str())
        .chain(games.iter().map(String::as_str))
        .collect();
    let mut stmt = conn.prepare_cached(
        "SELECT * FROM sessions
             WHERE started_at_wall < ?2
               AND (game_id IN (SELECT value FROM json_each(?1)) OR started_at_wall >= ?3)",
    )?;
    let mut earlier = stmt
        .query_map(
            params![
                serde_json::to_string(&recorded).unwrap_or_default(),
                format_ms(last_ms + margin),
                format_ms(year_ms - margin)
            ],
            row_to_session,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let generation = integrity::check_generation();
    let (unchecked, to_check) = known_checks(conn, placed, &mut earlier)?;
    // The records and the marks share what they read.
    let tracked = OnceRead::default();
    let records = RecordRead::read_in(
        conn,
        tz,
        &earlier,
        (before_vaultime, links),
        (&tracked, now_ms),
    )?;
    for session in &mut earlier {
        live.apply(session);
    }
    let sharing = show_counted_in(conn, live, &mut earlier, now_ms)?;
    let ends = Ends::new(conn, now_ms, Some(live))?;
    let ended = play_ends(
        conn,
        earlier
            .iter()
            .filter(|each| each.counts_as_play && games.contains(&shown(&each.game_id))),
        &ends,
    )?;
    let earlier_ms = earlier_by_game(before_vaultime);
    let before = before_lines(started, &earlier, links, &earlier_ms, &ended);
    // Only the marks the week's sessions made on its days, as the read
    // leaves out the later play of other weeks.
    let ids: HashSet<&str> = placed.iter().map(|line| line.id.as_str()).collect();
    let read = PlayRead {
        sessions: &earlier,
        shown_as: links,
        earlier_ms: &earlier_ms,
        before_vaultime,
        shared_at: &sharing.shared_at,
        games: Some(&games),
        marked: Some(&ids),
        play_ends: &ended,
    };
    let found = milestones_in(conn, live, tz, (&read, &tracked), now_ms)?;
    let marks = WeekMarks {
        found,
        records,
        shown_as: links.clone(),
        earlier_ms,
        before_vaultime: before_vaultime.to_vec(),
        shared_at: sharing.shared_at,
        play_ends: ended,
        ids: ids.into_iter().map(str::to_owned).collect(),
        sessions: earlier,
        games,
        unchecked,
        to_check,
        generation,
        days: days
            .iter()
            .map(|day| day.format("%Y-%m-%d").to_string())
            .collect(),
    };
    Ok((before, Some(marks)))
}

/// A game's sessions that are play in order, see `before_lines`, with
/// where the play of those before each ends at the latest, the first
/// before none.
struct Run<'a> {
    order: Vec<(i64, &'a Session)>,
    ends: Vec<Option<i64>>,
}

/// Each game's playtime from before Vaultime among `before_vaultime`, as
/// `shown_earlier_playtime_in` reads it, by the game it shows as.
pub(crate) fn earlier_by_game(before_vaultime: &[EarlierPlaytime]) -> HashMap<String, i64> {
    before_vaultime
        .iter()
        .map(|entry| (entry.game_id.clone(), entry.earlier_ms))
        .collect()
}

/// The sessions of `counted` that are play, by the game each shows as by
/// `shown_as`, each with its start, in the order they began on the clock,
/// of two that began at once the smaller id first. The words of a line and
/// the marks read play in this order, so they never weigh a session against
/// a different past, and no two sessions pass the same hour mark. One whose
/// start does not read is left out.
pub(crate) fn play_order<'a>(
    counted: &'a [Session],
    shown_as: &HashMap<String, String>,
) -> HashMap<String, Vec<(i64, &'a Session)>> {
    let mut by_game: HashMap<String, Vec<(i64, &Session)>> = HashMap::new();
    for session in counted.iter().filter(|session| session.counts_as_play) {
        if let Some(start_ms) = wall_ms(&session.started_at_wall) {
            let game = shown_as.get(&session.game_id).unwrap_or(&session.game_id);
            by_game
                .entry(game.clone())
                .or_default()
                .push((start_ms, session));
        }
    }
    for order in by_game.values_mut() {
        order.sort_by(|(a_ms, a), (b_ms, b)| (a_ms, &a.id).cmp(&(b_ms, &b.id)));
    }
    by_game
}

/// What the play of the game of each of `lines`, as shown by `shown_as`,
/// held before it began, see `PlayBefore`, by session: the sessions of `counted`
/// that are play, counted as every page counts them, where the play of each
/// ends in `play_ends`, see `extent::play_ends`, and the game's playtime
/// from before Vaultime in `earlier_ms`. Sessions follow each other as
/// `play_order` has them, so the play before each leads up to the next.
/// `counted` holds every session of those games that began before them, it
/// may hold more.
pub(crate) fn before_lines(
    lines: &[&Session],
    counted: &[Session],
    shown_as: &HashMap<String, String>,
    earlier_ms: &HashMap<String, i64>,
    play_ends: &HashMap<String, i64>,
) -> BTreeMap<String, PlayBefore> {
    let shown = |game: &str| shown_as.get(game).map_or(game, String::as_str).to_owned();
    let mut runs: HashMap<String, Run> = HashMap::new();
    for (game, order) in play_order(counted, shown_as) {
        let mut ends = Vec::with_capacity(order.len() + 1);
        let mut latest = None;
        ends.push(latest);
        for (_, session) in &order {
            // An earlier session of another device may end after the one
            // that began last.
            latest = latest.max(play_ends.get(&session.id).copied());
            ends.push(latest);
        }
        runs.insert(game, Run { order, ends });
    }
    let mut found = BTreeMap::new();
    for line in lines {
        let Some(line_ms) = wall_ms(&line.started_at_wall) else {
            continue;
        };
        let game = shown(&line.game_id);
        let mut before = PlayBefore {
            earlier_ms: earlier_ms.get(&game).copied().unwrap_or(0),
            ..PlayBefore::default()
        };
        if let Some(Run { order, ends }) = runs.get(&game) {
            let at = order.partition_point(|(start_ms, other)| {
                (*start_ms, other.id.as_str()) < (line_ms, line.id.as_str())
            });
            let latest = ends[at];
            before.sessions_count = at;
            if let Some((_, previous)) = at.checked_sub(1).map(|index| order[index]) {
                before.previous_start = Some(previous.started_at_wall.clone());
            }
            before.previous_end = latest.map(format_ms);
        }
        found.insert(line.id.clone(), before);
    }
    found
}

#[cfg(test)]
mod tests {
    use chrono::FixedOffset;
    use chrono_tz::{Asia::Kathmandu, Europe::Berlin};

    use super::*;
    use crate::db::repo::sessions;
    use crate::playtime::milestones::MilestoneWhat;
    use crate::playtime::summaries::year_play;
    use crate::playtime::testing::{MINUTE, Mark, database, game, played, recorded, running, utc};
    use crate::playtime::totals::{Bucket, play_totals};
    use crate::tracking::live::LiveCounters;

    fn date(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    fn week_of<Tz: TimeZone>(db: &Database, tz: &Tz, monday: &str, now: &str) -> JournalWeek {
        journal_week(
            db,
            &LiveSessions::default(),
            tz,
            date(monday),
            utc(now).timestamp_millis(),
        )
        .unwrap()
    }

    /// A status given to `game_id` at `at`.
    fn status_at(db: &Database, game_id: &str, status: &str, at: &str) {
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO game_status_changes (id, game_id, status, changed_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![format!("{game_id}-{at}"), game_id, status, at],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    }

    /// The minutes played before each status change of the week.
    fn played_before(week: &JournalWeek) -> Vec<i64> {
        week.status_changes
            .iter()
            .map(|change| change.played_before_ms / MINUTE)
            .collect()
    }

    fn minutes(shares: &[DayShare]) -> Vec<i64> {
        shares
            .iter()
            .map(|share| share.runtime_ms / MINUTE)
            .collect()
    }

    #[test]
    fn counts_play_on_its_day() {
        let db = database();
        let one = game(&db, "One");
        // Monday 23:00 to Tuesday 01:00 in Berlin.
        let late = played(&db, &one, "2026-10-05T21:00:00Z", 120);
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");

        let days: Vec<(&str, i64)> = week
            .days
            .iter()
            .map(|day| (day.day.as_str(), day.played_ms / MINUTE))
            .collect();
        assert_eq!(days, [("2026-10-06", 60), ("2026-10-05", 60)]);
        assert_eq!(week.days[1].session_ids, std::slice::from_ref(&late));
        assert!(week.days[0].session_ids.is_empty());
        assert_eq!(minutes(&week.shares[&late]), [60, 60]);
        assert!(week.days[1].parts[0].open_end);
        assert!(week.days[0].parts[0].open_start);
        assert_eq!(week.sessions_count, 1);
        assert_eq!(week.days_played, 2);
    }

    #[test]
    fn days_count_linked_copies_once() {
        let db = database();
        let (steam, gog) = (game(&db, "Steam"), game(&db, "GOG"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        // Both installs from Monday 23:00 to Tuesday 01:00 in Berlin.
        let one = played(&db, &steam, "2026-10-05T21:00:00Z", 120);
        let other = played(&db, &gog, "2026-10-05T21:00:00Z", 120);
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        for id in [&one, &other] {
            let session = week.sessions.iter().find(|each| &each.id == id).unwrap();
            let days: i64 = week.shares[id].iter().map(|share| share.runtime_ms).sum();
            assert_eq!(days, session.counted_runtime_ms);
        }
        // Each night's hour counts once over both lines.
        for (at, day) in week.days.iter().rev().enumerate() {
            let lines: i64 = [&one, &other]
                .iter()
                .map(|id| week.shares[*id][at].runtime_ms)
                .sum();
            assert_eq!(lines, day.played_ms);
        }
    }

    #[test]
    fn line_reads_game_play_before() {
        let db = database();
        let (steam, gog) = (game(&db, "Steam"), game(&db, "GOG"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        played(&db, &steam, "2026-09-20T18:00:00Z", 90);
        // The other install, which shows as the same game.
        played(&db, &gog, "2026-09-28T18:00:00Z", 30);
        let line = played(&db, &steam, "2026-10-06T18:00:00Z", 60);
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        let before = &week.before[&line];
        assert_eq!(before.sessions_count, 2);
        let previous = before.previous_start.as_deref().and_then(wall_ms);
        assert_eq!(
            previous,
            Some(utc("2026-09-28T18:00:00Z").timestamp_millis())
        );
        assert!(before.previous_end.is_some());
        // An hour before, its start stored in another form, which orders
        // after the line's as text but before it on the clock.
        let shortly = played(&db, &steam, "2026-10-06T17:00:00Z", 20);
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET started_at_wall = '2026-10-06T19:00:00+02:00' WHERE id = ?1",
                [&shortly],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        let before = &week.before[&line];
        assert_eq!(before.sessions_count, 3);
        assert_eq!(
            before.previous_start.as_deref(),
            Some("2026-10-06T19:00:00+02:00")
        );
        let first = week.first_start.as_deref().and_then(wall_ms);
        assert_eq!(first, Some(utc("2026-09-20T18:00:00Z").timestamp_millis()));
    }

    #[test]
    fn list_weighs_lines_as_week() {
        let db = database();
        let (steam, gog) = (game(&db, "Steam"), game(&db, "GOG"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        played(&db, &steam, "2026-09-20T18:00:00Z", 90);
        played(&db, &gog, "2026-09-28T18:00:00Z", 30);
        let line = played(&db, &steam, "2026-10-06T18:00:00Z", 60);
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        let list = crate::commands::sessions::session_list(&db, &LiveSessions::default(), 7, false)
            .unwrap();
        assert_eq!(list.before[&line], week.before[&line]);
        assert_eq!(list.before[&line].sessions_count, 2);
    }

    #[test]
    fn same_start_counts_once_before() {
        let db = database();
        let (steam, gog) = (game(&db, "Steam"), game(&db, "GOG"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        // Two installs started at once, as one game.
        let one = played(&db, &steam, "2026-10-06T18:00:00Z", 60);
        let two = played(&db, &gog, "2026-10-06T18:00:00Z", 60);
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        let (first, second) = if one < two { (one, two) } else { (two, one) };
        assert_eq!(week.before[&first].sessions_count, 0);
        assert_eq!(week.before[&second].sessions_count, 1);
    }

    #[test]
    fn return_counts_from_latest_end() {
        use Mark::{Check, Gap, Step};
        let db = database();
        let one = game(&db, "One");
        // The laptop played from 18:00, slept from 18:30 to 03:30 and played
        // on to 04:00. This PC played from 19:00 to 19:30 meanwhile, so the
        // session that began last ended first.
        recorded(
            &db,
            &one,
            "laptop",
            "2026-09-10T18:00:00Z",
            &[Check(30, 30, 30), Gap(570), Check(600, 60, 60)],
        );
        played(&db, &one, "2026-09-10T19:00:00Z", 30);
        // Fourteen days after the short one, under fourteen after the long one.
        let line = played(&db, &one, "2026-09-24T22:00:00Z", 30);
        let week = week_of(&db, &Berlin, "2026-09-21", "2026-09-28T10:00:00Z");
        let before = &week.before[&line];
        let ms = |text: Option<&str>| text.and_then(wall_ms);
        assert_eq!(
            ms(before.previous_end.as_deref()),
            Some(utc("2026-09-11T04:00:00Z").timestamp_millis())
        );
        assert_eq!(
            ms(before.previous_start.as_deref()),
            Some(utc("2026-09-10T19:00:00Z").timestamp_millis())
        );
        // Set back an hour after forty minutes, it ended before it began,
        // and its play reaches past that end.
        recorded(
            &db,
            &one,
            "device",
            "2026-09-26T21:40:00Z",
            &[Check(40, 40, 40), Step(40, -60), Check(50, 50, 50)],
        );
        let later = played(&db, &one, "2026-09-27T10:00:00Z", 30);
        let week = week_of(&db, &Berlin, "2026-09-21", "2026-09-28T10:00:00Z");
        assert_eq!(
            ms(week.before[&later].previous_end.as_deref()),
            Some(utc("2026-09-26T22:20:00Z").timestamp_millis())
        );
    }

    #[test]
    fn week_keeps_marks_of_its_days() {
        let db = database();
        let one = game(&db, "One");
        played(&db, &one, "2026-10-01T08:00:00Z", 450);
        // Sunday 22:00 in Berlin to Monday 01:00, ten hours at 00:30.
        let late = played(&db, &one, "2026-10-04T20:00:00Z", 180);
        // The hour marks of a week, each with its session and day.
        let hours = |week: &JournalWeek| -> Vec<(Option<String>, Option<String>)> {
            week.milestones
                .iter()
                .filter(|mark| matches!(mark.what, MilestoneWhat::Hours { .. }))
                .map(|mark| (mark.session_id.clone(), mark.day.clone()))
                .collect()
        };
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        assert_eq!(hours(&week), [(Some(late), Some("2026-10-05".to_owned()))]);
        // The week the session began holds no part of the mark's day.
        let before = week_of(&db, &Berlin, "2026-09-28", "2026-10-07T10:00:00Z");
        assert!(hours(&before).is_empty());
    }

    #[test]
    fn week_reads_year_for_records() {
        let db = database();
        let (old, one, other) = (game(&db, "Old"), game(&db, "One"), game(&db, "Other"));
        // Play in 2025, so 2026 is seen whole.
        played(&db, &old, "2025-12-01T18:00:00Z", 60);
        let start = utc("2026-01-05T18:00:00Z");
        for day in 0..21 {
            let game = if day < 5 { &one } else { &other };
            played(&db, game, &(start + TimeDelta::days(day)).to_rfc3339(), 60);
        }
        let long = played(&db, &one, "2026-10-06T18:00:00Z", 180);
        let week = week_with_checks(&db);
        let found: Vec<(&MilestoneWhat, Option<&str>)> = week
            .milestones
            .iter()
            .filter(|mark| {
                matches!(
                    mark.what,
                    MilestoneWhat::LongestGame { .. } | MilestoneWhat::LongestYear { .. }
                )
            })
            .map(|mark| (&mark.what, mark.session_id.as_deref()))
            .collect();
        // The year counts the other game's sessions, which this week holds none of.
        let game = MilestoneWhat::LongestGame {
            runtime_ms: 180 * MINUTE,
            beaten_ms: 60 * MINUTE,
        };
        let year = MilestoneWhat::LongestYear {
            runtime_ms: 180 * MINUTE,
            year: 2026,
        };
        assert_eq!(
            found,
            [(&game, Some(long.as_str())), (&year, Some(long.as_str()))]
        );
    }

    /// Remembers the checks of every session, as the list of every session
    /// does after a start.
    fn checks_known(db: &Database) {
        let mut listing = db.with_conn(sessions::listed_in).unwrap();
        sessions::check_listed(db, &mut listing).unwrap();
    }

    /// What `read` gives in a try in which no other test forgot the
    /// remembered checks, as they do at any time.
    fn undisturbed<T>(mut read: impl FnMut() -> T) -> T {
        (0..100)
            .find_map(|_| {
                let generation = integrity::check_generation();
                let found = read();
                (integrity::check_generation() == generation).then_some(found)
            })
            .expect("a try without another test between")
    }

    /// The week of 5 October 2026 once every check is remembered.
    fn week_with_checks(db: &Database) -> JournalWeek {
        undisturbed(|| {
            checks_known(db);
            week_of(db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z")
        })
    }

    /// Whether `marks` hold a game's longest session yet.
    fn game_record(marks: &[Milestone]) -> bool {
        marks
            .iter()
            .any(|mark| matches!(mark.what, MilestoneWhat::LongestGame { .. }))
    }

    /// Four sessions of an hour of `game_id` in September, checked.
    fn four_known(db: &Database, game_id: &str) {
        let start = utc("2026-09-01T18:00:00Z");
        for day in 0..4 {
            played(
                db,
                game_id,
                &(start + TimeDelta::days(day)).to_rfc3339(),
                60,
            );
        }
        checks_known(db);
    }

    /// Adds `delta_ms` to the stored runtime of `session_id`, as a change
    /// outside Vaultime would.
    fn tamper(db: &Database, session_id: &str, delta_ms: i64) {
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET runtime_ms = runtime_ms + ?2 WHERE id = ?1",
                params![session_id, delta_ms],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    }

    #[test]
    fn open_doubt_misses_record_minimum() {
        let db = database();
        let one = game(&db, "One");
        four_known(&db, &one);
        // Still open on another PC and changed outside Vaultime, so its check
        // finds it Suspicious, though it is shorter than the week's longest.
        let open = running(
            &db,
            &one,
            "laptop",
            "2026-09-10T18:00:00Z",
            &[Mark::Check(30, 30, 30)],
        );
        tamper(&db, &open, MINUTE);
        played(&db, &one, "2026-10-06T18:00:00Z", 180);
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        // Four earlier sessions whose length is not in doubt are too few.
        assert!(!game_record(&week.milestones));
    }

    #[test]
    fn checked_open_session_counts() {
        let db = database();
        let one = game(&db, "One");
        four_known(&db, &one);
        // No check of an open one is remembered, so the week checks it.
        running(
            &db,
            &one,
            "laptop",
            "2026-09-10T18:00:00Z",
            &[Mark::Check(30, 30, 30)],
        );
        played(&db, &one, "2026-10-06T18:00:00Z", 180);
        let week = week_with_checks(&db);
        assert!(game_record(&week.milestones));
    }

    #[test]
    fn unchecked_session_delays_record() {
        let db = database();
        let one = game(&db, "One");
        four_known(&db, &one);
        // Shorter than the week's longest, so the week leaves its check to
        // the list of every session.
        played(&db, &one, "2026-09-10T18:00:00Z", 60);
        played(&db, &one, "2026-10-06T18:00:00Z", 180);
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        assert!(!game_record(&week.milestones));
        assert!(game_record(&week_with_checks(&db).milestones));
    }

    #[test]
    fn changed_row_sets_no_record() {
        let db = database();
        let one = game(&db, "One");
        four_known(&db, &one);
        let open = running(
            &db,
            &one,
            "laptop",
            "2026-09-10T18:00:00Z",
            &[Mark::Check(30, 30, 30)],
        );
        tamper(&db, &open, MINUTE);
        played(&db, &one, "2026-10-06T18:00:00Z", 180);
        let monday = date("2026-10-05");
        let dates: Vec<NaiveDate> = (0..=DAYS_PER_WEEK)
            .map(|offset| monday + TimeDelta::days(offset))
            .collect();
        let bounds = (
            day_start_ms(&Berlin, dates[0]),
            day_start_ms(&Berlin, dates[dates.len() - 1]),
        );
        let now_ms = utc("2026-10-07T10:00:00Z").timestamp_millis();
        let read = db
            .with_transaction(|conn| {
                read_week(
                    conn,
                    &LiveSessions::default(),
                    &Berlin,
                    &dates,
                    bounds,
                    now_ms,
                )
            })
            .unwrap();
        // Put back after the read: its check passes, but not for the row read.
        tamper(&db, &open, -MINUTE);
        let marks = read.milestones.unwrap().checked(&db, &Berlin).unwrap();
        assert!(!game_record(&marks));
        // Read again, the row as it is now counts.
        assert!(game_record(&week_with_checks(&db).milestones));
    }

    #[test]
    fn checks_open_before_candidates() {
        let db = database();
        let session = |id: &str, start: &str, minutes: i64, open: bool| Session {
            id: id.into(),
            started_at_wall: start.into(),
            ended_at_wall: (!open).then(|| start.into()),
            runtime_ms: minutes * MINUTE,
            counted_runtime_ms: minutes * MINUTE,
            ..Session::default()
        };
        let before = session("before", "2026-10-06T12:00:00Z", 30, true);
        let after = session("after", "2026-10-06T20:00:00Z", 30, true);
        let short = session("short", "2026-10-05T18:00:00Z", 60, false);
        let long = session("long", "2026-10-06T18:00:00Z", 180, false);
        let to_check = |placed: &[&Session]| -> Vec<String> {
            let mut earlier = vec![before.clone(), after.clone(), short.clone(), long.clone()];
            let (_, to_check) = db
                .with_conn(|conn| known_checks(conn, placed, &mut earlier))
                .unwrap();
            to_check.into_iter().map(|session| session.id).collect()
        };
        // Without a session that may set a record none is checked.
        assert!(to_check(&[&short]).is_empty());
        assert_eq!(to_check(&[&short, &long]), ["before"]);
    }

    #[test]
    fn week_checks_longer_unknown_sessions() {
        let db = database();
        let one = game(&db, "One");
        let start = utc("2026-09-01T18:00:00Z");
        for day in 0..5 {
            played(&db, &one, &(start + TimeDelta::days(day)).to_rfc3339(), 60);
        }
        let changed = played(&db, &one, "2026-09-10T18:00:00Z", 300);
        let long = played(&db, &one, "2026-10-06T18:00:00Z", 180);
        let week = undisturbed(|| {
            checks_known(&db);
            // Changed outside Vaultime, so its check finds it Suspicious,
            // though no check of it as it is now is remembered yet.
            tamper(&db, &changed, MINUTE);
            week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z")
        });
        let record = MilestoneWhat::LongestGame {
            runtime_ms: 180 * MINUTE,
            beaten_ms: 60 * MINUTE,
        };
        assert!(
            week.milestones.iter().any(
                |mark| mark.what == record && mark.session_id.as_deref() == Some(long.as_str())
            )
        );
    }

    #[test]
    fn previous_week_session_carried_over() {
        let db = database();
        let one = game(&db, "One");
        let sunday = played(&db, &one, "2026-10-04T21:00:00Z", 120);
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        assert_eq!(week.carried_over, 1);
        assert_eq!(week.sessions_count, 0);
        assert_eq!(week.days.len(), 1);
        assert!(week.days[0].session_ids.is_empty());
        assert_eq!(week.days[0].parts[0].session_id, sunday);
        // The week before shows it where it began.
        let before = week_of(&db, &Berlin, "2026-09-28", "2026-10-07T10:00:00Z");
        assert_eq!(before.days[0].session_ids, [sunday]);
    }

    #[test]
    fn games_ordered_by_first_play() {
        let db = database();
        let (a, b) = (game(&db, "A"), game(&db, "B"));
        played(&db, &b, "2026-10-06T18:00:00Z", 60);
        played(&db, &a, "2026-10-05T18:00:00Z", 60);
        played(&db, &a, "2026-10-06T20:00:00Z", 60);
        let week = week_of(
            &db,
            &FixedOffset::east_opt(0).unwrap(),
            "2026-10-05",
            "2026-10-07T10:00:00Z",
        );
        assert_eq!(week.games, [a.clone(), b]);
        assert_eq!(week.split[0].game_id, a);
        assert_eq!(week.longest_day.as_deref(), Some("2026-10-06"));
    }

    #[test]
    fn midnight_split_follows_played_time() {
        let db = database();
        let one = game(&db, "One");
        // Monday 22:00 in Berlin, asleep from 22:30 to 00:30, played on to 01:00.
        // Spread evenly, two hours of the hour would land before midnight.
        let night = recorded(
            &db,
            &one,
            "device",
            "2026-10-05T20:00:00Z",
            &[
                Mark::Check(30, 30, 30),
                Mark::Gap(150),
                Mark::Check(180, 60, 60),
            ],
        );
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        assert_eq!(minutes(&week.shares[&night]), [30, 30]);
        let played: Vec<i64> = week.days.iter().map(|day| day.played_ms / MINUTE).collect();
        assert_eq!(played, [30, 30]);
    }

    #[test]
    fn launcher_drawn_only_when_alone() {
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        let launcher = played(&db, &client, "2026-10-05T18:00:00Z", 180);
        played(&db, &match_game, "2026-10-05T19:00:00Z", 60);
        let week = week_of(
            &db,
            &FixedOffset::east_opt(0).unwrap(),
            "2026-10-05",
            "2026-10-07T10:00:00Z",
        );

        let hours = |ms: i64| (ms - utc("2026-10-05T00:00:00Z").timestamp_millis()) / (60 * MINUTE);
        let drawn: Vec<(i64, i64)> = week.days[0]
            .parts
            .iter()
            .filter(|part| part.session_id == launcher)
            .map(|part| (hours(part.start_ms), hours(part.end_ms)))
            .collect();
        assert_eq!(drawn, [(18, 19), (20, 21)]);
        assert_eq!(minutes(&week.shares[&launcher]), [120]);
        assert_eq!(week.days[0].played_ms, 180 * MINUTE);
        assert!(week.days[0].side_by_side.is_empty());
    }

    #[test]
    fn set_aside_launcher_not_counted() {
        // The launcher ran only inside the match, so all of it is set aside.
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        played(&db, &match_game, "2026-10-05T17:30:00Z", 120);
        let inside = played(&db, &client, "2026-10-05T18:00:00Z", 60);
        let week = week_of(
            &db,
            &FixedOffset::east_opt(0).unwrap(),
            "2026-10-05",
            "2026-10-07T10:00:00Z",
        );
        assert_eq!(week.sessions_count, 1);
        assert!(!week.shares.contains_key(&inside));
    }

    #[test]
    fn launcher_ignores_other_pc_games() {
        // A launcher steps aside only for games on its own PC, not a laptop's.
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        let launcher = played(&db, &client, "2026-10-05T18:00:00Z", 180);
        recorded(
            &db,
            &match_game,
            "laptop",
            "2026-10-05T19:00:00Z",
            &[Mark::Check(60, 60, 60)],
        );
        let week = week_of(
            &db,
            &FixedOffset::east_opt(0).unwrap(),
            "2026-10-05",
            "2026-10-07T10:00:00Z",
        );
        let parts = week.days[0]
            .parts
            .iter()
            .filter(|part| part.session_id == launcher)
            .count();
        assert_eq!(parts, 1);
        assert_eq!(minutes(&week.shares[&launcher]), [180]);
    }

    #[test]
    fn strip_draws_stored_stretches() {
        use crate::db::repo::corrections;
        use crate::integrity::ledger;
        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        let one = game(&db, "One");
        let added = corrections::add_manual_session(
            &db,
            &one,
            "device",
            "2026-10-05T18:00:00.000Z",
            60 * MINUTE,
            "",
            None,
        )
        .unwrap()
        .id;
        // The laptop played the half hour from 18:30, which a merge brings,
        // and the hour added here by hand steps aside for it.
        recorded(
            &db,
            &one,
            "laptop",
            "2026-10-05T18:30:00Z",
            &[Mark::Check(30, 30, 30)],
        );
        crate::playtime::slices::rebuild_all(&db).unwrap();
        let week = week_of(
            &db,
            &FixedOffset::east_opt(0).unwrap(),
            "2026-10-05",
            "2026-10-07T10:00:00Z",
        );
        let ms = |text: &str| utc(text).timestamp_millis();
        let parts: Vec<(i64, i64)> = week.days[0]
            .parts
            .iter()
            .filter(|part| part.session_id == added)
            .map(|part| (part.start_ms, part.end_ms))
            .collect();
        assert_eq!(
            parts,
            [(ms("2026-10-05T18:00:00Z"), ms("2026-10-05T18:30:00Z"))]
        );
        ledger::act_as(None);
    }

    #[test]
    fn splits_25_hour_night_locally() {
        let db = database();
        let one = game(&db, "One");
        // Saturday 24 October 2026, 22:00 in Berlin, for five hours of a 25 hour night.
        let late = played(&db, &one, "2026-10-24T20:00:00Z", 300);
        let week = week_of(&db, &Berlin, "2026-10-19", "2026-10-26T10:00:00Z");
        assert_eq!(minutes(&week.shares[&late]), [120, 180]);
        assert_eq!(week.shares[&late][1].day, "2026-10-25");
    }

    #[test]
    fn record_spanning_years_splits_short() {
        let db = database();
        let one = game(&db, "One");
        // An hour whose end was moved five years on, as a damaged record could have it.
        let years = 5 * 365 * 24 * 60;
        let broken = recorded(
            &db,
            &one,
            "device",
            "2026-10-05T18:00:00Z",
            &[Mark::Check(years, 60, 60)],
        );
        let week = week_of(
            &db,
            &FixedOffset::east_opt(0).unwrap(),
            "2026-10-05",
            "2026-10-07T10:00:00Z",
        );
        let shares = &week.shares[&broken];
        assert!(shares.len() < 400);
        assert_eq!(
            shares.iter().map(|share| share.runtime_ms).sum::<i64>(),
            60 * MINUTE
        );
        assert_eq!(shares.last().unwrap().day, "2031-10-04");
    }

    #[test]
    fn quarter_hour_offset_splits_midnight() {
        let db = database();
        let one = game(&db, "One");
        // Kathmandu is UTC+5:45. 23:45 to 00:45 local.
        let late = played(&db, &one, "2026-03-04T18:00:00Z", 60);
        let week = week_of(&db, &Kathmandu, "2026-03-02", "2026-03-06T10:00:00Z");
        assert_eq!(minutes(&week.shares[&late]), [15, 45]);
    }

    #[test]
    fn running_session_runs_to_now() {
        let db = database();
        let one = game(&db, "One");
        // Saturday 23:00 in Berlin, an hour and a half at the latest tick.
        let start = utc("2026-10-17T21:00:00Z");
        // The tracker here runs it.
        let here = crate::integrity::ledger::this_device().unwrap();
        crate::db::repo::devices::ensure_device(&db, &here, "test", "0.1.0").unwrap();
        let running = sessions::create_session_at(&db, &one, &here, start).unwrap();
        let live = LiveSessions::default();
        live.update(
            &running.id,
            LiveCounters {
                runtime_ms: 90 * MINUTE,
                active_ms: 90 * MINUTE,
                idle_ms: 0,
            },
            start + TimeDelta::minutes(90),
        );
        let now = (start + TimeDelta::minutes(90)).timestamp_millis();
        let week = journal_week(&db, &live, &Berlin, date("2026-10-12"), now).unwrap();
        assert_eq!(minutes(&week.shares[&running.id]), [60, 30]);
        assert_eq!(week.days[0].parts[0].end_ms, now);
        assert!(!week.days[0].parts[0].open_end);
    }

    /// Each day of `week`, oldest first, with the minutes it played and the
    /// minutes its strip draws.
    fn drawn(week: &JournalWeek) -> Vec<(String, i64, i64)> {
        week.days
            .iter()
            .rev()
            .map(|day| {
                let length: i64 = day
                    .parts
                    .iter()
                    .map(|part| part.end_ms - part.start_ms)
                    .sum();
                (day.day.clone(), day.played_ms / MINUTE, length / MINUTE)
            })
            .collect()
    }

    /// Checks `week` against the stats: each day's shares, its strip, which
    /// draws a stretch the clock showed twice once, `doubled` of it on each
    /// day, and its time played.
    fn agrees_with_stats(db: &Database, week: &JournalWeek, now: &str, doubled: &[(&str, i64)]) {
        let live = LiveSessions::default();
        let now_ms = utc(now).timestamp_millis();
        let stats = crate::playtime::totals::day_totals(
            db,
            &live,
            &Berlin,
            date("2026-01-01"),
            date("2027-01-01"),
            now_ms,
        )
        .unwrap();
        // Each day's shares add up to the time the stats count that day.
        let mut shared: BTreeMap<&str, i64> = BTreeMap::new();
        for share in week.shares.values().flatten() {
            *shared.entry(share.day.as_str()).or_default() += share.runtime_ms;
        }
        let mut counted: BTreeMap<&str, i64> = BTreeMap::new();
        for total in &stats.games {
            *counted.entry(total.bucket.as_str()).or_default() += total.runtime_ms;
        }
        for (day, runtime_ms) in &shared {
            let stats_ms = counted.get(day).copied().unwrap_or(0);
            assert_eq!(*runtime_ms, stats_ms, "shares of {day}");
        }
        // And the strip draws as much clock time as the stats count played.
        for day in &week.days {
            let mut parts: Vec<(i64, i64)> = day
                .parts
                .iter()
                .map(|part| (part.start_ms, part.end_ms))
                .collect();
            parts.sort_unstable();
            let mut drawn = 0;
            let mut reach = i64::MIN;
            for (start, end) in parts {
                let from = start.max(reach);
                drawn += (end - from).max(0);
                reach = reach.max(end);
            }
            let played = stats.played.get(&day.day).copied().unwrap_or(0);
            let twice = doubled
                .iter()
                .find(|(doubled_day, _)| *doubled_day == day.day)
                .map_or(0, |(_, ms)| *ms);
            assert_eq!(drawn + twice, played, "strip of {}", day.day);
            assert_eq!(day.played_ms, played, "{}", day.day);
        }
    }

    #[test]
    fn set_back_counts_where_shown() {
        use Mark::{Check, Step};
        let db = database();
        let (one, two) = (game(&db, "One"), game(&db, "Two"));
        // Monday 23:40 in Berlin, set back an hour at Tuesday 00:20, ended
        // Monday 23:30, before it began.
        let back = recorded(
            &db,
            &one,
            "device",
            "2026-10-05T21:40:00Z",
            &[Check(40, 40, 40), Step(40, -60), Check(50, 50, 50)],
        );
        // Wednesday 00:05, set back an hour at 00:10, ended Tuesday 23:30.
        let before = recorded(
            &db,
            &two,
            "device",
            "2026-10-06T22:05:00Z",
            &[Check(5, 5, 5), Step(5, -60), Check(25, 25, 25)],
        );
        let now = "2026-10-08T10:00:00Z";
        let week = week_of(&db, &Berlin, "2026-10-05", now);
        assert_eq!(minutes(&week.shares[&back]), [30, 20]);
        assert_eq!(minutes(&week.shares[&before]), [20, 5]);
        assert_eq!(
            drawn(&week),
            [
                ("2026-10-05".to_owned(), 30, 30),
                ("2026-10-06".to_owned(), 40, 40),
                ("2026-10-07".to_owned(), 5, 5),
            ]
        );
        // Each is listed on the day it began.
        assert!(
            week.days
                .iter()
                .any(|day| day.day == "2026-10-07" && day.session_ids == [before.clone()])
        );
        agrees_with_stats(&db, &week, now, &[]);
    }

    #[test]
    fn set_back_shows_both_weeks() {
        use Mark::{Check, Step};
        let db = database();
        let one = game(&db, "One");
        // Monday the 12th at 10:00 in Berlin, set back five days at 10:30,
        // ended Wednesday the 7th at 11:00.
        let session = recorded(
            &db,
            &one,
            "device",
            "2026-10-12T08:00:00Z",
            &[Check(30, 30, 30), Step(30, -5 * 24 * 60), Check(60, 60, 60)],
        );
        let now = "2026-10-14T10:00:00Z";
        let earlier = week_of(&db, &Berlin, "2026-10-05", now);
        assert_eq!(drawn(&earlier), [("2026-10-07".to_owned(), 30, 30)]);
        // Counted where it began and carried over into the week it showed.
        assert_eq!((earlier.sessions_count, earlier.carried_over), (0, 1));
        agrees_with_stats(&db, &earlier, now, &[]);
        let later = week_of(&db, &Berlin, "2026-10-12", now);
        assert_eq!(drawn(&later), [("2026-10-12".to_owned(), 30, 30)]);
        assert_eq!(later.days[0].session_ids, [session]);
        assert_eq!((later.sessions_count, later.carried_over), (1, 0));
        agrees_with_stats(&db, &later, now, &[]);
    }

    #[test]
    fn small_step_draws_next_day() {
        use Mark::{Check, Step};
        let db = database();
        let one = game(&db, "One");
        // Monday 23:55 in Berlin, set back two minutes at Tuesday 00:01,
        // ended at midnight on the dot.
        recorded(
            &db,
            &one,
            "device",
            "2026-10-05T21:55:00Z",
            &[Check(6, 6, 6), Step(6, -2), Check(7, 7, 7)],
        );
        let now = "2026-10-08T10:00:00Z";
        let week = week_of(&db, &Berlin, "2026-10-05", now);
        assert_eq!(
            drawn(&week),
            [
                ("2026-10-05".to_owned(), 6, 5),
                ("2026-10-06".to_owned(), 1, 1),
            ]
        );
        // The minute before midnight the clock showed twice.
        agrees_with_stats(&db, &week, now, &[("2026-10-05", MINUTE)]);
    }

    #[test]
    fn sleep_shows_as_gap() {
        let db = database();
        let one = game(&db, "One");
        // Wednesday 18:00 in Berlin, asleep from 18:30 to 19:30.
        recorded(
            &db,
            &one,
            "device",
            "2026-10-07T16:00:00Z",
            &[
                Mark::Check(30, 30, 20),
                Mark::Gap(90),
                Mark::Check(120, 60, 50),
            ],
        );
        let now = "2026-10-08T10:00:00Z";
        let week = week_of(&db, &Berlin, "2026-10-05", now);
        let parts: Vec<(i64, i64)> = week.days[0]
            .parts
            .iter()
            .map(|part| (part.start_ms, part.end_ms))
            .collect();
        let at = |text: &str| utc(text).timestamp_millis();
        assert_eq!(
            parts,
            [
                (at("2026-10-07T16:00:00Z"), at("2026-10-07T16:30:00Z")),
                (at("2026-10-07T17:30:00Z"), at("2026-10-07T18:00:00Z")),
            ]
        );
        agrees_with_stats(&db, &week, now, &[]);
    }

    #[test]
    fn journal_days_match_stats_days() {
        let db = database();
        let (a, b, client, match_game) = (
            game(&db, "A"),
            game(&db, "B"),
            game(&db, "Client"),
            game(&db, "Match"),
        );
        games::set_steps_aside(&db, &client, true).unwrap();
        // Monday in Berlin: A from 21:00 to 23:30, B beside it from 22:00 to
        // 01:00. Tuesday: a client from 18:00 to 21:00 with a match inside.
        // Wednesday: B asleep for an hour in the middle of two.
        played(&db, &a, "2026-10-05T19:00:00Z", 150);
        played(&db, &b, "2026-10-05T20:00:00Z", 180);
        played(&db, &client, "2026-10-06T16:00:00Z", 180);
        played(&db, &match_game, "2026-10-06T17:00:00Z", 60);
        recorded(
            &db,
            &b,
            "device",
            "2026-10-07T16:00:00Z",
            &[
                Mark::Check(30, 30, 20),
                Mark::Gap(90),
                Mark::Check(120, 60, 50),
            ],
        );
        let now = "2026-10-08T10:00:00Z";
        let now_ms = utc(now).timestamp_millis();
        let live = LiveSessions::default();
        let week = week_of(&db, &Berlin, "2026-10-05", now);
        let stats = crate::playtime::totals::day_totals(
            &db,
            &live,
            &Berlin,
            date("2026-01-01"),
            date("2027-01-01"),
            now_ms,
        )
        .unwrap();

        let year = year_play(&db, &live, &Berlin, 2026, date("2026-10-08"), now_ms).unwrap();
        for day in &week.days {
            assert_eq!(day.played_ms, stats.played[&day.day], "{}", day.day);
            let in_year = year.played_days.iter().find(|each| each.bucket == day.day);
            assert_eq!(Some(day.played_ms), in_year.map(|each| each.played_ms));
        }
        let played: Vec<i64> = week.days.iter().map(|day| day.played_ms / MINUTE).collect();
        assert_eq!(played, [60, 240, 180]);
        assert_eq!(year.played_ms, stats.played_ms());
        assert_eq!(year.played_ms, week.played_ms);
        // Each game's week is its time in the stats' days.
        let days = play_totals(
            &db,
            &live,
            &Berlin,
            date("2026-10-05"),
            date("2026-10-12"),
            Bucket::Day,
            None,
            now_ms,
        )
        .unwrap();
        // Each game's part of the week is at most its own time in the
        // stats' days, and the parts add up to the week's time played.
        for part in &week.split {
            let summed: i64 = days
                .iter()
                .filter(|total| total.game_id == part.game_id)
                .map(|total| total.runtime_ms)
                .sum();
            assert!(part.runtime_ms <= summed, "{}", part.game_id);
        }
        let parts: i64 = week.split.iter().map(|part| part.runtime_ms).sum();
        assert_eq!(parts, week.played_ms);
    }
    #[test]
    fn week_splits_shared_play() {
        let db = database();
        let (a, b) = (game(&db, "A"), game(&db, "B"));
        // Monday in Berlin: A from 21:00 to 23:30, B beside it from 22:00 to
        // 01:00, so each takes half of the ninety minutes they shared.
        played(&db, &a, "2026-10-05T19:00:00Z", 150);
        played(&db, &b, "2026-10-05T20:00:00Z", 180);
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-08T10:00:00Z");
        let split: Vec<(&str, i64, i64)> = week
            .split
            .iter()
            .map(|time| {
                let minutes = (time.runtime_ms / MINUTE, time.active_ms / MINUTE);
                (time.game_id.as_str(), minutes.0, minutes.1)
            })
            .collect();
        assert_eq!(split, [(b.as_str(), 135, 135), (a.as_str(), 105, 105)]);
        let summed: i64 = week.split.iter().map(|time| time.runtime_ms).sum();
        assert_eq!(summed, week.played_ms);
        let top = TopGame {
            game_id: b,
            hidden: false,
        };
        assert_eq!(week.top_game, Some(top));
    }

    #[test]
    fn hidden_top_game_says_so() {
        let db = database();
        let (shown, hidden) = (game(&db, "Shown"), game(&db, "Hidden"));
        played(&db, &shown, "2026-10-05T16:00:00Z", 30);
        played(&db, &hidden, "2026-10-05T18:00:00Z", 60);
        games::update_game(
            &db,
            &hidden,
            &crate::db::models::UpdateGame {
                title: None,
                executable_path: None,
                install_folder: None,
                launcher_source: None,
                is_hidden: Some(true),
            },
        )
        .unwrap();
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-08T10:00:00Z");
        let top = TopGame {
            game_id: hidden,
            hidden: true,
        };
        assert_eq!(week.top_game, Some(top));
    }

    #[test]
    fn top_game_by_active_first() {
        // Ties on active time fall to the time played, then to the id.
        let time = |game_id: &str, runtime_ms: i64, active_ms: i64| GameTime {
            game_id: game_id.into(),
            runtime_ms,
            active_ms,
            idle_ms: runtime_ms - active_ms,
        };
        let split = BTreeMap::from([
            ("a".to_owned(), [50, 40, 10]),
            ("b".to_owned(), [60, 40, 20]),
            ("c".to_owned(), [60, 40, 20]),
            ("d".to_owned(), [90, 30, 60]),
        ]);
        let totals = DayTotals {
            games: Vec::new(),
            played: BTreeMap::new(),
            split,
        };
        assert_eq!(
            split_times(&totals),
            [
                time("b", 60, 40),
                time("c", 60, 40),
                time("a", 50, 40),
                time("d", 90, 30)
            ]
        );
    }

    #[test]
    fn status_change_counts_time_before() {
        let db = database();
        let one = game(&db, "One");
        played(&db, &one, "2026-09-28T18:00:00Z", 60);
        // Two hours from 18:00, finished at 19:10 while it still ran.
        played(&db, &one, "2026-10-06T18:00:00Z", 120);
        status_at(&db, &one, "finished", "2026-10-06T19:10:00Z");
        status_at(&db, &one, "none", "2026-10-06T19:20:00Z");
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        assert_eq!(week.status_changes.len(), 1);
        assert_eq!(week.status_changes[0].status, "finished");
        assert_eq!(played_before(&week), [60 + 70]);
        // The week before shows no change.
        let before = week_of(&db, &Berlin, "2026-09-28", "2026-10-07T10:00:00Z");
        assert!(before.status_changes.is_empty());
    }

    #[test]
    fn status_change_counts_earlier_playtime() {
        // A linked install and Steam's earlier playtime count before the change.
        let db = database();
        let (steam, gog) = (game(&db, "Steam"), game(&db, "GOG"));
        played(&db, &steam, "2026-10-05T18:00:00Z", 60);
        played(&db, &gog, "2026-10-06T18:00:00Z", 90);
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        crate::db::repo::earlier_playtime::replace_earlier_playtime(
            &db,
            &[crate::db::models::EarlierPlaytime {
                game_id: steam.clone(),
                source: "steam".into(),
                launcher_minutes: 600,
                tracked_before_ms: 0,
                earlier_ms: 0,
                last_played_at: None,
                imported_at: "2026-01-01T00:00:00Z".into(),
            }],
        )
        .unwrap();
        status_at(&db, &steam, "dropped", "2026-10-07T08:00:00Z");
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        assert_eq!(played_before(&week), [600 + 60 + 90]);
    }

    #[test]
    fn status_change_skips_set_aside() {
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        // Three hours of the client with an hour of a match inside.
        played(&db, &client, "2026-10-05T18:00:00Z", 180);
        played(&db, &match_game, "2026-10-05T19:00:00Z", 60);
        status_at(&db, &client, "finished", "2026-10-06T08:00:00Z");
        let week = week_of(&db, &Berlin, "2026-10-05", "2026-10-07T10:00:00Z");
        assert_eq!(played_before(&week), [120]);
    }

    #[test]
    fn status_change_counts_running_session() {
        // The running session counts only up to the change.
        let db = database();
        let one = game(&db, "One");
        let start = utc("2026-10-17T18:00:00Z");
        // The tracker here runs it.
        let here = crate::integrity::ledger::this_device().unwrap();
        crate::db::repo::devices::ensure_device(&db, &here, "test", "0.1.0").unwrap();
        let running = sessions::create_session_at(&db, &one, &here, start).unwrap();
        let live = LiveSessions::default();
        live.update(
            &running.id,
            LiveCounters {
                runtime_ms: 90 * MINUTE,
                active_ms: 90 * MINUTE,
                idle_ms: 0,
            },
            start + TimeDelta::minutes(90),
        );
        status_at(&db, &one, "playing", "2026-10-17T19:00:00Z");
        let now = (start + TimeDelta::minutes(90)).timestamp_millis();
        let week = journal_week(&db, &live, &Berlin, date("2026-10-12"), now).unwrap();
        assert_eq!(played_before(&week), [60]);
    }
}
