// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Play summed up for the pages: a year or a month for the stats, the last
//! days for the library and today for the live bar and the tray. Time
//! counts on the day it happened.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Months, NaiveDate, TimeDelta, TimeZone};
use rusqlite::params;
use serde::Serialize;

use crate::constants::{
    EARLIER_PLAYTIME_MIN_MS, SESSION_LONG_MAX_MS, SESSION_PLAIN_MAX_MS, SESSION_QUICK_MAX_MS,
    SESSION_SHORT_MAX_MS, STREAK_FIRST_LOOK_DAYS,
};
use crate::db::connection::Database;
use crate::db::models::Session;
use crate::db::repo::games;
use crate::db::repo::map_db;
use crate::db::repo::sessions::row_to_session;
use crate::error::{Result, VaultimeError};
use crate::integrity;
use crate::playtime::games::may_be_longest;
use crate::playtime::journal::{
    GameTime, TopGame, earlier_by_game, game_times, local_day, split_times, top_game,
};
use crate::playtime::slices::{slices_from, wall_ms};
use crate::playtime::totals::{
    Bucket, LauncherPlay, PeriodPlay, PlayTotal, StatsTotals, day_start_ms, day_totals_in,
    first_play_ms, launcher_play, placed_until, play_totals_in, running_sessions, running_spans,
    show_counted_in, stats_totals, stored_play_before,
};
use crate::tracking::live::LiveSessions;

/// Days in a row with play.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Streak {
    pub days: i64,
    /// "2026-03-01".
    pub start: String,
    pub end: String,
}

/// A year of play for the stats page, or all of it. "The year" below means
/// whichever the page asked for.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct YearPlay {
    /// Each game's time per day.
    pub days: Vec<PlayTotal>,
    /// Clock time with a game running, games side by side counted once.
    pub played_ms: i64,
    /// Of that, the time some game was played actively.
    pub active_ms: i64,
    /// And the time the games only ran idle.
    pub idle_ms: i64,
    /// The time played on each local day with play, "2026-10-05", as the
    /// journal's days count it, with its active and idle time.
    pub played_days: Vec<PeriodPlay>,
    /// The time played in each month of a year, or in each year of all
    /// time, those without play left out.
    pub periods: Vec<PeriodPlay>,
    /// Each game's time in each of those months or years.
    pub period_games: Vec<PlayTotal>,
    /// The time played in each hour of the week, the same hour of every week
    /// added up, as `PlayTotal::bucket` names it.
    pub week: Vec<PeriodPlay>,
    /// Each game's time, the most first.
    pub games: Vec<GameTime>,
    /// Each game's part of the time played, which adds up to it, the game
    /// played most first.
    pub split: Vec<GameTime>,
    /// The game played most in the year.
    pub top_game: Option<TopGame>,
    pub days_played: usize,
    /// The longest run of days with play in the year, the earliest on a tie.
    pub longest_streak: Option<Streak>,
    /// Days in a row with play up to today, or up to yesterday while today
    /// has none yet, however far back they go.
    pub current_streak: i64,
    /// Sessions with play that started in the year.
    pub sessions_count: usize,
    /// The same by the game each counts as.
    pub sessions_by_game: BTreeMap<String, usize>,
    /// The most one of them whose length is settled counts, by the game it
    /// counts as, as a game's page has it, see `LongestRead`.
    pub longest_by_game: BTreeMap<String, i64>,
    /// The same by length: quick looks, short, plain, long and marathons.
    pub session_lengths: [usize; 5],
    /// The longest session whose length is settled that started in the
    /// year, the earliest on a tie, then the smaller id, as the list of every
    /// session shows it, read with the rest, so its time is the one it was
    /// picked by.
    pub longest_session: Option<Session>,
    /// Each launcher's time in the year, by the copy that recorded it, the
    /// most first.
    pub launchers: Vec<LauncherPlay>,
}

/// A month of play for the stats page and the recap of the journal.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct MonthPlay {
    /// The month counted as a year is, its one period the month.
    pub play: YearPlay,
    /// Games whose first play of all lies in the month, by the game each
    /// counts as, the earliest first. None with playtime from before
    /// Vaultime that counts as some, see `EARLIER_PLAYTIME_MIN_MS`, and none
    /// in the month the history begins in, which has nothing before it to
    /// be new against.
    pub new_games: Vec<FirstPlay>,
    /// The runtime of the game played most in the month by hour of the day,
    /// midnight first, as a game's page counts its hours, empty without one.
    pub top_game_hours: Vec<i64>,
    /// The local day the first play of all lies on, "2026-11-19", of any
    /// device, when it lies in the month, so the history begins in it. Null
    /// for every other month.
    pub began_on: Option<String>,
}

/// A game's first play of all, by the game it counts as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct FirstPlay {
    /// The game shown, which installs linked to it count as.
    pub game_id: String,
    /// Where its first play lies, see `totals::first_play_ms`, as the clock
    /// showed it.
    pub at: String,
}

/// The last few days of play, for the library.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct RecentPlay {
    /// Clock time with a game running, games side by side counted once.
    pub played_ms: i64,
    /// Of that, the time some game was played actively, the active parts
    /// of each game's part of it, see `totals::split_by_game`.
    pub active_ms: i64,
    /// Sessions that started in those days.
    pub sessions_count: usize,
    /// Days with play.
    pub days_count: usize,
    /// Each game's time, the most first.
    pub games: Vec<GameTime>,
    /// The longest session whose length is settled that started in those
    /// days, the earliest on a tie, then the smaller id, as the list of every
    /// session shows it, read with the rest.
    pub longest_session: Option<Session>,
}

fn date_of(key: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(key, "%Y-%m-%d").ok()
}

/// The longest run of days in a row among `days`, the earliest on a tie.
fn longest_run(days: &BTreeSet<NaiveDate>) -> Option<Streak> {
    let mut best: Option<(NaiveDate, NaiveDate, i64)> = None;
    let mut current: Option<(NaiveDate, NaiveDate, i64)> = None;
    for &day in days {
        current = match current {
            Some((start, end, count)) if end + TimeDelta::days(1) == day => {
                Some((start, day, count + 1))
            }
            _ => Some((day, day, 1)),
        };
        if current.map(|(_, _, count)| count) > best.map(|(_, _, count)| count) {
            best = current;
        }
    }
    best.map(|(start, end, days)| Streak {
        days,
        start: start.format("%Y-%m-%d").to_string(),
        end: end.format("%Y-%m-%d").to_string(),
    })
}

/// Days with play of `running`, the sessions the tracker here runs, from
/// the local day `from` up to but not including `to`, which keep no slices.
/// A day has play when a quarter hour of it does, also where copies of a
/// game share one.
fn open_days_with_play<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    (live, running): (&LiveSessions, &[Session]),
    tz: &Tz,
    from: NaiveDate,
    to: NaiveDate,
    now_ms: i64,
) -> Result<BTreeSet<NaiveDate>> {
    let (from_ms, to_ms) = (day_start_ms(tz, from), day_start_ms(tz, to));
    let mut days = BTreeSet::new();
    for session in running {
        if placed_until(conn, live, session)?.is_none_or(|until| until < from_ms) {
            continue;
        }
        let spans = running_spans(conn, live, session, now_ms)?;
        days.extend(
            slices_from(&spans)
                .into_iter()
                .filter(|slice| {
                    slice.start_ms >= from_ms && slice.start_ms < to_ms && slice.runtime_ms > 0
                })
                .filter_map(|slice| local_day(tz, slice.start_ms)),
        );
    }
    Ok(days)
}

/// Local days with play in the stored slices from `from_ms` on, but those
/// of `running`, the sessions the tracker here runs, which count as placed
/// now, never by a stored row. Quicker than totals, as only the days count.
fn stored_days_with_play<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    tz: &Tz,
    running: &[Session],
    from_ms: i64,
) -> Result<BTreeSet<NaiveDate>> {
    let ids: Vec<&str> = running.iter().map(|session| session.id.as_str()).collect();
    let running = serde_json::to_string(&ids).unwrap_or_default();
    let mut stmt = conn.prepare_cached(
        "SELECT DISTINCT slice_start FROM play_slices
             WHERE slice_start >= ?1 AND runtime_ms > 0
               AND session_id NOT IN (SELECT value FROM json_each(?2))",
    )?;
    let rows = stmt.query_map(params![from_ms, running], |row| row.get::<_, i64>(0))?;
    let mut days = BTreeSet::new();
    for row in rows {
        days.extend(local_day(tz, row?));
    }
    Ok(days)
}

/// Days in a row with play up to `today`, or up to the day before while
/// `today` has none yet, looked for in `first_look` days first and in the
/// whole history when it goes back further.
fn current_streak<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    tz: &Tz,
    (today, now_ms): (NaiveDate, i64),
    first_look: i64,
) -> Result<i64> {
    let Some(first_day) = first_play_day(conn, live, tz, now_ms)? else {
        return Ok(0);
    };
    // Read once, as the only sessions without stored slices.
    let running = running_sessions(conn, None)?;
    let yesterday = today - TimeDelta::days(1);
    let open_from = running
        .iter()
        .filter_map(|session| wall_ms(&session.started_at_wall))
        .min()
        .and_then(|ms| local_day(tz, ms))
        .map_or(yesterday, |day| day.min(yesterday));
    let mut look = first_look;
    loop {
        let from = today - TimeDelta::days(look);
        let mut days = stored_days_with_play(conn, tz, &running, day_start_ms(tz, from))?;
        // Days before `from` never decide the streak.
        days.extend(open_days_with_play(
            conn,
            (live, &running),
            tz,
            open_from.max(from),
            today + TimeDelta::days(1),
            now_ms,
        )?);
        let mut day = if days.contains(&today) {
            today
        } else {
            yesterday
        };
        let mut streak = 0;
        while days.contains(&day) {
            streak += 1;
            day -= TimeDelta::days(1);
        }
        // The streak may go on before what was read, unless the history does not.
        if day >= from || from <= first_day {
            return Ok(streak);
        }
        look = (today - first_day).num_days() + 1;
    }
}

/// The year `year` for the stats page, with `today` and `now_ms` for the
/// running sessions and the current streak.
pub fn year_play<Tz: TimeZone>(
    db: &Database,
    live: &LiveSessions,
    tz: &Tz,
    year: i32,
    today: NaiveDate,
    now_ms: i64,
) -> Result<YearPlay> {
    // One copy of the counters, so a tick meanwhile moves no part of it.
    let live = &live.snapshot();
    let first = NaiveDate::from_ymd_opt(year, 1, 1).unwrap_or(today);
    let next = NaiveDate::from_ymd_opt(year + 1, 1, 1).unwrap_or(today);
    let (play, longest) = db.with_transaction(|conn| {
        play_between(conn, live, tz, (first, next), Bucket::Month, today, now_ms)
    })?;
    longest.pick_into(db, play)
}

/// Every day from the first play up to today, for the stats page's all
/// time view, counted as a year is.
pub fn all_time_play<Tz: TimeZone>(
    db: &Database,
    live: &LiveSessions,
    tz: &Tz,
    today: NaiveDate,
    now_ms: i64,
) -> Result<YearPlay> {
    // One copy of the counters, so a tick meanwhile moves no part of it.
    let live = &live.snapshot();
    let (play, longest) = db.with_transaction(|conn| {
        let first = first_play_day(conn, live, tz, now_ms)?.map_or(today, |day| day.min(today));
        play_between(
            conn,
            live,
            tz,
            (first, today + TimeDelta::days(1)),
            Bucket::Year,
            today,
            now_ms,
        )
    })?;
    longest.pick_into(db, play)
}

/// The month `month` of `year`, January as 1, for the stats page and the
/// recap of the journal, counted as a year is, with `today` and `now_ms`
/// for the running sessions and the current streak. Refused for a month
/// outside 1 to 12.
pub fn month_play<Tz: TimeZone>(
    db: &Database,
    live: &LiveSessions,
    tz: &Tz,
    (year, month): (i32, u32),
    today: NaiveDate,
    now_ms: i64,
) -> Result<MonthPlay> {
    let first = NaiveDate::from_ymd_opt(year, month, 1);
    let next = first.and_then(|first| first.checked_add_months(Months::new(1)));
    let (Some(first), Some(next)) = (first, next) else {
        return Err(VaultimeError::Invalid(format!(
            "not a month: {month} of {year}"
        )));
    };
    // One copy of the counters, so a tick meanwhile moves no part of it.
    let live = &live.snapshot();
    let (month, longest) = db.with_transaction(|conn| {
        let (play, longest) =
            play_between(conn, live, tz, (first, next), Bucket::Month, today, now_ms)?;
        let (from_ms, to_ms) = (day_start_ms(tz, first), day_start_ms(tz, next));
        // A stored quarter hour before the month shows at once that play lies
        // before it. Only without one is the first play of all weighed, which
        // reads the running sessions.
        let (played_before, began_ms) = if stored_play_before(conn, None, from_ms)? {
            (true, None)
        } else {
            let first_ms = first_play_ms(conn, live, None, now_ms)?;
            (
                first_ms.is_some_and(|ms| ms < from_ms),
                first_ms.filter(|ms| (from_ms..to_ms).contains(ms)),
            )
        };
        // None in the month the history begins in, or one before it.
        let new_games = if played_before {
            first_plays_in(conn, live, &play, (from_ms, to_ms), now_ms)?
        } else {
            Vec::new()
        };
        let top_game_hours = match play.split.first() {
            Some(top) => hours_of(conn, live, tz, (first, next), &top.game_id, now_ms)?,
            None => Vec::new(),
        };
        let month = MonthPlay {
            play,
            new_games,
            top_game_hours,
            began_on: began_ms
                .and_then(|ms| local_day(tz, ms))
                .map(|day| day.format("%Y-%m-%d").to_string()),
        };
        Ok((month, longest))
    })?;
    Ok(MonthPlay {
        play: longest.pick_into(db, month.play)?,
        ..month
    })
}

/// The games of `play` whose first play of all, see `first_play_ms`, lies
/// from `from_ms` up to `to_ms`, by the game each counts as, the earliest
/// first, then the smaller id, and none with play from before Vaultime that
/// counts as some, as the first mark has it. Every such first play is a
/// quarter hour with time or the start of a session that is play, so the
/// games with time in the stretch and those whose sessions with play
/// started in it hold them all.
fn first_plays_in(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    play: &YearPlay,
    (from_ms, to_ms): (i64, i64),
    now_ms: i64,
) -> Result<Vec<FirstPlay>> {
    let earlier = earlier_by_game(&crate::earlier::shown_earlier_playtime_in(conn)?);
    let candidates: BTreeSet<&str> = play
        .games
        .iter()
        .filter(|game| game.runtime_ms > 0)
        .map(|game| game.game_id.as_str())
        .chain(play.sessions_by_game.keys().map(String::as_str))
        .filter(|game_id| {
            earlier
                .get(*game_id)
                .is_none_or(|ms| *ms < EARLIER_PLAYTIME_MIN_MS)
        })
        .collect();
    let mut firsts = Vec::new();
    for game_id in candidates {
        // Most games show play before the month in a stored quarter hour.
        if stored_play_before(conn, Some(game_id), from_ms)? {
            continue;
        }
        let first = first_play_ms(conn, live, Some(game_id), now_ms)?;
        if let Some(at) = first.filter(|at| (from_ms..to_ms).contains(at)) {
            firsts.push((at, game_id));
        }
    }
    firsts.sort_unstable();
    Ok(firsts
        .into_iter()
        .filter_map(|(at, game_id)| {
            Some(FirstPlay {
                game_id: game_id.to_owned(),
                at: integrity::format_timestamp(DateTime::from_timestamp_millis(at)?),
            })
        })
        .collect())
}

/// The runtime of `game_id` and the games linked to it on the local days
/// `first` up to `next` by hour of the day, midnight first, as a game's
/// page counts its hours: each hour of the week, added up by its hour.
fn hours_of<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    tz: &Tz,
    (first, next): (NaiveDate, NaiveDate),
    game_id: &str,
    now_ms: i64,
) -> Result<Vec<i64>> {
    let day = usize::try_from(TimeDelta::days(1).num_hours()).unwrap_or_default();
    let mut hours = vec![0; day];
    let totals = play_totals_in(
        conn,
        live,
        tz,
        (first, next),
        Bucket::HourOfWeek,
        Some(game_id),
        now_ms,
    )?;
    for total in totals {
        // The weekday and the hour, "4-21".
        let hour = total
            .bucket
            .split_once('-')
            .and_then(|(_, hour)| hour.parse::<usize>().ok());
        if let Some(slot) = hour.and_then(|hour| hours.get_mut(hour)) {
            *slot += total.runtime_ms;
        }
    }
    Ok(hours)
}

/// Each launcher's part of all the time played up to today, with each
/// game's part of it, for the library's view of a launcher.
pub fn all_time_launchers<Tz: TimeZone>(
    db: &Database,
    live: &LiveSessions,
    tz: &Tz,
    today: NaiveDate,
    now_ms: i64,
) -> Result<Vec<LauncherPlay>> {
    // One copy of the counters, so a tick meanwhile moves no part of it.
    let live = &live.snapshot();
    db.with_transaction(|conn| {
        let first = first_play_day(conn, live, tz, now_ms)?.map_or(today, |day| day.min(today));
        let links = games::links_in(conn)?;
        launcher_play(
            conn,
            live,
            tz,
            &links,
            (first, today + TimeDelta::days(1)),
            now_ms,
        )
    })
}

/// The local day the first play of all lies on, of any device, see
/// `first_play_ms`.
fn first_play_day<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    tz: &Tz,
    now_ms: i64,
) -> Result<Option<NaiveDate>> {
    Ok(first_play_ms(conn, live, None, now_ms)?.and_then(|ms| local_day(tz, ms)))
}

/// The stats page's numbers for the local days `first` up to but not
/// including `next`, by `period`, the months or the years, with the
/// sessions that may be the longest, which the caller picks once it checked
/// them after the read, see `LongestRead::pick_into`.
fn play_between<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    tz: &Tz,
    (first, next): (NaiveDate, NaiveDate),
    period: Bucket,
    today: NaiveDate,
    now_ms: i64,
) -> Result<(YearPlay, LongestRead)> {
    let links = games::links_in(conn)?;
    let StatsTotals {
        days: totals,
        launchers,
        period_games,
        played_days: day_play,
        periods,
        week,
    } = stats_totals(conn, live, tz, &links, (first, next), period, now_ms)?;
    let played_days: BTreeSet<NaiveDate> = totals
        .days_played()
        .into_iter()
        .filter_map(date_of)
        .collect();
    let started = started_sessions(conn, live, tz, first, Some(next), now_ms)?;
    let mut sessions_by_game: BTreeMap<String, usize> = BTreeMap::new();
    let mut session_lengths = [0; 5];
    for session in &started.sessions {
        let shown = links.get(&session.game_id).unwrap_or(&session.game_id);
        *sessions_by_game.entry(shown.clone()).or_default() += 1;
        session_lengths[length_class(session.counted_runtime_ms)] += 1;
    }
    let longest = LongestRead::read_in(conn, &started, &links)?;
    let sum = |pick: fn(&PeriodPlay) -> i64| day_play.iter().map(pick).sum();
    let split = split_times(&totals);
    let top_game = top_game(conn, &split)?;
    let play = YearPlay {
        played_ms: totals.played_ms(),
        active_ms: sum(|day| day.active_ms),
        idle_ms: sum(|day| day.idle_ms),
        games: game_times(&totals),
        split,
        top_game,
        played_days: day_play,
        periods,
        period_games,
        week,
        days_played: played_days.len(),
        longest_streak: longest_run(&played_days),
        current_streak: current_streak(conn, live, tz, (today, now_ms), STREAK_FIRST_LOOK_DAYS)?,
        days: totals.games,
        sessions_count: started.sessions.len(),
        sessions_by_game,
        longest_by_game: BTreeMap::new(),
        session_lengths,
        longest_session: None,
        launchers,
    };
    Ok((play, longest))
}

/// Sessions that started in a stretch of days, see `started_sessions`.
struct Started {
    /// As the pages show them.
    sessions: Vec<Session>,
    /// Their rows as the read found them, by id, which a check after the
    /// read compares the rows it checks with.
    stored: HashMap<String, Session>,
}

/// Sessions with play that started from the local day `from` on, up to but
/// not including `to`, see `Session::counts_as_play`, running ones as of the
/// tracker's latest tick, each with what counts of it and an open one no
/// tracker here runs up to its last event, with where it was left open.
fn started_sessions<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    tz: &Tz,
    from: NaiveDate,
    to: Option<NaiveDate>,
    now_ms: i64,
) -> Result<Started> {
    let wall_of = |day: NaiveDate| {
        chrono::DateTime::from_timestamp_millis(day_start_ms(tz, day))
            .map_or_else(String::new, integrity::format_timestamp)
    };
    let from_wall = wall_of(from);
    // Past every stored time, which all start with a four digit year.
    let to_wall = to.map_or_else(|| "~".to_owned(), wall_of);
    let mut stmt = conn.prepare_cached(
        "SELECT * FROM sessions
             WHERE started_at_wall >= ?1 AND started_at_wall < ?2
               AND (ended_at_wall IS NULL OR runtime_ms > 0)",
    )?;
    let mut started: Vec<Session> = stmt
        .query_map(params![from_wall, to_wall], row_to_session)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_db)?;
    let stored = started
        .iter()
        .map(|session| (session.id.clone(), session.clone()))
        .collect();
    for session in &mut started {
        live.apply(session);
    }
    show_counted_in(conn, live, &mut started, now_ms)?;
    started.retain(|session| session.counts_as_play);
    if started
        .iter()
        .any(|session| session.ended_at_wall.is_none())
    {
        let here = integrity::ledger::this_device()?;
        crate::db::repo::sessions::show_running_elsewhere_in(conn, &here, &mut started)?;
    }
    Ok(Started {
        sessions: started,
        stored,
    })
}

/// The order sessions are the longest in: the most time counted first, the
/// earliest start on a tie, then the smaller id, so every device names the
/// same, as the list of every session shows it.
fn longest_first(one: &Session, other: &Session) -> std::cmp::Ordering {
    let start = |session: &Session| wall_ms(&session.started_at_wall).unwrap_or(i64::MAX);
    other
        .counted_runtime_ms
        .cmp(&one.counted_runtime_ms)
        .then_with(|| start(one).cmp(&start(other)))
        .then_with(|| one.id.cmp(&other.id))
}

/// A session that may be the longest of a read, see `LongestRead`.
struct Candidate {
    /// As the page shows it, by the game it counts as.
    shown: Session,
    /// Its row as the read found it.
    stored: Session,
    /// Whether its check passes, while it is known.
    passes: Option<bool>,
}

/// The sessions that may be the longest of a read as a game's page has it,
/// see `games::may_be_longest`, as the read found them, so the chains of those whose check it did not know are checked
/// after it on the readers, see `sessions::check_read`, as the list of
/// every session and the journal check theirs.
struct LongestRead {
    /// By the game each counts as, the longest first, see `longest_first`.
    by_game: BTreeMap<String, Vec<Candidate>>,
    /// The generation of the checks the read knew.
    generation: u64,
}

impl LongestRead {
    /// The candidates among `started`, each shown as the game `links` maps
    /// it to, with the checks remembered for them, read on `conn`.
    fn read_in(
        conn: &rusqlite::Connection,
        started: &Started,
        links: &HashMap<String, String>,
    ) -> Result<Self> {
        let generation = integrity::check_generation();
        let mut able: Vec<(&Session, &Session)> = started
            .sessions
            .iter()
            .filter(|session| may_be_longest(session))
            .filter_map(|session| Some((session, started.stored.get(&session.id)?)))
            .collect();
        able.sort_by(|(one, _), (other, _)| longest_first(one, other));
        let rows: Vec<Session> = able.iter().map(|(_, row)| (*row).clone()).collect();
        let remembered = integrity::remembered_checks(conn, &rows)?;
        let mut by_game: BTreeMap<String, Vec<Candidate>> = BTreeMap::new();
        for (((shown, _), stored), check) in able.into_iter().zip(rows).zip(remembered) {
            let mut shown = shown.clone();
            if let Some(linked) = links.get(&shown.game_id) {
                let recorded = std::mem::replace(&mut shown.game_id, linked.clone());
                shown.recorded_game_id = Some(recorded);
            }
            by_game
                .entry(shown.game_id.clone())
                .or_default()
                .push(Candidate {
                    shown,
                    stored,
                    passes: check.map(|reason| reason.is_none()),
                });
        }
        Ok(Self {
            by_game,
            generation,
        })
    }

    /// The longest session of each game and of all, each the first of its
    /// candidates that is not Suspicious: as remembered, or as its check on
    /// the readers of `db` finds it, those of each game checked one after
    /// another until one passes, mostly the first. One whose row changed
    /// before its check keeps its status as read, as a write moves the
    /// library's revision, which brings a new read.
    fn pick(mut self, db: &Database) -> Result<BTreeMap<String, Session>> {
        let mut next: BTreeMap<String, usize> = BTreeMap::new();
        let mut longest = BTreeMap::new();
        loop {
            let mut to_check = Vec::new();
            // The place of each among the candidates, as a large library
            // holds many.
            let mut places = Vec::new();
            for (game, candidates) in &self.by_game {
                if longest.contains_key(game) {
                    continue;
                }
                let at = next.entry(game.clone()).or_default();
                while let Some(candidate) = candidates.get(*at) {
                    match candidate.passes {
                        Some(true) => {
                            longest.insert(game.clone(), candidate.shown.clone());
                            break;
                        }
                        Some(false) => *at += 1,
                        None => {
                            to_check.push(candidate.stored.clone());
                            places.push((game.clone(), *at));
                            break;
                        }
                    }
                }
            }
            if to_check.is_empty() {
                return Ok(longest);
            }
            let reasons = crate::db::repo::sessions::check_read(db, &to_check, self.generation)?;
            for (row, (game, at)) in to_check.iter().zip(places) {
                let candidates = self.by_game.get_mut(&game);
                if let Some(candidate) = candidates.and_then(|all| all.get_mut(at)) {
                    candidate.passes = Some(reasons.get(&row.id).is_none_or(Option::is_none));
                }
            }
        }
    }

    /// `play` with its longest sessions, see `pick`.
    fn pick_into(self, db: &Database, mut play: YearPlay) -> Result<YearPlay> {
        let longest = self.pick(db)?;
        play.longest_by_game = longest
            .iter()
            .map(|(game, session)| (game.clone(), session.counted_runtime_ms))
            .collect();
        play.longest_session = longest.into_values().min_by(longest_first);
        Ok(play)
    }
}

/// Which of `YearPlay::session_lengths` a session of `runtime_ms` counts in.
fn length_class(runtime_ms: i64) -> usize {
    [
        SESSION_QUICK_MAX_MS,
        SESSION_SHORT_MAX_MS,
        SESSION_PLAIN_MAX_MS,
        SESSION_LONG_MAX_MS,
    ]
    .iter()
    .take_while(|&&max| runtime_ms >= max)
    .count()
}

/// The last `days` local days of play, today included.
pub fn recent_play<Tz: TimeZone>(
    db: &Database,
    live: &LiveSessions,
    tz: &Tz,
    days: u32,
    today: NaiveDate,
    now_ms: i64,
) -> Result<RecentPlay> {
    // One copy of the counters, so a tick meanwhile moves no part of it.
    let live = &live.snapshot();
    let from = recent_start(today, days);
    let (totals, sessions_count, longest) = db.with_transaction(|conn| {
        let totals = day_totals_in(conn, live, tz, from, today + TimeDelta::days(1), now_ms)?;
        let started = started_sessions(conn, live, tz, from, None, now_ms)?;
        let longest = LongestRead::read_in(conn, &started, &games::links_in(conn)?)?;
        Ok((totals, started.sessions.len(), longest))
    })?;
    let longest = longest.pick(db)?.into_values().min_by(longest_first);
    let games = game_times(&totals);
    Ok(RecentPlay {
        played_ms: totals.played_ms(),
        active_ms: split_times(&totals).iter().map(|part| part.active_ms).sum(),
        sessions_count,
        days_count: totals.days_played().len(),
        games,
        longest_session: longest,
    })
}

/// Clock time with a game running on the local day `today`, games side by
/// side counted once and time set aside left out, as the journal counts it.
pub fn played_on<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    tz: &Tz,
    today: NaiveDate,
    now_ms: i64,
) -> Result<i64> {
    Ok(day_totals_in(conn, live, tz, today, today + TimeDelta::days(1), now_ms)?.played_ms())
}

/// Clock time with a game running in the last `days` local days, today
/// included, as `recent_play` counts it.
pub fn played_in_last<Tz: TimeZone>(
    conn: &rusqlite::Connection,
    live: &LiveSessions,
    tz: &Tz,
    days: u32,
    today: NaiveDate,
    now_ms: i64,
) -> Result<i64> {
    let from = recent_start(today, days);
    Ok(day_totals_in(conn, live, tz, from, today + TimeDelta::days(1), now_ms)?.played_ms())
}

/// The first of the last `days` local days up to `today`.
fn recent_start(today: NaiveDate, days: u32) -> NaiveDate {
    today - TimeDelta::days(i64::from(days.max(1)) - 1)
}

/// The local day `now_ms` falls in.
pub fn today_of<Tz: TimeZone>(tz: &Tz, now_ms: i64) -> NaiveDate {
    local_day(tz, now_ms).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;
    use chrono_tz::Europe::Berlin;

    use super::*;
    use crate::db::repo::games;
    use crate::playtime::testing::{MINUTE, Mark, database, game, played, recorded, utc};
    use crate::playtime::totals::{Bucket, play_totals};

    fn date(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    /// The last seven days up to Tuesday 29 September 2026, 21:30 in Berlin.
    fn recent(db: &Database) -> RecentPlay {
        let now = utc("2026-09-29T19:30:00Z").timestamp_millis();
        recent_play(
            db,
            &LiveSessions::default(),
            &Berlin,
            7,
            date("2026-09-29"),
            now,
        )
        .unwrap()
    }

    #[test]
    fn recent_counts_play_by_day() {
        let db = database();
        let (a, b, c) = (game(&db, "A"), game(&db, "B"), game(&db, "C"));
        played(&db, &a, "2026-09-29T18:00:00Z", 60);
        let long = played(&db, &b, "2026-09-26T16:00:00Z", 240);
        played(&db, &a, "2026-09-22T22:30:00Z", 30);
        // 23:30 on the day before the seven, half of it past midnight.
        played(&db, &c, "2026-09-22T21:30:00Z", 60);
        let recent = recent(&db);
        assert_eq!(recent.sessions_count, 3);
        assert_eq!(recent.days_count, 3);
        assert_eq!(recent.played_ms, 360 * MINUTE);
        let by_game: Vec<(&str, i64)> = recent
            .games
            .iter()
            .map(|time| (time.game_id.as_str(), time.runtime_ms / MINUTE))
            .collect();
        assert_eq!(
            by_game,
            [(b.as_str(), 240), (a.as_str(), 90), (c.as_str(), 30)]
        );
        assert_eq!(recent.longest_session.map(|each| each.id), Some(long));
    }

    #[test]
    fn recent_counts_shared_play_once() {
        // Two games ran side by side.
        let db = database();
        let (a, b) = (game(&db, "A"), game(&db, "B"));
        played(&db, &a, "2026-09-29T12:00:00Z", 250);
        played(&db, &b, "2026-09-29T14:30:00Z", 190);
        let recent = recent(&db);
        let each: i64 = recent.games.iter().map(|time| time.runtime_ms).sum();
        assert_eq!(each, 440 * MINUTE);
        assert_eq!(recent.played_ms, 340 * MINUTE);
    }

    #[test]
    fn recent_active_comes_from_split() {
        let db = database();
        let (hades, celeste) = (game(&db, "Hades"), game(&db, "Celeste"));
        let stardew = game(&db, "Stardew");
        // Three hours of Hades and Celeste at once, beside Stardew left idle.
        played(&db, &hades, "2026-09-29T12:00:00Z", 180);
        played(&db, &celeste, "2026-09-29T12:00:00Z", 180);
        recorded(
            &db,
            &stardew,
            "device",
            "2026-09-29T12:00:00Z",
            &[Mark::Check(180, 180, 0)],
        );
        let recent = recent(&db);
        assert_eq!(recent.played_ms, 180 * MINUTE);
        assert_eq!(recent.active_ms, 180 * MINUTE);
    }

    #[test]
    fn tray_matches_home_recent_days() {
        let db = database();
        let (a, b) = (game(&db, "A"), game(&db, "B"));
        played(&db, &a, "2026-09-29T12:00:00Z", 250);
        played(&db, &b, "2026-09-29T14:30:00Z", 190);
        // Half of it on the day before the seven.
        played(&db, &b, "2026-09-22T21:30:00Z", 60);
        let now = utc("2026-09-29T19:30:00Z").timestamp_millis();
        let tray = db
            .with_conn(|conn| {
                played_in_last(
                    conn,
                    &LiveSessions::default(),
                    &Berlin,
                    7,
                    date("2026-09-29"),
                    now,
                )
            })
            .unwrap();
        assert_eq!(tray, recent(&db).played_ms);
        assert_eq!(tray, 370 * MINUTE);
    }

    #[test]
    fn longest_shows_linked_game() {
        let db = database();
        let (steam, gog) = (game(&db, "Steam"), game(&db, "GOG"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        let long = played(&db, &gog, "2026-09-28T16:00:00Z", 150);
        let longest = recent(&db).longest_session.unwrap();
        assert_eq!(longest.id, long);
        assert_eq!(longest.game_id, steam);
        assert_eq!(longest.counted_runtime_ms, 150 * MINUTE);
    }

    #[test]
    fn longest_recent_skips_set_aside() {
        // A launcher that steps aside ran longer than the match inside it.
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        played(&db, &client, "2026-09-28T16:00:00Z", 180);
        let inside = played(&db, &match_game, "2026-09-28T16:30:00Z", 150);
        assert_eq!(
            recent(&db).longest_session.map(|each| each.id),
            Some(inside)
        );
    }

    #[test]
    fn finds_longest_and_current_streak() {
        let db = database();
        let one = game(&db, "One");
        for day in ["03-01", "03-02", "03-03", "03-05", "09-28", "09-29"] {
            played(&db, &one, &format!("2026-{day}T18:00:00Z"), 30);
        }
        let now = utc("2026-09-30T19:00:00Z").timestamp_millis();
        let year = year_play(
            &db,
            &LiveSessions::default(),
            &Berlin,
            2026,
            date("2026-09-30"),
            now,
        )
        .unwrap();
        assert_eq!(
            year.longest_streak,
            Some(Streak {
                days: 3,
                start: "2026-03-01".into(),
                end: "2026-03-03".into()
            })
        );
        // Nothing played today yet, so the streak up to yesterday counts.
        assert_eq!(year.current_streak, 2);
        assert_eq!(year.days_played, 6);
        assert_eq!(year.played_ms, 180 * MINUTE);
    }

    /// The year 2026 as of 1 October, 12:00 UTC.
    fn year_2026(db: &Database) -> YearPlay {
        year_play(
            db,
            &LiveSessions::default(),
            &Berlin,
            2026,
            date("2026-10-01"),
            utc("2026-10-01T12:00:00Z").timestamp_millis(),
        )
        .unwrap()
    }

    /// Each period's time played, active and idle, in minutes.
    fn minutes(periods: &[PeriodPlay]) -> Vec<(&str, i64, i64, i64)> {
        periods
            .iter()
            .map(|period| {
                (
                    period.bucket.as_str(),
                    period.played_ms / MINUTE,
                    period.active_ms / MINUTE,
                    period.idle_ms / MINUTE,
                )
            })
            .collect()
    }

    #[test]
    fn periods_count_games_once() {
        let db = database();
        let (a, b) = (game(&db, "A"), game(&db, "B"));
        // 19:00 to 21:00 and 20:00 to 22:00 in Berlin on a Monday.
        played(&db, &a, "2026-03-02T18:00:00Z", 120);
        played(&db, &b, "2026-03-02T19:00:00Z", 120);
        played(&db, &a, "2026-04-01T08:00:00Z", 30);
        let year = year_2026(&db);
        assert_eq!(
            minutes(&year.periods),
            [("2026-03", 180, 180, 0), ("2026-04", 30, 30, 0)]
        );
        assert_eq!(
            minutes(&year.played_days),
            [("2026-03-02", 180, 180, 0), ("2026-04-01", 30, 30, 0)]
        );
        // The hour both ran counts once.
        let week = minutes(&year.week);
        assert!(week.contains(&("0-20", 60, 60, 0)));
        assert_eq!(week.iter().map(|hour| hour.1).sum::<i64>(), 210);
        assert_eq!(
            (year.played_ms, year.active_ms, year.idle_ms),
            (210 * MINUTE, 210 * MINUTE, 0)
        );
        // Each game keeps all of its time.
        let march: Vec<(&str, i64)> = year
            .period_games
            .iter()
            .filter(|total| total.bucket == "2026-03")
            .map(|total| (total.game_id.as_str(), total.runtime_ms / MINUTE))
            .collect();
        assert_eq!(march.len(), 2);
        assert!(march.iter().all(|(_, minutes)| *minutes == 120));
        let games: Vec<i64> = year
            .games
            .iter()
            .map(|time| time.runtime_ms / MINUTE)
            .collect();
        assert_eq!(games, [150, 120]);
    }

    #[test]
    fn idle_beside_play_counts_active() {
        use crate::playtime::testing::{Mark, recorded};
        let db = database();
        let (a, b) = (game(&db, "A"), game(&db, "B"));
        played(&db, &a, "2026-03-02T18:00:00Z", 60);
        // Idle from 19:00 to 20:30 in Berlin, the first hour beside A.
        recorded(
            &db,
            &b,
            "device",
            "2026-03-02T18:00:00Z",
            &[Mark::Check(90, 90, 0)],
        );
        let year = year_2026(&db);
        assert_eq!(minutes(&year.periods), [("2026-03", 90, 60, 30)]);
        assert_eq!(
            (year.played_ms, year.active_ms, year.idle_ms),
            (90 * MINUTE, 60 * MINUTE, 30 * MINUTE)
        );
    }

    #[test]
    fn idle_goes_to_played_game() {
        use crate::playtime::testing::{Mark, recorded};
        let db = database();
        let (a, b) = (game(&db, "A"), game(&db, "B"));
        played(&db, &a, "2026-03-02T18:00:00Z", 60);
        // Idle from 19:00 to 20:30 in Berlin, the first hour beside A.
        recorded(
            &db,
            &b,
            "device",
            "2026-03-02T18:00:00Z",
            &[Mark::Check(90, 90, 0)],
        );
        let year = year_2026(&db);
        let split: Vec<(&str, [i64; 3])> = year
            .split
            .iter()
            .map(|time| {
                let minutes = [time.runtime_ms, time.active_ms, time.idle_ms].map(|ms| ms / MINUTE);
                (time.game_id.as_str(), minutes)
            })
            .collect();
        assert_eq!(
            split,
            [(a.as_str(), [60, 60, 0]), (b.as_str(), [30, 0, 30])]
        );
        assert_eq!(year.top_game.map(|top| top.game_id), Some(a));
    }

    #[test]
    fn year_splits_by_copy_launcher() {
        let db = database();
        let steam = game(&db, "Cyberpunk 2077");
        let gog = game(&db, "Cyberpunk 2077 GOG");
        let found = game(&db, "Celeste");
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET launcher_source = CASE id WHEN ?1 THEN 'steam' WHEN ?2 THEN 'gog' ELSE 'folder_scan' END",
                [&steam, &gog],
            )
            .map_err(map_db)
        })
        .unwrap();
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        played(&db, &steam, "2026-03-01T18:00:00Z", 90);
        played(&db, &gog, "2026-03-02T18:00:00Z", 60);
        // Both copies at once for half an hour count that half hour once.
        played(&db, &gog, "2026-03-03T18:00:00Z", 30);
        played(&db, &steam, "2026-03-03T18:00:00Z", 30);
        played(&db, &found, "2026-04-01T08:00:00Z", 20);
        // Last year's play stays out.
        played(&db, &steam, "2025-12-30T18:00:00Z", 45);

        let now = utc("2026-09-30T19:00:00Z").timestamp_millis();
        let year = year_play(
            &db,
            &LiveSessions::default(),
            &Berlin,
            2026,
            date("2026-09-30"),
            now,
        )
        .unwrap();
        let minutes: Vec<(Option<&str>, i64)> = year
            .launchers
            .iter()
            .map(|play| (play.launcher.as_deref(), play.runtime_ms / MINUTE))
            .collect();
        assert_eq!(
            minutes,
            [
                (Some("steam"), 105),
                (Some("gog"), 75),
                (Some("folder_scan"), 20)
            ]
        );
    }

    #[test]
    fn launchers_count_shared_play_once() {
        let db = database();
        let (first, second, alone) = (
            game(&db, "Hades"),
            game(&db, "Balatro"),
            game(&db, "Celeste"),
        );
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET launcher_source = CASE id WHEN ?1 THEN 'itch' ELSE 'steam' END",
                [&alone],
            )
            .map_err(map_db)
        })
        .unwrap();
        // Two Steam games side by side for an hour, then an itch game alone.
        played(&db, &first, "2026-03-01T18:00:00Z", 60);
        played(&db, &second, "2026-03-01T18:00:00Z", 60);
        played(&db, &alone, "2026-03-01T20:00:00Z", 60);

        let now = utc("2026-09-30T19:00:00Z").timestamp_millis();
        let live = LiveSessions::default();
        let year = year_play(&db, &live, &Berlin, 2026, date("2026-09-30"), now).unwrap();
        let all = all_time_launchers(&db, &live, &Berlin, date("2026-09-30"), now).unwrap();
        for launchers in [&year.launchers, &all] {
            let mut minutes: Vec<(Option<&str>, i64, Vec<i64>)> = launchers
                .iter()
                .map(|play| {
                    let games = play
                        .games
                        .iter()
                        .map(|game| game.runtime_ms / MINUTE)
                        .collect();
                    (play.launcher.as_deref(), play.runtime_ms / MINUTE, games)
                })
                .collect();
            minutes.sort();
            assert_eq!(
                minutes,
                [
                    (Some("itch"), 60, vec![60]),
                    (Some("steam"), 60, vec![30, 30])
                ]
            );
        }
        let parts: i64 = year.launchers.iter().map(|play| play.runtime_ms).sum();
        assert_eq!(parts, year.played_ms);
    }

    #[test]
    fn year_counts_sessions_by_start() {
        // Sessions also count by game and by length.
        let db = database();
        let (one, two) = (game(&db, "One"), game(&db, "Two"));
        // 23:30 on New Year's Eve in Berlin: it counts in the year it started.
        played(&db, &one, "2025-12-31T22:30:00Z", 90);
        played(&db, &one, "2026-03-02T18:00:00Z", 10);
        let long = played(&db, &two, "2026-03-03T18:00:00Z", 300);
        played(&db, &two, "2026-03-04T18:00:00Z", 90);
        let year = |year| {
            year_play(
                &db,
                &LiveSessions::default(),
                &Berlin,
                year,
                date("2026-10-01"),
                utc("2026-10-01T12:00:00Z").timestamp_millis(),
            )
            .unwrap()
        };
        let this = year(2026);
        assert_eq!(this.sessions_count, 3);
        assert_eq!(
            this.sessions_by_game,
            BTreeMap::from([(one.clone(), 1), (two.clone(), 2)])
        );
        assert_eq!(
            this.longest_by_game,
            BTreeMap::from([(one.clone(), 10 * MINUTE), (two, 300 * MINUTE)])
        );
        assert_eq!(this.session_lengths, [1, 0, 1, 0, 1]);
        assert_eq!(this.longest_session.map(|each| each.id), Some(long));
        let before = year(2025);
        assert_eq!(before.sessions_count, 1);
        assert_eq!(before.sessions_by_game, BTreeMap::from([(one, 1)]));
    }

    #[test]
    fn set_aside_launcher_not_counted() {
        // The launcher ran only inside the match, so all of it is set aside.
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        played(&db, &match_game, "2026-03-02T15:30:00Z", 120);
        played(&db, &client, "2026-03-02T16:00:00Z", 60);
        let year = year_play(
            &db,
            &LiveSessions::default(),
            &Berlin,
            2026,
            date("2026-10-01"),
            utc("2026-10-01T12:00:00Z").timestamp_millis(),
        )
        .unwrap();
        assert_eq!(year.sessions_count, 1);
        assert_eq!(year.sessions_by_game, BTreeMap::from([(match_game, 1)]));
        let recent = recent_play(
            &db,
            &LiveSessions::default(),
            &Berlin,
            7,
            date("2026-03-03"),
            utc("2026-03-03T12:00:00Z").timestamp_millis(),
        )
        .unwrap();
        assert_eq!(recent.sessions_count, 1);
    }

    #[test]
    fn all_time_streaks_cross_years() {
        // All time counts the play of every year.
        let db = database();
        let (one, two) = (game(&db, "One"), game(&db, "Two"));
        played(&db, &one, "2024-06-01T18:00:00Z", 60);
        played(&db, &one, "2025-12-30T18:00:00Z", 30);
        played(&db, &two, "2025-12-31T18:00:00Z", 30);
        let long = played(&db, &two, "2026-01-01T18:00:00Z", 200);
        let today = date("2026-10-01");
        let now = utc("2026-10-01T12:00:00Z").timestamp_millis();
        let live = LiveSessions::default();
        let all = all_time_play(&db, &live, &Berlin, today, now).unwrap();
        assert_eq!(all.sessions_count, 4);
        assert_eq!(all.days_played, 4);
        assert_eq!(all.played_ms, 320 * MINUTE);
        assert_eq!(
            all.sessions_by_game,
            BTreeMap::from([(one.clone(), 2), (two, 2)])
        );
        assert_eq!(all.longest_session.map(|each| each.id), Some(long));
        assert_eq!(
            all.longest_streak,
            Some(Streak {
                days: 3,
                start: "2025-12-30".into(),
                end: "2026-01-01".into()
            })
        );
        // A year alone cuts the streak at New Year.
        let year = year_play(&db, &live, &Berlin, 2026, today, now).unwrap();
        assert_eq!(year.longest_streak.map(|streak| streak.days), Some(1));
    }

    #[test]
    fn all_time_empty_without_sessions() {
        let db = database();
        let today = date("2026-10-01");
        let now = utc("2026-10-01T12:00:00Z").timestamp_millis();
        let all = all_time_play(&db, &LiveSessions::default(), &Berlin, today, now).unwrap();
        assert_eq!(all.sessions_count, 0);
        assert_eq!(all.days_played, 0);
        assert!(all.days.is_empty());
    }

    #[test]
    fn streak_survives_clock_change_night() {
        let db = database();
        let one = game(&db, "One");
        for day in [28, 29, 30] {
            played(&db, &one, &format!("2026-03-{day}T18:00:00Z"), 30);
        }
        let now = utc("2026-04-02T10:00:00Z").timestamp_millis();
        let year = year_play(
            &db,
            &LiveSessions::default(),
            &Berlin,
            2026,
            date("2026-04-02"),
            now,
        )
        .unwrap();
        assert_eq!(year.longest_streak.map(|streak| streak.days), Some(3));
    }

    #[test]
    fn current_streak_looks_further_back() {
        // The first look covers fewer days than the streak.
        let db = database();
        let one = game(&db, "One");
        let today = date("2026-10-10");
        for back in 0..5 {
            let day = today - TimeDelta::days(back);
            played(&db, &one, &format!("{day}T18:00:00Z"), 30);
        }
        let now = utc("2026-10-10T19:00:00Z").timestamp_millis();
        let live = LiveSessions::default();
        assert_eq!(
            db.with_conn(|conn| current_streak(conn, &live, &Berlin, (today, now), 2))
                .unwrap(),
            5
        );
        assert_eq!(
            db.with_conn(|conn| current_streak(conn, &live, &Berlin, (today, now), 400))
                .unwrap(),
            5
        );
    }

    #[test]
    fn current_streak_counts_running_game() {
        use crate::integrity::ledger;
        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        let one = game(&db, "One");
        played(&db, &one, "2026-10-09T18:00:00Z", 30);
        let running = crate::db::repo::sessions::create_session_at(
            &db,
            &one,
            "device",
            utc("2026-10-10T18:00:00Z"),
        )
        .unwrap();
        let live = LiveSessions::default();
        live.update(
            &running.id,
            crate::tracking::live::LiveCounters {
                runtime_ms: 30 * MINUTE,
                active_ms: 30 * MINUTE,
                idle_ms: 0,
            },
            utc("2026-10-10T18:30:00Z"),
        );
        let now = utc("2026-10-10T18:30:00Z").timestamp_millis();
        assert_eq!(
            db.with_conn(|conn| current_streak(conn, &live, &Berlin, (date("2026-10-10"), now), 2))
                .unwrap(),
            2
        );
        ledger::act_as(None);
    }

    /// A session of `game_id` the laptop left open after `minutes` of play
    /// from `start`, as a restored backup brings it.
    fn left_open_on_laptop(db: &Database, game_id: &str, start: &str, minutes: i64) {
        let session =
            crate::db::repo::sessions::create_session_at(db, game_id, "laptop", utc(start))
                .unwrap();
        let runtime = minutes * MINUTE;
        db.with_conn(|conn| {
            integrity::append_session_event(
                conn,
                &session.id,
                "heartbeat",
                &integrity::format_timestamp(utc(start) + TimeDelta::milliseconds(runtime)),
                Some(runtime),
                &serde_json::json!({
                    "runtime_ms": runtime, "active_ms": runtime, "idle_ms": 0,
                    "integrity_status": "local",
                })
                .to_string(),
            )?;
            conn.execute(
                "UPDATE sessions SET runtime_ms = ?1, elapsed_monotonic_ms = ?1, active_ms = ?1
                 WHERE id = ?2",
                params![runtime, session.id],
            )?;
            // As the merge that brings it stores it.
            crate::playtime::slices::rebuild_session_and_around(conn, &session.id)
        })
        .unwrap();
    }

    #[test]
    fn start_rebuilds_old_version_slices() {
        use crate::constants::PLAY_SLICES_VERSION_SETTING;
        let db = database();
        let one = game(&db, "One");
        left_open_on_laptop(&db, &one, "2026-10-02T18:00:00Z", 35);
        // As version 5 left it, which kept no slices of an open session.
        db.with_conn(|conn| {
            conn.execute_batch("DELETE FROM play_slices; DELETE FROM play_spans;")?;
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES (?1, '5', datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = '5'",
                [PLAY_SLICES_VERSION_SETTING],
            )?;
            Ok(())
        })
        .unwrap();
        let now = utc("2026-10-03T10:00:00Z").timestamp_millis();
        let day = date("2026-10-02");
        let played = || {
            db.with_conn(|conn| played_on(conn, &LiveSessions::default(), &Berlin, day, now))
                .unwrap()
        };
        assert_eq!(played(), 0);
        // What a start runs before anything reads.
        assert_eq!(crate::playtime::slices::ensure_version(&db).unwrap(), 1);
        assert_eq!(played(), 35 * MINUTE);
        assert_eq!(crate::playtime::slices::ensure_version(&db).unwrap(), 0);
    }

    #[test]
    fn open_counts_to_last_event() {
        // A laptop left the session open, so no tracker here runs it.
        let db = database();
        let one = game(&db, "One");
        left_open_on_laptop(&db, &one, "2026-03-01T18:00:00Z", 45);
        for day in ["03-02", "03-03", "09-29"] {
            played(&db, &one, &format!("2026-{day}T18:00:00Z"), 30);
        }
        let live = LiveSessions::default();
        let totals = |from: &str, to: &str, now: &str| {
            play_totals(
                &db,
                &live,
                &Berlin,
                date(from),
                date(to),
                Bucket::Day,
                None,
                utc(now).timestamp_millis(),
            )
            .unwrap()
            .iter()
            .map(|total| (total.bucket.clone(), total.runtime_ms / MINUTE))
            .collect::<Vec<_>>()
        };
        assert_eq!(
            totals("2026-03-01", "2026-03-02", "2026-09-30T10:00:00Z"),
            vec![("2026-03-01".into(), 45)]
        );
        assert_eq!(
            totals("2026-03-02", "2026-10-01", "2026-09-30T10:00:00Z"),
            vec![
                ("2026-03-02".into(), 30),
                ("2026-03-03".into(), 30),
                ("2026-09-29".into(), 30)
            ]
        );
        // Its day still carries a streak that reaches it.
        let now = utc("2026-03-03T19:00:00Z").timestamp_millis();
        for first_look in [1, 400] {
            assert_eq!(
                db.with_conn(|conn| current_streak(
                    conn,
                    &live,
                    &Berlin,
                    (date("2026-03-03"), now),
                    first_look
                ))
                .unwrap(),
                3
            );
        }
        let now = utc("2026-09-30T10:00:00Z").timestamp_millis();
        assert_eq!(
            db.with_conn(|conn| current_streak(
                conn,
                &live,
                &Berlin,
                (date("2026-09-30"), now),
                400
            ))
            .unwrap(),
            1
        );
        assert_eq!(
            db.with_conn(|conn| played_on(conn, &live, &Berlin, date("2026-09-30"), now))
                .unwrap(),
            0
        );
    }

    #[test]
    fn all_time_from_first_play() {
        use crate::playtime::testing::{Mark, recorded};
        let db = database();
        let one = game(&db, "One");
        // The first session, Monday the 12th at 10:00 in Berlin, set back
        // five days at 10:30, ended Wednesday the 7th at 11:00.
        recorded(
            &db,
            &one,
            "device",
            "2026-10-12T08:00:00Z",
            &[
                Mark::Check(30, 30, 30),
                Mark::Step(30, -5 * 24 * 60),
                Mark::Check(60, 60, 60),
            ],
        );
        let live = LiveSessions::default();
        let now = utc("2026-10-14T10:00:00Z").timestamp_millis();
        let today = date("2026-10-14");
        let all = all_time_play(&db, &live, &Berlin, today, now).unwrap();
        assert_eq!(all.played_ms, 60 * MINUTE);
        let launchers = all_time_launchers(&db, &live, &Berlin, today, now).unwrap();
        let by_launchers: i64 = launchers.iter().map(|each| each.runtime_ms).sum();
        assert_eq!(by_launchers, 60 * MINUTE);
        // The journal pages back to the week of that play.
        let week =
            crate::playtime::journal::journal_week(&db, &live, &Berlin, date("2026-10-12"), now)
                .unwrap();
        let first = week.first_start.as_deref().and_then(wall_ms);
        assert_eq!(first, Some(utc("2026-10-07T08:30:00Z").timestamp_millis()));
        // The pages reach back there too, and for a game to its own first
        // play, that of the copies linked to it included.
        let first_of = |game_id: Option<&str>| {
            crate::playtime::totals::first_play(&db, &live, game_id, now)
                .unwrap()
                .as_deref()
                .and_then(wall_ms)
        };
        assert_eq!(first_of(None), first);
        assert_eq!(first_of(Some(&one)), first);
        let (two, copy) = (game(&db, "Two"), game(&db, "Two elsewhere"));
        games::link_game(&db, &copy, Some(&two)).unwrap();
        recorded(
            &db,
            &copy,
            "device",
            "2026-10-13T08:00:00Z",
            &[Mark::Check(30, 30, 30)],
        );
        assert_eq!(
            first_of(Some(&two)),
            Some(utc("2026-10-13T08:00:00Z").timestamp_millis())
        );
    }

    #[test]
    fn first_play_takes_only_play() {
        use crate::playtime::testing::running;
        let db = database();
        let one = game(&db, "One");
        // Ended at once, so it holds no time and is no play.
        recorded(
            &db,
            &one,
            "device",
            "2026-10-05T08:00:00Z",
            &[Mark::Check(0, 0, 0)],
        );
        played(&db, &one, "2026-10-12T08:00:00Z", 30);
        let live = LiveSessions::default();
        let now = utc("2026-10-14T10:00:00Z").timestamp_millis();
        let first_of = |game_id: Option<&str>| {
            crate::playtime::totals::first_play(&db, &live, game_id, now)
                .unwrap()
                .as_deref()
                .and_then(wall_ms)
        };
        let played_at = utc("2026-10-12T08:00:00Z").timestamp_millis();
        assert_eq!(first_of(None), Some(played_at));
        assert_eq!(first_of(Some(&one)), Some(played_at));
        // One that just started is play from its start, before any time.
        running(&db, &one, "device", "2026-10-09T08:05:00Z", &[]);
        let started_at = utc("2026-10-09T08:05:00Z").timestamp_millis();
        assert_eq!(first_of(None), Some(started_at));
        assert_eq!(first_of(Some(&one)), Some(started_at));
    }

    #[test]
    fn journal_reaches_first_line() {
        let db = database();
        let one = game(&db, "One");
        let live = LiveSessions::default();
        let now = utc("2026-10-14T10:00:00Z").timestamp_millis();
        let first_line = || {
            crate::playtime::journal::journal_week(&db, &live, &Berlin, date("2026-10-12"), now)
                .unwrap()
                .first_start
                .as_deref()
                .and_then(wall_ms)
        };
        // Ended at once, so it is no play, but the journal lists it.
        recorded(
            &db,
            &one,
            "device",
            "2026-10-05T08:00:00Z",
            &[Mark::Check(0, 0, 0)],
        );
        let ended = Some(utc("2026-10-05T08:00:00Z").timestamp_millis());
        assert_eq!(first_line(), ended);
        played(&db, &one, "2026-10-12T08:00:00Z", 30);
        assert_eq!(first_line(), ended);
    }

    #[test]
    fn first_starts_order_on_clock() {
        use crate::playtime::testing::running;
        let db = database();
        let one = game(&db, "One");
        let live = LiveSessions::default();
        let now = utc("2026-10-14T10:00:00Z").timestamp_millis();
        played(&db, &one, "2026-10-12T08:00:00Z", 30);
        // Open on the laptop without time yet, so play from its start, which
        // is stored in another form: after the other as text, before it on
        // the clock.
        let open = running(&db, &one, "laptop", "2026-10-12T07:00:00Z", &[]);
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET started_at_wall = '2026-10-12T09:00:00+02:00' WHERE id = ?1",
                [&open],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
        let early = Some(utc("2026-10-12T07:00:00Z").timestamp_millis());
        let first_play = crate::playtime::totals::first_play(&db, &live, None, now).unwrap();
        assert_eq!(first_play.as_deref().and_then(wall_ms), early);
        let week =
            crate::playtime::journal::journal_week(&db, &live, &Berlin, date("2026-10-12"), now)
                .unwrap();
        assert_eq!(week.first_start.as_deref().and_then(wall_ms), early);
    }

    #[test]
    fn running_launcher_reaches_counted_play() {
        use crate::integrity::ledger;
        use crate::playtime::testing::running;
        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
        // The game from 07:10 to 07:30.
        recorded(
            &db,
            &match_game,
            "device",
            "2026-10-12T07:10:00Z",
            &[Mark::Check(20, 20, 20)],
        );
        // The launcher runs here from 08:00, set back an hour at 08:10, so
        // its pass from 07:10 to 07:30 steps aside for the game in full.
        running(
            &db,
            &client,
            "device",
            "2026-10-12T08:00:00Z",
            &[
                Mark::Check(10, 10, 10),
                Mark::Step(10, -60),
                Mark::Check(30, 30, 30),
            ],
        );
        let live = LiveSessions::default();
        let now = utc("2026-10-14T10:00:00Z").timestamp_millis();
        let first = crate::playtime::totals::first_play(&db, &live, Some(&client), now).unwrap();
        assert_eq!(
            first.as_deref().and_then(wall_ms),
            Some(utc("2026-10-12T08:00:00Z").timestamp_millis())
        );
        ledger::act_as(None);
    }

    #[test]
    fn running_play_set_back_counts() {
        use crate::playtime::testing::running;
        let db = database();
        let one = game(&db, "One");
        let here = crate::integrity::ledger::this_device().unwrap();
        crate::db::repo::devices::ensure_device(&db, &here, "test", "0.1.0").unwrap();
        // The tracker here runs it: Monday the 12th from 10:00 in Berlin, set
        // back five days at 10:30.
        running(
            &db,
            &one,
            &here,
            "2026-10-12T08:00:00Z",
            &[
                Mark::Check(30, 30, 30),
                Mark::Step(30, -5 * 24 * 60),
                Mark::Check(60, 60, 60),
            ],
        );
        let live = LiveSessions::default();
        let now = utc("2026-10-14T10:00:00Z").timestamp_millis();
        let set_back = Some(utc("2026-10-07T08:30:00Z").timestamp_millis());
        let first_of = |game_id: Option<&str>| {
            crate::playtime::totals::first_play(&db, &live, game_id, now)
                .unwrap()
                .as_deref()
                .and_then(wall_ms)
        };
        assert_eq!(first_of(None), set_back);
        assert_eq!(first_of(Some(&one)), set_back);
        let week =
            crate::playtime::journal::journal_week(&db, &live, &Berlin, date("2026-10-12"), now)
                .unwrap();
        assert_eq!(week.first_start.as_deref().and_then(wall_ms), set_back);
    }

    #[test]
    fn longest_tie_takes_earliest_start() {
        let session = |id: &str, start: &str| Session {
            id: id.into(),
            started_at_wall: start.into(),
            ended_at_wall: Some("2026-10-01T23:00:00.000Z".into()),
            counted_runtime_ms: 60 * MINUTE,
            ..Session::default()
        };
        let early = session("b", "2026-10-01T18:00:00.000Z");
        let later = session("a", "2026-10-01T19:00:00.000Z");
        let same_start = session("c", "2026-10-01T18:00:00.000Z");
        for sessions in [
            [&early, &later, &same_start],
            [&same_start, &later, &early],
            [&later, &same_start, &early],
        ] {
            let longest = sessions
                .into_iter()
                .min_by(|one, other| longest_first(one, other));
            assert_eq!(longest.map(|each| each.id.as_str()), Some("b"));
        }
    }

    #[test]
    fn left_running_is_never_longest() {
        let db = database();
        let one = game(&db, "One");
        // Closed in the morning, idle but for its first twenty minutes.
        let night = [Mark::Check(20, 20, 20), Mark::Check(540, 540, 20)];
        recorded(&db, &one, "device", "2026-09-28T21:00:00Z", &night);
        let evening = played(&db, &one, "2026-09-29T18:00:00Z", 90);
        for longest in [year_2026(&db).longest_session, recent(&db).longest_session] {
            assert_eq!(longest.map(|each| each.id), Some(evening.clone()));
        }
        assert_eq!(
            year_2026(&db).longest_by_game.get(&one),
            Some(&(90 * MINUTE))
        );
    }

    #[test]
    fn suspicious_is_never_longest() {
        let db = database();
        let one = game(&db, "One");
        let doubtful = played(&db, &one, "2026-09-28T18:00:00Z", 90);
        let other = played(&db, &one, "2026-09-29T18:00:00Z", 30);
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET integrity_status = 'suspicious' WHERE id = ?1",
                [&doubtful],
            )
            .map_err(map_db)
        })
        .unwrap();
        for longest in [year_2026(&db).longest_session, recent(&db).longest_session] {
            assert_eq!(longest.map(|each| each.id), Some(other.clone()));
        }
        assert_eq!(
            year_2026(&db).longest_by_game.get(&one),
            Some(&(30 * MINUTE))
        );
    }

    #[test]
    fn failing_chain_never_longest() {
        let db = database();
        let one = game(&db, "One");
        let changed = played(&db, &one, "2026-09-28T18:00:00Z", 90);
        let other = played(&db, &one, "2026-09-29T18:00:00Z", 30);
        // Lengthened outside Vaultime, so its row no longer matches its chain,
        // and read first after a start, before any check of it.
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET runtime_ms = runtime_ms + 1 WHERE id = ?1",
                [&changed],
            )
            .map_err(map_db)
        })
        .unwrap();
        integrity::forget_checks();
        for longest in [year_2026(&db).longest_session, recent(&db).longest_session] {
            assert_eq!(longest.map(|each| each.id), Some(other.clone()));
        }
        assert_eq!(
            year_2026(&db).longest_by_game.get(&one),
            Some(&(30 * MINUTE))
        );
    }

    #[test]
    fn longest_waits_until_settled() {
        use crate::integrity::ledger;
        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let one = game(&db, "One");
        // Open on the laptop, and running here for an hour, so both may grow.
        left_open_on_laptop(&db, &one, "2026-09-28T18:00:00Z", 45);
        let live = LiveSessions::default();
        running_here(&db, &live, &one, "2026-09-29T18:00:00Z", 60);
        let ended = played(&db, &one, "2026-09-27T18:00:00Z", 30);
        let now = utc("2026-09-29T19:00:00Z").timestamp_millis();
        let today = date("2026-09-29");
        let year = year_play(&db, &live, &Berlin, 2026, today, now).unwrap();
        let recent = recent_play(&db, &live, &Berlin, 7, today, now).unwrap();
        let month = month_play(&db, &live, &Berlin, (2026, 9), today, now).unwrap();
        for longest in [
            year.longest_session,
            recent.longest_session,
            month.play.longest_session,
        ] {
            assert_eq!(longest.map(|each| each.id), Some(ended.clone()));
        }
        assert_eq!(year.longest_by_game.get(&one), Some(&(30 * MINUTE)));
        assert_eq!(year.sessions_count, 3);
        ledger::act_as(None);
    }

    #[test]
    fn today_counts_after_midnight_only() {
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        // 22:00 to 02:00 in Berlin, a match beside the client until 23:00.
        played(&db, &client, "2026-10-01T20:00:00Z", 240);
        played(&db, &match_game, "2026-10-01T20:00:00Z", 60);
        played(&db, &match_game, "2026-09-01T18:00:00Z", 60);
        let now = utc("2026-10-02T10:00:00Z").timestamp_millis();
        let today = today_of(&Berlin, now);
        assert_eq!(today, date("2026-10-02"));
        assert_eq!(
            db.with_conn(|conn| played_on(conn, &LiveSessions::default(), &Berlin, today, now))
                .unwrap(),
            120 * MINUTE
        );
    }

    /// `month` of 2026 in Berlin as of `now`.
    fn month_at(db: &Database, live: &LiveSessions, month: u32, now: &str) -> MonthPlay {
        let now = utc(now).timestamp_millis();
        month_play(
            db,
            live,
            &Berlin,
            (2026, month),
            today_of(&Berlin, now),
            now,
        )
        .unwrap()
    }

    /// `month` of 2026 as of Thursday 3 December, 20:30 in Berlin.
    fn month_of(db: &Database, month: u32) -> MonthPlay {
        month_at(db, &LiveSessions::default(), month, "2026-12-03T19:30:00Z")
    }

    fn first_play(game_id: &str, at: &str) -> FirstPlay {
        FirstPlay {
            game_id: game_id.into(),
            at: at.into(),
        }
    }

    #[test]
    fn month_splits_play_at_midnight() {
        let db = database();
        let one = game(&db, "One");
        // 23:00 on 30 November to 02:00 on 1 December in Berlin.
        let night = played(&db, &one, "2026-11-30T22:00:00Z", 180);
        let (november, december) = (month_of(&db, 11), month_of(&db, 12));
        assert_eq!(minutes(&november.play.periods), [("2026-11", 60, 60, 0)]);
        assert_eq!(minutes(&december.play.periods), [("2026-12", 120, 120, 0)]);
        assert_eq!(
            (november.play.days_played, december.play.days_played),
            (1, 1)
        );
        // The session counts in the month it started.
        assert_eq!(november.play.sessions_count, 1);
        assert_eq!(
            november.play.longest_session.map(|each| each.id),
            Some(night)
        );
        assert_eq!(december.play.sessions_count, 0);
        assert!(december.play.longest_session.is_none());
    }

    #[test]
    fn month_longest_skips_suspicious() {
        let db = database();
        let one = game(&db, "One");
        let doubtful = played(&db, &one, "2026-11-10T18:00:00Z", 240);
        played(&db, &one, "2026-11-12T18:00:00Z", 60);
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET integrity_status = 'suspicious' WHERE id = ?1",
                [&doubtful],
            )
            .map_err(map_db)
        })
        .unwrap();
        // Open on the laptop, so it counts up to its last event there but
        // may still grow.
        left_open_on_laptop(&db, &one, "2026-11-14T18:00:00Z", 90);
        let november = month_of(&db, 11);
        let longest = november.play.longest_session.unwrap();
        assert_eq!(longest.counted_runtime_ms, 60 * MINUTE);
        // The Suspicious session still counts its time.
        assert_eq!(november.play.played_ms, 390 * MINUTE);
    }

    #[test]
    fn month_refuses_outside_year() {
        let db = database();
        let now = utc("2026-12-03T19:30:00Z").timestamp_millis();
        for month in [0, 13] {
            let read = month_play(
                &db,
                &LiveSessions::default(),
                &Berlin,
                (2026, month),
                date("2026-12-03"),
                now,
            );
            assert!(matches!(read, Err(VaultimeError::Invalid(_))), "{month}");
        }
    }

    #[test]
    fn new_games_first_played_in_month() {
        let db = database();
        let (old, fresh, later) = (game(&db, "Old"), game(&db, "Fresh"), game(&db, "Later"));
        played(&db, &old, "2026-10-20T18:00:00Z", 60);
        played(&db, &old, "2026-11-02T18:00:00Z", 60);
        played(&db, &later, "2026-11-21T18:00:00Z", 30);
        played(&db, &fresh, "2026-11-10T18:00:00Z", 45);
        played(&db, &fresh, "2026-11-12T18:00:00Z", 45);
        played(&db, &fresh, "2026-12-02T18:00:00Z", 30);
        let november = month_of(&db, 11);
        assert_eq!(
            november.new_games,
            [
                first_play(&fresh, "2026-11-10T18:00:00.000Z"),
                first_play(&later, "2026-11-21T18:00:00.000Z")
            ]
        );
        // The history began in October.
        assert_eq!(november.began_on, None);
        assert_eq!(month_of(&db, 10).began_on.as_deref(), Some("2026-10-20"));
        // Played again later, it is new only in the month it began.
        assert!(month_of(&db, 12).new_games.is_empty());
    }

    #[test]
    fn linked_install_counts_as_target() {
        let db = database();
        let (steam, gog) = (game(&db, "Steam"), game(&db, "GOG"));
        let (fresh, fresh_gog) = (game(&db, "Fresh"), game(&db, "Fresh GOG"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        games::link_game(&db, &fresh_gog, Some(&fresh)).unwrap();
        played(&db, &steam, "2026-10-20T18:00:00Z", 60);
        // A GOG install of the game played in October, first run now.
        played(&db, &gog, "2026-11-05T18:00:00Z", 90);
        // A new game first played through its GOG install.
        played(&db, &fresh_gog, "2026-11-08T18:00:00Z", 30);
        played(&db, &fresh, "2026-11-15T18:00:00Z", 30);
        let november = month_of(&db, 11);
        assert_eq!(
            november.new_games,
            [first_play(&fresh, "2026-11-08T18:00:00.000Z")]
        );
        assert_eq!(november.play.top_game.map(|top| top.game_id), Some(steam));
    }

    #[test]
    fn earlier_playtime_never_new() {
        use crate::db::models::EarlierPlaytime;
        use crate::db::repo::earlier_playtime;
        let db = database();
        let (old, imported, unplayed) = (
            game(&db, "Old"),
            game(&db, "Imported"),
            game(&db, "Unplayed"),
        );
        played(&db, &old, "2026-10-20T18:00:00Z", 60);
        played(&db, &imported, "2026-11-05T18:00:00Z", 60);
        played(&db, &unplayed, "2026-11-06T18:00:00Z", 60);
        let entry = |game_id: &str, launcher_minutes: i64| EarlierPlaytime {
            game_id: game_id.into(),
            source: "gog".into(),
            launcher_minutes,
            tracked_before_ms: 0,
            earlier_ms: 0,
            last_played_at: None,
            imported_at: "2026-11-01T10:00:00.000Z".into(),
        };
        // An import without minutes holds no play from before Vaultime.
        earlier_playtime::replace_earlier_playtime(
            &db,
            &[entry(&imported, 300), entry(&unplayed, 0)],
        )
        .unwrap();
        let new_games: Vec<String> = month_of(&db, 11)
            .new_games
            .into_iter()
            .map(|first| first.game_id)
            .collect();
        assert_eq!(new_games, [unplayed]);
    }

    #[test]
    fn seconds_from_before_still_new() {
        use crate::db::models::EarlierPlaytime;
        use crate::db::repo::earlier_playtime;
        let db = database();
        let (old, fresh) = (game(&db, "Old"), game(&db, "Fresh"));
        played(&db, &old, "2026-10-20T18:00:00Z", 60);
        played(&db, &fresh, "2026-11-05T18:00:00Z", 60);
        // A launcher's whole minute of which Vaultime tracked all but 5 s.
        earlier_playtime::replace_earlier_playtime(
            &db,
            &[EarlierPlaytime {
                game_id: fresh.clone(),
                source: "gog".into(),
                launcher_minutes: 1,
                tracked_before_ms: 55_000,
                earlier_ms: 0,
                last_played_at: None,
                imported_at: "2026-11-01T10:00:00.000Z".into(),
            }],
        )
        .unwrap();
        assert_eq!(
            month_of(&db, 11).new_games,
            [first_play(&fresh, "2026-11-05T18:00:00.000Z")]
        );
    }

    #[test]
    fn first_month_has_no_new_games() {
        let db = database();
        let (one, two, three) = (game(&db, "One"), game(&db, "Two"), game(&db, "Three"));
        played(&db, &one, "2026-11-19T18:00:00Z", 60);
        played(&db, &two, "2026-11-25T18:00:00Z", 60);
        played(&db, &three, "2026-12-02T18:00:00Z", 30);
        let november = month_of(&db, 11);
        assert!(november.new_games.is_empty());
        assert_eq!(november.began_on.as_deref(), Some("2026-11-19"));
        // The next month has November before it.
        assert_eq!(
            month_of(&db, 12).new_games,
            [first_play(&three, "2026-12-02T18:00:00.000Z")]
        );
        assert_eq!(month_of(&db, 12).began_on, None);
        let empty = month_of(&database(), 11);
        assert_eq!((empty.new_games.len(), empty.began_on), (0, None));
    }

    #[test]
    fn top_game_hours_by_hour() {
        let db = database();
        let (top, copy, other) = (game(&db, "Top"), game(&db, "Top GOG"), game(&db, "Other"));
        games::link_game(&db, &copy, Some(&top)).unwrap();
        // 19:00 to 21:00 in Berlin on two Mondays, and 23:30 to 00:30 once.
        played(&db, &top, "2026-11-02T18:00:00Z", 120);
        played(&db, &top, "2026-11-09T18:00:00Z", 120);
        played(&db, &top, "2026-11-14T22:30:00Z", 60);
        // Its linked install at 11:00, and another game in the morning.
        played(&db, &copy, "2026-11-20T10:00:00Z", 30);
        played(&db, &other, "2026-11-03T07:00:00Z", 60);
        let november = month_of(&db, 11);
        assert_eq!(november.play.split[0].game_id, top);
        let hours: Vec<i64> = november
            .top_game_hours
            .iter()
            .map(|ms| ms / MINUTE)
            .collect();
        assert_eq!(hours.len(), 24);
        assert_eq!(
            (
                hours[0], hours[8], hours[11], hours[19], hours[20], hours[23]
            ),
            (30, 0, 30, 120, 120, 30)
        );
        assert_eq!(hours.iter().sum::<i64>(), 330);
        assert!(month_of(&db, 9).top_game_hours.is_empty());
    }

    #[test]
    fn trim_moves_month_total() {
        use crate::db::repo::corrections;
        let db = database();
        let one = game(&db, "One");
        // 23:00 on 30 November to 02:00 on 1 December in Berlin, left running.
        let night = played(&db, &one, "2026-11-30T22:00:00Z", 180);
        played(&db, &one, "2026-11-02T18:00:00Z", 30);
        corrections::trim_session(&db, &night, "2026-11-30T22:40:00.000Z", "Fell asleep").unwrap();
        let (november, december) = (month_of(&db, 11), month_of(&db, 12));
        assert_eq!(november.play.played_ms, 70 * MINUTE);
        assert_eq!(december.play.played_ms, 0);
        let longest = november.play.longest_session.unwrap();
        assert_eq!(
            (longest.id, longest.counted_runtime_ms),
            (night, 40 * MINUTE)
        );
    }

    #[test]
    fn running_session_counts_this_month() {
        use crate::integrity::ledger;
        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (old, fresh) = (game(&db, "Old"), game(&db, "Fresh"));
        played(&db, &old, "2026-11-20T18:00:00Z", 60);
        let running = crate::db::repo::sessions::create_session_at(
            &db,
            &fresh,
            "device",
            utc("2026-12-03T18:00:00Z"),
        )
        .unwrap();
        let live = LiveSessions::default();
        live.update(
            &running.id,
            crate::tracking::live::LiveCounters {
                runtime_ms: 30 * MINUTE,
                active_ms: 30 * MINUTE,
                idle_ms: 0,
            },
            utc("2026-12-03T18:30:00Z"),
        );
        let december = month_at(&db, &live, 12, "2026-12-03T18:30:00Z");
        assert_eq!(december.play.played_ms, 30 * MINUTE);
        assert_eq!(
            (december.play.sessions_count, december.play.current_streak),
            (1, 1)
        );
        assert_eq!(
            december.new_games,
            [first_play(&fresh, "2026-12-03T18:00:00.000Z")]
        );
        assert_eq!(december.top_game_hours[19], 30 * MINUTE);
        ledger::act_as(None);
    }

    /// A session of `game_id` the tracker here runs since `start`, with `minutes` of it counted, all active.
    fn running_here(db: &Database, live: &LiveSessions, game_id: &str, start: &str, minutes: i64) {
        let running =
            crate::db::repo::sessions::create_session_at(db, game_id, "device", utc(start))
                .unwrap();
        live.update(
            &running.id,
            crate::tracking::live::LiveCounters {
                runtime_ms: minutes * MINUTE,
                active_ms: minutes * MINUTE,
                idle_ms: 0,
            },
            utc(start) + TimeDelta::minutes(minutes),
        );
    }

    #[test]
    fn running_since_last_month_not_new() {
        use crate::integrity::ledger;
        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (old, night) = (game(&db, "Old"), game(&db, "Night"));
        played(&db, &old, "2026-10-20T18:00:00Z", 60);
        // Running here since 23:00 on 30 November in Berlin, and nowhere else.
        let live = LiveSessions::default();
        running_here(&db, &live, &night, "2026-11-30T22:00:00Z", 120);
        let now = "2026-12-01T00:00:00Z";
        let december = month_at(&db, &live, 12, now);
        assert_eq!(december.play.played_ms, 60 * MINUTE);
        assert!(december.new_games.is_empty());
        assert_eq!(
            month_at(&db, &live, 11, now).new_games,
            [first_play(&night, "2026-11-30T22:00:00.000Z")]
        );
        ledger::act_as(None);
    }

    #[test]
    fn history_begins_with_running() {
        use crate::integrity::ledger;
        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let (night, fresh) = (game(&db, "Night"), game(&db, "Fresh"));
        // No stored play before December, so the first play of all is read,
        // which is the start of the session running here.
        let live = LiveSessions::default();
        running_here(&db, &live, &night, "2026-11-30T22:00:00Z", 240);
        played(&db, &fresh, "2026-12-01T00:30:00Z", 30);
        let now = "2026-12-01T02:00:00Z";
        let december = month_at(&db, &live, 12, now);
        assert_eq!(december.began_on, None);
        assert_eq!(
            december.new_games,
            [first_play(&fresh, "2026-12-01T00:30:00.000Z")]
        );
        let november = month_at(&db, &live, 11, now);
        assert_eq!(november.began_on.as_deref(), Some("2026-11-30"));
        assert!(november.new_games.is_empty());
        ledger::act_as(None);
    }

    #[test]
    fn late_start_counts_in_month() {
        let db = database();
        let (old, late) = (game(&db, "Old"), game(&db, "Late"));
        played(&db, &old, "2026-10-20T18:00:00Z", 60);
        // Started at 23:50 on 30 November in Berlin, asleep until 00:10, then an hour of play.
        let session = recorded(
            &db,
            &late,
            "device",
            "2026-11-30T22:50:00Z",
            &[Mark::Gap(20), Mark::Check(80, 60, 60)],
        );
        let (november, december) = (month_of(&db, 11), month_of(&db, 12));
        assert_eq!(
            (november.play.played_ms, december.play.played_ms),
            (0, 60 * MINUTE)
        );
        assert_eq!(december.play.days_played, 1);
        // The session and its line belong to the day it started, so the game joined the journal in November.
        assert_eq!(
            november.play.longest_session.map(|each| each.id),
            Some(session)
        );
        assert_eq!(
            november.new_games,
            [first_play(&late, "2026-11-30T22:50:00.000Z")]
        );
        assert!(december.new_games.is_empty());
    }

    #[test]
    fn other_device_play_not_new() {
        use crate::playtime::testing::running;
        let db = database();
        let (old, merged, open) = (game(&db, "Old"), game(&db, "Merged"), game(&db, "Open"));
        played(&db, &old, "2026-10-20T18:00:00Z", 60);
        // Merged from the laptop: one finished across midnight into December, one still open there.
        recorded(
            &db,
            &merged,
            "laptop",
            "2026-11-30T22:00:00Z",
            &[Mark::Check(180, 180, 180)],
        );
        running(
            &db,
            &open,
            "laptop",
            "2026-11-30T21:00:00Z",
            &[Mark::Check(240, 240, 240)],
        );
        let december = month_of(&db, 12);
        assert!(december.play.played_ms > 0);
        assert!(december.new_games.is_empty());
        let new_in_november: Vec<String> = month_of(&db, 11)
            .new_games
            .into_iter()
            .map(|first| first.game_id)
            .collect();
        assert_eq!(new_in_november, [open, merged]);
    }

    #[test]
    fn hidden_top_game_stays_top() {
        use crate::db::models::UpdateGame;
        let db = database();
        let (old, secret, other) = (game(&db, "Old"), game(&db, "Secret"), game(&db, "Other"));
        played(&db, &old, "2026-10-20T18:00:00Z", 60);
        // 19:00 to 21:00 in Berlin.
        played(&db, &secret, "2026-11-10T18:00:00Z", 120);
        played(&db, &other, "2026-11-11T18:00:00Z", 30);
        let hide = UpdateGame {
            title: None,
            executable_path: None,
            install_folder: None,
            launcher_source: None,
            is_hidden: Some(true),
        };
        games::update_game(&db, &secret, &hide).unwrap();
        // The core counts and marks it, the pages leave its name out.
        let november = month_of(&db, 11);
        let top = november.play.top_game.unwrap();
        assert_eq!((top.game_id.as_str(), top.hidden), (secret.as_str(), true));
        assert_eq!(november.top_game_hours[19], 60 * MINUTE);
        let new_games: Vec<String> = november
            .new_games
            .into_iter()
            .map(|first| first.game_id)
            .collect();
        assert_eq!(new_games, [secret, other]);
    }

    #[test]
    fn month_starts_after_skipped_midnight() {
        use chrono_tz::America::Asuncion;
        let db = database();
        let (one, two) = (game(&db, "One"), game(&db, "Two"));
        // Asuncion's clocks jumped from midnight to 01:00 on 1 October 2023.
        // 23:30 on 30 September to 01:30 on 1 October, an hour on the clock.
        played(&db, &one, "2023-10-01T03:30:00Z", 60);
        // 02:00 to 02:20 on 1 October, after the first.
        played(&db, &two, "2023-10-01T05:00:00Z", 20);
        let now = utc("2023-10-05T12:00:00Z").timestamp_millis();
        let month = |month| {
            month_play(
                &db,
                &LiveSessions::default(),
                &Asuncion,
                (2023, month),
                date("2023-10-05"),
                now,
            )
            .unwrap()
        };
        let (september, october) = (month(9), month(10));
        assert_eq!(minutes(&september.play.periods), [("2023-09", 30, 30, 0)]);
        assert_eq!(minutes(&october.play.periods), [("2023-10", 50, 50, 0)]);
        assert_eq!(september.began_on.as_deref(), Some("2023-09-30"));
        assert_eq!(october.began_on, None);
        assert_eq!(
            october.new_games,
            [first_play(&two, "2023-10-01T05:00:00.000Z")]
        );
    }
}
