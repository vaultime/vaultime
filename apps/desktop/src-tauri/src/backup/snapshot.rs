// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::files::sqlite_string_literal;
use crate::assets::is_plain_name;
use crate::constants::DATABASE_BUSY_TIMEOUT;
use crate::db::connection::Database;
use crate::db::roles::{self, Restore, Scope};
use crate::error::{Result, VaultimeError};
use crate::integrity;
use crate::paths::file_name;
use log::warn;
use rusqlite::Connection;
use std::fmt::Write;
use std::path::Path;

/// Copies the database to `destination_path` as one consistent snapshot. A
/// connection of its own reads it, so a long history does not hold up the
/// tracker or the window, which write on meanwhile.
pub(super) fn export_database_snapshot(db: &Database, destination_path: &Path) -> Result<()> {
    let destination = destination_path.to_string_lossy().to_string();
    let snapshot = |conn: &Connection| {
        conn.execute_batch(&format!(
            "VACUUM INTO '{}';",
            sqlite_string_literal(&destination)
        ))
        .map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to export SQLite snapshot to {}: {error}",
                destination_path.display()
            ))
        })
    };
    match db.path() {
        Some(path) => {
            let reader =
                Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .and_then(|reader| {
                        reader.busy_timeout(DATABASE_BUSY_TIMEOUT)?;
                        Ok(reader)
                    })
                    .map_err(|error| {
                        VaultimeError::Backup(format!(
                            "failed to open the database to back it up: {error}"
                        ))
                    })?;
            snapshot(&reader)
        }
        None => db.with_conn(snapshot),
    }?;
    leave_out_this_pc(destination_path)?;
    // SQLite leaves the file of `VACUUM INTO` unsynced.
    super::files::sync_file(destination_path).map_err(|error| {
        VaultimeError::Backup(format!(
            "failed to write the backup database to the disk: {error}"
        ))
    })
}

/// Clears what belongs to this PC alone from a snapshot, so no backup carries
/// it. Secure delete overwrites the rows, as the file keeps their pages.
fn leave_out_this_pc(snapshot: &Path) -> Result<()> {
    let mut statements = String::from("PRAGMA secure_delete = ON;");
    for table in roles::tables_left_out_of_backups() {
        let _ = write!(statements, " DELETE FROM {table};");
    }
    Connection::open(snapshot)
        .and_then(|conn| conn.execute_batch(&statements))
        .map_err(|error| {
            VaultimeError::Backup(format!(
                concat!(
                    "failed to leave this ",
                    device!(),
                    "'s programs out of the backup: {}"
                ),
                error
            ))
        })
}

pub(super) fn restore_database_snapshot(db: &Database, backup_db_path: &Path) -> Result<()> {
    let backup_db = backup_db_path.to_string_lossy().to_string();

    db.with_conn(|conn| {
        conn.execute_batch(&format!(
            "ATTACH DATABASE '{}' AS backup_restore;",
            sqlite_string_literal(&backup_db)
        ))
        .map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to attach backup database {}: {error}",
                backup_db_path.display()
            ))
        })?;

        let restore_result = restore_statements(conn).and_then(|statements| {
            conn.execute_batch(&statements).map_err(|error| {
                VaultimeError::Backup(format!(
                    "failed to restore database tables from backup: {error}"
                ))
            })?;
            // Remembered checks go by row numbers, which the new rows take
            // over, so they go before the slices read the new history.
            integrity::forget_checks();
            // The slices of the restored history commit with it, so no page
            // reads it without them.
            crate::playtime::slices::rebuild_all_in(conn)?;
            conn.execute_batch("COMMIT;\nPRAGMA foreign_keys=ON;")
                .map_err(|error| {
                    VaultimeError::Backup(format!("failed to save the restored tables: {error}"))
                })
        });
        if restore_result.is_err() {
            // Apart, so a failed rollback cannot leave foreign keys off.
            let _ = conn.execute_batch("ROLLBACK;");
            let _ = conn.execute_batch("PRAGMA foreign_keys=ON;");
        }
        // Again, as the slices may have remembered checks of rows that rolled
        // back.
        integrity::forget_checks();
        let detach_result = conn.execute_batch("DETACH DATABASE backup_restore;");

        restore_result?;
        // The restore is committed by now, so it stands.
        if let Err(error) = detach_result {
            warn!("could not detach the restored backup database: {error}");
        }
        Ok(())
    })
}

/// Replaces every restored table with the backup's rows, in a transaction
/// left open for the slices. Tables and columns that a backup predates stay
/// empty or take their defaults, so backups of older versions restore too.
fn restore_statements(conn: &Connection) -> Result<String> {
    let mut statements = String::from("PRAGMA foreign_keys=OFF;\nBEGIN IMMEDIATE;\n");
    let quoted = |keys: &mut dyn Iterator<Item = &str>| {
        keys.map(|key| format!("'{}'", sqlite_string_literal(key)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let chose_look: bool = conn.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM main.settings WHERE key IN ({}))",
            quoted(&mut roles::settings_of(Scope::Look))
        ),
        [],
        |row| row.get(0),
    )?;
    let kept = || {
        roles::settings_of(Scope::ThisPc)
            .chain(roles::settings_of(Scope::Look).filter(move |_| chose_look))
    };
    let kept_settings = quoted(&mut kept());
    let skipped_settings = quoted(&mut kept().chain(roles::settings_of(Scope::Rebuilt)));
    // Slices and stretches belong to the history they were built from. The
    // restore builds them for the restored one before it commits.
    for table in roles::tables_restored(Restore::Rebuilt) {
        let _ = writeln!(statements, "DELETE FROM {table};");
    }
    for table in roles::tables_restored(Restore::Copied).rev() {
        let keep = if table == "settings" {
            format!(" WHERE key NOT IN ({kept_settings})")
        } else {
            String::new()
        };
        let _ = writeln!(statements, "DELETE FROM {table}{keep};");
    }
    for table in roles::tables_restored(Restore::Copied) {
        let in_backup = table_columns(conn, "backup_restore", table)?;
        let columns: Vec<String> = table_columns(conn, "main", table)?
            .into_iter()
            .filter(|column| in_backup.contains(column))
            .collect();
        if columns.is_empty() {
            continue;
        }
        let columns = columns.join(", ");
        let skip = if table == "settings" {
            format!(" WHERE key NOT IN ({skipped_settings})")
        } else {
            String::new()
        };
        let _ = writeln!(
            statements,
            "INSERT INTO {table} ({columns}) SELECT {columns} FROM backup_restore.{table}{skip};"
        );
    }
    Ok(statements)
}

pub(super) fn table_columns(conn: &Connection, schema: &str, table: &str) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info(?1, ?2)")
        .map_err(|error| VaultimeError::Backup(format!("failed to read columns: {error}")))?;
    let columns = stmt
        .query_map([table, schema], |row| row.get::<_, String>(0))
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|error| VaultimeError::Backup(format!("failed to read columns: {error}")))?;
    Ok(columns)
}

/// Points cached artwork at the restored cache folder, keeping each file name.
pub(super) fn rewrite_asset_cache_paths(db: &Database, cache_dir: &Path) -> Result<()> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare("SELECT id, game_id, cache_path FROM game_assets WHERE cache_path IS NOT NULL")
            .map_err(|error| {
                VaultimeError::Backup(format!("failed to query cached assets: {error}"))
            })?;
        let assets = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            .map_err(|error| {
                VaultimeError::Backup(format!("failed to query cached assets: {error}"))
            })?;

        for (asset_id, game_id, old_path) in assets {
            // The backup may come from another OS. A path that does not end in
            // a plain file name is dropped, so no cached path leaves the cache.
            let next_path = file_name(&old_path)
                .filter(|name| is_plain_name(name) && is_plain_name(&game_id))
                .map(|name| {
                    cache_dir
                        .join(&game_id)
                        .join(name)
                        .to_string_lossy()
                        .to_string()
                });

            conn.execute(
                "UPDATE game_assets SET cache_path = ?1 WHERE id = ?2",
                rusqlite::params![next_path, asset_id],
            )
            .map_err(|error| {
                VaultimeError::Backup(format!(
                    "failed to rewrite cache path for asset {asset_id}: {error}"
                ))
            })?;
        }

        Ok(())
    })
}

pub(super) fn list_applied_migrations(db: &Database) -> Result<Vec<String>> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare("SELECT name FROM _migrations ORDER BY name ASC")
            .map_err(|error| {
                VaultimeError::Backup(format!("failed to prepare migration query: {error}"))
            })?;

        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| {
                VaultimeError::Backup(format!("failed to query migrations: {error}"))
            })?;

        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|error| {
            VaultimeError::Backup(format!("failed to collect migrations: {error}"))
        })
    })
}

pub(super) fn summarize_database(database_path: &Path) -> Result<(i64, i64, i64)> {
    let conn = Connection::open(database_path).map_err(|error| {
        VaultimeError::Backup(format!(
            "failed to open backup database {}: {error}",
            database_path.display()
        ))
    })?;

    let games_count = count_table(&conn, "games")?;
    let sessions_count = count_table(&conn, "sessions")?;
    let assets_count = count_table(&conn, "game_assets")?;
    Ok((games_count, sessions_count, assets_count))
}

/// The newest entry of each key's ledger in the backup database at
/// `database_path`, the one written last at the end. None when it cannot be
/// read, which only costs the hint.
pub(super) fn ledger_heads_of(database_path: &Path) -> Option<Vec<integrity::ledger::Head>> {
    let conn =
        Connection::open_with_flags(database_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    match integrity::ledger::this_device()
        .and_then(|this| integrity::ledger::newest_entries(&conn, &this))
    {
        Ok(heads) => Some(heads),
        Err(error) => {
            warn!("the manifest names no ledger entries: {error}");
            None
        }
    }
}

fn count_table(conn: &Connection, table: &str) -> Result<i64> {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .map_err(|error| VaultimeError::Backup(format!("failed to count rows in {table}: {error}")))
}
