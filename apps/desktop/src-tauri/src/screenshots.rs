// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Steam screenshots shown under the sessions they were taken in. They are
//! read from Steam's folder each time and never copied, so backups never
//! hold them.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use base64::Engine;
use serde::Serialize;

use crate::constants::{
    JOURNAL_SCREENSHOTS_SETTING, SCREENSHOTS_PER_SESSION, STEAM_SCREENSHOT_MAX_BYTES, STEAM_SOURCE,
    STEAM_THUMBNAIL_MAX_BYTES,
};
use crate::db::connection::Database;
use crate::db::repo::{games, map_db, sessions, settings};
use crate::discovery::steam;
use crate::discovery::steam_screenshots::{self, SteamScreenshot};
use crate::error::{Result, VaultimeError};
use crate::playtime::extent;

/// A screenshot taken during a session.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Screenshot {
    pub app_id: String,
    /// File name in Steam's folder for the app, which `picture` takes.
    pub file: String,
    /// Unix milliseconds.
    pub taken_at_ms: i64,
    pub width: u32,
    pub height: u32,
    /// Steam's small copy as a data URL, when it kept one.
    pub thumbnail: Option<String>,
}

/// The screenshots of one session, oldest first.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct SessionScreenshots {
    pub session_id: String,
    /// Every screenshot taken in the session, of which `shots` holds the first.
    pub total: usize,
    pub shots: Vec<Screenshot>,
}

/// Where the play of a session of this PC lies on the clock, see
/// `extent::play_extent`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionRange {
    session_id: String,
    game_id: String,
    start_ms: i64,
    end_ms: i64,
}

/// The Steam screenshots taken during each of the sessions among `ids` that
/// this PC recorded. Sessions without any are left out, and all of them
/// while the player keeps screenshots out of the journal.
pub fn for_sessions(
    db: &Database,
    device_id: &str,
    ids: &[String],
    now_ms: i64,
) -> Result<Vec<SessionScreenshots>> {
    if !shown(db)? {
        return Ok(Vec::new());
    }
    let Some(root) = steam::find_steam_root() else {
        return Ok(Vec::new());
    };
    let ranges = session_ranges(db, device_id, ids, now_ms)?;
    let mut app_of = HashMap::new();
    for range in &ranges {
        if app_of.contains_key(&range.game_id) {
            continue;
        }
        let game = games::get_game(db, &range.game_id)?;
        // A Steam game keeps its app id, other installs are looked up by folder.
        let app_id = games::launcher_id(&game)
            .filter(|_| game.launcher_source.as_deref() == Some(STEAM_SOURCE))
            .or_else(|| {
                game.install_folder
                    .as_deref()
                    .and_then(|folder| steam::app_id_for_install_folder(Path::new(folder)))
            });
        app_of.insert(range.game_id.clone(), app_id);
    }
    let app_of: HashMap<String, String> = app_of
        .into_iter()
        .filter_map(|(game_id, app_id)| Some((game_id, app_id?)))
        .collect();
    if app_of.is_empty() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for (session_id, shots) in taken_during(&ranges, &app_of, steam_screenshots::list(&root)) {
        // Steam keeps listing a screenshot deleted outside it.
        let shots: Vec<_> = shots
            .into_iter()
            .filter(|shot| {
                steam_screenshots::picture(&root, &shot.app_id, &shot.file, false).is_some()
            })
            .collect();
        if shots.is_empty() {
            continue;
        }
        found.push(SessionScreenshots {
            session_id,
            total: shots.len(),
            shots: shots
                .into_iter()
                .take(SCREENSHOTS_PER_SESSION)
                .map(|shot| Screenshot {
                    thumbnail: steam_screenshots::picture(&root, &shot.app_id, &shot.file, true)
                        .and_then(|path| data_url(&path, STEAM_THUMBNAIL_MAX_BYTES)),
                    taken_at_ms: shot.taken_at * 1000,
                    width: shot.width,
                    height: shot.height,
                    app_id: shot.app_id,
                    file: shot.file,
                })
                .collect(),
        });
    }
    Ok(found)
}

/// Whether the journal shows Steam screenshots, which it does unless turned off.
fn shown(db: &Database) -> Result<bool> {
    Ok(settings::get_setting(db, JOURNAL_SCREENSHOTS_SETTING)?.as_deref() != Some("false"))
}

/// One Steam screenshot in full, as a data URL.
pub fn picture(app_id: &str, file: &str) -> Result<String> {
    steam::find_steam_root()
        .and_then(|root| steam_screenshots::picture(&root, app_id, file, false))
        .and_then(|path| data_url(&path, STEAM_SCREENSHOT_MAX_BYTES))
        .ok_or_else(|| VaultimeError::NotFound(format!("screenshot {file} of Steam app {app_id}")))
}

fn session_ranges(
    db: &Database,
    device_id: &str,
    ids: &[String],
    now_ms: i64,
) -> Result<Vec<SessionRange>> {
    let ids =
        serde_json::to_string(ids).map_err(|error| VaultimeError::Invalid(error.to_string()))?;
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT * FROM sessions
                 WHERE device_id = ?1 AND id IN (SELECT value FROM json_each(?2))",
        )?;
        let rows = stmt.query_map([device_id, ids.as_str()], sessions::row_to_session)?;
        let found = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_db)?;
        let ends = extent::Ends::new(conn, now_ms, None)?;
        let mut ranges = Vec::with_capacity(found.len());
        for session in found {
            if let Some((start_ms, end_ms)) = extent::play_extent(conn, &session, &ends)? {
                ranges.push(SessionRange {
                    session_id: session.id,
                    game_id: session.game_id,
                    start_ms,
                    end_ms,
                });
            }
        }
        Ok(ranges)
    })
}

/// Each screenshot goes to the session of its game that ran when it was
/// taken. Screenshots come oldest first, and sessions in the order given.
fn taken_during(
    ranges: &[SessionRange],
    app_of: &HashMap<String, String>,
    mut listed: Vec<SteamScreenshot>,
) -> Vec<(String, Vec<SteamScreenshot>)> {
    listed.sort_by(|a, b| {
        a.taken_at
            .cmp(&b.taken_at)
            .then_with(|| a.file.cmp(&b.file))
    });
    ranges
        .iter()
        .filter_map(|range| {
            let app_id = app_of.get(&range.game_id)?;
            let shots: Vec<_> = listed
                .iter()
                .filter(|shot| {
                    &shot.app_id == app_id
                        && (range.start_ms..=range.end_ms).contains(&(shot.taken_at * 1000))
                })
                .cloned()
                .collect();
            (!shots.is_empty()).then(|| (range.session_id.clone(), shots))
        })
        .collect()
}

fn data_url(path: &Path, max_bytes: u64) -> Option<String> {
    if fs::metadata(path).ok()?.len() > max_bytes {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let png = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"));
    let mime = if png { "image/png" } else { "image/jpeg" };
    Some(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::CreateGame;
    use crate::db::repo::devices;

    fn shot(app_id: &str, file: &str, taken_at: i64) -> SteamScreenshot {
        SteamScreenshot {
            app_id: app_id.into(),
            file: file.into(),
            taken_at,
            width: 1920,
            height: 1080,
        }
    }

    fn range(session_id: &str, game_id: &str, start_secs: i64, end_secs: i64) -> SessionRange {
        SessionRange {
            session_id: session_id.into(),
            game_id: game_id.into(),
            start_ms: start_secs * 1000,
            end_ms: end_secs * 1000,
        }
    }

    #[test]
    fn screenshot_joins_its_games_session() {
        // The session of its game that ran when it was taken.
        let ranges = [
            range("evening", "game", 1_000, 2_000),
            range("other game", "other", 1_000, 2_000),
            range("not steam", "local", 1_000, 2_000),
            range("night", "game", 3_000, 4_000),
        ];
        let app_of = HashMap::from([
            ("game".to_owned(), "10".to_owned()),
            ("other".to_owned(), "20".to_owned()),
        ]);
        let listed = vec![
            shot("10", "b.jpg", 2_000),
            shot("10", "a.jpg", 1_000),
            shot("10", "between.jpg", 2_500),
            shot("20", "c.jpg", 1_500),
            shot("10", "d.jpg", 3_500),
        ];
        let files =
            |shots: &[SteamScreenshot]| shots.iter().map(|s| s.file.clone()).collect::<Vec<_>>();
        let matched = taken_during(&ranges, &app_of, listed);
        let found: Vec<_> = matched
            .iter()
            .map(|(session, shots)| (session.as_str(), files(shots)))
            .collect();
        assert_eq!(
            found,
            vec![
                ("evening", vec!["a.jpg".to_owned(), "b.jpg".to_owned()]),
                ("other game", vec!["c.jpg".to_owned()]),
                ("night", vec!["d.jpg".to_owned()]),
            ]
        );
    }

    #[test]
    fn screenshots_show_unless_turned_off() {
        let db = Database::open_in_memory().unwrap();
        assert!(shown(&db).unwrap());
        settings::set_setting(&db, JOURNAL_SCREENSHOTS_SETTING, "false").unwrap();
        assert!(!shown(&db).unwrap());
        assert!(
            for_sessions(&db, "this-pc", &["any".to_owned()], 0)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn ranges_cover_only_this_pc() {
        // A session still running reaches up to now.
        crate::integrity::ledger::act_as(Some(&crate::integrity::ledger::test_pc("this-pc")));
        let db = Database::open_in_memory().unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Kessler Line".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let start = chrono::DateTime::parse_from_rfc3339("2026-11-14T13:00:00Z")
            .unwrap()
            .to_utc();
        for device in ["this-pc", "other-pc"] {
            devices::ensure_device(&db, device, "windows", "1.0.0").unwrap();
        }
        let here = sessions::create_session_at(&db, &game.id, "this-pc", start).unwrap();
        let elsewhere = sessions::create_session_at(&db, &game.id, "other-pc", start).unwrap();
        let ids = [here.id.clone(), elsewhere.id];
        let now_ms = start.timestamp_millis() + 60_000;
        assert_eq!(
            session_ranges(&db, "this-pc", &ids, now_ms).unwrap(),
            vec![SessionRange {
                session_id: here.id,
                game_id: game.id,
                start_ms: start.timestamp_millis(),
                end_ms: now_ms,
            }]
        );
        crate::integrity::ledger::act_as(None);
    }

    #[test]
    fn ranges_follow_play_past_step() {
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded, utc};

        let db = database();
        let one = game(&db, "One");
        // From 18:35, set back half an hour at 18:45, ended at 18:17, so
        // its play lies from 18:35 to 18:45 and from 18:15 to 18:17.
        let id = recorded(
            &db,
            &one,
            "device",
            "2026-10-02T18:35:00Z",
            &[Check(10, 10, 10), Step(10, -30), Check(12, 12, 12)],
        );
        let now_ms = utc("2026-10-02T19:00:00Z").timestamp_millis();
        assert_eq!(
            session_ranges(&db, "device", std::slice::from_ref(&id), now_ms).unwrap(),
            vec![SessionRange {
                session_id: id,
                game_id: one,
                start_ms: utc("2026-10-02T18:15:00Z").timestamp_millis(),
                end_ms: utc("2026-10-02T18:45:00Z").timestamp_millis(),
            }]
        );
    }

    #[test]
    fn ranges_end_where_takeover_left() {
        use crate::backup::testing::{MINUTE, Pc};
        use crate::playtime::testing::utc;

        let desktop = Pc::new("desktop");
        let game = desktop.game("Hades", None);
        desktop.act();
        // Still running when the backup was made, its last event at 16:10.
        let started = utc("2026-10-02T16:00:00Z");
        let running = sessions::create_session_at(&desktop.db, &game, "desktop", started).unwrap();
        desktop
            .db
            .with_transaction(|conn| {
                crate::integrity::append_session_event(
                    conn,
                    &running.id,
                    "heartbeat",
                    "2026-10-02T16:10:00.000Z",
                    Some(10 * MINUTE),
                    &serde_json::json!({ "runtime_ms": 10 * MINUTE, "active_ms": 10 * MINUTE, "idle_ms": 0 })
                        .to_string(),
                )?;
                conn.execute(
                    "UPDATE sessions SET runtime_ms = ?1, active_ms = ?1 WHERE id = ?2",
                    rusqlite::params![10 * MINUTE, running.id],
                )?;
                Ok(())
            })
            .unwrap();
        let during_play = desktop.back_up();

        let fresh = Pc::new("reinstalled");
        fresh.act();
        crate::backup::import_local_backup(
            &fresh.db,
            &fresh.assets,
            &fresh.context,
            &during_play,
            true,
        )
        .unwrap();
        fresh.act();
        // Steam's screenshots of the next day are no part of it.
        let now_ms = utc("2026-10-03T12:00:00Z").timestamp_millis();
        let ranges = session_ranges(
            &fresh.db,
            "desktop",
            std::slice::from_ref(&running.id),
            now_ms,
        )
        .unwrap();
        assert_eq!(
            ranges,
            vec![SessionRange {
                session_id: running.id,
                game_id: game,
                start_ms: started.timestamp_millis(),
                end_ms: utc("2026-10-02T16:10:00Z").timestamp_millis(),
            }]
        );
        crate::integrity::ledger::act_as(None);
    }
}
