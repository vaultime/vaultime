// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A game's marks: the hour marks its counted time passed, each with the
//! session that passed it and the local day it did, and its next hour mark.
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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{NaiveDate, TimeDelta, TimeZone};
use rusqlite::Connection;
use serde::Serialize;

use crate::constants::{MILESTONE_HOURS, MILESTONE_STEP_HOURS, PLAY_SLICE_MS};
use crate::db::models::Session;
use crate::error::Result;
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
    /// session's counted time passed it, none for play before Vaultime.
    pub day: Option<String>,
    pub what: MilestoneWhat,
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
    /// Oldest first, those of the playtime from before Vaultime first of all.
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
    /// The sessions whose hour marks are asked for, every one where none,
    /// as finding the day of a mark reads the play of its session.
    pub(crate) marked: Option<&'a HashSet<&'a str>>,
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
    for &(_, session) in play {
        let counted = session.counted_runtime_ms.max(0);
        for hours in marks_between(played, played + counted) {
            crossings.push(Crossing {
                session,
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

/// The local day of the part of `parts`, see `counted_parts`, at which
/// their running sum reaches `into_ms`, of the last that counts where
/// rounding leaves the sum short.
fn day_reaching<Tz: TimeZone>(tz: &Tz, parts: &[(i64, i64)], into_ms: i64) -> Option<NaiveDate> {
    let mut sum = 0;
    let mut last = None;
    for &(start, runtime) in parts.iter().filter(|(_, runtime)| *runtime > 0) {
        sum += runtime;
        last = Some(start);
        if sum >= into_ms {
            break;
        }
    }
    last.and_then(|start| local_day(tz, start))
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
    let mut games: BTreeSet<&str> = order.keys().map(String::as_str).collect();
    games.extend(
        read.earlier_ms
            .iter()
            .filter(|(_, ms)| **ms > 0)
            .map(|(game, _)| game.as_str()),
    );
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
            })
            .collect();
        for Crossing {
            session,
            hours,
            into_ms,
        } in crossings
        {
            // A session without stretches to spread falls on its start.
            let day = parts
                .get(&session.id)
                .and_then(|parts| day_reaching(tz, parts, into_ms))
                .or_else(|| {
                    wall_ms(&session.started_at_wall).and_then(|start| local_day(tz, start))
                });
            reached.push(Milestone {
                game_id: game.to_owned(),
                session_id: Some(session.id.clone()),
                day: day.map(format),
                what: MilestoneWhat::Hours { hours },
            });
        }
        // Stable, so marks of one day keep the order of play.
        reached.sort_by(|a, b| a.day.cmp(&b.day));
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

#[cfg(test)]
mod tests {
    use chrono_tz::Europe::Berlin;

    use super::*;
    use crate::db::connection::Database;
    use crate::db::models::EarlierPlaytime;
    use crate::db::repo::{corrections, earlier_playtime, games};
    use crate::playtime::journal::earlier_by_game;
    use crate::playtime::testing::{MINUTE, Mark, database, game, played, recorded, utc};
    use crate::playtime::totals::as_shown_in;
    use crate::tracking::live::LiveCounters;

    const HOUR: i64 = 60 * MINUTE;

    /// Each game's marks as the list of every session reads them, at
    /// `now`, by the days of Berlin.
    fn marks_at(db: &Database, live: &LiveSessions, now: &str) -> BTreeMap<String, GameMilestones> {
        let now_ms = utc(now).timestamp_millis();
        db.with_transaction(|conn| {
            let mut sessions = crate::db::repo::sessions::listed_in(conn)?.sessions;
            let sharing = as_shown_in(conn, live, &mut sessions, now_ms)?;
            let links = games::links_in(conn)?;
            let earlier = earlier_by_game(conn)?;
            let read = PlayRead {
                sessions: &sessions,
                shown_as: &links,
                earlier_ms: &earlier,
                shared_at: &sharing.shared_at,
                marked: None,
            };
            milestones_in(conn, live, &Berlin, &read, now_ms)
        })
        .unwrap()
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
            .map(|mark| {
                let MilestoneWhat::Hours { hours } = mark.what;
                (hours, mark.session_id.as_deref(), mark.day.as_deref())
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
