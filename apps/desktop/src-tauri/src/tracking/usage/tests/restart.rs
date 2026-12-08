// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads around a phone clock set by hand and a restart, which the phone
//! notes in its clock log. Android moves its whole stored history by every
//! set and by nothing at a restart.

use super::*;

const BOOT: i64 = 4;
const DAY: i64 = 24 * 60;

/// One start of the phone, in minutes from 20:00 of real time.
struct Start {
    boot: i64,
    /// When it began.
    began: i64,
    /// Its clock less the time since it began, at its beginning and now.
    first: i64,
    last: i64,
}

/// A phone whose clock a test sets and which it restarts, with the clock log
/// the phone writes meanwhile. Times are minutes from 20:00 of real time.
struct Phone {
    starts: Vec<Start>,
    log: Vec<String>,
    /// Whether Vaultime is stopped, so the phone notes nothing.
    stopped: bool,
}

impl Phone {
    /// Started a day before 20:00 with its clock right.
    fn new() -> Self {
        let mut phone = Self {
            starts: Vec::new(),
            log: Vec::new(),
            stopped: false,
        };
        phone.begin(BOOT, -DAY, -DAY);
        phone
    }

    fn begin(&mut self, boot: i64, began: i64, started: i64) {
        self.starts.push(Start {
            boot,
            began,
            first: started,
            last: started,
        });
        self.note("start", began);
    }

    fn current(&self) -> &Start {
        self.starts.last().unwrap()
    }

    fn note(&mut self, name: &str, minutes: i64) {
        if self.stopped {
            return;
        }
        let start = self.current();
        let line = format!(
            "{name} {} {} {} .",
            start.boot,
            at(start.last),
            (minutes - start.began) * MINUTE
        );
        self.log.push(line);
    }

    /// Vaultime force stopped, so Android tells it nothing.
    fn stop(&mut self) {
        self.stopped = true;
    }

    /// Vaultime opened again at `minutes`, which notes the clock: as seen
    /// in a start the log has no line of, else as after a stop.
    fn open(&mut self, minutes: i64) {
        self.stopped = false;
        let boot = self.current().boot;
        let prefix = format!(" {boot} ");
        let seen = self.log.iter().any(|line| line.contains(&prefix));
        self.note(if seen { "stopped" } else { "seen" }, minutes);
    }

    /// Its clock set `by` minutes with the note of it failing, as on a full
    /// disk, which removes the log.
    fn set_failing(&mut self, by: i64) {
        self.starts.last_mut().unwrap().last += by;
        self.log.clear();
    }

    /// Its clock set `by` minutes at `minutes`.
    fn set(&mut self, minutes: i64, by: i64) {
        self.starts.last_mut().unwrap().last += by;
        self.note("set", minutes);
    }

    /// Started again at `minutes`, its clock going on as it showed.
    fn restart(&mut self, minutes: i64) {
        let start = self.current();
        let started = start.last + minutes - start.began;
        let boot = start.boot + 1;
        self.begin(boot, minutes, started);
    }

    /// Started again at `minutes` without the phone counting it, as some
    /// phones do, its clock going on as it showed.
    fn restart_uncounted(&mut self, minutes: i64) {
        let start = self.current();
        let started = start.last + minutes - start.began;
        let boot = start.boot;
        self.begin(boot, minutes, started);
    }

    /// Where Android lists now what happened at `minutes`: moved by every
    /// set since, in its start and the later ones.
    fn listed(&self, minutes: i64) -> i64 {
        let index = self
            .starts
            .iter()
            .rposition(|start| start.began <= minutes)
            .unwrap();
        let later: i64 = self.starts[index + 1..]
            .iter()
            .map(|start| start.last - start.first)
            .sum();
        let start = &self.starts[index];
        minutes - start.began + start.last + later
    }

    fn at(&self, minutes: i64) -> i64 {
        at(self.listed(minutes))
    }

    /// The phone's own events of its restarts, a minute before each start.
    fn restarts(&self) -> Vec<RawUsageEvent> {
        self.starts[1..]
            .iter()
            .flat_map(|start| {
                [
                    shutdown(self.at(start.began - 1)),
                    startup(self.at(start.began)),
                ]
            })
            .collect()
    }

    fn clock(&self) -> PhoneClock {
        let start = self.current();
        PhoneClock {
            boot: start.boot,
            started_ms: at(start.last),
        }
    }

    /// A read at `minutes` of the history `events` gives.
    fn read(
        &self,
        db: &Database,
        events: impl Fn(&Self) -> Vec<RawUsageEvent>,
        minutes: i64,
    ) -> UsageRead {
        self.read_with(db, None, events, minutes)
    }

    /// The same with the usage journal in `journal` before what Android
    /// still holds, as a phone reads both.
    fn read_with(
        &self,
        db: &Database,
        journal: Option<&std::path::Path>,
        events: impl Fn(&Self) -> Vec<RawUsageEvent>,
        minutes: i64,
    ) -> UsageRead {
        let log = ClockLog::parse(&self.log.join("\n"));
        let now = self.at(minutes);
        let start = read_start(db, Some(self.clock()), &log, now).unwrap();
        let mut history = events(self);
        history.extend(self.restarts());
        if let Some(dir) = journal {
            history = super::super::journal::read_before(
                dir,
                (start.fetch_from_ms(), now),
                history,
                |copied_in| start.known_moved_since(copied_in),
            );
        }
        read(db, PHONE, start, Some(self.clock()), &history, now).unwrap()
    }

    /// The daily copy of the history `events` gives, now, into the journal
    /// in `dir`, each line with the clock it was copied in, or without one
    /// as an older Vaultime copied it.
    fn copy(
        &self,
        dir: &std::path::Path,
        events: impl Fn(&Self) -> Vec<RawUsageEvent>,
        with_clock: bool,
    ) {
        let lines: Vec<String> = events(self)
            .into_iter()
            .map(|event| RawUsageEvent {
                copied_in: with_clock.then(|| self.clock()),
                ..event
            })
            .map(|event| serde_json::to_string(&event).unwrap())
            .collect();
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("2026-11-29.jsonl"), lines.join("\n")).unwrap();
    }
}

/// Whether one of `session_id`'s events says its times are a guess.
fn guessed(db: &Database, session_id: &str) -> bool {
    let events = db
        .with_conn(|conn| crate::integrity::load_session_events(conn, session_id))
        .unwrap();
    events.iter().any(|event| {
        serde_json::from_str::<serde_json::Value>(&event.payload_json).unwrap()["clock_guessed"]
            == true
    })
}

/// That `read` names no guessed play and no session holds guessed times.
fn assert_followed(db: &Database, read: &UsageRead) {
    assert_eq!(read.clock_guess, None);
    for session in all_sessions(db) {
        assert!(!guessed(db, &session.id), "{session:?}");
    }
}

fn starts(db: &Database) -> Vec<String> {
    all_sessions(db)
        .into_iter()
        .map(|session| session.started_at_wall)
        .collect()
}

/// Played from 20:00 to 20:30.
fn evening(phone: &Phone) -> Vec<RawUsageEvent> {
    vec![resumed(phone.at(0), GAME), paused(phone.at(30), GAME)]
}

/// Played from 20:00 to 20:30 and again from 20:34 or 20:33 to 20:50.
fn twice(phone: &Phone, again: i64) -> Vec<RawUsageEvent> {
    let mut history = evening(phone);
    history.extend([resumed(phone.at(again), GAME), paused(phone.at(50), GAME)]);
    history
}

/// What the start of `session_id` notes.
fn start_of(db: &Database, session_id: &str) -> serde_json::Value {
    let events = db
        .with_conn(|conn| crate::integrity::load_session_events(conn, session_id))
        .unwrap();
    serde_json::from_str(&events[0].payload_json).unwrap()
}

/// Where `session_id` starts and ends and how long it counts.
fn bounds(session: &crate::db::models::Session) -> (String, Option<String>, i64) {
    (
        session.started_at_wall.clone(),
        session.ended_at_wall.clone(),
        session.runtime_ms,
    )
}

/// Where `session_id`'s time lies, as play spans.
fn spans(db: &Database, session_id: &str) -> Vec<(i64, i64)> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT span_start, span_end FROM play_spans WHERE session_id = ?1 ORDER BY rowid",
        )?;
        let rows = stmt
            .query_map([session_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .unwrap()
}

#[test]
fn stopped_phone_names_guessed_play() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);

    // Vaultime stopped, a day ahead at 20:50, started again at 21:00 and
    // opened at 21:10. The evening comes again a day later, which the read
    // cannot tell from new play, so it writes it, notes the guess and says
    // where.
    phone.stop();
    phone.set(50, DAY);
    phone.restart(60);
    phone.open(70);
    let read = phone.read(&db, evening, 90);
    assert_eq!(read.sessions, 1);
    let named = ClockGuess::of([(at(DAY), at(DAY + 30))]);
    assert_eq!(read.clock_guess.as_ref(), Some(&named));
    let [first, copy] = all_sessions(&db).try_into().unwrap();
    assert_eq!(copy.started_at_wall, wall(DAY));
    assert!(guessed(&db, &copy.id) && !guessed(&db, &first.id));

    // The line stays until the player hides it, and hiding the line for
    // other days than it names now keeps it.
    assert_eq!(
        phone.read(&db, evening, 100).clock_guess.as_ref(),
        Some(&named)
    );
    let other = ClockGuess::of([(at(0), at(30))]);
    assert_eq!(hide_clock_guess(&db, other).unwrap().as_ref(), Some(&named));

    // The same once more, two days on, is named apart from it.
    phone.stop();
    phone.set(120, DAY);
    phone.restart(130);
    phone.open(140);
    let read = phone.read(&db, evening, 160);
    assert_eq!(read.sessions, 1);
    let both = ClockGuess::of([(at(DAY), at(DAY + 30)), (at(2 * DAY), at(2 * DAY + 30))]);
    assert_eq!(both.plays.len(), 2);
    assert_eq!(read.clock_guess.as_ref(), Some(&both));
    assert_eq!(hide_clock_guess(&db, both).unwrap(), None);
    assert_eq!(phone.read(&db, evening, 170).clock_guess, None);
}

#[test]
fn unseen_sets_flag_their_play() {
    let (db, _) = phone_with(&[GAME, PUZZLE]);
    let mut phone = Phone::new();
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);

    // Vaultime stopped, an hour ahead at 20:50, the puzzle from 21:00 to
    // 21:10, back by an hour at 21:15 and opened at 21:20. Nothing tells
    // when the clock was set, so the puzzle keeps the times Android lists.
    phone.stop();
    phone.set(50, 60);
    phone.set(75, -60);
    phone.open(80);
    let later = |phone: &Phone| {
        let mut history = evening(phone);
        history.extend([resumed(phone.at(60), PUZZLE), paused(phone.at(70), PUZZLE)]);
        history
    };
    let read = phone.read(&db, later, 90);
    assert_eq!(read.sessions, 1);
    assert_eq!(read.clock_guess, Some(ClockGuess::of([(at(60), at(70))])));
    let puzzle = &all_sessions(&db)[1];
    assert_eq!(puzzle.started_at_wall, wall(60));
    assert!(guessed(&db, &puzzle.id));
}

#[test]
fn first_read_names_no_guess() {
    let (db, _) = phone_with(&[GAME]);
    // Vaultime installed and opened at 20:40, so its log begins then.
    let mut phone = Phone::new();
    phone.log.clear();
    phone.open(40);
    let read = phone.read(&db, evening, 45);
    assert_eq!((read.sessions, read.clock_guess), (1, None));
}

/// The puzzle from 20:50 to 21:20.
fn puzzle(phone: &Phone) -> Vec<RawUsageEvent> {
    vec![resumed(phone.at(50), PUZZLE), paused(phone.at(80), PUZZLE)]
}

#[test]
fn journal_copy_follows_restart() {
    let (db, _) = phone_with(&[GAME, PUZZLE]);
    let journal = crate::test_support::scratch("journal-restart");
    let mut phone = Phone::new();
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);

    // The puzzle, copied at 21:30, a day ahead at 21:40 and a restart at
    // 21:50. Android lost the puzzle by the next read, which takes it from
    // the copy, moved as Android moved the rest.
    phone.copy(&journal, puzzle, true);
    phone.set(100, DAY);
    phone.restart(110);
    let read = phone.read_with(&db, Some(&journal), |_| Vec::new(), 120);
    assert_eq!((read.sessions, read.clock_guess), (1, None));
    let puzzle = &all_sessions(&db)[1];
    assert_eq!(puzzle.started_at_wall, wall(50));
    assert!(!guessed(&db, &puzzle.id));
    assert_eq!(place_of(&db, &puzzle.id), Some((BOOT, (DAY + 50) * MINUTE)));
}

#[test]
fn old_journal_line_is_guessed() {
    let (db, _) = phone_with(&[GAME, PUZZLE]);
    let journal = crate::test_support::scratch("journal-old");
    let mut phone = Phone::new();
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);

    // A copy of an older Vaultime names no clock, so nothing tells how far
    // Android moved it since.
    phone.copy(&journal, puzzle, false);
    phone.restart(110);
    let read = phone.read_with(&db, Some(&journal), |_| Vec::new(), 120);
    assert_eq!(read.sessions, 1);
    assert_eq!(read.clock_guess, Some(ClockGuess::of([(at(50), at(80))])));
    // Nor where it lies on the phone's timeline.
    let puzzle = &all_sessions(&db)[1];
    assert!(guessed(&db, &puzzle.id));
    assert_eq!(place_of(&db, &puzzle.id), None);
}

#[test]
fn fresh_install_names_earlier_start() {
    let (db, _) = phone_with(&[GAME]);
    // Played from 20:00 to 20:30, started again at 20:40, played from 20:45
    // to 20:48, and Vaultime installed and opened at 20:50, so its log
    // begins then. The evening lies in a start it has no line of.
    let mut phone = Phone::new();
    phone.restart(40);
    phone.log.clear();
    phone.open(50);
    let later = |phone: &Phone| {
        let mut history = evening(phone);
        history.extend([resumed(phone.at(45), GAME), paused(phone.at(48), GAME)]);
        history
    };
    let read = phone.read(&db, later, 60);
    assert_eq!(read.sessions, 2);
    assert_eq!(read.clock_guess, Some(ClockGuess::of([(at(0), at(30))])));
    let [earlier, current] = all_sessions(&db).try_into().unwrap();
    assert!(guessed(&db, &earlier.id) && place_of(&db, &earlier.id).is_none());
    assert!(!guessed(&db, &current.id) && place_of(&db, &current.id).is_some());
}

#[test]
fn read_keeps_line_of_clock() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // Vaultime first looked at the clock at 19:50.
    phone.log.clear();
    phone.open(-10);
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);

    // A read at 20:50 takes the time, the clock is set an hour ahead, and
    // the read finds the new clock and the phone's line of the set.
    let now = phone.at(50);
    phone.set(50, 60);
    let log = ClockLog::parse(&phone.log.join("\n"));
    let start = read_start(&db, Some(phone.clock()), &log, now).unwrap();
    read(
        &db,
        PHONE,
        start,
        Some(phone.clock()),
        &evening(&phone),
        now,
    )
    .unwrap();
    let kept = || db.with_conn(super::clock::stored_in).unwrap().unwrap();
    assert_eq!(kept().since_boot_ms, Some((DAY + 50) * MINUTE));
    assert_eq!(phone.read(&db, evening, 70).clock_guess, None);

    // One that finds no line of its clock keeps a time before every line.
    let start = read_start(&db, Some(phone.clock()), &NO_LOG, phone.at(80)).unwrap();
    read(&db, PHONE, start, Some(phone.clock()), &[], phone.at(80)).unwrap();
    assert_eq!(kept().since_boot_ms, Some(super::clock::UNNOTED_MS));
}

#[test]
fn failed_note_breaks_follow() {
    let (db, _) = phone_with(&[GAME, PUZZLE]);
    let mut phone = Phone::new();
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);

    // A day ahead at 20:50 with its note failing, the puzzle from 20:52 to
    // 20:58, back at 21:00, which begins the log anew with the clock the
    // last read kept, and read at 21:10. That line came after the read, so
    // nothing tells where the puzzle was played.
    phone.set_failing(DAY);
    phone.set(60, -DAY);
    let later = |phone: &Phone| {
        let mut history = evening(phone);
        history.extend([resumed(phone.at(52), PUZZLE), paused(phone.at(58), PUZZLE)]);
        history
    };
    let read = phone.read(&db, later, 70);
    assert_eq!(read.sessions, 1);
    assert_eq!(read.clock_guess, Some(ClockGuess::of([(at(52), at(58))])));
    assert!(guessed(&db, &all_sessions(&db)[1].id));
}

#[test]
fn unread_play_keeps_shown_times() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // A day ahead at 20:40, after the evening, and read at 21:00.
    phone.set(40, DAY);
    let read = phone.read(&db, evening, 60);
    assert_eq!(read.sessions, 1);
    assert_followed(&db, &read);
    let [session] = all_sessions(&db).try_into().unwrap();
    assert_eq!(session.started_at_wall, wall(0));
    assert_eq!(session.ended_at_wall.as_deref(), Some(wall(30).as_str()));
    assert_sound(&db, &session);
}

#[test]
fn skipped_play_keeps_skipped_day() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // A day ahead at 19:00, so the clock shows the evening a day later,
    // back at 20:40 and read at 21:00.
    phone.set(-60, DAY);
    phone.set(40, -DAY);
    assert_eq!(phone.read(&db, evening, 60).sessions, 1);
    let [session] = all_sessions(&db).try_into().unwrap();
    assert_eq!(session.started_at_wall, wall(DAY));
    assert_eq!(
        session.ended_at_wall.as_deref(),
        Some(wall(DAY + 30).as_str())
    );
}

#[test]
fn set_between_stretches_splits() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // A day ahead at 20:32, between the two stretches, read at 21:10.
    phone.set(32, DAY);
    let read = phone.read(&db, |phone| twice(phone, 34), 70);
    assert_eq!(read.sessions, 2);
    assert_followed(&db, &read);
    let [before, after] = all_sessions(&db).try_into().unwrap();
    assert_eq!(bounds(&before), (wall(0), Some(wall(30)), 30 * MINUTE));
    assert_eq!(
        bounds(&after),
        (wall(DAY + 34), Some(wall(DAY + 50)), 16 * MINUTE)
    );
    let started = start_of(&db, &after.id);
    assert_eq!(started["clock_set_ms"], DAY * MINUTE);
    assert_eq!(started["read_clock"], serde_json::json!(phone.clock()));
    assert_eq!(start_of(&db, &before.id).get("clock_set_ms"), None);
    assert_sound(&db, &before);
    assert_sound(&db, &after);
}

#[test]
fn set_back_splits() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // An hour back at 20:31, so the second stretch shows as 19:33 to 19:50.
    phone.set(31, -60);
    assert_eq!(phone.read(&db, |phone| twice(phone, 33), 70).sessions, 2);
    let [after, before] = all_sessions(&db).try_into().unwrap();
    assert_eq!(bounds(&before), (wall(0), Some(wall(30)), 30 * MINUTE));
    assert_eq!(bounds(&after), (wall(-27), Some(wall(-10)), 17 * MINUTE));
    assert_eq!(spans(&db, &after.id), [(at(-27), at(-10))]);
    assert_eq!(start_of(&db, &after.id)["clock_set_ms"], -60 * MINUTE);
    assert_sound(&db, &before);
    assert_sound(&db, &after);
}

#[test]
fn skip_inside_play_splits() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // In front from 20:00 to 20:30, three days ahead at 20:05 and back at
    // 20:10, read at 20:45.
    phone.set(5, 3 * DAY);
    phone.set(10, -3 * DAY);
    assert_eq!(phone.read(&db, evening, 45).sessions, 3);
    let [first, last, skipped] = all_sessions(&db).try_into().unwrap();
    assert_eq!(bounds(&first), (wall(0), Some(wall(5)), 5 * MINUTE));
    assert_eq!(bounds(&last), (wall(10), Some(wall(30)), 20 * MINUTE));
    assert_eq!(
        bounds(&skipped),
        (wall(3 * DAY + 5), Some(wall(3 * DAY + 10)), 5 * MINUTE)
    );
    assert_eq!(start_of(&db, &skipped.id)["clock_set_ms"], 3 * DAY * MINUTE);
    assert_eq!(start_of(&db, &last.id)["clock_set_ms"], -3 * DAY * MINUTE);

    // The journal and the stats place each on its own day, and each can be
    // cut short by what it recorded.
    let live = crate::tracking::live::LiveSessions::default();
    let monday = chrono::NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
    let now = at(45);
    let week = crate::playtime::journal::journal_week(&db, &live, &chrono::Utc, monday, PHONE, now)
        .unwrap();
    let days: Vec<(String, i64, usize)> = week
        .days
        .iter()
        .map(|day| (day.day.clone(), day.played_ms, day.session_ids.len()))
        .collect();
    assert_eq!(
        days,
        [
            ("2026-12-03".to_owned(), 5 * MINUTE, 1),
            ("2026-11-30".to_owned(), 25 * MINUTE, 2),
        ]
    );
    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
    let year =
        crate::playtime::summaries::year_play(&db, &live, &chrono::Utc, 2026, today, now).unwrap();
    let played: Vec<(&str, i64)> = year
        .played_days
        .iter()
        .map(|day| (day.bucket.as_str(), day.played_ms))
        .collect();
    assert_eq!(
        played,
        [("2026-11-30", 25 * MINUTE), ("2026-12-03", 5 * MINUTE)]
    );
    for (session, start) in [(&first, 0), (&last, 10), (&skipped, 3 * DAY + 5)] {
        assert_sound(&db, session);
        let trimmed = corrections::preview_trim(&db, &session.id, &wall(start + 2)).unwrap();
        assert_eq!(trimmed.runtime_ms, 2 * MINUTE);
    }
}

#[test]
fn two_sets_back_one_play() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // In front from 20:00 to 20:50, a quarter hour back at 20:20 and again
    // at 20:40, read at 21:10.
    phone.set(20, -15);
    phone.set(40, -15);
    let long = |phone: &Phone| vec![resumed(phone.at(0), GAME), paused(phone.at(50), GAME)];
    assert_eq!(phone.read(&db, long, 70).sessions, 3);
    let [first, second, third] = all_sessions(&db).try_into().unwrap();
    assert_eq!(bounds(&first), (wall(0), Some(wall(20)), 20 * MINUTE));
    assert_eq!(bounds(&second), (wall(5), Some(wall(25)), 20 * MINUTE));
    assert_eq!(bounds(&third), (wall(10), Some(wall(20)), 10 * MINUTE));
    for part in [&second, &third] {
        assert_eq!(start_of(&db, &part.id)["clock_set_ms"], -15 * MINUTE);
    }
    // The parts follow one another on the phone's timeline.
    for (part, minutes) in [(&first, 0), (&second, 20), (&third, 40)] {
        assert_eq!(
            place_of(&db, &part.id),
            Some((BOOT, (DAY + minutes) * MINUTE))
        );
    }
    // The third part overlaps the first and counts all the same.
    let live = crate::tracking::live::LiveSessions::default();
    let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
    let year = crate::playtime::summaries::year_play(&db, &live, &chrono::Utc, 2026, today, at(70))
        .unwrap();
    let played: Vec<(&str, i64)> = year
        .played_days
        .iter()
        .map(|day| (day.bucket.as_str(), day.played_ms))
        .collect();
    assert_eq!(played, [("2026-11-30", 50 * MINUTE)]);
    for part in [&first, &second, &third] {
        assert_eq!(counted_at(&db, &part.id, 70), part.runtime_ms);
    }
}

#[test]
fn skip_keeps_last_part_held() {
    let (db, ids) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // In front from 20:00 to 20:30, three days ahead at 20:05 and back at
    // 20:10, read at 20:33, so the last part may still go on.
    phone.set(5, 3 * DAY);
    phone.set(10, -3 * DAY);
    let read = phone.read(&db, evening, 33);
    assert_eq!((read.sessions, read.waiting.len()), (3, 1));
    let mut shown = all_sessions(&db);
    sessions::show_running_elsewhere(&db, PHONE, &mut shown).unwrap();
    let last = shown
        .iter()
        .find(|session| session.started_at_wall == wall(10))
        .unwrap();
    assert!(last.held_on.is_some() && last.left_open_on.is_none());
    // Play added by hand after its last checkpoint meets it, as it may go
    // on, so the part three days on never cuts it short.
    let added =
        corrections::add_manual_session(&db, &ids[0], PHONE, &wall(31), 5 * MINUTE, "Couch", None);
    assert!(added.is_err());
}

#[test]
fn log_start_tells_no_set() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // Vaultime first looked at the clock at 20:10, in the evening's play,
    // and the clock was set an hour ahead at 20:40, read at 21:50.
    phone.log.clear();
    phone.note("seen", 10);
    phone.set(40, 60);
    assert_eq!(phone.read(&db, evening, 110).sessions, 2);
    // Play before the log keeps the time Android lists, an hour on, and
    // tells no set where the log begins.
    for session in all_sessions(&db) {
        assert_eq!(start_of(&db, &session.id).get("clock_set_ms"), None);
    }
}

#[test]
fn days_back_inside_play_splits() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // In front from 20:00 to 20:30, two days back at 20:12, read at 20:45.
    phone.set(12, -2 * DAY);
    assert_eq!(phone.read(&db, evening, 45).sessions, 2);
    let [after, before] = all_sessions(&db).try_into().unwrap();
    assert_eq!(bounds(&before), (wall(0), Some(wall(12)), 12 * MINUTE));
    assert_eq!(
        bounds(&after),
        (wall(12 - 2 * DAY), Some(wall(30 - 2 * DAY)), 18 * MINUTE)
    );
    assert_eq!(start_of(&db, &after.id)["clock_set_ms"], -2 * DAY * MINUTE);
    assert_sound(&db, &before);
    assert_sound(&db, &after);
}

#[test]
fn hour_ahead_inside_play_splits() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // In front from 20:00 to 20:30, an hour ahead at 20:20, read at 21:45.
    phone.set(20, 60);
    assert_eq!(phone.read(&db, evening, 45).sessions, 2);
    let [before, after] = all_sessions(&db).try_into().unwrap();
    assert_eq!(bounds(&before), (wall(0), Some(wall(20)), 20 * MINUTE));
    assert_eq!(bounds(&after), (wall(80), Some(wall(90)), 10 * MINUTE));
    assert_eq!(start_of(&db, &after.id)["clock_set_ms"], 60 * MINUTE);
    assert_sound(&db, &before);
    assert_sound(&db, &after);
}

#[test]
fn play_before_two_restarts_keeps_times() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // A day ahead, started again, an hour back, started again, and read.
    phone.set(40, DAY);
    phone.restart(45);
    phone.set(50, -60);
    phone.restart(55);
    assert_eq!(phone.read(&db, evening, 90).sessions, 1);
    let [session] = all_sessions(&db).try_into().unwrap();
    assert_eq!(session.started_at_wall, wall(0));
    assert_eq!(session.ended_at_wall.as_deref(), Some(wall(30).as_str()));
}

#[test]
fn set_then_restart_counts_once() {
    let (db, _) = phone_with(&[GAME, PUZZLE]);
    let mut phone = Phone::new();
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);

    // A day ahead at 20:50, started again at 21:00, the puzzle played from
    // 21:05 to 21:15 and read at 21:30.
    phone.set(50, DAY);
    phone.restart(60);
    let later = |phone: &Phone| {
        let mut history = evening(phone);
        history.extend([resumed(phone.at(65), PUZZLE), paused(phone.at(75), PUZZLE)]);
        history
    };
    let read = phone.read(&db, later, 90);
    assert_eq!(read.sessions, 1);
    assert_followed(&db, &read);
    assert_eq!(starts(&db), [wall(0), wall(DAY + 65)]);
    assert_eq!(read_until(&db).unwrap(), Some(at(DAY + 90)));
    for session in all_sessions(&db) {
        assert_sound(&db, &session);
    }
}

#[test]
fn restart_then_set_counts_once() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);

    // Started again at 20:50, set an hour ahead at 21:00 and read at 21:30,
    // which the clock shows as 22:30.
    phone.restart(50);
    phone.set(60, 60);
    assert_eq!(phone.read(&db, evening, 90).sessions, 0);
    assert_eq!(starts(&db), [wall(0)]);
    assert_eq!(read_until(&db).unwrap(), Some(at(150)));
}

#[test]
fn two_restarts_follow_each_set() {
    let (db, _) = phone_with(&[GAME, PUZZLE]);
    let mut phone = Phone::new();
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);

    // A day ahead, started again, an hour back, started again, the puzzle
    // played and read.
    phone.set(50, DAY);
    phone.restart(55);
    phone.set(60, -60);
    phone.restart(65);
    let later = |phone: &Phone| {
        let mut history = evening(phone);
        history.extend([resumed(phone.at(70), PUZZLE), paused(phone.at(80), PUZZLE)]);
        history
    };
    let read = phone.read(&db, later, 100);
    assert_eq!(read.sessions, 1);
    assert_followed(&db, &read);
    assert_eq!(phone.read(&db, later, 110).sessions, 0);
    assert_eq!(starts(&db), [wall(0), wall(DAY + 10)]);
}

#[test]
fn held_play_ends_at_restart_set() {
    let (db, ids) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    // Played from 20:00 to 20:30 and read at 20:31, so it is held open.
    let first = phone.read(&db, evening, 31);
    assert_eq!((first.sessions, first.waiting.len()), (1, 1));

    // An hour ahead at 20:32, started again at 20:34, played again from
    // 20:35 to 20:50 and read at 21:20.
    phone.set(32, 60);
    phone.restart(34);
    let again = |phone: &Phone| {
        let mut history = evening(phone);
        history.extend([resumed(phone.at(35), GAME), paused(phone.at(50), GAME)]);
        history
    };
    // The evening ends at its checkpoint, and the clock showed the second
    // stretch as 21:35 to 21:50, in a session of its own.
    let read = phone.read(&db, again, 80);
    assert_eq!(read.sessions, 2);
    assert_followed(&db, &read);
    let [evening, later] = all_sessions(&db).try_into().unwrap();
    assert_eq!(bounds(&evening), (wall(0), Some(wall(30)), 30 * MINUTE));
    assert_eq!(bounds(&later), (wall(95), Some(wall(110)), 15 * MINUTE));
    assert_eq!(start_of(&db, &later.id)["clock_set_ms"], 60 * MINUTE);
    // A minute into the next start of the phone.
    assert_eq!(place_of(&db, &evening.id), Some((BOOT, DAY * MINUTE)));
    assert_eq!(place_of(&db, &later.id), Some((BOOT + 1, MINUTE)));
    assert_eq!(event_types(&db, &ids[0]).len(), 5);
    assert_sound(&db, &evening);
    assert_sound(&db, &later);
}

#[test]
fn uncounted_restart_pins_no_place() {
    let (db, _) = phone_with(&[GAME, PUZZLE]);
    let mut phone = Phone::new();
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);
    // Started again at 21:00 without the phone counting it, the puzzle
    // played from 21:05 to 21:15 and read at 21:30.
    phone.restart_uncounted(60);
    let later = |phone: &Phone| {
        let mut history = evening(phone);
        history.extend([resumed(phone.at(65), PUZZLE), paused(phone.at(75), PUZZLE)]);
        history
    };
    assert_eq!(phone.read(&db, later, 90).sessions, 1);
    let [first, puzzle] = all_sessions(&db).try_into().unwrap();
    assert_eq!(place_of(&db, &first.id), Some((BOOT, DAY * MINUTE)));
    assert_eq!(place_of(&db, &puzzle.id), None);
    assert_eq!(puzzle.started_at_wall, wall(65));
}

#[test]
fn journal_line_pins_no_place() {
    // Played from 20:00 to 20:05 and from 20:40 to 20:45, which only the
    // usage journal still holds, and from 20:20 to 20:30 between, read at
    // 21:00.
    let phone = Phone::new();
    let (db, _) = phone_with(&[GAME]);
    let copied = |event: RawUsageEvent| RawUsageEvent {
        unplaced: true,
        ..event
    };
    let history = |phone: &Phone| {
        vec![
            copied(resumed(phone.at(0), GAME)),
            copied(paused(phone.at(5), GAME)),
            resumed(phone.at(20), GAME),
            paused(phone.at(30), GAME),
            copied(resumed(phone.at(40), GAME)),
            copied(paused(phone.at(45), GAME)),
        ]
    };
    assert_eq!(phone.read(&db, history, 60).sessions, 3);
    let [before, read_play, after] = all_sessions(&db).try_into().unwrap();
    assert_eq!(place_of(&db, &before.id), None);
    assert_eq!(place_of(&db, &after.id), None);
    assert_eq!(
        place_of(&db, &read_play.id),
        Some((BOOT, (DAY + 20) * MINUTE))
    );
}

#[test]
fn log_less_read_places_current_start() {
    let mut phone = Phone::new();
    phone.restart(10);
    // Played from 20:00 to 20:05, started again at 20:10 and played from
    // 20:20 to 20:30, read at 21:00 by an install whose clock log has no
    // line yet.
    let history = |phone: &Phone| {
        let mut history = vec![
            resumed(phone.at(0), GAME),
            paused(phone.at(5), GAME),
            resumed(phone.at(20), GAME),
            paused(phone.at(30), GAME),
        ];
        history.extend(phone.restarts());
        history
    };
    let read_on = |db: &Database, history: &[RawUsageEvent]| {
        let now = phone.at(60);
        let start = read_start(db, Some(phone.clock()), &NO_LOG, now).unwrap();
        read(db, PHONE, start, Some(phone.clock()), history, now).unwrap()
    };
    let (db, _) = phone_with(&[GAME]);
    assert_eq!(read_on(&db, &history(&phone)).sessions, 2);
    let [before, after] = all_sessions(&db).try_into().unwrap();
    // Only the play since the start that runs now has its place.
    assert_eq!(place_of(&db, &before.id), None);
    assert_eq!(place_of(&db, &after.id), Some((BOOT + 1, 10 * MINUTE)));

    // A shutdown after the newest startup leaves the history out of order,
    // as a clock that went back across a restart does.
    let (db, _) = phone_with(&[GAME]);
    let mut disordered = history(&phone);
    disordered.push(shutdown(phone.at(15)));
    assert_eq!(read_on(&db, &disordered).sessions, 2);
    for session in all_sessions(&db) {
        assert_eq!(place_of(&db, &session.id), None);
    }

    // Without the phone's own events, play before the start by the clock now
    // lies in an earlier start.
    let (db, _) = phone_with(&[GAME]);
    let mut plays = history(&phone);
    plays.truncate(4);
    assert_eq!(read_on(&db, &plays).sessions, 2);
    let [before, after] = all_sessions(&db).try_into().unwrap();
    assert_eq!(place_of(&db, &before.id), None);
    assert_eq!(place_of(&db, &after.id), Some((BOOT + 1, 10 * MINUTE)));
}

#[test]
fn restart_play_beside_old_read() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);

    // Vaultime stopped, two hours back at 20:50, started again at 21:00 and
    // opened at 21:10. Played from 22:00 to 22:30, which the clock showed as
    // 20:00 to 20:30, where the read cannot tell that the evening lies no
    // more, and read at 23:00. The play lies in the start that runs now,
    // where the evening never was, so the read writes it.
    phone.stop();
    phone.set(50, -120);
    phone.restart(60);
    phone.open(70);
    let later = |phone: &Phone| {
        let mut history = evening(phone);
        history.extend([resumed(phone.at(120), GAME), paused(phone.at(150), GAME)]);
        history
    };
    let read = phone.read(&db, later, 180);
    assert_eq!(read.sessions, 1);
    assert_followed(&db, &read);
    let mut places = Vec::new();
    for session in all_sessions(&db) {
        assert_eq!(bounds(&session), (wall(0), Some(wall(30)), 30 * MINUTE));
        places.push(place_of(&db, &session.id));
    }
    places.sort_unstable();
    assert_eq!(
        places,
        [Some((BOOT, DAY * MINUTE)), Some((BOOT + 1, 60 * MINUTE))]
    );
}

#[test]
fn stopped_restart_writes_nothing_twice() {
    let (db, _) = phone_with(&[GAME]);
    let mut phone = Phone::new();
    assert_eq!(phone.read(&db, evening, 45).sessions, 1);

    // Vaultime stopped, started again at 20:50 and opened at 21:00, the
    // clock as it was. The read cannot follow the start before and has no
    // place of the evening, which it finds where Android lists it still.
    phone.stop();
    phone.restart(50);
    phone.open(60);
    assert_eq!(phone.read(&db, evening, 70).sessions, 0);
    assert_eq!(all_sessions(&db).len(), 1);
}
