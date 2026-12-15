// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Device registration.

use rusqlite::{Row, params};

use crate::constants::{DEVICE_NAME_MAX_CHARS, STAND_IN_PLATFORM};
use crate::db::connection::Database;
use crate::db::models::Device;
use crate::db::repo::map_db;
use crate::error::{Result, VaultimeError};

fn row_to_device(row: &Row) -> rusqlite::Result<Device> {
    Ok(Device {
        id: row.get("id")?,
        platform: row.get("platform")?,
        app_version: row.get("app_version")?,
        key_id: row.get("key_id")?,
        registered_at: row.get("registered_at")?,
        name: row.get("name")?,
        merged_at: row.get("merged_at")?,
    })
}

/// Every PC this database knows, this one included.
pub fn list_devices(db: &Database) -> Result<Vec<Device>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare("SELECT * FROM devices ORDER BY registered_at")?;
        let rows = stmt.query_map([], row_to_device)?;
        rows.collect::<rusqlite::Result<_>>().map_err(map_db)
    })
}

/// The name of the PC when its sessions came here by merge or with a
/// restored backup of it, so only that PC may change them. None for this PC
/// and PCs never merged.
pub fn merged_pc_name(conn: &rusqlite::Connection, device_id: &str) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    // This PC is never merged into itself.
    if crate::integrity::ledger::this_device().is_ok_and(|this| this == device_id) {
        return Ok(None);
    }
    conn.query_row(
        "SELECT COALESCE(name, id) FROM devices WHERE id = ?1 AND merged_at IS NOT NULL",
        [device_id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(map_db)
}

/// Whether `conn` holds a row of the device `id` that says what device it
/// is, which a stand-in, see `db::dangling`, does not.
pub(crate) fn says_what_device(conn: &rusqlite::Connection, id: &str) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM devices WHERE id = ?1 AND platform != ?2)",
        params![id, STAND_IN_PLATFORM],
        |row| row.get(0),
    )
    .map_err(map_db)
}

/// The name of the device `device_id`, its id where it has none, or `None`
/// for one the database does not know.
pub fn name_of(conn: &rusqlite::Connection, device_id: &str) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    conn.query_row(
        "SELECT COALESCE(name, id) FROM devices WHERE id = ?1",
        [device_id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(map_db)
}

/// Registers this PC on its first start and keeps its app version current.
/// A stand-in for it, see `db::dangling`, takes its platform, gives up the
/// stand-in's name for its own and counts as merged no more, so this PC
/// corrects its own play.
pub fn ensure_device(db: &Database, id: &str, platform: &str, app_version: &str) -> Result<Device> {
    db.with_conn(|conn| {
        conn.execute(
            "INSERT OR IGNORE INTO devices (id, platform, app_version)
             VALUES (?1, ?2, ?3)",
            params![id, platform, app_version],
        )?;

        conn.execute(
            "UPDATE devices SET app_version = ?1,
                 platform = CASE WHEN platform = ?3 THEN ?4 ELSE platform END,
                 name = CASE WHEN platform = ?3 THEN NULL ELSE name END,
                 merged_at = CASE WHEN platform = ?3 THEN NULL ELSE merged_at END
             WHERE id = ?2",
            params![app_version, id, STAND_IN_PLATFORM, platform],
        )?;

        conn.query_row("SELECT * FROM devices WHERE id = ?1", [id], row_to_device)
            .map_err(map_db)
    })
}

pub fn get_device(db: &Database, id: &str) -> Result<Device> {
    db.with_conn(|conn| {
        conn.query_row("SELECT * FROM devices WHERE id = ?1", [id], row_to_device)
            .map_err(map_db)
    })
}

/// Notes the id of the phone `id` runs on, which every install of Vaultime
/// on it shares, see `tracking::usage::phone_id`.
pub fn note_phone_id(db: &Database, id: &str, phone_id: &str) -> Result<()> {
    db.with_conn(|conn| {
        conn.execute(
            "UPDATE devices SET phone_id = ?2 WHERE id = ?1 AND phone_id IS NOT ?2",
            params![id, phone_id],
        )?;
        Ok(())
    })
}

/// The id of the phone `id` runs on, None for a device that noted none.
pub(crate) fn phone_id_in(conn: &rusqlite::Connection, id: &str) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    let phone_id: Option<Option<String>> = conn
        .query_row("SELECT phone_id FROM devices WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(phone_id.flatten())
}

/// Records the key this PC signs its ledger with, and gives the PC a first
/// name when it has none, or an empty one an older version kept.
pub fn describe_this_device(db: &Database, id: &str, key_id: &str, name: &str) -> Result<()> {
    db.with_conn(|conn| {
        conn.execute(
            "UPDATE devices SET key_id = ?1, name = COALESCE(NULLIF(name, ''), NULLIF(?2, ''))
             WHERE id = ?3",
            params![key_id, clean_name(name), id],
        )?;
        Ok(())
    })
}

/// Renames a PC. The name is cleaned as `clean_name` does.
pub fn rename_device(db: &Database, id: &str, name: &str) -> Result<Device> {
    let name = clean_name(name);
    if name.is_empty() {
        return Err(VaultimeError::Invalid(
            concat!("A ", device!(), " needs a name.").into(),
        ));
    }
    db.with_conn(|conn| {
        conn.execute(
            "UPDATE devices SET name = ?1 WHERE id = ?2",
            params![name, id],
        )?;
        conn.query_row("SELECT * FROM devices WHERE id = ?1", [id], row_to_device)
            .map_err(map_db)
    })
}

/// A PC name without control characters, trimmed and cut to
/// `DEVICE_NAME_MAX_CHARS`.
pub(crate) fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|char| !char.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(DEVICE_NAME_MAX_CHARS)
        .collect()
}

/// The name of a PC in `conn`, cleaned as `clean_name` does. None when it
/// has none or nothing of it is left.
pub(crate) fn clean_name_of(
    conn: &rusqlite::Connection,
    device_id: &str,
) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .query_row(
            "SELECT name FROM devices WHERE id = ?1",
            [device_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
        .map(|name| clean_name(&name))
        .filter(|name| !name.is_empty()))
}

/// Cleans every PC name in `conn` the way a rename does, for names a backup
/// brought along. A name with nothing left goes.
pub(crate) fn clean_names(conn: &rusqlite::Connection) -> Result<()> {
    let names: Vec<(String, String)> = {
        let mut stmt = conn.prepare("SELECT id, name FROM main.devices WHERE name IS NOT NULL")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (id, name) in names {
        let clean = clean_name(&name);
        if clean != name || clean.is_empty() {
            conn.execute(
                "UPDATE main.devices SET name = ?1 WHERE id = ?2",
                params![(!clean.is_empty()).then_some(clean), id],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cleaned_and_length_capped() {
        // Control characters go from them.
        assert_eq!(clean_name("  Desk\u{7}top\n "), "Desktop");
        let long = "x".repeat(DEVICE_NAME_MAX_CHARS * 2);
        assert_eq!(clean_name(&long).chars().count(), DEVICE_NAME_MAX_CHARS);
    }

    #[test]
    fn own_stand_in_replaced() {
        // A stand-in for this PC, merged as one of another PC would be.
        let db = Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO devices (id, platform, app_version, name, merged_at)
                 VALUES ('pc', ?1, '', 'PC not in the backup', '2026-12-01T20:00:00.000Z')",
                [STAND_IN_PLATFORM],
            )
            .map_err(map_db)
        })
        .unwrap();
        let device = ensure_device(&db, "pc", "linux", "0.8.0").unwrap();
        assert_eq!(
            (device.platform.as_str(), device.name, device.merged_at),
            ("linux", None, None)
        );
    }

    #[test]
    fn empty_clean_name_refused() {
        // The refusal calls the device as the build does.
        let db = Database::open_in_memory().unwrap();
        ensure_device(&db, "pc", "linux", "0.8.0").unwrap();
        let refused = rename_device(&db, "pc", " \u{7}\n").unwrap_err();
        assert_eq!(
            refused.to_string(),
            concat!("A ", device!(), " needs a name.")
        );
        assert_eq!(get_device(&db, "pc").unwrap().name, None);
    }

    #[test]
    fn blank_name_is_no_name() {
        let db = Database::open_in_memory().unwrap();
        ensure_device(&db, "pc", "linux", "0.8.0").unwrap();
        describe_this_device(&db, "pc", "key", " \u{7}").unwrap();
        assert_eq!(get_device(&db, "pc").unwrap().name, None);

        // As a backup could bring it.
        ensure_device(&db, "laptop", "linux", "0.8.0").unwrap();
        db.with_conn(|conn| {
            conn.execute("UPDATE devices SET name = '' WHERE id = 'laptop'", [])?;
            clean_names(conn)
        })
        .unwrap();
        assert_eq!(get_device(&db, "laptop").unwrap().name, None);
    }

    #[test]
    fn empty_old_name_takes_hostname() {
        // An empty name an older version kept.
        let db = Database::open_in_memory().unwrap();
        ensure_device(&db, "pc", "linux", "0.8.0").unwrap();
        db.with_conn(|conn| {
            conn.execute("UPDATE devices SET name = '' WHERE id = 'pc'", [])?;
            Ok(())
        })
        .unwrap();
        describe_this_device(&db, "pc", "key", "Desktop").unwrap();
        assert_eq!(
            get_device(&db, "pc").unwrap().name.as_deref(),
            Some("Desktop")
        );
    }
}
