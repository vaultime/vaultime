// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Games whose program lies elsewhere now. Such a game stays the game it is
//! with its play, rather than a second one that starts at zero. That goes
//! for one its launcher moved or installed again in another folder, which
//! the launcher's id tells, and for one the player added whose updater puts
//! every version in a folder named by it, as `version-` and a hash. Both
//! only once the old program is gone, as a PC may hold two installs.

use std::collections::HashMap;
use std::path::Path;

use log::{info, warn};

use super::{DiscoveredGame, Install, listed_by_launcher};
use crate::constants::VERSION_HASH_MIN_DIGITS;
use crate::db::connection::Database;
use crate::db::models::Game;
use crate::db::repo::games;
use crate::db::repo::offered::LauncherGame;
use crate::error::Result;
use crate::paths::{folder_key, path_key};
use crate::platform::process::RunningProcess;

/// Whether nothing is at `program` any more. One that may not be looked at
/// counts as there.
fn is_gone(program: &str) -> bool {
    matches!(Path::new(program).try_exists(), Ok(false))
}

/// Whether the program of `game` is gone while the place that held its folder
/// is still there, so its launcher took it away. A drive that is away tells
/// nothing, as the game may be back with it.
fn was_taken_away(game: &Game) -> bool {
    let Some(program) = game.executable_path.as_deref() else {
        return false;
    };
    let folder = game
        .install_folder
        .as_deref()
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
        .map(Path::new)
        .or_else(|| Path::new(program).parent());
    is_gone(program) && folder.and_then(Path::parent).is_some_and(Path::exists)
}

/// Points each game of this PC that its launcher took away at where the
/// launcher finds it now, in `found`, by its id. Where several games hold
/// one id, as after moves before Vaultime followed them, the one made last
/// moves. A find that is one install with another game here moves none.
/// Returns how many moved.
pub(super) fn follow_launchers(db: &Database, found: &[DiscoveredGame]) -> Result<usize> {
    let library: Vec<(Game, Install)> = games::list_local_games(db)?
        .into_iter()
        .map(|game| {
            let install = Install::of_game(&game);
            (game, install)
        })
        .collect();
    let mut by_id: HashMap<LauncherGame, Vec<&(Game, Install)>> = HashMap::new();
    for known in &library {
        if let Some(id) = known.1.launcher_game() {
            by_id.entry(id).or_default().push(known);
        }
    }
    let mut moved = 0;
    for candidate in found {
        let install = Install::of_candidate(candidate);
        let Some(id) = install.launcher_game() else {
            continue;
        };
        let Some(same) = by_id.get(&id) else {
            continue;
        };
        if same
            .iter()
            .any(|(_, known)| known.program == install.program)
            || is_gone(&candidate.executable_path)
        {
            continue;
        }
        let last = same
            .iter()
            .filter(|(game, _)| was_taken_away(game))
            .max_by(|(a, _), (b, _)| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
        let Some((game, _)) = last else {
            continue;
        };
        let taken = library
            .iter()
            .any(|(other, known)| other.id != game.id && known.is_one_with(&install));
        if !taken
            && point_at(
                db,
                game,
                &candidate.executable_path,
                candidate.install_folder.as_deref(),
            )?
        {
            moved += 1;
            // A launcher that lists one id twice moves it once.
            by_id.remove(&id);
        }
    }
    Ok(moved)
}

/// Stores where the program of `game` lies now. False when the player or
/// another look changed it meanwhile.
fn point_at(db: &Database, game: &Game, program: &str, folder: Option<&str>) -> Result<bool> {
    let before = game.executable_path.as_deref().unwrap_or_default();
    let moved = games::move_program(db, &game.id, before, program, folder)?;
    if moved {
        // Titles only, as a path may name the player.
        info!(
            "{} lies in another folder now, so its program there counts",
            game.title
        );
    }
    Ok(moved)
}

/// The games the player added whose program lies in a folder an updater
/// names by the version, by the path key of the program with the version
/// left open. The one made last where several are one program.
#[derive(Default)]
pub(crate) struct UpdatedGames(HashMap<String, Game>);

impl UpdatedGames {
    pub(crate) fn of(library: &[Game]) -> Self {
        let mut games: HashMap<String, Game> = HashMap::new();
        for game in library {
            let key = game
                .executable_path
                .as_deref()
                .filter(|_| !listed_by_launcher(game.launcher_source.as_deref()))
                .and_then(|program| of_any_version(&path_key(program)));
            let Some(key) = key else {
                continue;
            };
            let later = games
                .get(&key)
                .is_none_or(|kept| (&kept.created_at, &kept.id) < (&game.created_at, &game.id));
            if later {
                games.insert(key, game.clone());
            }
        }
        Self(games)
    }

    /// Points a game at the version of its program that runs now, where the
    /// version it names is gone and `in_library` knows the running one as no
    /// game, so the next tick counts it.
    pub(crate) fn follow(
        &self,
        db: &Database,
        processes: &[RunningProcess],
        in_library: impl Fn(&RunningProcess) -> bool,
    ) {
        if self.0.is_empty() {
            return;
        }
        for process in processes {
            let Some((program, key)) = process.program() else {
                continue;
            };
            let Some(game) = of_any_version(key).and_then(|key| self.0.get(&key)) else {
                continue;
            };
            let gone = game.executable_path.as_deref().is_some_and(is_gone);
            if !gone || in_library(process) {
                continue;
            }
            let folder = folder_after(game, program);
            if let Err(error) = point_at(db, game, program, folder.as_deref()) {
                warn!("the new version of {} was not noted: {error}", game.title);
            }
        }
    }
}

/// The install folder of `game` once its program is `program`: the folder
/// of the program where it was that before, else the one it names.
fn folder_after(game: &Game, program: &str) -> Option<String> {
    let parent = |path: &str| {
        Path::new(path)
            .parent()
            .map(|folder| folder.to_string_lossy().into_owned())
    };
    let folder = game.install_folder.as_deref()?;
    let was_its_folder = game
        .executable_path
        .as_deref()
        .and_then(parent)
        .is_some_and(|before| folder_key(&before) == folder_key(folder));
    if was_its_folder {
        parent(program)
    } else {
        Some(folder.to_owned())
    }
}

/// `key`, the path key of a program, with the version left open in the name
/// of its folder. None where no updater named that folder, as two games may
/// lie side by side in folders that differ in a number.
fn of_any_version(key: &str) -> Option<String> {
    let (folder, program) = key.rsplit_once(['/', '\\'])?;
    let (parent, name) = folder.rsplit_once(['/', '\\'])?;
    let kind = version_folder(name)?;
    Some(format!("{parent}\n{kind}\n{program}"))
}

/// What stands before the version in a folder an updater names by it:
/// `version-` and a hash, `app-1.4.2`, or the version alone, as `1.4.2`.
fn version_folder(name: &str) -> Option<&'static str> {
    let is_version = |text: &str| {
        text.contains('.')
            && text
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    };
    if let Some(hash) = name.strip_prefix("version-") {
        let is_hash = hash.len() >= VERSION_HASH_MIN_DIGITS
            && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
        return is_hash.then_some("version-");
    }
    if let Some(version) = name.strip_prefix("app-") {
        return is_version(version).then_some("app-");
    }
    is_version(name).then_some("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::CreateGame;
    use crate::test_support::{Scratch, scratch};

    /// The path of a program in `folder`, which it makes.
    fn program(root: &Scratch, folder: &str, name: &str) -> String {
        let folder = root.join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(name);
        std::fs::write(&path, b"MZ").unwrap();
        path.to_string_lossy().into_owned()
    }

    fn folder_of(program: &str) -> String {
        let folder = Path::new(program).parent().unwrap();
        folder.to_string_lossy().into_owned()
    }

    fn add(db: &Database, program: &str, launcher: Option<(&str, &str)>) -> Game {
        let game = games::create_game(
            db,
            &CreateGame {
                title: "Elden Ring".into(),
                executable_path: Some(program.into()),
                install_folder: Some(folder_of(program)),
                launcher_source: launcher.map(|(source, _)| source.into()),
            },
        )
        .unwrap();
        match launcher {
            Some((_, id)) => games::set_launcher_id(db, &game.id, id).unwrap(),
            None => game,
        }
    }

    fn find(program: &str, id: &str) -> DiscoveredGame {
        DiscoveredGame {
            title: "Elden Ring".into(),
            executable_path: program.into(),
            install_folder: Some(folder_of(program)),
            source: "steam".into(),
            source_id: Some(id.into()),
            already_added: false,
            same_game: None,
        }
    }

    fn names(db: &Database, game: &Game) -> (Option<String>, Option<String>) {
        let now = games::get_game(db, &game.id).unwrap();
        (now.executable_path, now.install_folder)
    }

    fn at(program: &str) -> (Option<String>, Option<String>) {
        (Some(program.into()), Some(folder_of(program)))
    }

    #[test]
    fn moved_game_stays_one() {
        let db = Database::open_in_memory().unwrap();
        let root = scratch("moved-game");
        let (old, new) = (
            program(&root, "c/elden", "eldenring.exe"),
            program(&root, "d/elden", "eldenring.exe"),
        );
        let game = add(&db, &old, Some(("steam", "1245620")));
        let finds = [find(&new, "1245620")];

        // While the first install is there, the find may be a second one.
        assert_eq!(follow_launchers(&db, &finds).unwrap(), 0);
        assert_eq!(names(&db, &game), at(&old));

        std::fs::remove_file(&old).unwrap();
        assert_eq!(
            follow_launchers(&db, &[find(&new, "1")]).unwrap(),
            0,
            "another game of the launcher"
        );
        // What a scan offers then names it as added.
        let offered = super::super::offer_launcher_games(&db, finds.to_vec()).unwrap();
        assert!(offered[0].already_added);
        assert_eq!(names(&db, &game), at(&new));
        assert_eq!(games::list_local_games(&db).unwrap().len(), 1);
        assert_eq!(follow_launchers(&db, &finds).unwrap(), 0);
    }

    #[test]
    fn last_of_two_moves() {
        let db = Database::open_in_memory().unwrap();
        let root = scratch("moved-twice");
        let new = program(&root, "e/elden", "eldenring.exe");
        let gone = |folder: &str| {
            let path = root.join(folder).join("eldenring.exe");
            path.to_string_lossy().into_owned()
        };
        let first = add(&db, &gone("c"), Some(("steam", "1245620")));
        let last = add(&db, &gone("d"), Some(("steam", "1245620")));
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET created_at = '2020-01-01 00:00:00' WHERE id = ?1",
                [&first.id],
            )?;
            Ok(())
        })
        .unwrap();
        let finds = [find(&new, "1245620"), find(&new, "1245620")];
        assert_eq!(follow_launchers(&db, &finds).unwrap(), 1);
        assert_eq!(names(&db, &last), at(&new));
        assert_eq!(names(&db, &first), at(&gone("c")));
    }

    #[test]
    fn moves_past_second_install() {
        // The launcher lists the install that stays first.
        let db = Database::open_in_memory().unwrap();
        let root = scratch("moved-second");
        let (stays, new) = (
            program(&root, "e/elden", "eldenring.exe"),
            program(&root, "d/elden", "eldenring.exe"),
        );
        let gone = root.join("c").join("eldenring.exe");
        let game = add(&db, &gone.to_string_lossy(), Some(("steam", "1245620")));
        add(&db, &stays, Some(("steam", "1245620")));
        let finds = [find(&stays, "1245620"), find(&new, "1245620")];
        assert_eq!(follow_launchers(&db, &finds).unwrap(), 1);
        assert_eq!(names(&db, &game), at(&new));
    }

    #[test]
    fn game_on_drive_away_stays() {
        let db = Database::open_in_memory().unwrap();
        let root = scratch("moved-away");
        let new = program(&root, "c/common/elden", "eldenring.exe");
        let away = root.join("x/common/elden/eldenring.exe");
        let away = away.to_string_lossy().into_owned();
        let game = add(&db, &away, Some(("steam", "1245620")));
        let finds = [find(&new, "1245620")];
        assert_eq!(follow_launchers(&db, &finds).unwrap(), 0);
        assert_eq!(names(&db, &game), at(&away));
        // The other install is offered as the same game, by its id.
        let offered = super::super::offer_launcher_games(&db, finds.to_vec()).unwrap();
        assert!(!offered[0].already_added);
        let same = offered[0].same_game.as_ref().unwrap();
        assert_eq!(same.game_id, game.id);
    }

    #[test]
    fn find_of_another_game_moves_none() {
        let db = Database::open_in_memory().unwrap();
        let root = scratch("moved-taken");
        let new = program(&root, "d/elden", "eldenring.exe");
        let gone = root.join("c").join("eldenring.exe");
        let gone = gone.to_string_lossy().into_owned();
        let game = add(&db, &gone, Some(("steam", "1245620")));
        let by_hand = add(&db, &new, None);
        let finds = [find(&new, "1245620")];
        assert_eq!(follow_launchers(&db, &finds).unwrap(), 0);
        assert_eq!(names(&db, &game), at(&gone));
        assert_eq!(names(&db, &by_hand), at(&new));
        // Nor does a find whose program is gone too.
        games::delete_game(&db, &by_hand.id).unwrap();
        std::fs::remove_file(&new).unwrap();
        assert_eq!(follow_launchers(&db, &finds).unwrap(), 0);
    }

    #[test]
    fn new_version_counts() {
        let db = Database::open_in_memory().unwrap();
        let root = scratch("moved-version");
        let (old, new) = (
            program(&root, "Versions/version-0a1b2c3d4e5f6071", "Player.exe"),
            program(&root, "Versions/version-9f8e7d6c5b4a3920", "Player.exe"),
        );
        let game = add(&db, &old, None);
        let runs = [RunningProcess::new(
            7,
            "Player.exe".into(),
            Some(new.clone()),
            None,
        )];
        let follow = |known: bool| {
            UpdatedGames::of(&games::list_local_games(&db).unwrap()).follow(&db, &runs, |_| known);
        };

        follow(false);
        assert_eq!(names(&db, &game), at(&old), "the old version is there");
        std::fs::remove_file(&old).unwrap();
        follow(true);
        assert_eq!(names(&db, &game), at(&old), "a game of the library runs");
        follow(false);
        assert_eq!(names(&db, &game), at(&new));
    }

    #[test]
    fn only_versions_are_left_open() {
        let same = |a: &str, b: &str| {
            let of = |folder: &str| of_any_version(&path_key(&format!("/games/{folder}/Game.exe")));
            of(a).is_some() && of(a) == of(b)
        };
        assert!(same("app-1.4.2", "app-1.10.0"));
        assert!(same("1.4.2", "1.5"));
        assert!(same("version-0a1b2c3d", "version-ffffffff"));
        assert!(!same("app-1.4.2", "1.4.2"));
        assert!(!same("7", "8"));
        assert!(!same("Fantasy 7.0", "Fantasy 8.0"));
        assert!(!same("version-two", "version-one"));
        assert!(!same("app-data", "app-data"));
        assert_ne!(
            of_any_version("/games/a/1.4.2/Game.exe"),
            of_any_version("/games/b/1.4.2/Game.exe")
        );
    }
}
