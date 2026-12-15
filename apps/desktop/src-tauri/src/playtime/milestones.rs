// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A game's marks: the hour marks its counted time passed, each with the
//! session that passed it and the local day it did, its records, and its
//! next hour mark.
//! They are worked out at each read from the sessions that are play, counted
//! as every page counts them, in the order of `journal::play_order`, so a
//! line's words and the marks weigh a session against the same past, and a
//! correction, a merge or a link moves a mark with the time it stands on.
//! Nothing is stored. The pages pick which marks to show and word them.
//!
//! An hour mark falls on the day the clock showed when the session's
//! counted time passed it: its time is taken in the order it was played,
//! so past midnight it falls on the next day, and after the clock was set
//! back on the day the clock showed then, which may lie before its start.
//!
//! A record is a session longer than every earlier one of its game, or of
//! every game in the local year it began in, and falls on the day it began.
//! Only a session whose length is settled sets one: it ended or nothing
//! adds to it any more, its check is known and it is not Suspicious. A
//! Suspicious session counts toward hours, as the totals count it, but no
//! record is weighed against it, nor is it among the earlier sessions a
//! record needs, as its length is in doubt. Nor is one whose check is not
//! known yet, so a record waits for it. A game with playtime from before
//! Vaultime has no record of its own, as that may hold a longer session,
//! and a year has none unless Vaultime saw it whole, see
//! `RecordRead::first_whole_year`.
//!
//! The marks of one day come in the order they happened, see `sort_marks`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Datelike, NaiveDate, TimeDelta, TimeZone, Utc};
use rusqlite::Connection;
use serde::Serialize;

use crate::constants::{
    EARLIER_PLAYTIME_MIN_MS, MILESTONE_HOURS, MILESTONE_STEP_HOURS,
    MILESTONE_YEAR_RECORD_MIN_EARLIER, PLAY_SLICE_MS, SESSION_RECORD_MIN_EARLIER,
    SESSION_RECORD_MIN_MS,
};
use crate::db::models::{EarlierPlaytime, Session};
use crate::db::repo::sessions::show_running_elsewhere_in;
use crate::error::Result;
use crate::integrity;
use crate::playtime::extent::strays;
use crate::playtime::journal::{local_day, play_order};
use crate::playtime::slices::{Span, apportion, slice_of, wall_ms};
use crate::playtime::totals::{SharedAt, record_spans, running_ids, running_spans};
use crate::tracking::live::LiveSessions;

/// What a mark says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum MilestoneWhat {
    /// The game's counted time with its playtime from before Vaultime
    /// passed `hours`.
    Hours { hours: u32 },
    /// The game's longest session yet, which counted `runtime_ms`, longer
    /// than every earlier one, the longest of which counted `beaten_ms`.
    LongestGame { runtime_ms: i64, beaten_ms: i64 },
    /// The longest session yet of every game in the local `year` it began
    /// in, which counted `runtime_ms`.
    LongestYear { runtime_ms: i64, year: i32 },
}

impl MilestoneWhat {
    /// Where a mark comes among those of one moment: the hours a session
    /// passes before the records it sets.
    fn rank(&self) -> u8 {
        match self {
            Self::Hours { .. } => 0,
            Self::LongestGame { .. } => 1,
            Self::LongestYear { .. } => 2,
        }
    }
}

/// A point in a game's history worth a line of its own, worked out at each
/// read, see `playtime::milestones`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Milestone {
    /// The game shown.
    pub game_id: String,
    /// The session that made it, none for an hour mark of the playtime from
    /// before Vaultime.
    pub session_id: Option<String>,
    /// The local day it fell on, "2026-07-23", for an hour mark the day its
    /// session's counted time passed it, none for play before Vaultime, for
    /// a record the day its session began.
    pub day: Option<String>,
    pub what: MilestoneWhat,
    /// When it happened, in Unix milliseconds, which orders the marks of one
    /// day: for an hour mark the moment its session's time passed it, for a
    /// record its session's start, the earliest for one before Vaultime.
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub(crate) at_ms: i64,
}

/// Puts `marks` in order: by day, those without one first, then by when
/// each happened, then by kind, see `MilestoneWhat::rank`.
pub(crate) fn sort_marks(marks: &mut [Milestone]) {
    marks.sort_by(|a, b| (&a.day, a.at_ms, a.what.rank()).cmp(&(&b.day, b.at_ms, b.what.rank())));
}

/// The next hour mark of a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct NextHourMark {
    pub hours: u32,
    /// The hour mark before it, 0 before the first.
    pub from_hours: u32,
    /// The counted time left to it.
    pub left_ms: i64,
}

/// A game's marks and its next hour mark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct GameMilestones {
    /// Oldest first, see `sort_marks`, those of the playtime from before
    /// Vaultime first of all.
    pub reached: Vec<Milestone>,
    pub next: NextHourMark,
}

/// What a page works the marks out from, read in its transaction.
pub(crate) struct PlayRead<'a> {
    /// Sessions counted as every page counts them: of each game whose
    /// marks are asked for, every session up to the last one asked for. It
    /// may hold more.
    pub(crate) sessions: &'a [Session],
    /// The game each linked game shows as.
    pub(crate) shown_as: &'a HashMap<String, String>,
    /// Each game's playtime from before Vaultime, by the game it shows as.
    pub(crate) earlier_ms: &'a HashMap<String, i64>,
    /// Where the time each session counts with another copy of its game
    /// fell, as `totals::show_counted_in` found it with `sessions`.
    pub(crate) shared_at: &'a SharedAt,
    /// The games shown whose marks are asked for, every game where none.
    pub(crate) games: Option<&'a BTreeSet<String>>,
    /// The sessions whose hour marks are asked for, every one where none,
    /// as finding the day of a mark reads the play of its session.
    pub(crate) marked: Option<&'a HashSet<&'a str>>,
}

/// What decides the records of a page's sessions beside the sessions
/// themselves, read in its transaction, see `note_records`.
pub(crate) struct RecordRead {
    /// The sessions whose length is settled: those that ended and those
    /// left open that nothing adds to any more. One that runs, here or on
    /// another device, or that a phone still holds open may still grow.
    whole: HashSet<String>,
    /// The first local year Vaultime saw whole, from 1 January on: the year
    /// after its first tracked session and after every end of the play it
    /// did not see, see `unseen_ends`. None without a tracked session.
    first_whole_year: Option<i32>,
}

impl RecordRead {
    /// What decides the records of `sessions` as stored, before
    /// `show_running_elsewhere_in` ends an open one at its last event for
    /// the pages, by the local years of `tz`, with the playtime from before
    /// Vaultime `before_vaultime` of each game shown, which `shown_as` maps
    /// the games to.
    pub(crate) fn read_in<Tz: TimeZone>(
        conn: &Connection,
        tz: &Tz,
        sessions: &[Session],
        (before_vaultime, shown_as): (&[EarlierPlaytime], &HashMap<String, String>),
        now_ms: i64,
    ) -> Result<Self> {
        let mut open: Vec<Session> = sessions
            .iter()
            .filter(|session| session.ended_at_wall.is_none())
            .cloned()
            .collect();
        show_running_elsewhere_in(conn, &integrity::ledger::this_device()?, &mut open)?;
        let whole = sessions
            .iter()
            .filter(|session| session.ended_at_wall.is_some())
            .map(|session| session.id.clone())
            .chain(
                open.into_iter()
                    .filter(|session| session.left_open_on.is_some())
                    .map(|session| session.id),
            )
            .collect();
        let seen_from = match first_tracked_ms(conn)? {
            Some(first) => Some(
                unseen_ends(conn, before_vaultime, shown_as, now_ms)?
                    .into_iter()
                    .fold(first, i64::max),
            ),
            None => None,
        };
        let first_whole_year = seen_from
            .and_then(DateTime::<Utc>::from_timestamp_millis)
            .map(|last| last.with_timezone(tz).year() + 1);
        Ok(Self {
            whole,
            first_whole_year,
        })
    }
}

/// Sessions with time that were tracked, those added by hand left out, as
/// they hold play Vaultime did not see.
const TRACKED_SESSIONS: &str = "(ended_at_wall IS NULL OR runtime_ms > 0)
     AND NOT EXISTS (SELECT 1 FROM session_events AS manual
         WHERE manual.session_id = sessions.id AND manual.event_type = 'added_manually')";

/// When the first tracked session began, in milliseconds, see
/// `TRACKED_SESSIONS`.
fn first_tracked_ms(conn: &Connection) -> Result<Option<i64>> {
    // The earliest start that reads, as one that does not may sort first.
    let mut earliest = None;
    {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT started_at_wall FROM sessions WHERE {TRACKED_SESSIONS} ORDER BY started_at_wall"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if let Some(start) = wall_ms(&row.get::<_, String>(0)?) {
                earliest = Some(start);
                break;
            }
        }
    }
    let Some(earliest) = earliest else {
        return Ok(None);
    };
    // Stored times may differ in form, so those up to a day later weigh in
    // on the clock.
    let before =
        DateTime::<Utc>::from_timestamp_millis(earliest + TimeDelta::days(1).num_milliseconds())
            .map_or_else(|| "~".to_owned(), integrity::format_timestamp);
    let starts = conn
        .prepare_cached(&format!(
            "SELECT started_at_wall FROM sessions WHERE started_at_wall < ?1 AND {TRACKED_SESSIONS}"
        ))?
        .query_map([before], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(starts.iter().filter_map(|start| wall_ms(start)).min())
}

/// Where the play Vaultime did not see ends, for each playtime from before
/// Vaultime of `before_vaultime` that counts as some, in milliseconds: the
/// earlier of the day its launcher last saw play and the game's first
/// tracked session on any device, as the launcher's day also holds play
/// Vaultime tracked. Without a tracked session it ends on that day, without
/// a day where the playtime came in, else now.
fn unseen_ends(
    conn: &Connection,
    before_vaultime: &[EarlierPlaytime],
    shown_as: &HashMap<String, String>,
    now_ms: i64,
) -> Result<Vec<i64>> {
    let counted: Vec<&EarlierPlaytime> = before_vaultime
        .iter()
        .filter(|entry| entry.earlier_ms >= EARLIER_PLAYTIME_MIN_MS)
        .collect();
    if counted.is_empty() {
        return Ok(Vec::new());
    }
    let shown = counted.iter().map(|entry| entry.game_id.as_str()).collect();
    let first = first_tracked_by_game(conn, &shown, shown_as)?;
    Ok(counted
        .into_iter()
        .map(|entry| {
            let last = entry.last_played_at.as_deref().and_then(wall_ms);
            match (last, first.get(&entry.game_id).copied()) {
                (Some(last), Some(first)) => last.min(first),
                (Some(at), None) | (None, Some(at)) => at,
                (None, None) => wall_ms(&entry.imported_at).unwrap_or(now_ms),
            }
        })
        .collect())
}

/// When the first tracked session of each of the games `shown` began, in
/// milliseconds, the games `shown_as` maps to one of them included, see
/// `TRACKED_SESSIONS`.
fn first_tracked_by_game(
    conn: &Connection,
    shown: &HashSet<&str>,
    shown_as: &HashMap<String, String>,
) -> Result<HashMap<String, i64>> {
    let recorded: Vec<&str> = shown_as
        .iter()
        .filter(|(_, target)| shown.contains(target.as_str()))
        .map(|(game, _)| game.as_str())
        .chain(shown.iter().copied())
        .collect();
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT game_id, started_at_wall FROM sessions
             WHERE game_id IN (SELECT value FROM json_each(?1)) AND {TRACKED_SESSIONS}"
    ))?;
    let rows = stmt.query_map(
        [serde_json::to_string(&recorded).unwrap_or_default()],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    let mut first: HashMap<String, i64> = HashMap::new();
    for row in rows {
        let (game, start) = row?;
        let Some(start) = wall_ms(&start) else {
            continue;
        };
        let game = shown_as.get(&game).cloned().unwrap_or(game);
        first
            .entry(game)
            .and_modify(|at| *at = (*at).min(start))
            .or_insert(start);
    }
    Ok(first)
}

/// The counted time of `hours`, in milliseconds.
fn hours_ms(hours: u32) -> i64 {
    TimeDelta::hours(i64::from(hours)).num_milliseconds()
}

/// The first hour mark past `played_ms` of counted time.
fn mark_after(played_ms: i64) -> u32 {
    MILESTONE_HOURS
        .iter()
        .copied()
        .find(|&hours| hours_ms(hours) > played_ms)
        .unwrap_or_else(|| {
            let steps = played_ms.div_euclid(hours_ms(MILESTONE_STEP_HOURS)) + 1;
            u32::try_from(steps)
                .map_or(u32::MAX, |steps| steps.saturating_mul(MILESTONE_STEP_HOURS))
        })
}

/// The hour mark before `hours`, 0 before the first.
fn mark_before(hours: u32) -> u32 {
    match MILESTONE_HOURS.iter().position(|&each| each == hours) {
        Some(at) => at
            .checked_sub(1)
            .map_or(0, |before| MILESTONE_HOURS[before]),
        None => hours
            .saturating_sub(MILESTONE_STEP_HOURS)
            .max(MILESTONE_HOURS[MILESTONE_HOURS.len() - 1]),
    }
}

/// The hour marks past `from_ms` of counted time up to `to_ms`, the
/// smallest first.
fn marks_between(from_ms: i64, to_ms: i64) -> Vec<u32> {
    let mut marks = Vec::new();
    let mut mark = mark_after(from_ms);
    while hours_ms(mark) <= to_ms {
        marks.push(mark);
        let next = mark_after(hours_ms(mark));
        // Past the largest mark there is none to find.
        if next <= mark {
            break;
        }
        mark = next;
    }
    marks
}

/// An hour mark a session passed, and how much of its counted time it took.
struct Crossing<'a> {
    session: &'a Session,
    start_ms: i64,
    hours: u32,
    into_ms: i64,
}

/// The hour marks of a game with `earlier_ms` of playtime from before
/// Vaultime and the sessions `play` in order: those the earlier playtime
/// holds, those each session passed, and the game's counted time in all.
fn hours_of<'a>(
    play: &[(i64, &'a Session)],
    earlier_ms: i64,
) -> (Vec<u32>, Vec<Crossing<'a>>, i64) {
    let before = marks_between(0, earlier_ms);
    let mut played = earlier_ms.max(0);
    let mut crossings = Vec::new();
    for &(start_ms, session) in play {
        let counted = session.counted_runtime_ms.max(0);
        for hours in marks_between(played, played + counted) {
            crossings.push(Crossing {
                session,
                start_ms,
                hours,
                into_ms: hours_ms(hours) - played,
            });
        }
        played += counted;
    }
    (before, crossings, played)
}

/// The counted time of a session in the order it was played, in parts that
/// each lie in one quarter hour: its stretches `spans` in that order, each
/// cut at the quarter hours, less what the session counted with another copy
/// of its game in each, `elsewhere` as `Sharing::shared_at` gives it, which
/// each part of that quarter hour gives its share of. Each part comes with
/// where it starts on the clock.
fn counted_parts(spans: &[Span], elsewhere: &[(i64, i64)]) -> Vec<(i64, i64)> {
    // Each part: its quarter hour, where it starts, its runtime.
    let mut parts: Vec<(i64, i64, i64)> = Vec::new();
    for span in spans.iter().filter(|span| span.runtime_ms > 0) {
        if span.length_ms() == 0 {
            parts.push((slice_of(span.start_ms), span.start_ms, span.runtime_ms));
            continue;
        }
        let (mut quarters, mut lengths) = (Vec::new(), Vec::new());
        let mut quarter = slice_of(span.start_ms);
        while quarter < span.end_ms {
            let overlap = span.end_ms.min(quarter + PLAY_SLICE_MS) - span.start_ms.max(quarter);
            if overlap > 0 {
                quarters.push(quarter);
                lengths.push(overlap);
            }
            quarter += PLAY_SLICE_MS;
        }
        for (quarter, runtime) in quarters
            .into_iter()
            .zip(apportion(&lengths, span.runtime_ms))
        {
            parts.push((quarter, span.start_ms.max(quarter), runtime));
        }
    }
    let mut shared: HashMap<i64, i64> = HashMap::new();
    for &(quarter, runtime) in elsewhere {
        *shared.entry(slice_of(quarter)).or_default() += runtime;
    }
    let mut in_quarter: HashMap<i64, i64> = HashMap::new();
    for &(quarter, _, runtime) in &parts {
        *in_quarter.entry(quarter).or_default() += runtime;
    }
    parts
        .into_iter()
        .map(|(quarter, start, runtime)| {
            let whole = in_quarter[&quarter];
            let away = shared.get(&quarter).map_or(0, |ms| (*ms).clamp(0, whole));
            let share = i128::from(away) * i128::from(runtime) / i128::from(whole.max(1));
            (start, runtime - i64::try_from(share).unwrap_or(runtime))
        })
        .collect()
}

/// Where the running sum of `parts`, see `counted_parts`, reaches `into_ms`:
/// where the part it reaches it in starts, and the moment it does, as the
/// part's time runs from its start. The last part that counts where
/// rounding leaves the sum short.
fn reaching(parts: &[(i64, i64)], into_ms: i64) -> Option<(i64, i64)> {
    let mut before = 0;
    let mut last = None;
    for &(start, runtime) in parts.iter().filter(|(_, runtime)| *runtime > 0) {
        last = Some((start, start + (into_ms - before).clamp(0, runtime)));
        before += runtime;
        if before >= into_ms {
            break;
        }
    }
    last
}

/// The quarter hours each of the sessions `ids` keeps in `play_slices`,
/// each with its runtime, in the order they come.
fn stored_quarters(conn: &Connection, ids: &[&str]) -> Result<HashMap<String, Vec<(i64, i64)>>> {
    let mut stored: HashMap<String, Vec<(i64, i64)>> = HashMap::new();
    if ids.is_empty() {
        return Ok(stored);
    }
    let mut stmt = conn.prepare_cached(
        "SELECT session_id, slice_start, runtime_ms FROM play_slices
             WHERE session_id IN (SELECT value FROM json_each(?1)) AND runtime_ms > 0
             ORDER BY session_id, slice_start",
    )?;
    let rows = stmt.query_map([serde_json::to_string(ids).unwrap_or_default()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    for row in rows {
        let (id, start, runtime) = row?;
        stored.entry(id).or_default().push((start, runtime));
    }
    Ok(stored)
}

/// The quarter hours of `quarters`, see `stored_quarters`, less what the
/// session counted with another copy of its game in each, `elsewhere` as
/// `Sharing::shared_at` gives it, each with where it starts on the clock.
fn counted_quarters(quarters: Vec<(i64, i64)>, elsewhere: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut shared: HashMap<i64, i64> = HashMap::new();
    for &(quarter, runtime) in elsewhere {
        *shared.entry(slice_of(quarter)).or_default() += runtime;
    }
    quarters
        .into_iter()
        .map(|(quarter, runtime)| {
            let away = shared.get(&quarter).map_or(0, |ms| (*ms).clamp(0, runtime));
            (quarter, runtime - away)
        })
        .collect()
}

/// The counted time of each of the sessions `crossing` in the order it was
/// played, in parts that each lie in one quarter hour: for a session the
/// tracker here does not run, closed or held open elsewhere, the quarter
/// hours it keeps, which come in that order where its clock never went
/// back, else the stretches of its record, and for one the tracker here
/// runs those placed now, see `counted_parts`. Only sessions that pass a
/// mark are read.
fn crossing_parts(
    conn: &Connection,
    live: &LiveSessions,
    crossing: &[&Session],
    shared_at: &SharedAt,
    now_ms: i64,
) -> Result<HashMap<String, Vec<(i64, i64)>>> {
    let running = running_ids(conn)?;
    let strays = strays(conn)?;
    let stored: Vec<&str> = crossing
        .iter()
        .filter(|session| !running.contains(&session.id) && !strays.contains(&session.id))
        .map(|session| session.id.as_str())
        .collect();
    let mut quarters = stored_quarters(conn, &stored)?;
    let mut parts = HashMap::new();
    for session in crossing {
        let elsewhere = shared_at.get(&session.id).map_or(&[][..], Vec::as_slice);
        let counted = if running.contains(&session.id) {
            counted_parts(&running_spans(conn, live, session, now_ms)?, elsewhere)
        } else if strays.contains(&session.id) {
            counted_parts(&record_spans(conn, session, now_ms)?, elsewhere)
        } else {
            counted_quarters(quarters.remove(&session.id).unwrap_or_default(), elsewhere)
        };
        parts.insert(session.id.clone(), counted);
    }
    Ok(parts)
}

/// Each game's marks and next hour mark, by the game shown: every game with
/// play among `read.sessions` and every game with playtime from before
/// Vaultime. Local days are those of `tz`, running sessions count up to the
/// tracker's latest tick, at `now_ms`.
pub(crate) fn milestones_in<Tz: TimeZone>(
    conn: &Connection,
    live: &LiveSessions,
    tz: &Tz,
    read: &PlayRead,
    now_ms: i64,
) -> Result<BTreeMap<String, GameMilestones>> {
    let order = play_order(read.sessions, read.shown_as);
    let asked = |game: &str| read.games.is_none_or(|games| games.contains(game));
    let mut games: BTreeSet<&str> = order.keys().map(String::as_str).collect();
    games.extend(
        read.earlier_ms
            .iter()
            .filter(|(_, ms)| **ms > 0)
            .map(|(game, _)| game.as_str()),
    );
    games.retain(|game| asked(game));
    let mut found = Vec::new();
    for game in games {
        let play = order.get(game).map_or(&[][..], Vec::as_slice);
        let earlier = read.earlier_ms.get(game).copied().unwrap_or(0);
        let (before, mut crossings, played) = hours_of(play, earlier);
        crossings.retain(|each| {
            read.marked
                .is_none_or(|marked| marked.contains(each.session.id.as_str()))
        });
        found.push((game, (before, crossings, played)));
    }
    let mut crossing: Vec<&Session> = Vec::new();
    let mut seen = HashSet::new();
    for (_, (_, crossings, _)) in &found {
        for each in crossings {
            if seen.insert(each.session.id.as_str()) {
                crossing.push(each.session);
            }
        }
    }
    let parts = crossing_parts(conn, live, &crossing, read.shared_at, now_ms)?;
    let format = |day: NaiveDate| day.format("%Y-%m-%d").to_string();
    let mut milestones = BTreeMap::new();
    for (game, (before, crossings, played)) in found {
        let mut reached: Vec<Milestone> = before
            .into_iter()
            .map(|hours| Milestone {
                game_id: game.to_owned(),
                session_id: None,
                day: None,
                what: MilestoneWhat::Hours { hours },
                at_ms: i64::MIN,
            })
            .collect();
        for Crossing {
            session,
            start_ms,
            hours,
            into_ms,
        } in crossings
        {
            // A session without stretches to spread falls on its start.
            let passed = parts
                .get(&session.id)
                .and_then(|parts| reaching(parts, into_ms));
            // The day of its part, as the moment at the end of a part is
            // the start of the next quarter hour.
            let day = passed
                .and_then(|(part, _)| local_day(tz, part))
                .or_else(|| {
                    wall_ms(&session.started_at_wall).and_then(|start| local_day(tz, start))
                });
            reached.push(Milestone {
                game_id: game.to_owned(),
                session_id: Some(session.id.clone()),
                day: day.map(format),
                what: MilestoneWhat::Hours { hours },
                // Never before its session, as a clock set back may place it.
                at_ms: passed.map_or(start_ms, |(_, at)| at.max(start_ms)),
            });
        }
        sort_marks(&mut reached);
        let hours = mark_after(played);
        milestones.insert(
            game.to_owned(),
            GameMilestones {
                reached,
                next: NextHourMark {
                    hours,
                    from_hours: mark_before(hours),
                    left_ms: hours_ms(hours) - played,
                },
            },
        );
    }
    Ok(milestones)
}

/// Notes the records among the sessions of `read`, as checked, in
/// `milestones`, each among the marks of the game it shows as, see the
/// words on records above. A session of `unchecked`, whose check is not
/// known yet, sets none and is not among the earlier sessions one needs,
/// though later ones are weighed against it, so a record waits for it.
pub(crate) fn note_records<Tz: TimeZone>(
    milestones: &mut BTreeMap<String, GameMilestones>,
    tz: &Tz,
    read: &PlayRead,
    records: &RecordRead,
    unchecked: &HashSet<String>,
) {
    let doubtful = |session: &Session| session.integrity_status == integrity::STATUS_SUSPICIOUS;
    let known = |session: &Session| !doubtful(session) && !unchecked.contains(&session.id);
    let settled = |session: &Session| {
        known(session)
            && records.whole.contains(&session.id)
            && session.counted_runtime_ms >= SESSION_RECORD_MIN_MS
    };
    let asked = |game: &str| read.games.is_none_or(|games| games.contains(game));
    let mark = |game: &str, start_ms: i64, session: &Session, what: MilestoneWhat| Milestone {
        game_id: game.to_owned(),
        session_id: Some(session.id.clone()),
        day: local_day(tz, start_ms).map(|day| day.format("%Y-%m-%d").to_string()),
        what,
        at_ms: start_ms,
    };
    let order = play_order(read.sessions, read.shown_as);
    let mut found = Vec::new();
    for (game, play) in order.iter().filter(|(game, _)| asked(game)) {
        if read.earlier_ms.get(game).copied().unwrap_or(0) >= EARLIER_PLAYTIME_MIN_MS {
            continue;
        }
        // Only sessions whose length is known not to be in doubt count as
        // earlier ones.
        let (mut before, mut longest) = (0, 0);
        for &(start_ms, session) in play {
            let runtime_ms = session.counted_runtime_ms;
            if before >= SESSION_RECORD_MIN_EARLIER && runtime_ms > longest && settled(session) {
                let what = MilestoneWhat::LongestGame {
                    runtime_ms,
                    beaten_ms: longest,
                };
                found.push(mark(game, start_ms, session, what));
            }
            before += usize::from(known(session));
            if !doubtful(session) {
                longest = longest.max(runtime_ms);
            }
        }
    }
    if let Some(first_whole_year) = records.first_whole_year {
        let mut all: Vec<(i64, &str, &Session)> = order
            .iter()
            .flat_map(|(game, play)| {
                play.iter()
                    .map(move |&(start_ms, session)| (start_ms, game.as_str(), session))
            })
            .collect();
        all.sort_by(|(a_ms, _, a), (b_ms, _, b)| (a_ms, &a.id).cmp(&(b_ms, &b.id)));
        // Each year's sessions so far and the longest of them.
        let mut years: HashMap<i32, (usize, i64)> = HashMap::new();
        for (start_ms, game, session) in all {
            let Some(year) = local_day(tz, start_ms).map(|day| day.year()) else {
                continue;
            };
            let (before, longest) = years.entry(year).or_default();
            let runtime_ms = session.counted_runtime_ms;
            if year >= first_whole_year
                && *before >= MILESTONE_YEAR_RECORD_MIN_EARLIER
                && runtime_ms > *longest
                && settled(session)
                && asked(game)
            {
                let what = MilestoneWhat::LongestYear { runtime_ms, year };
                found.push(mark(game, start_ms, session, what));
            }
            *before += usize::from(known(session));
            if !doubtful(session) {
                *longest = (*longest).max(runtime_ms);
            }
        }
    }
    for record in found {
        if let Some(marks) = milestones.get_mut(&record.game_id) {
            marks.reached.push(record);
        }
    }
    for marks in milestones.values_mut() {
        sort_marks(&mut marks.reached);
    }
}

#[cfg(test)]
mod tests {
    use chrono_tz::Europe::Berlin;

    use super::*;
    use crate::db::connection::Database;
    use crate::db::models::EarlierPlaytime;
    use crate::db::repo::{corrections, earlier_playtime, games};
    use crate::earlier::shown_earlier_playtime_in;
    use crate::playtime::journal::earlier_by_game;
    use crate::playtime::testing::{MINUTE, Mark, database, game, played, recorded, utc};
    use crate::playtime::totals::as_shown_in;
    use crate::tracking::live::LiveCounters;

    const HOUR: i64 = 60 * MINUTE;

    /// Each game's marks as the list of every session reads them, at
    /// `now`, by the days of Berlin, its records once its chains are
    /// checked.
    fn marks_at(db: &Database, live: &LiveSessions, now: &str) -> BTreeMap<String, GameMilestones> {
        let now_ms = utc(now).timestamp_millis();
        let (mut listing, mut found, records, links, earlier, shared_at) = db
            .with_transaction(|conn| {
                let mut listing = crate::db::repo::sessions::listed_in(conn)?;
                let sharing = as_shown_in(conn, live, &mut listing.sessions, now_ms)?;
                let links = games::links_in(conn)?;
                let before_vaultime = shown_earlier_playtime_in(conn)?;
                let earlier = earlier_by_game(&before_vaultime);
                let read = PlayRead {
                    sessions: &listing.sessions,
                    shown_as: &links,
                    earlier_ms: &earlier,
                    shared_at: &sharing.shared_at,
                    games: None,
                    marked: None,
                };
                let found = milestones_in(conn, live, &Berlin, &read, now_ms)?;
                let records = RecordRead::read_in(
                    conn,
                    &Berlin,
                    &listing.sessions,
                    (&before_vaultime, &links),
                    now_ms,
                )?;
                Ok((listing, found, records, links, earlier, sharing.shared_at))
            })
            .unwrap();
        crate::db::repo::sessions::check_listed(db, &mut listing).unwrap();
        let read = PlayRead {
            sessions: &listing.sessions,
            shown_as: &links,
            earlier_ms: &earlier,
            shared_at: &shared_at,
            games: None,
            marked: None,
        };
        let unchecked = listing.unchecked.iter().cloned().collect();
        note_records(&mut found, &Berlin, &read, &records, &unchecked);
        found
    }

    /// The marks of `game_id` with nothing running.
    fn marks_of(db: &Database, game_id: &str) -> GameMilestones {
        marks_at(db, &LiveSessions::default(), "2026-12-01T10:00:00Z")[game_id].clone()
    }

    /// The hour marks of `marks`, each with its session and day.
    fn hours(marks: &GameMilestones) -> Vec<(u32, Option<&str>, Option<&str>)> {
        marks
            .reached
            .iter()
            .filter_map(|mark| match mark.what {
                MilestoneWhat::Hours { hours } => {
                    Some((hours, mark.session_id.as_deref(), mark.day.as_deref()))
                }
                _ => None,
            })
            .collect()
    }

    /// The records of `marks`, each with its session.
    fn records(marks: &GameMilestones) -> Vec<(MilestoneWhat, &str)> {
        marks
            .reached
            .iter()
            .filter(|mark| !matches!(mark.what, MilestoneWhat::Hours { .. }))
            .map(|mark| {
                (
                    mark.what.clone(),
                    mark.session_id.as_deref().unwrap_or_default(),
                )
            })
            .collect()
    }

    fn next(hours: u32, from_hours: u32, left_ms: i64) -> NextHourMark {
        NextHourMark {
            hours,
            from_hours,
            left_ms,
        }
    }

    #[test]
    fn hours_cross_in_order() {
        let db = database();
        let one = game(&db, "One");
        played(&db, &one, "2026-10-05T16:00:00Z", 360);
        let second = played(&db, &one, "2026-10-06T16:00:00Z", 360);
        let marks = marks_of(&db, &one);
        assert_eq!(
            hours(&marks),
            [(10, Some(second.as_str()), Some("2026-10-06"))]
        );
        assert_eq!(marks.next, next(25, 10, 13 * HOUR));
        // Fifteen hours from 08:00 pass twenty-five at 21:00 in Berlin.
        let long = played(&db, &one, "2026-10-07T06:00:00Z", 900);
        let marks = marks_of(&db, &one);
        assert_eq!(
            hours(&marks)[1..],
            [(25, Some(long.as_str()), Some("2026-10-07"))]
        );
        assert_eq!(marks.next, next(50, 25, 23 * HOUR));
    }

    #[test]
    fn marks_step_by_thousands() {
        assert_eq!(marks_between(9 * HOUR, 26 * HOUR), [10, 25]);
        assert_eq!(marks_between(10 * HOUR, 11 * HOUR), Vec::<u32>::new());
        assert_eq!(mark_after(999 * HOUR), 1000);
        assert_eq!(mark_after(1000 * HOUR), 2000);
        assert_eq!(mark_after(2500 * HOUR), 3000);
        assert_eq!((mark_before(10), mark_before(100)), (0, 50));
        assert_eq!((mark_before(2000), mark_before(3000)), (1000, 2000));
    }

    #[test]
    fn earlier_hours_come_first() {
        let db = database();
        let one = game(&db, "One");
        earlier_playtime::replace_earlier_playtime(
            &db,
            &[EarlierPlaytime {
                game_id: one.clone(),
                source: "steam".into(),
                launcher_minutes: 12 * 60,
                tracked_before_ms: 0,
                earlier_ms: 0,
                last_played_at: None,
                imported_at: "2026-01-01T00:00:00Z".into(),
            }],
        )
        .unwrap();
        let later = played(&db, &one, "2026-10-05T06:00:00Z", 14 * 60);
        let marks = marks_of(&db, &one);
        assert_eq!(
            hours(&marks),
            [
                (10, None, None),
                (25, Some(later.as_str()), Some("2026-10-05"))
            ]
        );
        assert_eq!(marks.next, next(50, 25, 24 * HOUR));
    }

    #[test]
    fn mark_falls_after_midnight() {
        let db = database();
        let one = game(&db, "One");
        played(&db, &one, "2026-10-04T08:00:00Z", 450);
        // Monday 22:00 in Berlin to Tuesday 01:00, ten hours at 00:30.
        let late = played(&db, &one, "2026-10-05T20:00:00Z", 180);
        let marks = marks_of(&db, &one);
        assert_eq!(
            hours(&marks),
            [(10, Some(late.as_str()), Some("2026-10-06"))]
        );
    }

    #[test]
    fn mark_day_follows_set_back() {
        use Mark::{Check, Step};
        let db = database();
        let one = game(&db, "One");
        played(&db, &one, "2026-10-01T08:00:00Z", 600 - 45);
        // Monday the 12th at 10:00 in Berlin, set back five days at 10:30,
        // ended Wednesday the 7th at 11:00. Ten hours came 45 minutes in,
        // after the step, so they fall on the 7th, before its start.
        let back = recorded(
            &db,
            &one,
            "device",
            "2026-10-12T08:00:00Z",
            &[Check(30, 30, 30), Step(30, -5 * 24 * 60), Check(60, 60, 60)],
        );
        let marks = marks_of(&db, &one);
        assert_eq!(
            hours(&marks),
            [(10, Some(back.as_str()), Some("2026-10-07"))]
        );
        // Fifteen minutes in, before the step, they fall on the 12th.
        let one = game(&db, "Two");
        played(&db, &one, "2026-10-01T08:00:00Z", 600 - 15);
        let back = recorded(
            &db,
            &one,
            "device",
            "2026-10-12T08:00:00Z",
            &[Check(30, 30, 30), Step(30, -5 * 24 * 60), Check(60, 60, 60)],
        );
        let marks = marks_of(&db, &one);
        assert_eq!(
            hours(&marks),
            [(10, Some(back.as_str()), Some("2026-10-12"))]
        );
    }

    #[test]
    fn shared_quarter_moves_mark() {
        let db = database();
        let (steam, gog) = (game(&db, "Steam"), game(&db, "GOG"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        played(&db, &steam, "2026-11-01T08:00:00Z", 490);
        // In Berlin from 22:00, beside the other install from 23:30 to 00:30,
        // whose share of that hour takes ten hours past midnight.
        let late = played(&db, &steam, "2026-11-10T21:00:00Z", 150);
        played(&db, &gog, "2026-11-10T22:30:00Z", 120);
        let marks = marks_of(&db, &steam);
        assert_eq!(
            hours(&marks),
            [(10, Some(late.as_str()), Some("2026-11-11"))]
        );
    }

    #[test]
    fn linked_copies_count_once() {
        let db = database();
        let (steam, gog) = (game(&db, "Steam"), game(&db, "GOG"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        played(&db, &steam, "2026-10-01T16:00:00Z", 360);
        // Both installs at once count three hours once.
        played(&db, &steam, "2026-10-02T16:00:00Z", 180);
        played(&db, &gog, "2026-10-02T16:00:00Z", 180);
        let third = played(&db, &gog, "2026-10-03T16:00:00Z", 120);
        let all = marks_at(&db, &LiveSessions::default(), "2026-12-01T10:00:00Z");
        assert!(!all.contains_key(&gog));
        let marks = &all[&steam];
        assert_eq!(
            hours(marks),
            [(10, Some(third.as_str()), Some("2026-10-03"))]
        );
        assert!(marks.reached.iter().all(|mark| mark.game_id == steam));
        assert_eq!(marks.next, next(25, 10, 14 * HOUR));
    }

    #[test]
    fn trim_moves_mark() {
        let db = database();
        let one = game(&db, "One");
        played(&db, &one, "2026-10-05T16:00:00Z", 360);
        let second = played(&db, &one, "2026-10-06T16:00:00Z", 360);
        assert_eq!(hours(&marks_of(&db, &one)).len(), 1);
        // Three of its six hours were left running.
        corrections::trim_session_at(&db, &second, "2026-10-06T19:00:00.000Z", None, "Left on")
            .unwrap();
        let marks = marks_of(&db, &one);
        assert!(hours(&marks).is_empty());
        assert_eq!(marks.next, next(10, 0, HOUR));
        let third = played(&db, &one, "2026-10-07T16:00:00Z", 120);
        assert_eq!(
            hours(&marks_of(&db, &one)),
            [(10, Some(third.as_str()), Some("2026-10-07"))]
        );
    }

    #[test]
    fn running_session_passes_mark() {
        let db = database();
        let one = game(&db, "One");
        played(&db, &one, "2026-10-16T08:00:00Z", 570);
        // Saturday 22:00 in Berlin, ninety minutes at the latest tick, the
        // tracker here runs it.
        let start = utc("2026-10-17T20:00:00Z");
        let here = crate::integrity::ledger::this_device().unwrap();
        crate::db::repo::devices::ensure_device(&db, &here, "test", "0.1.0").unwrap();
        let running =
            crate::db::repo::sessions::create_session_at(&db, &one, &here, start).unwrap();
        let live = LiveSessions::default();
        let tick = start + TimeDelta::minutes(90);
        live.update(
            &running.id,
            LiveCounters {
                runtime_ms: 90 * MINUTE,
                active_ms: 90 * MINUTE,
                idle_ms: 0,
            },
            tick,
        );
        let marks = &marks_at(&db, &live, "2026-10-17T21:30:00Z")[&one];
        assert_eq!(
            hours(marks),
            [(10, Some(running.id.as_str()), Some("2026-10-17"))]
        );
        assert_eq!(marks.next, next(25, 10, 25 * HOUR - 660 * MINUTE));
    }

    /// Sessions of `game_id` of an hour, one a day from `first`, "2026-01-05".
    fn hours_daily(db: &Database, game_id: &str, first: &str, count: i64) -> Vec<String> {
        let start = utc(&format!("{first}T18:00:00Z"));
        (0..count)
            .map(|day| {
                let at = start + TimeDelta::days(day);
                played(db, game_id, &at.to_rfc3339(), 60)
            })
            .collect()
    }

    fn longest_game(runtime_minutes: i64, beaten_minutes: i64) -> MilestoneWhat {
        MilestoneWhat::LongestGame {
            runtime_ms: runtime_minutes * MINUTE,
            beaten_ms: beaten_minutes * MINUTE,
        }
    }

    #[test]
    fn record_needs_five_before() {
        let db = database();
        let (one, two) = (game(&db, "One"), game(&db, "Two"));
        hours_daily(&db, &one, "2026-03-02", 5);
        let long = played(&db, &one, "2026-03-10T18:00:00Z", 180);
        hours_daily(&db, &two, "2026-03-02", 4);
        played(&db, &two, "2026-03-10T18:00:00Z", 180);
        let all = marks_at(&db, &LiveSessions::default(), "2026-12-01T10:00:00Z");
        assert_eq!(
            records(&all[&one]),
            [(longest_game(180, 60), long.as_str())]
        );
        let day = all[&one]
            .reached
            .iter()
            .find(|mark| mark.session_id.as_ref() == Some(&long));
        assert_eq!(day.and_then(|mark| mark.day.as_deref()), Some("2026-03-10"));
        assert!(records(&all[&two]).is_empty());
        // Under two hours sets none, nor does one no longer than the last.
        let three = game(&db, "Three");
        hours_daily(&db, &three, "2026-03-02", 5);
        played(&db, &three, "2026-03-10T18:00:00Z", 110);
        let record = played(&db, &three, "2026-03-11T18:00:00Z", 150);
        played(&db, &three, "2026-03-12T18:00:00Z", 150);
        let all = marks_at(&db, &LiveSessions::default(), "2026-12-01T10:00:00Z");
        assert_eq!(
            records(&all[&three]),
            [(longest_game(150, 110), record.as_str())]
        );
    }

    #[test]
    fn record_waits_for_end() {
        let db = database();
        let one = game(&db, "One");
        hours_daily(&db, &one, "2026-03-02", 5);
        let start = utc("2026-03-10T18:00:00Z");
        let here = crate::integrity::ledger::this_device().unwrap();
        crate::db::repo::devices::ensure_device(&db, &here, "test", "0.1.0").unwrap();
        let running =
            crate::db::repo::sessions::create_session_at(&db, &one, &here, start).unwrap();
        let live = LiveSessions::default();
        let tick = start + TimeDelta::minutes(180);
        let counters = LiveCounters {
            runtime_ms: 180 * MINUTE,
            active_ms: 180 * MINUTE,
            idle_ms: 0,
        };
        live.update(&running.id, counters, tick);
        let marks = &marks_at(&db, &live, "2026-03-10T21:00:00Z")[&one];
        assert!(records(marks).is_empty());
        crate::db::repo::sessions::end_session_at(
            &db,
            &running.id,
            (180 * MINUTE, 180 * MINUTE, 0),
            crate::integrity::STATUS_LOCAL,
            &crate::integrity::format_timestamp(tick),
        )
        .unwrap();
        let marks = &marks_at(&db, &LiveSessions::default(), "2026-03-10T21:00:00Z")[&one];
        assert_eq!(
            records(marks),
            [(longest_game(180, 60), running.id.as_str())]
        );
    }

    #[test]
    fn suspicious_sets_no_record() {
        let db = database();
        let one = game(&db, "One");
        hours_daily(&db, &one, "2026-03-02", 5);
        let doubtful = played(&db, &one, "2026-03-10T18:00:00Z", 300);
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET integrity_status = 'suspicious' WHERE id = ?1",
                [&doubtful],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
        // Weighed against the hours before the doubtful one, not against it.
        let later = played(&db, &one, "2026-03-11T18:00:00Z", 180);
        let marks = marks_of(&db, &one);
        assert_eq!(records(&marks), [(longest_game(180, 60), later.as_str())]);
        // It still counts toward hours: 5 + 5 + 3 passes ten.
        assert_eq!(hours(&marks).len(), 1);
    }

    #[test]
    fn suspicious_misses_record_minimum() {
        let db = database();
        let one = game(&db, "One");
        let first = hours_daily(&db, &one, "2026-03-02", 5);
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET integrity_status = 'suspicious' WHERE id = ?1",
                [&first[0]],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
        // Four earlier sessions whose length is not in doubt are too few.
        played(&db, &one, "2026-03-10T18:00:00Z", 180);
        assert!(records(&marks_of(&db, &one)).is_empty());
    }

    #[test]
    fn hours_happen_where_passed() {
        let db = database();
        let one = game(&db, "One");
        played(&db, &one, "2026-03-01T08:00:00Z", 530);
        // Ten hours seventy minutes in, ten minutes into a quarter hour.
        let later = played(&db, &one, "2026-03-02T18:00:00Z", 120);
        let marks = marks_of(&db, &one);
        let ten = marks
            .reached
            .iter()
            .find(|mark| mark.what == MilestoneWhat::Hours { hours: 10 })
            .unwrap();
        assert_eq!(ten.session_id.as_deref(), Some(later.as_str()));
        assert_eq!(ten.at_ms, utc("2026-03-02T19:10:00Z").timestamp_millis());
    }

    #[test]
    fn day_marks_follow_the_clock() {
        let db = database();
        let one = game(&db, "One");
        hours_daily(&db, &one, "2026-03-02", 5);
        // In Berlin a record from 11:00, then ten hours passed at 23:00.
        let record = played(&db, &one, "2026-03-10T10:00:00Z", 180);
        let late = played(&db, &one, "2026-03-10T20:00:00Z", 150);
        let marks = marks_of(&db, &one);
        let day: Vec<(&MilestoneWhat, Option<&str>)> = marks
            .reached
            .iter()
            .filter(|mark| mark.day.as_deref() == Some("2026-03-10"))
            .map(|mark| (&mark.what, mark.session_id.as_deref()))
            .collect();
        let ten = MilestoneWhat::Hours { hours: 10 };
        assert_eq!(
            day,
            [
                (&longest_game(180, 60), Some(record.as_str())),
                (&ten, Some(late.as_str()))
            ]
        );
    }

    #[test]
    fn unreadable_start_is_skipped() {
        let db = database();
        let one = game(&db, "One");
        played(&db, &one, "2026-03-02T18:00:00Z", 60);
        let odd = played(&db, &one, "2026-03-03T18:00:00Z", 60);
        let first = db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE sessions SET started_at_wall = '0-unreadable' WHERE id = ?1",
                    [&odd],
                )
                .map_err(crate::db::repo::map_db)?;
                first_tracked_ms(conn)
            })
            .unwrap();
        assert_eq!(first, Some(utc("2026-03-02T18:00:00Z").timestamp_millis()));
    }

    #[test]
    fn steam_day_ends_at_tracking() {
        let db = database();
        // Tracked from March 2026, while Steam last saw the first game in June 2027.
        let games: Vec<String> = (0..7).map(|at| game(&db, &format!("Game {at}"))).collect();
        for (at, each) in games.iter().take(6).enumerate() {
            hours_daily(&db, each, &format!("2026-03-{:02}", 2 + at), 4);
            hours_daily(&db, each, &format!("2027-01-{:02}", 4 + at), 4);
        }
        earlier_playtime::replace_earlier_playtime(
            &db,
            &[EarlierPlaytime {
                game_id: games[0].clone(),
                source: "steam".into(),
                launcher_minutes: 120,
                tracked_before_ms: 0,
                earlier_ms: 0,
                last_played_at: Some("2027-06-01T20:00:00Z".into()),
                imported_at: "2027-07-01T00:00:00Z".into(),
            }],
        )
        .unwrap();
        // Steam's day holds the play tracked since March 2026, so 2027 is seen whole.
        let later = played(&db, &games[6], "2027-05-03T18:00:00Z", 180);
        let all = marks_at(&db, &LiveSessions::default(), "2027-12-01T10:00:00Z");
        let year = MilestoneWhat::LongestYear {
            runtime_ms: 180 * MINUTE,
            year: 2027,
        };
        assert_eq!(records(&all[&games[6]]), [(year, later.as_str())]);
    }

    #[test]
    fn year_record_needs_whole_year() {
        let db = database();
        // First play in March 2026, so only 2027 is seen whole.
        let games: Vec<String> = (0..7).map(|at| game(&db, &format!("Game {at}"))).collect();
        for (at, each) in games.iter().take(6).enumerate() {
            hours_daily(&db, each, &format!("2026-03-{:02}", 2 + at), 4);
            hours_daily(&db, each, &format!("2027-01-{:02}", 4 + at), 4);
        }
        let last = &games[6];
        let early = played(&db, last, "2026-05-04T18:00:00Z", 180);
        let later = played(&db, last, "2027-05-03T18:00:00Z", 180);
        let all = marks_at(&db, &LiveSessions::default(), "2027-12-01T10:00:00Z");
        let year = MilestoneWhat::LongestYear {
            runtime_ms: 180 * MINUTE,
            year: 2027,
        };
        assert_eq!(records(&all[last]), [(year, later.as_str())]);
        assert!(!records(&all[last]).iter().any(|(_, id)| *id == early));
    }

    #[test]
    fn manual_play_opens_no_year() {
        let db = database();
        // Play added by hand in 2025, tracked play from March 2026 on.
        let games: Vec<String> = (0..7).map(|at| game(&db, &format!("Game {at}"))).collect();
        corrections::add_manual_session(
            &db,
            &games[0],
            "device",
            "2025-06-01T18:00:00Z",
            60 * MINUTE,
            "laptop",
            None,
        )
        .unwrap();
        for (at, each) in games.iter().take(6).enumerate() {
            hours_daily(&db, each, &format!("2026-03-{:02}", 2 + at), 4);
        }
        played(&db, &games[6], "2026-05-04T18:00:00Z", 180);
        let all = marks_at(&db, &LiveSessions::default(), "2026-12-01T10:00:00Z");
        assert!(records(&all[&games[6]]).is_empty());
    }

    #[test]
    fn year_record_skips_untracked_play() {
        let db = database();
        let games: Vec<String> = (0..7).map(|at| game(&db, &format!("Game {at}"))).collect();
        played(&db, &games[0], "2026-03-02T18:00:00Z", 60);
        for (at, each) in games.iter().take(6).enumerate() {
            hours_daily(&db, each, &format!("2027-01-{:02}", 4 + at), 4);
        }
        // Steam saw play of another game in February 2027 that Vaultime did not.
        let steam = game(&db, "Steam");
        earlier_playtime::replace_earlier_playtime(
            &db,
            &[EarlierPlaytime {
                game_id: steam,
                source: "steam".into(),
                launcher_minutes: 120,
                tracked_before_ms: 0,
                earlier_ms: 0,
                last_played_at: Some("2027-02-01T20:00:00Z".into()),
                imported_at: "2027-03-01T00:00:00Z".into(),
            }],
        )
        .unwrap();
        played(&db, &games[6], "2027-05-03T18:00:00Z", 180);
        let all = marks_at(&db, &LiveSessions::default(), "2027-12-01T10:00:00Z");
        assert!(records(&all[&games[6]]).is_empty());
    }

    #[test]
    fn merge_moves_record() {
        use crate::backup::testing::Pc;
        let desktop = Pc::new("desktop");
        let hades = desktop.game("Hades", Some("1145360"));
        for day in 2..7 {
            desktop.play_at(&hades, &format!("2026-03-{day:02}T18:00:00Z"), 60);
        }
        let long = desktop.play_at(&hades, "2026-03-10T18:00:00Z", 180);
        let found = |pc: &Pc| {
            let all = marks_at(&pc.db, &LiveSessions::default(), "2026-12-01T10:00:00Z");
            all.values()
                .flat_map(|marks| {
                    records(marks)
                        .into_iter()
                        .map(|(what, id)| (what, id.to_owned()))
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(found(&desktop), [(longest_game(180, 60), long.clone())]);
        // The laptop played it longer on the first evening.
        let laptop = Pc::new("laptop");
        let there = laptop.game("Hades", Some("1145360"));
        laptop.play_at(&there, "2026-03-01T18:00:00Z", 240);
        let choice = crate::backup::merge::GameChoice {
            game_id: there,
            linked_game_id: Some(hades.clone()),
        };
        desktop.merge(&laptop.back_up(), &[choice]);
        desktop.act();
        assert!(found(&desktop).is_empty());
        let longer = desktop.play_at(&hades, "2026-03-12T18:00:00Z", 300);
        assert_eq!(found(&desktop), [(longest_game(300, 240), longer)]);
    }

    #[test]
    fn same_start_orders_by_id() {
        let session = |id: &str| Session {
            id: id.into(),
            game_id: "game".into(),
            started_at_wall: "2026-10-05T18:00:00.000Z".into(),
            counted_runtime_ms: 6 * HOUR,
            counts_as_play: true,
            ..Session::default()
        };
        // Listed the other way round, the smaller id still plays first.
        let both = [session("b"), session("a")];
        let order = play_order(&both, &HashMap::new());
        let (_, crossings, played) = hours_of(&order["game"], 0);
        let passed: Vec<(&str, u32)> = crossings
            .iter()
            .map(|each| (each.session.id.as_str(), each.hours))
            .collect();
        assert_eq!(passed, [("b", 10)]);
        assert_eq!(played, 12 * HOUR);
    }

    #[test]
    fn phone_copies_pass_mark_once() {
        use crate::backup::testing::Pc;
        use crate::tracking::usage::testing::{paused, resumed};
        const DRIFT: &str = "com.example.drift";
        const PIXEL: &str = "0123456789abcdef0123456789abcdef";
        /// 2026-11-02 18:00 UTC.
        const EVENING: i64 = 1_793_642_400_000;
        let old = Pc::phone("pixel-old");
        let new = Pc::phone("pixel-new");
        for phone in [&old, &new] {
            crate::db::repo::devices::note_phone_id(&phone.db, &phone.context.device_id, PIXEL)
                .unwrap();
            phone.pick(DRIFT);
        }
        // Ten hours from 19:00 in Berlin, read by two installs of Vaultime
        // on one phone, the later one with half an hour after them.
        let night = [resumed(EVENING, DRIFT), paused(EVENING + 10 * HOUR, DRIFT)];
        old.read_usage(&night, EVENING + 11 * HOUR);
        let mut history = night.to_vec();
        history.extend([
            resumed(EVENING + 11 * HOUR, DRIFT),
            paused(EVENING + 11 * HOUR + 30 * MINUTE, DRIFT),
        ]);
        new.read_usage(&history, EVENING + 12 * HOUR);
        let desktop = Pc::new("desktop");
        desktop.merge(&old.back_up(), &[]);
        desktop.merge(&new.back_up(), &[]);
        desktop.act();
        let all = marks_at(
            &desktop.db,
            &LiveSessions::default(),
            "2026-11-04T10:00:00Z",
        );
        assert_eq!(all.len(), 1);
        let marks = all.values().next().unwrap();
        let found = hours(marks);
        // The night counts once, so ten hours fall at its end, at 05:00.
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].0, found[0].2), (10, Some("2026-11-03")));
        let counting: Vec<String> = crate::db::repo::sessions::list_all_sessions(&desktop.db)
            .unwrap()
            .into_iter()
            .map(|session| session.id)
            .collect();
        assert!(counting.iter().any(|id| Some(id.as_str()) == found[0].1));
        assert_eq!(marks.next, next(25, 10, 25 * HOUR - 630 * MINUTE));
    }
}
