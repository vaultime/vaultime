// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The games of a phone: apps the player picked, known by their package.

use std::collections::HashMap;
use std::path::Path;

use log::warn;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::assets::{AssetManager, app_icon};
use crate::constants::ANDROID_SOURCE;
use crate::db::connection::Database;
use crate::db::models::{CreateGame, Game, GameMetadata};
use crate::db::repo::games;
use crate::error::Result;
use crate::integrity;
use crate::playtime::slices;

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
    let mut games = HashMap::new();
    for game in phone_games(conn)? {
        if game.origin.is_none() || game.origin.as_deref() == device_id {
            games.entry(game.package).or_insert(game.id);
        }
    }
    Ok(games)
}

/// A phone game as its row names it.
struct PhoneGame {
    id: String,
    package: String,
    /// The device it came from, None for this device's.
    origin: Option<String>,
}

/// Every phone game that names its package, the first added first.
fn phone_games(conn: &Connection) -> Result<Vec<PhoneGame>> {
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
    Ok(rows
        .into_iter()
        .filter_map(|(id, metadata, origin)| {
            let package = serde_json::from_str::<GameMetadata>(&metadata)
                .ok()?
                .launcher_id
                .filter(|package| !package.is_empty())?;
            Some(PhoneGame {
                id,
                package,
                origin,
            })
        })
        .collect())
}

/// Makes the games other devices recorded for `package` count as `game_id`,
/// a game of this device, each with the games that count as it, so the
/// library shows the app once. Returns how many it linked.
fn link_others_in(conn: &Connection, package: &str, game_id: &str) -> Result<usize> {
    let this = integrity::ledger::this_device().ok();
    let mut linked = 0;
    for other in phone_games(conn)? {
        if other.package == package
            && other.origin.is_some()
            && other.origin != this
            && link_to_ours_in(conn, &other.id, game_id)?
        {
            linked += 1;
        }
    }
    if linked > 0 {
        crate::db::repo::choices::show_all(conn)?;
    }
    Ok(linked)
}

/// Makes `other`, a game of another device, count as the game that `ours`,
/// a game of this device, is shown as, and the games that count as `other`
/// along with it. A game that counts as one of this device already stays
/// as it is linked. Whether it linked.
pub(crate) fn link_to_ours_in(conn: &Connection, other: &str, ours: &str) -> Result<bool> {
    let this = integrity::ledger::this_device().ok();
    let of_this = |id: &str| -> Result<bool> {
        let origin = conn
            .query_row(
                "SELECT origin_device_id FROM games WHERE id = ?1",
                [id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?;
        Ok(origin.is_some_and(|origin| origin.is_none() || origin == this))
    };
    let target = games::shown_id(conn, ours)?;
    let shown = games::shown_id(conn, other)?;
    if shown == target
        || of_this(&shown)?
        || !of_this(&target)?
        || games::shown_id(conn, &target)? != target
    {
        return Ok(false);
    }
    games::relink(conn, &shown, Some(&target))?;
    Ok(true)
}

/// The phone games of `this` device that count as a game another device
/// recorded for the same package, as that device's backup links them, each
/// with that game, the first added first. In such a backup the games of
/// this device name it as the device they came from.
pub(crate) fn linked_to_others_in(conn: &Connection, this: &str) -> Result<Vec<(String, String)>> {
    let phone = phone_games(conn)?;
    let links = games::links_in(conn)?;
    let by_id: HashMap<&str, &PhoneGame> =
        phone.iter().map(|game| (game.id.as_str(), game)).collect();
    Ok(phone
        .iter()
        .filter(|ours| ours.origin.as_deref() == Some(this))
        .filter_map(|ours| {
            let other = by_id.get(links.get(&ours.id)?.as_str())?;
            (other.package == ours.package && other.origin.as_deref() != Some(this))
                .then(|| (ours.id.clone(), other.id.clone()))
        })
        .collect())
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
/// stays the game it is, found in the same transaction that would add it,
/// so a second tap while the first adds it adds nothing. The games other
/// devices recorded for the app count as the new game, see
/// `link_others_in`, and where their time falls is worked out in the same
/// change, so the game comes with it or not at all. Only a game added here
/// links them, so one the player unlinked stays apart. A cover that cannot
/// be made leaves the game without one.
pub fn add(
    db: &Database,
    asset_manager: &AssetManager,
    icons_dir: &Path,
    package: &str,
    title: &str,
    png: Option<&[u8]>,
) -> Result<Game> {
    let this = integrity::ledger::this_device().ok();
    // At once, as a game without its package never matches.
    let added = db.with_transaction(|conn| {
        if let Some(id) = by_package(conn, this.as_deref())?.remove(package) {
            return Ok(Err(id));
        }
        #[cfg(test)]
        if let Some(meanwhile) = ADDING.with(std::cell::RefCell::take) {
            meanwhile();
        }
        let game = games::create_game_in(
            conn,
            &CreateGame {
                title: title.trim().to_owned(),
                executable_path: None,
                install_folder: None,
                launcher_source: Some(ANDROID_SOURCE.into()),
            },
        )?;
        let game = games::set_launcher_id_in(conn, &game.id, package)?;
        if link_others_in(conn, package, &game.id)? > 0 {
            slices::rebuild_for_game_in(conn, &game.id)?;
        }
        Ok(Ok(game))
    })?;
    let game = match added {
        Ok(added) => added,
        Err(known) => return games::get_game(db, &known),
    };
    if let Some(png) = png
        && let Err(error) =
            app_icon::add_icon_cover(db, asset_manager, &game.id, icons_dir, package, png)
    {
        warn!("no cover from the icon of {package}: {error}");
    }
    games::get_game(db, &game.id)
}

#[cfg(test)]
thread_local! {
    /// Runs in `add` between its look for the package and its insert, for
    /// tests of a second tap meanwhile.
    static ADDING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::testing::Pc;
    use crate::backup::{import_local_backup, merge};
    use crate::constants::{APP_ICON_SOURCE, ASSET_CACHE_DIR};
    use crate::db::repo::{devices, game_assets};
    use image::{ImageFormat, Rgba, RgbaImage};

    const DRIFT: &str = "com.example.drift";

    /// A phone restores a backup, which never makes it another device.
    fn restore(phone: &Pc, backup: &Path) {
        phone.act();
        import_local_backup(&phone.db, &phone.assets, &phone.context, backup, false).unwrap();
    }

    fn links_of(pc: &Pc) -> HashMap<String, String> {
        pc.act();
        games::links(&pc.db).unwrap()
    }

    fn shown_of(pc: &Pc) -> Vec<String> {
        pc.act();
        games::list_shown_games(&pc.db)
            .unwrap()
            .into_iter()
            .map(|game| game.id)
            .collect()
    }

    /// Every row of the sessions, their events and the ledger, as text.
    fn history(pc: &Pc) -> Vec<String> {
        pc.db
            .with_conn(|conn| {
                let mut rows = Vec::new();
                for table in ["sessions", "session_events", "ledger_entries"] {
                    let mut stmt =
                        conn.prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))?;
                    let columns = stmt.column_count();
                    let mut query = stmt.query([])?;
                    while let Some(row) = query.next()? {
                        let mut values = vec![table.to_owned()];
                        for column in 0..columns {
                            values.push(format!("{:?}", row.get_ref(column)?));
                        }
                        rows.push(values.join("|"));
                    }
                }
                Ok(rows)
            })
            .unwrap()
    }

    #[test]
    fn second_tap_finds_game() {
        let phone = &Pc::phone("phone");
        let icons = &phone.context.app_dir.join("app-icons");
        let tap = move || {
            phone.act();
            add(&phone.db, &phone.assets, icons, DRIFT, "Neon Drift", None)
                .unwrap()
                .id
        };
        let ids = std::thread::scope(|scope| {
            let (between, looked) = std::sync::mpsc::channel();
            let (go, gone) = std::sync::mpsc::channel::<()>();
            let first = scope.spawn(move || {
                ADDING.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        between.send(()).unwrap();
                        gone.recv().unwrap();
                    }));
                });
                tap()
            });
            // The second tap comes once the first looked for the app and
            // found none, and runs as far as it can before the first goes on.
            looked.recv().unwrap();
            let second = scope.spawn(tap);
            while !second.is_finished() && phone.db.waiting() == 0 {
                std::thread::yield_now();
            }
            go.send(()).unwrap();
            [first.join().unwrap(), second.join().unwrap()]
        });
        assert_eq!(ids[0], ids[1], "the second tap waited and found the game");
        phone.act();
        assert_eq!(games::list_all_games(&phone.db).unwrap().len(), 1);
        assert_eq!(packages(&phone.db).unwrap(), [DRIFT]);
    }

    #[test]
    fn new_phone_takes_old_game() {
        // Restored from the old phone, the game it adds takes the old one in.
        let old = Pc::phone("old-phone");
        let theirs = old.pick(DRIFT);
        old.play(&theirs, 30);
        let new = Pc::phone("new-phone");
        restore(&new, &old.back_up());
        assert_eq!(shown_of(&new), std::slice::from_ref(&theirs));
        let before = history(&new);

        let ours = new.pick(DRIFT);
        assert_ne!(ours, theirs);
        assert_eq!(links_of(&new), HashMap::from([(theirs, ours.clone())]));
        assert_eq!(shown_of(&new), std::slice::from_ref(&ours));
        assert_eq!(history(&new), before, "no session, event or entry changed");
        // The usage history of the new phone counts for its own game.
        let found = find(&new.db, DRIFT).unwrap().map(|game| game.id);
        assert_eq!(found, Some(ours));
    }

    #[test]
    fn failed_slices_add_no_game() {
        let old = Pc::phone("old-phone");
        let theirs = old.pick(DRIFT);
        old.play(&theirs, 30);
        let new = Pc::phone("new-phone");
        restore(&new, &old.back_up());
        // As when the disk is full.
        new.db
            .with_conn(|conn| {
                conn.execute_batch(
                    "CREATE TEMP TRIGGER full BEFORE INSERT ON play_slices
                     BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
                )?;
                Ok(())
            })
            .unwrap();

        let icons = new.context.app_dir.join("app-icons");
        assert!(add(&new.db, &new.assets, &icons, DRIFT, "Neon Drift", None).is_err());
        assert_eq!(shown_of(&new), std::slice::from_ref(&theirs));
        assert!(links_of(&new).is_empty());
    }

    #[test]
    fn merge_links_in_either_order() {
        // Merged before or after the phone picks the app.
        let old = Pc::phone("old-phone");
        let theirs = old.pick(DRIFT);
        old.play(&theirs, 30);
        let backup = old.back_up();

        let merged_first = Pc::phone("merged-first");
        merged_first.merge(&backup, &[]);
        let picked = merged_first.pick(DRIFT);
        assert_eq!(
            links_of(&merged_first),
            HashMap::from([(theirs.clone(), picked)])
        );

        // Picked first, the merge links the old phone's game by its package,
        // also when it comes in by itself.
        let picked_first = Pc::phone("picked-first");
        let ours = picked_first.pick(DRIFT);
        let preview = picked_first.preview(&backup).unwrap();
        let coming = preview
            .games
            .iter()
            .find(|game| game.game_id == theirs)
            .unwrap();
        assert_eq!(coming.counts_as.as_deref(), Some(ours.as_str()));
        assert!(coming.same_app);
        picked_first.act();
        let ctx = &picked_first.context;
        merge::apply_by_itself(&picked_first.db, &picked_first.assets, ctx, &backup, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            links_of(&picked_first),
            HashMap::from([(theirs, ours.clone())])
        );
        assert_eq!(shown_of(&picked_first), [ours]);
    }

    #[test]
    fn unlinked_game_stays_apart() {
        let old = Pc::phone("old-phone");
        let theirs = old.pick(DRIFT);
        old.play(&theirs, 30);
        let new = Pc::phone("new-phone");
        new.merge(&old.back_up(), &[]);
        let ours = new.pick(DRIFT);
        assert_eq!(
            links_of(&new),
            HashMap::from([(theirs.clone(), ours.clone())])
        );
        new.act();
        crate::library::link_game(&new.db, &theirs, None).unwrap();
        let unlinked = new.back_up();

        // Picking the app again, a newer backup of the old phone and a
        // restore all leave the two apart.
        assert_eq!(new.pick(DRIFT), ours);
        old.play(&theirs, 10);
        new.merge(&old.back_up(), &[]);
        assert!(links_of(&new).is_empty());
        restore(&new, &unlinked);
        assert!(links_of(&new).is_empty());
        assert_eq!(shown_of(&new).len(), 2);
    }

    #[test]
    fn only_same_app_links() {
        // PC games that read like the package and another app stay apart.
        // A PC game whose launcher id reads like the package, and one of
        // the same title without an id.
        let desktop = Pc::new("desktop");
        let steam = desktop.game("Neon Drift", Some(DRIFT));
        desktop.play(&steam, 30);
        let plain = desktop.game("Neon Drift", None);
        desktop.play(&plain, 20);
        // Another app of the same name on another phone.
        let old = Pc::phone("old-phone");
        let other_app = old.pick("com.example.drift.hd");
        old.play(&other_app, 10);
        let new = Pc::phone("new-phone");
        new.merge(&desktop.back_up(), &[]);
        new.merge(&old.back_up(), &[]);

        new.pick(DRIFT);
        assert!(links_of(&new).is_empty());
        assert_eq!(shown_of(&new).len(), 4);
    }

    #[test]
    fn old_phones_count_as_one() {
        // Two old phones' games of one app count as the game added here.
        let first = Pc::phone("first-phone");
        let a = first.pick(DRIFT);
        first.play(&a, 30);
        // The second phone took the first one's game in and counts it as
        // its own.
        let second = Pc::phone("second-phone");
        second.merge(&first.back_up(), &[]);
        let b = second.pick(DRIFT);
        second.play(&b, 20);
        assert_eq!(links_of(&second), HashMap::from([(a.clone(), b.clone())]));

        // New phones that took both in by other ways see them as one game
        // alike, whatever the second phone linked.
        let one_way = Pc::phone("one-way");
        one_way.merge(&first.back_up(), &[]);
        one_way.merge(&second.back_up(), &[]);
        let other_way = Pc::phone("other-way");
        other_way.merge(&second.back_up(), &[]);
        assert_eq!(links_of(&one_way).len(), 1);
        assert_eq!(links_of(&one_way), links_of(&other_way));
        for new in [&one_way, &other_way] {
            assert_eq!(shown_of(new).len(), 1);
            let before = history(new);
            let ours = new.pick(DRIFT);
            let links = links_of(new);
            assert_eq!(
                links,
                HashMap::from([(a.clone(), ours.clone()), (b.clone(), ours.clone())])
            );
            assert!(links.values().all(|target| !links.contains_key(target)));
            assert_eq!(shown_of(new), [ours]);
            assert_eq!(history(new), before);
        }
    }

    #[test]
    fn restore_keeps_phone_game_linked() {
        // Only the link by the package stays, a link by hand to another app goes.
        let new = Pc::phone("new-phone");
        let ours = new.pick(DRIFT);
        new.play(&ours, 30);
        let puzzle = new.pick("com.example.puzzle");
        new.play(&puzzle, 15);
        let tablet = Pc::phone("tablet");
        let theirs = tablet.pick(DRIFT);
        tablet.play(&theirs, 20);
        let other_app = tablet.pick("com.example.puzzle.hd");
        tablet.play(&other_app, 10);
        // The tablet links the phone's game by its package, and the player
        // links another one to an app of another package by hand.
        let backup = new.back_up();
        tablet.act();
        merge::apply_by_itself(&tablet.db, &tablet.assets, &tablet.context, &backup, None)
            .unwrap()
            .unwrap();
        tablet.act();
        crate::library::link_game(&tablet.db, &puzzle, Some(&other_app)).unwrap();
        assert_eq!(
            links_of(&tablet),
            HashMap::from([
                (ours.clone(), theirs.clone()),
                (puzzle.clone(), other_app.clone())
            ])
        );

        // Restored on the phone, only the link by the package stays, now
        // to the phone's own game.
        restore(&new, &tablet.back_up());
        assert_eq!(links_of(&new), HashMap::from([(theirs, ours.clone())]));
        assert_eq!(shown_of(&new).len(), 3);
        let found = find(&new.db, DRIFT).unwrap().map(|game| game.id);
        assert_eq!(found, Some(ours));
    }

    #[test]
    fn restore_keeps_first_game_linked() {
        // Two games of one app on this phone, and one of another phone.
        let new = Pc::phone("new-phone");
        let ours = new.pick(DRIFT);
        new.play(&ours, 30);
        // A second game of this phone that names the app, added later.
        let input = CreateGame {
            title: "Neon Drift".into(),
            executable_path: None,
            install_folder: None,
            launcher_source: Some(ANDROID_SOURCE.into()),
        };
        let second = games::create_game(&new.db, &input).unwrap().id;
        games::set_launcher_id(&new.db, &second, DRIFT).unwrap();
        new.db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE games SET created_at = datetime(created_at, '+1 minute') WHERE id = ?1",
                    [&second],
                )?;
                Ok(())
            })
            .unwrap();
        new.play(&second, 15);
        let tablet = Pc::phone("tablet");
        let theirs = tablet.pick(DRIFT);
        tablet.play(&theirs, 20);
        let backup = new.back_up();
        tablet.act();
        merge::apply_by_itself(&tablet.db, &tablet.assets, &tablet.context, &backup, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            links_of(&tablet),
            HashMap::from([
                (ours.clone(), theirs.clone()),
                (second.clone(), theirs.clone())
            ])
        );

        // Restored on the phone, the tablet's game follows the first one,
        // and the second stays as the phone had it.
        restore(&new, &tablet.back_up());
        assert_eq!(links_of(&new), HashMap::from([(theirs, ours.clone())]));
        let mut shown = shown_of(&new);
        shown.sort();
        let mut expected = vec![ours.clone(), second];
        expected.sort();
        assert_eq!(shown, expected);
        let found = find(&new.db, DRIFT).unwrap().map(|game| game.id);
        assert_eq!(found, Some(ours));
    }

    fn icon_png() -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(96, 96, Rgba([30, 160, 90, 255]))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    #[test]
    fn app_becomes_game_once() {
        // Its icon becomes the cover.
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
    fn offer_puts_games_first() {
        // Apps already in the library are marked, a tablet's game is not.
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
    fn unreadable_icon_leaves_no_cover() {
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
    fn unwritten_package_adds_no_game() {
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
