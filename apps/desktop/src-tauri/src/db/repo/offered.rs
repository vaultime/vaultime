// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Programs and install folders discovery has shown the player on this PC,
//! which the look for new games offers no more and adds only once one of
//! them runs, and those of games the player removed, which it never adds
//! again.

use std::collections::HashSet;

use crate::db::connection::Database;
use crate::db::repo::map_db;
use crate::error::Result;
use crate::paths::folder_key;

/// The path keys of the programs and install folders discovery marked.
#[derive(Debug, Default)]
pub(crate) struct Marks {
    /// Those shown in a list.
    pub(crate) shown: HashSet<String>,
    /// Those of games the player removed.
    pub(crate) removed: HashSet<String>,
}

/// The path keys of every program and install folder shown or removed so far.
pub fn keys(db: &Database) -> Result<HashSet<String>> {
    let marks = db.with_conn(marks_in)?;
    Ok(marks.shown.into_iter().chain(marks.removed).collect())
}

/// Every mark, on `conn`, as in a transaction of the caller.
pub(crate) fn marks_in(conn: &rusqlite::Connection) -> Result<Marks> {
    let mut stmt = conn.prepare_cached("SELECT path_key, removed FROM offered_programs")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
    })?;
    let mut marks = Marks::default();
    for row in rows {
        let (key, removed) = row.map_err(map_db)?;
        if removed {
            marks.removed.insert(key);
        } else {
            marks.shown.insert(key);
        }
    }
    Ok(marks)
}

/// Marks the program or install folder `key` as that of a game the player
/// removed, which the look for new games never adds again.
pub(crate) fn mark_removed_in(conn: &rusqlite::Connection, key: &str) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO offered_programs (path_key, removed) VALUES (?1, 1)
         ON CONFLICT (path_key) DO UPDATE SET removed = 1",
    )?
    .execute([key])?;
    Ok(())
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
        // A removal wins over a mark of a list, which never takes its place.
        db.with_conn(|conn| mark_removed_in(conn, &folder_key("/games/a/a.exe")))
            .unwrap();
        remember(&db, &["/games/a/a.exe".into()]).unwrap();
        let marks = db.with_conn(marks_in).unwrap();
        assert_eq!(marks.removed, HashSet::from([folder_key("/games/a/a.exe")]));
        assert_eq!(marks.shown.len(), 2);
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
