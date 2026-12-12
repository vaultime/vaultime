// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The look for new games, a few seconds after Vaultime starts. It reads
//! Steam and the other launchers but not the folder scan, whose finds are
//! guesses. While this PC holds no game of its own and may still continue
//! another PC by restoring its backup, the look offers what it found, so a
//! new player picks from the games already installed and no game the player
//! never picked records play that would end that. Else it adds the new
//! games at once, as discovery adds them, so the tracker counts their play
//! from its next tick, and keeps them in `FOUND_GAMES_ADDED_SETTING` until
//! the window asked about them. It adds only games: a Steam app that Steam's
//! app cache names as software, a tool or anything but a game, or whose type
//! does not read, is offered instead.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use log::{info, warn};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::assets::{self, AssetManager};
use crate::constants::{
    AUTO_DISCOVER_SETTING, AUTO_DISCOVERY_DELAY, FOUND_GAMES_ADDED_SETTING, STEAM_SOURCE,
};
use crate::db::connection::Database;
use crate::db::models::Game;
use crate::db::repo::{games, ignored, offered, settings};
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger;
use crate::paths::path_key;

use super::{DiscoveredGame, Install, SameGame};

/// The type Steam's app cache gives a game, as `steam::app_types` reads it.
const STEAM_GAME_TYPE: &str = "game";

/// Games a look found that wait for the window to offer them.
#[derive(Default)]
pub struct FoundGames {
    pending: Mutex<Pending>,
}

#[derive(Default, Clone)]
struct Pending {
    games: Vec<DiscoveredGame>,
    /// The path keys of the programs among them that may be no game, which
    /// the offer leaves unpicked.
    unpicked: HashSet<String>,
}

impl FoundGames {
    /// Keeps of what waits only `games`.
    fn keep(&self, games: Vec<DiscoveredGame>) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.games = games;
    }

    /// Adds `found` to what waits, each program once, as games that may be
    /// no game where `unpicked`.
    fn add(&self, found: Vec<DiscoveredGame>, unpicked: bool) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        for game in found {
            let key = path_key(&game.executable_path);
            if unpicked {
                pending.unpicked.insert(key.clone());
            }
            if !pending
                .games
                .iter()
                .any(|other| path_key(&other.executable_path) == key)
            {
                pending.games.push(game);
            }
        }
    }

    fn get(&self) -> Pending {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// What the window may show right now.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct NewGames {
    /// What a look found and offers, as it did not add it.
    pub games: Vec<DiscoveredGame>,
    /// The programs among `games` that may be no game, as Steam names them
    /// software, a tool or the like, or as their type did not read, which
    /// the offer leaves unpicked.
    pub unpicked: Vec<String>,
    /// What looks added that the player did not answer about yet.
    pub added: Vec<AddedGame>,
}

/// A game a look added, with what removing it takes along, read with the
/// list so the window weighs a removal by what the library holds now.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct AddedGame {
    pub game_id: String,
    pub title: String,
    pub executable_path: String,
    /// The launcher it came from, such as `steam`.
    pub source: String,
    /// The library game it seems to be another install of, through another
    /// launcher, which the player may let it count as.
    pub same_game: Option<SameGame>,
    /// Sessions recorded on this PC that removing it removes, its own and
    /// those of the other installs that go with it.
    pub sessions: i64,
    /// Other installs on this PC that count as it, which go with it.
    pub installs_going: i64,
    /// Games of other devices that count as it, which stay.
    pub linked_elsewhere: i64,
}

/// What a look does with the new games it found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    /// Offers them, see `look_kind`.
    Offer,
    /// Adds the games among them and offers the rest.
    Add,
}

/// What a candidate is compared with to tell whether it is new.
#[derive(Default)]
struct Known {
    /// The installs of the library's games.
    installs: Vec<Install>,
    ignored: HashSet<String>,
    /// The path keys of the programs and install folders shown or removed.
    offered: HashSet<String>,
}

impl Known {
    fn load(db: &Database) -> Result<Self> {
        db.with_conn(Self::load_in)
    }

    fn load_in(conn: &Connection) -> Result<Self> {
        Ok(Self {
            installs: games::list_local_games_in(conn)?
                .iter()
                .map(Install::of_game)
                .collect(),
            ignored: ignored::keys_in(conn)?,
            offered: offered::keys_in(conn)?,
        })
    }
}

/// Whether the player turned the look for new games off.
pub fn enabled(db: &Database) -> bool {
    settings::get_setting(db, AUTO_DISCOVER_SETTING)
        .ok()
        .flatten()
        .is_none_or(|value| value != "false")
}

/// Looks for new games once, `AUTO_DISCOVERY_DELAY` after start, on a thread
/// of its own, and keeps what it found for the window.
pub fn start(app: AppHandle, db: Arc<Database>, assets: AssetManager) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-auto-discovery".into())
        .spawn(move || {
            std::thread::sleep(AUTO_DISCOVERY_DELAY);
            if !enabled(&db) {
                return;
            }
            let found = app.state::<FoundGames>();
            let looked = look_kind(&db).and_then(|look| {
                let candidates = find(&db)?;
                take(
                    &db,
                    &assets,
                    &found,
                    candidates,
                    look,
                    super::steam::app_types,
                )
            });
            match looked {
                Ok(taken) => info!("the look for new games {taken}"),
                Err(error) => warn!("looking for new games failed: {error}"),
            }
        });
    if let Err(error) = spawned {
        warn!("could not start looking for new games: {error}");
    }
}

/// What a look does now. It offers while this PC holds no game of its own
/// and may still continue another PC by restoring that PC's backup, as a
/// fresh install may (`ledger::may_take_over`) and a copied data folder that
/// holds nothing of the player's own (`ledger::continues_copy`), so no game
/// the player never picked records play that would end that. It adds once
/// the PC has a game of its own or can no longer continue another one.
fn look_kind(db: &Database) -> Result<Look> {
    db.with_conn(|conn| {
        if !games::list_local_games_in(conn)?.is_empty() {
            return Ok(Look::Add);
        }
        let continues = match ledger::copied_from()? {
            Some(from) => ledger::continues_copy(conn, &from.device_id)?,
            None => false,
        };
        Ok(if continues || ledger::may_take_over(conn)? {
            Look::Offer
        } else {
            Look::Add
        })
    })
}

/// The games of Steam and the other launchers, those in the library too.
fn find(db: &Database) -> Result<Vec<DiscoveredGame>> {
    let found = from_launchers(
        super::steam::discover_steam_games(db),
        super::discover_launcher_games(db),
    )?;
    super::learn_launcher_ids(db, &found);
    Ok(found)
}

/// Both lists, or the one that worked when the other failed. Fails only
/// when both did.
fn from_launchers(
    steam: Result<Vec<DiscoveredGame>>,
    launchers: Result<Vec<DiscoveredGame>>,
) -> Result<Vec<DiscoveredGame>> {
    match (steam, launchers) {
        (Ok(mut steam), Ok(launchers)) => {
            steam.extend(launchers);
            Ok(steam)
        }
        (Ok(games), Err(error)) | (Err(error), Ok(games)) => {
            warn!("part of the look for new games failed: {error}");
            Ok(games)
        }
        (Err(error), Err(other)) => {
            warn!("reading the other launchers failed: {other}");
            Err(error)
        }
    }
}

/// What one look did, for the log.
#[derive(Debug, Default, PartialEq, Eq)]
struct Taken {
    added: usize,
    offered: usize,
}

impl std::fmt::Display for Taken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "added {} and offered {}", self.added, self.offered)
    }
}

/// Offers or adds the new games among `candidates`, as `look` says. An Add
/// adds only the games among them, by the types `steam_types` reads for
/// Steam's apps, and offers the rest, which an offer leaves unpicked.
fn take(
    db: &Database,
    assets: &AssetManager,
    found: &FoundGames,
    candidates: Vec<DiscoveredGame>,
    look: Look,
    steam_types: impl Fn(&HashSet<u32>) -> HashMap<u32, String>,
) -> Result<Taken> {
    let new = still_new(db, candidates)?;
    let types = steam_types(&steam_ids(&new));
    let (games, others): (Vec<_>, Vec<_>) =
        new.into_iter().partition(|game| is_a_game(game, &types));
    let mut taken = Taken {
        added: 0,
        offered: others.len(),
    };
    match look {
        Look::Offer => {
            taken.offered += games.len();
            found.add(games, false);
        }
        Look::Add => taken.added = add(db, assets, games)?.len(),
    }
    found.add(others, true);
    Ok(taken)
}

/// The Steam app ids of `games`.
fn steam_ids(games: &[DiscoveredGame]) -> HashSet<u32> {
    games
        .iter()
        .filter(|game| game.source == STEAM_SOURCE)
        .filter_map(|game| game.source_id.as_deref()?.parse().ok())
        .collect()
}

/// Whether a candidate is a game a look may add: one of a launcher that
/// lists only games, or a Steam app whose type in `types` is a game.
fn is_a_game(game: &DiscoveredGame, types: &HashMap<u32, String>) -> bool {
    if game.source != STEAM_SOURCE {
        return true;
    }
    game.source_id
        .as_deref()
        .and_then(|id| id.parse().ok())
        .and_then(|id: u32| types.get(&id))
        .is_some_and(|kind| kind == STEAM_GAME_TYPE)
}

/// Adds the new games among `candidates` as discovery adds them: linked to
/// none, as only the player links a game of a PC, and as no change of the
/// player's, so a PC holds nothing of its own until one is played. Their
/// programs are not noted as offered, so a game a restore drops comes back
/// with the next look, while a removal notes its program and folder. Their
/// ids wait for the player's answer, and their artwork is read once they
/// are in.
pub(crate) fn add(
    db: &Database,
    assets: &AssetManager,
    candidates: Vec<DiscoveredGame>,
) -> Result<Vec<Game>> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let added = db.with_transaction(|conn| {
        let new = filter_new(candidates, &Known::load_in(conn)?);
        let added: Vec<Game> = super::create_in(conn, &new)?
            .into_iter()
            .map(|(game, _)| game)
            .collect();
        if !added.is_empty() {
            let mut waiting = added_ids_in(conn)?;
            waiting.extend(added.iter().map(|game| game.id.clone()));
            write_added_in(conn, &waiting)?;
        }
        Ok(added)
    })?;
    for game in &added {
        // Titles only, as a path may name the player.
        let launcher = game.launcher_source.as_deref().unwrap_or_default();
        info!(
            "the look for new games added {} from {launcher}",
            game.title
        );
        if let Err(error) = assets::scan_game_assets(db, assets, &game.id) {
            warn!("artwork scan failed for {}: {error}", game.title);
        }
    }
    Ok(added)
}

/// The candidates that are new: no install of the library's games, see
/// `Install`, not ignored, not shown or removed by program or folder, each
/// install once.
fn still_new(db: &Database, candidates: Vec<DiscoveredGame>) -> Result<Vec<DiscoveredGame>> {
    Ok(filter_new(candidates, &Known::load(db)?))
}

fn filter_new(candidates: Vec<DiscoveredGame>, known: &Known) -> Vec<DiscoveredGame> {
    let mut kept: Vec<Install> = Vec::new();
    candidates
        .into_iter()
        .filter(|game| {
            if game.already_added {
                return false;
            }
            let install = Install::of_candidate(game);
            let program = path_key(&game.executable_path);
            let marked = known.offered.contains(&program)
                || install
                    .folder()
                    .is_some_and(|folder| known.offered.contains(folder));
            let new = !marked
                && !known.ignored.contains(&program)
                && !known
                    .installs
                    .iter()
                    .chain(&kept)
                    .any(|other| other.is_one_with(&install));
            if new {
                kept.push(install);
            }
            new
        })
        .collect()
}

/// The ids of the added games that wait for an answer, oldest first. A
/// value that does not read holds none, which leaves the games as they are.
fn added_ids_in(conn: &Connection) -> Result<Vec<String>> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [FOUND_GAMES_ADDED_SETTING],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value
        .and_then(|value| serde_json::from_str(&value).ok())
        .unwrap_or_default())
}

fn write_added_in(conn: &Connection, ids: &[String]) -> Result<()> {
    let value =
        serde_json::to_string(ids).map_err(|error| VaultimeError::Invalid(error.to_string()))?;
    settings::put_setting(conn, FOUND_GAMES_ADDED_SETTING, &value)
}

/// What the window may show: the games looks offer that are still new, and
/// the games looks added that wait for an answer.
pub fn new_games(db: &Database, found: &FoundGames) -> Result<NewGames> {
    let games = offered_now(db, found)?;
    let unpicked = found.get().unpicked;
    Ok(NewGames {
        unpicked: games
            .iter()
            .filter(|game| unpicked.contains(&path_key(&game.executable_path)))
            .map(|game| game.executable_path.clone())
            .collect(),
        games,
        added: added_games(db)?,
    })
}

/// The games looks offer that are still new. The library may have changed
/// since, so they are checked again, and the ones no longer new are dropped
/// for good.
fn offered_now(db: &Database, found: &FoundGames) -> Result<Vec<DiscoveredGame>> {
    let pending = found.get().games;
    if pending.is_empty() {
        return Ok(Vec::new());
    }
    let games = filter_new(pending, &Known::load(db)?);
    found.keep(games.clone());
    // Marked as they are shown, against the library of that moment.
    super::mark_same_games(db, games)
}

/// The added games that wait for an answer and are still in the library,
/// each with what removing it takes along, in one read of the database, so
/// no write between them tells the window more or less than the rows hold.
fn added_games(db: &Database) -> Result<Vec<AddedGame>> {
    db.with_conn(added_games_in)
}

fn added_games_in(conn: &Connection) -> Result<Vec<AddedGame>> {
    let waiting: HashSet<String> = added_ids_in(conn)?.into_iter().collect();
    if waiting.is_empty() {
        return Ok(Vec::new());
    }
    let added: Vec<Game> = games::list_local_games_in(conn)?
        .into_iter()
        .filter(|game| waiting.contains(&game.id))
        .collect();
    let candidates = added
        .iter()
        .map(|game| DiscoveredGame {
            title: game.title.clone(),
            executable_path: game.executable_path.clone().unwrap_or_default(),
            install_folder: game.install_folder.clone(),
            source: game.launcher_source.clone().unwrap_or_default(),
            source_id: games::launcher_id(game),
            already_added: false,
            same_game: None,
        })
        .collect();
    // Against the library without the games that wait, so none marks itself
    // or another of them.
    let marked = super::mark_same_games_in(conn, candidates, &waiting)?;
    added
        .into_iter()
        .zip(marked)
        .map(|(game, candidate)| {
            let going = games::deleted_with(conn, &game.id)?;
            let linked = games::with_linked(conn, &game.id)?;
            Ok(AddedGame {
                sessions: sessions_of(conn, &going)?,
                installs_going: count(going.len() - 1),
                linked_elsewhere: count(linked.iter().filter(|id| !going.contains(id)).count()),
                same_game: candidate.same_game,
                title: candidate.title,
                executable_path: candidate.executable_path,
                source: candidate.source,
                game_id: game.id,
            })
        })
        .collect()
}

fn count(items: usize) -> i64 {
    i64::try_from(items).unwrap_or(i64::MAX)
}

/// How many sessions the games `ids` hold.
fn sessions_of(conn: &Connection, ids: &[String]) -> Result<i64> {
    let mut stmt = conn.prepare_cached("SELECT COUNT(*) FROM sessions WHERE game_id = ?1")?;
    let mut total = 0;
    for id in ids {
        total += stmt.query_row([id], |row| row.get::<_, i64>(0))?;
    }
    Ok(total)
}

/// Takes the games `answered` out of those that wait, with the ones gone
/// since, as after a removal or a restore.
pub fn keep_added(db: &Database, answered: &[String]) -> Result<()> {
    // No list of the library depends on it, so the revision stays.
    Database::live_writes(|| {
        db.with_transaction(|conn| {
            let here: HashSet<String> = games::list_local_games_in(conn)?
                .into_iter()
                .map(|game| game.id)
                .collect();
            let waiting: Vec<String> = added_ids_in(conn)?
                .into_iter()
                .filter(|id| here.contains(id) && !answered.contains(id))
                .collect();
            write_added_in(conn, &waiting)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::testing::Pc;
    use crate::db::models::CreateGame;

    /// A find of a launcher that lists only games.
    fn candidate(exe: &str, folder: &str) -> DiscoveredGame {
        DiscoveredGame {
            title: exe.into(),
            executable_path: exe.into(),
            install_folder: Some(folder.into()),
            source: "epic".into(),
            source_id: None,
            already_added: false,
            same_game: None,
        }
    }

    /// A find of Steam with the app id `id`.
    fn steam(exe: &str, folder: &str, id: u32) -> DiscoveredGame {
        DiscoveredGame {
            source: STEAM_SOURCE.into(),
            source_id: Some(id.to_string()),
            ..candidate(exe, folder)
        }
    }

    fn exes(games: &[DiscoveredGame]) -> Vec<&str> {
        games
            .iter()
            .map(|game| game.executable_path.as_str())
            .collect()
    }

    /// Runs one look over `candidates`, with a cache of artwork of its own
    /// and Steam's app cache naming every app a game, and returns how many
    /// games it added and offered.
    fn look(
        db: &Database,
        found: &FoundGames,
        candidates: Vec<DiscoveredGame>,
        look: Look,
    ) -> usize {
        let taken = take_with(db, found, candidates, look, &HashMap::new());
        taken.added + taken.offered
    }

    /// One look with Steam's app cache holding `types` and every other app
    /// a game but the one `MISSING` names, which it does not hold.
    fn take_with(
        db: &Database,
        found: &FoundGames,
        candidates: Vec<DiscoveredGame>,
        look: Look,
        types: &HashMap<u32, &str>,
    ) -> Taken {
        const MISSING: u32 = 4_000_000;
        let cache = crate::test_support::scratch("auto-look");
        let assets = AssetManager::new(cache.to_path_buf());
        let read = |ids: &HashSet<u32>| {
            ids.iter()
                .filter(|id| **id != MISSING)
                .map(|id| (*id, types.get(id).copied().unwrap_or("game").to_owned()))
                .collect()
        };
        take(db, &assets, found, candidates, look, read).unwrap()
    }

    fn waiting(db: &Database) -> Vec<String> {
        added_games(db)
            .unwrap()
            .into_iter()
            .map(|added| added.title)
            .collect()
    }

    fn library_game(db: &Database, exe: &str, folder: &str, launcher: &str) -> Game {
        games::create_game(
            db,
            &CreateGame {
                title: exe.into(),
                executable_path: Some(exe.into()),
                install_folder: Some(folder.into()),
                launcher_source: Some(launcher.into()),
            },
        )
        .unwrap()
    }

    #[test]
    fn keeps_only_what_the_player_has_not_seen() {
        let db = Database::open_in_memory().unwrap();
        library_game(&db, "/lib/a/a.exe", "/lib/a", "epic");
        library_game(&db, "/lib/b/b.exe", "/lib/b", "epic");
        ignored::ignore(&db, "/lib/c/c.exe", "C").unwrap();
        offered::remember(&db, &["/lib/d/d.exe".into(), "/lib/h".into()]).unwrap();
        let mut added = candidate("/lib/e/e.exe", "/lib/e");
        added.already_added = true;

        let new = filter_new(
            vec![
                candidate("/lib/a/a.exe", "/lib/a"),
                candidate("/lib/b/other.exe", "/lib/b"),
                candidate("/lib/c/c.exe", "/lib/c"),
                candidate("/lib/d/d.exe", "/lib/d"),
                added,
                candidate("/lib/f/f.exe", "/lib/f"),
                candidate("/lib/f/f.exe", "/elsewhere"),
                candidate("/lib/g/g.exe", "/lib/g"),
                // Shown or removed before, and its program changed since.
                candidate("/lib/h/h2.exe", "/lib/h"),
            ],
            &Known::load(&db).unwrap(),
        );

        assert_eq!(exes(&new), ["/lib/f/f.exe", "/lib/g/g.exe"]);
        assert_eq!(new[0].install_folder.as_deref(), Some("/lib/f"));
    }

    #[test]
    fn one_folder_gives_one_game() {
        let db = Database::open_in_memory().unwrap();
        // Seen running, so its folder is the program's own.
        library_game(
            &db,
            "/lib/hades/bin/hades.exe",
            "/lib/hades/bin",
            "folder_scan",
        );
        // A folder that holds more than this one game, as it was added by hand.
        library_game(&db, "/games/tool.exe", "/games", "folder_scan");
        let new = filter_new(
            vec![
                // Two launchers on one folder, each with its own program.
                steam("/lib/tunic/Tunic.exe", "/lib/tunic/", 553_420),
                candidate("/lib/tunic/start.exe", "/lib/tunic"),
                // A launcher with the root of the game seen running.
                candidate("/lib/hades/launch.exe", "/lib/hades"),
                candidate("/games/celeste/celeste.exe", "/games/celeste"),
            ],
            &Known::load(&db).unwrap(),
        );
        assert_eq!(
            exes(&new),
            ["/lib/tunic/Tunic.exe", "/games/celeste/celeste.exe"]
        );
    }

    #[test]
    fn import_skips_looked_folder() {
        let db = Database::open_in_memory().unwrap();
        let cache = crate::test_support::scratch("auto-import");
        let assets = AssetManager::new(cache.to_path_buf());
        // Discover listed it before the look added it from another launcher.
        let listed = vec![steam("/lib/tunic/Tunic.exe", "/lib/tunic", 553_420)];
        look(
            &db,
            &FoundGames::default(),
            vec![candidate("/lib/tunic/start.exe", "/lib/tunic")],
            Look::Add,
        );
        assert!(
            super::super::import(&db, &assets, &listed)
                .unwrap()
                .is_empty()
        );
        assert_eq!(games::list_local_games(&db).unwrap().len(), 1);
    }

    #[test]
    fn one_failing_launcher_keeps_the_others() {
        let failed = || Err(VaultimeError::Invalid("unreadable".into()));
        let found = || Ok(vec![candidate("/lib/a/a.exe", "/lib/a")]);

        assert_eq!(from_launchers(found(), found()).unwrap().len(), 2);
        assert_eq!(from_launchers(failed(), found()).unwrap().len(), 1);
        assert_eq!(from_launchers(found(), failed()).unwrap().len(), 1);
        assert!(from_launchers(failed(), failed()).is_err());
    }

    #[test]
    fn offers_each_game_once_and_follows_the_library() {
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        assert!(new_games(&db, &found).unwrap().games.is_empty());

        found.add(
            vec![
                candidate("/lib/a/a.exe", "/lib/a"),
                candidate("/lib/b/b.exe", "/lib/b"),
                candidate("/lib/c/c.exe", "/lib/c"),
            ],
            false,
        );
        // Meanwhile the player added one game and ignored another.
        library_game(&db, "/lib/a/a.exe", "/lib/a", "steam");
        ignored::ignore(&db, "/lib/b/b.exe", "B").unwrap();

        assert_eq!(
            exes(&new_games(&db, &found).unwrap().games),
            ["/lib/c/c.exe"]
        );

        // Shown once, never again, also not on the next start.
        offered::remember(&db, &["/lib/c/c.exe".into()]).unwrap();
        assert!(new_games(&db, &found).unwrap().games.is_empty());
        let next_start = still_new(
            &db,
            vec![
                candidate("/lib/c/c.exe", "/lib/c"),
                candidate("/lib/d/d.exe", "/lib/d"),
            ],
        )
        .unwrap();
        assert_eq!(exes(&next_start), ["/lib/d/d.exe"]);
    }

    #[test]
    fn an_offer_adds_nothing() {
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        let finds = vec![candidate("/lib/a/a.exe", "/lib/a")];
        assert_eq!(look(&db, &found, finds, Look::Offer), 1);
        assert!(games::list_local_games(&db).unwrap().is_empty());
        let new = new_games(&db, &found).unwrap();
        assert_eq!(exes(&new.games), ["/lib/a/a.exe"]);
        assert!(new.added.is_empty());
    }

    #[test]
    fn offers_while_takeover_holds() {
        let pc = Pc::new("desktop");
        assert_eq!(look_kind(&pc.db).unwrap(), Look::Offer);
        // A game the player picked makes the next look add.
        let game = library_game(&pc.db, "/lib/a/a.exe", "/lib/a", "epic");
        assert_eq!(look_kind(&pc.db).unwrap(), Look::Add);
        // Play recorded and removed ends the takeover, which no game brings back.
        pc.play(&game.id, 20);
        assert!(crate::library::delete_game(&pc.db, &pc.assets, &game.id).unwrap());
        assert!(games::list_local_games(&pc.db).unwrap().is_empty());
        assert_eq!(look_kind(&pc.db).unwrap(), Look::Add);
    }

    #[test]
    fn later_look_adds_finds() {
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        // A copy from another launcher, found before and never linked to.
        let steam_copy = db
            .with_conn(|conn| {
                games::create_game_in(
                    conn,
                    &CreateGame {
                        title: "Hades".into(),
                        executable_path: Some("/steam/hades/hades.exe".into()),
                        install_folder: Some("/steam/hades".into()),
                        launcher_source: Some("steam".into()),
                    },
                )
            })
            .unwrap();
        let gog = DiscoveredGame {
            title: "Hades".into(),
            source: "gog".into(),
            source_id: Some("1234".into()),
            ..candidate("/gog/hades/hades.exe", "/gog/hades")
        };
        ignored::ignore(&db, "/lib/c/c.exe", "C").unwrap();
        offered::remember(&db, &["/lib/d/d.exe".into()]).unwrap();
        let finds = vec![
            gog,
            candidate("/lib/c/c.exe", "/lib/c"),
            candidate("/lib/d/d.exe", "/lib/d"),
        ];

        assert_eq!(look(&db, &found, finds, Look::Add), 1);

        assert!(found.get().games.is_empty(), "nothing waits to be offered");
        let added = games::list_local_games(&db).unwrap();
        let added = added.iter().find(|game| game.id != steam_copy.id).unwrap();
        assert_eq!(games::launcher_id(added).as_deref(), Some("1234"));
        assert!(games::links(&db).unwrap().is_empty());
        assert!(!crate::backup::holds_own(&db).unwrap());
        assert!(
            offered::keys(&db).unwrap().len() == 1,
            "only what was shown"
        );
        let new = new_games(&db, &found).unwrap();
        assert!(new.games.is_empty());
        assert_eq!(new.added.len(), 1);
        assert_eq!(new.added[0].game_id, added.id);
        let same = new.added[0].same_game.as_ref().unwrap();
        assert_eq!(same.game_id, steam_copy.id);
    }

    #[test]
    fn steam_software_is_offered() {
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        let finds = vec![
            steam("/lib/tunic/Tunic.exe", "/lib/tunic", 553_420),
            steam("/lib/we/wallpaper32.exe", "/lib/we", 431_960),
            steam("/lib/pal/PalServer.exe", "/lib/pal", 2_394_010),
            // Missing from the cache, so its type does not read.
            steam("/lib/new/new.exe", "/lib/new", 4_000_000),
        ];
        let types = HashMap::from([(431_960, "application"), (2_394_010, "tool")]);

        let taken = take_with(&db, &found, finds, Look::Add, &types);

        assert_eq!(
            taken,
            Taken {
                added: 1,
                offered: 3
            }
        );
        assert_eq!(waiting(&db), ["/lib/tunic/Tunic.exe"]);
        let offer = new_games(&db, &found).unwrap();
        let software = [
            "/lib/we/wallpaper32.exe",
            "/lib/pal/PalServer.exe",
            "/lib/new/new.exe",
        ];
        assert_eq!(exes(&offer.games), software);
        assert_eq!(offer.unpicked, software);
    }

    #[test]
    fn an_offer_leaves_software_unpicked() {
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        let finds = vec![
            steam("/lib/tunic/Tunic.exe", "/lib/tunic", 553_420),
            steam("/lib/we/wallpaper32.exe", "/lib/we", 431_960),
        ];
        let types = HashMap::from([(431_960, "application")]);
        take_with(&db, &found, finds, Look::Offer, &types);
        let offer = new_games(&db, &found).unwrap();
        assert_eq!(offer.games.len(), 2);
        assert_eq!(offer.unpicked, ["/lib/we/wallpaper32.exe"]);
    }

    #[test]
    fn a_look_adds_a_game_once() {
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        let finds = || vec![candidate("/lib/a/a.exe", "/lib/a")];
        assert_eq!(look(&db, &found, finds(), Look::Add), 1);
        assert_eq!(look(&db, &found, finds(), Look::Add), 0);
        assert_eq!(games::list_local_games(&db).unwrap().len(), 1);
        assert_eq!(waiting(&db), ["/lib/a/a.exe"]);
    }

    #[test]
    fn counts_as_where_it_counts_now() {
        let db = Database::open_in_memory().unwrap();
        let added = library_game(&db, "/gog/hades/hades.exe", "/gog/hades", "gog");
        let same = library_game(&db, "/steam/hades/hades.exe", "/steam/hades", "steam");
        // Since the list was read, the player made the match count as another install.
        let other = library_game(&db, "/epic/hades/hades.exe", "/epic/hades", "epic");
        crate::library::link_game(&db, &same.id, Some(&other.id)).unwrap();

        crate::library::link_game_to_shown(&db, &added.id, &same.id).unwrap();

        assert_eq!(games::links(&db).unwrap().get(&added.id), Some(&other.id));
    }

    #[test]
    fn added_games_wait_for_an_answer() {
        let db = Database::open_in_memory().unwrap();
        let finds = vec![
            candidate("/lib/a/a.exe", "/lib/a"),
            candidate("/lib/b/b.exe", "/lib/b"),
            candidate("/lib/c/c.exe", "/lib/c"),
        ];
        look(&db, &FoundGames::default(), finds, Look::Add);
        // A quit from the tray loses what the first run held in memory.
        let after_restart = FoundGames::default();
        let new = new_games(&db, &after_restart).unwrap();
        assert_eq!(new.added.len(), 3);

        keep_added(&db, std::slice::from_ref(&new.added[0].game_id)).unwrap();
        games::delete_game(&db, &new.added[1].game_id).unwrap();
        assert_eq!(waiting(&db), ["/lib/c/c.exe"]);
        keep_added(&db, &[]).unwrap();
        let left = db.with_conn(added_ids_in).unwrap();
        assert_eq!(left, [new.added[2].game_id.clone()], "the removed one goes");
    }

    #[test]
    fn added_games_say_what_goes() {
        let pc = Pc::new("desktop");
        look(
            &pc.db,
            &FoundGames::default(),
            vec![candidate("/lib/a/a.exe", "/lib/a")],
            Look::Add,
        );
        let id = added_games(&pc.db).unwrap()[0].game_id.clone();
        assert_eq!(added_games(&pc.db).unwrap()[0].sessions, 0);
        // Another install the player linked to it, with play of its own.
        let other = library_game(&pc.db, "/gog/a/a.exe", "/gog/a", "gog");
        crate::library::link_game(&pc.db, &other.id, Some(&id)).unwrap();
        pc.play(&other.id, 20);
        pc.play(&id, 30);

        let added = &added_games(&pc.db).unwrap()[0];
        assert_eq!((added.sessions, added.installs_going), (2, 1));
        assert_eq!(added.linked_elsewhere, 0);
    }

    #[test]
    fn a_removed_game_stays_out() {
        let pc = Pc::new("desktop");
        let found = FoundGames::default();
        let finds = || {
            vec![
                candidate("/lib/a/a.exe", "/lib/a"),
                candidate("/lib/b/b.exe", "/lib/b"),
            ]
        };
        look(&pc.db, &found, finds(), Look::Add);
        let added = added_games(&pc.db).unwrap();
        let (played, unplayed) = (&added[0].game_id, &added[1].game_id);
        assert!(!crate::backup::holds_own(&pc.db).unwrap());

        // Unplayed, it goes without a trace of the player's.
        assert!(crate::library::delete_game(&pc.db, &pc.assets, unplayed).unwrap());
        let changed = |pc: &Pc| {
            pc.db
                .with_conn(|conn| settings::player_changed_on(conn, "desktop"))
                .unwrap()
        };
        assert!(!changed(&pc));

        let session = pc.play(played, 20);
        assert!(crate::library::delete_game(&pc.db, &pc.assets, played).unwrap());
        assert!(
            pc.db
                .with_conn(|conn| ledger::removed_here(conn, &session))
                .unwrap()
        );
        assert!(changed(&pc));
        // Neither comes back with the next look.
        assert_eq!(look(&pc.db, &found, finds(), Look::Add), 0);
        assert!(games::list_local_games(&pc.db).unwrap().is_empty());
    }

    #[test]
    fn steam_tools_stay_out() {
        let db = Database::open_in_memory().unwrap();
        let library = crate::test_support::scratch("auto-steam");
        let steamapps = library.join("steamapps");
        let program = if cfg!(windows) {
            "Tunic.exe"
        } else {
            "Tunic.x86_64"
        };
        for (id, name, folder) in [
            ("553420", "TUNIC", "Tunic"),
            (
                "228980",
                "Steamworks Common Redistributables",
                "Steamworks Shared",
            ),
        ] {
            let folder = steamapps.join("common").join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(program), b"MZ").unwrap();
            let manifest = format!(
                "\"AppState\"\n{{\n\"appid\" \"{id}\"\n\"name\" \"{name}\"\n\"installdir\" \"{}\"\n}}\n",
                folder.file_name().unwrap().to_string_lossy()
            );
            std::fs::write(steamapps.join(format!("appmanifest_{id}.acf")), manifest).unwrap();
        }
        let finds = super::super::steam::games_in(&[steamapps], &HashSet::new());

        assert_eq!(look(&db, &FoundGames::default(), finds, Look::Add), 1);
        assert_eq!(waiting(&db), ["TUNIC"]);
    }

    #[test]
    fn is_on_unless_turned_off() {
        let db = Database::open_in_memory().unwrap();
        assert!(enabled(&db));
        settings::set_setting(&db, AUTO_DISCOVER_SETTING, "false").unwrap();
        assert!(!enabled(&db));
        settings::set_setting(&db, AUTO_DISCOVER_SETTING, "true").unwrap();
        assert!(enabled(&db));
    }
}
