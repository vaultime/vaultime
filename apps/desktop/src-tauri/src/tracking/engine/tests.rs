// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::db::models::CreateGame;
use crate::db::repo::{devices, session_events};
use crate::platform::activity::{DesktopIdle, IDLE_TIME_STOPS_IN_SLEEP, IdleReadings};
use std::cell::OnceCell;

/// The PC a thread of its own acts as in tests, as the tracker's does.
const ENGINE_PC: &str = "test-pc";

/// A game in front that uses the CPU.
const PLAYING: GameObservation = GameObservation {
    is_running: true,
    front: Front::Shown,
    has_process_activity: true,
};

fn settings() -> TrackingSettings {
    TrackingSettings {
        idle_threshold: Duration::from_secs(300),
        treat_background_as_active: false,
    }
}

/// A desktop that reports input and the window in front, with the last
/// input `idle_for` ago.
fn desktop(idle_for: Duration) -> ActivitySnapshot {
    desktop_at(Instant::now(), idle_for)
}

/// A desktop as `desktop` reports it at `at`.
fn desktop_at(at: Instant, idle_for: Duration) -> ActivitySnapshot {
    ActivitySnapshot {
        foreground_pid: None,
        foreground_supported: true,
        foreground_known: true,
        idle: IdleTime::Read(at.checked_sub(idle_for).unwrap()),
        captured_at: at,
    }
}

/// A database of this PC with one game. Returns the game's id.
fn library_with(title: &str) -> (Database, String) {
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
    let game = games::create_game(
        &db,
        &CreateGame {
            title: title.into(),
            executable_path: Some("game.exe".into()),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap();
    (db, game.id)
}

/// The processes of a game the way a tick matched them before the
/// indexes: every process checked against the game.
fn processes_one_by_one<'a>(
    game: &Game,
    processes: &'a [RunningProcess],
    folders: &mut FolderCache,
) -> Vec<&'a RunningProcess> {
    let Some(exe_path) = game.executable_path.as_deref() else {
        return Vec::new();
    };
    let own_folder = own_folder(game).map(|folder| folders.get(folder));
    processes
        .iter()
        .filter(|process| {
            crate::platform::process::matches_executable(process, exe_path)
                || own_folder.as_ref().is_some_and(|folder| {
                    folder.contains(process)
                        && process
                            .exe_path
                            .as_deref()
                            .and_then(crate::paths::file_name)
                            .is_some_and(is_likely_game_executable)
                })
        })
        .collect()
}

#[test]
fn games_match_one_by_one() {
    // The game index, against matching each game alone.
    let db = Database::open_in_memory().unwrap();
    let root = crate::test_support::scratch("match-test");
    // Files that exist, so paths that differ tell games of the same name apart.
    let file = |rest: &str| {
        let path = root.join(rest);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"").unwrap();
        path.to_string_lossy().into_owned()
    };
    let folder = |rest: &str| root.join(rest).to_string_lossy().into_owned();
    for (title, exe, install, launcher) in [
        (
            "Steam game",
            Some("Steam/Ember/bin/ember.exe"),
            Some("Steam/Ember"),
            Some("steam"),
        ),
        (
            "Steam neighbor",
            Some("Steam/EmberTwo/ember.exe"),
            Some("Steam/EmberTwo"),
            Some("steam"),
        ),
        ("Loose game", Some("Loose/run.exe"), Some("Loose"), None),
        ("Same name", Some("Elsewhere/run.exe"), None, None),
        ("No program", None, Some("Steam/Nothing"), Some("steam")),
    ] {
        games::create_game(
            &db,
            &CreateGame {
                title: title.into(),
                executable_path: exe.map(file),
                install_folder: install.map(folder),
                launcher_source: launcher.map(Into::into),
            },
        )
        .unwrap();
    }
    let library = games::list_local_games(&db).unwrap();
    let running = |pid: u32, name: &str, exe: Option<String>| {
        RunningProcess::new(pid, name.into(), exe, None)
    };
    let processes = vec![
        running(1, "ember.exe", Some(file("Steam/Ember/bin/ember.exe"))),
        running(
            2,
            "ember-dx12.exe",
            Some(file("Steam/Ember/bin/ember-dx12.exe")),
        ),
        running(
            3,
            "UnityCrashHandler64.exe",
            Some(file("Steam/Ember/UnityCrashHandler64.exe")),
        ),
        running(4, "ember.exe", Some(file("Steam/EmberTwo/ember.exe"))),
        running(5, "run.exe", None),
        running(6, "run.exe", Some(file("Loose/run.exe"))),
        running(7, "other.exe", Some(file("Loose/other.exe"))),
        running(8, "game.exe", Some(file("Steam/Nothing/game.exe"))),
        running(9, "explorer.exe", Some(file("Windows/explorer.exe"))),
        // Linux cut its name to 15 characters, which left out "launcher".
        running(
            10,
            "EmberGameLaunch",
            Some(file("Steam/Ember/EmberGameLauncher")),
        ),
    ];
    let mut folders = FolderCache::default();
    let found = GameIndex::new(&library, &HashMap::new(), &mut folders).processes_of(&processes);
    let pids =
        |list: &[&RunningProcess]| list.iter().map(|process| process.pid).collect::<Vec<_>>();
    for (game, found) in library.iter().zip(&found) {
        let one_by_one = processes_one_by_one(game, &processes, &mut folders);
        assert_eq!(pids(found), pids(&one_by_one), "{}", game.title);
    }
    let pids_of =
        |title: &str| pids(&found[library.iter().position(|game| game.title == title).unwrap()]);
    // The folder counts for Steam games, a crash handler never does.
    assert_eq!(pids_of("Steam game"), [1, 2]);
    assert_eq!(pids_of("Steam neighbor"), [4]);
    // A hidden path matches by name alone.
    assert_eq!(pids_of("Loose game"), [5, 6]);
    assert_eq!(pids_of("Same name"), [5]);
    assert!(pids_of("No program").is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn picked_bundle_tracks_program() {
    // A player on a Mac adds a game by its app, whose program inside runs.
    let folder = crate::test_support::scratch("picked-bundle");
    let bundle = folder.join("Celeste.app");
    let program = crate::discovery::bundle::write_bundle(&bundle, "Celeste")
        .to_string_lossy()
        .into_owned();
    let db = Database::open_in_memory().unwrap();
    games::create_game(
        &db,
        &CreateGame {
            title: "Celeste".into(),
            executable_path: Some(bundle.to_string_lossy().into_owned()),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap();
    let library = Library::current(&db, None, &mut FolderCache::default()).unwrap();
    let running = RunningProcess::new(1, "Celeste".into(), Some(program.clone()), None);
    let found = library.index.processes_once(std::slice::from_ref(&running));
    assert_eq!(found[0].len(), 1);
    // So the program never shows as seen running beside the game.
    assert!(library.programs.contains(&path_key(&program)));
}

#[test]
fn stand_in_never_tracked() {
    // A stand-in for a game of this PC's own play, which the library lacked.
    let pc = crate::backup::testing::Pc::new("desktop-stand-in");
    let game = pc.game("Hades", None);
    pc.play(&game, 10);
    pc.db
        .with_conn(|conn| {
            conn.execute_batch(&format!(
                "PRAGMA foreign_keys=OFF; DELETE FROM games WHERE id = '{game}'; PRAGMA foreign_keys=ON;"
            ))
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    crate::db::dangling::fill(&pc.db).unwrap();
    let library = games::list_local_games(&pc.db).unwrap();
    let position = library.iter().position(|each| each.id == game).unwrap();
    assert!(games::is_stand_in(&library[position]));
    // Not by its title, by a program without a name, or by a program the
    // game it stands in for ran.
    let processes = [
        RunningProcess::new(
            1,
            format!("{}.exe", crate::db::dangling::STAND_IN_TITLE),
            None,
            None,
        ),
        RunningProcess::new(2, String::new(), None, None),
        RunningProcess::new(3, "Hades.exe".into(), Some("/games/Hades.exe".into()), None),
    ];
    let index = GameIndex::new(&library, &HashMap::new(), &mut FolderCache::default());
    assert!(index.processes_of(&processes)[position].is_empty());
    assert!(processes.iter().all(|process| !index.claims(process)));
}

#[cfg(unix)]
#[test]
fn wine_game_counts_by_folder() {
    let db = Database::open_in_memory().unwrap();
    games::create_game(
        &db,
        &CreateGame {
            title: "Tunic".into(),
            executable_path: Some("/home/kim/Games/Heroic/Tunic/Launcher.exe".into()),
            install_folder: Some("/home/kim/Games/Heroic/Tunic".into()),
            launcher_source: Some("heroic".into()),
        },
    )
    .unwrap();
    let library = games::list_local_games(&db).unwrap();
    let mut folders = FolderCache::default();
    let index = GameIndex::new(&library, &HashMap::new(), &mut folders);
    let wine = |command: &str| {
        RunningProcess::new(
            1,
            "Tunic.exe".into(),
            Some("/opt/wine/bin/wine64-preloader".into()),
            Some(command.into()),
        )
    };
    let game = wine(r"Z:\home\kim\Games\Heroic\Tunic\Tunic.exe");
    assert_eq!(
        index.processes_once(std::slice::from_ref(&game))[0].len(),
        1
    );
    // Wine's own programs on drive C lie in no game's folder.
    let service = wine(r"C:\windows\system32\services.exe");
    assert!(index.processes_once(&[service])[0].is_empty());
}

#[test]
fn one_process_counts_once() {
    let db = Database::open_in_memory().unwrap();
    let root = crate::test_support::scratch("once-test");
    let file = |rest: &str| {
        let path = root.join(rest);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"").unwrap();
        path.to_string_lossy().into_owned()
    };
    let add = |title: &str, exe: &str, folder: Option<&str>, launcher: Option<&str>, at: &str| {
        let game = games::create_game(
            &db,
            &CreateGame {
                title: title.into(),
                executable_path: Some(file(exe)),
                install_folder: folder.map(|rest| root.join(rest).to_string_lossy().into_owned()),
                launcher_source: launcher.map(Into::into),
            },
        )
        .unwrap();
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET created_at = ?1 WHERE id = ?2",
                [at, &game.id],
            )?;
            Ok(())
        })
        .unwrap();
        game.id
    };
    // A row a merge brought back beside the one a look added, on one program.
    let first = add(
        "Tunic",
        "Tunic/Tunic.exe",
        None,
        None,
        "2026-01-01 10:00:00",
    );
    let again = add(
        "Tunic",
        "Tunic/Tunic.exe",
        None,
        None,
        "2026-02-01 10:00:00",
    );
    // Older, but it only holds the program in its folder.
    let folder = add(
        "Tunic Steam",
        "Tunic/Launch.exe",
        Some("Tunic"),
        Some("steam"),
        "2025-01-01 10:00:00",
    );
    // Another install that counts as the first keeps it too.
    let install = add(
        "Tunic GOG",
        "Tunic/Tunic.exe",
        None,
        Some("gog"),
        "2026-03-01 10:00:00",
    );
    games::link_game(&db, &install, Some(&first)).unwrap();

    let library = games::list_local_games(&db).unwrap();
    let mut folders = FolderCache::default();
    let index = GameIndex::new(&library, &games::links(&db).unwrap(), &mut folders);
    let tunic = RunningProcess::new(1, "Tunic.exe".into(), Some(file("Tunic/Tunic.exe")), None);
    let found = index.processes_once(std::slice::from_ref(&tunic));
    let took = |id: &str| !found[library.iter().position(|game| game.id == id).unwrap()].is_empty();
    assert!(took(&first) && took(&install));
    assert!(!took(&again) && !took(&folder));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn two_rows_record_one_session() {
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
    // This test's own program stands in for a game two rows name.
    let exe = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    for _ in 0..2 {
        games::create_game(
            &db,
            &CreateGame {
                title: "This test".into(),
                executable_path: Some(exe.clone()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
    }
    let live = LiveSessions::default();
    let (mut kept, mut seen, mut active) =
        (Kept::default(), SeenPrograms::default(), HashMap::new());
    poll_tick(
        &db,
        "device",
        &HashSet::new(),
        &live,
        &mut kept,
        &mut seen,
        &mut active,
    )
    .unwrap();
    assert_eq!(active.len(), 1);
    end_all_sessions(&db, &live, active);
}

#[test]
fn empty_process_list_ends_nothing() {
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
    // This test's own program stands in for a game.
    let exe = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    games::create_game(
        &db,
        &CreateGame {
            title: "This test".into(),
            executable_path: Some(exe),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap();
    let live = LiveSessions::default();
    let (mut kept, mut seen, mut active) =
        (Kept::default(), SeenPrograms::default(), HashMap::new());
    let mut tick = |kept: &mut Kept| {
        poll_tick(
            &db,
            "device",
            &HashSet::new(),
            &live,
            kept,
            &mut seen,
            &mut active,
        )
    };
    tick(&mut kept).unwrap();
    let running = || {
        crate::db::repo::sessions::running_on(&db, "device")
            .unwrap()
            .into_iter()
            .map(|session| session.session_id)
            .collect::<Vec<_>>()
    };
    let before = running();
    assert_eq!(before.len(), 1);

    // More failed lists in a row than end a game that is gone.
    kept.processes.failing = true;
    for _ in 0..=MISSED_TICKS_BEFORE_END {
        assert!(tick(&mut kept).is_err());
    }
    kept.processes.failing = false;
    tick(&mut kept).unwrap();
    drop(tick);
    // The game ran on through the failed lists, so its session did too.
    assert_eq!(active.len(), 1);
    assert_eq!(running(), before);
}

#[test]
fn added_game_tracked_next_tick() {
    // A game added while tracking runs.
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
    let live = LiveSessions::default();
    let mut kept = Kept::default();
    let mut seen = SeenPrograms::default();
    let mut active = HashMap::new();
    poll_tick(
        &db,
        "device",
        &HashSet::new(),
        &live,
        &mut kept,
        &mut seen,
        &mut active,
    )
    .unwrap();
    assert!(active.is_empty());

    // This test's own program stands in for a game.
    let exe = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    games::create_game(
        &db,
        &CreateGame {
            title: "This test".into(),
            executable_path: Some(exe),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap();
    poll_tick(
        &db,
        "device",
        &HashSet::new(),
        &live,
        &mut kept,
        &mut seen,
        &mut active,
    )
    .unwrap();
    assert_eq!(active.len(), 1);
    // The start moved the library, the ticks of the running session do not.
    poll_tick(
        &db,
        "device",
        &HashSet::new(),
        &live,
        &mut kept,
        &mut seen,
        &mut active,
    )
    .unwrap();
    let revision = kept.library.as_ref().unwrap().revision;
    assert_eq!(revision, db.revision());
    poll_tick(
        &db,
        "device",
        &HashSet::new(),
        &live,
        &mut kept,
        &mut seen,
        &mut active,
    )
    .unwrap();
    assert_eq!(kept.library.as_ref().unwrap().revision, revision);
    end_all_sessions(&db, &live, active);
}

#[test]
fn quit_counts_up_to_look() {
    // The game quits while the start of a second one waits for the database.
    let db = Arc::new(Database::open_in_memory().unwrap());
    devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
    // This test's own program stands in for a game, and for a second one
    // whose start in the next tick waits for the database.
    let exe = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let game = |title: &str| {
        games::create_game(
            &db,
            &CreateGame {
                title: title.into(),
                executable_path: Some(exe.clone()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap()
        .id
    };
    let first = game("First");
    let live = LiveSessions::default();
    let (mut kept, mut seen, mut active) =
        (Kept::default(), SeenPrograms::default(), HashMap::new());
    let begun = Instant::now();
    poll_tick(
        &db,
        "device",
        &HashSet::new(),
        &live,
        &mut kept,
        &mut seen,
        &mut active,
    )
    .unwrap();
    // Another install of it, as one process counts for one game of its own.
    let second = game("Second");
    games::link_game(&db, &second, Some(&first)).unwrap();
    let looked = look(&db, "device", &mut kept).unwrap();
    let looked_at = Instant::now();
    // A merge holds the database meanwhile, up to when it lets go.
    let held = Duration::from_millis(200);
    let (taken, holding) = std::sync::mpsc::channel();
    let merge = {
        let db = Arc::clone(&db);
        std::thread::spawn(move || {
            db.with_conn(|_| {
                taken.send(()).unwrap();
                std::thread::sleep(held);
                Ok(Instant::now())
            })
            .unwrap()
        })
    };
    holding.recv().unwrap();
    act_on(
        &db,
        "device",
        &HashSet::new(),
        &live,
        &mut seen,
        &mut active,
        &looked,
    );
    let acted = Instant::now();
    let let_go = merge.join().unwrap();
    assert!(acted > let_go, "the second game's start waited");
    assert_eq!(active.len(), 2);
    // The first game quit during the wait, so it counts up to the look.
    let up_to_look = i64::try_from((looked_at - begun).as_millis()).unwrap();
    let missing = HashMap::new();
    for _ in 0..MISSED_TICKS_BEFORE_END {
        end_finished_sessions(&db, &live, &mut active, &missing, &Clocks::read());
    }
    let ended = sessions::list_all_sessions(&db)
        .unwrap()
        .into_iter()
        .find(|session| session.game_id == first)
        .unwrap();
    assert!(ended.ended_at_wall.is_some());
    assert!(ended.runtime_ms <= up_to_look, "{} ms", ended.runtime_ms);
}

#[test]
fn sleep_in_start_wait_skipped() {
    // A game starts while a merge holds the database, and the PC sleeps for
    // an hour of that wait, which the monotonic clock counts, as on Windows.
    let (db, game_id) = library_with("Started Game");
    let ms = |span: Duration| i64::try_from(span.as_millis()).unwrap();
    let (hour, waited) = (
        Duration::from_hours(1),
        Duration::from_hours(1) + POLL_INTERVAL,
    );
    let at = Clocks {
        now: Instant::now().checked_sub(waited).unwrap(),
        wall: Utc::now() - chrono::Duration::from_std(waited).unwrap(),
        since_boot_ms: Some(BOOT_MS),
        asleep_ms: Some(0),
        waited_ms: 0,
        boot: OnceCell::from(None),
        device_id: None,
    };
    let session = sessions::create_session_at(&db, &game_id, "device", at.wall).unwrap();
    let mut active = opened(session, &game_id, &at, true);
    let after_wait = Clocks {
        now: Instant::now(),
        wall: Utc::now(),
        since_boot_ms: Some(BOOT_MS + ms(waited)),
        asleep_ms: Some(ms(hour)),
        waited_ms: ms(hour),
        boot: OnceCell::from(None),
        device_id: None,
    };
    apply_observation(
        &db,
        &mut active,
        PLAYING,
        &settings(),
        &desktop(Duration::ZERO),
        &after_wait,
    )
    .unwrap();
    // A sleep, not play.
    assert_eq!(active.runtime_ms, 0);
    assert_eq!(active.paused_ms, ms(waited));
}

#[test]
fn added_games_count_next_tick() {
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
    let live = LiveSessions::default();
    let (mut kept, mut seen, mut active) =
        (Kept::default(), SeenPrograms::default(), HashMap::new());
    let mut tick = |kept: &mut Kept, active: &mut HashMap<String, ActiveSession>| {
        poll_tick(
            &db,
            "device",
            &HashSet::new(),
            &live,
            kept,
            &mut seen,
            active,
        )
        .unwrap();
    };
    tick(&mut kept, &mut active);
    assert!(active.is_empty());

    // A launcher's find of this test's own program, which stands in for a game.
    let find = crate::discovery::DiscoveredGame {
        title: "This test".into(),
        executable_path: std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        install_folder: None,
        source: "epic".into(),
        source_id: None,
        already_added: false,
        same_game: None,
    };
    let added = crate::discovery::auto::add(&db, vec![find], &HashSet::new()).unwrap();
    tick(&mut kept, &mut active);
    drop(tick);
    let session = active.values().next().unwrap();
    assert_eq!(session.game_id, added[0].id);
    end_all_sessions(&db, &live, active);
}

#[test]
fn new_program_tracked_after_look() {
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
    let live = LiveSessions::default();
    // This test's own program stands in for a game installed into a game
    // folder after the start.
    let exe = std::env::current_exe().unwrap();
    let look_again = Arc::new(crate::discovery::auto::LookAgain::default());
    let mut seen = SeenPrograms::in_folders(
        &[exe.parent().unwrap().to_path_buf()],
        Arc::clone(&look_again),
    );
    let (mut kept, mut active) = (Kept::default(), HashMap::new());
    let mut tick = |kept: &mut Kept, active: &mut HashMap<String, ActiveSession>| {
        poll_tick(
            &db,
            "device",
            &HashSet::new(),
            &live,
            kept,
            &mut seen,
            active,
        )
        .unwrap();
    };
    tick(&mut kept, &mut active);
    assert!(active.is_empty());
    assert!(look_again.take());

    // The look finds it in a launcher's records and adds it.
    let find = crate::discovery::DiscoveredGame {
        title: "This test".into(),
        executable_path: exe.to_string_lossy().into_owned(),
        install_folder: None,
        source: "epic".into(),
        source_id: None,
        already_added: false,
        same_game: None,
    };
    crate::discovery::auto::add(&db, vec![find], &HashSet::new()).unwrap();
    tick(&mut kept, &mut active);
    drop(tick);
    assert_eq!(active.len(), 1);
    end_all_sessions(&db, &live, active);
}

#[test]
fn changed_setting_reaches_kept_library() {
    let db = Database::open_in_memory().unwrap();
    let folders = &mut FolderCache::default();
    let library = Library::current(&db, None, folders).unwrap();
    let revision = library.revision;
    settings::set_setting(&db, crate::constants::LIBRARY_SORT_SETTING, "title").unwrap();
    let library = Library::current(&db, Some(library), folders).unwrap();
    assert_eq!(library.revision, revision, "kept for another setting");

    settings::set_setting(&db, IDLE_THRESHOLD_SETTING, "60").unwrap();
    let library = Library::current(&db, Some(library), folders).unwrap();
    assert_eq!(library.settings.idle_threshold, Duration::from_secs(60));
    settings::set_setting(&db, BACKGROUND_ACTIVE_SETTING, "true").unwrap();
    let library = Library::current(&db, Some(library), folders).unwrap();
    assert!(library.settings.treat_background_as_active);
}

#[test]
fn kept_library_reindexes_after_refresh() {
    // A refresh that resolves the install folders anew.
    let (db, _) = library_with("Indexed Game");
    let mut folders = FolderCache::default();
    let library = Library::current(&db, None, &mut folders).unwrap();
    let revision = library.revision;
    assert!(library.index.is_current(&folders));

    folders.resolved_at = Instant::now()
        .checked_sub(crate::constants::INSTALL_FOLDER_REFRESH)
        .unwrap();
    folders.expire();
    assert!(!library.index.is_current(&folders));
    let library = Library::current(&db, Some(library), &mut folders).unwrap();
    assert_eq!(library.revision, revision, "the library itself is kept");
    assert!(library.index.is_current(&folders));
}

#[test]
fn tracker_reads_outside_writes() {
    // A setting that a database tool wrote to the file.
    let folder = crate::test_support::scratch("tracker");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("vaultime.db");
    let db = Database::open(&path).unwrap();
    let folders = &mut FolderCache::default();
    let library = Library::current(&db, None, folders).unwrap();
    let tool = rusqlite::Connection::open(&path).unwrap();
    tool.execute(
        "UPDATE settings SET value = '60' WHERE key = ?1",
        [IDLE_THRESHOLD_SETTING],
    )
    .unwrap();
    drop(tool);
    let library = Library::current(&db, Some(library), folders).unwrap();
    assert_eq!(library.settings.idle_threshold, Duration::from_secs(60));
    drop(db);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn failed_settings_read_fails_tick() {
    let db = Database::open_in_memory().unwrap();
    db.with_conn(|conn| {
        conn.execute_batch("DROP TABLE settings").unwrap();
        Ok(())
    })
    .unwrap();
    assert!(Library::current(&db, None, &mut FolderCache::default()).is_err());
}

/// Starts a real installed game and checks that a session opens and closes.
/// Set `VAULTIME_GAME_EXE` and `VAULTIME_GAME_FOLDER` (the Steam install
/// folder) and run `cargo test -- --ignored --nocapture real_game`.
#[test]
#[ignore = "starts a real game"]
fn tracks_a_real_game() {
    let exe = std::env::var("VAULTIME_GAME_EXE").unwrap();
    let folder = std::env::var("VAULTIME_GAME_FOLDER").unwrap();
    let db = Arc::new(Database::open_in_memory().unwrap());
    devices::ensure_device(&db, ENGINE_PC, "test", "0.1.0").unwrap();
    let game = games::create_game(
        &db,
        &CreateGame {
            title: "Real Game".into(),
            executable_path: Some(exe.clone()),
            install_folder: Some(folder.clone()),
            launcher_source: Some("steam".into()),
        },
    )
    .unwrap();
    let engine = TrackingEngine::start(
        Arc::clone(&db),
        Arc::default(),
        Arc::default(),
        Arc::default(),
    );

    let mut child = std::process::Command::new(&exe)
        .current_dir(std::path::Path::new(&exe).parent().unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while sessions::get_active_sessions(&db, ENGINE_PC)
        .unwrap()
        .is_empty()
    {
        assert!(Instant::now() < deadline, "the game was not seen");
        std::thread::sleep(Duration::from_millis(250));
    }
    println!("session opened");
    std::thread::sleep(Duration::from_secs(15));

    // End every process of the game, it may have restarted itself through Steam.
    let _ = child.kill();
    let _ = child.wait();
    let mut system = sysinfo::System::new().unwrap();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    for process in ProcessList::default().refresh() {
        if crate::platform::process::runs_from_folder(&process, &folder)
            && let Some(running) = system.process(sysinfo::Pid::from_u32(process.pid))
        {
            running.kill();
        }
    }
    let deadline = Instant::now() + POLL_INTERVAL * 3;
    while !sessions::get_active_sessions(&db, ENGINE_PC)
        .unwrap()
        .is_empty()
    {
        assert!(Instant::now() < deadline, "the session did not close");
        std::thread::sleep(Duration::from_millis(250));
    }
    engine.shutdown();

    let session = &sessions::list_sessions_for_game(&db, &game.id).unwrap()[0];
    println!(
        "session closed: runtime {} ms, active {} ms, idle {} ms, {}",
        session.runtime_ms, session.active_ms, session.idle_ms, session.integrity_status
    );
    assert!(session.closed_cleanly);
    // Runtime grows once per tick, so a tick is all the test can count on.
    assert!(u128::from(session.runtime_ms.unsigned_abs()) >= POLL_INTERVAL.as_millis());
}

/// Times the parts of a tick on a library of 300 games, half of them
/// matched by their install folder, against the processes running here:
/// `cargo test --release -- --ignored --nocapture tick_timings`.
#[test]
#[ignore = "prints timings"]
fn tick_timings() {
    const GAMES: usize = 300;
    const ROUNDS: u32 = 50;
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, "device", "test", "0.1.0").unwrap();
    // Folders that do not exist, named as this system names them.
    let games_root = if cfg!(windows) { r"C:\Games" } else { "/games" };
    for index in 0..GAMES {
        let steam = index % 2 == 0;
        let folder = std::path::Path::new(games_root).join(format!("Game {index}"));
        let program = folder.join("Bin").join(format!("game{index}.exe"));
        games::create_game(
            &db,
            &CreateGame {
                title: format!("Game {index}"),
                executable_path: Some(program.to_string_lossy().into_owned()),
                install_folder: Some(folder.to_string_lossy().into_owned()),
                launcher_source: steam.then(|| "steam".into()),
            },
        )
        .unwrap();
    }
    let mut list = ProcessList::default();
    let mut folders = FolderCache::default();
    let time = |label: &str, run: &mut dyn FnMut()| {
        run();
        let started = Instant::now();
        for _ in 0..ROUNDS {
            run();
        }
        println!("{label}: {:?}", started.elapsed() / ROUNDS);
    };
    time("settings", &mut || {
        TrackingSettings::load(&db).unwrap();
    });
    time("local games", &mut || {
        games::list_local_games(&db).unwrap();
    });
    time("ignored", &mut || {
        ignored::paths(&db).unwrap();
    });
    let kept_library = Library::current(&db, None, &mut folders).unwrap();
    let mut kept_library = Some(kept_library);
    time("library kept", &mut || {
        kept_library = Some(Library::current(&db, kept_library.take(), &mut folders).unwrap());
    });
    time("processes", &mut || {
        list.refresh();
    });
    time("activity", &mut || {
        capture_activity_snapshot();
    });
    let tracked = games::list_local_games(&db).unwrap();
    let processes = list.refresh();
    let snapshot = capture_activity_snapshot();
    println!("{} processes", processes.len());
    time("index", &mut || {
        GameIndex::new(&tracked, &HashMap::new(), &mut folders);
    });
    time("index, folders resolved anew", &mut || {
        GameIndex::new(&tracked, &HashMap::new(), &mut FolderCache::default());
    });
    let index = GameIndex::new(&tracked, &HashMap::new(), &mut folders);
    time("observe", &mut || {
        observe_games(&tracked, &index, &processes, &snapshot, &mut list);
    });
    let live = LiveSessions::default();
    let mut active = HashMap::new();
    let mut seen = SeenPrograms::default();
    let mut kept = Kept::default();
    time("whole tick", &mut || {
        poll_tick(
            &db,
            "device",
            &HashSet::new(),
            &live,
            &mut kept,
            &mut seen,
            &mut active,
        )
        .unwrap();
    });
}

/// An engine that tracks the test binary itself as a game, with its session
/// open. Returns the database, the engine and the game's id.
fn tracking_this_binary() -> (Arc<Database>, TrackingEngine, String) {
    let db = Arc::new(Database::open_in_memory().unwrap());
    devices::ensure_device(&db, ENGINE_PC, "test", "0.1.0").unwrap();
    let exe = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let game = games::create_game(
        &db,
        &CreateGame {
            title: "Test Binary".into(),
            executable_path: Some(exe),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap();

    let engine = TrackingEngine::start(
        Arc::clone(&db),
        Arc::default(),
        Arc::default(),
        Arc::default(),
    );
    let deadline = Instant::now() + POLL_INTERVAL;
    while sessions::get_active_sessions(&db, ENGINE_PC)
        .unwrap()
        .is_empty()
    {
        assert!(Instant::now() < deadline, "no session started");
        std::thread::sleep(Duration::from_millis(20));
    }
    (db, engine, game.id)
}

/// The ends recorded of the sessions of `game_id`.
fn ends_of(db: &Database, game_id: &str) -> usize {
    session_events::list_events_for_game(db, game_id)
        .unwrap()
        .iter()
        .filter(|event| event.event_type == "ended")
        .count()
}

#[test]
fn shutdown_closes_sessions_at_once() {
    // Running sessions close without waiting for a tick.
    let (db, engine, game_id) = tracking_this_binary();

    let started = Instant::now();
    engine.shutdown();
    assert!(started.elapsed() < POLL_INTERVAL);
    assert!(
        sessions::get_active_sessions(&db, ENGINE_PC)
            .unwrap()
            .is_empty()
    );
    let closed = &sessions::list_sessions_for_game(&db, &game_id).unwrap()[0];
    assert!(closed.closed_cleanly);
    assert_eq!(closed.integrity_status, "local");
}

#[test]
fn quit_notice_closes_first() {
    // Two notices at once, as a signal and the tray's Quit, each on its own
    // thread, then the quit's end on this one, which backs up after it.
    let (db, engine, game_id) = tracking_this_binary();
    std::thread::scope(|scope| {
        let notices: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    engine.shutdown();
                    // Closed once this thread is done with it.
                    sessions::get_active_sessions(&db, ENGINE_PC)
                        .unwrap()
                        .is_empty()
                })
            })
            .collect();
        for notice in notices {
            assert!(notice.join().unwrap(), "closed before the notice returned");
        }
    });
    let closed = sessions::list_sessions_for_game(&db, &game_id).unwrap();
    assert_eq!(ends_of(&db, &game_id), 1);

    let started = Instant::now();
    engine.shutdown();
    assert!(started.elapsed() < POLL_INTERVAL);
    assert_eq!(ends_of(&db, &game_id), 1, "nothing left to do");
    let again = sessions::list_sessions_for_game(&db, &game_id).unwrap();
    assert_eq!(again[0].ended_at_wall, closed[0].ended_at_wall);
    assert!(closed[0].closed_cleanly);
    assert!(!engine.is_running());
}

#[test]
fn close_holds_tracking() {
    // As a logout ends the login session, before the quit.
    let (db, engine, game_id) = tracking_this_binary();
    engine.close_sessions();
    let none_open = || {
        sessions::get_active_sessions(&db, ENGINE_PC)
            .unwrap()
            .is_empty()
    };
    assert!(none_open());
    assert!(!engine.is_running());
    // The game still runs, and a tick opens no session for it.
    engine.tick_once();
    assert!(none_open());
    engine.shutdown();
    assert_eq!(ends_of(&db, &game_id), 1);
}

#[test]
fn stuck_tick_never_holds_quit() {
    // A tick that waits for an X server that stopped answering holds the
    // tracker, here this thread.
    let (db, engine, _) = tracking_this_binary();
    let work = Arc::clone(engine.work.as_ref().unwrap());
    let stuck = work.tracker();
    let started = Instant::now();
    engine.shutdown_within(Duration::from_millis(50));
    assert!(started.elapsed() < POLL_INTERVAL);
    // Left open for the next start to recover.
    assert_eq!(
        sessions::get_active_sessions(&db, ENGINE_PC).unwrap().len(),
        1
    );
    assert!(!engine.is_running());
    // A second quit gives up on it at once.
    engine.shutdown();
    assert!(started.elapsed() < POLL_INTERVAL);
    drop(stuck);
}

#[test]
fn failed_close_never_doubles() {
    // The end write of a close fails, and the shutdown is called off.
    let (db, engine, game_id) = tracking_this_binary();
    let open = || sessions::get_active_sessions(&db, ENGINE_PC).unwrap().len();
    // Caught up with the library, which the failed write leaves as it was.
    engine.tick_once();
    let tracked = engine.work.as_ref().unwrap().tracker().tracked_as.clone();
    assert_eq!(tracked, Some((ENGINE_PC.to_owned(), db.revision())));
    let run = |sql: &str| {
        db.with_conn(|conn| conn.execute_batch(sql).map_err(crate::db::repo::map_db))
            .unwrap();
    };
    run(
        "CREATE TEMP TRIGGER refuse_end BEFORE UPDATE OF ended_at_wall ON sessions
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    );
    engine.close_sessions();
    assert_eq!(open(), 1);
    run("DROP TRIGGER refuse_end;");
    engine.go_on();
    // The session left open closes before the game gets a new one.
    engine.tick_once();
    assert_eq!(open(), 1);
    engine.shutdown();
    assert_eq!(open(), 0);
    assert_eq!(
        sessions::list_sessions_for_game(&db, &game_id)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn hold_outlasts_restore() {
    // A restore that ends after a close, as the shutdown goes on.
    let (db, engine, game_id) = tracking_this_binary();
    engine.close_sessions();
    assert_eq!(engine.while_paused(&db, || Ok(7)).unwrap(), 7);
    assert!(!engine.is_running());
    engine.tick_once();
    assert!(
        sessions::get_active_sessions(&db, ENGINE_PC)
            .unwrap()
            .is_empty()
    );
    engine.shutdown();
    assert_eq!(ends_of(&db, &game_id), 1);
}

#[test]
fn checkpoint_stores_last_tick() {
    let (db, game_id) = library_with("Saved Game");
    let db = Arc::new(db);
    let started = Utc::now() - chrono::Duration::minutes(1);
    let open = sessions::create_session_at(&db, &game_id, "device", started).unwrap();
    let ago = Duration::from_secs(5);
    let mut session = ActiveSession::new(
        open.id.clone(),
        game_id.clone(),
        Instant::now().checked_sub(ago).unwrap(),
        Utc::now() - chrono::Duration::from_std(ago).unwrap(),
        integrity::STATUS_LOCAL.into(),
    );
    // A tick that counts, too soon after the start for a checkpoint.
    apply_observation(
        &db,
        &mut session,
        PLAYING,
        &settings(),
        &desktop(Duration::ZERO),
        &Clocks {
            now: Instant::now(),
            wall: Utc::now(),
            since_boot_ms: None,
            asleep_ms: None,
            waited_ms: 0,
            boot: OnceCell::from(None),
            device_id: None,
        },
    )
    .unwrap();
    let counted = session.runtime_ms;
    assert!(counted > 0);
    let work = Work {
        db: Arc::clone(&db),
        live: Arc::default(),
        held: AtomicBool::new(false),
        tracker: parking_lot::Mutex::new(Tracker {
            active: HashMap::from([(game_id.clone(), session)]),
            ..Tracker::default()
        }),
    };
    let checkpoints = || {
        db.with_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM session_events WHERE session_id = ?1 AND event_type = 'heartbeat'",
                [&open.id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap()
    };
    let before = checkpoints();

    work.checkpoint();
    assert_eq!(checkpoints(), before + 1);
    let stored = &sessions::list_sessions_for_game(&db, &game_id).unwrap()[0];
    assert_eq!(stored.runtime_ms, counted);
    // The database holds them now.
    work.checkpoint();
    assert_eq!(checkpoints(), before + 1);
}

struct Fixture {
    db: Database,
    game_id: String,
    session_id: String,
}

fn fixture() -> Fixture {
    fixture_from(Utc::now())
}

/// A game with a session that started at `started` and still runs.
fn fixture_from(started: DateTime<Utc>) -> Fixture {
    let (db, game_id) = library_with("Gap Game");
    let session = sessions::create_session_at(&db, &game_id, "device", started).unwrap();
    Fixture {
        db,
        game_id,
        session_id: session.id,
    }
}

/// An open session whose previous tick was `mono` ago on the monotonic
/// clock and `wall` ago on the wall clock.
fn session_after(f: &Fixture, mono: Duration, wall: chrono::Duration) -> ActiveSession {
    ActiveSession::new(
        f.session_id.clone(),
        f.game_id.clone(),
        Instant::now().checked_sub(mono).unwrap(),
        Utc::now() - wall,
        integrity::STATUS_LOCAL.into(),
    )
}

fn tick(f: &Fixture, session: &mut ActiveSession) {
    tick_at(f, session, None);
}

fn tick_at(f: &Fixture, session: &mut ActiveSession, asleep_ms: Option<i64>) {
    tick_waited(f, session, asleep_ms, 0);
}

/// A tick after the tracker waited `waited_ms` for the database since the
/// tick before.
fn tick_waited(f: &Fixture, session: &mut ActiveSession, asleep_ms: Option<i64>, waited_ms: i64) {
    apply_observation(
        &f.db,
        session,
        PLAYING,
        &settings(),
        &desktop(Duration::ZERO),
        &Clocks {
            now: Instant::now(),
            wall: Utc::now(),
            since_boot_ms: None,
            asleep_ms,
            waited_ms,
            boot: OnceCell::from(None),
            device_id: None,
        },
    )
    .unwrap();
}

#[test]
fn restore_waits_for_running_games() {
    // Tracking goes on after, also as the PC a restore made this one.
    integrity::ledger::act_as(Some(&integrity::ledger::test_pc("device")));
    let (db, game_id) = library_with("Restored Game");
    let db = Arc::new(db);
    // The engine's thread acts as a PC of its own, so it leaves the session alone.
    let engine = TrackingEngine::start(
        Arc::clone(&db),
        Arc::default(),
        Arc::default(),
        Arc::default(),
    );
    let open = sessions::create_session(&db, &game_id, "device").unwrap();

    let refused = engine.while_paused(&db, || Ok(()));
    assert!(refused.is_err());
    assert!(engine.is_running());

    sessions::end_session(&db, &open.id, 0, 0, 0, integrity::STATUS_LOCAL).unwrap();
    assert_eq!(engine.while_paused(&db, || Ok(7)).unwrap(), 7);
    assert!(engine.is_running());
    // A restore that made this PC another one lets tracking go on too.
    let desktop = integrity::ledger::test_pc("desktop");
    engine
        .while_paused(&db, || {
            integrity::ledger::act_as(Some(&desktop));
            Ok(())
        })
        .unwrap();
    assert!(engine.is_running());
    // The next one waits for the games of the PC it is now.
    devices::ensure_device(&db, "desktop", "test", "0.1.0").unwrap();
    sessions::create_session(&db, &game_id, "desktop").unwrap();
    assert!(engine.while_paused(&db, || Ok(())).is_err());
    assert!(engine.is_running());
    engine.shutdown();
}

#[test]
fn panicked_restore_lets_tracking_on() {
    // The blocking pool catches the panic, so Vaultime runs on.
    let (db, _) = library_with("Broken Restore");
    let engine = TrackingEngine::idle();
    let restored = catch_unwind(AssertUnwindSafe(|| {
        engine.while_paused(&db, || -> crate::error::Result<()> {
            assert!(engine.is_paused());
            panic!("the import breaks")
        })
    }));
    assert!(restored.is_err());
    assert!(!engine.is_paused());
    // The next restore is not held up either.
    assert_eq!(engine.while_paused(&db, || Ok(7)).unwrap(), 7);
}

#[test]
fn restore_refused_once_shut_down() {
    // A restore that downloaded its backup as Vaultime quit, its game
    // closed by the shutdown.
    let (db, engine, game_id) = tracking_this_binary();
    engine.shutdown();
    let mut ran = false;
    let refused = engine.while_paused(&db, || {
        ran = true;
        Ok(())
    });
    assert!(refused.unwrap_err().user_message().contains("quits"));
    assert!(!ran);
    assert_eq!(ends_of(&db, &game_id), 1);
}

#[test]
fn play_meanwhile_refuses_import() {
    integrity::ledger::act_as(Some(&integrity::ledger::test_pc("device")));
    let (db, game_id) = library_with("Played Meanwhile");
    let play = |device: &str| {
        let played = sessions::create_session(&db, &game_id, device).unwrap();
        sessions::end_session(&db, &played.id, 0, 0, 0, integrity::STATUS_LOCAL).unwrap();
    };
    play("device");
    let recorded = TrackingEngine::may_restore(&db).unwrap();
    assert!(recorded.check(&db).is_ok());
    // Another device's play a merge brought comes again with the next one.
    devices::ensure_device(&db, "laptop", "test", "0.1.0").unwrap();
    play("laptop");
    assert!(recorded.check(&db).is_ok());
    play("device");
    let refused = recorded.check(&db).unwrap_err().user_message();
    assert!(
        refused.starts_with(concat!("This ", device!(), " recorded play")),
        "{refused}"
    );
    // A restore started again knows of it.
    assert!(TrackingEngine::may_restore(&db).unwrap().check(&db).is_ok());
}

#[test]
fn go_on_waits_for_restore() {
    // A shutdown called off while a restore swaps the history.
    let (db, engine, game_id) = tracking_this_binary();
    let (db, engine) = (&db, &engine);
    let open = || sessions::get_active_sessions(db, ENGINE_PC).unwrap().len();
    engine.close_sessions();
    let (inside, restoring) = std::sync::mpsc::channel();
    let (finish, finished) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            engine
                .while_paused(db, || {
                    inside.send(()).unwrap();
                    finished.recv().unwrap();
                    Ok(())
                })
                .unwrap();
        });
        restoring.recv().unwrap();
        engine.go_on();
        assert!(!engine.is_running());
        engine.tick_once();
        assert_eq!(open(), 0, "the restore still pauses tracking");
        finish.send(()).unwrap();
    });
    assert!(engine.is_running());
    // The game still runs and gets a session of its own.
    engine.tick_once();
    assert_eq!(open(), 1);
    engine.shutdown();
    assert_eq!(ends_of(db, &game_id), 2);
}

#[test]
fn idle_engine_restores_never_tracks() {
    integrity::ledger::act_as(Some(&integrity::ledger::test_pc("phone")));
    let (db, _) = library_with("Phone Game");
    let engine = TrackingEngine::idle();
    assert!(!engine.is_running());
    assert_eq!(engine.while_paused(&db, || Ok(7)).unwrap(), 7);
    assert!(!engine.is_running());
    engine.shutdown();
}

#[test]
fn tracker_follows_takeover_without_restart() {
    let db = Database::open_in_memory().unwrap();
    for pc in ["fresh", "desktop"] {
        devices::ensure_device(&db, pc, "test", "0.1.0").unwrap();
    }
    integrity::ledger::act_as(Some(&integrity::ledger::test_pc("fresh")));
    let live = LiveSessions::default();
    let mut tracker = Tracker::default();
    tracker.tick(&db, &live);
    assert_eq!(tracking_as(&tracker), Some("fresh"));

    // One session of the PC taken over still holds a running game open.
    let game = this_test_as_a_game(&db);
    let left = sessions::create_session(&db, &game.id, "desktop").unwrap();
    // As a restore took that PC over, this PC continues as it.
    integrity::ledger::act_as(Some(&integrity::ledger::test_pc("desktop")));
    tracker.tick(&db, &live);

    assert_eq!(tracking_as(&tracker), Some("desktop"));
    let stored = db
        .with_conn(|conn| sessions::stored_session(conn, &left.id).map_err(crate::db::repo::map_db))
        .unwrap();
    assert!(stored.ended_at_wall.is_some() && !stored.closed_cleanly);
    let running = sessions::get_active_sessions(&db, "desktop").unwrap();
    assert_eq!(running.len(), 1);
    assert_ne!(running[0].id, left.id);
    end_all_sessions(&db, &live, tracker.active);
}

/// A game whose program is this test's own, so it runs.
fn this_test_as_a_game(db: &Database) -> crate::db::models::Game {
    let exe = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    games::create_game(
        db,
        &CreateGame {
            title: "This test".into(),
            executable_path: Some(exe),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap()
}

#[test]
fn tracks_after_left_session_closes() {
    // A session of the game left open, which the database first refuses to close.
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, "pc", "test", "0.1.0").unwrap();
    integrity::ledger::act_as(Some(&integrity::ledger::test_pc("pc")));
    let game = this_test_as_a_game(&db);
    let left = sessions::create_session(&db, &game.id, "pc").unwrap();
    let sql = |sql: &str| {
        db.with_conn(|conn| conn.execute_batch(sql).map_err(crate::db::repo::map_db))
            .unwrap();
    };
    let live = LiveSessions::default();
    let mut tracker = Tracker::default();

    sql("CREATE TRIGGER refuse_closing BEFORE UPDATE ON sessions
         BEGIN SELECT RAISE(ABORT, 'refused'); END;");
    tracker.tick(&db, &live);
    assert_eq!(tracking_as(&tracker), None);
    assert!(tracker.active.is_empty(), "no second session of the game");

    sql("DROP TRIGGER refuse_closing");
    tracker.tick(&db, &live);
    assert_eq!(tracking_as(&tracker), Some("pc"));
    let running = sessions::get_active_sessions(&db, "pc").unwrap();
    assert_eq!(running.len(), 1);
    assert_ne!(running[0].id, left.id);
    end_all_sessions(&db, &live, tracker.active);
}

/// The PC `tracker` tracks as, once it closed what that PC left open.
fn tracking_as(tracker: &Tracker) -> Option<&str> {
    tracker.tracked_as.as_ref().map(|(pc, _)| pc.as_str())
}

#[test]
fn fill_closes_rebuilt_session() {
    // A session of this PC whose row a restore with an earlier version
    // lost while the game ran, which a fill after the start gives back open.
    let pc = crate::backup::testing::Pc::new("desktop-fill-open");
    let this = pc.context.device_id.as_str();
    let game = this_test_as_a_game(&pc.db);
    let live = LiveSessions::default();
    let mut tracker = Tracker::default();
    tracker.tick(&pc.db, &live);
    let running = tracker.active[&game.id].session_id.clone();
    let left = sessions::create_session(&pc.db, &game.id, this).unwrap().id;
    pc.db
        .with_conn(|conn| {
            conn.execute_batch(&format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM sessions WHERE id = '{left}';
                 PRAGMA foreign_keys=ON;"
            ))
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    crate::db::dangling::fill(&pc.db).unwrap();
    assert_eq!(
        sessions::get_active_sessions(&pc.db, this).unwrap().len(),
        2
    );

    tracker.tick(&pc.db, &live);
    let stored = pc
        .db
        .with_conn(|conn| sessions::stored_session(conn, &left).map_err(crate::db::repo::map_db))
        .unwrap();
    assert!(stored.ended_at_wall.is_some() && !stored.closed_cleanly);
    assert_eq!(stored.integrity_status, integrity::STATUS_RECOVERED);
    let open: Vec<String> = sessions::get_active_sessions(&pc.db, this)
        .unwrap()
        .into_iter()
        .map(|session| session.id)
        .collect();
    assert_eq!(open, [running]);
    end_all_sessions(&pc.db, &live, tracker.active);
}

#[test]
fn failing_step_is_caught() {
    // A step that returns an error or panics.
    assert_eq!(run_guarded("a step", || Ok(())), Guarded::Done);
    assert_eq!(
        run_guarded("a step", || Err(VaultimeError::Tracking("refused".into()))),
        Guarded::Failed
    );
    assert_eq!(
        run_guarded("a step", || panic!("a platform API went wrong")),
        Guarded::Panicked
    );
}

/// One running session of the fixture's game, as the tracker holds it, on
/// a PC whose clock that counts through sleep agrees with the wall clock.
fn tracked(f: &Fixture) -> HashMap<String, ActiveSession> {
    let mut session = session_after(f, Duration::from_secs(5), chrono::Duration::seconds(5));
    session.last_since_boot_ms = Some(session.last_wall_at.timestamp_millis());
    HashMap::from([(f.game_id.clone(), session)])
}

fn is_open(f: &Fixture) -> bool {
    !sessions::get_active_sessions(&f.db, "device")
        .unwrap()
        .is_empty()
}

fn ended_at(f: &Fixture) -> Option<String> {
    f.db.with_conn(|conn| {
        sessions::stored_session(conn, &f.session_id).map_err(crate::db::repo::map_db)
    })
    .unwrap()
    .ended_at_wall
}

/// The clocks of a tick at `wall` that follows the last one right away, on
/// a clock that counts through sleep and agrees with the wall clock.
fn clocks_at(wall: DateTime<Utc>) -> Clocks {
    Clocks {
        now: Instant::now(),
        wall,
        since_boot_ms: Some(wall.timestamp_millis()),
        asleep_ms: None,
        waited_ms: 0,
        boot: OnceCell::from(None),
        device_id: None,
    }
}

/// The tracker counted a tick of the running game at `wall`.
fn counted_at(active: &mut HashMap<String, ActiveSession>, f: &Fixture, wall: DateTime<Utc>) {
    let session = active.get_mut(&f.game_id).unwrap();
    session.last_tick_at = Instant::now();
    session.last_wall_at = wall;
    session.last_since_boot_ms = Some(wall.timestamp_millis());
}

#[test]
fn session_ends_after_missed_ticks() {
    // Its game must be missing for several ticks in a row.
    let f = fixture();
    let live = LiveSessions::default();
    let mut active = tracked(&f);
    let missing = HashMap::new();
    let running = HashMap::from([(f.game_id.clone(), PLAYING)]);

    for _ in 1..MISSED_TICKS_BEFORE_END {
        end_finished_sessions(&f.db, &live, &mut active, &missing, &clocks_at(Utc::now()));
    }
    assert!(active.contains_key(&f.game_id));
    // Back in the list, so missing again starts the count over.
    end_finished_sessions(&f.db, &live, &mut active, &running, &clocks_at(Utc::now()));
    for _ in 1..MISSED_TICKS_BEFORE_END {
        end_finished_sessions(&f.db, &live, &mut active, &missing, &clocks_at(Utc::now()));
    }
    assert!(active.contains_key(&f.game_id));
    assert!(is_open(&f));

    end_finished_sessions(&f.db, &live, &mut active, &missing, &clocks_at(Utc::now()));
    assert!(active.is_empty());
    assert!(!is_open(&f));
}

#[test]
fn ends_where_game_went_missing() {
    // Also when the ticks that miss it come only after a sleep.
    let f = fixture();
    let live = LiveSessions::default();
    let mut active = tracked(&f);
    let running = HashMap::from([(f.game_id.clone(), PLAYING)]);
    let missing = HashMap::new();
    let step = chrono::Duration::from_std(POLL_INTERVAL).unwrap();
    let first = Utc::now();
    let back = first + step;
    let gone = back + step;

    // Missing once, back again, then gone for good.
    end_finished_sessions(&f.db, &live, &mut active, &missing, &clocks_at(first));
    counted_at(&mut active, &f, back);
    end_finished_sessions(&f.db, &live, &mut active, &running, &clocks_at(back));
    end_finished_sessions(&f.db, &live, &mut active, &missing, &clocks_at(gone));
    // The next tick came only after the PC slept for hours.
    let woke = gone + chrono::Duration::hours(5);
    for _ in 1..MISSED_TICKS_BEFORE_END {
        end_finished_sessions(&f.db, &live, &mut active, &missing, &clocks_at(woke));
    }
    assert!(active.is_empty());
    assert_eq!(ended_at(&f), Some(integrity::format_timestamp(gone)));
}

#[test]
fn ends_at_tick_before_sleep() {
    // A game gone at the first tick after a sleep, a short one included.
    // Hours on the wall clock alone as Linux sleeps, and half a minute
    // only the time asleep tells, too short for the gap limit.
    for (asleep, slept_ms) in [
        (chrono::Duration::hours(8), 0),
        (chrono::Duration::seconds(30), 30_000),
    ] {
        let f = fixture_from(Utc::now() - chrono::Duration::minutes(1));
        let live = LiveSessions::default();
        let mut active = tracked(&f);
        let session = active.get_mut(&f.game_id).unwrap();
        session.last_asleep_ms = Some(1_000);
        let last = session.last_wall_at;
        let woke = Clocks {
            now: Instant::now(),
            wall: last + asleep + chrono::Duration::from_std(POLL_INTERVAL).unwrap(),
            since_boot_ms: None,
            asleep_ms: Some(1_000 + slept_ms),
            waited_ms: 0,
            boot: OnceCell::from(None),
            device_id: None,
        };

        for _ in 0..MISSED_TICKS_BEFORE_END {
            end_finished_sessions(&f.db, &live, &mut active, &HashMap::new(), &woke);
        }
        assert!(active.is_empty());
        assert_eq!(ended_at(&f), Some(integrity::format_timestamp(last)));
    }
}

#[test]
fn stop_ends_play_before_sleep() {
    // Tracking stops right after a sleep while the game still runs.
    let f = fixture_from(Utc::now() - chrono::Duration::hours(6));
    let session = session_after(&f, Duration::from_secs(5), chrono::Duration::hours(5));
    let last = session.last_wall_at;

    end_all_sessions(
        &f.db,
        &LiveSessions::default(),
        HashMap::from([(f.game_id.clone(), session)]),
    );
    assert_eq!(ended_at(&f), Some(integrity::format_timestamp(last)));
}

#[test]
fn stop_ends_where_game_vanished() {
    // Tracking stops after the game went missing at a tick.
    let f = fixture();
    let live = LiveSessions::default();
    let mut active = tracked(&f);
    let gone = Utc::now();
    end_finished_sessions(&f.db, &live, &mut active, &HashMap::new(), &clocks_at(gone));

    end_all_sessions(&f.db, &live, active);
    assert_eq!(ended_at(&f), Some(integrity::format_timestamp(gone)));
}

#[test]
fn end_leaves_out_unnoted_step() {
    let poll = chrono::Duration::from_std(POLL_INTERVAL).unwrap();
    // The wall clock set ahead, back, and hours ahead in the tick that
    // found the game gone, which no event notes.
    for step in [
        chrono::Duration::seconds(30),
        chrono::Duration::seconds(-30),
        chrono::Duration::hours(2),
    ] {
        let f = fixture_from(Utc::now() - chrono::Duration::minutes(1));
        let live = LiveSessions::default();
        let mut active = tracked(&f);
        let last = active[&f.game_id].last_wall_at;
        let mut gone = clocks_at(last + poll);
        gone.wall += step;
        for _ in 0..MISSED_TICKS_BEFORE_END {
            end_finished_sessions(&f.db, &live, &mut active, &HashMap::new(), &gone);
        }
        assert!(active.is_empty());
        assert_eq!(ended_at(&f), Some(integrity::format_timestamp(last + poll)));
    }
}

#[test]
fn ends_by_monotonic_clock_alone() {
    // No boot clock reads here.
    let f = fixture_from(Utc::now() - chrono::Duration::minutes(1));
    let session = session_after(&f, Duration::from_secs(5), chrono::Duration::seconds(5));
    let last = session.last_wall_at;
    let gone = Clocks {
        now: session.last_tick_at + POLL_INTERVAL,
        wall: last + chrono::Duration::seconds(35),
        since_boot_ms: None,
        asleep_ms: None,
        waited_ms: 0,
        boot: OnceCell::from(None),
        device_id: None,
    };
    let poll = chrono::Duration::from_std(POLL_INTERVAL).unwrap();
    assert_eq!(session.end_at(&gone), last + poll);
}

#[test]
fn failed_end_is_retried_later() {
    // The database refuses to close the session at first.
    let f = fixture();
    let live = LiveSessions::default();
    let mut active = tracked(&f);
    let missing = HashMap::new();
    let refuse = |sql: &str| {
        f.db.with_conn(|conn| conn.execute_batch(sql).map_err(crate::db::repo::map_db))
            .unwrap();
    };
    refuse(
        "CREATE TEMP TRIGGER refuse_end BEFORE UPDATE OF ended_at_wall ON sessions
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    );

    for _ in 0..MISSED_TICKS_BEFORE_END {
        end_finished_sessions(&f.db, &live, &mut active, &missing, &clocks_at(Utc::now()));
    }
    assert!(active.contains_key(&f.game_id));
    assert!(is_open(&f));

    refuse("DROP TRIGGER refuse_end;");
    end_finished_sessions(&f.db, &live, &mut active, &missing, &clocks_at(Utc::now()));
    assert!(active.is_empty());
    assert!(!is_open(&f));
}

#[test]
fn closed_session_is_let_go() {
    // A session closed elsewhere while the tracker held it.
    let f = fixture();
    let live = LiveSessions::default();
    let mut active = tracked(&f);
    sessions::end_session(&f.db, &f.session_id, 0, 0, 0, integrity::STATUS_LOCAL).unwrap();

    for _ in 0..MISSED_TICKS_BEFORE_END {
        end_finished_sessions(
            &f.db,
            &live,
            &mut active,
            &HashMap::new(),
            &clocks_at(Utc::now()),
        );
    }
    assert!(active.is_empty());
}

#[test]
fn start_closes_only_own_sessions() {
    // Sessions another PC left open stay open.
    let f = fixture();
    devices::ensure_device(&f.db, "laptop", "test", "0.1.0").unwrap();
    let theirs = sessions::create_session(&f.db, &f.game_id, "laptop").unwrap();
    let still_open = close_orphaned_sessions(&f.db, "device", &HashMap::new()).unwrap();
    assert!(still_open.is_empty());
    assert!(
        sessions::get_active_sessions(&f.db, "device")
            .unwrap()
            .is_empty()
    );
    let open = sessions::get_active_sessions(&f.db, "laptop").unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].id, theirs.id);
}

#[test]
fn engine_leaves_held_read_open() {
    let f = fixture();
    // As a phone's read writes one, which no tracker runs.
    let held = uuid::Uuid::new_v4().to_string();
    let start = "2026-11-30T20:00:00.000Z";
    f.db.with_transaction(|conn| {
        conn.execute(
            "INSERT INTO sessions (id, game_id, device_id, started_at_wall)
                 VALUES (?1, ?2, 'device', ?3)",
            rusqlite::params![held, f.game_id, start],
        )?;
        let payload = serde_json::json!({
            "game_id": f.game_id,
            "device_id": "device",
            "source": crate::tracking::usage::USAGE_SOURCE,
        });
        integrity::append_session_event(
            conn,
            &held,
            "started",
            start,
            Some(0),
            &payload.to_string(),
        )
    })
    .unwrap();
    let still_open = close_orphaned_sessions(&f.db, "device", &HashMap::new()).unwrap();
    assert!(still_open.is_empty());
    let open: Vec<String> = sessions::list_all_sessions(&f.db)
        .unwrap()
        .into_iter()
        .filter(|session| session.ended_at_wall.is_none())
        .map(|session| session.id)
        .collect();
    assert_eq!(open, [held], "the tracker's own left over session closed");
}

#[test]
fn start_leaves_held_session_open() {
    let f = fixture();
    let session = session_after(&f, Duration::ZERO, chrono::Duration::zero());
    let tracked = HashMap::from([(f.game_id.clone(), session)]);
    let still_open = close_orphaned_sessions(&f.db, "device", &tracked).unwrap();
    assert!(still_open.is_empty());
    let open = sessions::get_active_sessions(&f.db, "device").unwrap();
    assert_eq!(open.len(), 1);
}

#[test]
fn only_left_open_game_waits() {
    // Only a game with a session left open waits for it to close.
    let (db, left_open) = library_with("Left Open");
    let other = games::create_game(
        &db,
        &CreateGame {
            title: "Other".into(),
            executable_path: Some("other.exe".into()),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap();
    let running = HashMap::from([(left_open.clone(), PLAYING), (other.id.clone(), PLAYING)]);
    let mut active = HashMap::new();
    let withheld = HashSet::from([left_open]);
    start_sessions(
        &db,
        "device",
        &withheld,
        &LiveSessions::default(),
        &mut active,
        &running,
    );
    assert_eq!(active.keys().collect::<Vec<_>>(), [&other.id]);
}

#[test]
fn new_session_counts_from_start() {
    let (db, game_id) = library_with("New Game");
    let live = LiveSessions::default();
    let mut active = HashMap::new();
    let observed = HashMap::from([
        (game_id.clone(), PLAYING),
        ("not-running".to_owned(), GameObservation::default()),
    ]);
    start_sessions(
        &db,
        "device",
        &HashSet::new(),
        &live,
        &mut active,
        &observed,
    );
    // A game already tracked keeps its session.
    start_sessions(
        &db,
        "device",
        &HashSet::new(),
        &live,
        &mut active,
        &observed,
    );

    let open = sessions::get_active_sessions(&db, "device").unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(active.len(), 1);
    let session = &active[&game_id];
    assert_eq!(session.session_id, open[0].id);
    assert!(session.last_foreground_at.is_some());
    // The page's clock runs on from the start until the first tick counts.
    assert_eq!(live.get(&open[0].id), Some(LiveCounters::default()));
    assert_eq!(
        live.counted_at_ms(&open[0].id),
        Some(parse_wall_timestamp(&open[0].started_at_wall).timestamp_millis())
    );
}

/// Where the start of `session_id` lies on the PC's timeline.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn started_place(db: &Database, session_id: &str) -> Option<crate::tracking::timeline::Place> {
    let payload = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT payload_json FROM session_events
                 WHERE session_id = ?1 AND event_type = 'started'",
                [session_id],
                |row| row.get::<_, String>(0),
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    let payload: serde_json::Value = serde_json::from_str(&payload).unwrap();
    serde_json::from_value(payload[crate::tracking::timeline::PLACE_FIELD].clone()).ok()
}

/// Whether `value` or a value inside it is the text `name`.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn holds(value: &serde_json::Value, name: &str) -> bool {
    match value {
        serde_json::Value::String(text) => text == name,
        serde_json::Value::Array(values) => values.iter().any(|value| holds(value, name)),
        serde_json::Value::Object(fields) => fields.values().any(|value| holds(value, name)),
        _ => false,
    }
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn restart_keeps_place() {
    integrity::ledger::act_as(Some(&integrity::ledger::test_pc("device")));
    let (db, game_id) = library_with("Long Game");
    let running = HashMap::from([(game_id.clone(), PLAYING)]);
    let live = LiveSessions::default();
    let mut active = HashMap::new();
    start_sessions(&db, "device", &HashSet::new(), &live, &mut active, &running);
    let first = active[&game_id].session_id.clone();
    let before = started_place(&db, &first).unwrap();
    std::thread::sleep(Duration::from_millis(30));

    // Vaultime starts again while the game runs: the session it left open
    // closes, and the game goes on in a new one of the same start.
    let still_open = close_orphaned_sessions(&db, "device", &HashMap::new()).unwrap();
    assert!(still_open.is_empty());
    let mut active = HashMap::new();
    start_sessions(&db, "device", &HashSet::new(), &live, &mut active, &running);
    let second = active[&game_id].session_id.clone();
    assert_ne!(second, first);
    let after = started_place(&db, &second).unwrap();
    assert_eq!(after.boot, before.boot);
    assert_eq!(after.machine, before.machine);
    assert!(after.ms >= before.ms + 30, "{after:?} after {before:?}");
    assert_eq!(started_place(&db, &first), Some(before.clone()));

    // The key stands for the start the system names, which stays on the PC.
    let name = crate::platform::clock::boot_id().unwrap();
    assert_eq!(
        crate::tracking::timeline::boot_key(&name, "device"),
        Some(before.boot.clone())
    );
    // Windows names it by a count, so no text of the events may be it,
    // while numbers like the runtime may match it by chance. Nor the id of
    // the machine, which its key stands for.
    assert_ne!(before.boot, name);
    let machine = integrity::ledger::machine_id().unwrap();
    assert_eq!(
        crate::tracking::timeline::machine_key(&machine, "device"),
        Some(before.machine.clone())
    );
    let written = session_events::list_events_for_game(&db, &game_id).unwrap();
    assert!(written.iter().all(|event| {
        let payload: serde_json::Value = serde_json::from_str(&event.payload_json).unwrap();
        !holds(&payload, &name) && !holds(&payload, &machine)
    }));
    integrity::ledger::act_as(None);
}

#[test]
fn checkpoints_leave_library_revision() {
    // A start and an end of a session move it.
    let (db, game_id) = library_with("Long Game");
    let live = LiveSessions::default();
    let mut active = HashMap::new();
    let running = HashMap::from([(game_id.clone(), PLAYING)]);
    let before = db.revision();
    start_sessions(&db, "device", &HashSet::new(), &live, &mut active, &running);
    let started = db.revision();
    assert!(started > before);

    let session = &active[&game_id];
    let session_id = session.session_id.clone();
    let (now, wall) = (session.last_tick_at, session.last_wall_at);
    let step = chrono::Duration::from_std(POLL_INTERVAL).unwrap();
    let tick = |count: u32| Clocks {
        now: now + POLL_INTERVAL * count,
        wall: wall + step * i32::try_from(count).unwrap(),
        since_boot_ms: None,
        asleep_ms: None,
        waited_ms: 0,
        boot: OnceCell::from(None),
        device_id: None,
    };
    let events = || {
        db.with_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM session_events WHERE session_id = ?1",
                [&session_id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap()
    };
    let events_at_start = events();
    let past_a_checkpoint =
        u32::try_from(CHECKPOINT_INTERVAL.as_secs() / POLL_INTERVAL.as_secs()).unwrap() + 2;
    for count in 1..=past_a_checkpoint {
        count_running_sessions(
            &db,
            &live,
            &mut active,
            &running,
            &settings(),
            &desktop(Duration::ZERO),
            &tick(count),
        );
    }
    assert!(events() > events_at_start, "a checkpoint was written");
    assert_eq!(db.revision(), started);

    let missing = HashMap::from([(game_id.clone(), GameObservation::default())]);
    for count in 1..=MISSED_TICKS_BEFORE_END {
        end_finished_sessions(
            &db,
            &live,
            &mut active,
            &missing,
            &tick(past_a_checkpoint + count),
        );
    }
    assert!(active.is_empty());
    assert!(db.revision() > started);
}

#[test]
fn missed_tick_keeps_earlier_count() {
    let f = fixture();
    let live = LiveSessions::default();
    let start = clocks_at(Utc::now());
    let session = ActiveSession::new(
        f.session_id.clone(),
        f.game_id.clone(),
        start.now,
        start.wall,
        integrity::STATUS_LOCAL.into(),
    );
    let mut active = HashMap::from([(f.game_id.clone(), session)]);
    let step = chrono::Duration::from_std(POLL_INTERVAL).unwrap();
    let tick = |count: u32| Clocks {
        now: start.now + POLL_INTERVAL * count,
        wall: start.wall + step * i32::try_from(count).unwrap(),
        since_boot_ms: None,
        asleep_ms: None,
        waited_ms: 0,
        boot: OnceCell::from(None),
        device_id: None,
    };
    let running = HashMap::from([(f.game_id.clone(), PLAYING)]);
    let missing = HashMap::from([(f.game_id.clone(), GameObservation::default())]);
    let count = |active: &mut HashMap<String, ActiveSession>,
                 observed: &HashMap<String, GameObservation>,
                 clocks: &Clocks| {
        count_running_sessions(
            &f.db,
            &live,
            active,
            observed,
            &settings(),
            &desktop(Duration::ZERO),
            clocks,
        );
        end_finished_sessions(&f.db, &live, active, observed, clocks);
    };
    let counted = |runtime_ms| LiveCounters {
        runtime_ms,
        active_ms: runtime_ms,
        idle_ms: 0,
    };

    count(&mut active, &running, &tick(1));
    count(&mut active, &missing, &tick(2));
    assert!(active.contains_key(&f.game_id));
    assert_eq!(live.get(&f.session_id), Some(counted(5_000)));
    assert_eq!(
        live.counted_at_ms(&f.session_id),
        Some(tick(1).wall.timestamp_millis())
    );

    // Back at the next tick, it counts the time since the last one.
    count(&mut active, &running, &tick(3));
    assert_eq!(live.get(&f.session_id), Some(counted(15_000)));
    assert_eq!(
        live.counted_at_ms(&f.session_id),
        Some(tick(3).wall.timestamp_millis())
    );
}

#[test]
fn regular_tick_counts_active_time() {
    let f = fixture();
    let mut session = session_after(&f, Duration::from_secs(5), chrono::Duration::seconds(5));
    tick(&f, &mut session);

    assert!(session.runtime_ms >= 5_000);
    assert_eq!(session.active_ms, session.runtime_ms);
    assert_eq!(session.integrity_status, integrity::STATUS_LOCAL);
}

#[test]
fn sleep_gap_is_skipped_unflagged() {
    let f = fixture_from(Utc::now() - chrono::Duration::hours(3));
    // Linux suspend: the wall clock moved two hours, the monotonic clock did not.
    let mut session = session_after(&f, Duration::from_secs(5), chrono::Duration::hours(2));
    tick(&f, &mut session);

    assert_eq!(session.runtime_ms, 0);
    assert_eq!(session.integrity_status, integrity::STATUS_LOCAL);
    let events = session_events::list_events_for_game(&f.db, &f.game_id).unwrap();
    assert!(events.iter().any(|e| e.event_type == "tracking_gap"));

    // The time left out flags nothing on the next tick either.
    session.last_tick_at = Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
    session.last_wall_at = Utc::now() - chrono::Duration::seconds(5);
    tick(&f, &mut session);
    assert_eq!(session.integrity_status, integrity::STATUS_LOCAL);
}

#[test]
fn windows_sleep_gap_is_skipped() {
    let f = fixture_from(Utc::now() - chrono::Duration::hours(2));
    // Both clocks kept running through sleep.
    let mut session = session_after(&f, Duration::from_secs(3_600), chrono::Duration::hours(1));
    tick(&f, &mut session);

    assert_eq!(session.runtime_ms, 0);
    assert_eq!(session.integrity_status, integrity::STATUS_LOCAL);
}

/// What a desktop tells at `now`, when the PC had slept `asleep_ms`, with
/// the last input at `input` and controller input `controller` ago, as
/// `readings` place them.
fn told(
    readings: &mut IdleReadings,
    input: Instant,
    controller: Option<Duration>,
    now: Instant,
    asleep_ms: Option<i64>,
) -> ActivitySnapshot {
    let desktop = DesktopIdle::Read(now.duration_since(input));
    ActivitySnapshot {
        idle: readings.note(desktop, controller, now, asleep_ms),
        ..desktop_at(now, Duration::ZERO)
    }
}

#[test]
fn input_before_sleep_counts_idle() {
    // Input after the last tick before a sleep, which the first tick after
    // it reads, and none since.
    let mut d = driven().with_boot_clock();
    let mut readings = IdleReadings::new();
    let (poll, asleep) = (POLL_INTERVAL, Duration::from_hours(8));
    // How far the monotonic clock and the idle time run in the sleep.
    let in_sleep = if IDLE_TIME_STOPS_IN_SLEEP {
        Duration::ZERO
    } else {
        asleep
    };
    let poll_wall = chrono::Duration::from_std(poll).unwrap();
    d.seen_tick(
        PLAYING,
        poll,
        poll,
        Duration::ZERO,
        poll_wall,
        |now, slept| told(&mut readings, now, None, now, slept),
    )
    .unwrap();
    let active = d.session.active_ms;
    // A press two seconds later, on a controller too, whose press counts
    // from the tick that collects it.
    let input = d.now + Duration::from_secs(2);
    let wall = poll_wall + chrono::Duration::from_std(asleep).unwrap();
    d.seen_tick(
        PLAYING,
        poll + in_sleep,
        poll + asleep,
        asleep,
        wall,
        |now, slept| told(&mut readings, input, Some(Duration::ZERO), now, slept),
    )
    .unwrap();
    d.seen_tick(
        PLAYING,
        poll,
        poll,
        Duration::ZERO,
        poll_wall,
        |now, slept| told(&mut readings, input, Some(poll), now, slept),
    )
    .unwrap();

    assert_eq!(d.session.active_ms, active);
    assert_eq!(d.session.idle_ms, poll.as_millis() as i64);
}

#[test]
fn game_cpu_before_sleep_counts_idle() {
    // Where no idle time reads, a game busy up to a sleep and quiet after
    // it, on clocks of Linux, whose monotonic clock leaves the sleep out.
    let mut d = driven().with_boot_clock();
    let (poll, asleep) = (POLL_INTERVAL, Duration::from_hours(8));
    let unread = |now: Instant| ActivitySnapshot {
        idle: IdleTime::Unknown,
        ..desktop_at(now, Duration::ZERO)
    };
    let quiet = GameObservation {
        has_process_activity: false,
        ..PLAYING
    };
    let poll_wall = chrono::Duration::from_std(poll).unwrap();
    d.seen_tick(PLAYING, poll, poll, Duration::ZERO, poll_wall, |now, _| {
        unread(now)
    })
    .unwrap();
    let active = d.session.active_ms;
    // The first tick after it measures the CPU used before it.
    let wall = poll_wall + chrono::Duration::from_std(asleep).unwrap();
    d.seen_tick(PLAYING, poll, poll + asleep, asleep, wall, |now, _| {
        unread(now)
    })
    .unwrap();
    d.seen_tick(quiet, poll, poll, Duration::ZERO, poll_wall, |now, _| {
        unread(now)
    })
    .unwrap();

    assert_eq!(d.session.active_ms, active);
    assert_eq!(d.session.idle_ms, poll.as_millis() as i64);
}

#[test]
fn wayland_counts_never_focused_games() {
    // A Wayland window in front, which the tracker cannot see.
    let f = fixture();
    let session = session_after(&f, Duration::from_secs(5), chrono::Duration::seconds(5));
    let behind = GameObservation {
        front: Front::Hidden,
        ..PLAYING
    };
    let wayland_window_in_front = ActivitySnapshot {
        foreground_known: false,
        ..desktop(Duration::ZERO)
    };
    let settings = settings();
    let now = Instant::now();
    // A native Wayland game never shows up in front, so input decides.
    assert!(should_count_as_active(
        &session,
        behind,
        &settings,
        &wayland_window_in_front,
        now
    ));
    // An XWayland game that had the focus lost it to a Wayland app.
    let mut switched_away = session;
    switched_away.last_foreground_at = now.checked_sub(Duration::from_secs(60));
    assert!(!should_count_as_active(
        &switched_away,
        behind,
        &settings,
        &wayland_window_in_front,
        now
    ));
}

#[test]
fn known_focus_stops_unseen_game() {
    // A compositor names the program in front, a terminal over a native
    // Wayland game that never had the focus.
    const TERMINAL: u32 = 4242;
    let f = fixture();
    let library = games::list_local_games(&f.db).unwrap();
    let index = GameIndex::new(&library, &HashMap::new(), &mut FolderCache::default());
    let game = RunningProcess::new(
        std::process::id(),
        "game.exe".into(),
        Some("game.exe".into()),
        None,
    );
    let terminal_in_front = ActivitySnapshot {
        foreground_pid: Some(TERMINAL),
        ..desktop(Duration::ZERO)
    };
    let observed = observe_games(
        &library,
        &index,
        &[game],
        &terminal_in_front,
        &mut ProcessList::default(),
    )[&f.game_id];
    assert!(observed.is_running && observed.front == Front::Hidden);
    let session = session_after(&f, Duration::from_secs(5), chrono::Duration::seconds(5));
    let (settings, now) = (settings(), Instant::now());
    assert!(!should_count_as_active(
        &session,
        observed,
        &settings,
        &terminal_in_front,
        now
    ));
    // Seen in front a moment ago, it counts through the grace, as a quick
    // switch away does.
    let mut switched = session;
    switched.last_foreground_at = now.checked_sub(Duration::from_secs(5));
    assert!(should_count_as_active(
        &switched,
        observed,
        &settings,
        &terminal_in_front,
        now
    ));
}

#[test]
fn nested_game_shows_in_front() {
    // gamescope (10) runs Steam's wrapper (20), which runs the game (30).
    // Steam (5) started gamescope.
    const STEAM: u32 = 5;
    const GAMESCOPE: u32 = 10;
    let parents = HashMap::from([(30, 20), (20, GAMESCOPE), (GAMESCOPE, STEAM), (STEAM, 1)]);
    let parent_of = |pid| parents.get(&pid).copied();
    let game = running(30, "game", Some("/games/game"));
    let processes = [
        running(STEAM, "steam", Some("/steam/ubuntu12_32/steam")),
        running(GAMESCOPE, "gamescope-wl", Some("/usr/bin/gamescope")),
        running(20, "reaper", Some("/steam/ubuntu12_32/reaper")),
        game.clone(),
    ];
    let games = [("game", vec![&game])];
    let front = |pid| fronts(&games, &processes, pid, parent_of, unknown_inside);
    assert_eq!(front(Some(30)), [Front::Shown]);
    assert_eq!(front(Some(GAMESCOPE)), [Front::Shown]);
    // A launcher started the game too, but shows no game in its window.
    assert_eq!(front(Some(STEAM)), [Front::Hidden]);
    assert_eq!(front(None), [Front::Hidden]);
    // gamescope in front with another game nested.
    let elsewhere = HashMap::from([(30, STEAM)]);
    assert_eq!(
        fronts(
            &games,
            &processes,
            Some(GAMESCOPE),
            |pid| elsewhere.get(&pid).copied(),
            unknown_inside
        ),
        [Front::Hidden]
    );
}

/// What a nested gamescope shows where its own root does not tell.
fn unknown_inside(_inside: Vec<u32>) -> (Option<u32>, bool) {
    (None, false)
}

/// A process of `pid` running the program at `path`, named `name`.
fn running(pid: u32, name: &str, path: Option<&str>) -> RunningProcess {
    RunningProcess::new(pid, name.into(), path.map(str::to_owned), None)
}

#[test]
fn unreadable_gamescope_goes_by_name() {
    // With file capabilities gamescope's program cannot be read.
    const GAMESCOPE: u32 = 10;
    let parent_of = |pid| (pid == 30).then_some(GAMESCOPE);
    let game = running(30, "game", Some("/games/game"));
    let games = [("game", vec![&game])];
    for (name, shown) in [
        ("gamescope", true),
        ("gamescope-wl", true),
        ("gamescopereaper", false),
        ("steam", false),
    ] {
        let processes = [running(GAMESCOPE, name, None), game.clone()];
        let expected = if shown { Front::Shown } else { Front::Hidden };
        assert_eq!(
            fronts(
                &games,
                &processes,
                Some(GAMESCOPE),
                parent_of,
                unknown_inside
            ),
            [expected],
            "{name}"
        );
    }
    // A program that can be read goes by it, whatever its name.
    let renamed = [
        running(GAMESCOPE, "gamescope", Some("/usr/bin/sh")),
        game.clone(),
    ];
    assert_eq!(
        fronts(&games, &renamed, Some(GAMESCOPE), parent_of, unknown_inside),
        [Front::Hidden]
    );
}

#[test]
fn shared_gamescope_leaves_focus_unknown() {
    // gamescope (10) runs Steam (20), which runs two games (30 and 40). The
    // other game (50) runs outside.
    const GAMESCOPE: u32 = 10;
    const STEAM: u32 = 20;
    let parents = HashMap::from([(STEAM, GAMESCOPE), (30, STEAM), (40, STEAM), (50, 1)]);
    let parent_of = |pid| parents.get(&pid).copied();
    let (a, b, outside) = (
        running(30, "a", Some("/games/a")),
        running(40, "b.exe", Some("/wine/wine64-preloader")),
        running(50, "c", Some("/games/c")),
    );
    let gamescope = running(GAMESCOPE, "gamescope-wl", Some("/usr/bin/gamescope"));
    let steam = running(STEAM, "steam", Some("/steam/ubuntu12_32/steam"));
    let wrapper = running(STEAM, "reaper", Some("/steam/ubuntu12_32/reaper"));
    let games = [
        ("a", vec![&a]),
        ("b", vec![&b]),
        ("outside", vec![&outside]),
    ];
    let processes = [gamescope.clone(), steam.clone(), a.clone(), b.clone()];
    assert_eq!(
        fronts(
            &games,
            &processes,
            Some(GAMESCOPE),
            parent_of,
            unknown_inside
        ),
        [Front::Unknown, Front::Unknown, Front::Hidden]
    );
    // One game beside Steam's library.
    let one = [("a", vec![&a])];
    let with_steam = [gamescope.clone(), steam, a.clone()];
    assert_eq!(
        fronts(
            &one,
            &with_steam,
            Some(GAMESCOPE),
            parent_of,
            unknown_inside
        ),
        [Front::Unknown]
    );
    // A launcher Wine runs, named by its command line.
    let galaxy = RunningProcess::new(
        STEAM,
        "GalaxyClient.ex".into(),
        Some("/wine/wine64-preloader".into()),
        Some(r"C:\Program Files (x86)\GOG Galaxy\GalaxyClient.exe".into()),
    );
    let with_galaxy = [gamescope.clone(), galaxy, a.clone()];
    assert_eq!(
        fronts(
            &one,
            &with_galaxy,
            Some(GAMESCOPE),
            parent_of,
            unknown_inside
        ),
        [Front::Unknown]
    );
    // Alone in it behind a launch wrapper, the game has the focus there.
    let alone = [gamescope, wrapper, a.clone()];
    assert_eq!(
        fronts(&one, &alone, Some(GAMESCOPE), parent_of, unknown_inside),
        [Front::Shown]
    );
}

#[test]
fn nested_gamescope_tells_its_focus() {
    // gamescope (10) runs Steam (20), which runs two games (30 and 40), one
    // with a helper (31) that holds its window.
    const GAMESCOPE: u32 = 10;
    const STEAM: u32 = 20;
    let parents = HashMap::from([(STEAM, GAMESCOPE), (30, STEAM), (31, 30), (40, STEAM)]);
    let parent_of = |pid| parents.get(&pid).copied();
    let (a, b) = (
        running(30, "a", Some("/games/a")),
        running(40, "b", Some("/games/b")),
    );
    let processes = [
        running(GAMESCOPE, "gamescope-wl", Some("/usr/bin/gamescope")),
        running(STEAM, "steam", Some("/steam/ubuntu12_32/steam")),
        running(31, "helper", Some("/games/helper")),
        a.clone(),
        b.clone(),
    ];
    let games = [("a", vec![&a]), ("b", vec![&b])];
    let inside = |shown: (Option<u32>, bool)| {
        fronts(&games, &processes, Some(GAMESCOPE), parent_of, |asked| {
            assert_eq!(asked, [30, 40]);
            shown
        })
    };
    assert_eq!(inside((Some(40), true)), [Front::Hidden, Front::Shown]);
    assert_eq!(inside((Some(31), true)), [Front::Shown, Front::Hidden]);
    // Steam's library, or its menu over a game.
    assert_eq!(inside((Some(STEAM), true)), [Front::Hidden, Front::Hidden]);
    assert_eq!(inside((None, true)), [Front::Hidden, Front::Hidden]);
    assert_eq!(inside((None, false)), [Front::Unknown, Front::Unknown]);
    // Nothing is asked without a game inside.
    assert_eq!(
        fronts(
            &games,
            &processes,
            Some(STEAM),
            parent_of,
            |_| unreachable!()
        ),
        [Front::Hidden, Front::Hidden]
    );
}

#[test]
fn unknown_focus_asks_input() {
    let f = fixture();
    let session = session_after(&f, Duration::from_secs(5), chrono::Duration::seconds(5));
    let (settings, now) = (settings(), Instant::now());
    let unknown = GameObservation {
        front: Front::Unknown,
        ..PLAYING
    };
    let working = desktop_at(now, Duration::ZERO);
    assert!(should_count_as_active(
        &session, unknown, &settings, &working, now
    ));
    let away = desktop_at(now, settings.idle_threshold);
    assert!(!should_count_as_active(
        &session, unknown, &settings, &away, now
    ));
    // Seen in front before, it has lost the focus once the grace ran out.
    let mut seen = session;
    seen.last_foreground_at = now.checked_sub(FOREGROUND_GRACE + Duration::from_secs(1));
    assert!(!should_count_as_active(
        &seen, unknown, &settings, &working, now
    ));
}

#[test]
fn signals_decide_activity_as_documented() {
    let f = fixture();
    let mut session = session_after(&f, Duration::from_secs(5), chrono::Duration::seconds(5));
    let settings = settings();
    let now = Instant::now();
    let quiet = settings.idle_threshold + Duration::from_secs(1);
    let in_front = PLAYING;
    let behind = GameObservation {
        front: Front::Hidden,
        ..in_front
    };
    let still = GameObservation {
        has_process_activity: false,
        ..behind
    };
    let full = desktop_at(now, Duration::ZERO);
    let away = desktop_at(now, settings.idle_threshold);
    let heuristic = ActivitySnapshot {
        foreground_supported: false,
        idle: IdleTime::Unknown,
        ..full
    };
    let decide = |session: &ActiveSession, observation, settings, snapshot| {
        should_count_as_active(session, observation, settings, snapshot, now)
    };

    // Input and the window in front.
    assert!(decide(&session, in_front, &settings, &full));
    assert!(!decide(&session, in_front, &settings, &away));
    assert!(!decide(&session, behind, &settings, &full));
    let background = TrackingSettings {
        treat_background_as_active: true,
        ..settings
    };
    assert!(decide(&session, behind, &background, &full));
    assert!(!decide(&session, behind, &background, &away));

    // A quick switch away keeps counting for the grace period only.
    session.last_foreground_at = now.checked_sub(FOREGROUND_GRACE);
    assert!(decide(&session, behind, &settings, &full));
    session.last_foreground_at = now.checked_sub(FOREGROUND_GRACE + Duration::from_secs(1));
    assert!(!decide(&session, behind, &settings, &full));

    // Without input or window APIs the game's CPU use stands in, for as
    // long as the idle threshold after its last sign of life.
    assert!(decide(&session, behind, &settings, &heuristic));
    session.last_signal_at = now.checked_sub(Duration::from_secs(60)).unwrap();
    assert!(decide(&session, still, &settings, &heuristic));
    session.last_signal_at = now.checked_sub(quiet).unwrap();
    assert!(!decide(&session, still, &settings, &heuristic));
    assert!(!decide(&session, still, &background, &heuristic));
}

#[test]
fn last_input_stays_where_read() {
    // The tick that counts it comes long after the idle time was read.
    let f = fixture();
    let session = session_after(&f, Duration::from_secs(5), chrono::Duration::seconds(5));
    let settings = settings();
    let read_at = Instant::now();
    let snapshot = desktop_at(read_at, Duration::ZERO);
    assert!(should_count_as_active(
        &session, PLAYING, &settings, &snapshot, read_at
    ));
    // The tick that counts it came later, after a long wait for the
    // database, and no input since.
    let counted_at = read_at + settings.idle_threshold + Duration::from_secs(1);
    assert!(!should_count_as_active(
        &session, PLAYING, &settings, &snapshot, counted_at
    ));
}

#[test]
fn failed_idle_read_falls_back() {
    // A failed idle read goes by the last reading or the game's CPU use.
    let f = fixture();
    let mut session = session_after(&f, Duration::from_secs(5), chrono::Duration::seconds(5));
    let settings = settings();
    let now = Instant::now();
    let failed = |at_most: Option<Duration>| ActivitySnapshot {
        idle: at_most
            .and_then(|idle| now.checked_sub(idle))
            .map_or(IdleTime::Unknown, IdleTime::AtMost),
        ..desktop_at(now, Duration::ZERO)
    };
    let quiet = GameObservation {
        has_process_activity: false,
        ..PLAYING
    };
    let decide = |session: &ActiveSession, observation, snapshot: &ActivitySnapshot| {
        should_count_as_active(session, observation, &settings, snapshot, now)
    };
    session.last_signal_at = now.checked_sub(settings.idle_threshold).unwrap();

    // Input a minute ago still counts, whatever the game does.
    assert!(decide(
        &session,
        quiet,
        &failed(Some(Duration::from_secs(60)))
    ));
    // Input longer ago than the threshold, or none known, leaves it to the
    // game's CPU use, as a read that failed tells nothing of input since.
    let long_ago = Some(settings.idle_threshold + Duration::from_secs(1));
    assert!(!decide(&session, quiet, &failed(long_ago)));
    assert!(!decide(&session, quiet, &failed(None)));
    assert!(decide(&session, PLAYING, &failed(long_ago)));
    assert!(decide(&session, PLAYING, &failed(None)));
}

#[test]
fn failed_idle_measures_game_cpu() {
    let (db, _) = library_with("Busy Game");
    let library = games::list_local_games(&db).unwrap();
    let mut folders = FolderCache::default();
    let index = GameIndex::new(&library, &HashMap::new(), &mut folders);
    let mut list = ProcessList::default();
    let this = RunningProcess::new(
        std::process::id(),
        "game.exe".into(),
        Some("game.exe".into()),
        None,
    );
    let failed = ActivitySnapshot {
        idle: IdleTime::AtMost(Instant::now()),
        ..desktop(Duration::ZERO)
    };
    // The first measure starts the count, the second reads the CPU used since.
    observe_games(
        &library,
        &index,
        std::slice::from_ref(&this),
        &failed,
        &mut list,
    );
    let busy_until = Instant::now() + Duration::from_millis(200);
    while Instant::now() < busy_until {
        std::hint::black_box(0_u64.wrapping_add(1));
    }
    let observed = observe_games(
        &library,
        &index,
        std::slice::from_ref(&this),
        &failed,
        &mut list,
    );
    assert!(observed.values().all(|game| game.has_process_activity));
    // A tick that read the idle time measures nothing.
    let read = desktop(Duration::ZERO);
    let observed = observe_games(&library, &index, &[this], &read, &mut list);
    assert!(observed.values().all(|game| !game.has_process_activity));
}

#[test]
fn noted_steps_follow_the_limits() {
    let record = CLOCK_STEP_RECORD_MS;
    // A tick's own step is noted once it passes the limit, alone.
    assert_eq!(step_to_note(record, 0, None, 0, 0), None);
    assert_eq!(
        step_to_note(-record - 1, 0, None, 500, 0),
        Some(-record - 1)
    );
    // Smaller ones add up past it and the drift the time so far allows.
    assert_eq!(step_to_note(-600, 0, None, -400, 0), None);
    assert_eq!(step_to_note(-600, 0, None, -401, 0), Some(-1_001));
    let day_ms = 24 * 60 * 60 * 1_000;
    let allowed = record + day_ms * CLOCK_DRIFT_PPM / 1_000_000;
    assert_eq!(step_to_note(600, 0, None, allowed - 600, day_ms), None);
    assert_eq!(
        step_to_note(600, 0, None, allowed - 599, day_ms),
        Some(allowed + 1)
    );
    // A long tick may drift more before its step counts alone.
    assert_eq!(step_to_note(allowed, day_ms, None, 0, day_ms), None);
    assert_eq!(
        step_to_note(allowed + 1, day_ms, None, 0, day_ms),
        Some(allowed + 1)
    );
    // How far they moved the clock in all decides the label, back or ahead.
    assert_eq!(clock_reason(CLOCK_OFFSET_MAX_MS), None);
    assert_eq!(clock_reason(-CLOCK_OFFSET_MAX_MS), None);
    assert_eq!(
        clock_reason(CLOCK_OFFSET_MAX_MS + 1),
        Some(REASON_CLOCK_SET_AHEAD)
    );
    assert_eq!(
        clock_reason(-CLOCK_OFFSET_MAX_MS - 1),
        Some(REASON_CLOCK_SET_BACK)
    );
}

#[test]
fn short_suspend_skipped_not_flagged() {
    let f = fixture_from(Utc::now() - chrono::Duration::minutes(1));
    // Half a minute asleep: too short for the gap limit, but the time
    // the PC slept grew by it.
    let mut session = session_after(&f, Duration::from_secs(5), chrono::Duration::seconds(35));
    session.last_asleep_ms = Some(1_000);
    tick_at(&f, &mut session, Some(1_000 + 30_000));

    assert_eq!(session.runtime_ms, 0);
    assert_eq!(session.integrity_status, integrity::STATUS_LOCAL);
}

#[test]
fn bad_sleep_reading_changes_nothing() {
    // A sleep clock reading below zero or below the one before.
    let f = fixture();
    let mut session = session_after(&f, Duration::from_secs(5), chrono::Duration::seconds(5));
    session.last_asleep_ms = Some(-500);
    tick_at(&f, &mut session, Some(-40_000));

    assert!(session.runtime_ms >= 5_000);
    assert_eq!(session.active_ms, session.runtime_ms);
    assert_eq!(session.integrity_status, integrity::STATUS_LOCAL);
    let events = session_events::list_events_for_game(&f.db, &f.game_id).unwrap();
    assert!(!events.iter().any(|e| e.event_type == "tracking_gap"));
}

/// An open session whose previous tick was `mono` ago on the monotonic
/// clock and `wall` ago on the wall clock, on a PC that tells how long it
/// slept and had not slept since.
fn awake_session_after(f: &Fixture, mono: Duration, wall: chrono::Duration) -> ActiveSession {
    let mut session = session_after(f, mono, wall);
    session.last_asleep_ms = Some(1_000);
    session
}

#[test]
fn awake_wait_counts_in_full() {
    let f = fixture_from(Utc::now() - chrono::Duration::minutes(5));
    // Three minutes on both clocks, without a sleep, as a tick that waited
    // on the database during a long merge.
    let mut session =
        awake_session_after(&f, Duration::from_secs(180), chrono::Duration::minutes(3));
    tick_waited(&f, &mut session, Some(1_000), 175_000);

    assert!(session.runtime_ms >= 180_000);
    assert_eq!(session.active_ms, session.runtime_ms);
    assert_eq!(session.integrity_status, integrity::STATUS_LOCAL);
    let events = session_events::list_events_for_game(&f.db, &f.game_id).unwrap();
    assert!(!events.iter().any(|e| e.event_type == "tracking_gap"));
    // Its checkpoint passes the session's checks.
    let open = sessions::get_active_sessions(&f.db, "device").unwrap();
    assert_eq!(open[0].integrity_status, integrity::STATUS_LOCAL);
}

#[test]
fn awake_clock_step_is_flagged() {
    // A step of the wall clock over a minute long.
    let f = fixture_from(Utc::now() - chrono::Duration::hours(3));
    // Two hours on the wall clock in one tick that neither slept nor waited.
    let mut session = awake_session_after(&f, Duration::from_secs(5), chrono::Duration::hours(2));
    tick_at(&f, &mut session, Some(1_000));

    assert!((5_000..60_000).contains(&session.runtime_ms));
    assert_eq!(session.integrity_status, integrity::STATUS_SUSPICIOUS);
    let events = session_events::list_events_for_game(&f.db, &f.game_id).unwrap();
    assert!(!events.iter().any(|e| e.event_type == "tracking_gap"));
    assert!(events.iter().any(|e| e.event_type == "clock_step"));
    let flag = events
        .iter()
        .find(|e| e.event_type == "integrity_flagged")
        .unwrap();
    assert!(flag.payload_json.contains(REASON_CLOCK_SET_AHEAD));
}

#[test]
fn standby_inside_tick_is_skipped() {
    let f = fixture_from(Utc::now() - chrono::Duration::hours(10));
    // Eight hours on both clocks with the lid closed, which the sleep clock
    // of a Modern Standby does not see, all of it inside the tick and none
    // waiting for the database. The tick lies ahead, as the monotonic clock
    // of Windows starts at boot.
    let mut session = awake_session_after(&f, Duration::ZERO, chrono::Duration::zero());
    let clocks = Clocks {
        now: Instant::now() + Duration::from_hours(8),
        wall: Utc::now() + chrono::Duration::hours(8),
        since_boot_ms: None,
        asleep_ms: Some(1_000),
        waited_ms: 1_000,
        boot: OnceCell::from(None),
        device_id: None,
    };
    let playing = desktop(Duration::ZERO);
    apply_observation(&f.db, &mut session, PLAYING, &settings(), &playing, &clocks).unwrap();

    assert_eq!(session.runtime_ms, 0);
    assert_eq!(session.integrity_status, integrity::STATUS_LOCAL);
    let events = session_events::list_events_for_game(&f.db, &f.game_id).unwrap();
    assert!(events.iter().any(|e| e.event_type == "tracking_gap"));
    assert_eq!(session.last_waited_ms, 1_000);
}

#[test]
fn brief_hold_counts_in_full() {
    // A tick held up for under a minute.
    let f = fixture_from(Utc::now() - chrono::Duration::minutes(5));
    // Fifteen seconds since the tick before, as a busy PC or App Nap can
    // hold the tracker back.
    let mut session =
        awake_session_after(&f, Duration::from_secs(15), chrono::Duration::seconds(15));
    tick_waited(&f, &mut session, Some(1_000), 0);

    assert!(session.runtime_ms >= 15_000);
    let events = session_events::list_events_for_game(&f.db, &f.game_id).unwrap();
    assert!(!events.iter().any(|e| e.event_type == "tracking_gap"));
}

#[test]
fn ends_at_tick_before_wait() {
    // A game gone after a tick that waited on the database.
    let f = fixture_from(Utc::now() - chrono::Duration::minutes(5));
    let live = LiveSessions::default();
    let mut active = tracked(&f);
    let session = active.get_mut(&f.game_id).unwrap();
    session.last_asleep_ms = Some(1_000);
    let last = session.last_wall_at;
    // Awake all along and waiting for the database, but the game may have
    // gone any time in those minutes.
    let late_tick = Clocks {
        now: Instant::now() + Duration::from_secs(180),
        wall: last + chrono::Duration::minutes(3),
        since_boot_ms: Some(last.timestamp_millis() + 180_000),
        asleep_ms: Some(1_000),
        waited_ms: 175_000,
        boot: OnceCell::from(None),
        device_id: None,
    };

    for _ in 0..MISSED_TICKS_BEFORE_END {
        end_finished_sessions(&f.db, &live, &mut active, &HashMap::new(), &late_tick);
    }
    assert!(active.is_empty());
    assert_eq!(ended_at(&f), Some(integrity::format_timestamp(last)));
}

#[test]
fn clock_moved_backwards_is_flagged() {
    let f = fixture();
    let mut session = session_after(&f, Duration::from_secs(5), chrono::Duration::minutes(-10));
    tick(&f, &mut session);

    assert_eq!(session.integrity_status, integrity::STATUS_SUSPICIOUS);
    let events = session_events::list_events_for_game(&f.db, &f.game_id).unwrap();
    let flag = events
        .iter()
        .find(|e| e.event_type == "integrity_flagged")
        .unwrap();
    assert!(flag.payload_json.contains(REASON_CLOCK_SET_BACK));
}

/// A session started at fixed clocks, ticked on clocks that move exactly
/// one `POLL_INTERVAL` at a time.
struct Driven {
    f: Fixture,
    session: ActiveSession,
    now: Instant,
    wall: DateTime<Utc>,
    /// How long the tracker waited for the database in all.
    waited_ms: i64,
    /// The clock that counts through sleep and the sleep reading, which
    /// read only after `with_boot_clock`.
    since_boot_ms: Option<i64>,
    asleep_ms: Option<i64>,
}

/// Where the clock that counts through sleep stands at a session's start.
const BOOT_MS: i64 = 3_600_000;
/// The key of the start of the PC that clock counts in.
const BOOT: &str = "00112233aabbccdd";
/// The key of the machine that start ran on.
const MACHINE: &str = "8899aabbccddeeff";

fn driven() -> Driven {
    driven_at("2026-10-02T18:00:00.000Z")
}

/// `driven` with a session that started at `started`, at `BOOT_MS` on the
/// PC's timeline, where `with_boot_clock` starts that clock.
fn driven_at(started: &str) -> Driven {
    let (db, game_id) = library_with("Checkpoint Game");
    let wall = parse_wall_timestamp(started);
    let place = crate::tracking::timeline::Place {
        boot: BOOT.to_owned(),
        machine: MACHINE.to_owned(),
        ms: BOOT_MS,
    };
    let row = sessions::start_session(&db, &game_id, "device", wall, Some(&place)).unwrap();
    let now = Instant::now();
    let session = ActiveSession::new(
        row.id.clone(),
        game_id.clone(),
        now,
        wall,
        integrity::STATUS_LOCAL.into(),
    );
    Driven {
        f: Fixture {
            db,
            game_id,
            session_id: row.id,
        },
        session,
        now,
        wall,
        waited_ms: 0,
        since_boot_ms: None,
        asleep_ms: None,
    }
}

impl Driven {
    /// Gives the PC a clock that counts through sleep and a sleep reading
    /// from the session's start on, which `clock_tick` moves.
    fn with_boot_clock(mut self) -> Self {
        self.since_boot_ms = Some(BOOT_MS);
        self.asleep_ms = Some(0);
        self.session.last_since_boot_ms = self.since_boot_ms;
        self.session.last_asleep_ms = self.asleep_ms;
        self
    }

    /// One active tick after the monotonic clock moved `mono`, the clock
    /// that counts through sleep `since_boot`, the sleep reading `slept` and
    /// the wall clock `wall`.
    fn clock_tick(
        &mut self,
        mono: Duration,
        since_boot: Duration,
        slept: Duration,
        wall: chrono::Duration,
    ) -> crate::error::Result<()> {
        self.seen_tick(PLAYING, mono, since_boot, slept, wall, |now, _| {
            desktop_at(now, Duration::ZERO)
        })
    }

    /// `clock_tick` with what the tick `observed` of the game and what
    /// `seen` tells of the activity at its monotonic clock and sleep
    /// reading.
    fn seen_tick(
        &mut self,
        observed: GameObservation,
        mono: Duration,
        since_boot: Duration,
        slept: Duration,
        wall: chrono::Duration,
        seen: impl FnOnce(Instant, Option<i64>) -> ActivitySnapshot,
    ) -> crate::error::Result<()> {
        let ms = |duration: Duration| duration.as_millis() as i64;
        self.now += mono;
        self.wall += wall;
        self.since_boot_ms = self.since_boot_ms.map(|at| at + ms(since_boot));
        self.asleep_ms = self.asleep_ms.map(|at| at + ms(slept));
        apply_observation(
            &self.f.db,
            &mut self.session,
            observed,
            &settings(),
            &seen(self.now, self.asleep_ms),
            &Clocks {
                now: self.now,
                wall: self.wall,
                since_boot_ms: self.since_boot_ms,
                asleep_ms: self.asleep_ms,
                waited_ms: self.waited_ms,
                boot: OnceCell::from(self.since_boot_ms.map(|_| crate::tracking::timeline::Keys {
                    boot: BOOT.to_owned(),
                    machine: MACHINE.to_owned(),
                })),
                device_id: None,
            },
        )
    }

    /// One active tick in which the wall clock was set `step` while the PC
    /// was awake.
    fn set_clock(&mut self, step: chrono::Duration) -> crate::error::Result<()> {
        let poll = chrono::Duration::from_std(POLL_INTERVAL).unwrap();
        self.clock_tick(POLL_INTERVAL, POLL_INTERVAL, Duration::ZERO, poll + step)
    }

    /// `count` active ticks on clocks that agree.
    fn awake_ticks(&mut self, count: usize) {
        for _ in 0..count {
            self.set_clock(chrono::Duration::zero()).unwrap();
        }
    }

    /// The payloads of the events of one type, oldest first.
    fn payloads(&self, event_type: &str) -> Vec<serde_json::Value> {
        self.events(event_type)
            .iter()
            .map(|event| serde_json::from_str(&event.payload_json).unwrap())
            .collect()
    }

    /// One tick, `active` or idle, after the clocks moved by `wall_step`.
    fn tick(&mut self, active: bool, wall_step: chrono::Duration) {
        self.try_tick(active, wall_step).unwrap();
    }

    fn try_tick(&mut self, active: bool, wall_step: chrono::Duration) -> crate::error::Result<()> {
        self.try_tick_by(active, POLL_INTERVAL, wall_step)
    }

    /// One tick after the monotonic clock moved by `mono_step` and the wall
    /// clock by `wall_step`.
    fn try_tick_by(
        &mut self,
        active: bool,
        mono_step: Duration,
        wall_step: chrono::Duration,
    ) -> crate::error::Result<()> {
        let idle_for = if active {
            Duration::ZERO
        } else {
            Duration::from_secs(600)
        };
        self.observe(mono_step, wall_step, idle_for, None)
    }

    /// One tick on a PC awake all along, after `step` on both clocks that
    /// it spent waiting for the database but a poll interval, with the last
    /// input `idle_for` before it.
    fn awake_tick(&mut self, step: Duration, idle_for: Duration) {
        self.session.last_asleep_ms = Some(1_000);
        self.waited_ms += (step.saturating_sub(POLL_INTERVAL)).as_millis() as i64;
        let wall_step = chrono::Duration::from_std(step).unwrap();
        self.observe(step, wall_step, idle_for, Some(1_000))
            .unwrap();
    }

    fn observe(
        &mut self,
        mono_step: Duration,
        wall_step: chrono::Duration,
        idle_for: Duration,
        asleep_ms: Option<i64>,
    ) -> crate::error::Result<()> {
        self.now += mono_step;
        self.wall += wall_step;
        apply_observation(
            &self.f.db,
            &mut self.session,
            PLAYING,
            &settings(),
            &desktop_at(self.now, idle_for),
            &Clocks {
                now: self.now,
                wall: self.wall,
                since_boot_ms: None,
                asleep_ms,
                waited_ms: self.waited_ms,
                boot: OnceCell::from(None),
                device_id: None,
            },
        )
    }

    fn ticks(&mut self, count: usize, active: bool) {
        let step = chrono::Duration::from_std(POLL_INTERVAL).unwrap();
        for _ in 0..count {
            self.tick(active, step);
        }
    }

    /// The events of one type, oldest first.
    fn events(&self, event_type: &str) -> Vec<crate::db::models::SessionEvent> {
        let mut events: Vec<_> = session_events::list_events_for_game(&self.f.db, &self.f.game_id)
            .unwrap()
            .into_iter()
            .filter(|event| event.event_type == event_type)
            .collect();
        events.sort_by_key(|event| event.sequence);
        events
    }

    fn stored(&self) -> crate::db::models::Session {
        self.f
            .db
            .with_conn(|conn| {
                sessions::stored_session(conn, &self.f.session_id).map_err(crate::db::repo::map_db)
            })
            .unwrap()
    }
}

fn counters(event: &crate::db::models::SessionEvent) -> (i64, i64, i64) {
    let payload: serde_json::Value = serde_json::from_str(&event.payload_json).unwrap();
    let field = |key: &str| payload[key].as_i64().unwrap();
    (field("runtime_ms"), field("active_ms"), field("idle_ms"))
}

#[test]
fn steady_play_checkpoints_every_interval() {
    let mut d = driven();
    let interval_ms = i64::try_from(CHECKPOINT_INTERVAL.as_millis()).unwrap();
    for _ in 0..60 {
        d.ticks(1, true);
        // The database never falls further behind than one interval.
        assert!(d.session.runtime_ms - d.stored().runtime_ms < interval_ms);
    }

    let checkpoints = d.events("heartbeat");
    assert_eq!(checkpoints.len(), 10);
    assert_eq!(counters(checkpoints.last().unwrap()), (300_000, 300_000, 0));
    // The open session still passes every integrity check.
    let open = sessions::get_active_sessions(&d.f.db, "device").unwrap();
    assert_eq!(open[0].integrity_status, integrity::STATUS_LOCAL);
}

#[test]
fn fractional_milliseconds_carry_over() {
    // Time between whole milliseconds counts on the next tick.
    let mut d = driven();
    let step = POLL_INTERVAL + Duration::from_micros(600);
    let wall_step = chrono::Duration::from_std(step).unwrap();
    for _ in 0..1_000 {
        d.try_tick_by(true, step, wall_step).unwrap();
    }
    // Each tick cut to whole milliseconds would have lost 0.6 ms, which
    // would have piled up as steps of the wall clock.
    assert_eq!(d.session.runtime_ms, 5_000_600);
    assert_eq!(d.session.last_checkpoint_fields.drift_ms, 0);
}

#[test]
fn switch_to_idle_closes_stretch() {
    let mut d = driven();
    d.ticks(4, true);
    d.ticks(7, false);

    let checkpoints = d.events("heartbeat");
    assert_eq!(checkpoints.len(), 2);
    // Written when the first idle tick came, as of the last active one.
    assert_eq!(counters(&checkpoints[0]), (20_000, 20_000, 0));
    assert_eq!(checkpoints[0].event_time_wall, "2026-10-02T18:00:20.000Z");
    // The next stretch is idle only.
    assert_eq!(counters(&checkpoints[1]), (55_000, 20_000, 35_000));
}

#[test]
fn long_tick_active_near_input() {
    // Only the threshold after a known input counts as active.
    let f = fixture();
    let minutes = |count: u64| Duration::from_secs(count * 60);
    let ms = |count: i64| count * 60_000;
    let mut session = session_after(&f, Duration::ZERO, chrono::Duration::zero());
    // Clear of where the monotonic clock starts, at boot on Windows.
    let start = Instant::now() + minutes(20);
    let end = start + minutes(10);
    let back = end.checked_sub(minutes(2)).unwrap();
    session.last_tick_at = start;
    let parts =
        |session: &ActiveSession, observation: GameObservation, snapshot: &ActivitySnapshot| {
            tick_parts(session, observation, &settings(), snapshot, ms(10))
        };
    let read_at_end = |idle_for: Duration| desktop_at(end, idle_for);
    assert_eq!(read_at_end(minutes(2)).idle.last_input(), Some(back));

    // Away since the input before it, so the threshold after that is active.
    session.last_input_at = Some(start);
    let away = parts(&session, PLAYING, &read_at_end(minutes(10)));
    assert_eq!(away, [(true, ms(5)), (false, ms(5))]);
    // Back two minutes before its end.
    let back_again = parts(&session, PLAYING, &read_at_end(minutes(2)));
    assert_eq!(back_again, [(true, ms(5)), (false, ms(3)), (true, ms(2))]);
    // Back after an input long before it.
    session.last_input_at = start.checked_sub(minutes(10));
    let back_late = parts(&session, PLAYING, &read_at_end(minutes(2)));
    assert_eq!(back_late, [(false, ms(8)), (true, ms(2))]);
    // A game not in front at its end is idle, as when it left is not known.
    let behind = GameObservation {
        front: Front::Hidden,
        ..PLAYING
    };
    let behind = parts(&session, behind, &read_at_end(minutes(2)));
    assert_eq!(behind, [(false, ms(10))]);
    // Where no idle time reads, the game's CPU use decides for all of it.
    let unread = ActivitySnapshot {
        idle: IdleTime::Unknown,
        ..read_at_end(Duration::ZERO)
    };
    assert_eq!(parts(&session, PLAYING, &unread), [(true, ms(10))]);
    // So does a reading that proves no absence, as one that failed.
    let failed = ActivitySnapshot {
        idle: IdleTime::AtMost(start.checked_sub(minutes(10)).unwrap()),
        ..read_at_end(Duration::ZERO)
    };
    assert_eq!(parts(&session, PLAYING, &failed), [(true, ms(10))]);
    // A tick within the threshold counts by how it ends.
    let four_minutes_in = desktop_at(start + minutes(4), minutes(4));
    let short = tick_parts(&session, PLAYING, &settings(), &four_minutes_in, ms(4));
    assert_eq!(short, [(true, ms(4))]);
}

#[test]
fn lowest_threshold_splits_late_ticks() {
    let f = fixture();
    let mut session = session_after(&f, Duration::ZERO, chrono::Duration::zero());
    let start = Instant::now() + Duration::from_secs(60);
    session.last_tick_at = start;
    session.last_input_at = Some(start);
    let lowest = TrackingSettings {
        idle_threshold: Duration::from_secs(crate::constants::MIN_IDLE_THRESHOLD_SECS),
        treat_background_as_active: false,
    };
    // Away since the input at the tick before.
    let away = |delta_ms: i64| {
        let idle_for = Duration::from_millis(delta_ms.unsigned_abs());
        let read = desktop_at(start + idle_for, idle_for);
        tick_parts(&session, PLAYING, &lowest, &read, delta_ms)
    };

    // A tick a little past the poll interval counts by how it ends.
    assert_eq!(away(5_100), [(false, 5_100)]);
    // So does a late one up to the threshold and one poll interval.
    assert_eq!(away(10_000), [(false, 10_000)]);
    // A later one is active up to the threshold after the input before it.
    assert_eq!(away(10_200), [(true, 5_000), (false, 5_200)]);
}

#[test]
fn grace_ends_inside_tick() {
    let f = fixture();
    let mut session = session_after(&f, Duration::ZERO, chrono::Duration::zero());
    let start = Instant::now() + Duration::from_secs(60);
    let end = start + POLL_INTERVAL;
    session.last_tick_at = start;
    let tick = POLL_INTERVAL.as_millis() as i64;
    let behind = GameObservation {
        front: Front::Hidden,
        ..PLAYING
    };
    let parts = |session: &ActiveSession, observation, snapshot: &ActivitySnapshot| {
        tick_parts(session, observation, &settings(), snapshot, tick)
    };
    let seen = |before_start_ms: u64| start.checked_sub(Duration::from_millis(before_start_ms));
    let read = desktop_at(end, Duration::ZERO);

    // Last seen in front 12 seconds before the tick began.
    session.last_foreground_at = seen(12_000);
    assert_eq!(
        parts(&session, behind, &read),
        [(true, 3_000), (false, 2_000)]
    );
    // A grace that lasts to its end, or ran out before it.
    session.last_foreground_at = seen(10_000);
    assert_eq!(parts(&session, behind, &read), [(true, tick)]);
    session.last_foreground_at = seen(15_000);
    assert_eq!(parts(&session, behind, &read), [(false, tick)]);
    // Away by input already where the grace ran out.
    session.last_foreground_at = seen(12_000);
    let away = desktop_at(end, settings().idle_threshold + POLL_INTERVAL);
    assert_eq!(parts(&session, behind, &away), [(false, tick)]);
    // Without the window in front the CPU use decides for all of it, also
    // where its last sign of life lies a threshold back within the grace.
    let heuristic = ActivitySnapshot {
        foreground_supported: false,
        idle: IdleTime::Unknown,
        ..read
    };
    let still = GameObservation {
        has_process_activity: false,
        ..behind
    };
    let threshold_before = start.checked_sub(settings().idle_threshold).unwrap();
    session.last_signal_at = threshold_before + Duration::from_secs(4);
    assert_eq!(parts(&session, still, &heuristic), [(false, tick)]);
}

#[test]
fn real_ticks_keep_whole_grace() {
    // Ticks a little longer than the poll interval, each reading its clocks
    // a moment after its capture, the last that saw the game in front just
    // before the first of them began.
    let f = fixture();
    let mut session = session_after(&f, Duration::ZERO, chrono::Duration::zero());
    let start = Instant::now() + Duration::from_secs(60);
    let period = POLL_INTERVAL + Duration::from_millis(200);
    let capture_lead = Duration::from_millis(100);
    session.last_tick_at = start;
    session.last_foreground_at = start.checked_sub(capture_lead);
    let behind = GameObservation {
        front: Front::Hidden,
        ..PLAYING
    };
    let mut active_ms = 0;
    for _ in 0..5 {
        let end = session.last_tick_at + period;
        let captured_at = end.checked_sub(capture_lead).unwrap();
        let snapshot = desktop_at(captured_at, Duration::ZERO);
        let parts = tick_parts(
            &session,
            behind,
            &settings(),
            &snapshot,
            period.as_millis() as i64,
        );
        active_ms += parts
            .iter()
            .filter(|(active, _)| *active)
            .map(|(_, ms)| ms)
            .sum::<i64>();
        session.last_tick_at = end;
    }
    let grace_left = FOREGROUND_GRACE.checked_sub(capture_lead).unwrap();
    assert_eq!(active_ms, grace_left.as_millis() as i64);
}

/// The idle time of a tick that saw `after`, following one whose capture by
/// `seen` found the game played and that then waited six minutes for the
/// database.
fn idle_after_a_wait(seen: impl Fn(Instant) -> ActivitySnapshot, after: GameObservation) -> i64 {
    let mut d = driven();
    d.ticks(2, true);
    d.session.last_asleep_ms = Some(1_000);
    let count = |d: &mut Driven,
                 observation: GameObservation,
                 snapshot: ActivitySnapshot,
                 now: Instant,
                 wall_step: chrono::Duration| {
        d.now = now;
        d.wall += wall_step;
        let clocks = Clocks {
            now,
            wall: d.wall,
            since_boot_ms: None,
            asleep_ms: Some(1_000),
            waited_ms: d.waited_ms,
            boot: OnceCell::from(None),
            device_id: None,
        };
        apply_observation(
            &d.f.db,
            &mut d.session,
            observation,
            &settings(),
            &snapshot,
            &clocks,
        )
        .unwrap();
    };
    let step = chrono::Duration::from_std(POLL_INTERVAL).unwrap();
    let wait = Duration::from_secs(360);
    let captured = d.now + POLL_INTERVAL;
    d.waited_ms += wait.as_millis() as i64;
    let waited = chrono::Duration::from_std(wait).unwrap();
    count(
        &mut d,
        PLAYING,
        seen(captured),
        captured + wait,
        step + waited,
    );
    let idle_before = d.session.idle_ms;
    let next = d.now + POLL_INTERVAL;
    count(&mut d, after, seen(next), next, step);
    d.session.idle_ms - idle_before
}

#[test]
fn wait_counts_from_seen_play() {
    // A game seen played before a tick that waited.
    // It left the front during the wait, while input went on elsewhere.
    let behind = GameObservation {
        front: Front::Hidden,
        ..PLAYING
    };
    let windowed = |at| desktop_at(at, Duration::ZERO);
    assert_eq!(idle_after_a_wait(windowed, behind), 5_000);
    // Where the window in front does not read, its CPU use stopped then.
    let quiet = GameObservation {
        has_process_activity: false,
        ..PLAYING
    };
    let unwindowed = |at| ActivitySnapshot {
        foreground_supported: false,
        ..desktop_at(at, Duration::ZERO)
    };
    assert_eq!(idle_after_a_wait(unwindowed, quiet), 5_000);
}

#[test]
fn long_tick_stores_active_end() {
    let mut d = driven();
    d.ticks(2, true);
    // Ten minutes on both clocks without input, as a tick that waited on
    // the database during a long merge.
    d.awake_tick(Duration::from_secs(600), Duration::from_secs(600));

    let counted = (d.session.runtime_ms, d.session.active_ms, d.session.idle_ms);
    assert_eq!(counted, (610_000, 310_000, 300_000));
    let checkpoints = d.events("heartbeat");
    assert_eq!(checkpoints.len(), 2);
    // The active stretch closes five minutes after the last input.
    assert_eq!(counters(&checkpoints[0]), (310_000, 310_000, 0));
    assert_eq!(checkpoints[0].event_time_wall, "2026-10-02T18:05:10.000Z");
    assert_eq!(counters(&checkpoints[1]), (610_000, 310_000, 300_000));
    assert_eq!(checkpoints[1].event_time_wall, "2026-10-02T18:10:10.000Z");
    assert_eq!(d.session.integrity_status, integrity::STATUS_LOCAL);
}

#[test]
fn failed_part_waits_next_tick() {
    // A long tick whose idle part fails to store.
    let mut d = driven();
    d.ticks(2, true);
    d.session.last_asleep_ms = Some(1_000);
    // The checkpoint after the active part fails, so the idle part waits.
    run_sql(
        &d,
        "CREATE TEMP TRIGGER refuse_checkpoint BEFORE INSERT ON session_events
         WHEN NEW.event_type = 'heartbeat' AND NEW.event_time_monotonic = 310000
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
    // Ten minutes on the database without input.
    let step = Duration::from_secs(600);
    d.waited_ms += step.saturating_sub(POLL_INTERVAL).as_millis() as i64;
    let wall_step = chrono::Duration::from_std(step).unwrap();
    assert!(d.observe(step, wall_step, step, Some(1_000)).is_err());
    assert_eq!(d.session.runtime_ms, 310_000, "the active part counted");

    run_sql(&d, "DROP TRIGGER refuse_checkpoint");
    d.awake_tick(POLL_INTERVAL, step + POLL_INTERVAL);
    assert_eq!(d.session.runtime_ms, 615_000);
    assert!(d.events("tracking_gap").is_empty());
}

#[test]
fn failed_write_retries_next_tick() {
    let mut d = driven();
    d.ticks(2, true);
    let before = (
        d.session.last_wall_at,
        d.session.last_tick_at,
        d.session.runtime_ms,
    );
    // A closed row takes no checkpoint, so storing the active stretch fails.
    d.f.db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET ended_at_wall = '2026-10-02T19:00:00.000Z' WHERE id = ?1",
                [&d.f.session_id],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();

    let step = chrono::Duration::from_std(POLL_INTERVAL).unwrap();
    assert!(d.try_tick(false, step).is_err());
    assert_eq!(
        (
            d.session.last_wall_at,
            d.session.last_tick_at,
            d.session.runtime_ms
        ),
        before
    );
    // The same holds for a sleep, which must not lose its gap.
    assert!(d.try_tick(true, chrono::Duration::hours(2)).is_err());
    assert_eq!(d.session.paused_ms, 0);
    assert_eq!(d.session.last_wall_at, before.0);
}

/// Runs `sql` on the database of `d`.
fn run_sql(d: &Driven, sql: &str) {
    d.f.db
        .with_conn(|conn| conn.execute_batch(sql).map_err(crate::db::repo::map_db))
        .unwrap();
}

/// Makes the database of `d` refuse every flag until `allow_flags`.
fn refuse_flags(d: &Driven) {
    run_sql(
        d,
        "CREATE TEMP TRIGGER refuse_flag BEFORE INSERT ON session_events
         WHEN NEW.event_type = 'integrity_flagged'
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
}

fn allow_flags(d: &Driven) {
    run_sql(d, "DROP TRIGGER refuse_flag");
}

#[test]
fn failed_flag_is_raised_again() {
    // A clock step back whose flag failed to store.
    let mut d = driven().with_boot_clock();
    d.awake_ticks(2);
    let before = (
        d.session.last_wall_at,
        d.session.last_tick_at,
        d.session.runtime_ms,
    );
    refuse_flags(&d);

    // Three minutes back, past the limit, so the step comes with its flag.
    assert!(d.set_clock(-chrono::Duration::minutes(3)).is_err());
    assert_eq!(
        (
            d.session.last_wall_at,
            d.session.last_tick_at,
            d.session.runtime_ms
        ),
        before
    );
    assert!(
        d.events("clock_step").is_empty(),
        "the step waits for its flag"
    );
    allow_flags(&d);
    d.awake_ticks(1);
    assert_eq!(d.session.integrity_status, integrity::STATUS_SUSPICIOUS);
    let [step] = &d.events("clock_step")[..] else {
        panic!("one step");
    };
    let [flag] = &d.events("integrity_flagged")[..] else {
        panic!("one flag");
    };
    assert_eq!(flag.sequence, step.sequence + 1);
    assert_eq!(d.payloads("clock_step")[0]["step_ms"], -180_000);
}

#[test]
fn failed_jump_flag_stays_pending() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(2);
    refuse_flags(&d);
    // Forty-five seconds on the monotonic clock alone.
    let poll = chrono::Duration::from_std(POLL_INTERVAL).unwrap();
    let jumped = d.clock_tick(Duration::from_secs(50), POLL_INTERVAL, Duration::ZERO, poll);
    assert!(jumped.is_err());
    assert_eq!(d.session.pending_flag, Some(REASON_MONOTONIC_JUMPED));
    allow_flags(&d);
    d.awake_ticks(1);

    assert_eq!(d.session.integrity_status, integrity::STATUS_SUSPICIOUS);
    let [flag] = &d.payloads("integrity_flagged")[..] else {
        panic!("one flag");
    };
    assert_eq!(flag["reason"], REASON_MONOTONIC_JUMPED);
    assert_eq!(d.session.pending_flag, None);
}

#[test]
fn pending_flag_ends_session_flagged() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(2);
    refuse_flags(&d);
    let poll = chrono::Duration::from_std(POLL_INTERVAL).unwrap();
    let jumped = d.clock_tick(Duration::from_secs(50), POLL_INTERVAL, Duration::ZERO, poll);
    assert!(jumped.is_err());
    allow_flags(&d);

    let end = d.wall;
    assert!(end_active_session(
        &d.f.db,
        &LiveSessions::default(),
        &mut d.session,
        end
    ));
    let stored = d.stored();
    assert_eq!(stored.integrity_status, integrity::STATUS_SUSPICIOUS);
    assert_eq!(d.events("integrity_flagged").len(), 1);
    // The record agrees with the label it was closed with.
    let checked =
        d.f.db
            .with_conn(|conn| sessions::attach_validated_status(conn, stored))
            .unwrap();
    assert_eq!(checked.integrity_status, integrity::STATUS_SUSPICIOUS);
}

#[test]
fn gap_stores_earlier_time_first() {
    let mut d = driven();
    d.ticks(3, true);
    assert!(d.events("heartbeat").is_empty());
    d.tick(true, chrono::Duration::hours(2));

    let checkpoints = d.events("heartbeat");
    assert_eq!(checkpoints.len(), 1);
    assert_eq!(counters(&checkpoints[0]), (15_000, 15_000, 0));
    let gap = &d.events("tracking_gap")[0];
    assert!(gap.sequence > checkpoints[0].sequence);
    // At the tick after the sleep, not when the write got through.
    assert_eq!(gap.event_time_wall, "2026-10-02T20:00:15.000Z");
    assert_eq!(d.stored().runtime_ms, 15_000);
    assert_eq!(
        d.session.last_input_at, None,
        "input before a sleep tells nothing of the time after it"
    );
}

#[test]
fn folder_counts_only_for_launchers() {
    // Launchers with folders of their own, and never a whole drive.
    let db = Database::open_in_memory().unwrap();
    // A folder of its own, as the temp folder itself is a mount point on
    // systems that keep it in memory.
    let made = crate::test_support::scratch("folder");
    std::fs::create_dir_all(&made).unwrap();
    let folder = made.to_string_lossy().into_owned();
    let drive = if cfg!(windows) { r"C:\" } else { "/" };
    let game = |launcher: Option<&str>, program: Option<&str>, folder: &str| {
        games::create_game(
            &db,
            &CreateGame {
                title: "Folder Game".into(),
                executable_path: program.map(Into::into),
                install_folder: Some(folder.into()),
                launcher_source: launcher.map(Into::into),
            },
        )
        .unwrap()
    };

    let steam = game(Some("steam"), Some("game.exe"), &folder);
    assert_eq!(folder_match(&steam), FolderMatch::Counts);
    let whole_drive = game(Some("steam"), Some("game.exe"), drive);
    assert_eq!(folder_match(&whole_drive), FolderMatch::Refused);
    let by_hand = game(None, Some("game.exe"), &folder);
    assert_eq!(folder_match(&by_hand), FolderMatch::Unused);
    let no_program = game(Some("steam"), None, &folder);
    assert_eq!(folder_match(&no_program), FolderMatch::Unused);
    let theirs = Game {
        origin_device_id: Some("laptop".into()),
        ..steam
    };
    assert_eq!(folder_match(&theirs), FolderMatch::Unused);
    // A game of this PC that came back with a merge is tracked too.
    let ours = Game {
        origin_device_id: Some(crate::integrity::ledger::this_device().unwrap()),
        ..theirs
    };
    assert_eq!(folder_match(&ours), FolderMatch::Counts);
    std::fs::remove_dir_all(&made).unwrap();
}

mod clock;
