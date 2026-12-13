// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Programs from the game folders, the usual install folders of the launchers
//! that the folder scan reads, that run in front without being a game of the
//! library. The tracker adds up how long each one had the foreground, so
//! Discover can offer the games the library misses. It notes nothing about a
//! program outside those folders, an ignored one, or anything while a game
//! of the library is in front. Steam libraries are left out, as Steam
//! discovery finds their games, and a Windows game that Wine runs shows as
//! Wine and is left out too. The app folders of a Mac hold every app, so
//! from them only a program of a bundle marked as a game is noted.
//!
//! A program that runs from a Steam library, a game folder, a folder a
//! launcher installs its games in or a folder made since the run's first
//! look that read every launcher began, without being a game of the
//! library, also asks for one more look for new games, once in a run, as a
//! launcher may have installed it since. Its ask holds until a look that
//! read every launcher covered it. Steam's own tools never ask, and neither
//! does a program from the system's temporary folder or Windows' own.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use log::{info, warn};

use crate::constants::{POLL_INTERVAL, SEEN_ROOTS_REFRESH, SEEN_RUNNING_FLUSH};
use crate::db::connection::Database;
use crate::db::repo::seen;
use crate::discovery::auto::LookAgain;
use crate::discovery::metadata::{infer_title, is_likely_game_executable};
use crate::discovery::scanner::{app_folders, game_folders, may_offer};
use crate::paths::{file_name, path_key};
use crate::platform::activity::ActivitySnapshot;
use crate::platform::process::RunningProcess;

#[derive(Default)]
pub struct SeenPrograms {
    /// The game folders to read, the usual ones where none are given.
    folders: Option<Vec<PathBuf>>,
    /// The game folders as `path_key` gives them, each ending in a separator.
    roots: Vec<String>,
    /// The folders the launchers install games in, as the last look that
    /// read every launcher found them, the same way.
    libraries: Vec<String>,
    roots_read: Option<Instant>,
    /// How many whole looks had changed the launchers' folders as the roots
    /// were read.
    libraries_read: u64,
    /// Seconds in front not written yet, with the path, by path key.
    unwritten: HashMap<String, (String, u64)>,
    /// The programs that asked for a look in this run, by path key, so each
    /// asks once. Its ask holds until a whole look covered it.
    asked: HashSet<String>,
    /// The programs that never ask in this run, by path key: those named
    /// like no game, those that may not be offered, Steam's own tools, and
    /// those outside the folders above whose folder was made before the
    /// first whole look or holds no installs.
    never: HashSet<String>,
    /// Folders no launcher installs a game in, as the system's temporary
    /// folder, where each run of a program may make a folder of its own, and
    /// Windows' own folder, the same way as `roots`, see
    /// `no_install_folders`.
    no_installs: Vec<String>,
    /// Where the asks for a look go.
    look_again: Arc<LookAgain>,
}

/// The folders in a Steam library's `common` that hold Steam's own tools,
/// by the start of their names, lowercase: Proton, the Steam Linux Runtime
/// with pressure-vessel, the redistributables, and `SteamVR`, which runs
/// beside every VR game. These names are Steam's own.
const STEAM_TOOL_FOLDERS: [&str; 4] = [
    "proton",
    "steamlinuxruntime",
    "steamworks shared",
    "steamvr",
];

/// Where a program lies as Steam's libraries go.
#[derive(Debug, PartialEq, Eq)]
enum SteamPlace {
    /// Outside every Steam library.
    Outside,
    /// In the folder of a game in a library's `common`.
    Game,
    /// Anywhere else in a library, as with Steam's own tools.
    Other,
}

impl SeenPrograms {
    /// Asks `look_again` for a look when a program it does not know runs.
    pub fn asking(look_again: Arc<LookAgain>) -> Self {
        Self {
            look_again,
            no_installs: keys_of(&no_install_folders()),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn in_folders(folders: &[PathBuf], look_again: Arc<LookAgain>) -> Self {
        Self {
            folders: Some(folders.to_vec()),
            look_again,
            ..Self::default()
        }
    }

    /// Reads the game folders again once `SEEN_ROOTS_REFRESH` passed, and
    /// the launchers' folders whenever a look found others.
    fn read_roots(&mut self) {
        let (libraries_read, libraries) = self.look_again.libraries();
        let fresh = self
            .roots_read
            .is_some_and(|read| read.elapsed() < SEEN_ROOTS_REFRESH);
        if fresh && libraries_read == self.libraries_read {
            return;
        }
        if !fresh {
            let folders = self.folders.clone().unwrap_or_else(game_folders);
            self.roots = keys_of(&folders);
            self.roots_read = Some(Instant::now());
        }
        let libraries: Vec<PathBuf> = libraries.into_iter().map(PathBuf::from).collect();
        self.libraries = keys_of(&libraries);
        self.libraries_read = libraries_read;
    }

    /// Asks for one more look for new games when a program runs from a Steam
    /// game's folder, a game folder, a folder a launcher installs its games
    /// in or a folder made since the first whole look began, that
    /// looks like a game and that no game of the library runs, as `in_library` tells at
    /// each tick, so a game a restore dropped asks
    /// too, once for each program in a run. It reads the process list, not
    /// the window in front, so it works where that does not read, and takes
    /// a program Wine runs by its path on drive Z. Ignored programs never
    /// come here.
    pub fn look_for_new(
        &mut self,
        processes: &[RunningProcess],
        in_library: impl Fn(&RunningProcess) -> bool,
    ) {
        self.read_roots();
        for process in processes {
            let Some((path, key)) = process.program() else {
                continue;
            };
            if self.asked.contains(key) || self.never.contains(key) {
                continue;
            }
            let from_a_game_folder = match steam_place(key) {
                SteamPlace::Game => true,
                SteamPlace::Other => {
                    self.never.insert(key.to_owned());
                    continue;
                }
                SteamPlace::Outside => self
                    .roots
                    .iter()
                    .chain(&self.libraries)
                    .any(|root| key.starts_with(root)),
            };
            if !file_name(path).is_some_and(is_likely_game_executable) {
                self.never.insert(key.to_owned());
                continue;
            }
            if in_library(process) {
                continue;
            }
            if !from_a_game_folder && !self.in_a_new_folder(key, path) {
                continue;
            }
            if !may_offer(Path::new(path), &app_folders()) {
                self.never.insert(key.to_owned());
                continue;
            }
            // Its name alone, as a path may name the player.
            info!(
                "{} runs and is no game of the library, so the launchers are read again",
                file_name(path).unwrap_or_default()
            );
            self.asked.insert(key.to_owned());
            self.look_again.ask_for(key.to_owned());
        }
    }

    /// Whether the folder of the program at `path` was made after the run's
    /// first look that read every launcher began, so that look cannot have
    /// seen what a launcher put there, as Battle.net puts its games straight
    /// in the system's folder for programs. Only a new folder counts, not
    /// one that changed, as a folder of programs changes with every update
    /// of one of them. One from an older folder, from a folder that holds no
    /// installs or from one that tells no time it was made asks no more in
    /// this run, as the first whole look never moves. None asks before that
    /// look, which reads what was installed before it.
    fn in_a_new_folder(&mut self, key: &str, path: &str) -> bool {
        let Some(looked) = self.look_again.first_whole_look_began() else {
            return false;
        };
        let made = Path::new(path)
            .parent()
            .and_then(|folder| std::fs::metadata(folder).ok()?.created().ok());
        let no_installs = self
            .no_installs
            .iter()
            .any(|folder| key.starts_with(folder));
        if !no_installs && made.is_some_and(|made| made > looked) {
            return true;
        }
        self.never.insert(key.to_owned());
        false
    }

    /// Counts one tick for the program in front, when it lies in a game
    /// folder, looks like a game and is no game of the library, whose
    /// programs `library` holds by `path_key`.
    pub fn note(
        &mut self,
        db: &Database,
        processes: &[RunningProcess],
        snapshot: &ActivitySnapshot,
        game_in_front: bool,
        library: &HashSet<String>,
    ) {
        if game_in_front || !snapshot.foreground_known {
            return;
        }
        let Some(path) = snapshot.foreground_pid.and_then(|pid| {
            processes
                .iter()
                .find(|process| process.pid == pid)?
                .exe_path
                .clone()
        }) else {
            return;
        };
        let key = path_key(&path);
        // Steam discovery finds the games of every Steam library, wherever it lies.
        if in_steam_library(&key) {
            return;
        }
        self.read_roots();
        let in_game_folder = self.roots.iter().any(|root| key.starts_with(root));
        let looks_like_game = Path::new(&path)
            .file_name()
            .is_some_and(|name| is_likely_game_executable(&name.to_string_lossy()));
        if !in_game_folder || !looks_like_game || library.contains(&key) {
            return;
        }
        let entry = self.unwritten.entry(key).or_insert_with(|| (path, 0));
        entry.1 += POLL_INTERVAL.as_secs();
        if entry.1 < SEEN_RUNNING_FLUSH.as_secs() {
            return;
        }
        let seconds = std::mem::take(&mut entry.1);
        // Read once a flush, as the app folders of a Mac hold every app.
        if !may_offer(Path::new(&entry.0), &app_folders()) {
            return;
        }
        let seconds = i64::try_from(seconds).unwrap_or(i64::MAX);
        // Discover reads seen programs on its own, so the library stays loaded.
        let added = Database::live_writes(|| {
            seen::add_front_time(db, &entry.0, &infer_title(&entry.0), seconds)
        });
        if let Err(error) = added {
            warn!("could not note a program seen running: {error}");
        }
    }
}

/// Whether a program lies in a Steam library, wherever that is.
fn in_steam_library(key: &str) -> bool {
    steam_place(key) != SteamPlace::Outside
}

/// Where a program lies as Steam's libraries go, wherever they are.
fn steam_place(key: &str) -> SteamPlace {
    let mut parts = key.split(['/', '\\']);
    if !parts.any(|part| part.eq_ignore_ascii_case("steamapps")) {
        return SteamPlace::Outside;
    }
    let common = parts
        .next()
        .is_some_and(|part| part.eq_ignore_ascii_case("common"));
    let folder = parts.next().map(str::to_lowercase);
    // A game's program lies in its folder, not beside it.
    let in_it = parts.next().is_some();
    match folder {
        Some(folder)
            if common
                && in_it
                && !STEAM_TOOL_FOLDERS
                    .iter()
                    .any(|tool| folder.starts_with(tool)) =>
        {
            SteamPlace::Game
        }
        _ => SteamPlace::Other,
    }
}

/// The folders no launcher installs a game in: the system's temporary
/// folder and, on Windows, Windows' own, each only where `narrow` holds.
fn no_install_folders() -> Vec<PathBuf> {
    let windows = cfg!(windows)
        .then(|| std::env::var_os("SystemRoot").map(PathBuf::from))
        .flatten();
    let home = dirs::home_dir();
    std::iter::once(std::env::temp_dir())
        .chain(windows)
        .filter(|folder| narrow(folder, home.as_deref()))
        .collect()
}

/// Whether `folder` is neither a whole drive nor holds the home folder, as
/// a temporary folder set to one of those would leave every install there
/// out.
fn narrow(folder: &Path, home: Option<&Path>) -> bool {
    let homes = home.map_or_else(Vec::new, |home| keys_of(&[home.to_path_buf()]));
    folder.parent().is_some()
        && !keys_of(&[folder.to_path_buf()])
            .iter()
            .any(|key| homes.iter().any(|home| home.starts_with(key)))
}

/// `path_key` of each folder, as given and with links resolved as process
/// paths come, with a separator at its end, so a folder never matches
/// another one that only starts with its name.
fn keys_of(folders: &[PathBuf]) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for folder in folders {
        let resolved = std::fs::canonicalize(folder).ok();
        for path in std::iter::once(folder).chain(resolved.as_ref()) {
            let mut key = path_key(&path.to_string_lossy());
            if !key.ends_with(['/', '\\']) {
                key.push(std::path::MAIN_SEPARATOR);
            }
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn linked_folder_counts_its_target() {
        // A game folder behind a symlink.
        let dir = crate::test_support::scratch("seen");
        let real = dir.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let program = std::fs::canonicalize(&real).unwrap().join("game.x86_64");
        let program = path_key(&program.to_string_lossy());
        assert!(keys_of(&[link]).iter().any(|key| program.starts_with(key)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
    use crate::constants::SEEN_RUNNING_MIN;
    use crate::playtime::testing::database;

    fn front(pid: u32) -> ActivitySnapshot {
        ActivitySnapshot {
            foreground_pid: Some(pid),
            foreground_supported: true,
            foreground_known: true,
            idle: crate::platform::activity::IdleTime::Unknown,
            captured_at: std::time::Instant::now(),
        }
    }

    fn process(pid: u32, path: &Path) -> RunningProcess {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        RunningProcess::new(pid, name, Some(path.to_string_lossy().into_owned()), None)
    }

    /// Ticks for `minutes` with the program of `pid` in front.
    fn run(
        seen: &mut SeenPrograms,
        db: &Database,
        processes: &[RunningProcess],
        minutes: u64,
        game_in_front: bool,
    ) {
        run_beside(seen, db, processes, minutes, game_in_front, &HashSet::new());
    }

    /// `run` beside a library of the programs `library` holds by key.
    fn run_beside(
        seen: &mut SeenPrograms,
        db: &Database,
        processes: &[RunningProcess],
        minutes: u64,
        game_in_front: bool,
        library: &HashSet<String>,
    ) {
        for _ in 0..minutes * 60 / POLL_INTERVAL.as_secs() {
            seen.note(db, processes, &front(1), game_in_front, library);
        }
    }

    fn offered(db: &Database) -> Vec<String> {
        seen::list(db, i64::try_from(SEEN_RUNNING_MIN.as_secs()).unwrap())
            .unwrap()
            .into_iter()
            .map(|program| program.title)
            .collect()
    }

    #[test]
    fn notes_game_run_from_folder() {
        // A program that runs in front from a game folder.
        let db = database();
        let games = Path::new("/games");
        let mut seen = SeenPrograms::in_folders(&[games.to_path_buf()], Arc::default());
        let tunic = [process(1, &games.join("Tunic").join("Tunic.exe"))];
        run(&mut seen, &db, &tunic, 5, false);
        assert!(offered(&db).is_empty(), "five minutes are not enough");
        run(&mut seen, &db, &tunic, 5, false);
        assert_eq!(offered(&db), ["Tunic"]);
    }

    #[test]
    fn notes_nothing_but_new_games() {
        // Outside the game folders, under Steam, a setup, a known game, a game in front.
        let db = database();
        let games = Path::new("/games");
        let mut seen = SeenPrograms::in_folders(&[games.to_path_buf()], Arc::default());
        run(
            &mut seen,
            &db,
            &[process(1, Path::new("/apps/Mail/Mail.exe"))],
            30,
            false,
        );
        run(
            &mut seen,
            &db,
            &[process(1, Path::new("/games-old/Tunic/Tunic.exe"))],
            30,
            false,
        );
        run(
            &mut seen,
            &db,
            &[process(1, &games.join("Tunic").join("Tunic.exe"))],
            30,
            true,
        );
        run(
            &mut seen,
            &db,
            &[process(1, &games.join("Tunic").join("setup.exe"))],
            30,
            false,
        );
        let steam = games.join("SteamLibrary").join("steamapps").join("common");
        run(
            &mut seen,
            &db,
            &[process(1, &steam.join("Tunic").join("Tunic.exe"))],
            30,
            false,
        );
        // A game of the library, whatever case its path is written in here.
        let library = HashSet::from([path_key(
            &games.join("Hades").join("hades.exe").to_string_lossy(),
        )]);
        let hades = if cfg!(windows) {
            "HADES.exe"
        } else {
            "hades.exe"
        };
        run_beside(
            &mut seen,
            &db,
            &[process(1, &games.join("Hades").join(hades))],
            30,
            false,
            &library,
        );
        assert!(offered(&db).is_empty());
    }

    /// Whether one look over `processes` asks for a look, beside a library of
    /// the programs `library` holds by key.
    fn asks(seen: &mut SeenPrograms, processes: &[RunningProcess], library: &[&Path]) -> bool {
        let library: HashSet<String> = library
            .iter()
            .map(|path| path_key(&path.to_string_lossy()))
            .collect();
        seen.look_for_new(processes, |process| {
            process.exe_key().is_some_and(|key| library.contains(key))
        });
        seen.look_again.take()
    }

    #[test]
    fn steam_tools_ask_nothing() {
        let mut seen = SeenPrograms::in_folders(&[], Arc::default());
        let steam = Path::new("/home/kim/.local/share/Steam/steamapps");
        for program in [
            steam.join("common/Proton 9.0/files/bin/wine64-preloader"),
            steam.join("common/SteamLinuxRuntime_sniper/pressure-vessel/bin/pressure-vessel-wrap"),
            steam.join("common/SteamVR/bin/win64/vrserver.exe"),
            steam.join("common/Steamworks Shared/_CommonRedist/x.exe"),
            steam.join("compatdata/553420/pfx/drive_c/x.exe"),
            steam.join("common/loose.exe"),
        ] {
            assert!(
                !asks(&mut seen, &[process(1, &program)], &[]),
                "{}",
                program.display()
            );
        }
        let tunic = steam.join("common/Tunic/Tunic.x86_64");
        assert!(asks(&mut seen, &[process(1, &tunic)], &[]));
    }

    #[test]
    fn launcher_folders_ask_too() {
        let look_again = Arc::new(LookAgain::default());
        let mut seen = SeenPrograms::in_folders(&[], Arc::clone(&look_again));
        let valorant = process(1, Path::new("/riot/VALORANT/VALORANT.exe"));
        assert!(!asks(&mut seen, std::slice::from_ref(&valorant), &[]));
        // A whole look found Riot's games there.
        look_again.found_libraries(vec!["/riot".into()]);
        assert!(asks(&mut seen, &[valorant], &[]));
    }

    #[test]
    fn new_folders_ask_after_look() {
        // The scratch folder lies in the temporary folder, which a run that
        // asks leaves out, see `no_installs`.
        let dir = crate::test_support::scratch("seen-new-folder");
        let folder = dir.join("Hades");
        std::fs::create_dir_all(&folder).unwrap();
        let running = [process(1, &folder.join("Hades.exe"))];
        // A file system that keeps no birth times asks nothing by them.
        let Ok(made) = std::fs::metadata(&folder).and_then(|meta| meta.created()) else {
            return;
        };
        let minute = std::time::Duration::from_secs(60);
        let look_again = Arc::new(LookAgain::default());
        let mut seen = SeenPrograms::in_folders(&[], Arc::clone(&look_again));
        // Nothing asks before a whole look, and the program waits for one.
        assert!(!asks(&mut seen, &running, &[]));
        look_again.looked_whole_at(made - minute);
        assert!(asks(&mut seen, &running, &[]));
        assert!(!asks(&mut seen, &running, &[]), "once a run");
        // A folder made before the first whole look, also once it changed.
        let mut seen = SeenPrograms::in_folders(&[], Arc::clone(&look_again));
        look_again.looked_whole_at(made + minute);
        changed_at(&folder, made + 2 * minute);
        assert!(!asks(&mut seen, &running, &[]));
        // Nor one in a folder that holds no installs.
        let mut seen = SeenPrograms::in_folders(&[], Arc::clone(&look_again));
        seen.no_installs = keys_of(&[dir.to_path_buf()]);
        look_again.looked_whole_at(made - minute);
        assert!(!asks(&mut seen, &running, &[]));
    }

    /// Sets when `folder` last changed, as a test cannot wait for the clock.
    fn changed_at(folder: &Path, when: std::time::SystemTime) {
        let mut options = std::fs::OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS, which
            // opens a folder.
            options.access_mode(0x100).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        options.read(true);
        options.open(folder).unwrap().set_modified(when).unwrap();
        assert_eq!(std::fs::metadata(folder).unwrap().modified().unwrap(), when);
    }

    #[test]
    fn no_installs_spare_drives_and_home() {
        let temp = std::env::temp_dir();
        let drive = temp.ancestors().last().unwrap();
        let home = temp.join("kim");
        assert!(!narrow(drive, Some(&home)));
        assert!(!narrow(&temp, Some(&home)), "holds the home folder");
        assert!(!narrow(&home, Some(&home)));
        assert!(narrow(&temp.join("other"), Some(&home)));
        assert!(narrow(&temp, None));
        assert!(
            no_install_folders()
                .iter()
                .all(|folder| folder.parent().is_some())
        );
    }

    #[test]
    fn a_dropped_game_asks_again() {
        let games = Path::new("/games");
        let mut seen = SeenPrograms::in_folders(&[games.to_path_buf()], Arc::default());
        let tunic = games.join("Tunic").join("Tunic.exe");
        let running = [process(1, &tunic)];
        assert!(!asks(&mut seen, &running, &[tunic.as_path()]));
        // A restore took the game away.
        assert!(asks(&mut seen, &running, &[]));
        assert_eq!(
            seen.look_again.open(),
            HashSet::from([path_key(&tunic.to_string_lossy())])
        );
    }

    #[test]
    fn asks_look_once_per_program() {
        let games = Path::new("/games");
        let mut seen = SeenPrograms::in_folders(&[games.to_path_buf()], Arc::default());
        let tunic = process(1, &games.join("Tunic").join("Tunic.exe"));
        let hades = process(2, &games.join("Hades").join("Hades.exe"));
        assert!(asks(&mut seen, std::slice::from_ref(&tunic), &[]));
        assert!(!asks(&mut seen, std::slice::from_ref(&tunic), &[]));
        assert!(asks(&mut seen, &[tunic, hades], &[]), "a new one asks");
    }

    #[test]
    fn asks_for_steam_games_anywhere() {
        let mut seen = SeenPrograms::in_folders(&[], Arc::default());
        for path in [
            r"D:\SteamLibrary\steamapps\common\Tunic\Tunic.exe",
            "/home/kim/.local/share/Steam/steamapps/common/Tunic/Tunic.x86_64",
        ] {
            let steam = process(1, Path::new(path));
            assert!(asks(&mut seen, &[steam], &[]), "{path}");
        }
    }

    #[test]
    fn asks_nothing_for_known_programs() {
        // Programs outside the game folders, a setup and a game in the library.
        let games = Path::new("/games");
        let mut seen = SeenPrograms::in_folders(&[games.to_path_buf()], Arc::default());
        let hades = games.join("Hades").join("Hades.exe");
        for (program, library) in [
            (Path::new("/apps/Mail/Mail.exe"), None),
            (Path::new("/games-old/Tunic/Tunic.exe"), None),
            (&games.join("Tunic").join("setup.exe"), None),
            (&hades, Some(hades.as_path())),
        ] {
            let library: Vec<&Path> = library.into_iter().collect();
            assert!(
                !asks(&mut seen, &[process(1, program)], &library),
                "{}",
                program.display()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn asks_for_game_wine_runs() {
        let games = Path::new("/home/kim/Games");
        let mut seen = SeenPrograms::in_folders(&[games.to_path_buf()], Arc::default());
        let wine = RunningProcess::new(
            1,
            "Tunic.exe".into(),
            Some("/opt/wine/bin/wine64-preloader".into()),
            Some(r"Z:\home\kim\Games\Heroic\Tunic\Tunic.exe".into()),
        );
        assert!(asks(&mut seen, &[wine], &[]));
    }
}
