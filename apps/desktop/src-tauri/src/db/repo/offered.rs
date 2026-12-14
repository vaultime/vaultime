// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Programs, install folders and launcher ids of games discovery has shown
//! the player on this PC, which the look for new games offers no more and
//! adds only once one of them runs, and those of games the player removed,
//! which it never adds again.

use std::collections::HashSet;

use crate::db::connection::Database;
use crate::db::repo::map_db;
use crate::error::Result;
use crate::paths::folder_key;

/// A game by its launcher and the id the launcher gives it.
pub(crate) type LauncherGame = (String, String);

/// The marks of one kind.
#[derive(Debug, Default)]
pub(crate) struct MarkSet {
    /// The path keys of programs and install folders.
    pub(crate) paths: HashSet<String>,
    pub(crate) ids: HashSet<LauncherGame>,
}

/// Every mark discovery wrote.
#[derive(Debug, Default)]
pub(crate) struct Marks {
    /// Those shown in a list.
    pub(crate) shown: MarkSet,
    /// Those of games the player removed.
    pub(crate) removed: MarkSet,
}

/// The path keys of every program and install folder shown or removed so far.
pub fn keys(db: &Database) -> Result<HashSet<String>> {
    let marks = db.with_conn(marks_in)?;
    Ok(marks
        .shown
        .paths
        .into_iter()
        .chain(marks.removed.paths)
        .collect())
}

/// Every mark, on `conn`, as in a transaction of the caller.
pub(crate) fn marks_in(conn: &rusqlite::Connection) -> Result<Marks> {
    let mut marks = Marks::default();
    let mut stmt = conn.prepare_cached("SELECT path_key, removed FROM offered_programs")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
    })?;
    for row in rows {
        let (key, removed) = row.map_err(map_db)?;
        let set = if removed {
            &mut marks.removed
        } else {
            &mut marks.shown
        };
        set.paths.insert(key);
    }
    let mut stmt = conn.prepare_cached(
        "SELECT launcher_source, launcher_id, removed FROM offered_launcher_games",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, bool>(2)?,
        ))
    })?;
    for row in rows {
        let (launcher, id, removed) = row.map_err(map_db)?;
        let set = if removed {
            &mut marks.removed
        } else {
            &mut marks.shown
        };
        set.ids.insert((launcher, id));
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

/// Marks the game `game` of a launcher as one the player removed, which the
/// look for new games never adds again.
pub(crate) fn mark_removed_id_in(conn: &rusqlite::Connection, game: &LauncherGame) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO offered_launcher_games (launcher_source, launcher_id, removed)
         VALUES (?1, ?2, 1)
         ON CONFLICT (launcher_source, launcher_id) DO UPDATE SET removed = 1",
    )?
    .execute([&game.0, &game.1])?;
    Ok(())
}

/// Remembers that these programs and install folders were shown, as a
/// list of games marks them through `remember_in`. Returns how many are new.
#[cfg(test)]
pub(crate) fn remember(db: &Database, paths: &[String]) -> Result<usize> {
    db.with_transaction(|conn| remember_in(conn, paths, &[]))
}

/// Remembers that the programs and install folders `paths` and the games
/// `ids` were shown, on `conn`, as in a transaction of the caller. Returns
/// how many are new.
pub(crate) fn remember_in(
    conn: &rusqlite::Connection,
    paths: &[String],
    ids: &[LauncherGame],
) -> Result<usize> {
    let mut added = 0;
    let mut stmt =
        conn.prepare_cached("INSERT OR IGNORE INTO offered_programs (path_key) VALUES (?1)")?;
    for path in paths.iter().map(|path| path.trim()) {
        if !path.is_empty() {
            added += stmt.execute([folder_key(path)])?;
        }
    }
    let mut stmt = conn.prepare_cached(
        "INSERT OR IGNORE INTO offered_launcher_games (launcher_source, launcher_id)
         VALUES (?1, ?2)",
    )?;
    for (launcher, id) in ids {
        if !launcher.is_empty() && !id.is_empty() {
            added += stmt.execute([launcher, id])?;
        }
    }
    Ok(added)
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
        assert_eq!(
            marks.removed.paths,
            HashSet::from([folder_key("/games/a/a.exe")])
        );
        assert_eq!(marks.shown.paths.len(), 2);
        assert_eq!(
            keys(&db).unwrap(),
            HashSet::from([
                folder_key("/games/a/a.exe"),
                folder_key("/games/b/b.exe"),
                folder_key("/games/b"),
            ])
        );
    }

    #[test]
    fn remembers_each_game_id_once() {
        let db = Database::open_in_memory().unwrap();
        let game = |id: &str| ("lutris".to_owned(), id.to_owned());
        let shown = [game("supertux"), game("xmoto"), game("")];
        let first = db
            .with_transaction(|conn| remember_in(conn, &[], &shown))
            .unwrap();
        assert_eq!(first, 2);
        // A removal wins over a mark of a list, which never takes its place.
        db.with_conn(|conn| mark_removed_id_in(conn, &game("supertux")))
            .unwrap();
        let again = db
            .with_transaction(|conn| remember_in(conn, &[], &shown))
            .unwrap();
        assert_eq!(again, 0);
        let marks = db.with_conn(marks_in).unwrap();
        assert_eq!(marks.removed.ids, HashSet::from([game("supertux")]));
        assert_eq!(marks.shown.ids, HashSet::from([game("xmoto")]));
        assert!(marks.shown.paths.is_empty() && marks.removed.paths.is_empty());
    }
}
