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
}

impl Phone {
    /// Started a day before 20:00 with its clock right.
    fn new() -> Self {
        let mut phone = Self {
            starts: Vec::new(),
            log: Vec::new(),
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
        let start = self.current();
        let line = format!(
            "{name} {} {} {} .",
            start.boot,
            at(start.last),
            (minutes - start.began) * MINUTE
        );
        self.log.push(line);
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
        let log = ClockLog::parse(&self.log.join("\n"));
        let now = self.at(minutes);
        let start = read_start(db, Some(self.clock()), &log, now).unwrap();
        let mut history = events(self);
        history.extend(self.restarts());
        read(db, PHONE, start, Some(self.clock()), &history, now).unwrap()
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
    assert_eq!(phone.read(&db, later, 90).sessions, 1);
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
    assert_eq!(phone.read(&db, later, 100).sessions, 1);
    assert_eq!(phone.read(&db, later, 110).sessions, 0);
    assert_eq!(starts(&db), [wall(0), wall(DAY + 10)]);
}

#[test]
fn held_play_goes_on_after_restart() {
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
    assert_eq!(phone.read(&db, again, 80).sessions, 1);
    let [session] = all_sessions(&db).try_into().unwrap();
    assert_eq!(session.started_at_wall, wall(0));
    assert_eq!(session.runtime_ms, 45 * MINUTE);
    assert!(session.ended_at_wall.is_some());
    assert_eq!(
        event_types(&db, &ids[0]),
        ["started", "heartbeat", "tracking_gap", "ended"]
    );
    assert_sound(&db, &session);
}
