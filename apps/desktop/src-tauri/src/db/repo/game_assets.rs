// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Queries for the `game_assets` table.

use std::collections::HashMap;

use rusqlite::{Connection, Row, params};

use crate::db::connection::Database;
use crate::db::models::GameAsset;
use crate::db::repo::map_db;
use crate::error::Result;

fn row_to_asset(row: &Row) -> rusqlite::Result<GameAsset> {
    Ok(GameAsset {
        id: row.get("id")?,
        game_id: row.get("game_id")?,
        asset_type: row.get("asset_type")?,
        source: row.get("source")?,
        file_path: row.get("file_path")?,
        cache_path: row.get("cache_path")?,
        hash: row.get("hash")?,
        created_at: row.get("created_at")?,
    })
}

pub fn create_asset(
    db: &Database,
    game_id: &str,
    asset_type: &str,
    source: &str,
    file_path: &str,
    cache_path: Option<&str>,
    hash: Option<&str>,
) -> Result<GameAsset> {
    db.with_conn(|conn| {
        create_asset_in(
            conn, game_id, asset_type, source, file_path, cache_path, hash,
        )
    })
}

/// `create_asset` on `conn`, as in a transaction of the caller.
pub(crate) fn create_asset_in(
    conn: &Connection,
    game_id: &str,
    asset_type: &str,
    source: &str,
    file_path: &str,
    cache_path: Option<&str>,
    hash: Option<&str>,
) -> Result<GameAsset> {
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO game_assets
            (id, game_id, asset_type, source, file_path, cache_path, hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![id, game_id, asset_type, source, file_path, cache_path, hash],
    )?;

    conn.query_row(
        "SELECT * FROM game_assets WHERE id = ?1",
        [&id],
        row_to_asset,
    )
    .map_err(map_db)
}

/// Newest first, then by type, then in the order they were added.
pub fn list_assets_for_game(db: &Database, game_id: &str) -> Result<Vec<GameAsset>> {
    db.with_conn(|conn| list_assets_for_game_in(conn, game_id))
}

/// `list_assets_for_game` on `conn`, as in a transaction of the caller.
pub(crate) fn list_assets_for_game_in(conn: &Connection, game_id: &str) -> Result<Vec<GameAsset>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM game_assets
             WHERE game_id = ?1
             ORDER BY created_at DESC, asset_type ASC, rowid ASC",
    )?;

    let rows = stmt.query_map([game_id], row_to_asset)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_db)
}

/// Every game's assets in one query, each game's in the order of
/// `list_assets_for_game`.
pub fn list_assets_by_game(db: &Database) -> Result<HashMap<String, Vec<GameAsset>>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT * FROM game_assets
                 ORDER BY game_id, created_at DESC, asset_type ASC, rowid ASC",
        )?;
        let mut by_game: HashMap<String, Vec<GameAsset>> = HashMap::new();
        for asset in stmt.query_map([], row_to_asset)? {
            let asset = asset?;
            by_game
                .entry(asset.game_id.clone())
                .or_default()
                .push(asset);
        }
        Ok(by_game)
    })
}

pub fn get_asset(db: &Database, asset_id: &str) -> Result<GameAsset> {
    db.with_conn(|conn| {
        conn.query_row(
            "SELECT * FROM game_assets WHERE id = ?1",
            [asset_id],
            row_to_asset,
        )
        .map_err(map_db)
    })
}

/// Removes one asset row. False when there was none.
pub fn delete_asset(db: &Database, asset_id: &str) -> Result<bool> {
    db.with_conn(|conn| delete_asset_in(conn, asset_id))
}

/// `delete_asset` on `conn`, as in a transaction of the caller.
pub(crate) fn delete_asset_in(conn: &Connection, asset_id: &str) -> Result<bool> {
    let deleted = conn.execute("DELETE FROM game_assets WHERE id = ?1", [asset_id])?;
    Ok(deleted > 0)
}

/// Points an asset at a new cached image cut from `file_path`, as after the
/// player cropped it.
pub fn replace_asset_image(
    db: &Database,
    asset_id: &str,
    asset_type: &str,
    source: &str,
    file_path: &str,
    cache_path: &str,
) -> Result<GameAsset> {
    db.with_conn(|conn| {
        replace_asset_image_in(conn, asset_id, asset_type, source, file_path, cache_path)
    })
}

/// `replace_asset_image` on `conn`, as in a transaction of the caller.
pub(crate) fn replace_asset_image_in(
    conn: &Connection,
    asset_id: &str,
    asset_type: &str,
    source: &str,
    file_path: &str,
    cache_path: &str,
) -> Result<GameAsset> {
    conn.execute(
        "UPDATE game_assets
         SET asset_type = ?2, source = ?3, file_path = ?4, cache_path = ?5
         WHERE id = ?1",
        params![asset_id, asset_type, source, file_path, cache_path],
    )?;
    conn.query_row(
        "SELECT * FROM game_assets WHERE id = ?1",
        [asset_id],
        row_to_asset,
    )
    .map_err(map_db)
}

/// Points a found image at a fresh cached copy after its file changed.
pub fn refresh_asset_image(
    db: &Database,
    asset_id: &str,
    asset_type: &str,
    cache_path: &str,
    hash: &str,
) -> Result<()> {
    db.with_conn(|conn| {
        conn.execute(
            "UPDATE game_assets SET asset_type = ?2, cache_path = ?3, hash = ?4 WHERE id = ?1",
            params![asset_id, asset_type, cache_path, hash],
        )?;
        Ok(())
    })
}

/// The cached file of every asset, for clearing out files no asset uses.
pub fn list_cache_paths(db: &Database) -> Result<Vec<String>> {
    db.with_conn(|conn| {
        let mut stmt =
            conn.prepare("SELECT cache_path FROM game_assets WHERE cache_path IS NOT NULL")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_db)
    })
}
