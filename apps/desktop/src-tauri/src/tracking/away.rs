// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A timer for play away from this PC, on a console or a handheld. It keeps
//! only the game and when it started, so it survives a restart, and the
//! player saves the play as a Manual session when it stops.

use chrono::{DateTime, Utc};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::constants::{AWAY_CLOCK_TOLERANCE_MS, AWAY_TIMER_SETTING, CLOCK_DRIFT_PPM, PER_MILLION};
use crate::db::connection::Database;
use crate::db::models::Session;
use crate::db::repo::{corrections, games, settings};
use crate::error::{Result, VaultimeError};
use crate::integrity;
use crate::platform::clock::{self, SinceBoot};
use crate::tracking::timeline;

/// The game timed and when the timer started, as the clock shows it now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct AwayTimer {
    pub game_id: String,
    pub started_at: String,
    /// False when the clock changed while it ran and the time since the
    /// device started cannot vouch for the length alone, so the player
    /// enters it.
    pub length_known: bool,
}

/// The timer as the setting keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    game_id: String,
    /// When it started, by the clock then.
    started_at: String,
    /// The time since the device started, when it started, so a change of
    /// the clock meanwhile neither lengthens nor shortens the play, with the
    /// key of that start, see `since_boot`. None for a timer of an older
    /// version and where the system tells no such time.
    #[serde(default)]
    since_boot: Option<SinceBoot>,
}

impl Kept {
    /// The timer as the clock shows it at `now`, when `since_boot` was read:
    /// started as long ago as the clock that counts through sleep says.
    /// Across a restart of the device only the wall clock spans the time.
    /// Where the system's name of its start does not tell every restart,
    /// `boot_vouches` false, a restart it missed could pass for a change of
    /// the clock, so a length the two clocks disagree on is not known.
    fn shown(
        &self,
        now: DateTime<Utc>,
        since_boot: Option<&SinceBoot>,
        boot_vouches: bool,
    ) -> AwayTimer {
        let started = DateTime::parse_from_rfc3339(&self.started_at)
            .map(|time| time.with_timezone(&Utc))
            .ok();
        let ran_ms = since_boot
            .zip(self.since_boot.as_ref())
            .and_then(|(now, then)| now.since(then));
        let disputed = started.zip(ran_ms).filter(|(started, ran_ms)| {
            let tolerance_ms = AWAY_CLOCK_TOLERANCE_MS + ran_ms * CLOCK_DRIFT_PPM / PER_MILLION;
            (now.signed_duration_since(*started).num_milliseconds() - ran_ms).abs() > tolerance_ms
        });
        let (started_at, length_known) = match disputed {
            Some((_, ran_ms)) if boot_vouches => (
                integrity::format_timestamp(now - chrono::Duration::milliseconds(ran_ms)),
                true,
            ),
            Some(_) => (self.started_at.clone(), false),
            None => (self.started_at.clone(), true),
        };
        AwayTimer {
            game_id: self.game_id.clone(),
            started_at,
            length_known,
        }
    }
}

/// The time since this device, `device_id`, started, with the key of that
/// start in place of the system's name of it, see `timeline::boot_key`, as
/// the timer's setting goes along in backups and the name never leaves the
/// device. Two readings of one start still name it alike. None where the
/// system tells no such time or the key cannot be worked out.
fn since_boot(device_id: &str) -> Option<SinceBoot> {
    let reading = SinceBoot::now()?;
    Some(SinceBoot {
        boot: timeline::boot_key(&reading.boot, device_id)?,
        ms: reading.ms,
    })
}

/// The running timer of this device, `device_id`, if any. One whose game
/// was deleted since is dropped.
pub fn current(db: &Database, device_id: &str) -> Result<Option<AwayTimer>> {
    let Some(value) =
        settings::get_setting(db, AWAY_TIMER_SETTING)?.filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let kept = serde_json::from_str::<Kept>(&value).ok();
    let Some(kept) = kept else {
        clear(db)?;
        return Ok(None);
    };
    match games::get_game(db, &kept.game_id) {
        Ok(_) => Ok(Some(kept.shown(
            Utc::now(),
            since_boot(device_id).as_ref(),
            clock::BOOT_ID_VOUCHES,
        ))),
        Err(VaultimeError::NotFound(_)) => {
            clear(db)?;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Starts timing `game_id` now. One timer runs at a time, and a game of
/// another PC gets its play on that PC.
pub fn start(db: &Database, game_id: &str, device_id: &str) -> Result<AwayTimer> {
    if current(db, device_id)?.is_some() {
        return Err(VaultimeError::Invalid("a timer is running already".into()));
    }
    let game = games::get_game(db, game_id)?;
    if game
        .origin_device_id
        .is_some_and(|origin| origin != device_id)
    {
        return Err(VaultimeError::Invalid(
            concat!(
                "play of another ",
                any_device!(),
                "'s game is timed on that ",
                any_device!()
            )
            .into(),
        ));
    }
    let kept = Kept {
        game_id: game_id.to_owned(),
        started_at: integrity::now_timestamp(),
        since_boot: since_boot(device_id),
    };
    if kept.since_boot.is_none() {
        log::warn!(
            "the time since the device started does not read, so the timer goes by the clock"
        );
    }
    let value =
        serde_json::to_string(&kept).map_err(|error| VaultimeError::Invalid(error.to_string()))?;
    settings::set_setting(db, AWAY_TIMER_SETTING, &value)?;
    Ok(AwayTimer {
        game_id: kept.game_id,
        started_at: kept.started_at,
        length_known: true,
    })
}

/// Stops the timer, once its play was set aside.
pub fn clear(db: &Database) -> Result<()> {
    settings::set_setting(db, AWAY_TIMER_SETTING, "")
}

/// Saves the timed play as a Manual session of `game_id`, the timer's game
/// or the game it counts as, and stops the timer, both in one transaction,
/// so a failure or a crash leaves the timer running and nothing saved. One
/// that finds the timer stopped saves nothing, as its play was saved or set
/// aside already. `launcher` names Steam where it counted the play too.
pub fn save(
    db: &Database,
    game_id: &str,
    started_at: &str,
    runtime_ms: i64,
    reason: &str,
    launcher: Option<&str>,
) -> Result<Session> {
    let _ledger = crate::backup::ledger_moves(db);
    let device_id = integrity::ledger::this_device()?;
    db.with_transaction(|conn| {
        let kept = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [AWAY_TIMER_SETTING],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .and_then(|value| serde_json::from_str::<Kept>(&value).ok());
        let Some(kept) = kept else {
            return Err(VaultimeError::Invalid(
                "the timer has stopped already".into(),
            ));
        };
        if !games::linked_set(conn, game_id)?.contains(&kept.game_id) {
            return Err(VaultimeError::Invalid(
                "the timer counts another game".into(),
            ));
        }
        let session = corrections::insert_manual_in(
            conn, game_id, &device_id, started_at, runtime_ms, reason, launcher,
        )?;
        settings::put_setting(conn, AWAY_TIMER_SETTING, "")?;
        Ok(session)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::repo::sessions;
    use crate::integrity::ledger;
    use crate::playtime::testing::{MINUTE, database, game};

    /// The start of an hour of play that ended two hours ago, as the dialog sends it.
    fn played_from() -> String {
        integrity::format_timestamp(Utc::now() - chrono::Duration::hours(3))
    }
    const HOUR_MS: i64 = 60 * MINUTE;

    #[test]
    fn save_stops_the_timer() {
        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let hades = game(&db, "Hades");
        start(&db, &hades, "device").unwrap();
        let saved = save(&db, &hades, &played_from(), HOUR_MS, "", None).unwrap();
        assert_eq!(saved.runtime_ms, HOUR_MS);
        assert_eq!(current(&db, "device").unwrap(), None);
        // A second save finds the timer stopped and adds nothing.
        assert!(save(&db, &hades, &played_from(), HOUR_MS, "", None).is_err());
        assert_eq!(
            sessions::list_sessions_for_game(&db, &hades).unwrap().len(),
            1
        );
        ledger::act_as(None);
    }

    #[test]
    fn refused_save_keeps_the_timer() {
        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let hades = game(&db, "Hades");
        let timer = start(&db, &hades, "device").unwrap();
        // Play that would end in the future.
        let ahead = integrity::format_timestamp(Utc::now());
        assert!(save(&db, &hades, &ahead, HOUR_MS, "", None).is_err());
        assert_eq!(current(&db, "device").unwrap(), Some(timer));
        assert!(
            sessions::list_sessions_for_game(&db, &hades)
                .unwrap()
                .is_empty()
        );
        ledger::act_as(None);
    }

    #[test]
    fn failed_stop_saves_nothing() {
        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let hades = game(&db, "Hades");
        let timer = start(&db, &hades, "device").unwrap();
        // The stop fails after the session went in, as a full disk would.
        db.with_conn(|conn| {
            conn.execute_batch(
                "CREATE TRIGGER stop_fails BEFORE UPDATE ON settings
                 WHEN NEW.key = 'away_timer' BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )?;
            Ok(())
        })
        .unwrap();
        assert!(save(&db, &hades, &played_from(), HOUR_MS, "", None).is_err());
        assert_eq!(current(&db, "device").unwrap(), Some(timer));
        assert!(
            sessions::list_sessions_for_game(&db, &hades)
                .unwrap()
                .is_empty()
        );
        ledger::act_as(None);
    }

    #[test]
    fn save_takes_only_the_timed_game() {
        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let hades = game(&db, "Hades");
        let celeste = game(&db, "Celeste");
        start(&db, &hades, "device").unwrap();
        assert!(save(&db, &celeste, &played_from(), HOUR_MS, "", None).is_err());
        assert!(current(&db, "device").unwrap().is_some());
        ledger::act_as(None);
    }

    #[test]
    fn a_timer_runs_until_it_is_cleared() {
        let db = database();
        let hades = game(&db, "Hades");
        assert_eq!(current(&db, "device").unwrap(), None);
        let timer = start(&db, &hades, "device").unwrap();
        assert_eq!(current(&db, "device").unwrap(), Some(timer));
        assert!(start(&db, &hades, "device").is_err(), "one timer at a time");
        clear(&db).unwrap();
        assert_eq!(current(&db, "device").unwrap(), None);
    }

    #[test]
    fn timer_keeps_no_boot_name() {
        let db = database();
        let hades = game(&db, "Hades");
        start(&db, &hades, "device").unwrap();
        let value = settings::get_setting(&db, AWAY_TIMER_SETTING)
            .unwrap()
            .unwrap();
        let kept: Kept = serde_json::from_str(&value).unwrap();
        let name = clock::boot_id().expect("the system names its start");
        let boot = kept.since_boot.unwrap().boot;
        assert_ne!(boot, name);
        assert_eq!(Some(boot), timeline::boot_key(&name, "device"));
        // A reading of the same start still tells the length.
        assert!(current(&db, "device").unwrap().unwrap().length_known);
    }

    #[test]
    fn a_clock_change_during_a_timer_leaves_its_length() {
        let started = DateTime::parse_from_rfc3339("2026-12-07T18:00:00.000Z")
            .unwrap()
            .with_timezone(&Utc);
        let at = |boot: &str, ms: i64| SinceBoot {
            boot: boot.into(),
            ms,
        };
        let kept = Kept {
            game_id: "hades".into(),
            started_at: integrity::format_timestamp(started),
            since_boot: Some(at("boot", 1_000)),
        };
        let hour = chrono::Duration::hours(1);
        let ran = |timer: AwayTimer, now: DateTime<Utc>| {
            let start = DateTime::parse_from_rfc3339(&timer.started_at).unwrap();
            now.signed_duration_since(start).num_minutes()
        };

        let hour_on = Some(at("boot", 1_000 + 3_600_000));
        let shown = |now, since_boot: Option<SinceBoot>, vouches| {
            kept.shown(now, since_boot.as_ref(), vouches)
        };

        // An hour of play, with the clock set an hour ahead meanwhile.
        let now = started + hour + hour;
        assert_eq!(ran(shown(now, hour_on.clone(), true), now), 60);
        // And with the clock set back half an hour.
        let now = started + hour / 2;
        assert_eq!(ran(shown(now, hour_on.clone(), true), now), 60);
        // Where the name of the start may miss a restart, as on Windows, a
        // length the clocks disagree on is not known.
        let unsure = shown(now, hour_on.clone(), false);
        assert!(!unsure.length_known);
        assert_eq!(unsure.started_at, kept.started_at);
        // A clock that agrees keeps the start as it was, also one that the
        // time sync set apart from the other by a few seconds in a night.
        let now = started + hour;
        let night = 10 * 3_600_000;
        for vouches in [true, false] {
            let agreed = shown(now, Some(at("boot", 1_000 + 3_600_000 + 400)), vouches);
            assert_eq!(agreed.started_at, kept.started_at);
            assert!(agreed.length_known);
            let drifted = shown(
                started + hour * 10,
                Some(at("boot", 1_000 + night - 5_000)),
                vouches,
            );
            assert_eq!(drifted.started_at, kept.started_at);
            assert!(drifted.length_known);
        }
        // Across a restart of the device only the clock spans the time,
        // also one the boot clock tells by reading less than before.
        let now = started + hour + hour;
        for after in [Some(at("later", 5_000)), Some(at("boot", 500)), None] {
            let restarted = shown(now, after, false);
            assert_eq!(restarted.started_at, kept.started_at);
            assert!(restarted.length_known);
        }
    }

    #[test]
    fn a_timer_of_an_older_version_still_reads() {
        let db = database();
        let hades = game(&db, "Hades");
        let older = format!(r#"{{"game_id":"{hades}","started_at":"2026-12-07T18:00:00.000Z"}}"#);
        settings::set_setting(&db, AWAY_TIMER_SETTING, &older).unwrap();
        let timer = current(&db, "device").unwrap().unwrap();
        assert_eq!(timer.started_at, "2026-12-07T18:00:00.000Z");
    }

    #[test]
    fn a_deleted_game_takes_its_timer_along() {
        let db = database();
        let hades = game(&db, "Hades");
        start(&db, &hades, "device").unwrap();
        games::delete_game(&db, &hades).unwrap();
        assert_eq!(current(&db, "device").unwrap(), None);
        assert_eq!(
            settings::get_setting(&db, AWAY_TIMER_SETTING).unwrap(),
            Some(String::new())
        );
    }

    #[test]
    fn a_game_of_another_pc_is_timed_there() {
        let db = database();
        let hades = game(&db, "Hades");
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET origin_device_id = 'laptop' WHERE id = ?1",
                [&hades],
            )
            .map(|_| ())
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
        assert!(start(&db, &hades, "device").is_err());
        assert!(start(&db, &hades, "laptop").is_ok());
    }
}
