// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Playtime games had before Vaultime, from Steam's own count. Only games in
//! the library get it, matched through their Steam install folder.

use std::collections::HashMap;
use std::path::Path;

use chrono::DateTime;
use log::info;
use serde::Serialize;

use crate::constants::STEAM_SOURCE;
use crate::db::connection::Database;
use crate::db::models::{EarlierPlaytime, Game};
use crate::db::repo::earlier_playtime::App;
use crate::db::repo::sessions::LauncherRuntime;
use crate::db::repo::{earlier_playtime, games, sessions};
use crate::discovery::steam::{self, SteamPlaytime};
use crate::error::Result;
use crate::integrity;

/// A library game and the playtime Steam counted for it.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct EarlierCandidate {
    pub game_id: String,
    pub title: String,
    pub launcher_minutes: i64,
    /// Runtime Vaultime tracked already, which Steam counted too.
    pub tracked_before_ms: i64,
    pub earlier_ms: i64,
    pub last_played_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct SteamPlaytimePreview {
    /// Whether a Steam install with playtime was found at all.
    pub found: bool,
    pub account: Option<String>,
    /// Most earlier playtime first.
    pub games: Vec<EarlierCandidate>,
}

pub fn preview_steam(db: &Database) -> Result<SteamPlaytimePreview> {
    let Some(steam) = steam::steam_playtime() else {
        return Ok(SteamPlaytimePreview {
            found: false,
            account: None,
            games: Vec::new(),
        });
    };
    candidates(
        db,
        &steam,
        |folder| steam::app_id_for_install_folder(Path::new(folder)),
        &integrity::now_timestamp(),
    )
}

/// Stores what `preview_steam` finds, replacing earlier imports of the same games.
pub fn import_steam(db: &Database) -> Result<SteamPlaytimePreview> {
    let preview = preview_steam(db)?;
    let imported_at = integrity::now_timestamp();
    let entries: Vec<EarlierPlaytime> = preview
        .games
        .iter()
        .map(|candidate| EarlierPlaytime {
            game_id: candidate.game_id.clone(),
            source: STEAM_SOURCE.into(),
            launcher_minutes: candidate.launcher_minutes,
            tracked_before_ms: candidate.tracked_before_ms,
            earlier_ms: candidate.earlier_ms,
            last_played_at: candidate.last_played_at.clone(),
            imported_at: imported_at.clone(),
        })
        .collect();
    earlier_playtime::replace_earlier_playtime(db, &entries)?;
    info!("imported Steam playtime for {} game(s)", entries.len());
    Ok(preview)
}

/// The runtime Vaultime tracked that Steam counted too, for the Steam copy
/// `game_id`. Of the games that count as the same game, only copies Steam
/// started count with their tracked time, like the Steam copy on another
/// PC, and a copy from another launcher only with play the player said
/// Steam counted. A copy of another Steam app, like a demo linked to its
/// full game, never does, as Steam counts its play apart.
fn seen_by_steam(
    game_id: &str,
    runtime: &HashMap<String, LauncherRuntime>,
    games: &HashMap<String, Game>,
    links: &HashMap<String, String>,
) -> i64 {
    let shown = links.get(game_id).map_or(game_id, String::as_str);
    let steam_copy = |id: &str| {
        games
            .get(id)
            .filter(|game| game.launcher_source.as_deref() == Some(STEAM_SOURCE))
    };
    let other_app = |id: &str| {
        steam_copy(id)
            .zip(games.get(game_id))
            .is_some_and(|(copy, game)| {
                App::of(copy, STEAM_SOURCE).told_apart_from(&App::of(game, STEAM_SOURCE))
            })
    };
    std::iter::once(shown)
        .chain(
            links
                .iter()
                .filter(|(_, target)| target.as_str() == shown)
                .map(|(linked, _)| linked.as_str()),
        )
        .filter_map(|id| Some((id, runtime.get(id)?)))
        .filter(|(id, _)| *id == game_id || !other_app(id))
        .map(|(id, counted)| {
            let from_steam = id == game_id || steam_copy(id).is_some();
            counted.manual_ms + if from_steam { counted.tracked_ms } else { 0 }
        })
        .sum()
}

fn games_by_id(conn: &rusqlite::Connection) -> Result<HashMap<String, Game>> {
    Ok(games::list_all_games_in(conn)?
        .into_iter()
        .map(|game| (game.id.clone(), game))
        .collect())
}

/// Every imported entry, with the time Steam counted too worked out from the
/// sessions there are now. Steam's number is a snapshot, so it holds every
/// session of a Steam copy that ended before the import, also one merged
/// from another PC since, and none that ended after.
pub fn earlier_playtime(db: &Database) -> Result<Vec<EarlierPlaytime>> {
    db.with_transaction(earlier_playtime_in)
}

/// `earlier_playtime` on `conn`, as in a transaction of the caller.
pub(crate) fn earlier_playtime_in(conn: &rusqlite::Connection) -> Result<Vec<EarlierPlaytime>> {
    let mut entries = earlier_playtime::list_earlier_playtime_in(conn)?;
    if !entries.iter().any(|entry| entry.source == STEAM_SOURCE) {
        return Ok(entries);
    }
    let games = games_by_id(conn)?;
    let links = games::links_in(conn)?;
    let mut runtime_at: HashMap<String, HashMap<String, LauncherRuntime>> = HashMap::new();
    for entry in entries
        .iter_mut()
        .filter(|entry| entry.source == STEAM_SOURCE)
    {
        if !runtime_at.contains_key(&entry.imported_at) {
            let runtime =
                sessions::launcher_runtime_by_game_in(conn, STEAM_SOURCE, &entry.imported_at)?;
            runtime_at.insert(entry.imported_at.clone(), runtime);
        }
        let runtime = &runtime_at[&entry.imported_at];
        entry.tracked_before_ms = seen_by_steam(&entry.game_id, runtime, &games, &links);
        entry.earlier_ms =
            earlier_playtime::earlier_ms(entry.launcher_minutes, entry.tracked_before_ms);
    }
    Ok(entries)
}

/// `earlier_playtime` per game the library shows.
pub fn shown_earlier_playtime(db: &Database) -> Result<Vec<EarlierPlaytime>> {
    db.with_transaction(shown_earlier_playtime_in)
}

/// `shown_earlier_playtime` on `conn`, as in a transaction of the caller.
pub(crate) fn shown_earlier_playtime_in(
    conn: &rusqlite::Connection,
) -> Result<Vec<EarlierPlaytime>> {
    earlier_playtime::by_shown_game_in(conn, earlier_playtime_in(conn)?)
}

/// What Steam's number holds for each Steam game in the library, as of the
/// moment `snapshot_at` it was read.
fn candidates(
    db: &Database,
    steam: &SteamPlaytime,
    app_id_of: impl Fn(&str) -> Option<String>,
    snapshot_at: &str,
) -> Result<SteamPlaytimePreview> {
    let runtime = sessions::launcher_runtime_by_game(db, STEAM_SOURCE, snapshot_at)?;
    let all_games = db.with_conn(games_by_id)?;
    let links = games::links(db)?;
    let local = games::list_local_games(db)?;
    // Named as the library shows it, another install by the game it counts as.
    let titles: HashMap<String, String> = local
        .iter()
        .map(|game| (game.id.clone(), game.title.clone()))
        .collect();
    let mut games = Vec::new();
    for game in local {
        let Some(app) = game
            .install_folder
            .as_deref()
            .and_then(&app_id_of)
            .and_then(|app_id| steam.apps.get(&app_id))
        else {
            continue;
        };
        let tracked_before_ms = seen_by_steam(&game.id, &runtime, &all_games, &links);
        let title = links
            .get(&game.id)
            .and_then(|shown| titles.get(shown))
            .cloned()
            .unwrap_or(game.title);
        games.push(EarlierCandidate {
            game_id: game.id,
            title,
            launcher_minutes: app.minutes,
            tracked_before_ms,
            earlier_ms: earlier_playtime::earlier_ms(app.minutes, tracked_before_ms),
            last_played_at: app
                .last_played
                .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
                .map(|time| time.to_rfc3339()),
        });
    }
    games.sort_by_key(|candidate| std::cmp::Reverse(candidate.earlier_ms));
    Ok(SteamPlaytimePreview {
        found: true,
        account: steam.account.clone(),
        games,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use chrono::{SecondsFormat, Utc};

    use super::*;
    use crate::db::models::CreateGame;
    use crate::db::repo::{corrections, devices};
    use crate::discovery::steam::AppPlaytime;

    #[test]
    fn matches_games_by_steam_folder() {
        let db = Database::open_in_memory().unwrap();
        let create = |title: &str, folder: &str| {
            games::create_game(
                &db,
                &CreateGame {
                    title: title.into(),
                    executable_path: Some(format!("{folder}/game.exe")),
                    install_folder: Some(folder.into()),
                    launcher_source: Some("steam".into()),
                },
            )
            .unwrap()
        };
        create("Counter-Strike 2", "C:/Steam/steamapps/common/cs2");
        create("Not on Steam", "C:/Games/other");
        let steam = SteamPlaytime {
            account: Some("Player".into()),
            apps: HashMap::from([(
                "730".to_string(),
                AppPlaytime {
                    minutes: 600,
                    last_played: Some(1_727_600_000),
                },
            )]),
        };

        let preview = candidates(
            &db,
            &steam,
            |folder| folder.ends_with("cs2").then(|| "730".to_string()),
            &integrity::now_timestamp(),
        )
        .unwrap();
        assert_eq!(preview.account.as_deref(), Some("Player"));
        assert_eq!(preview.games.len(), 1);
        assert_eq!(preview.games[0].title, "Counter-Strike 2");
        assert_eq!(preview.games[0].earlier_ms, 600 * 60_000);
        assert_eq!(
            preview.games[0].last_played_at.as_deref(),
            Some("2024-09-29T08:53:20+00:00")
        );
    }

    #[test]
    fn subtracts_only_steam_seen_time() {
        const DEVICE: &str = "test-device";
        const HOUR_MS: i64 = 3_600_000;
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, DEVICE, "windows", "0.1.0").unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Counter-Strike 2".into(),
                executable_path: Some("C:/Steam/steamapps/common/cs2/cs2.exe".into()),
                install_folder: Some("C:/Steam/steamapps/common/cs2".into()),
                launcher_source: Some(STEAM_SOURCE.into()),
            },
        )
        .unwrap();

        // Tracked for three hours and then taken out: Steam still counted it.
        let tracked = sessions::create_session(&db, &game.id, DEVICE).unwrap();
        sessions::end_session(&db, &tracked.id, 3 * HOUR_MS, 3 * HOUR_MS, 0, "local").unwrap();
        corrections::discard_session(&db, &tracked.id, "Left it running").unwrap();
        // An hour on a console that Steam never saw, two on a Steam Deck.
        let start =
            (Utc::now() - chrono::Duration::hours(10)).to_rfc3339_opts(SecondsFormat::Millis, true);
        corrections::add_manual_session(&db, &game.id, DEVICE, &start, HOUR_MS, "", None).unwrap();
        let later =
            (Utc::now() - chrono::Duration::hours(5)).to_rfc3339_opts(SecondsFormat::Millis, true);
        corrections::add_manual_session(
            &db,
            &game.id,
            DEVICE,
            &later,
            2 * HOUR_MS,
            "",
            Some(STEAM_SOURCE),
        )
        .unwrap();

        let steam = SteamPlaytime {
            account: None,
            apps: HashMap::from([(
                "730".to_string(),
                AppPlaytime {
                    minutes: 600,
                    last_played: None,
                },
            )]),
        };
        let preview = candidates(
            &db,
            &steam,
            |_| Some("730".to_string()),
            &integrity::now_timestamp(),
        )
        .unwrap();
        assert_eq!(preview.games[0].tracked_before_ms, 5 * HOUR_MS);
        assert_eq!(preview.games[0].earlier_ms, 5 * HOUR_MS);
    }

    #[test]
    fn other_launcher_copy_not_subtracted() {
        // A GOG copy that the Steam copy counts as, with play of its own.
        const DEVICE: &str = "test-device";
        const HOUR_MS: i64 = 3_600_000;
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, DEVICE, "windows", "0.1.0").unwrap();
        let create = |launcher: &str, folder: &str| {
            games::create_game(
                &db,
                &CreateGame {
                    title: "Cyberpunk 2077".into(),
                    executable_path: Some(format!("{folder}/Cyberpunk2077.exe")),
                    install_folder: Some(folder.into()),
                    launcher_source: Some(launcher.into()),
                },
            )
            .unwrap()
        };
        let steam_copy = create(STEAM_SOURCE, "C:/Steam/steamapps/common/Cyberpunk 2077");
        let gog_copy = create("gog", "C:/GOG Games/Cyberpunk 2077");
        // The Steam copy counts as the GOG copy, the one the library shows.
        games::link_game(&db, &steam_copy.id, Some(&gog_copy.id)).unwrap();
        let played = |game_id: &str, hours: i64| {
            let session = sessions::create_session(&db, game_id, DEVICE).unwrap();
            let ms = hours * HOUR_MS;
            sessions::end_session(&db, &session.id, ms, ms, 0, "local").unwrap();
        };
        played(&steam_copy.id, 3);
        played(&gog_copy.id, 2);
        let steam = SteamPlaytime {
            account: None,
            apps: HashMap::from([(
                "1091500".to_string(),
                AppPlaytime {
                    minutes: 600,
                    last_played: None,
                },
            )]),
        };

        let preview = candidates(
            &db,
            &steam,
            |folder| folder.contains("steamapps").then(|| "1091500".to_string()),
            &integrity::now_timestamp(),
        )
        .unwrap();
        assert_eq!(preview.games.len(), 1);
        assert_eq!(preview.games[0].game_id, steam_copy.id);
        assert_eq!(preview.games[0].tracked_before_ms, 3 * HOUR_MS);
        assert_eq!(preview.games[0].earlier_ms, 7 * HOUR_MS);

        let entries: Vec<EarlierPlaytime> = preview
            .games
            .iter()
            .map(|candidate| EarlierPlaytime {
                game_id: candidate.game_id.clone(),
                source: STEAM_SOURCE.into(),
                launcher_minutes: candidate.launcher_minutes,
                tracked_before_ms: candidate.tracked_before_ms,
                earlier_ms: candidate.earlier_ms,
                last_played_at: None,
                imported_at: integrity::now_timestamp(),
            })
            .collect();
        earlier_playtime::replace_earlier_playtime(&db, &entries).unwrap();
        // The library shows it for the game the Steam copy counts as.
        let shown = shown_earlier_playtime(&db).unwrap();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].game_id, gog_copy.id);
        assert_eq!(shown[0].earlier_ms, 7 * HOUR_MS);
    }

    #[test]
    fn other_app_not_subtracted() {
        // A demo linked to its full game, both played before the import.
        const DEVICE: &str = "test-device";
        const HOUR_MS: i64 = 3_600_000;
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, DEVICE, "windows", "0.1.0").unwrap();
        let create = |title: &str, app_id: &str, hours: i64| {
            let game = games::create_game(
                &db,
                &CreateGame {
                    title: title.into(),
                    executable_path: Some(format!("C:/Steam/steamapps/common/{title}/game.exe")),
                    install_folder: Some(format!("C:/Steam/steamapps/common/{title}")),
                    launcher_source: Some(STEAM_SOURCE.into()),
                },
            )
            .unwrap();
            games::set_launcher_id(&db, &game.id, app_id).unwrap();
            let session = sessions::create_session(&db, &game.id, DEVICE).unwrap();
            let ms = hours * HOUR_MS;
            sessions::end_session(&db, &session.id, ms, ms, 0, "local").unwrap();
            game.id
        };
        let full = create("Balatro", "2379780", 3);
        let demo = create("Balatro Demo", "2430110", 1);
        games::link_game(&db, &demo, Some(&full)).unwrap();
        let entry = |game_id: &str, hours: i64| EarlierPlaytime {
            game_id: game_id.into(),
            source: STEAM_SOURCE.into(),
            launcher_minutes: hours * 60,
            tracked_before_ms: 0,
            earlier_ms: 0,
            last_played_at: None,
            imported_at: integrity::now_timestamp(),
        };
        earlier_playtime::replace_earlier_playtime(&db, &[entry(&full, 10), entry(&demo, 2)])
            .unwrap();
        let shown = shown_earlier_playtime(&db).unwrap();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].tracked_before_ms, (3 + 1) * HOUR_MS);
        assert_eq!(shown[0].earlier_ms, (7 + 1) * HOUR_MS);
    }

    #[test]
    fn merged_steam_copies_come_off() {
        // Copies merged after the import, only for play that ended before it.
        const HOUR_MS: i64 = 3_600_000;
        const IMPORTED_AT: &str = "2026-10-10T12:00:00.000Z";
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "desktop", "windows", "0.1.0").unwrap();
        devices::ensure_device(&db, "laptop", "windows", "0.1.0").unwrap();
        let create = |folder: &str| {
            games::create_game(
                &db,
                &CreateGame {
                    title: "Cyberpunk 2077".into(),
                    executable_path: Some(format!("{folder}/Cyberpunk2077.exe")),
                    install_folder: Some(folder.into()),
                    launcher_source: Some(STEAM_SOURCE.into()),
                },
            )
            .unwrap()
            .id
        };
        let here = create("C:/Steam/steamapps/common/Cyberpunk 2077");
        earlier_playtime::replace_earlier_playtime(
            &db,
            &[EarlierPlaytime {
                game_id: here.clone(),
                source: STEAM_SOURCE.into(),
                launcher_minutes: 600,
                tracked_before_ms: 0,
                earlier_ms: 0,
                last_played_at: None,
                imported_at: IMPORTED_AT.into(),
            }],
        )
        .unwrap();
        assert_eq!(
            shown_earlier_playtime(&db).unwrap()[0].earlier_ms,
            10 * HOUR_MS
        );

        // The Steam copy of the laptop comes in by a merge after the import.
        let laptop = create("D:/Steam/steamapps/common/Cyberpunk 2077");
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET origin_device_id = 'laptop' WHERE id = ?1",
                [&laptop],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
        games::link_game(&db, &laptop, Some(&here)).unwrap();
        let played = |game_id: &str, device: &str, ended_at: &str, hours: i64| {
            let session = sessions::create_session(&db, game_id, device).unwrap();
            let ms = hours * HOUR_MS;
            sessions::end_session(&db, &session.id, ms, ms, 0, "local").unwrap();
            db.with_conn(|conn| {
                conn.execute(
                    "UPDATE sessions SET ended_at_wall = ?1 WHERE id = ?2",
                    [ended_at, &session.id],
                )
                .map_err(crate::db::repo::map_db)
            })
            .unwrap();
        };
        // Steam counted the evening before the import, wherever it was played.
        played(&laptop, "laptop", "2026-10-09T22:00:00.000Z", 2);
        // Play after the import is not in Steam's number, on either PC.
        played(&laptop, "laptop", "2026-10-11T22:00:00.000Z", 1);
        played(&here, "desktop", "2026-10-12T22:00:00.000Z", 1);

        let shown = shown_earlier_playtime(&db).unwrap();
        assert_eq!(shown[0].tracked_before_ms, 2 * HOUR_MS);
        assert_eq!(shown[0].earlier_ms, 8 * HOUR_MS);
        // Exports read the same number.
        assert_eq!(earlier_playtime(&db).unwrap()[0].earlier_ms, 8 * HOUR_MS);
    }
}
