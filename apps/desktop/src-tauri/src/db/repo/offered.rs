// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Programs and install folders discovery has shown the player on this PC,
//! and those of games the player removed, so the look for new games adds
//! none of them and offers none again.

use std::collections::HashSet;

use crate::db::connection::Database;
use crate::db::repo::map_db;
use crate::error::Result;
use crate::paths::folder_key;

/// The path keys of every program and install folder shown or removed so far.
pub fn keys(db: &Database) -> Result<HashSet<String>> {
    db.with_conn(keys_in)
}

/// `keys` on `conn`, as in a transaction of the caller.
pub(crate) fn keys_in(conn: &rusqlite::Connection) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare_cached("SELECT path_key FROM offered_programs")?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

/// Remembers that these programs and install folders were shown. Returns
/// how many are new.
pub fn remember(db: &Database, paths: &[String]) -> Result<usize> {
    db.with_transaction(|conn| {
        let mut stmt =
            conn.prepare_cached("INSERT OR IGNORE INTO offered_programs (path_key) VALUES (?1)")?;
        let mut added = 0;
        for path in paths.iter().map(|path| path.trim()) {
            if !path.is_empty() {
                added += stmt.execute([folder_key(path)])?;
            }
        }
        Ok(added)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_each_program_once() {
        let db = Database::open_in_memory().unwrap();
        assert!(keys(&db).unwrap().is_empty());

        let first = remember(&db, &["/games/a/a.exe".into(), " ".into()]).unwrap();
        let again = remember(
            &db,
            &[
                "/games/a/a.exe".into(),
                "/games/b/b.exe".into(),
                "/games/b/".into(),
            ],
        )
        .unwrap();

        assert_eq!((first, again), (1, 2));
        assert_eq!(
            keys(&db).unwrap(),
            HashSet::from([
                folder_key("/games/a/a.exe"),
                folder_key("/games/b/b.exe"),
                folder_key("/games/b"),
            ])
        );
    }
}
