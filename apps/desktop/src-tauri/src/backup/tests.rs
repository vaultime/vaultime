// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::constants::{
    APPEARANCE_ACCENT_SETTING, APPEARANCE_GROUND_SETTING, APPEARANCE_MODE_SETTING, ASSET_CACHE_DIR,
    AUTO_BACKUP_FOLDER_SETTING, BACKGROUND_DIM_SETTING, WINDOW_SIZE_SETTING,
};
use crate::db::models::CreateGame;
use crate::db::repo::{devices, game_assets, games, seen, sessions};

#[test]
fn play_or_change_makes_own() {
    // The change is one the player made to the device's library.
    use crate::backup::testing::Pc;
    use crate::db::repo::annotations;

    // A new install that only found games through its launchers.
    let laptop = Pc::new("laptop-own");
    let hades = laptop.game("Hades", Some("1145360"));
    assert!(!holds_own(&laptop.db).unwrap());
    laptop.act();
    annotations::set_game_status(&laptop.db, &hades, "playing").unwrap();
    assert!(holds_own(&laptop.db).unwrap());
    let backup = laptop.back_up();

    // An install that restores it without going on as the laptop holds the
    // laptop's status, not its own, and play merged from others is theirs.
    let desktop = Pc::new("desktop-own");
    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        false,
    )
    .unwrap();
    desktop.act();
    assert!(!holds_own(&desktop.db).unwrap());
    let deck = Pc::new("deck-own");
    let celeste = deck.game("Celeste", None);
    deck.play(&celeste, 10);
    desktop.merge(&deck.back_up(), &[]);
    assert!(!holds_own(&desktop.db).unwrap());
    let tunic = desktop.game("Tunic", None);
    desktop.play(&tunic, 5);
    assert!(holds_own(&desktop.db).unwrap());
}

#[test]
fn auto_merge_links_not_own() {
    // Removing a game with play of the device's own counts as the player's.
    use crate::backup::merge::GameChoice;
    use crate::backup::testing::Pc;

    let laptop = Pc::new("laptop-links");
    let theirs = laptop.game("Hades", Some("1145360"));
    laptop.play(&theirs, 20);
    let backup = laptop.back_up();
    // The same Steam game found here, which an automatic merge links.
    let desktop = Pc::new("desktop-links");
    let ours = desktop.game("Hades", Some("1145360"));
    desktop.act();
    merge::apply_by_itself(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        None,
    )
    .unwrap()
    .unwrap();
    desktop.act();
    assert_eq!(games::links(&desktop.db).unwrap().get(&theirs), Some(&ours));
    assert!(!holds_own(&desktop.db).unwrap());
    // A link the player picks in a merge is theirs.
    let tower = Pc::new("tower-links");
    let mine = tower.game("Hades", Some("1145360"));
    let choice = GameChoice {
        game_id: theirs.clone(),
        linked_game_id: Some(mine),
    };
    tower.merge(&backup, &[choice]);
    tower.act();
    assert!(holds_own(&tower.db).unwrap());

    // Removing a game with play of this device's own is a change of the
    // player's, so a device that keeps others' play goes on sharing.
    let tunic = desktop.game("Tunic", None);
    desktop.play(&tunic, 5);
    desktop.act();
    games::delete_game(&desktop.db, &tunic).unwrap();
    assert!(holds_own(&desktop.db).unwrap());
}

#[test]
fn old_library_counts_player_rows() {
    // A library from before the note of the player's changes.
    use crate::backup::testing::Pc;
    use crate::db::repo::{annotations, settings};

    let old = Pc::new("old-install");
    let hades = old.game("Hades", Some("1145360"));
    old.act();
    annotations::set_game_status(&old.db, &hades, "playing").unwrap();
    // As a build before the note left it.
    old.db
        .with_conn(|conn| {
            conn.execute(
                "DELETE FROM settings WHERE key = ?1",
                [crate::constants::PLAYER_CHANGES_SETTING],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(!holds_own(&old.db).unwrap());
    old.db
        .with_conn(|conn| settings::note_changes_from_before(conn, "old-install"))
        .unwrap();
    assert!(holds_own(&old.db).unwrap());

    // A new install notes none at its first start, and a status a merge
    // brings later stays another device's.
    let new = Pc::new("new-install");
    let game = new.game("Celeste", Some("504230"));
    new.db
        .with_conn(|conn| settings::note_changes_from_before(conn, "new-install"))
        .unwrap();
    new.db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO game_status_changes (id, game_id, status, changed_at)
                 VALUES ('merged', ?1, 'finished', '2026-11-01T10:00:00Z')",
                [&game],
            )?;
            settings::note_changes_from_before(conn, "new-install")
        })
        .unwrap();
    new.act();
    assert!(!holds_own(&new.db).unwrap());
}

#[test]
fn library_edits_are_players_own() {
    use crate::backup::testing::Pc;
    use crate::db::models::UpdateGame;
    use crate::db::repo::annotations;

    type Edit = fn(&Pc, &str);
    let edits: [(&str, Edit); 6] = [
        ("title", |pc, game| {
            let input = UpdateGame {
                title: Some("Hades II".into()),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
                is_hidden: None,
            };
            games::update_game(&pc.db, game, &input).unwrap();
        }),
        ("favorite", |pc, game| {
            games::set_favorite(&pc.db, game, true).unwrap();
        }),
        ("steps aside", |pc, game| {
            games::set_steps_aside(&pc.db, game, true).unwrap();
        }),
        ("note", |pc, game| {
            devices::ensure_device(&pc.db, "laptop", "linux", "0.4.0").unwrap();
            let session = sessions::create_session(&pc.db, game, "laptop").unwrap();
            annotations::set_session_note(&pc.db, &session.id, "With friends").unwrap();
        }),
        ("link", |pc, game| {
            let copy = pc.game("Hades GOG", None);
            pc.act();
            games::link_game(&pc.db, &copy, Some(game)).unwrap();
        }),
        ("game", |pc, _| {
            let input = CreateGame {
                title: "Outer Wilds".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            };
            games::create_game(&pc.db, &input).unwrap();
        }),
    ];
    for (what, edit) in edits {
        let pc = Pc::new(&format!("edit-{}", what.replace(' ', "-")));
        let game = pc.game("Hades", None);
        assert!(!holds_own(&pc.db).unwrap(), "{what}");
        pc.act();
        edit(&pc, &game);
        assert!(holds_own(&pc.db).unwrap(), "{what}");
    }
}

#[test]
fn backup_leaves_seen_programs_out() {
    let db = crate::playtime::testing::database();
    seen::add_front_time(&db, "C:/Games/Tunic/Tunic.exe", "Tunic", 900).unwrap();
    let folder = crate::test_support::scratch("snapshot");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join(DATABASE_FILE);
    export_database_snapshot(&db, &file).unwrap();
    let count: i64 = Connection::open(&file)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM seen_programs", [], |row| row.get(0))
        .unwrap();
    let files = fs::read_dir(&folder).unwrap().count();
    fs::remove_dir_all(&folder).ok();
    assert_eq!(
        (count, files),
        (0, 1),
        "no rows and no journal left beside it"
    );
    assert_eq!(
        seen::list(&db, 0).unwrap().len(),
        1,
        "this PC keeps its own"
    );
}

#[test]
fn restores_backup_predating_table() {
    let (_scratch, context) = test_paths();
    let db = Database::open(&context.app_dir.join("vaultime.db")).unwrap();
    let game = games::create_game(
        &db,
        &CreateGame {
            title: "Old Game".into(),
            executable_path: Some("/games/old.exe".into()),
            install_folder: None,
            launcher_source: Some("steam".into()),
        },
    )
    .unwrap();
    crate::db::repo::earlier_playtime::replace_earlier_playtime(
        &db,
        &[crate::db::models::EarlierPlaytime {
            game_id: game.id.clone(),
            source: "steam".into(),
            launcher_minutes: 60,
            tracked_before_ms: 0,
            earlier_ms: 0,
            last_played_at: None,
            imported_at: "2026-09-30T10:00:00Z".into(),
        }],
    )
    .unwrap();

    // A backup from before the table existed.
    let old_path = context.app_dir.join("old.db");
    export_database_snapshot(&db, &old_path).unwrap();
    Connection::open(&old_path)
        .unwrap()
        .execute_batch("DROP TABLE earlier_playtime;")
        .unwrap();

    restore_database_snapshot(&db, &old_path).unwrap();
    assert_eq!(games::list_all_games(&db).unwrap().len(), 1);
    assert!(
        crate::db::repo::earlier_playtime::list_earlier_playtime(&db)
            .unwrap()
            .is_empty()
    );
    drop(db);
    fs::remove_dir_all(&context.app_dir).ok();
}

#[test]
fn restore_forgets_checks_first() {
    // The checks go before the restored rows can be read.
    let (_scratch, context) = test_paths();
    let db = Database::open(&context.app_dir.join("vaultime.db")).unwrap();
    devices::ensure_device(&db, &context.device_id, "linux", "0.1.0").unwrap();
    let game = games::create_game(
        &db,
        &CreateGame {
            title: "Game".into(),
            executable_path: Some("/games/game.exe".into()),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap();
    let session = sessions::create_session(&db, &game.id, &context.device_id).unwrap();
    sessions::end_session(&db, &session.id, 60_000, 60_000, 0, integrity::STATUS_LOCAL).unwrap();
    let copy = context.app_dir.join("copy.db");
    export_database_snapshot(&db, &copy).unwrap();
    let all_remembered = |db: &Database| {
        sessions::list_sessions_checked(db, sessions::Checks::Remembered)
            .unwrap()
            .1
            .is_empty()
    };
    // Other tests forget remembered checks at any time.
    let generation = integrity::check_generation();
    sessions::list_all_sessions(&db).unwrap();
    let remembered = all_remembered(&db);
    if integrity::check_generation() == generation {
        assert!(remembered);
    }

    // The same rows again, under the numbers they had.
    restore_database_snapshot(&db, &copy).unwrap();
    assert!(!all_remembered(&db));
    drop(db);
    fs::remove_dir_all(&context.app_dir).ok();
}

#[test]
fn restore_commits_with_slices() {
    use crate::constants::{PLAY_SLICES_VERSION, PLAY_SLICES_VERSION_SETTING};
    use crate::db::repo::settings::get_setting;

    let (_scratch, context) = test_paths();
    let db = Database::open(&context.app_dir.join("vaultime.db")).unwrap();
    devices::ensure_device(&db, &context.device_id, "linux", "0.1.0").unwrap();
    let game = games::create_game(
        &db,
        &CreateGame {
            title: "Game".into(),
            executable_path: Some("/games/game.exe".into()),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap();
    let session = sessions::create_session(&db, &game.id, &context.device_id).unwrap();
    sessions::end_session(&db, &session.id, 60_000, 60_000, 0, integrity::STATUS_LOCAL).unwrap();
    let copy = context.app_dir.join("copy.db");
    export_database_snapshot(&db, &copy).unwrap();
    games::delete_game(&db, &game.id).unwrap();
    let counted = |db: &Database| -> i64 {
        db.with_conn(|conn| {
            conn.query_row(
                "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices",
                [],
                |row| row.get(0),
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap()
    };
    let slices = |trigger: &str| {
        db.with_conn(|conn| conn.execute_batch(trigger).map_err(crate::db::repo::map_db))
            .unwrap();
    };

    // As when the disk is full: nothing of the backup comes in.
    slices(
        "CREATE TEMP TRIGGER full BEFORE INSERT ON play_slices
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    );
    assert!(restore_database_snapshot(&db, &copy).is_err());
    assert!(games::get_game(&db, &game.id).is_err());
    slices("DROP TRIGGER full;");

    restore_database_snapshot(&db, &copy).unwrap();
    assert!(games::get_game(&db, &game.id).is_ok());
    assert_eq!(counted(&db), 60_000);
    assert_eq!(
        get_setting(&db, PLAY_SLICES_VERSION_SETTING).unwrap(),
        Some(PLAY_SLICES_VERSION.to_string())
    );
    drop(db);
    fs::remove_dir_all(&context.app_dir).ok();
}

/// A data folder of its own for a PC that acts as `test-device`.
fn test_paths() -> (crate::test_support::Scratch, AppContext) {
    integrity::ledger::act_as(Some(&integrity::ledger::test_pc("test-device")));
    let root = crate::test_support::scratch("backup-test");
    fs::create_dir_all(&root).unwrap();
    let context = AppContext {
        app_dir: root.to_path_buf(),
        device_id: "test-device".into(),
        app_version: "0.1.0".into(),
    };
    (root, context)
}

#[test]
fn snapshot_reads_without_database_lock() {
    let (_scratch, context) = test_paths();
    let db = Database::open(&context.app_dir.join(DATABASE_FILE)).unwrap();
    let destination = context.app_dir.join("snapshot.db");
    // The tracker and the window keep the lock meanwhile, a snapshot that
    // waited for it would never finish here.
    db.with_conn(|_| export_database_snapshot(&db, &destination))
        .unwrap();
    assert_eq!(summarize_database(&destination).unwrap(), (0, 0, 0));
    drop(db);
    fs::remove_dir_all(&context.app_dir).unwrap();
}

#[test]
fn checksum_changes_with_file_inventory() {
    let files = vec![BackupFileEntry {
        path: "vaultime.db".into(),
        bytes: 42,
        sha256: "abc".into(),
    }];
    let first = compute_overall_checksum(
        "backup",
        "2026-01-01T00:00:00.000Z",
        "0.1.0",
        "device",
        &["0001_initial_schema".into()],
        &files,
    );
    let second = compute_overall_checksum(
        "backup",
        "2026-01-01T00:00:00.000Z",
        "0.1.0",
        "device",
        &["0001_initial_schema".into()],
        &[BackupFileEntry {
            path: "vaultime.db".into(),
            bytes: 43,
            sha256: "abc".into(),
        }],
    );
    assert_ne!(first, second);
}

/// A database as a newer Vaultime of the same backup version left it,
/// after `change` ran on it.
fn newer_database(change: &str) -> (crate::test_support::Scratch, PathBuf) {
    let folder = crate::test_support::scratch("newer-backup");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(DATABASE_FILE);
    drop(Database::open(&path).unwrap());
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(change).unwrap();
    conn.execute(
        "INSERT INTO _migrations (name) VALUES ('9999_from_the_future')",
        [],
    )
    .unwrap();
    (folder, path)
}

fn index_names(db: &Database) -> Vec<String> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL ORDER BY name",
        )?;
        let names = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(names)
    })
    .unwrap()
}

#[test]
fn newer_backup_moving_indexes_opens() {
    // It opens with this version's indexes and migration names.
    let fresh = Database::open_in_memory().unwrap();
    let ours = index_names(&fresh);
    let (_scratch, path) = newer_database(&format!(
        "CREATE INDEX future_index ON games(title); DROP INDEX {};",
        ours[0]
    ));

    let staged = open_staged_database(&path, "backup-device").unwrap();
    assert_eq!(index_names(&staged), ours);
    let migrations = list_applied_migrations(&staged).unwrap();
    assert_eq!(
        migrations,
        crate::db::migrate::known_migrations().collect::<Vec<_>>()
    );
}

/// The stand-in game `id` of the staged backup `staged`, if it is one, and
/// the platform of the device `device` with whether it counts as merged.
fn stand_ins(staged: &Database, id: &str, device: &str) -> (bool, (String, bool)) {
    let game = games::get_game(staged, id).is_ok_and(|game| {
        game.title == crate::db::dangling::STAND_IN_TITLE && games::is_stand_in(&game)
    });
    let device = staged
        .with_conn(|conn| {
            conn.query_row(
                "SELECT platform, merged_at IS NOT NULL FROM devices WHERE id = ?1",
                [device],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    (game, device)
}

/// Rows of a session whose game and device a backup does not hold, and an
/// image of a game it never held, which only a database written with
/// foreign keys off can keep, and the session's game id `game`.
fn dangling_rows(game: &str) -> String {
    format!(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO sessions (id, game_id, device_id, started_at_wall)
             VALUES ('session-1', '{game}', 'gone-device', '2026-12-01T20:00:00.000Z');
         INSERT INTO session_events (id, session_id, sequence, event_type, event_time_wall)
             VALUES ('event-1', 'session-1', 1, 'started', '2026-12-01T20:00:00.000Z');
         INSERT INTO game_assets (id, game_id, asset_type, source, file_path)
             VALUES ('asset-1', 'never', 'cover', 'local_import', 'cover.png');"
    )
}

#[test]
fn dangling_rows_get_stand_ins() {
    let folder = crate::test_support::scratch("dangling-backup");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(DATABASE_FILE);
    drop(Database::open(&path).unwrap());
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.execute_batch(&dangling_rows("gone-game")).unwrap();
    drop(raw);
    let staged = open_staged_database(&path, "backup-device").unwrap();
    let platform = crate::constants::STAND_IN_PLATFORM.to_owned();
    assert_eq!(
        stand_ins(&staged, "gone-game", "gone-device"),
        (true, (platform, true))
    );
    // The image of a game nothing else names goes, and the session stays.
    let counts: (i64, i64) = staged
        .with_conn(|conn| {
            conn.query_row(
                "SELECT (SELECT COUNT(*) FROM game_assets),
                        (SELECT COUNT(*) FROM session_events WHERE session_id = 'session-1')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    assert_eq!(counts, (0, 1));

    // A game id that is no plain name stays refused as a stand-in too.
    let odd = folder.join("odd.db");
    drop(Database::open(&odd).unwrap());
    let raw = rusqlite::Connection::open(&odd).unwrap();
    raw.execute_batch(&dangling_rows("../gone")).unwrap();
    drop(raw);
    let refused = open_staged_database(&odd, "backup-device")
        .err()
        .unwrap()
        .to_string();
    assert!(refused.contains("game id"), "{refused}");
}

#[test]
fn old_backup_gets_stand_ins() {
    // A database of a version before earlier playtime, links between games
    // and merged PCs, which lacks their tables and columns.
    let folder = crate::test_support::scratch("dangling-old-backup");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(DATABASE_FILE);
    let raw = rusqlite::Connection::open(&path).unwrap();
    crate::db::migrate::apply_before(&raw, "0005").unwrap();
    raw.execute_batch(&dangling_rows("gone-game")).unwrap();
    drop(raw);
    let staged = open_staged_database(&path, "backup-device").unwrap();
    let platform = crate::constants::STAND_IN_PLATFORM.to_owned();
    assert_eq!(
        stand_ins(&staged, "gone-game", "gone-device"),
        (true, (platform, true))
    );
    let game = games::get_game(&staged, "gone-game").unwrap();
    assert_eq!(game.origin_device_id, None);
    // Named once the version that had no names was migrated.
    let name = staged.with_conn(|conn| devices::name_of(conn, "gone-device"));
    assert_eq!(
        name.unwrap(),
        Some(crate::db::dangling::stand_in_device_name())
    );
}

#[test]
fn restore_takes_known_devices() {
    use crate::backup::testing::{Pc, reseal};
    let laptop = Pc::new("laptop-known");
    let tunic = laptop.game("Tunic", None);
    laptop.play(&tunic, 15);
    let deck = Pc::new("deck-known");
    let celeste = deck.game("Celeste", None);
    deck.play(&celeste, 20);
    let desktop = Pc::new("desktop-known");
    desktop.merge(&laptop.back_up(), &[]);
    desktop.merge(&deck.back_up(), &[]);
    let hades = desktop.game("Hades", None);
    desktop.play(&hades, 10);
    // The deck has no name here.
    desktop
        .db
        .with_conn(|conn| {
            conn.execute("UPDATE devices SET name = NULL WHERE id = 'deck-known'", [])
                .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    // Its own backup, which a restore with an earlier version left without
    // the rows of all three PCs.
    let backup = desktop.back_up();
    let raw = rusqlite::Connection::open(backup.join(DATABASE_FILE)).unwrap();
    raw.execute_batch("PRAGMA foreign_keys=OFF; DELETE FROM devices;")
        .unwrap();
    drop(raw);
    reseal(&backup);
    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        false,
    )
    .unwrap();
    // The stand-ins take what this PC knew of the laptop and of itself.
    let listed = devices::list_devices(&desktop.db).unwrap();
    let platform = |id: &str| {
        let device = listed.iter().find(|device| device.id == id).unwrap();
        (device.platform.clone(), device.merged_at.is_some())
    };
    assert_eq!(platform("laptop-known"), ("linux".to_owned(), true));
    assert_eq!(
        platform("desktop-known"),
        (std::env::consts::OS.to_owned(), false)
    );
    // Their names too, not those of stand-ins.
    let name = |id: &str| {
        let device = listed.iter().find(|device| device.id == id).unwrap();
        device.name.clone().unwrap()
    };
    assert_eq!(name("laptop-known"), "laptop-known");
    assert!(!name("desktop-known").contains("not in the backup"));
    let deck = listed.iter().find(|device| device.id == "deck-known");
    assert_eq!(deck.unwrap().name, None);
}

/// The row of the session `id` in `db`.
fn stored(db: &Database, id: &str) -> crate::db::models::Session {
    db.with_conn(|conn| sessions::stored_session(conn, id).map_err(crate::db::repo::map_db))
        .unwrap()
}

#[test]
fn merge_rebuilds_relayed_play() {
    use crate::backup::testing::{Pc, reseal};
    // The laptop's backup lost the row of a session, which the laptop's
    // ledger in it still pins.
    let laptop = Pc::new("laptop-relayed");
    let tunic = laptop.game("Tunic", None);
    let session = laptop.play(&tunic, 15);
    let runtime = stored(&laptop.db, &session).runtime_ms;
    let backup = laptop.back_up();
    let raw = rusqlite::Connection::open(backup.join(DATABASE_FILE)).unwrap();
    raw.execute_batch(&format!(
        "PRAGMA foreign_keys=OFF; DELETE FROM sessions WHERE id = '{session}';"
    ))
    .unwrap();
    drop(raw);
    reseal(&backup);
    // The desktop takes the session in as the laptop recorded it.
    let desktop = Pc::new("desktop-relayed");
    desktop.merge(&backup, &[]);
    let merged = stored(&desktop.db, &session);
    assert_eq!(
        (merged.game_id.as_str(), merged.runtime_ms),
        (tunic.as_str(), runtime)
    );
    assert_eq!(desktop.status(&session), crate::integrity::STATUS_LOCAL);
}

/// A backup of `pc` that a restore with an earlier version left without
/// the rows of its game `game` and of `pc` itself.
fn backup_lacking(pc: &crate::backup::testing::Pc, game: &str) -> PathBuf {
    let backup = pc.back_up();
    let raw = rusqlite::Connection::open(backup.join(DATABASE_FILE)).unwrap();
    raw.execute_batch(&format!(
        "PRAGMA foreign_keys=OFF;
         DELETE FROM games WHERE id = '{game}';
         DELETE FROM devices WHERE id = '{}';",
        pc.context.device_id
    ))
    .unwrap();
    drop(raw);
    crate::backup::testing::reseal(&backup);
    backup
}

#[test]
fn merged_stand_ins_numbered() {
    use crate::backup::testing::Pc;
    let desktop = Pc::new("desktop-numbered");
    // Its own play of a game the library lacks has a stand-in already.
    let hades = desktop.game("Hades", None);
    desktop.play(&hades, 10);
    desktop
        .db
        .with_conn(|conn| {
            conn.execute_batch(&format!(
                "PRAGMA foreign_keys=OFF; DELETE FROM games WHERE id = '{hades}'; PRAGMA foreign_keys=ON;"
            ))
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    crate::db::dangling::fill(&desktop.db).unwrap();
    // Two PCs whose backups each name their stand-ins from the first on.
    let mut merged = Vec::new();
    for name in ["laptop-numbered", "deck-numbered"] {
        let pc = Pc::new(name);
        let game = pc.game("Tunic", None);
        pc.play(&game, 15);
        desktop.merge(&backup_lacking(&pc, &game), &[]);
        merged.push(game);
    }
    let title = |id: &str| games::get_game(&desktop.db, id).unwrap().title;
    let name = |id: &str| {
        desktop
            .db
            .with_conn(|conn| devices::name_of(conn, id))
            .unwrap()
            .unwrap()
    };
    let first = crate::db::dangling::STAND_IN_TITLE;
    let first_pc = crate::db::dangling::stand_in_device_name();
    // Here they follow those that were here before them.
    assert_eq!(title(&hades), first);
    assert_eq!(title(&merged[0]), format!("{first} 2"));
    assert_eq!(title(&merged[1]), format!("{first} 3"));
    assert_eq!(name("laptop-numbered"), first_pc);
    assert_eq!(name("deck-numbered"), format!("{first_pc} 2"));
}

#[test]
fn staged_stand_in_takes_backup_device() {
    let folder = crate::test_support::scratch("dangling-origin");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(DATABASE_FILE);
    drop(Database::open(&path).unwrap());
    let raw = rusqlite::Connection::open(&path).unwrap();
    // Play of one game on another device first and later on the backup's,
    // and of another game on the other device alone.
    raw.execute_batch(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO sessions (id, game_id, device_id, started_at_wall) VALUES
             ('first', 'shared-game', 'other-device', '2026-12-01T20:00:00.000Z'),
             ('later', 'shared-game', 'backup-device', '2026-12-02T20:00:00.000Z'),
             ('alone', 'other-game', 'other-device', '2026-12-03T20:00:00.000Z');",
    )
    .unwrap();
    drop(raw);
    let staged = open_staged_database(&path, "backup-device").unwrap();
    let origin = |id: &str| games::get_game(&staged, id).unwrap().origin_device_id;
    assert_eq!(origin("shared-game"), None);
    assert_eq!(origin("other-game").as_deref(), Some("other-device"));
}

#[test]
fn no_takeover_of_stand_in() {
    use crate::backup::testing::{Pc, reseal};
    // A phone's backup without the phone's row, so its stand-in hides that
    // it is a phone, which goes on under its id.
    let phone = Pc::phone("phone-hidden");
    phone.pick("com.example.drift");
    let backup = phone.back_up();
    let raw = rusqlite::Connection::open(backup.join(DATABASE_FILE)).unwrap();
    raw.execute_batch("PRAGMA foreign_keys=OFF; DELETE FROM devices WHERE id = 'phone-hidden';")
        .unwrap();
    drop(raw);
    reseal(&backup);
    let fresh = Pc::new("fresh-hidden");
    fresh.act();
    let inspected = inspect_local_backup(&fresh.db, &backup).unwrap();
    assert_eq!(inspected.continues_as, None);
    let restored =
        import_local_backup(&fresh.db, &fresh.assets, &fresh.context, &backup, true).unwrap();
    assert_eq!(restored.continues_as, None);
    fresh.act();
    assert_eq!(
        crate::integrity::ledger::this_device().unwrap(),
        "fresh-hidden"
    );
}

#[test]
fn restore_takes_known_games() {
    use crate::backup::testing::Pc;
    let desktop = Pc::new("desktop-known-games");
    let hades = desktop.game("Hades", None);
    desktop.play(&hades, 10);
    let backup = backup_lacking(&desktop, &hades);
    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        false,
    )
    .unwrap();
    // The stand-in took what this PC knew of its own game, so it stays
    // tracked here.
    let game = games::get_game(&desktop.db, &hades).unwrap();
    assert!(!games::is_stand_in(&game));
    assert_eq!(
        (
            game.title.as_str(),
            game.executable_path.as_deref(),
            game.origin_device_id.as_deref()
        ),
        ("Hades", Some("/games/Hades.exe"), None)
    );
}

#[test]
fn newer_changed_table_is_refused() {
    // It is refused as the backup of a newer Vaultime.
    let (_scratch, path) = newer_database("ALTER TABLE games ADD COLUMN future TEXT;");
    let refused = open_staged_database(&path, "backup-device")
        .err()
        .unwrap()
        .to_string();
    assert!(refused.contains("newer Vaultime"), "{refused}");
}

#[test]
fn higher_backup_version_is_refused() {
    let (_scratch, context) = test_paths();
    let db = Database::open(&context.app_dir.join(DATABASE_FILE)).unwrap();
    let assets = AssetManager::new(context.app_dir.join(ASSET_CACHE_DIR));
    let exports = context.app_dir.join("exports");
    fs::create_dir_all(&exports).unwrap();
    let backup = export_local_backup(&db, &assets, &context, &exports).unwrap();
    let backup_dir = PathBuf::from(&backup.backup_path);
    assert!(load_and_validate_manifest(&backup_dir).is_ok());
    let manifest_path = backup_dir.join(BACKUP_MANIFEST_FILE);
    let manifest = fs::read_to_string(&manifest_path).unwrap();
    let current = format!("\"backup_version\": {BACKUP_VERSION}");
    assert!(manifest.contains(&current));
    let higher = format!("\"backup_version\": {}", BACKUP_VERSION + 1);
    fs::write(&manifest_path, manifest.replace(&current, &higher)).unwrap();
    let refused = load_and_validate_manifest(&backup_dir)
        .err()
        .unwrap()
        .to_string();
    assert!(refused.contains("newer Vaultime"), "{refused}");
}

#[test]
fn export_import_roundtrip_restores_data() {
    let (_scratch, context) = test_paths();
    let asset_cache_dir = context.app_dir.join("asset-cache");
    let db = Database::open(&context.app_dir.join("vaultime.db")).unwrap();
    devices::ensure_device(&db, &context.device_id, "linux", &context.app_version).unwrap();

    let game = games::create_game(
        &db,
        &CreateGame {
            title: "Roundtrip Game".into(),
            executable_path: Some("/games/roundtrip.exe".into()),
            install_folder: Some("/games".into()),
            launcher_source: None,
        },
    )
    .unwrap();
    let session = sessions::create_session(&db, &game.id, &context.device_id).unwrap();
    sessions::end_session(
        &db,
        &session.id,
        60_000,
        45_000,
        15_000,
        integrity::STATUS_LOCAL,
    )
    .unwrap();

    let cached_asset_path = asset_cache_dir.join(&game.id).join("asset-1.png");
    fs::create_dir_all(cached_asset_path.parent().unwrap()).unwrap();
    fs::write(&cached_asset_path, b"vaultime").unwrap();
    game_assets::create_asset(
        &db,
        &game.id,
        "cover",
        "user_picked",
        "/games/cover.png",
        Some(&cached_asset_path.to_string_lossy()),
        Some("asset-hash"),
    )
    .unwrap();

    let exports_root = context.app_dir.join("exports");
    fs::create_dir_all(&exports_root).unwrap();
    let asset_manager = AssetManager::new(asset_cache_dir.clone());
    let backup = export_local_backup(&db, &asset_manager, &context, &exports_root).unwrap();

    games::delete_game(&db, &game.id).unwrap();
    assert!(games::list_all_games(&db).unwrap().is_empty());

    import_local_backup(
        &db,
        &asset_manager,
        &context,
        Path::new(&backup.backup_path),
        true,
    )
    .unwrap();

    let restored_games = games::list_all_games(&db).unwrap();
    assert_eq!(restored_games.len(), 1);
    let restored_assets = game_assets::list_assets_for_game(&db, &game.id).unwrap();
    assert_eq!(restored_assets.len(), 1);
    let restored_path = restored_assets[0].cache_path.as_deref().unwrap();
    assert!(restored_path.starts_with(&*asset_cache_dir.to_string_lossy()));
    assert!(Path::new(restored_path).is_file());
    assert!(fs::read_dir(&context.app_dir).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".restore-")
    }));

    // Windows cannot delete the folder while the database is open.
    drop(db);
    fs::remove_dir_all(&context.app_dir).unwrap();
}

/// A library with one game, one cached cover and a backup of it.
struct Fixture {
    context: AppContext,
    db: Database,
    assets: AssetManager,
    game_id: String,
    backup_dir: PathBuf,
    /// Last, so the database has closed when the folder goes.
    _folder: crate::test_support::Scratch,
}

impl Fixture {
    fn new() -> Self {
        let (folder, context) = test_paths();
        let db = Database::open(&context.app_dir.join("vaultime.db")).unwrap();
        devices::ensure_device(&db, &context.device_id, "linux", &context.app_version).unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Fixture Game".into(),
                executable_path: Some("/games/fixture.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let cache_dir = context.app_dir.join("asset-cache");
        let cover = cache_dir.join(&game.id).join("cover.png");
        fs::create_dir_all(cover.parent().unwrap()).unwrap();
        fs::write(&cover, b"cover").unwrap();
        game_assets::create_asset(
            &db,
            &game.id,
            "cover",
            "user_picked",
            "/games/cover.png",
            Some(&cover.to_string_lossy()),
            Some("cover-hash"),
        )
        .unwrap();
        Self {
            context,
            db,
            assets: AssetManager::new(cache_dir),
            game_id: game.id,
            backup_dir: PathBuf::new(),
            _folder: folder,
        }
    }

    fn back_up(mut self) -> Self {
        let exports = self.context.app_dir.join("exports");
        fs::create_dir_all(&exports).unwrap();
        let backup = export_local_backup(&self.db, &self.assets, &self.context, &exports).unwrap();
        self.backup_dir = PathBuf::from(backup.backup_path);
        self
    }

    /// Changes the backup the way someone crafting one could, checksums included.
    fn tamper(&self, change: impl FnOnce(&mut LocalBackupManifest, &Connection)) {
        let manifest_path = self.backup_dir.join(BACKUP_MANIFEST_FILE);
        let mut manifest: LocalBackupManifest =
            serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        let conn = Connection::open(self.backup_dir.join(DATABASE_FILE)).unwrap();
        change(&mut manifest, &conn);
        drop(conn);
        manifest.files = collect_backup_files(&self.backup_dir)
            .unwrap()
            .into_iter()
            .filter(|file| file.path != BACKUP_MANIFEST_FILE)
            .collect();
        manifest.overall_checksum = compute_overall_checksum(
            &manifest.backup_id,
            &manifest.created_at,
            &manifest.app_version,
            &manifest.source_device_id,
            &manifest.schema_migrations,
            &manifest.files,
        );
        write_manifest(&self.backup_dir, &manifest).unwrap();
    }

    fn restore(&self) -> Result<LocalBackupSummary> {
        import_local_backup(
            &self.db,
            &self.assets,
            &self.context,
            &self.backup_dir,
            true,
        )
    }

    fn finish(self) {
        drop(self.db);
        fs::remove_dir_all(&self.context.app_dir).ok();
    }
}

#[test]
fn swap_waits_for_moving_image() {
    // A restore swaps the artwork only while no image moves into it.
    let fixture = Fixture::new().back_up();
    std::thread::scope(|scope| {
        // A thumbnail moves into the cache.
        let moving_in = crate::assets::swapping_cache();
        let (events, event) = std::sync::mpsc::channel();
        let fixture = &fixture;
        let restoring = scope.spawn(move || {
            let waits = events.clone();
            crate::assets::SWAP_WAITING.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    let _ = waits.send(false);
                }));
            });
            let restored = fixture.restore().is_ok();
            let _ = events.send(true);
            restored
        });
        // The restore waits for the move, or went ahead without.
        let swapped_first = event.recv().unwrap();
        drop(moving_in);
        assert!(
            !swapped_first,
            "the artwork was swapped while an image moved in"
        );
        assert!(restoring.join().unwrap());
    });
    fixture.finish();
}

#[test]
fn restore_saves_replaced_data_first() {
    let fixture = Fixture::new().back_up();
    games::create_game(
        &fixture.db,
        &CreateGame {
            title: "Played after the backup".into(),
            executable_path: Some("/games/later.exe".into()),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap();
    // Also while daily backups are off.
    crate::db::repo::settings::set_setting(
        &fixture.db,
        crate::constants::AUTO_BACKUP_ENABLED_SETTING,
        "false",
    )
    .unwrap();

    fixture.restore().unwrap();
    assert_eq!(games::list_all_games(&fixture.db).unwrap().len(), 1);
    let data = fixture
        .context
        .app_dir
        .join(crate::constants::AUTO_BACKUP_DIR);
    let saved: Vec<PathBuf> = fs::read_dir(&data)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(saved.len(), 1);
    assert!(
        saved[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(crate::constants::RESTORE_SAFETY_BACKUP_PREFIX)
    );
    assert_eq!(read_manifest(&saved[0]).unwrap().games_count, 2);
    let noted = crate::db::repo::backup_snapshots::list_snapshots(&fixture.db, 10).unwrap();
    assert!(
        noted
            .iter()
            .any(|snapshot| snapshot.restore_point_label.as_deref() == Some("Before a restore")),
        "the restored history names it"
    );

    // A new database has nothing to keep.
    let (_scratch, context) = test_paths();
    let fresh = Database::open(&context.app_dir.join(DATABASE_FILE)).unwrap();
    let assets = AssetManager::new(context.app_dir.join("asset-cache"));
    import_local_backup(&fresh, &assets, &context, &fixture.backup_dir, false).unwrap();
    assert!(
        !context
            .app_dir
            .join(crate::constants::AUTO_BACKUP_DIR)
            .exists()
    );
    drop(fresh);
    fixture.finish();
}

#[test]
fn crafted_backup_id_cannot_escape() {
    // The id is crafted to reach outside the app folder.
    let fixture = Fixture::new().back_up();
    // Where the crafted id pointed the staging folder: next to it, not inside it.
    let victim = fixture.context.app_dir.join("victim");
    fs::create_dir_all(&victim).unwrap();
    fs::write(victim.join("keep.txt"), b"keep").unwrap();
    fixture.tamper(|manifest, _| manifest.backup_id = "x/../victim".into());

    assert!(fixture.restore().is_err());
    assert!(victim.join("keep.txt").is_file());
    fixture.finish();
}

#[test]
fn refuses_path_as_game_id() {
    // The refused restore changes nothing here.
    let fixture = Fixture::new().back_up();
    fixture.tamper(|_, conn| {
        conn.execute_batch(
            "PRAGMA foreign_keys=OFF; UPDATE game_assets SET game_id = '../../elsewhere';",
        )
        .unwrap();
    });
    games::update_game(
        &fixture.db,
        &fixture.game_id,
        &crate::db::models::UpdateGame {
            title: Some("Renamed here".into()),
            executable_path: None,
            install_folder: None,
            launcher_source: None,
            is_hidden: None,
        },
    )
    .unwrap();

    assert!(fixture.restore().is_err());
    // A merge refuses it too.
    let merging =
        crate::backup::merge::preview(&fixture.db, &fixture.context, &fixture.backup_dir, false)
            .unwrap_err();
    assert!(merging.to_string().contains("not used"), "{merging}");
    let game = games::get_game(&fixture.db, &fixture.game_id).unwrap();
    assert_eq!(game.title, "Renamed here");
    assert!(
        fixture
            .assets
            .cache_dir()
            .join(&fixture.game_id)
            .join("cover.png")
            .is_file()
    );
    fixture.finish();
}

#[test]
fn update_repairs_far_clocks() {
    use crate::db::repo::clock;
    let fixture = Fixture::new();
    let game = &fixture.game_id;
    let other = games::create_game(
        &fixture.db,
        &CreateGame {
            title: "Other Game".into(),
            executable_path: Some("/games/other.exe".into()),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap()
    .id;
    let session = sessions::create_session(&fixture.db, game, &fixture.context.device_id)
        .unwrap()
        .id;
    // Rows an earlier version took from a backup without checking their
    // clocks, in a library the repair has not run on yet.
    fixture
        .db
        .with_conn(|conn| {
            conn.execute_batch(&format!(
                "INSERT INTO game_status_changes (id, game_id, status, changed_at, clock)
                     VALUES ('far', '{game}', 'finished', '', {max});
                 INSERT INTO session_notes (session_id, note, updated_at, clock)
                     VALUES ('{session}', 'A long evening', '', 1.5);
                 INSERT INTO game_links (game_id, linked_game_id, clock)
                     VALUES ('{other}', '{game}', 'soon');
                 INSERT INTO game_unlinks (game_id, other_game_id, clock, device_id)
                     VALUES ('a', 'b', {far}, 'laptop');
                 INSERT INTO game_choices (game_id, choice, value, clock)
                     VALUES ('{game}', 'favorite', '1', {max});
                 DELETE FROM _migrations WHERE name = '0029_clock_range';",
                max = i64::MAX,
                far = clock::LIMIT + 1,
            ))?;
            Ok(())
        })
        .unwrap();

    // The update opens it.
    let db = Database::open(&fixture.context.app_dir.join("vaultime.db")).unwrap();
    // Its backup passes staging again.
    let exports = fixture.context.app_dir.join("exports");
    fs::create_dir_all(&exports).unwrap();
    let backup = export_local_backup(&db, &fixture.assets, &fixture.context, &exports).unwrap();
    let staged = fixture.context.app_dir.join("staged.db");
    fs::copy(
        PathBuf::from(backup.backup_path).join(DATABASE_FILE),
        &staged,
    )
    .unwrap();
    open_staged_database(&staged, &fixture.context.device_id).unwrap();
    // And the next change here stays far inside the range.
    assert!(db.with_conn(clock::next).unwrap() < clock::LIMIT);
    drop(db);
    fixture.finish();
}

#[test]
fn keeps_this_pcs_backup_folder() {
    let fixture = Fixture::new();
    crate::db::repo::settings::set_setting(
        &fixture.db,
        AUTO_BACKUP_FOLDER_SETTING,
        "\\\\elsewhere\\share",
    )
    .unwrap();
    crate::db::repo::settings::set_setting(
        &fixture.db,
        crate::constants::IDLE_THRESHOLD_SETTING,
        "600",
    )
    .unwrap();
    let fixture = fixture.back_up();
    crate::db::repo::settings::set_setting(&fixture.db, AUTO_BACKUP_FOLDER_SETTING, "D:/Mine")
        .unwrap();
    crate::db::repo::settings::set_setting(&fixture.db, WINDOW_SIZE_SETTING, "compact").unwrap();

    fixture.restore().unwrap();
    let setting = |key| crate::db::repo::settings::get_setting(&fixture.db, key).unwrap();
    assert_eq!(
        setting(AUTO_BACKUP_FOLDER_SETTING).as_deref(),
        Some("D:/Mine")
    );
    assert_eq!(
        setting(crate::constants::IDLE_THRESHOLD_SETTING).as_deref(),
        Some("600")
    );
    assert_eq!(setting(WINDOW_SIZE_SETTING).as_deref(), Some("compact"));
    fixture.finish();
}

#[test]
fn keeps_this_pcs_look() {
    let fixture = Fixture::new();
    crate::db::repo::settings::set_setting(&fixture.db, APPEARANCE_ACCENT_SETTING, "teal").unwrap();
    let fixture = fixture.back_up();
    crate::db::repo::settings::set_setting(&fixture.db, APPEARANCE_ACCENT_SETTING, "rose").unwrap();
    crate::db::repo::settings::set_setting(&fixture.db, APPEARANCE_MODE_SETTING, "light").unwrap();

    fixture.restore().unwrap();
    let setting = |key| crate::db::repo::settings::get_setting(&fixture.db, key).unwrap();
    assert_eq!(setting(APPEARANCE_ACCENT_SETTING).as_deref(), Some("rose"));
    assert_eq!(setting(APPEARANCE_MODE_SETTING).as_deref(), Some("light"));
    fixture.finish();
}

#[test]
fn new_database_gets_offered_programs() {
    // The programs come back from a backup of this PC.
    use crate::db::repo::offered;
    use crate::paths::path_key;
    let fixture = Fixture::new();
    offered::remember(&fixture.db, &["/games/a/a.exe".into()]).unwrap();
    let removed = ("lutris".to_owned(), "supertux".to_owned());
    fixture
        .db
        .with_conn(|conn| offered::mark_removed_id_in(conn, &removed))
        .unwrap();
    let fixture = fixture.back_up();

    let fresh = Database::open_in_memory().unwrap();
    take_device_settings(&fresh, &fixture.backup_dir).unwrap();
    assert_eq!(
        offered::keys(&fresh).unwrap(),
        std::collections::HashSet::from([path_key("/games/a/a.exe")])
    );
    let marks = fresh.with_conn(offered::marks_in).unwrap();
    assert_eq!(
        marks.removed.ids,
        std::collections::HashSet::from([removed])
    );
    // A restore keeps this PC's own, as it is this PC's.
    offered::remember(&fixture.db, &["/games/b/b.exe".into()]).unwrap();
    fixture.restore().unwrap();
    assert_eq!(offered::keys(&fixture.db).unwrap().len(), 2);
    fixture.finish();
}

#[test]
fn drops_usage_history_read_until() {
    use crate::constants::{
        USAGE_READ_CLOCK_SETTING, USAGE_READ_PACKAGES_SETTING, USAGE_READ_UNTIL_SETTING,
    };
    use crate::db::repo::settings::{get_setting, set_setting};
    let clock = r#"{"boot":3,"started_ms":100}"#;
    let fixture = Fixture::new();
    set_setting(&fixture.db, USAGE_READ_UNTIL_SETTING, "100").unwrap();
    set_setting(&fixture.db, USAGE_READ_CLOCK_SETTING, clock).unwrap();
    set_setting(
        &fixture.db,
        USAGE_READ_PACKAGES_SETTING,
        r#"["com.example.game"]"#,
    )
    .unwrap();
    let fixture = fixture.back_up();
    set_setting(&fixture.db, USAGE_READ_UNTIL_SETTING, "200").unwrap();

    fixture.restore().unwrap();
    // The next read goes back as far as Android keeps the history.
    for key in [
        USAGE_READ_UNTIL_SETTING,
        USAGE_READ_CLOCK_SETTING,
        USAGE_READ_PACKAGES_SETTING,
    ] {
        assert_eq!(get_setting(&fixture.db, key).unwrap(), None, "{key}");
    }
    fixture.finish();
}

#[test]
fn pc_without_look_takes_backups() {
    let fixture = Fixture::new();
    for (key, value) in [
        (APPEARANCE_ACCENT_SETTING, "teal"),
        (APPEARANCE_GROUND_SETTING, "moss"),
        (BACKGROUND_DIM_SETTING, "0.4"),
        (WINDOW_SIZE_SETTING, "large"),
    ] {
        crate::db::repo::settings::set_setting(&fixture.db, key, value).unwrap();
    }
    let fixture = fixture.back_up();
    // As on a new PC: no look of its own, a window size for its screen.
    fixture
        .db
        .with_conn(|conn| {
            conn.execute(
                "DELETE FROM settings WHERE key LIKE 'appearance_%' OR key LIKE 'background_%'",
                [],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    crate::db::repo::settings::set_setting(&fixture.db, WINDOW_SIZE_SETTING, "compact").unwrap();

    fixture.restore().unwrap();
    let setting = |key| crate::db::repo::settings::get_setting(&fixture.db, key).unwrap();
    assert_eq!(setting(APPEARANCE_ACCENT_SETTING).as_deref(), Some("teal"));
    assert_eq!(setting(APPEARANCE_GROUND_SETTING).as_deref(), Some("moss"));
    assert_eq!(setting(BACKGROUND_DIM_SETTING).as_deref(), Some("0.4"));
    assert_eq!(setting(WINDOW_SIZE_SETTING).as_deref(), Some("compact"));
    fixture.finish();
}

#[test]
fn text_size_stays_with_pc() {
    // The text size is no part of the look.
    use crate::constants::TEXT_SIZE_SETTING;
    use crate::db::repo::settings::{get_setting, set_setting};
    let fixture = Fixture::new();
    set_setting(&fixture.db, APPEARANCE_ACCENT_SETTING, "teal").unwrap();
    set_setting(&fixture.db, TEXT_SIZE_SETTING, "150").unwrap();
    let fixture = fixture.back_up();
    let forget = |pattern: &str| {
        fixture
            .db
            .with_conn(|conn| {
                conn.execute("DELETE FROM settings WHERE key LIKE ?1", [pattern])
                    .map_err(crate::db::repo::map_db)
            })
            .unwrap();
    };
    // As on a new PC with another screen: a text size of its own and no look.
    forget("appearance_%");
    set_setting(&fixture.db, TEXT_SIZE_SETTING, "115").unwrap();

    fixture.restore().unwrap();
    let setting = |key| get_setting(&fixture.db, key).unwrap();
    assert_eq!(setting(APPEARANCE_ACCENT_SETTING).as_deref(), Some("teal"));
    assert_eq!(setting(TEXT_SIZE_SETTING).as_deref(), Some("115"));
    forget(TEXT_SIZE_SETTING);
    fixture.restore().unwrap();
    assert_eq!(setting(TEXT_SIZE_SETTING), None, "never the backup's");

    // A new database of this PC takes it back from this PC's backup.
    let fresh = Database::open_in_memory().unwrap();
    take_device_settings(&fresh, &fixture.backup_dir).unwrap();
    assert_eq!(
        get_setting(&fresh, TEXT_SIZE_SETTING).unwrap().as_deref(),
        Some("150")
    );
    fixture.finish();
}

#[test]
fn backup_takes_images_not_derivatives() {
    // Thumbnails, tints and temporary files are made from the images.
    let root = crate::test_support::scratch("artwork");
    let game = root.join("cache").join("game");
    fs::create_dir_all(&game).unwrap();
    let image = "0f8fad5b-d9cb-469f-a165-70867728950e";
    for file in ["jpg", "thumb.jpg", "tint.json", "thumb.5e1f.tmp"] {
        fs::write(game.join(format!("{image}.{file}")), file).unwrap();
    }
    let listed = copy_artwork(
        &root.join("cache"),
        files::Images::Own,
        &root.join("copy"),
        None,
    )
    .unwrap();
    let copied: Vec<String> = fs::read_dir(root.join("copy").join(ASSET_CACHE_DIR).join("game"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(copied, [format!("{image}.jpg")]);
    let paths: Vec<&str> = listed.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, [format!("{ASSET_CACHE_DIR}/game/{image}.jpg")]);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn backup_links_only_unchanged_artwork() {
    // The manifest also lists exactly what the backup holds.
    let fixture = Fixture::new();
    // Each backup in a folder of its own, as two may start within a second.
    let back_up = |previous: Option<&Path>| {
        let folder = fixture
            .context
            .app_dir
            .join("auto")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&folder).unwrap();
        let summary = export_backup_to(
            &fixture.db,
            &fixture.assets,
            &fixture.context,
            &folder,
            "vaultime-auto",
            previous,
            None,
        )
        .unwrap();
        PathBuf::from(summary.backup_path)
    };
    // What the manifest lists, and what reading every file again finds.
    let listed = |backup: &Path| {
        let files: Vec<(String, u64, String)> = read_manifest(backup)
            .unwrap()
            .files
            .into_iter()
            .map(|file| (file.path, file.bytes, file.sha256))
            .collect();
        let read_again: Vec<(String, u64, String)> = collect_backup_files(backup)
            .unwrap()
            .into_iter()
            .filter(|file| file.path != BACKUP_MANIFEST_FILE)
            .map(|file| (file.path, file.bytes, file.sha256))
            .collect();
        assert_eq!(files, read_again);
        files.len()
    };
    let cover = |backup: &Path| {
        backup
            .join(ASSET_CACHE_DIR)
            .join(&fixture.game_id)
            .join("cover.png")
    };

    let first = back_up(None);
    assert_eq!(listed(&first), 2, "the database and the cover");
    files::READS.with(|reads| reads.borrow_mut().clear());
    let second = back_up(Some(&first));
    let reads = files::READS.with(std::cell::RefCell::take);
    let source = fixture
        .assets
        .cache_dir()
        .join(&fixture.game_id)
        .join("cover.png");
    let read = |path: &Path| reads.iter().filter(|read| *read == path).count();
    assert_eq!(
        (read(&source), read(&cover(&first)), read(&cover(&second))),
        (1, 1, 0),
        "the image and its earlier copy once each, the new copy never"
    );
    listed(&second);
    // One file: a write through the first shows in the second.
    let written = fs::metadata(cover(&first)).unwrap().modified().unwrap();
    fs::write(cover(&first), b"cov3r").unwrap();
    assert_eq!(fs::read(cover(&second)).unwrap(), b"cov3r");

    // Bytes that went bad without a change of size or time are never
    // linked under the good checksum.
    fs::File::options()
        .write(true)
        .open(cover(&first))
        .unwrap()
        .set_modified(written)
        .unwrap();
    let third = back_up(Some(&second));
    assert_eq!(fs::read(cover(&third)).unwrap(), b"cover");
    listed(&third);
    fixture.finish();
}

#[test]
fn backup_heals_shared_bad_image() {
    // Older backups that share the bad image get the sound one back.
    let fixture = Fixture::new();
    let folder = fixture.context.app_dir.join("auto");
    fs::create_dir_all(&folder).unwrap();
    // Each under a name of its own, as two may start within a second.
    let back_up = |name: &str, previous: Option<&Path>| {
        let summary = export_backup_to(
            &fixture.db,
            &fixture.assets,
            &fixture.context,
            &folder,
            name,
            previous,
            None,
        )
        .unwrap();
        PathBuf::from(summary.backup_path)
    };
    let cover = |backup: &Path| {
        backup
            .join(ASSET_CACHE_DIR)
            .join(&fixture.game_id)
            .join("cover.png")
    };
    // Whether a backup holds every file as its manifest lists it.
    let sound = |backup: &Path| {
        let listed: Vec<(String, u64, String)> = read_manifest(backup)
            .unwrap()
            .files
            .into_iter()
            .map(|file| (file.path, file.bytes, file.sha256))
            .collect();
        let read_again: Vec<(String, u64, String)> = collect_backup_files(backup)
            .unwrap()
            .into_iter()
            .filter(|file| file.path != BACKUP_MANIFEST_FILE)
            .map(|file| (file.path, file.bytes, file.sha256))
            .collect();
        listed == read_again
    };

    let first = back_up("vaultime-first", None);
    let second = back_up("vaultime-second", Some(&first));
    // The one file both hold goes bad.
    fs::write(cover(&first), b"cov3r").unwrap();
    assert_eq!(fs::read(cover(&second)).unwrap(), b"cov3r");
    let third = back_up("vaultime-third", Some(&second));
    for backup in [&first, &second, &third] {
        assert_eq!(fs::read(cover(backup)).unwrap(), b"cover");
        assert!(sound(backup), "{}", backup.display());
    }

    // Gone from the newest, as a bad one goes when it reaches the sync
    // folder, and bad in the older ones that share it.
    fs::write(cover(&first), b"cov3r").unwrap();
    fs::remove_file(cover(&third)).unwrap();
    let fourth = back_up("vaultime-fourth", Some(&third));
    for backup in [&first, &second, &third, &fourth] {
        assert_eq!(fs::read(cover(backup)).unwrap(), b"cover");
        assert!(sound(backup), "{}", backup.display());
    }
    fixture.finish();
}

#[test]
fn restore_skips_damaged_artwork() {
    // The rest of the backup still restores.
    let fixture = Fixture::new().back_up();
    let cover = fixture
        .backup_dir
        .join(ASSET_CACHE_DIR)
        .join(&fixture.game_id)
        .join("cover.png");
    fs::write(&cover, b"damaged").unwrap();
    games::delete_game(&fixture.db, &fixture.game_id).unwrap();

    fixture.restore().unwrap();
    assert_eq!(games::list_all_games(&fixture.db).unwrap().len(), 1);
    assert!(
        !fixture
            .assets
            .cache_dir()
            .join(&fixture.game_id)
            .join("cover.png")
            .exists()
    );
    fixture.finish();
}

#[test]
fn closes_sessions_caught_running() {
    let fixture = Fixture::new();
    let running =
        sessions::create_session(&fixture.db, &fixture.game_id, &fixture.context.device_id)
            .unwrap();
    let fixture = fixture.back_up();
    sessions::end_session(
        &fixture.db,
        &running.id,
        1_000,
        1_000,
        0,
        integrity::STATUS_LOCAL,
    )
    .unwrap();

    fixture.restore().unwrap();
    assert!(
        sessions::get_active_sessions(&fixture.db, "test-device")
            .unwrap()
            .is_empty()
    );
    let restored = sessions::list_all_sessions(&fixture.db).unwrap();
    assert_eq!(restored[0].integrity_status, integrity::STATUS_RECOVERED);
    fixture.finish();
}

#[test]
fn rechecks_restored_chains_before_restart() {
    let fixture = Fixture::new();
    let session =
        sessions::create_session(&fixture.db, &fixture.game_id, &fixture.context.device_id)
            .unwrap();
    sessions::end_session(
        &fixture.db,
        &session.id,
        60_000,
        60_000,
        0,
        integrity::STATUS_LOCAL,
    )
    .unwrap();
    let fixture = fixture.back_up();
    // Checked and found sound before the restore.
    let listed = sessions::list_all_sessions(&fixture.db).unwrap();
    assert_eq!(listed[0].integrity_status, integrity::STATUS_LOCAL);
    // The backup changes an earlier event but keeps the newest one and
    // the totals, so only checking the whole chain again finds it.
    fixture.tamper(|_, conn| {
        conn.execute(
            "UPDATE session_events SET payload_json = '{}'
                 WHERE session_id = ?1 AND sequence = 1",
            [&session.id],
        )
        .unwrap();
    });

    fixture.restore().unwrap();
    let restored = sessions::list_all_sessions(&fixture.db).unwrap();
    assert_eq!(restored[0].integrity_status, integrity::STATUS_SUSPICIOUS);
    fixture.finish();
}

#[test]
fn restore_notes_itself_in_ledger() {
    let fixture = Fixture::new();
    let device = fixture.context.device_id.clone();
    let session = sessions::create_session(&fixture.db, &fixture.game_id, &device).unwrap();
    sessions::end_session(
        &fixture.db,
        &session.id,
        60_000,
        60_000,
        0,
        integrity::STATUS_LOCAL,
    )
    .unwrap();
    let fixture = fixture.back_up();
    let before = fixture
        .db
        .with_conn(integrity::ledger::this_tail)
        .unwrap()
        .unwrap();
    let old_key = integrity::ledger::key_id().unwrap();

    fixture.restore().unwrap();
    // A new key begins a new chain, handed over by the old one, so the
    // restored copy of the old chain never steps back from what it signed.
    let new_key = integrity::ledger::key_id().unwrap();
    assert_ne!(new_key, old_key);
    assert!(integrity::ledger::own_keys().unwrap().contains(&old_key));
    let entries: Vec<(String, String)> = fixture
        .db
        .with_conn(|conn| {
            conn.prepare(
                "SELECT entry_type, payload_json FROM ledger_entries
                     WHERE key_id = ?1 ORDER BY sequence",
            )
            .and_then(|mut stmt| {
                stmt.query_map([&new_key], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect()
            })
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    let kinds: Vec<&str> = entries.iter().map(|(kind, _)| kind.as_str()).collect();
    assert_eq!(kinds, ["began", "restored"]);
    assert!(
        entries[0]
            .1
            .contains(&format!("\"handed_over_by\":\"{old_key}\""))
    );
    assert!(entries[1].1.contains(&format!("\"sequence\":{}", before.0)));
    let restored = sessions::list_all_sessions(&fixture.db).unwrap();
    assert_eq!(restored[0].integrity_status, integrity::STATUS_LOCAL);
    fixture.finish();
}

#[test]
fn restore_builds_restored_slices() {
    let fixture = Fixture::new();
    let device = fixture.context.device_id.clone();
    let kept = sessions::create_session(&fixture.db, &fixture.game_id, &device).unwrap();
    sessions::end_session(
        &fixture.db,
        &kept.id,
        60_000,
        60_000,
        0,
        integrity::STATUS_LOCAL,
    )
    .unwrap();
    let fixture = fixture.back_up();
    // Played after the backup, so the restore drops it and its slices.
    let dropped = sessions::create_session(&fixture.db, &fixture.game_id, &device).unwrap();
    sessions::end_session(
        &fixture.db,
        &dropped.id,
        30_000,
        30_000,
        0,
        integrity::STATUS_LOCAL,
    )
    .unwrap();

    fixture.restore().unwrap();
    let runtime: i64 = fixture
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices",
                [],
                |row| row.get(0),
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    assert_eq!(runtime, 60_000);
    fixture.finish();
}

#[test]
fn manifest_paths_are_plain_names() {
    let root = Path::new("backup");
    assert!(resolve_manifest_file_path(root, "asset-cache/game/cover.png").is_ok());
    for unsafe_path in [
        "",
        "../x",
        "/etc/passwd",
        "a/../../b",
        "C:evil",
        "C:/evil",
        "\\\\host\\share",
    ] {
        assert!(
            resolve_manifest_file_path(root, unsafe_path).is_err(),
            "{unsafe_path}"
        );
    }
    assert!(is_artwork_path("asset-cache/game/cover.png"));
    assert!(!is_artwork_path("asset-cache/cover.png"));
    assert!(!is_artwork_path("asset-cache/a/b/cover.png"));
    assert!(!is_artwork_path("elsewhere/game/cover.png"));
    assert!(!is_artwork_path("asset-cache/game/cover.thumb.jpg"));
    assert!(!is_artwork_path("asset-cache/game/cover.tint.json"));
}

#[test]
fn waiting_key_shares_nothing() {
    let desktop = super::testing::Pc::new("desktop");
    let game = desktop.game("Hades", None);
    desktop.play(&game, 30);
    let backup = desktop.back_up();
    let laptop = super::testing::Pc::new("laptop");
    crate::integrity::ledger::let_key_wait();
    let merged = merge::apply_by_itself(&laptop.db, &laptop.assets, &laptop.context, &backup, None);
    assert_eq!(merged.unwrap_err().kind(), "locked");
    let handed = super::paired::outgoing(
        &laptop.db,
        &laptop.assets,
        &laptop.context,
        std::time::Duration::ZERO,
    );
    // The sync notes it, goes on and takes the other's backup.
    assert_eq!(handed.err().map(|error| error.kind()), Some("locked"));
    crate::integrity::ledger::act_as(None);
}
