// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Games of the library, their links, statuses and artwork.

use std::collections::HashMap;
use std::sync::Arc;

use tauri::{AppHandle, Manager, State};

use super::on_blocking_pool;
use crate::assets::crop::ArtworkSource;
use crate::assets::{self, AssetManager, GameAssetView};
use crate::db::connection::Database;
use crate::db::models::{CreateGame, CropRect, Game, GameStatusChange, UpdateGame};
use crate::db::repo::games::GameLink;
use crate::db::repo::{annotations, games};
use crate::error::VaultimeError;
use crate::library;
use crate::tracking::engine::{self, FolderMatch};

/// Linked games, other installs here and games of other PCs, with the games
/// they count as.
#[tauri::command]
pub async fn list_game_links(app: AppHandle) -> Result<Vec<GameLink>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        games::list_game_links(&db)
    })
    .await
}

/// Makes a game count as a game of this PC, or as itself again, and works
/// out once more where the time of every game it now counts with fell, since
/// whether they step aside follows the game shown. Seconds on a long
/// history, so off the lane, and the page waits for its answer.
#[tauri::command]
pub async fn link_game(
    app: AppHandle,
    game_id: String,
    linked_game_id: Option<String>,
) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        library::link_game(&db, &game_id, linked_game_id.as_deref())
    })
    .await
}

/// Every game the library shows, hidden ones too. Hidden games are still
/// tracked and their sessions count, only the library views leave them out.
/// Games of other PCs that are linked to a game of this PC count as that
/// game and are left out.
#[tauri::command]
pub async fn list_games(app: AppHandle) -> Result<Vec<Game>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        games::list_shown_games(&db)
    })
    .await
}

#[tauri::command]
pub fn create_game(db: State<'_, Arc<Database>>, input: CreateGame) -> Result<Game, VaultimeError> {
    games::create_game(&db, &input)
}

#[tauri::command]
pub fn update_game(
    db: State<'_, Arc<Database>>,
    id: String,
    input: UpdateGame,
) -> Result<Game, VaultimeError> {
    games::update_game(&db, &id, &input)
}

#[tauri::command]
pub async fn delete_game(app: AppHandle, id: String) -> Result<bool, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        crate::integrity::ledger::read_key_for_player(&db)?;
        library::delete_game(&db, &app.state::<AssetManager>(), &id)
    })
    .await
}

/// Makes a game count only while no other game runs, like a launcher, or
/// always again, and works out where all play fell once more, off the lane
/// as `link_game`.
#[tauri::command]
pub async fn set_game_steps_aside(
    app: AppHandle,
    game_id: String,
    steps_aside: bool,
) -> Result<Game, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        library::set_steps_aside(&db, &game_id, steps_aside)
    })
    .await
}

/// Whether the game programs in the game's install folder count for it.
#[tauri::command]
pub async fn get_folder_match(
    app: AppHandle,
    game_id: String,
) -> Result<FolderMatch, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        Ok(engine::folder_match(&games::get_game(&db, &game_id)?))
    })
    .await
}

/// Makes a game one of the player's favorites, or no longer.
#[tauri::command]
pub fn set_game_favorite(
    db: State<'_, Arc<Database>>,
    game_id: String,
    favorite: bool,
) -> Result<Game, VaultimeError> {
    games::set_favorite(&db, &game_id, favorite)
}

#[tauri::command]
pub async fn list_game_assets(
    app: AppHandle,
    game_id: String,
) -> Result<Vec<GameAssetView>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let asset_manager = app.state::<AssetManager>();
        assets::list_game_assets(&db, &asset_manager, &game_id)
    })
    .await
}

#[tauri::command]
pub async fn list_preferred_game_assets(
    app: AppHandle,
) -> Result<Vec<GameAssetView>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let asset_manager = app.state::<AssetManager>();
        assets::list_preferred_game_assets(&db, &asset_manager)
    })
    .await
}

/// The covers of some games as data URLs, for the share card, which the page
/// draws and saves.
#[tauri::command]
pub async fn get_cover_data_urls(
    app: AppHandle,
    game_ids: Vec<String>,
) -> Result<HashMap<String, String>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let asset_manager = app.state::<AssetManager>();
        assets::cover_data_urls(&db, &asset_manager, &game_ids)
    })
    .await
}

#[tauri::command]
pub async fn scan_game_assets(
    app: AppHandle,
    game_id: String,
) -> Result<Vec<GameAssetView>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let asset_manager = app.state::<AssetManager>();
        assets::scan_game_assets(&db, &asset_manager, &game_id)
    })
    .await
}

#[tauri::command]
pub async fn open_artwork_file(source_path: String) -> Result<ArtworkSource, VaultimeError> {
    on_blocking_pool(move || assets::open_artwork_file(&source_path)).await
}

#[tauri::command]
pub async fn open_game_asset_source(
    app: AppHandle,
    game_id: String,
    asset_id: String,
) -> Result<ArtworkSource, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        assets::open_game_asset_source(&db, &game_id, &asset_id)
    })
    .await
}

#[tauri::command]
pub async fn import_game_asset(
    app: AppHandle,
    game_id: String,
    source_path: String,
    crop: Option<CropRect>,
) -> Result<Vec<GameAssetView>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let asset_manager = app.state::<AssetManager>();
        assets::import_game_asset(&db, &asset_manager, &game_id, &source_path, crop)
    })
    .await
}

#[tauri::command]
pub async fn crop_game_asset(
    app: AppHandle,
    game_id: String,
    asset_id: String,
    crop: CropRect,
) -> Result<Vec<GameAssetView>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let asset_manager = app.state::<AssetManager>();
        assets::crop_game_asset(&db, &asset_manager, &game_id, &asset_id, crop)
    })
    .await
}

#[tauri::command]
pub async fn delete_game_asset(
    app: AppHandle,
    game_id: String,
    asset_id: String,
) -> Result<Vec<GameAssetView>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let asset_manager = app.state::<AssetManager>();
        assets::delete_game_asset(&db, &asset_manager, &game_id, &asset_id)
    })
    .await
}

#[tauri::command]
pub fn set_preferred_game_asset(
    db: State<'_, Arc<Database>>,
    game_id: String,
    asset_id: String,
) -> Result<bool, VaultimeError> {
    assets::set_preferred_game_asset(&db, &game_id, &asset_id)
}

/// Every status change of every game, oldest first.
#[tauri::command]
pub async fn list_status_changes(app: AppHandle) -> Result<Vec<GameStatusChange>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        annotations::list_status_changes(&db)
    })
    .await
}

/// Records a new status for a game, `none` clears it.
#[tauri::command]
pub fn set_game_status(
    db: State<'_, Arc<Database>>,
    game_id: String,
    status: String,
) -> Result<Option<GameStatusChange>, VaultimeError> {
    annotations::set_game_status(&db, &game_id, &status)
}
