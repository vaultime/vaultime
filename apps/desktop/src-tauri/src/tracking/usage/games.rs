// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The games of a phone: apps the player picked, known by their package.

use std::path::Path;

use log::warn;

use crate::assets::{AssetManager, app_icon};
use crate::constants::ANDROID_SOURCE;
use crate::db::connection::Database;
use crate::db::models::{CreateGame, Game};
use crate::db::repo::games;
use crate::error::Result;
use crate::integrity;

/// The game of this phone for `package`, the first one added where two name
/// it.
pub fn find(db: &Database, package: &str) -> Result<Option<Game>> {
    let this = integrity::ledger::this_device().ok();
    let mut found: Vec<Game> = games::list_all_games(db)?
        .into_iter()
        .filter(|game| {
            game.launcher_source.as_deref() == Some(ANDROID_SOURCE)
                && (game.origin_device_id.is_none() || game.origin_device_id == this)
                && games::launcher_id(game).as_deref() == Some(package)
        })
        .collect();
    found.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    Ok(found.into_iter().next())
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
    let game = games::create_game(
        db,
        &CreateGame {
            title: title.trim().to_owned(),
            executable_path: None,
            install_folder: None,
            launcher_source: Some(ANDROID_SOURCE.into()),
        },
    )?;
    let game = games::set_launcher_id(db, &game.id, package)?;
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
}
