// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Game discovery through folder scans, the Steam library and the data of
//! other launchers.

#[cfg(windows)]
pub mod amazon;
mod appinfo;
pub mod auto;
#[cfg(windows)]
mod battlenet;
pub(crate) mod bundle;
#[cfg(windows)]
pub mod ea;
pub mod epic;
mod fuel;
pub mod gog;
pub mod heroic;
pub mod itch;
#[cfg(target_os = "linux")]
pub mod lutris;
pub mod metadata;
pub(crate) mod moved;
#[cfg(windows)]
mod protobuf;
#[cfg(windows)]
pub mod registry;
pub mod scanner;
pub mod steam;
pub mod steam_screenshots;
#[cfg(windows)]
mod ubisoft;
mod vdf;
#[cfg(windows)]
pub mod wargaming;
#[cfg(windows)]
pub mod xbox;
#[cfg(windows)]
mod xml;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use log::warn;
use serde::{Deserialize, Serialize};

use crate::assets::{self, AssetManager};
use crate::constants::{
    EXECUTABLE_SCAN_DEPTH, FOLDER_MATCH_LAUNCHERS, LAUNCHER_IDS_BACKFILL_SETTING,
    LAUNCHER_IDS_BACKFILL_VERSION, PROGRAM_LOOKUP_THREADS_MAX, SEEN_RUNNING_MIN,
    SHIPPING_BONUS_BYTES, STEAM_SOURCE, TITLE_MATCH_BONUS_BYTES, TITLE_WORD_MIN_CHARS,
    TOP_LEVEL_BONUS_BYTES,
};
use crate::db::connection::Database;
use crate::db::models::{CreateGame, Game};
use crate::db::repo::offered::{self, LauncherGame, MarkSet};
use crate::db::repo::{games, seen, settings};
use crate::error::Result;
use crate::paths::{folder_key, path_key};
use crate::platform::process::below_a_root;

/// A program from the game folders that ran in front long enough, as a
/// candidate Discover offers, with how long it had the foreground.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct SeenGame {
    #[serde(flatten)]
    pub candidate: DiscoveredGame,
    pub front_seconds: i64,
}

/// The programs seen running that Discover offers, the last seen first. One
/// that became a game of the library, is gone from a game folder that is
/// there, or no longer may be offered is forgotten.
pub fn seen_games(db: &Database) -> Result<Vec<SeenGame>> {
    seen_games_under(db, &scanner::default_scan_paths(), &scanner::app_folders())
}

/// `seen_games` with the game folders that are there now and the app
/// folders of a Mac. A program missing from one of them is gone, one outside
/// them waits for its drive.
fn seen_games_under(
    db: &Database,
    folders: &[String],
    app_folders: &[PathBuf],
) -> Result<Vec<SeenGame>> {
    let folders: Vec<String> = folders.iter().map(|folder| path_key(folder)).collect();
    let existing = library_executables(db)?;
    let min = i64::try_from(SEEN_RUNNING_MIN.as_secs()).unwrap_or(i64::MAX);
    let mut candidates = Vec::new();
    let mut front = Vec::new();
    for program in seen::list(db, min)? {
        let path = Path::new(&program.path);
        let candidate = DiscoveredGame::new(
            &existing,
            program.title,
            path,
            path.parent()
                .map(|parent| parent.to_string_lossy().into_owned()),
            "folder_scan",
            None,
        );
        let offered = scanner::may_offer(path, app_folders);
        if offered && !candidate.already_added && path.is_file() {
            candidates.push(candidate);
            front.push(program.front_seconds);
            continue;
        }
        let key = path_key(&program.path);
        let drive_there = folders
            .iter()
            .any(|folder| Path::new(&key).starts_with(folder));
        if !offered || candidate.already_added || drive_there {
            seen::forget(db, &program.path)?;
        }
    }
    // One install with a library game is a game of the library too.
    let mut offered = Vec::new();
    for (candidate, front_seconds) in mark_same_games(db, candidates)?.into_iter().zip(front) {
        if candidate.already_added {
            seen::forget(db, &candidate.executable_path)?;
        } else {
            offered.push(SeenGame {
                candidate,
                front_seconds,
            });
        }
    }
    Ok(offered)
}

/// A game candidate found during discovery. The user picks which ones to import.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct DiscoveredGame {
    pub title: String,
    pub executable_path: String,
    /// Install folder, either reported by the launcher or the executable's parent.
    pub install_folder: Option<String>,
    /// Where the candidate came from, a launcher such as `steam`, or `folder_scan`.
    pub source: String,
    /// Launcher app id, for example the Steam app id.
    pub source_id: Option<String>,
    /// True when the library already has a game with this executable or
    /// with this install folder.
    pub already_added: bool,
    /// The library game this is most likely another install of, through
    /// another launcher. Adding it links it to that game, unless the player
    /// keeps them apart and clears this.
    #[serde(default)]
    pub same_game: Option<SameGame>,
}

impl DiscoveredGame {
    /// A candidate whose program was found at `program`, marked as added when
    /// `existing`, the path keys of the library's programs, holds it.
    pub(crate) fn new(
        existing: &HashSet<String>,
        title: String,
        program: &Path,
        install_folder: Option<String>,
        source: &str,
        source_id: Option<String>,
    ) -> Self {
        let executable_path = program.to_string_lossy().into_owned();
        Self {
            title,
            already_added: existing.contains(&path_key(&executable_path)),
            executable_path,
            install_folder,
            source: source.to_owned(),
            source_id,
            same_game: None,
        }
    }
}

/// A library game a candidate seems to be another install of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct SameGame {
    /// The game the library shows, which the candidate would count as.
    pub game_id: String,
    pub title: String,
    /// The launcher of the install that matched.
    pub launcher_source: Option<String>,
}

/// Whether a launcher lists a game of `source`, so the folder it names is
/// the one the launcher names for that game. A scan's find, a program seen
/// running and a game the player added, which has no launcher or an empty
/// one as a candidate made of it, name only where their program lies.
pub(crate) fn listed_by_launcher(source: Option<&str>) -> bool {
    source.is_some_and(|source| !source.is_empty() && source != "folder_scan")
}

/// Whether `folder` is the game's own, as its launcher `source` gives every
/// game a folder of its own, so any program in it is part of the game. A
/// whole drive is no game's own folder.
pub(crate) fn own_folder(folder: &str, source: Option<&str>) -> bool {
    below_a_root(folder) && source.is_some_and(|source| FOLDER_MATCH_LAUNCHERS.contains(&source))
}

/// An install as the rule of one install compares it: its program and its
/// install folder as path keys, and the id its launcher gives the game.
/// Two are one install where their programs are one, where one's folder is
/// a game's own, see `own_folder`, and the other names that folder or a
/// program in it, or where launchers list both with one folder, as a
/// launcher's game whose program an update changed keeps its folder, unless
/// one launcher gives the two different ids. The folder of a scan's find, a
/// program seen running or a game the player added is only where its
/// program lies and may hold other games. So two launchers that name one
/// folder, or a launcher that names the root of a game seen running, give
/// one game, while two programs a scan found in one folder give two, and so
/// do two games Lutris names in `/usr/games`.
pub(crate) struct Install {
    /// The program that runs, so the one inside for a Mac's app bundle, as
    /// the player may have picked the bundle and a launcher names either.
    program: Option<String>,
    folder: Option<String>,
    /// Whether a program in `folder` is part of this install.
    holds: bool,
    /// Whether a launcher lists it, so its folder is the one the launcher
    /// names for the game.
    listed: bool,
    /// The launcher that lists it, with the id it gives the game.
    launcher: Option<String>,
    id: Option<String>,
}

impl Install {
    pub(crate) fn of_game(game: &Game) -> Self {
        Self::new(
            game.executable_path.as_deref(),
            game.install_folder.as_deref(),
            game.launcher_source.as_deref(),
            games::launcher_id(game).as_deref(),
        )
    }

    pub(crate) fn of_candidate(candidate: &DiscoveredGame) -> Self {
        Self::new(
            Some(&candidate.executable_path),
            candidate.install_folder.as_deref(),
            Some(&candidate.source),
            candidate.source_id.as_deref(),
        )
    }

    fn new(
        program: Option<&str>,
        folder: Option<&str>,
        source: Option<&str>,
        id: Option<&str>,
    ) -> Self {
        fn named(text: Option<&str>) -> Option<&str> {
            text.map(str::trim).filter(|text| !text.is_empty())
        }
        let folder_text = named(folder);
        // A game the player added has no launcher, or an empty one as a
        // candidate made of it.
        let listed = listed_by_launcher(source);
        Self {
            program: named(program).map(|path| path_key(&bundle::runs_for(path))),
            folder: folder_text.map(folder_key).filter(|key| !key.is_empty()),
            holds: folder_text.is_some_and(|folder| own_folder(folder, source)),
            listed,
            launcher: named(source).filter(|_| listed).map(str::to_owned),
            id: named(id).filter(|_| listed).map(str::to_owned),
        }
    }

    /// Its folder where the folder tells the game, so a mark of it keeps the
    /// game out of the look: one of its own, or the folder a launcher names
    /// for a game it gives no id, which an update that changes the program
    /// keeps. Any other may hold other games, which its id tells apart.
    fn marked_folder(&self) -> Option<&str> {
        self.folder
            .as_deref()
            .filter(|_| self.listed && (self.holds || self.id.is_none()))
    }

    /// Its launcher with the id it gives the game.
    fn launcher_game(&self) -> Option<LauncherGame> {
        Some((self.launcher.clone()?, self.id.clone()?))
    }

    /// What marks it as shown or removed: the path keys of its program and
    /// of its folder where that tells the game, and its launcher id.
    pub(crate) fn marks(&self) -> (Vec<String>, Option<LauncherGame>) {
        let paths = self
            .program
            .iter()
            .map(String::as_str)
            .chain(self.marked_folder())
            .map(str::to_owned)
            .collect();
        (paths, self.launcher_game())
    }

    /// Whether `marks` name this install: its program, its launcher id, or
    /// the folder a launcher names for it. A mark written since launcher ids
    /// names a folder only where that tells the game, see `marks`, while one
    /// written before named the folder of every game a launcher listed and
    /// no id, so it may stand for this very game under a program an update
    /// changed since, and still counts.
    pub(crate) fn marked_in(&self, marks: &MarkSet) -> bool {
        let folder = self.folder.as_deref().filter(|_| self.listed);
        self.program
            .iter()
            .map(String::as_str)
            .chain(folder)
            .any(|path| marks.paths.contains(path))
            || self
                .launcher_game()
                .is_some_and(|id| marks.ids.contains(&id))
    }

    /// Whether one launcher gives this and `other` ids, and different ones,
    /// so they are two games whatever folder it names for them.
    fn told_apart_from(&self, other: &Self) -> bool {
        self.launcher.is_some()
            && self.launcher == other.launcher
            && self.id.is_some()
            && other.id.is_some()
            && self.id != other.id
    }

    /// Whether the program with the path key `program` is part of this
    /// install: its program, or one in its folder where that is the game's
    /// own.
    pub(crate) fn covers(&self, program: &str) -> bool {
        self.program.as_deref() == Some(program)
            || self.holds_program_of(&Self {
                program: Some(program.to_owned()),
                folder: None,
                holds: false,
                listed: false,
                launcher: None,
                id: None,
            })
    }

    /// Whether this and `other` are one install.
    pub(crate) fn is_one_with(&self, other: &Self) -> bool {
        let same = |a: &Option<String>, b: &Option<String>| a.is_some() && a == b;
        let folder_names_game = self.holds
            || other.holds
            || (self.listed && other.listed && !self.told_apart_from(other));
        same(&self.program, &other.program)
            || (folder_names_game && same(&self.folder, &other.folder))
            || self.holds_program_of(other)
            || other.holds_program_of(self)
    }

    fn holds_program_of(&self, other: &Self) -> bool {
        let (true, Some(folder), Some(program)) = (self.holds, &self.folder, &other.program) else {
            return false;
        };
        program
            .strip_prefix(folder.as_str())
            .is_some_and(|rest| rest.starts_with(['/', '\\']))
    }
}

/// Marks each new candidate as another install of the library game that its
/// launcher gives the same id, or else of the only one from another launcher
/// that has its title. Kept conservative: a
/// title that a game from the candidate's own launcher has too, that fits
/// two games, or a candidate inside the matched game's install folder, marks
/// nothing. A candidate that is one install with a library game, see
/// `Install`, counts as added, like a game whose launcher put in a new
/// program.
pub fn mark_same_games(db: &Database, found: Vec<DiscoveredGame>) -> Result<Vec<DiscoveredGame>> {
    db.with_conn(|conn| mark_same_games_in(conn, found, &HashSet::new()))
}

/// `mark_same_games` on `conn`, as in a read of the caller, against the
/// library without the games `left_out`.
pub(crate) fn mark_same_games_in(
    conn: &rusqlite::Connection,
    mut found: Vec<DiscoveredGame>,
    left_out: &HashSet<String>,
) -> Result<Vec<DiscoveredGame>> {
    let library: Vec<Game> = games::list_local_games_in(conn)?
        .into_iter()
        .filter(|game| !left_out.contains(&game.id))
        .collect();
    let links = games::links_in(conn)?;
    let installs: Vec<Install> = library.iter().map(Install::of_game).collect();
    for candidate in &mut found {
        let install = Install::of_candidate(candidate);
        if installs.iter().any(|other| other.is_one_with(&install)) {
            candidate.already_added = true;
        }
    }
    let mut by_id: HashMap<LauncherGame, Vec<&Game>> = HashMap::new();
    for (game, install) in library.iter().zip(&installs) {
        if let Some(id) = install.launcher_game() {
            by_id.entry(id).or_default().push(game);
        }
    }
    let mut by_title: HashMap<String, Vec<&Game>> = HashMap::new();
    // A stand-in's title says only that its row was missing.
    for game in library.iter().filter(|game| !games::is_stand_in(game)) {
        let key = normalize(&game.title);
        if !key.is_empty() {
            by_title.entry(key).or_default().push(game);
        }
    }
    for candidate in found
        .iter_mut()
        .filter(|candidate| !candidate.already_added)
    {
        candidate.same_game = None;
        let by_its_id = Install::of_candidate(candidate)
            .launcher_game()
            .and_then(|id| by_id.get(&id));
        let Some(matches) = by_its_id.or_else(|| by_title.get(&normalize(&candidate.title))) else {
            continue;
        };
        let same_launcher = matches
            .iter()
            .any(|game| game.launcher_source.as_deref() == Some(candidate.source.as_str()));
        if by_its_id.is_none()
            && (same_launcher || matches.iter().any(|game| holds(game, candidate)))
        {
            continue;
        }
        let mut shown = matches
            .iter()
            .map(|game| links.get(&game.id).unwrap_or(&game.id));
        let Some(shown_id) = shown.next() else {
            continue;
        };
        if shown.any(|other| other != shown_id) {
            continue;
        }
        let Some(shown_game) = library.iter().find(|game| game.id == *shown_id) else {
            continue;
        };
        // The install shown when it matched, so the launcher named is its own.
        let install = matches
            .iter()
            .find(|game| game.id == shown_game.id)
            .unwrap_or(&matches[0]);
        candidate.same_game = Some(SameGame {
            game_id: shown_game.id.clone(),
            title: shown_game.title.clone(),
            launcher_source: install.launcher_source.clone(),
        });
    }
    Ok(found)
}

/// Whether a candidate lies in a library game's install folder, which makes
/// it part of that install rather than another one.
fn holds(game: &Game, candidate: &DiscoveredGame) -> bool {
    let Some(folder) = game.install_folder.as_deref().map(path_key) else {
        return false;
    };
    let folder = Path::new(&folder);
    Path::new(&path_key(&candidate.executable_path)).starts_with(folder)
        || candidate
            .install_folder
            .as_deref()
            .is_some_and(|other| Path::new(&path_key(other)) == folder)
}

/// The candidates without programs the player said are no game.
pub fn without_ignored(db: &Database, games: Vec<DiscoveredGame>) -> Result<Vec<DiscoveredGame>> {
    let ignored = crate::db::repo::ignored::keys(db)?;
    if ignored.is_empty() {
        return Ok(games);
    }
    Ok(games
        .into_iter()
        .filter(|game| !ignored.contains(&path_key(&game.executable_path)))
        .collect())
}

/// What a scan offers: the candidates without programs the player ignored,
/// marked where they seem to be another install of a library game.
pub fn offer(db: &Database, found: Vec<DiscoveredGame>) -> Result<Vec<DiscoveredGame>> {
    mark_same_games(db, without_ignored(db, found)?)
}

/// What a scan of the launchers offers, see `offer`. The library learns from
/// it first, see `learn_from_launchers`.
pub fn offer_launcher_games(
    db: &Database,
    found: Vec<DiscoveredGame>,
) -> Result<Vec<DiscoveredGame>> {
    learn_from_launchers(db, &found);
    offer(db, found)
}

/// Remembers that a list showed `games`, which the look for new games then
/// offers no more and adds only once one of them runs, by the marks of
/// each, see `Install::marks`, but none of games already in the library.
/// Returns how many marks are new.
pub fn remember_shown(db: &Database, games: &[DiscoveredGame]) -> Result<usize> {
    let mut paths = Vec::new();
    let mut ids = Vec::new();
    for game in games.iter().filter(|game| !game.already_added) {
        let (keys, id) = Install::of_candidate(game).marks();
        paths.extend(keys);
        ids.extend(id);
    }
    db.with_transaction(|conn| offered::remember_in(conn, &paths, &ids))
}

/// Takes over what a scan of the launchers tells of games in the library:
/// their launcher ids, and then, by those, where a game lies that its
/// launcher moved. A failure here must not fail the scan.
fn learn_from_launchers(db: &Database, found: &[DiscoveredGame]) {
    if let Err(error) = remember_launcher_ids(db, found) {
        warn!("launcher ids not stored: {error}");
    }
    if let Err(error) = moved::follow_launchers(db, found) {
        warn!("moved games not followed: {error}");
    }
}

/// Adds the picked candidates to the library, each with its launcher id and
/// artwork. One marked as another install of a library game counts as that
/// game. Candidates already added are skipped.
pub fn import(
    db: &Database,
    asset_manager: &AssetManager,
    picked: &[DiscoveredGame],
) -> Result<Vec<Game>> {
    // A folder find, like a program seen running, may be a launcher's game
    // the player left out before, which the launcher knows better.
    let folder_finds = picked
        .iter()
        .any(|candidate| candidate.source == "folder_scan" && !candidate.already_added);
    let launchers = if folder_finds {
        discover_launcher_games(db)?
    } else {
        Vec::new()
    };
    import_with(db, asset_manager, picked, &launchers)
}

fn import_with(
    db: &Database,
    asset_manager: &AssetManager,
    picked: &[DiscoveredGame],
    launchers: &[DiscoveredGame],
) -> Result<Vec<Game>> {
    let candidates: Vec<DiscoveredGame> = picked
        .iter()
        .filter(|candidate| !candidate.already_added)
        .map(|found| {
            let key = path_key(&found.executable_path);
            let known = launchers
                .iter()
                .filter(|_| found.source == "folder_scan")
                .find(|game| path_key(&game.executable_path) == key);
            known.map_or_else(
                || found.clone(),
                |game| DiscoveredGame {
                    same_game: found.same_game.clone(),
                    ..game.clone()
                },
            )
        })
        .collect();
    let created = db.with_transaction(|conn| create_in(conn, &candidates))?;
    for (game, _) in &created {
        // Its own cover too, so it looks right should it be unlinked.
        if let Err(error) = assets::scan_game_assets(db, asset_manager, &game.id) {
            warn!("artwork scan failed for {}: {error}", game.title);
        }
    }
    // Every link in one change, the rows worked out once. A link refused
    // writes nothing, so the others still go in.
    let links = db.with_transaction(|conn| {
        let mut linked = false;
        for (game, candidate) in &created {
            let Some(same) = &candidate.same_game else {
                continue;
            };
            // The game may count as another one by now, which is then the one.
            let shown = games::shown_id(conn, &same.game_id)?;
            match games::relink(conn, &game.id, Some(&shown)) {
                Ok(()) => linked = true,
                Err(crate::error::VaultimeError::Invalid(why)) => {
                    warn!("{} not linked to {}: {why}", game.title, same.title);
                }
                Err(error) => return Err(error),
            }
        }
        if linked {
            crate::db::repo::choices::show_all(conn)?;
        }
        Ok(())
    });
    if let Err(error) = links {
        warn!("the games found were added without their links: {error}");
    }
    Ok(created.into_iter().map(|(game, _)| game).collect())
}

/// Adds each candidate that is no install of a game of this PC, see
/// `Install`, the first of two that are one install, with its launcher id,
/// as found rather than made by the player. Returns each game with the
/// candidate it came from. The library is read in the caller's transaction,
/// as what the page knew may be old, as after a double click, and the look
/// for new games may add games too.
pub(crate) fn create_in<'a>(
    conn: &rusqlite::Connection,
    candidates: &'a [DiscoveredGame],
) -> Result<Vec<(Game, &'a DiscoveredGame)>> {
    let mut installs: Vec<Install> = games::list_local_games_in(conn)?
        .iter()
        .map(Install::of_game)
        .collect();
    let mut created = Vec::new();
    for candidate in candidates {
        let install = Install::of_candidate(candidate);
        if installs.iter().any(|other| other.is_one_with(&install)) {
            continue;
        }
        installs.push(install);
        let input = CreateGame {
            title: candidate.title.clone(),
            executable_path: Some(candidate.executable_path.clone()),
            install_folder: candidate.install_folder.clone(),
            launcher_source: Some(candidate.source.clone()),
        };
        let mut game = games::create_game_in(conn, &input)?;
        if let Some(launcher_id) = candidate.source_id.as_deref().filter(|id| !id.is_empty()) {
            game = games::set_launcher_id_in(conn, &game.id, launcher_id)?;
        }
        created.push((game, candidate));
    }
    Ok(created)
}

/// Games from every launcher other than Steam whose data exists here.
pub fn discover_launcher_games(db: &Database) -> Result<Vec<DiscoveredGame>> {
    let existing = library_executables(db)?;
    let mut games = epic::discover(&existing);
    games.extend(gog::discover(&existing));
    games.extend(heroic::discover(&existing));
    games.extend(itch::discover(&existing));
    #[cfg(windows)]
    {
        games.extend(registry::discover(&existing));
        games.extend(xbox::discover(&existing));
        games.extend(ea::discover(&existing));
        games.extend(amazon::discover(&existing));
        games.extend(wargaming::discover(&existing));
    }
    #[cfg(target_os = "linux")]
    games.extend(lutris::discover(&existing));
    games.retain(runnable);
    Ok(games)
}

/// Whether a launcher's candidate can run. Epic and Heroic keep games listed
/// after their files are gone, and Lutris may name a program by a relative
/// or cut path. Other launchers' programs are left as they are, as one in
/// `WindowsApps` may refuse even a look.
fn runnable(game: &DiscoveredGame) -> bool {
    let program = Path::new(&game.executable_path);
    !matches!(game.source.as_str(), "epic" | "heroic" | "lutris")
        || (program.is_absolute() && program.is_file())
}

/// Stores the launcher ids that `found` knows for games in the library that
/// came from the same launcher. A game in a folder of its own, see
/// `own_folder`, learns one while it has none, matched by program or
/// install folder. Any other game goes by its program alone, as other games
/// may share its folder, and takes its program's id also over one it has,
/// which a match by folder before may have taken from another game there.
/// Returns how many games got one.
pub fn remember_launcher_ids(db: &Database, found: &[DiscoveredGame]) -> Result<usize> {
    let mut learning: HashMap<(String, String), Game> = HashMap::new();
    for game in games::list_local_games(db)? {
        let Some(source) = game.launcher_source.clone() else {
            continue;
        };
        let own = game
            .install_folder
            .as_deref()
            .is_some_and(|folder| own_folder(folder.trim(), Some(&source)));
        if own && games::launcher_id(&game).is_some() {
            continue;
        }
        let folder = game.install_folder.as_ref().filter(|_| own);
        for path in [game.executable_path.as_ref(), folder]
            .into_iter()
            .flatten()
        {
            learning.insert((source.clone(), path_key(path)), game.clone());
        }
    }
    let mut matched = HashSet::new();
    let mut stored = 0;
    for discovered in found {
        let Some(id) = discovered.source_id.as_deref().filter(|id| !id.is_empty()) else {
            continue;
        };
        let paths = [
            Some(&discovered.executable_path),
            discovered.install_folder.as_ref(),
        ];
        let game = paths
            .into_iter()
            .flatten()
            .find_map(|path| learning.get(&(discovered.source.clone(), path_key(path))));
        // The first find of a game names it, as a launcher may list one
        // program twice.
        if let Some(game) = game
            && matched.insert(game.id.clone())
            && games::launcher_id(game).as_deref() != Some(id)
        {
            games::set_launcher_id(db, &game.id, id)?;
            stored += 1;
        }
    }
    Ok(stored)
}

/// Reads the launcher ids of games imported before Vaultime kept them, and
/// corrects those of games in folders other games may share, see
/// `relearn_launcher_ids`, once. Steam games find theirs through Steam's
/// manifests, the rest through the launchers' own records. Returns how many
/// games got one.
pub fn backfill_launcher_ids(db: &Database) -> Result<usize> {
    if settings::get_setting(db, LAUNCHER_IDS_BACKFILL_SETTING)?.as_deref()
        == Some(LAUNCHER_IDS_BACKFILL_VERSION)
    {
        return Ok(0);
    }
    let mut stored = 0;
    for game in games::list_local_games(db)? {
        if game.launcher_source.as_deref() != Some(STEAM_SOURCE)
            || games::launcher_id(&game).is_some()
        {
            continue;
        }
        if let Some(app_id) = game
            .install_folder
            .as_deref()
            .and_then(|folder| steam::app_id_for_install_folder(Path::new(folder)))
        {
            games::set_launcher_id(db, &game.id, &app_id)?;
            stored += 1;
        }
    }
    stored += relearn_launcher_ids(db, &discover_launcher_games(db)?)?;
    settings::set_setting(
        db,
        LAUNCHER_IDS_BACKFILL_SETTING,
        LAUNCHER_IDS_BACKFILL_VERSION,
    )?;
    Ok(stored)
}

/// Learns the launcher ids `found` knows, see `remember_launcher_ids`,
/// after dropping those it does not confirm of games in a folder that is not
/// their own. Earlier versions also matched such a game by its folder, so it
/// may hold the id of another game there, or of the find of its own program
/// before an update, which would tell it apart from its own launcher's find
/// and count it twice. Without an id the folder holds it together with that
/// find, and a find of its program teaches its id again. A game whose
/// launcher lists nothing in `found` keeps its id, as nothing was read to
/// confirm it. Returns how many games got one.
fn relearn_launcher_ids(db: &Database, found: &[DiscoveredGame]) -> Result<usize> {
    let read: HashSet<&str> = found.iter().map(|game| game.source.as_str()).collect();
    let confirmed: HashSet<(&str, String)> = found
        .iter()
        .filter(|game| game.source_id.as_deref().is_some_and(|id| !id.is_empty()))
        .map(|game| (game.source.as_str(), path_key(&game.executable_path)))
        .collect();
    let mut dropped = 0;
    for game in games::list_local_games(db)? {
        let (Some(source), Some(folder)) = (
            game.launcher_source.as_deref(),
            game.install_folder.as_deref().map(str::trim),
        ) else {
            continue;
        };
        let checked = read.contains(source)
            && !folder.is_empty()
            && !own_folder(folder, Some(source))
            && games::launcher_id(&game).is_some();
        let program = game.executable_path.as_deref().map(path_key);
        if checked && !program.is_some_and(|program| confirmed.contains(&(source, program))) {
            games::clear_launcher_id(db, &game.id)?;
            dropped += 1;
        }
    }
    if dropped > 0 {
        log::info!("dropped the launcher ids of {dropped} games no program of theirs confirms");
    }
    remember_launcher_ids(db, found)
}

/// Runs `look_up` for every item on a few threads, as finding the program of
/// a game mostly waits on the disk. The results keep the order of `items`.
pub(crate) fn look_up_all<T: Sync, U: Send + Sync>(
    items: &[T],
    look_up: impl Fn(&T) -> Option<U> + Sync,
) -> Vec<U> {
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(PROGRAM_LOOKUP_THREADS_MAX)
        .min(items.len());
    let next = AtomicUsize::new(0);
    let found: Vec<OnceLock<U>> = items.iter().map(|_| OnceLock::new()).collect();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else {
                        break;
                    };
                    if let Some(result) = look_up(item) {
                        let _ = found[index].set(result);
                    }
                }
            });
        }
    });
    found.into_iter().filter_map(OnceLock::into_inner).collect()
}

/// Path keys of every executable already in the library, the one inside an
/// app bundle for a game named by its bundle.
fn library_executables(db: &Database) -> Result<HashSet<String>> {
    Ok(games::list_local_games(db)?
        .into_iter()
        .filter_map(|game| game.executable_path)
        .map(|path| path_key(&bundle::runs_for(&path)))
        .collect())
}

/// Picks the most likely game binary in an install folder.
///
/// On a Mac a game is its app bundle, whose own program runs, and elsewhere
/// nothing in a bundle runs. Else the game binary is usually the biggest
/// program, so size is the base score. An Unreal `-Shipping` build always
/// wins, a name that matches the title gets a big head start and files in the
/// top folder a small one.
pub(crate) fn find_main_executable(install_dir: &Path, title: &str) -> Option<PathBuf> {
    if ON_MAC
        && let Some(program) = bundle::in_folder(install_dir).and_then(|app| bundle::program(&app))
    {
        return Some(program);
    }
    let title_words = significant_words(title);
    walkdir::WalkDir::new(install_dir)
        .max_depth(EXECUTABLE_SCAN_DEPTH)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| ON_MAC || !bundle::is_bundle(entry.path()))
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_file() && is_executable(entry.path()))
        .filter(|entry| metadata::is_likely_game_executable(&entry.file_name().to_string_lossy()))
        .max_by_key(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let stem = name.strip_suffix(".exe").unwrap_or(&name);
            let mut score = entry.metadata().map_or(0, |meta| meta.len());
            if stem.ends_with("-shipping") {
                score += SHIPPING_BONUS_BYTES;
            }
            let stem = normalize(stem);
            if title_words.iter().any(|word| stem.contains(word.as_str())) {
                score += TITLE_MATCH_BONUS_BYTES;
            }
            if entry.depth() <= 1 {
                score += TOP_LEVEL_BONUS_BYTES;
            }
            score
        })
        .map(walkdir::DirEntry::into_path)
}

/// Whether this build runs on macOS, the only system that runs what an app
/// bundle holds. Games built for every system ship a `.app` beside the `.exe`.
pub(crate) const ON_MAC: bool = cfg!(target_os = "macos");

/// Lowercase letters and digits only, "Hades II" gives "hadesii".
fn normalize(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Title words long enough to identify a game, "Slay the Spire 2" gives
/// "slay" and "spire".
fn significant_words(title: &str) -> Vec<String> {
    title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(normalize)
        .filter(|word| word.len() >= TITLE_WORD_MIN_CHARS && word != "the")
        .collect()
}

/// Whether a file can be launched as a program on this platform.
fn is_executable(path: &Path) -> bool {
    let ext = path
        .extension()
        .map_or_default(|ext| ext.to_string_lossy().to_lowercase());

    #[cfg(windows)]
    {
        ext == "exe"
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        // Shared libraries often carry the execute bit but are never games.
        let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase());
        if matches!(ext.as_str(), "so" | "dylib") || name.is_some_and(|n| n.contains(".so.")) {
            return false;
        }

        matches!(ext.as_str(), "sh" | "x86_64" | "x86")
            || path
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }

    #[cfg(not(any(windows, unix)))]
    {
        let _ = ext;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::CreateGame;

    #[test]
    fn picked_bundle_counts_as_added() {
        // Added by its app, the game is found by the program inside.
        let db = Database::open_in_memory().unwrap();
        let folder = crate::test_support::scratch("added-bundle");
        let app = folder.join("Celeste.app");
        let program = bundle::write_bundle(&app, "Celeste");
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Celeste".into(),
                executable_path: Some(app.to_string_lossy().into_owned()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let existing = library_executables(&db).unwrap();
        let found = DiscoveredGame::new(
            &existing,
            "Celeste".into(),
            &program,
            None,
            "folder_scan",
            None,
        );
        assert!(found.already_added);
        // So the look offers it no second time, also once it was removed.
        let (added, offered) = (Install::of_game(&game), Install::of_candidate(&found));
        assert!(added.is_one_with(&offered));
        assert_eq!(added.marks(), offered.marks());
    }

    #[test]
    fn offers_seen_running_new_programs() {
        // Programs already added as a game or gone from the disk are forgotten.
        let db = Database::open_in_memory().unwrap();
        let folder = crate::test_support::scratch("seen");
        let program = |name: &str| {
            let path = folder.join(name).join(format!("{name}.exe"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"MZ").unwrap();
            path.to_string_lossy().into_owned()
        };
        let (tunic, added, gone) = (program("Tunic"), program("Hades"), folder.join("Gone.exe"));
        let gone = gone.to_string_lossy().into_owned();
        let minutes = i64::try_from(SEEN_RUNNING_MIN.as_secs()).unwrap();
        for (path, title) in [(&tunic, "Tunic"), (&added, "Hades"), (&gone, "Gone")] {
            seen::add_front_time(&db, path, title, minutes).unwrap();
        }
        games::create_game(
            &db,
            &CreateGame {
                title: "Hades".into(),
                executable_path: Some(added.clone()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();

        let root = folder.to_string_lossy().into_owned();
        let offered = seen_games_under(&db, std::slice::from_ref(&root), &[]).unwrap();
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].candidate.executable_path, tunic);
        assert_eq!(offered[0].front_seconds, minutes);
        assert_eq!(
            seen::list(&db, 0).unwrap().len(),
            1,
            "the added and the gone are forgotten"
        );
        std::fs::remove_dir_all(folder).ok();
    }

    #[test]
    fn seen_part_of_game_is_forgotten() {
        // It lies in the folder of a launcher's game, so it counts as that game.
        let db = Database::open_in_memory().unwrap();
        let folder = crate::test_support::scratch("seen-part");
        let game_folder = folder.join("Hades");
        let program = game_folder.join("bin").join("Hades.exe");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, b"MZ").unwrap();
        let program = program.to_string_lossy().into_owned();
        let minutes = i64::try_from(SEEN_RUNNING_MIN.as_secs()).unwrap();
        seen::add_front_time(&db, &program, "Hades", minutes).unwrap();
        games::create_game(
            &db,
            &CreateGame {
                title: "Hades".into(),
                executable_path: Some(game_folder.join("Launcher.exe").to_string_lossy().into()),
                install_folder: Some(game_folder.to_string_lossy().into()),
                launcher_source: Some(STEAM_SOURCE.into()),
            },
        )
        .unwrap();

        let root = folder.to_string_lossy().into_owned();
        assert!(
            seen_games_under(&db, std::slice::from_ref(&root), &[])
                .unwrap()
                .is_empty()
        );
        assert!(
            seen::list(&db, 0).unwrap().is_empty(),
            "forgotten with its game"
        );
    }

    #[test]
    fn program_on_away_drive_waits() {
        let db = Database::open_in_memory().unwrap();
        let minutes = i64::try_from(SEEN_RUNNING_MIN.as_secs()).unwrap();
        seen::add_front_time(&db, "X:/Games/Tunic/Tunic.exe", "Tunic", minutes).unwrap();
        assert!(seen_games_under(&db, &[], &[]).unwrap().is_empty());
        assert_eq!(seen::list(&db, 0).unwrap().len(), 1, "kept with its time");
    }

    #[test]
    fn app_folder_keeps_only_games() {
        // Apps seen running in an app folder, told apart by bundle category.
        let db = Database::open_in_memory().unwrap();
        let apps = crate::test_support::scratch("seen-apps");
        let game = bundle::write_bundle_in(
            &apps.join("Velvet Static.app"),
            "VelvetStatic",
            Some("public.app-category.games"),
        );
        let pages = bundle::write_bundle_in(
            &apps.join("Pages.app"),
            "Pages",
            Some("public.app-category.productivity"),
        );
        let minutes = i64::try_from(SEEN_RUNNING_MIN.as_secs()).unwrap();
        for (path, title) in [(&game, "Velvet Static"), (&pages, "Pages")] {
            seen::add_front_time(&db, &path.to_string_lossy(), title, minutes).unwrap();
        }

        let root = apps.to_string_lossy().into_owned();
        let offered =
            seen_games_under(&db, std::slice::from_ref(&root), &[apps.to_path_buf()]).unwrap();
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].candidate.executable_path, game.to_string_lossy());
        assert_eq!(seen::list(&db, 0).unwrap().len(), 1, "Pages is forgotten");
    }

    #[test]
    fn scan_teaches_launcher_ids() {
        // Matched by program or folder, and only from their own launcher.
        let db = Database::open_in_memory().unwrap();
        let add = |title: &str, exe: &str, source: Option<&str>| {
            games::create_game(
                &db,
                &CreateGame {
                    title: title.into(),
                    executable_path: Some(exe.into()),
                    install_folder: Some(format!("{exe}-folder")),
                    launcher_source: source.map(str::to_owned),
                },
            )
            .unwrap()
        };
        let by_exe = add("By exe", "/games/a/a.exe", Some("epic"));
        let by_folder = add("By folder", "/games/b/b.exe", Some("epic"));
        let other_launcher = add("Other launcher", "/games/c/c.exe", Some("gog"));
        let known = add("Known", "/games/d/d.exe", Some("epic"));
        games::set_launcher_id(&db, &known.id, "kept").unwrap();
        let found = |exe: &str, folder: &str, id: &str| DiscoveredGame {
            title: String::new(),
            executable_path: exe.into(),
            install_folder: Some(folder.into()),
            source: "epic".into(),
            source_id: Some(id.into()),
            already_added: true,
            same_game: None,
        };

        let stored = remember_launcher_ids(
            &db,
            &[
                found("/games/a/a.exe", "/elsewhere", "a-id"),
                found("/games/b/other.exe", "/games/b/b.exe-folder", "b-id"),
                found("/games/c/c.exe", "/games/c/c.exe-folder", "c-id"),
                found("/games/d/d.exe", "/games/d/d.exe-folder", "d-id"),
            ],
        )
        .unwrap();

        let id_of = |game: &Game| games::launcher_id(&games::get_game(&db, &game.id).unwrap());
        assert_eq!(stored, 2);
        assert_eq!(id_of(&by_exe).as_deref(), Some("a-id"));
        assert_eq!(id_of(&by_folder).as_deref(), Some("b-id"));
        assert_eq!(id_of(&other_launcher), None);
        assert_eq!(id_of(&known).as_deref(), Some("kept"));
    }

    #[test]
    fn leaves_out_missing_launcher_programs() {
        let candidate = |exe: &str, source: &str| DiscoveredGame {
            title: "Hades".into(),
            executable_path: exe.into(),
            install_folder: None,
            source: source.into(),
            source_id: None,
            already_added: false,
            same_game: None,
        };
        let here = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(runnable(&candidate(&here, "epic")));
        assert!(!runnable(&candidate("/gone/hades/hades.exe", "epic")));
        assert!(!runnable(&candidate("drive_c/Hades/Hades.exe", "lutris")));
        assert!(runnable(&candidate("/gone/hades/hades.exe", "xbox")));
    }

    #[test]
    fn new_program_counts_as_added() {
        // The launcher's game is in the library under its old program.
        let db = Database::open_in_memory().unwrap();
        games::create_game(
            &db,
            &CreateGame {
                title: "Hades".into(),
                executable_path: Some("/epic/hades/old.exe".into()),
                install_folder: Some("/epic/hades".into()),
                launcher_source: Some("epic".into()),
            },
        )
        .unwrap();
        let candidate = DiscoveredGame {
            title: "Hades".into(),
            executable_path: "/epic/hades/new.exe".into(),
            install_folder: Some("/epic/hades".into()),
            source: "epic".into(),
            source_id: None,
            already_added: false,
            same_game: None,
        };
        let marked = mark_same_games(&db, vec![candidate]).unwrap();
        assert!(marked[0].already_added);
    }

    #[test]
    fn loose_programs_stay_apart() {
        // A folder scan names a program's folder, which may hold other games.
        let db = Database::open_in_memory().unwrap();
        let find = |name: &str| DiscoveredGame {
            title: name.into(),
            executable_path: format!("/usr/games/{name}"),
            install_folder: Some("/usr/games".into()),
            source: "folder_scan".into(),
            source_id: None,
            already_added: false,
            same_game: None,
        };
        let picked = [find("supertux2"), find("frozen-bubble")];
        let added = db
            .with_transaction(|conn| Ok(create_in(conn, &picked)?.len()))
            .unwrap();
        assert_eq!(added, 2);
        let marked = mark_same_games(&db, vec![find("xmoto")]).unwrap();
        assert!(!marked[0].already_added);
    }

    #[test]
    fn launcher_new_program_stays_one() {
        // Lutris names only the folder its program lies in, which an update kept.
        let db = Database::open_in_memory().unwrap();
        let celeste = |program: &str| DiscoveredGame {
            title: "Celeste".into(),
            executable_path: format!("/games/celeste/{program}"),
            install_folder: Some("/games/celeste".into()),
            source: "lutris".into(),
            source_id: Some("celeste".into()),
            already_added: false,
            same_game: None,
        };
        let first = [celeste("Celeste.bin.x86_64")];
        db.with_transaction(|conn| create_in(conn, &first).map(drop))
            .unwrap();

        let updated = [celeste("Celeste")];
        assert!(mark_same_games(&db, updated.to_vec()).unwrap()[0].already_added);
        let added = db
            .with_transaction(|conn| Ok(create_in(conn, &updated)?.len()))
            .unwrap();
        assert_eq!(added, 0);
    }

    /// A Lutris game in `/usr/games`, the folder distro games share.
    fn distro_game(name: &str, slug: Option<&str>) -> DiscoveredGame {
        DiscoveredGame {
            title: name.into(),
            executable_path: format!("/usr/games/{name}"),
            install_folder: Some("/usr/games".into()),
            source: "lutris".into(),
            source_id: slug.map(str::to_owned),
            already_added: false,
            same_game: None,
        }
    }

    #[test]
    fn shared_folder_games_stay_apart() {
        let db = Database::open_in_memory().unwrap();
        let first = [distro_game("supertux2", Some("supertux"))];
        db.with_transaction(|conn| create_in(conn, &first).map(drop))
            .unwrap();
        let other = vec![distro_game("frozen-bubble", Some("frozen-bubble"))];
        let marked = mark_same_games(&db, other).unwrap();
        assert!(!marked[0].already_added);
        let added = db
            .with_transaction(|conn| Ok(create_in(conn, &marked)?.len()))
            .unwrap();
        assert_eq!(added, 1);
        // Without an id the folder still names the game, as an update kept it.
        let unnamed = mark_same_games(&db, vec![distro_game("xmoto", None)]).unwrap();
        assert!(unnamed[0].already_added);
    }

    #[test]
    fn game_without_id_keeps_folder() {
        // Imported before Vaultime kept launcher ids, and its program changed since.
        let db = Database::open_in_memory().unwrap();
        games::create_game(
            &db,
            &CreateGame {
                title: "SuperTux".into(),
                executable_path: Some("/usr/games/supertux".into()),
                install_folder: Some("/usr/games".into()),
                launcher_source: Some("lutris".into()),
            },
        )
        .unwrap();
        let found = vec![distro_game("supertux2", Some("supertux"))];
        assert!(mark_same_games(&db, found).unwrap()[0].already_added);
    }

    #[test]
    fn launchers_on_one_folder_stay_one() {
        // Each gives the game an id of its own.
        let lutris = Install::of_candidate(&distro_game("supertux2", Some("supertux")));
        let other = Install::of_candidate(&DiscoveredGame {
            source: "bigfish".into(),
            source_id: Some("F1234T1L1".into()),
            ..distro_game("supertux", None)
        });
        assert!(lutris.is_one_with(&other));
    }

    #[test]
    fn shown_games_mark_what_tells_them() {
        let db = Database::open_in_memory().unwrap();
        let steam = DiscoveredGame {
            source: STEAM_SOURCE.into(),
            source_id: Some("553420".into()),
            executable_path: "/steam/Tunic/Tunic.exe".into(),
            install_folder: Some("/steam/Tunic".into()),
            ..distro_game("Tunic", None)
        };
        let scan = DiscoveredGame {
            source: "folder_scan".into(),
            executable_path: "/games/loose/loose.exe".into(),
            install_folder: Some("/games/loose".into()),
            ..distro_game("loose", None)
        };
        let in_library = DiscoveredGame {
            already_added: true,
            ..distro_game("pingus", Some("pingus"))
        };
        let no_folder = DiscoveredGame {
            source: "itch".into(),
            executable_path: "/itch/sable.exe".into(),
            install_folder: None,
            ..distro_game("sable", None)
        };
        let shown = [
            distro_game("supertux2", Some("supertux")),
            steam,
            scan,
            in_library,
            no_folder,
        ];

        let new = remember_shown(&db, &shown).unwrap();

        let marks = db.with_conn(offered::marks_in).unwrap().shown;
        let paths = [
            "/usr/games/supertux2",
            "/steam/Tunic/Tunic.exe",
            "/steam/Tunic",
            "/games/loose/loose.exe",
            "/itch/sable.exe",
        ];
        assert_eq!(marks.paths, paths.map(folder_key).into_iter().collect());
        let ids = [("lutris", "supertux"), (STEAM_SOURCE, "553420")];
        let ids = ids.map(|(source, id)| (source.to_owned(), id.to_owned()));
        assert_eq!(marks.ids, ids.into_iter().collect());
        assert_eq!(new, 7);
    }

    #[test]
    fn shared_folder_ids_go_by_program() {
        let db = Database::open_in_memory().unwrap();
        let add = |name: &str| {
            games::create_game(
                &db,
                &CreateGame {
                    title: name.into(),
                    executable_path: Some(format!("/usr/games/{name}")),
                    install_folder: Some("/usr/games".into()),
                    launcher_source: Some("lutris".into()),
                },
            )
            .unwrap()
        };
        let supertux = add("supertux2");
        let bubble = add("frozen-bubble");
        // An earlier match by folder gave it the other game's id.
        games::set_launcher_id(&db, &supertux.id, "frozen-bubble").unwrap();
        let found = |name: &str| distro_game(name, Some(name));

        let finds = [found("xmoto"), found("frozen-bubble"), found("supertux2")];
        let stored = remember_launcher_ids(&db, &finds).unwrap();

        let id_of = |game: &Game| games::launcher_id(&games::get_game(&db, &game.id).unwrap());
        assert_eq!(stored, 2);
        assert_eq!(id_of(&supertux).as_deref(), Some("supertux2"));
        assert_eq!(id_of(&bubble).as_deref(), Some("frozen-bubble"));
        assert_eq!(remember_launcher_ids(&db, &finds).unwrap(), 0);
    }

    #[test]
    fn unconfirmed_ids_are_dropped() {
        let db = Database::open_in_memory().unwrap();
        let add = |program: &str, folder: &str, source: &str, id: &str| {
            let game = games::create_game(
                &db,
                &CreateGame {
                    title: id.into(),
                    executable_path: Some(program.into()),
                    install_folder: Some(folder.into()),
                    launcher_source: Some(source.into()),
                },
            )
            .unwrap();
            games::set_launcher_id(&db, &game.id, id).unwrap()
        };
        // A match by folder gave SuperTux the id of xmoto, and an update
        // changed its program since.
        let supertux = add("/usr/games/supertux", "/usr/games", "lutris", "xmoto");
        let bubble = add(
            "/usr/games/frozen-bubble",
            "/usr/games",
            "lutris",
            "frozen-bubble",
        );
        // Big Fish lists nothing here, so nothing confirms or refutes it.
        let fish = add("/fish/game/game.exe", "/fish/game", "bigfish", "F1T1L1");
        let finds = [
            distro_game("supertux2", Some("supertux")),
            distro_game("xmoto", Some("xmoto")),
            distro_game("frozen-bubble", Some("frozen-bubble")),
        ];

        relearn_launcher_ids(&db, &finds).unwrap();

        let id_of = |game: &Game| games::launcher_id(&games::get_game(&db, &game.id).unwrap());
        assert_eq!(id_of(&supertux), None);
        assert_eq!(id_of(&bubble).as_deref(), Some("frozen-bubble"));
        assert_eq!(id_of(&fish).as_deref(), Some("F1T1L1"));
        // The folder holds SuperTux with its launcher's find, so it counts once.
        let added = db
            .with_transaction(|conn| Ok(create_in(conn, &finds[..1])?.len()))
            .unwrap();
        assert_eq!(added, 0);
    }

    #[test]
    fn marks_other_launchers_same_game() {
        let db = Database::open_in_memory().unwrap();
        let add = |title: &str, folder: &str, source: &str| {
            games::create_game(
                &db,
                &CreateGame {
                    title: title.into(),
                    executable_path: Some(format!("{folder}/game.exe")),
                    install_folder: Some(folder.into()),
                    launcher_source: Some(source.into()),
                },
            )
            .unwrap()
        };
        let cyberpunk = add("Cyberpunk 2077", "/steam/cyberpunk", "steam");
        let doom = add("DOOM", "/steam/doom", "steam");
        let doom_epic = add("Doom", "/epic/doom", "epic");
        let candidate = |title: &str, exe: &str, source: &str| DiscoveredGame {
            title: title.into(),
            executable_path: exe.into(),
            install_folder: None,
            source: source.into(),
            source_id: None,
            already_added: false,
            same_game: None,
        };
        let found = || {
            vec![
                candidate("Cyberpunk 2077™", "/gog/cyberpunk/Cyberpunk2077.exe", "gog"),
                candidate("Cyberpunk 2077", "/steam/cyberpunk2/game.exe", "steam"),
                candidate(
                    "Cyberpunk 2077",
                    "/steam/cyberpunk/bin/game.exe",
                    "folder_scan",
                ),
                candidate("Doom", "/gog/doom/doom.exe", "gog"),
                candidate("Hades", "/gog/hades/hades.exe", "gog"),
            ]
        };
        let same = |marked: &[DiscoveredGame]| -> Vec<Option<String>> {
            marked
                .iter()
                .map(|game| game.same_game.as_ref().map(|same| same.game_id.clone()))
                .collect()
        };

        let marked = mark_same_games(&db, found()).unwrap();
        // Another launcher's copy matches, its own launcher's or one inside
        // the install does not, and a title two games share stays unmarked.
        assert_eq!(
            same(&marked),
            [Some(cyberpunk.id.clone()), None, None, None, None]
        );
        let first = marked[0].same_game.as_ref().unwrap();
        assert_eq!(first.title, "Cyberpunk 2077");
        assert_eq!(first.launcher_source.as_deref(), Some("steam"));

        // Once the two Dooms are one game, a third copy matches that game.
        games::link_game(&db, &doom_epic.id, Some(&doom.id)).unwrap();
        let marked = mark_same_games(&db, found()).unwrap();
        assert_eq!(same(&marked)[3], Some(doom.id.clone()));
    }

    #[test]
    fn looks_up_all_in_order() {
        let items: Vec<u32> = (0..100).collect();
        let odd = look_up_all(&items, |item| (item % 2 == 1).then_some(item * 10));
        assert_eq!(odd, (0..50).map(|n| (2 * n + 1) * 10).collect::<Vec<_>>());
        assert!(look_up_all(&[] as &[u32], |item| Some(*item)).is_empty());
    }

    #[test]
    fn imports_launcher_id_and_link() {
        let db = Database::open_in_memory().unwrap();
        let cache = crate::test_support::scratch("import");
        let assets = AssetManager::new(cache.to_path_buf());
        let steam = games::create_game(
            &db,
            &CreateGame {
                title: "Hades".into(),
                executable_path: Some("/steam/hades/hades.exe".into()),
                install_folder: Some("/steam/hades".into()),
                launcher_source: Some("steam".into()),
            },
        )
        .unwrap();
        let candidate = |exe: &str, already_added: bool| DiscoveredGame {
            title: "Hades".into(),
            executable_path: exe.into(),
            install_folder: None,
            source: "gog".into(),
            source_id: Some("1234".into()),
            already_added,
            same_game: Some(SameGame {
                game_id: steam.id.clone(),
                title: steam.title.clone(),
                launcher_source: steam.launcher_source.clone(),
            }),
        };

        let imported = import(
            &db,
            &assets,
            &[
                candidate("/gog/hades/hades.exe", false),
                candidate("/steam/hades/hades.exe", true),
            ],
        )
        .unwrap();

        assert_eq!(imported.len(), 1);
        assert_eq!(games::launcher_id(&imported[0]).as_deref(), Some("1234"));
        assert_eq!(
            games::links(&db).unwrap().get(&imported[0].id),
            Some(&steam.id)
        );
        let again = import_with(
            &db,
            &assets,
            &[candidate("/gog/hades/hades.exe", false)],
            &[],
        )
        .unwrap();
        assert!(again.is_empty(), "a second click adds nothing");
        let twice = [
            candidate("/gog/hades2/hades2.exe", false),
            candidate("/gog/hades2/hades2.exe", false),
        ];
        assert_eq!(import_with(&db, &assets, &twice, &[]).unwrap().len(), 1);

        // A folder find that a launcher knows comes in as that launcher's game.
        let folder_find = DiscoveredGame {
            source: "folder_scan".into(),
            source_id: None,
            same_game: None,
            ..candidate("/epic/tunic/Tunic.exe", false)
        };
        let epic = DiscoveredGame {
            title: "TUNIC".into(),
            source: "epic".into(),
            source_id: Some("tunic-id".into()),
            install_folder: Some("/epic/tunic".into()),
            ..folder_find.clone()
        };
        let added = import_with(&db, &assets, &[folder_find], &[epic]).unwrap();
        assert_eq!(added[0].launcher_source.as_deref(), Some("epic"));
        assert_eq!(games::launcher_id(&added[0]).as_deref(), Some("tunic-id"));
        let _ = std::fs::remove_dir_all(cache);
    }

    /// A game folder with executables of the given sizes, in a fresh temp folder.
    #[cfg(windows)]
    fn game_folder(files: &[(&str, u64)]) -> crate::test_support::Scratch {
        let root = crate::test_support::scratch("exe-test");
        for (path, size) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::File::create(&path)
                .unwrap()
                .set_len(*size)
                .unwrap();
        }
        root
    }

    #[cfg(windows)]
    fn picked(files: &[(&str, u64)], title: &str) -> String {
        let root = game_folder(files);
        let exe = find_main_executable(&root, title).unwrap();
        let relative = exe
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        std::fs::remove_dir_all(root).unwrap();
        relative
    }

    // The layouts below are real Steam installs, with their file sizes. They
    // need .exe files, so they run on Windows.

    #[cfg(windows)]
    #[test]
    fn prefers_exe_named_like_game() {
        let files = [
            ("Ship/F10.exe", 9_206_784),
            ("Release/F10.exe", 9_206_784),
            ("Release/Hades2.exe", 7_721_032),
            ("Ship/Hades2.exe", 6_432_432),
            ("Ship/crashpad_handler.exe", 814_080),
        ];
        assert!(picked(&files, "Hades II").ends_with("Hades2.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn prefers_the_unreal_shipping_build() {
        let files = [
            ("SB/Binaries/Win64/SB-Win64-Shipping.exe", 359_186_432),
            ("Engine/Binaries/Win64/UnrealCEFSubProcess.exe", 3_648_512),
            ("crs-handler.exe", 1_266_856),
            ("crs-uploader.exe", 859_304),
            ("SB.exe", 459_776),
        ];
        assert_eq!(
            picked(&files, "Stellar Blade"),
            "SB/Binaries/Win64/SB-Win64-Shipping.exe"
        );
    }

    #[cfg(windows)]
    #[test]
    fn skips_source_engine_tools() {
        // Dedicated servers are skipped too.
        let files = [
            ("bin/x64/qc_eyes.exe", 3_694_744),
            ("bin/x64/elementviewer.exe", 3_636_376),
            ("bin/x64/studiomdl.exe", 2_459_800),
            ("srcds_win64.exe", 2_000_000),
            ("cstrike_win64.exe", 800_000),
        ];
        assert_eq!(
            picked(&files, "Counter-Strike: Source"),
            "cstrike_win64.exe"
        );
    }

    #[cfg(windows)]
    #[test]
    fn finds_executables_four_folders_deep() {
        let files = [
            ("game/bin/win64/vconsole2.exe", 5_105_304),
            ("game/bin/win64/cs2.exe", 2_967_704),
            ("game/csgo/bin/legacy/csgo_legacy_app.exe", 1_728_360),
        ];
        assert_eq!(picked(&files, "Counter-Strike 2"), "game/bin/win64/cs2.exe");
    }

    #[cfg(windows)]
    #[test]
    fn picks_hoyoplay_games_over_helpers() {
        let genshin = [
            ("GenshinImpact.exe", 444_260_776),
            ("GenshinImpact_Data/upload_crash.exe", 9_457_480),
            ("GenshinImpact_Data/Plugins/crashreport.exe", 2_045_864),
            ("BeyondAssets/BeyondAssistEditor/BeyondEditor.exe", 364_968),
        ];
        assert_eq!(picked(&genshin, "Genshin Impact"), "GenshinImpact.exe");

        // The game is smaller than a launcher plugin next to it.
        let zenless = [
            ("ZenlessZoneZero.exe", 10_394_416),
            ("LauncherPlugins/hyp_questr_app.exe", 27_007_664),
            ("APMCrashReporter/crashreport.exe", 9_334_576),
            ("UnityCrashHandler64.exe", 1_145_136),
        ];
        assert_eq!(picked(&zenless, "Zenless Zone Zero"), "ZenlessZoneZero.exe");
    }

    /// Linux builds mark their program with the execute bit, as their
    /// shared libraries often are too, and some start through a script.
    #[cfg(unix)]
    #[test]
    fn picks_linux_program_over_libraries() {
        // Data files are no program either.
        use std::os::unix::fs::PermissionsExt;

        let root = crate::test_support::scratch("exe-test");
        std::fs::create_dir_all(&root).unwrap();
        let write = |name: &str, size: u64, mode: u32| {
            let path = root.join(name);
            std::fs::File::create(&path).unwrap().set_len(size).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path
        };
        let program = write("Celeste", 1_000_000, 0o755);
        let library = write("libengine.so", 90_000_000, 0o755);
        let versioned = write("libsteam_api.so.1", 80_000_000, 0o755);
        let mac_library = write("libUnityPlayer.dylib", 85_000_000, 0o755);
        let data = write("content.pak", 70_000_000, 0o644);
        assert!(is_executable(&program));
        for not_a_program in [&library, &versioned, &mac_library, &data] {
            assert!(!is_executable(not_a_program), "{}", not_a_program.display());
        }
        assert_eq!(find_main_executable(&root, "Celeste"), Some(program));

        // Scripts and Unity builds start without the execute bit.
        assert!(is_executable(&write("start.sh", 100, 0o644)));
        assert!(is_executable(&write("Game.x86_64", 100, 0o644)));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_game_is_bundle_program() {
        let root = crate::test_support::scratch("exe-bundle");
        let program = bundle::write_bundle(&root.join("Celeste.app"), "Celeste");
        std::fs::write(
            root.join("Celeste.app/Contents/MacOS/Celeste-big-helper"),
            [0; 64],
        )
        .unwrap();
        assert_eq!(find_main_executable(&root, "Celeste"), Some(program));
    }

    /// A game built for every system keeps the program that runs here beside
    /// its Mac bundle.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn program_beside_bundle_stays_game() {
        // A Mac bundle next to the Windows or Linux program.
        let root = crate::test_support::scratch("exe-beside-bundle");
        let mac = bundle::write_bundle(&root.join("Celeste.app"), "Celeste");
        let program = root.join(if cfg!(windows) {
            "Celeste.exe"
        } else {
            "Celeste.x86_64"
        });
        std::fs::File::create(&program)
            .unwrap()
            .set_len(1_000_000)
            .unwrap();
        // Big enough to win on size alone where the execute bit makes it a
        // program, as on a Mac.
        std::fs::File::create(&mac)
            .unwrap()
            .set_len(200_000_000)
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&mac, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        assert_eq!(find_main_executable(&root, "Celeste"), Some(program));
        assert_eq!(
            find_main_executable(&root.join("Celeste.app"), "Celeste"),
            None
        );
    }

    #[test]
    fn title_words_skip_filler() {
        // Short words count as filler too.
        assert_eq!(significant_words("Slay the Spire 2"), ["slay", "spire"]);
        assert_eq!(significant_words("Hades II"), ["hades"]);
    }
}
