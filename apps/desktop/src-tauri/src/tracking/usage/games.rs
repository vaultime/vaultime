// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The games of a phone: apps the player picked, known by their package.

use std::collections::HashMap;
use std::path::Path;

use log::warn;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::assets::{AssetManager, app_icon};
use crate::constants::ANDROID_SOURCE;
use crate::db::connection::Database;
use crate::db::models::{CreateGame, Game, GameMetadata};
use crate::db::repo::games;
use crate::error::Result;
use crate::integrity;

/// An app the launcher of the phone shows, as a game it could be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct PhoneApp {
    pub package: String,
    pub label: String,
    /// Whether the app calls itself a game.
    pub game: bool,
    /// Whether it is a game in the library already.
    #[serde(default)]
    pub in_library: bool,
}

/// The ids of the phone games of `device_id` by their package, the first
/// one added where two name the same package. Games that came with another
/// device's sessions stay out, as only their own device records their time.
/// Without a device only the games that came with none count.
pub(super) fn by_package(
    conn: &Connection,
    device_id: Option<&str>,
) -> Result<HashMap<String, String>> {
    let mut stmt = conn.prepare(
        "SELECT id, metadata_json, origin_device_id FROM games
             WHERE launcher_source = ?1 ORDER BY created_at, id",
    )?;
    let rows = stmt
        .query_map([ANDROID_SOURCE], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut games = HashMap::new();
    for (id, metadata, origin) in rows {
        if origin.is_some() && origin.as_deref() != device_id {
            continue;
        }
        let package = serde_json::from_str::<GameMetadata>(&metadata)
            .ok()
            .and_then(|metadata| metadata.launcher_id);
        if let Some(package) = package.filter(|package| !package.is_empty()) {
            games.entry(package).or_insert(id);
        }
    }
    Ok(games)
}

/// The phone games of this device by their package, see `by_package`.
fn this_phones(db: &Database) -> Result<HashMap<String, String>> {
    let this = integrity::ledger::this_device().ok();
    db.with_conn(|conn| by_package(conn, this.as_deref()))
}

/// The game of this phone for `package`, the first one added where two name
/// it.
pub fn find(db: &Database, package: &str) -> Result<Option<Game>> {
    this_phones(db)?
        .remove(package)
        .map(|id| games::get_game(db, &id))
        .transpose()
}

/// The packages of this phone's games, each once.
pub fn packages(db: &Database) -> Result<Vec<String>> {
    let mut packages: Vec<String> = this_phones(db)?.into_keys().collect();
    packages.sort();
    Ok(packages)
}

/// The apps to offer as games: those that call themselves games first,
/// then by name, each marked when it is a game already.
pub fn offer(db: &Database, mut apps: Vec<PhoneApp>) -> Result<Vec<PhoneApp>> {
    let known = packages(db)?;
    for app in &mut apps {
        app.in_library = known.binary_search(&app.package).is_ok();
    }
    apps.sort_by(|a, b| {
        b.game
            .cmp(&a.game)
            .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
            .then_with(|| a.package.cmp(&b.package))
    });
    Ok(apps)
}

/// Adds the app `package` as a game called `title`, with its icon `png` as
/// its first cover, kept in `icons_dir`. An app that is a game already
/// stays the game it is. A cover that cannot be made leaves the game
/// without one.
pub fn add(
    db: &Database,
    asset_manager: &AssetManager,
    icons_dir: &Path,
    package: &str,
    title: &str,
    png: Option<&[u8]>,
) -> Result<Game> {
    if let Some(game) = find(db, package)? {
        return Ok(game);
    }
    // At once, as a game without its package never matches.
    let game = db.with_transaction(|conn| {
        let game = games::create_game_in(
            conn,
            &CreateGame {
                title: title.trim().to_owned(),
                executable_path: None,
                install_folder: None,
                launcher_source: Some(ANDROID_SOURCE.into()),
            },
        )?;
        games::set_launcher_id_in(conn, &game.id, package)
    })?;
    if let Some(png) = png
        && let Err(error) =
            app_icon::add_icon_cover(db, asset_manager, &game.id, icons_dir, package, png)
    {
        warn!("no cover from the icon of {package}: {error}");
    }
    games::get_game(db, &game.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::{APP_ICON_SOURCE, ASSET_CACHE_DIR};
    use crate::db::repo::{devices, game_assets};
    use image::{ImageFormat, Rgba, RgbaImage};

    fn icon_png() -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(96, 96, Rgba([30, 160, 90, 255]))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    #[test]
    fn an_app_becomes_a_game_once_with_its_icon_as_cover() {
        integrity::ledger::act_as(Some(&integrity::ledger::test_pc("phone")));
        let dir = crate::test_support::scratch("phone-games");
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "phone", "android", "0.8.0").unwrap();
        let assets = AssetManager::new(dir.join(ASSET_CACHE_DIR));
        let icons = dir.join("app-icons");

        let game = add(
            &db,
            &assets,
            &icons,
            "com.example.game",
            " Neon Drift ",
            Some(&icon_png()),
        )
        .unwrap();
        assert_eq!(game.title, "Neon Drift");
        assert_eq!(game.launcher_source.as_deref(), Some(ANDROID_SOURCE));
        assert_eq!(
            games::launcher_id(&game).as_deref(),
            Some("com.example.game")
        );
        let covers = game_assets::list_assets_for_game(&db, &game.id).unwrap();
        assert_eq!(covers.len(), 1);
        assert_eq!(covers[0].source, APP_ICON_SOURCE);
        assert!(icons.join("com.example.game.png").is_file());
        assert!(
            game.metadata_json.contains(&covers[0].id),
            "the icon is the cover"
        );

        let again = add(
            &db,
            &assets,
            &icons,
            "com.example.game",
            "Another name",
            None,
        )
        .unwrap();
        assert_eq!(again.id, game.id);
        assert_eq!(games::list_all_games(&db).unwrap().len(), 1);
    }

    #[test]
    fn games_come_first_in_the_offer_and_known_ones_are_marked() {
        integrity::ledger::act_as(Some(&integrity::ledger::test_pc("phone")));
        let dir = crate::test_support::scratch("phone-offer");
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "phone", "android", "0.8.0").unwrap();
        let assets = AssetManager::new(dir.join(ASSET_CACHE_DIR));
        add(&db, &assets, &dir, "com.example.drift", "Drift", None).unwrap();
        // The same app as a game of a tablet, which only that tablet counts.
        let tablet = add(&db, &assets, &dir, "com.example.puzzle", "Puzzle", None).unwrap();
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET origin_device_id = 'tablet' WHERE id = ?1",
                [&tablet.id],
            )?;
            Ok(())
        })
        .unwrap();
        let app = |package: &str, label: &str, game: bool| PhoneApp {
            package: package.into(),
            label: label.into(),
            game,
            in_library: false,
        };

        let offered = offer(
            &db,
            vec![
                app("com.example.chat", "Chat", false),
                app("com.example.puzzle", "puzzle", true),
                app("com.example.drift", "Drift", true),
                app("com.example.atlas", "Atlas", false),
            ],
        )
        .unwrap();
        let order: Vec<(&str, bool)> = offered
            .iter()
            .map(|app| (app.label.as_str(), app.in_library))
            .collect();
        assert_eq!(
            order,
            [
                ("Drift", true),
                ("puzzle", false),
                ("Atlas", false),
                ("Chat", false)
            ]
        );
        assert_eq!(packages(&db).unwrap(), ["com.example.drift"]);
        assert!(find(&db, "com.example.puzzle").unwrap().is_none());
    }

    #[test]
    fn an_icon_that_does_not_read_leaves_the_game_without_a_cover() {
        integrity::ledger::act_as(Some(&integrity::ledger::test_pc("phone")));
        let dir = crate::test_support::scratch("phone-games-broken");
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "phone", "android", "0.8.0").unwrap();
        let assets = AssetManager::new(dir.join(ASSET_CACHE_DIR));

        let game = add(
            &db,
            &assets,
            &dir.join("app-icons"),
            "com.example.puzzle",
            "Puzzle",
            Some(b"no png"),
        )
        .unwrap();
        assert!(
            game_assets::list_assets_for_game(&db, &game.id)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            find(&db, "com.example.puzzle")
                .unwrap()
                .map(|found| found.id),
            Some(game.id)
        );
    }

    #[test]
    fn a_game_whose_package_is_not_written_is_not_added() {
        integrity::ledger::act_as(Some(&integrity::ledger::test_pc("phone")));
        let dir = crate::test_support::scratch("phone-games-unwritten");
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "phone", "android", "0.8.0").unwrap();
        let assets = AssetManager::new(dir.join(ASSET_CACHE_DIR));
        db.with_conn(|conn| {
            conn.execute_batch(
                "CREATE TEMP TRIGGER refuse_package BEFORE UPDATE OF metadata_json ON games
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )?;
            Ok(())
        })
        .unwrap();

        assert!(add(&db, &assets, &dir, "com.example.puzzle", "Puzzle", None).is_err());
        assert!(games::list_all_games(&db).unwrap().is_empty());
    }
}
