// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! GOG games. Every GOG install carries a `goggame-<id>.info` file with the
//! title and the main program, whether it came from GOG Galaxy, Heroic or an
//! offline installer. A Mac game keeps it in its app bundle, under
//! `Contents/Resources`. GOG Galaxy lists its installs in the Windows
//! registry, and on a Mac in its database.

use std::collections::HashSet;
use std::fs;
use std::path::{MAIN_SEPARATOR_STR, Path};

use serde::Deserialize;

use super::{DiscoveredGame, bundle};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GameInfo {
    game_id: String,
    name: String,
    #[serde(default)]
    root_game_id: Option<String>,
    #[serde(default)]
    play_tasks: Vec<PlayTask>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayTask {
    #[serde(default)]
    is_primary: bool,
    #[serde(default)]
    path: Option<String>,
    #[serde(rename = "type")]
    kind: String,
}

/// The game installed in `folder`, from its GOG info file. DLCs keep info
/// files in the same folder, the one that is its own root game wins.
pub(crate) fn game_from_folder(
    folder: &Path,
    source: &str,
    existing: &HashSet<String>,
) -> Option<DiscoveredGame> {
    let info_folder = if bundle::is_bundle(folder) {
        folder.join("Contents").join("Resources")
    } else {
        folder.to_path_buf()
    };
    fs::read_dir(info_folder)
        .ok()?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("info"))
                && path.file_stem().is_some_and(|stem| {
                    stem.to_string_lossy()
                        .to_ascii_lowercase()
                        .starts_with("goggame-")
                })
        })
        .filter_map(|path| fs::read_to_string(path).ok())
        .find_map(|content| parse_info(&content, folder, source, existing))
}

fn parse_info(
    content: &str,
    folder: &Path,
    source: &str,
    existing: &HashSet<String>,
) -> Option<DiscoveredGame> {
    let info: GameInfo = serde_json::from_str(content).ok()?;
    if info
        .root_game_id
        .as_deref()
        .is_some_and(|root| root != info.game_id)
    {
        return None;
    }
    // What runs of a Mac game is the program its bundle names, also where
    // the play task names the bundle.
    let executable = if bundle::is_bundle(folder) {
        bundle::program(folder)?
    } else {
        let relative = info
            .play_tasks
            .iter()
            .find(|task| task.is_primary && task.kind == "FileTask")
            .and_then(|task| task.path.as_deref())?;
        bundle::resolve(folder.join(relative.replace(['/', '\\'], MAIN_SEPARATOR_STR)))
    };
    Some(DiscoveredGame::new(
        existing,
        info.name,
        &executable,
        Some(folder.to_string_lossy().into_owned()),
        source,
        Some(info.game_id),
    ))
}

/// Games installed through GOG Galaxy.
#[cfg(windows)]
pub(crate) fn discover(existing: &HashSet<String>) -> Vec<DiscoveredGame> {
    use windows_registry::LOCAL_MACHINE;

    let Ok(games_key) = LOCAL_MACHINE.open(r"SOFTWARE\WOW6432Node\GOG.com\Games") else {
        return Vec::new();
    };
    let Ok(ids) = games_key.keys() else {
        return Vec::new();
    };
    let games: Vec<DiscoveredGame> = ids
        .filter_map(|id| {
            games_key
                .open(&id)
                .and_then(|key| key.get_string("path"))
                .ok()
        })
        .filter_map(|folder| game_from_folder(Path::new(&folder), "gog", existing))
        .collect();
    log::info!("GOG Galaxy discovery found {} game(s)", games.len());
    games
}

/// GOG Galaxy's database on a Mac, which lists its installs.
#[cfg(target_os = "macos")]
const GALAXY_DATABASE: &str = "/Users/Shared/GOG.com/Galaxy/Storage/galaxy-2.0.db";

/// Games installed through GOG Galaxy on a Mac.
#[cfg(target_os = "macos")]
pub(crate) fn discover(existing: &HashSet<String>) -> Vec<DiscoveredGame> {
    let database = Path::new(GALAXY_DATABASE);
    if !database.is_file() {
        return Vec::new();
    }
    let games = galaxy_games(database, existing).unwrap_or_else(|error| {
        log::warn!("could not read the GOG Galaxy library: {error}");
        Vec::new()
    });
    log::info!("GOG Galaxy discovery found {} game(s)", games.len());
    games
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn discover(_existing: &HashSet<String>) -> Vec<DiscoveredGame> {
    Vec::new()
}

/// The games GOG Galaxy's database lists as installed.
#[cfg(any(target_os = "macos", test))]
fn galaxy_games(
    database: &Path,
    existing: &HashSet<String>,
) -> rusqlite::Result<Vec<DiscoveredGame>> {
    use rusqlite::{Connection, OpenFlags};

    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut statement = connection.prepare(
        "SELECT CAST(installed.productId AS TEXT), installed.installationPath,
                (SELECT title FROM LimitedDetails
                 WHERE LimitedDetails.productId = installed.productId LIMIT 1)
         FROM InstalledBaseProducts AS installed",
    )?;
    let installs = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<Vec<(String, String, Option<String>)>>>()?;
    Ok(installs
        .into_iter()
        .filter_map(|(id, folder, title)| galaxy_game(id, Path::new(&folder), title, existing))
        .collect())
}

/// One install of GOG Galaxy, from its info file where there is one. Else
/// it is a Mac game's bundle, or the only bundle in its folder, with the
/// title Galaxy keeps.
#[cfg(any(target_os = "macos", test))]
fn galaxy_game(
    id: String,
    folder: &Path,
    title: Option<String>,
    existing: &HashSet<String>,
) -> Option<DiscoveredGame> {
    let game_bundle = bundle::in_folder(folder);
    let from_info = game_from_folder(folder, "gog", existing)
        .or_else(|| game_from_folder(game_bundle.as_deref()?, "gog", existing));
    if from_info.is_some() {
        return from_info;
    }
    Some(DiscoveredGame::new(
        existing,
        title?,
        &bundle::program(&game_bundle?)?,
        Some(folder.to_string_lossy().into_owned()),
        "gog",
        Some(id),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STARDEW: &str = r#"{
        "gameId": "1453375253",
        "rootGameId": "1453375253",
        "name": "Stardew Valley",
        "playTasks": [
            { "category": "document", "isPrimary": false, "path": "manual.pdf", "type": "FileTask" },
            { "category": "game", "isPrimary": true, "path": "Stardew Valley.exe", "type": "FileTask" }
        ]
    }"#;

    const DLC: &str = r#"{
        "gameId": "2000000000",
        "rootGameId": "1453375253",
        "name": "Some DLC",
        "playTasks": []
    }"#;

    fn folder_with(files: &[(&str, &str)]) -> crate::test_support::Scratch {
        let folder = crate::test_support::scratch("gog-test");
        fs::create_dir_all(&folder).unwrap();
        for (name, content) in files {
            fs::write(folder.join(name), content).unwrap();
        }
        folder
    }

    #[test]
    fn reads_the_primary_program_from_the_info_file() {
        let folder = folder_with(&[
            ("goggame-2000000000.info", DLC),
            ("goggame-1453375253.info", STARDEW),
        ]);
        let game = game_from_folder(&folder, "gog", &HashSet::new()).unwrap();
        assert_eq!(game.title, "Stardew Valley");
        assert_eq!(game.source_id.as_deref(), Some("1453375253"));
        assert!(game.executable_path.ends_with("Stardew Valley.exe"));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn ignores_folders_without_a_game() {
        let folder = folder_with(&[("goggame-2000000000.info", DLC), ("readme.txt", "hello")]);
        assert!(game_from_folder(&folder, "gog", &HashSet::new()).is_none());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn reads_a_mac_bundle_by_its_info_file() {
        let root = crate::test_support::scratch("gog-mac");
        let game_bundle = root.join("Stardew Valley.app");
        let program = bundle::write_bundle(&game_bundle, "StardewValley");
        let resources = game_bundle.join("Contents").join("Resources");
        fs::create_dir_all(&resources).unwrap();
        fs::write(resources.join("goggame-1453375253.info"), STARDEW).unwrap();

        let game = game_from_folder(&game_bundle, "heroic", &HashSet::new()).unwrap();
        assert_eq!(game.title, "Stardew Valley");
        assert_eq!(game.executable_path, program.to_string_lossy());
        assert_eq!(
            game.install_folder.as_deref(),
            Some(game_bundle.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn takes_the_program_of_a_bundle_its_play_task_names() {
        let folder = folder_with(&[(
            "goggame-1453375253.info",
            &STARDEW.replace("Stardew Valley.exe", "Stardew Valley.app"),
        )]);
        let program = bundle::write_bundle(&folder.join("Stardew Valley.app"), "StardewValley");

        let game = game_from_folder(&folder, "gog", &HashSet::new()).unwrap();
        assert_eq!(game.executable_path, program.to_string_lossy());
        assert_eq!(
            game.install_folder.as_deref(),
            Some(folder.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn lists_the_installs_of_gog_galaxy_from_its_database() {
        let root = crate::test_support::scratch("galaxy-test");
        // A Mac game with its info file, one without, a Windows layout and
        // an install whose folder is gone.
        let stardew = root.join("Stardew Valley.app");
        let stardew_program = bundle::write_bundle(&stardew, "StardewValley");
        let resources = stardew.join("Contents").join("Resources");
        fs::create_dir_all(&resources).unwrap();
        fs::write(resources.join("goggame-1453375253.info"), STARDEW).unwrap();
        let other = root.join("Other Game");
        let other_program = bundle::write_bundle(&other.join("Other Game.app"), "Other");
        let windows = root.join("Windows Game");
        fs::create_dir_all(&windows).unwrap();
        fs::write(windows.join("goggame-1453375253.info"), STARDEW).unwrap();

        let database = root.join("galaxy-2.0.db");
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE InstalledBaseProducts (productId INTEGER, installationPath TEXT);
                 CREATE TABLE LimitedDetails (productId INTEGER, title TEXT);
                 INSERT INTO LimitedDetails VALUES (1207658924, 'Other Game');",
            )
            .unwrap();
        for (id, folder) in [
            (1_453_375_253_i64, &stardew),
            (1_207_658_924, &other),
            (1_453_375_253, &windows),
            (1_000_000_000, &root.join("Gone")),
        ] {
            connection
                .execute(
                    "INSERT INTO InstalledBaseProducts VALUES (?1, ?2)",
                    rusqlite::params![id, folder.to_string_lossy()],
                )
                .unwrap();
        }
        drop(connection);

        let games = galaxy_games(&database, &HashSet::new()).unwrap();
        let found: Vec<(&str, &str, Option<&str>)> = games
            .iter()
            .map(|game| {
                (
                    game.title.as_str(),
                    game.executable_path.as_str(),
                    game.source_id.as_deref(),
                )
            })
            .collect();
        let windows_program = windows.join("Stardew Valley.exe");
        assert_eq!(
            found,
            [
                (
                    "Stardew Valley",
                    stardew_program.to_string_lossy().as_ref(),
                    Some("1453375253")
                ),
                (
                    "Other Game",
                    other_program.to_string_lossy().as_ref(),
                    Some("1207658924")
                ),
                (
                    "Stardew Valley",
                    windows_program.to_string_lossy().as_ref(),
                    Some("1453375253")
                ),
            ]
        );
        assert!(games.iter().all(|game| game.source == "gog"));
    }
}
