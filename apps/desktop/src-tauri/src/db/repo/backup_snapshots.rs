// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! History of local and remote backup operations.

use rusqlite::{Row, params};

use crate::db::connection::Database;
use crate::db::models::BackupSnapshot;
use crate::db::repo::map_db;
use crate::error::Result;

fn row_to_backup_snapshot(row: &Row) -> rusqlite::Result<BackupSnapshot> {
    Ok(BackupSnapshot {
        id: row.get("id")?,
        created_at: row.get("created_at")?,
        source_device_id: row.get("source_device_id")?,
        checksum: row.get("checksum")?,
        remote_path: row.get("remote_path")?,
        restore_point_label: row.get("restore_point_label")?,
        refused_by_system: None,
    })
}

pub fn create_snapshot(
    db: &Database,
    source_device_id: Option<&str>,
    checksum: &str,
    location_path: Option<&str>,
    label: Option<&str>,
) -> Result<BackupSnapshot> {
    let id = uuid::Uuid::new_v4().to_string();

    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO backup_snapshots
                (id, source_device_id, checksum, remote_path, restore_point_label)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, source_device_id, checksum, location_path, label],
        )?;

        conn.query_row(
            "SELECT * FROM backup_snapshots WHERE id = ?1",
            [&id],
            row_to_backup_snapshot,
        )
        .map_err(map_db)
    })
}

/// Whether the history notes the backup at `location_path`.
pub fn notes(db: &Database, location_path: &str) -> Result<bool> {
    db.with_conn(|conn| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM backup_snapshots WHERE remote_path = ?1)",
            [location_path],
            |row| row.get(0),
        )
        .map_err(map_db)
    })
}

/// When the newest backup of `source_device_id` with `label` was noted,
/// as SQLite's `datetime` writes it.
pub fn newest_noted(db: &Database, source_device_id: &str, label: &str) -> Result<Option<String>> {
    db.with_conn(|conn| {
        conn.query_row(
            "SELECT MAX(created_at) FROM backup_snapshots
                 WHERE source_device_id = ?1 AND restore_point_label = ?2",
            params![source_device_id, label],
            |row| row.get(0),
        )
        .map_err(map_db)
    })
}

/// Points the history at `to` where it names a backup at `from`, which
/// moved there.
pub fn repoint(db: &Database, from: &str, to: &str) -> Result<()> {
    db.with_conn(|conn| {
        conn.execute(
            "UPDATE backup_snapshots SET remote_path = ?2 WHERE remote_path = ?1",
            params![from, to],
        )
        .map(|_| ())
        .map_err(map_db)
    })
}

pub fn list_snapshots(db: &Database, limit: usize) -> Result<Vec<BackupSnapshot>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT * FROM backup_snapshots
                 ORDER BY created_at DESC
                 LIMIT ?1",
        )?;

        let rows = stmt.query_map([limit as i64], row_to_backup_snapshot)?;

        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_db)
    })
}
