// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sessions recorded the way the tracker records them, for the tests of
//! what the pages show.

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::params;

use crate::constants::PER_MILLION;
use crate::db::connection::Database;
use crate::db::models::CreateGame;
use crate::db::repo::{devices, games, sessions};
use crate::integrity;
use crate::playtime::slices::rebuild_session_and_around;
use crate::tracking::timeline::{PLACE_FIELD, Place};

pub(crate) use crate::test_support::MINUTE;

/// What a session recorded at a moment, in minutes from its start.
#[derive(Debug, Clone, Copy)]
pub enum Mark {
    /// A checkpoint with the runtime and active minutes so far, the rest
    /// idle.
    Check(i64, i64, i64),
    /// The PC slept or the tracker stalled until here.
    Gap(i64),
    /// The clock set by the second minutes at the first, noted as a step, so
    /// the marks after it lie on the new clock.
    Step(i64, i64),
}

pub fn utc(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .with_timezone(&Utc)
}

/// An empty library on the PC "device", with "laptop" known too.
pub fn database() -> Database {
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
    devices::ensure_device(&db, "laptop", "test", "0.1.0").unwrap();
    db
}

pub fn game(db: &Database, title: &str) -> String {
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

/// The key of the start of the PC that the sessions of `placed` ran in.
pub const BOOT: &str = "00112233aabbccdd";
/// The key of the machine that start ran on.
pub const MACHINE: &str = "8899aabbccddeeff";

/// Where a session of `placed` began on its PC's timeline.
#[derive(Debug, Clone, Copy)]
pub struct Began<'a> {
    /// The keys of the start of the PC and of the machine it ran on.
    pub boot: &'a str,
    pub machine: &'a str,
    /// Milliseconds since that start.
    pub since_ms: i64,
    /// How many millionths its clock runs ahead of the timeline, so each
    /// mark lies that much less after its start there than its minutes say.
    pub ppm: i64,
}

impl Began<'_> {
    /// `since_ms` after the start `BOOT` of the machine `MACHINE`.
    pub fn at(since_ms: i64) -> Self {
        Began {
            boot: BOOT,
            machine: MACHINE,
            since_ms,
            ppm: 0,
        }
    }
}

/// A closed session of `game_id` on `device` from `start`, with `marks`,
/// the last check its end, at no place on the PC's timeline, as of an older
/// version. Sliced along with the sessions that step aside around it.
/// Returns its id.
pub fn recorded(db: &Database, game_id: &str, device: &str, start: &str, marks: &[Mark]) -> String {
    record(db, game_id, device, start, marks, true, None)
}

/// `recorded` at a place on the PC's timeline: it began `since_boot_ms`
/// after the start `BOOT`, and each checkpoint, pause and step lies as many
/// minutes after that as its mark says.
pub fn placed(
    db: &Database,
    game_id: &str,
    device: &str,
    (start, since_boot_ms): (&str, i64),
    marks: &[Mark],
) -> String {
    placed_as(db, game_id, device, start, marks, Began::at(since_boot_ms))
}

/// `placed` where `began` says.
pub fn placed_as(
    db: &Database,
    game_id: &str,
    device: &str,
    start: &str,
    marks: &[Mark],
    began: Began,
) -> String {
    record(db, game_id, device, start, marks, true, Some(began))
}

/// A session of `game_id` on `device` from `start` that still runs, with
/// `marks`, each check a checkpoint. Returns its id.
pub fn running(db: &Database, game_id: &str, device: &str, start: &str, marks: &[Mark]) -> String {
    record(db, game_id, device, start, marks, false, None)
}

fn record(
    db: &Database,
    game_id: &str,
    device: &str,
    start: &str,
    marks: &[Mark],
    close: bool,
    began: Option<Began>,
) -> String {
    let start = utc(start);
    // Where a moment `minute` minutes after the start lies on the timeline.
    let place = |minute: i64| {
        began.map(|began| Place {
            boot: began.boot.into(),
            machine: began.machine.into(),
            ms: began.since_ms + minute * MINUTE - minute * MINUTE * began.ppm / PER_MILLION,
        })
    };
    let session = sessions::start_session(db, game_id, device, start, place(0).as_ref()).unwrap();
    let mut set = 0;
    let at = |minute: i64, set: i64| {
        integrity::format_timestamp(start + TimeDelta::minutes(minute + set))
    };
    let with_place = |mut payload: serde_json::Value, minute: i64| {
        if let Some(place) = place(minute) {
            payload[PLACE_FIELD] = serde_json::json!(place);
        }
        payload.to_string()
    };
    db.with_conn(|conn| {
        let (mut last, mut runtime, mut active) = (0, 0, 0);
        for (index, mark) in marks.iter().enumerate() {
            match *mark {
                Mark::Gap(minute) => integrity::append_session_event(
                    conn,
                    &session.id,
                    "tracking_gap",
                    &at(minute, set),
                    Some(runtime * MINUTE),
                    &with_place(
                        serde_json::json!({ "wall_gap_ms": (minute - last) * MINUTE }),
                        minute,
                    ),
                )?,
                Mark::Step(minute, by) => {
                    let before = at(minute, set);
                    set += by;
                    integrity::append_session_event(
                        conn,
                        &session.id,
                        "clock_step",
                        &at(minute, set),
                        Some(runtime * MINUTE),
                        &with_place(
                            serde_json::json!({
                                "wall_before": before,
                                "wall_after": at(minute, set),
                                "step_ms": by * MINUTE,
                                "offset_ms": set * MINUTE,
                            }),
                            minute,
                        ),
                    )?;
                }
                Mark::Check(minute, run, act) => {
                    (last, runtime, active) = (minute, run, act);
                    let closing = close && index + 1 == marks.len();
                    let mut payload = serde_json::json!({
                        "runtime_ms": run * MINUTE,
                        "active_ms": act * MINUTE,
                        "idle_ms": (run - act) * MINUTE,
                        "integrity_status": "local",
                    });
                    if closing {
                        payload["closed_cleanly"] = true.into();
                    }
                    // Each checkpoint says where it lies, as the tracker's do.
                    let payload = if closing {
                        payload.to_string()
                    } else {
                        with_place(payload, minute)
                    };
                    integrity::append_session_event(
                        conn,
                        &session.id,
                        if closing { "ended" } else { "heartbeat" },
                        &at(minute, set),
                        Some(run * MINUTE),
                        &payload,
                    )?;
                }
            }
        }
        conn.execute(
            "UPDATE sessions SET ended_at_wall = ?1, runtime_ms = ?2, elapsed_monotonic_ms = ?2,
                 active_ms = ?3, idle_ms = ?4, closed_cleanly = ?6
             WHERE id = ?5",
            params![
                close.then(|| at(last, set)),
                runtime * MINUTE,
                active * MINUTE,
                (runtime - active) * MINUTE,
                session.id,
                close
            ],
        )?;
        rebuild_session_and_around(conn, &session.id)
    })
    .unwrap();
    session.id
}

/// A session of `game_id` on this PC from `start`, all active for `minutes`.
pub fn played(db: &Database, game_id: &str, start: &str, minutes: i64) -> String {
    recorded(
        db,
        game_id,
        "device",
        start,
        &[Mark::Check(minutes, minutes, minutes)],
    )
}
