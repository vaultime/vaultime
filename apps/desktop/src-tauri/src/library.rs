// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Changes to the library that also change where play counts: linking a
//! game, letting it step aside and deleting it. Each works out the slices
//! it touches once more in the change's own transaction, so no page reads
//! the change without them, and a change whose slices fail is not saved.

use crate::assets::{self, AssetManager};
use crate::db::connection::Database;
use crate::db::models::Game;
use crate::db::repo::games;
use crate::error::Result;
use crate::playtime::slices;

/// Makes a game count as a game of this PC, or as itself again, and works
/// out once more where the time of every game it now counts with fell, since
/// whether they step aside follows the game shown.
pub fn link_game(db: &Database, game_id: &str, linked_game_id: Option<&str>) -> Result<()> {
    db.with_transaction(|conn| link_in(conn, game_id, linked_game_id))
}

/// `link_game` to the game `linked_game_id` counts as by now, for a list
/// read before a link the player made since, as discovery imports.
pub fn link_game_to_shown(db: &Database, game_id: &str, linked_game_id: &str) -> Result<()> {
    db.with_transaction(|conn| {
        let shown = games::shown_id(conn, linked_game_id)?;
        link_in(conn, game_id, Some(&shown))
    })
}

fn link_in(conn: &rusqlite::Connection, game_id: &str, linked_game_id: Option<&str>) -> Result<()> {
    // Whether the game it counted as steps aside may change with the link.
    let before = games::shown_id(conn, game_id)?;
    games::link_by_player(conn, game_id, linked_game_id)?;
    let after = games::shown_id(conn, game_id)?;
    slices::rebuild_for_game_in(conn, &after)?;
    if before != after {
        slices::rebuild_for_game_in(conn, &before)?;
    }
    Ok(())
}

/// Makes a game count only while no other game runs, like a launcher, or
/// always again, and works out where all play fell once more. The switch is
/// the game shown's.
pub fn set_steps_aside(db: &Database, game_id: &str, steps_aside: bool) -> Result<Game> {
    db.with_transaction(|conn| {
        let game = games::set_steps_aside_in(conn, game_id, steps_aside)?;
        slices::rebuild_for_game_in(conn, &game.id)?;
        Ok(game)
    })
}

/// Deletes a game with its sessions and artwork. Games that stepped aside
/// for it count that time again, and so do copies of its phone play in
/// other games, which yielded to its own, while games of other PCs that
/// counted as it stay and count as themselves from then on.
pub fn delete_game(db: &Database, asset_manager: &AssetManager, game_id: &str) -> Result<bool> {
    // The removals are signed with this PC's key, which a restore swaps.
    let _ledger = crate::backup::ledger_moves(db);
    let (ids, deleted) = db.with_transaction(|conn| {
        let ids = games::deleted_with(conn, game_id)?;
        let kept: Vec<String> = games::with_linked(conn, game_id)?
            .into_iter()
            .filter(|id| !ids.contains(id))
            .collect();
        // The game an install counted as loses that install's choices.
        let around = games::shown_id(conn, game_id)?;
        let spans = slices::spans_beside_in(conn, game_id)?;
        let copies = slices::copies_beside_games(conn, &ids)?;
        let deleted = games::delete_in(conn, game_id)?;
        slices::rebuild_sessions_in(conn, &copies)?;
        slices::rebuild_aside_around_spans_in(conn, &spans)?;
        for game in &kept {
            slices::rebuild_for_game_in(conn, game)?;
        }
        if around != game_id {
            slices::rebuild_for_game_in(conn, &around)?;
        }
        Ok((ids, deleted))
    })?;
    if deleted {
        assets::remove_game_caches(asset_manager, &ids);
    }
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use chrono_tz::Europe::Berlin;

    use super::*;
    use crate::playtime::testing::{MINUTE, database, game, played, utc};
    use crate::playtime::totals::{Bucket, play_totals};
    use crate::tracking::live::LiveSessions;

    fn runtime_of(db: &Database, game_id: &str) -> i64 {
        let day = |text| NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap();
        play_totals(
            db,
            &LiveSessions::default(),
            &Berlin,
            day("2026-09-28"),
            day("2026-09-29"),
            Bucket::Day,
            Some(game_id),
            utc("2026-09-30T12:00:00Z").timestamp_millis(),
        )
        .unwrap()
        .iter()
        .map(|total| total.runtime_ms)
        .sum()
    }

    #[test]
    fn launcher_counts_again_after_delete() {
        // The game the launcher set its time aside for is deleted.
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        played(&db, &client, "2026-09-28T16:00:00Z", 180);
        played(&db, &match_game, "2026-09-28T16:30:00Z", 150);
        set_steps_aside(&db, &client, true).unwrap();
        assert_eq!(runtime_of(&db, &client), 30 * MINUTE);

        let cache = crate::test_support::scratch("library");
        assert!(delete_game(&db, &AssetManager::new(cache.to_path_buf()), &match_game).unwrap());
        assert_eq!(runtime_of(&db, &client), 180 * MINUTE);
        assert!(games::get_game(&db, &match_game).is_err());
    }

    #[test]
    fn kept_game_counts_as_itself() {
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        // The laptop's copy of the client, which counted as the one here.
        let copy = game(&db, "Client on the laptop");
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET origin_device_id = 'laptop' WHERE id = ?1",
                [&copy],
            )?;
            Ok(())
        })
        .unwrap();
        link_game(&db, &copy, Some(&client)).unwrap();
        set_steps_aside(&db, &client, true).unwrap();
        crate::playtime::testing::recorded(
            &db,
            &copy,
            "laptop",
            "2026-09-28T16:00:00Z",
            &[crate::playtime::testing::Mark::Check(180, 180, 180)],
        );
        crate::playtime::testing::recorded(
            &db,
            &match_game,
            "laptop",
            "2026-09-28T16:30:00Z",
            &[crate::playtime::testing::Mark::Check(150, 150, 150)],
        );
        assert_eq!(runtime_of(&db, &client), 30 * MINUTE);

        let cache = crate::test_support::scratch("library-kept");
        assert!(delete_game(&db, &AssetManager::new(cache.to_path_buf()), &client).unwrap());
        assert_eq!(runtime_of(&db, &copy), 180 * MINUTE);
    }

    #[test]
    fn delete_removes_cached_artwork() {
        let db = database();
        let (gone, kept) = (game(&db, "Gone"), game(&db, "Kept"));
        let cache = crate::test_support::scratch("library-artwork");
        let assets = AssetManager::new(cache.to_path_buf());
        for id in [&gone, &kept] {
            let dir = assets.cache_dir().join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("cover.png"), b"png").unwrap();
        }

        assert!(delete_game(&db, &assets, &gone).unwrap());
        assert!(!assets.cache_dir().join(&gone).exists());
        assert!(assets.cache_dir().join(&kept).exists());
        // A game without cached artwork deletes cleanly.
        std::fs::remove_dir_all(assets.cache_dir().join(&kept)).unwrap();
        assert!(delete_game(&db, &assets, &kept).unwrap());
    }

    #[test]
    fn launcher_counts_beside_stepping_aside() {
        // The running game beside the launcher then steps aside as well.
        use crate::integrity::ledger;
        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        let (client, store) = (game(&db, "Client"), game(&db, "Store"));
        set_steps_aside(&db, &store, true).unwrap();
        crate::db::repo::sessions::create_session_at(
            &db,
            &client,
            "device",
            utc("2026-09-28T16:00:00Z"),
        )
        .unwrap();
        played(&db, &store, "2026-09-28T16:30:00Z", 30);
        assert_eq!(runtime_of(&db, &store), 0);

        // Games that step aside never set time aside for each other.
        set_steps_aside(&db, &client, true).unwrap();
        assert_eq!(runtime_of(&db, &store), 30 * MINUTE);
        ledger::act_as(None);
    }

    #[test]
    fn failed_rebuild_keeps_change_out() {
        let db = database();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        played(&db, &client, "2026-09-28T16:00:00Z", 180);
        played(&db, &match_game, "2026-09-28T16:30:00Z", 150);
        played(&db, &gog, "2026-09-28T20:00:00Z", 30);
        slices::ensure_current(&db).unwrap();
        // As when the disk is full.
        let failing = |on: bool| {
            db.with_conn(|conn| {
                conn.execute_batch(if on {
                    "CREATE TEMP TRIGGER full BEFORE INSERT ON play_slices
                     BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
                } else {
                    "DROP TRIGGER full;"
                })
                .map_err(crate::db::repo::map_db)
            })
            .unwrap();
        };

        // Neither change is saved, and the slices stay current.
        failing(true);
        assert!(set_steps_aside(&db, &client, true).is_err());
        assert!(link_game(&db, &gog, Some(&steam)).is_err());
        failing(false);
        assert!(
            !db.with_conn(|conn| slices::steps_aside(conn, &client))
                .unwrap()
        );
        assert_eq!(games::links(&db).unwrap().get(&gog), None);
        assert_eq!(slices::ensure_current(&db).unwrap(), 0);
        assert_eq!(runtime_of(&db, &client), 180 * MINUTE);

        // The match stays when the launcher beside it cannot count again.
        set_steps_aside(&db, &client, true).unwrap();
        let cache = crate::test_support::scratch("library-failing");
        let assets = AssetManager::new(cache.to_path_buf());
        failing(true);
        assert!(delete_game(&db, &assets, &match_game).is_err());
        failing(false);
        assert!(games::get_game(&db, &match_game).is_ok());
        assert_eq!(runtime_of(&db, &client), 30 * MINUTE);
    }

    #[test]
    fn linked_install_counts_once() {
        let db = database();
        let (steam, gog) = (game(&db, "Steam copy"), game(&db, "GOG copy"));
        played(&db, &steam, "2026-09-28T16:00:00Z", 60);
        played(&db, &gog, "2026-09-28T16:30:00Z", 60);
        link_game(&db, &gog, Some(&steam)).unwrap();
        // 16:00 to 17:30, the half hour both ran counted once.
        assert_eq!(runtime_of(&db, &steam), 90 * MINUTE);
        link_game(&db, &gog, None).unwrap();
        assert_eq!(runtime_of(&db, &steam), 60 * MINUTE);
    }
}
