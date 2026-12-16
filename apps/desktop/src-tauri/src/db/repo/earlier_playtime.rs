// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Playtime from before Vaultime, imported from a launcher.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::time::Duration;

use rusqlite::{Row, params};

use crate::db::connection::Database;
use crate::db::models::{EarlierPlaytime, Game};
use crate::db::repo::{games, map_db};
use crate::error::Result;
use crate::paths::file_name;

/// Launchers count playtime in whole minutes.
const MS_PER_MINUTE: i64 = Duration::from_mins(1).as_millis() as i64;

fn row_to_earlier(row: &Row) -> rusqlite::Result<EarlierPlaytime> {
    let launcher_minutes: i64 = row.get("launcher_minutes")?;
    let tracked_before_ms: i64 = row.get("tracked_before_ms")?;
    Ok(EarlierPlaytime {
        game_id: row.get("game_id")?,
        source: row.get("source")?,
        launcher_minutes,
        tracked_before_ms,
        earlier_ms: earlier_ms(launcher_minutes, tracked_before_ms),
        last_played_at: row.get("last_played_at")?,
        imported_at: row.get("imported_at")?,
    })
}

/// The launcher's total without the part Vaultime had tracked already.
pub fn earlier_ms(launcher_minutes: i64, tracked_before_ms: i64) -> i64 {
    (launcher_minutes.saturating_mul(MS_PER_MINUTE) - tracked_before_ms).max(0)
}

#[cfg(test)]
pub fn list_earlier_playtime(db: &Database) -> Result<Vec<EarlierPlaytime>> {
    db.with_conn(list_earlier_playtime_in)
}

/// `list_earlier_playtime` on `conn`, as in a transaction of the caller.
pub(crate) fn list_earlier_playtime_in(
    conn: &rusqlite::Connection,
) -> Result<Vec<EarlierPlaytime>> {
    let mut stmt = conn.prepare("SELECT * FROM earlier_playtime ORDER BY game_id")?;
    let rows = stmt.query_map([], row_to_earlier)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_db)
}

/// Which app of a launcher a game is: the id the launcher gives it, and the
/// name of its install folder, which a launcher names alike on every PC and
/// an import matches a game by, for a game that names no id, like one added
/// by hand.
pub(crate) struct App {
    id: Option<String>,
    folder: Option<String>,
}

impl App {
    /// The app of the launcher `source` that `game` is.
    pub(crate) fn of(game: &Game, source: &str) -> Self {
        let folder = game.install_folder.as_deref().and_then(file_name);
        Self {
            id: games::launcher_id(game)
                .filter(|_| game.launcher_source.as_deref() == Some(source)),
            folder: folder.map(str::to_lowercase),
        }
    }

    /// Whether this and `other` are two apps: by their ids, or by their
    /// folders where one names no id. Two that nothing tells apart are one,
    /// so no play counts twice.
    pub(crate) fn told_apart_from(&self, other: &Self) -> bool {
        match (&self.id, &other.id) {
            (Some(one), Some(other)) => one != other,
            _ => self
                .folder
                .as_ref()
                .zip(other.folder.as_ref())
                .is_some_and(|(one, other)| one != other),
        }
    }
}

/// `entries` per game the library shows: an entry of a linked game counts
/// for the game it is linked to. A launcher's number is the playtime of an
/// account in one app, so of the entries of one app that meet there only
/// the newest import counts, as two copies of a game, one imported here and
/// one a restore brought from another PC, hold the same play. Those of
/// different apps, like a demo and its full game, add up, and so do those
/// of different launchers. Read on `conn`, as in a transaction of the
/// caller.
pub(crate) fn by_shown_game_in(
    conn: &rusqlite::Connection,
    entries: Vec<EarlierPlaytime>,
) -> Result<Vec<EarlierPlaytime>> {
    let links = games::links_in(conn)?;
    let mut meeting: BTreeMap<(String, String), Vec<EarlierPlaytime>> = BTreeMap::new();
    for entry in entries {
        let game = links.get(&entry.game_id).unwrap_or(&entry.game_id);
        meeting
            .entry((game.clone(), entry.source.clone()))
            .or_default()
            .push(entry);
    }
    let mut shown: BTreeMap<String, EarlierPlaytime> = BTreeMap::new();
    for ((game, source), entries) in meeting {
        for mut entry in newest_of_each_app(conn, &source, entries)? {
            entry.game_id.clone_from(&game);
            match shown.entry(game.clone()) {
                Entry::Vacant(slot) => {
                    slot.insert(entry);
                }
                Entry::Occupied(slot) => {
                    let kept = slot.into_mut();
                    kept.launcher_minutes += entry.launcher_minutes;
                    kept.tracked_before_ms += entry.tracked_before_ms;
                    kept.earlier_ms += entry.earlier_ms;
                    kept.last_played_at = kept.last_played_at.take().max(entry.last_played_at);
                    kept.imported_at = kept.imported_at.clone().max(entry.imported_at);
                }
            }
        }
    }
    Ok(shown.into_values().collect())
}

/// The newest of `entries`, imports from the launcher `source` that count
/// for one game shown, of each app, see `App`.
fn newest_of_each_app(
    conn: &rusqlite::Connection,
    source: &str,
    mut entries: Vec<EarlierPlaytime>,
) -> Result<Vec<EarlierPlaytime>> {
    if entries.len() < 2 {
        return Ok(entries);
    }
    // The larger number first on a tie, so every order reads alike.
    entries.sort_by(|one, other| {
        (&other.imported_at, other.launcher_minutes, &other.game_id).cmp(&(
            &one.imported_at,
            one.launcher_minutes,
            &one.game_id,
        ))
    });
    let mut newest: Vec<(App, EarlierPlaytime)> = Vec::new();
    for entry in entries {
        let game = conn.query_row(
            "SELECT * FROM games WHERE id = ?1",
            [&entry.game_id],
            games::row_to_game,
        )?;
        let app = App::of(&game, source);
        if newest.iter().all(|(other, _)| app.told_apart_from(other)) {
            newest.push((app, entry));
        }
    }
    Ok(newest.into_iter().map(|(_, entry)| entry).collect())
}

/// Replaces the imported playtime of the given games, in one transaction.
pub fn replace_earlier_playtime(db: &Database, entries: &[EarlierPlaytime]) -> Result<()> {
    db.with_transaction(|conn| {
        for entry in entries {
            conn.execute(
                "INSERT INTO earlier_playtime
                     (game_id, source, launcher_minutes, tracked_before_ms, last_played_at, imported_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(game_id) DO UPDATE SET
                     source = ?2, launcher_minutes = ?3, tracked_before_ms = ?4,
                     last_played_at = ?5, imported_at = ?6",
                params![
                    entry.game_id,
                    entry.source,
                    entry.launcher_minutes,
                    entry.tracked_before_ms,
                    entry.last_played_at,
                    entry.imported_at,
                ],
            )?;
        }
        Ok(())
    })
}

/// Removes all imported playtime from one source.
pub fn clear_earlier_playtime(db: &Database, source: &str) -> Result<usize> {
    db.with_conn(|conn| {
        conn.execute("DELETE FROM earlier_playtime WHERE source = ?1", [source])
            .map_err(map_db)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::CreateGame;

    #[test]
    fn stores_replaces_and_clears() {
        let db = Database::open_in_memory().unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Counter-Strike 2".into(),
                executable_path: Some("C:/Games/cs2.exe".into()),
                install_folder: None,
                launcher_source: Some("steam".into()),
            },
        )
        .unwrap();
        let entry = |minutes: i64| EarlierPlaytime {
            game_id: game.id.clone(),
            source: "steam".into(),
            launcher_minutes: minutes,
            tracked_before_ms: 30 * MS_PER_MINUTE,
            earlier_ms: 0,
            last_played_at: None,
            imported_at: "2026-09-30T10:00:00Z".into(),
        };

        replace_earlier_playtime(&db, &[entry(100)]).unwrap();
        replace_earlier_playtime(&db, &[entry(120)]).unwrap();
        let stored = list_earlier_playtime(&db).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].earlier_ms, 90 * MS_PER_MINUTE);

        assert_eq!(clear_earlier_playtime(&db, "steam").unwrap(), 1);
        assert!(list_earlier_playtime(&db).unwrap().is_empty());
    }

    #[test]
    fn one_account_counts_once() {
        let db = Database::open_in_memory().unwrap();
        let create = |title: &str| {
            games::create_game(
                &db,
                &CreateGame {
                    title: title.into(),
                    executable_path: None,
                    install_folder: None,
                    launcher_source: Some("steam".into()),
                },
            )
            .unwrap()
            .id
        };
        let (here, there, other) = (create("Hades"), create("Hades"), create("Celeste"));
        games::link_game(&db, &there, Some(&here)).unwrap();
        let entry =
            |game_id: &str, source: &str, minutes: i64, imported_at: &str| EarlierPlaytime {
                game_id: game_id.into(),
                source: source.into(),
                launcher_minutes: minutes,
                tracked_before_ms: 0,
                earlier_ms: 0,
                last_played_at: None,
                imported_at: imported_at.into(),
            };
        // Steam's number for one account, read here and on another PC whose
        // backup a restore brought.
        replace_earlier_playtime(
            &db,
            &[
                entry(&there, "steam", 600, "2026-11-01T10:00:00.000Z"),
                entry(&here, "steam", 620, "2026-11-05T10:00:00.000Z"),
                entry(&other, "steam", 30, "2026-11-01T10:00:00.000Z"),
            ],
        )
        .unwrap();
        let shown = |db: &Database| {
            db.with_conn(|conn| by_shown_game_in(conn, list_earlier_playtime_in(conn)?))
                .unwrap()
                .into_iter()
                .map(|entry| (entry.game_id, entry.earlier_ms / MS_PER_MINUTE))
                .collect::<Vec<_>>()
        };
        let mut expected = vec![(here.clone(), 620), (other.clone(), 30)];
        expected.sort();
        assert_eq!(shown(&db), expected);
        // Time of another launcher adds up.
        let gog = create("Hades GOG");
        games::link_game(&db, &gog, Some(&here)).unwrap();
        replace_earlier_playtime(&db, &[entry(&gog, "gog", 100, "2026-11-02T10:00:00.000Z")])
            .unwrap();
        let mut expected = vec![(here, 720), (other, 30)];
        expected.sort();
        assert_eq!(shown(&db), expected);
    }

    #[test]
    fn each_app_counts_once() {
        let db = Database::open_in_memory().unwrap();
        let create = |folder: &str, app_id: Option<&str>| {
            let game = games::create_game(
                &db,
                &CreateGame {
                    title: "Skyrim".into(),
                    executable_path: None,
                    install_folder: Some(folder.into()),
                    // A game added by hand names no launcher.
                    launcher_source: app_id.map(|_| "steam".into()),
                },
            )
            .unwrap();
            if let Some(app_id) = app_id {
                games::set_launcher_id(&db, &game.id, app_id).unwrap();
            }
            game.id
        };
        let shown = create("C:/Steam/steamapps/common/Skyrim", Some("72850"));
        let linked = [
            // The same app on another PC, read before.
            (
                create("/home/me/steamapps/common/Skyrim", Some("72850")),
                90,
                "01",
            ),
            // Another app, its own play.
            (
                create(
                    "C:/Steam/steamapps/common/Skyrim Special Edition",
                    Some("489830"),
                ),
                40,
                "02",
            ),
            // Copies of both added by hand, told by the folder alone.
            (create(r"D:\Steam\steamapps\common\skyrim", None), 80, "03"),
            (
                create(r"D:\Steam\steamapps\common\Skyrim Special Edition\", None),
                45,
                "04",
            ),
        ];
        let entry = |game_id: &str, minutes: i64, day: &str| EarlierPlaytime {
            game_id: game_id.into(),
            source: "steam".into(),
            launcher_minutes: minutes,
            tracked_before_ms: 0,
            earlier_ms: 0,
            last_played_at: None,
            imported_at: format!("2026-11-{day}T10:00:00.000Z"),
        };
        let mut entries = vec![entry(&shown, 100, "05")];
        for (game, minutes, day) in &linked {
            games::link_game(&db, game, Some(&shown)).unwrap();
            entries.push(entry(game, *minutes, day));
        }
        replace_earlier_playtime(&db, &entries).unwrap();
        let counted = db
            .with_conn(|conn| by_shown_game_in(conn, list_earlier_playtime_in(conn)?))
            .unwrap();
        assert_eq!(counted.len(), 1);
        assert_eq!(counted[0].game_id, shown);
        assert_eq!(counted[0].launcher_minutes, 100 + 45);
    }

    #[test]
    fn earlier_time_never_goes_negative() {
        // More tracked time than the launcher counted.
        assert_eq!(earlier_ms(10, 20 * MS_PER_MINUTE), 0);
        assert_eq!(earlier_ms(10, 0), 10 * MS_PER_MINUTE);
    }
}
