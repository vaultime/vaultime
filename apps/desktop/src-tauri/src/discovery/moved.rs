// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Games whose program lies elsewhere now, as their launcher moved them or
//! installed them again in another folder, which the launcher's id tells.
//! Such a game stays the game it is with its play, rather than a second one
//! that starts at zero. Only once the old program is gone, as a PC may hold
//! two installs.

use std::collections::HashMap;
use std::path::Path;

use log::info;

use super::{DiscoveredGame, Install};
use crate::db::connection::Database;
use crate::db::models::Game;
use crate::db::repo::games;
use crate::db::repo::offered::LauncherGame;
use crate::error::Result;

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
}
