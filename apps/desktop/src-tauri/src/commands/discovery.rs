// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Finding games and the programs that are no game.

use std::sync::Arc;

use tauri::{AppHandle, Manager, State};

use super::on_blocking_pool;

use crate::assets::AssetManager;
use crate::db::connection::Database;
use crate::db::models::Game;
use crate::db::repo::ignored::{self, IgnoredProgram};
use crate::discovery::auto::{FoundGames, NewGames};
use crate::discovery::{self, DiscoveredGame, SeenGame};
use crate::error::VaultimeError;

#[tauri::command]
pub async fn discover_games(
    app: AppHandle,
    paths: Vec<String>,
) -> Result<Vec<DiscoveredGame>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        discovery::offer(&db, discovery::scanner::scan_folders(&db, &paths)?)
    })
    .await
}

#[tauri::command]
pub async fn discover_steam_games(app: AppHandle) -> Result<Vec<DiscoveredGame>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        discovery::offer_launcher_games(&db, discovery::steam::discover_steam_games(&db)?)
    })
    .await
}

#[tauri::command]
pub async fn get_default_scan_paths() -> Result<Vec<String>, VaultimeError> {
    on_blocking_pool(move || Ok(discovery::scanner::default_scan_paths())).await
}

/// Games that launchers other than Steam installed here.
#[tauri::command]
pub async fn discover_launcher_games(app: AppHandle) -> Result<Vec<DiscoveredGame>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        discovery::offer_launcher_games(&db, discovery::discover_launcher_games(&db)?)
    })
    .await
}

/// The games looks offer that are still new, and the games looks added that
/// wait for the player's answer.
#[tauri::command]
pub async fn list_found_games(app: AppHandle) -> Result<NewGames, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let found = app.state::<FoundGames>();
        discovery::auto::new_games(&db, &found)
    })
    .await
}

/// Keeps the added games the player answered about, so the window no longer
/// asks about them.
#[tauri::command]
pub fn keep_added_games(
    db: State<'_, Arc<Database>>,
    found: State<'_, FoundGames>,
    game_ids: Vec<String>,
) -> Result<(), VaultimeError> {
    discovery::auto::keep_added(&db, &found, &game_ids)
}

/// Makes a game a look added count as the library game it seemed to be
/// another install of, or as the game that one counts as by now, off the
/// lane as `games::link_game`.
#[tauri::command]
pub async fn link_added_game(
    app: AppHandle,
    game_id: String,
    same_game_id: String,
) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        crate::library::link_game_to_shown(&db, &game_id, &same_game_id)
    })
    .await
}

/// Remembers that a list showed these games, which the look for new games
/// offers no more and adds only once one of them runs. Returns how many
/// marks are new.
#[tauri::command]
pub fn remember_offered_games(
    db: State<'_, Arc<Database>>,
    found: State<'_, FoundGames>,
    games: Vec<DiscoveredGame>,
) -> Result<usize, VaultimeError> {
    let remembered = discovery::remember_shown(&db, &games)?;
    // The games a look offered stop waiting once a list showed them.
    found.note_change();
    Ok(remembered)
}

/// Programs from the game folders that ran in front long enough, which
/// Discover offers to add.
#[tauri::command]
pub async fn list_seen_games(app: AppHandle) -> Result<Vec<SeenGame>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        discovery::seen_games(&db)
    })
    .await
}

/// Programs the player said are no game, newest first.
#[tauri::command]
pub async fn list_ignored_programs(app: AppHandle) -> Result<Vec<IgnoredProgram>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        ignored::list(&db)
    })
    .await
}

/// Never offers this program again and never counts it.
#[tauri::command]
pub fn ignore_program(
    db: State<'_, Arc<Database>>,
    path: String,
    title: String,
) -> Result<(), VaultimeError> {
    ignored::ignore(&db, &path, &title)
}

/// Lets discovery offer an ignored program again and the tracker count it.
#[tauri::command]
pub fn allow_program(
    db: State<'_, Arc<Database>>,
    path_key: String,
) -> Result<bool, VaultimeError> {
    ignored::allow(&db, &path_key)
}

/// Adds the picked candidates. One marked as another install of a library
/// game counts as that game.
#[tauri::command]
pub async fn import_discovered_games(
    app: AppHandle,
    discoveries: Vec<DiscoveredGame>,
) -> Result<Vec<Game>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let asset_manager = app.state::<AssetManager>();
        discovery::import(&db, &asset_manager, &discoveries)
    })
    .await
}
