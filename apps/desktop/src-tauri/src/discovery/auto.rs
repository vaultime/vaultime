// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The look for new games, a few seconds after Vaultime starts and again
//! whenever the tracker asks, as a program it does not know runs from a
//! Steam library, a game folder or a folder made since the run's first
//! whole look, and when the player turns the look on or a restore changed
//! the library. It reads Steam and the other launchers but
//! not the folder scan, whose finds are guesses. While this PC holds no game
//! of its own and may still continue
//! another PC by restoring its backup, the look offers what it found, so a
//! new player picks from the games already installed and no game the player
//! never picked records play that would end that. Else it adds the new
//! games at once, as discovery adds them, so the tracker counts their play
//! from its next tick, and keeps them in `FOUND_GAMES_ADDED_SETTING` until
//! the window asked about them. It adds only games: a Steam app that Steam's
//! app cache names as software, a tool or anything but a game, a demo or a
//! beta, or whose type does not read, is offered instead. A program's ask
//! holds until a look that read every launcher covered it, so a look that
//! failed in part, or one the switch kept from running, uses up no ask.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use log::{info, warn};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::assets::{self, AssetManager};
use crate::constants::{
    AUTO_DISCOVER_SETTING, AUTO_DISCOVERY_DELAY, FOLDER_MATCH_LAUNCHERS, FOUND_GAMES_ADDED_SETTING,
    LOOK_RETRY_INTERVAL, LOOK_RETRY_INTERVAL_MAX, STEAM_SOURCE,
};
use crate::db::connection::Database;
use crate::db::models::Game;
use crate::db::repo::offered::{self, MarkSet};
use crate::db::repo::{games, ignored, settings};
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger;
use crate::paths::{folder_key, path_key};
use crate::platform::process::below_a_root;

use super::{DiscoveredGame, Install, SameGame};

/// The types Steam's app cache gives what one plays, as `steam::app_types`
/// reads them: a game, a demo and a beta, as a playtest is.
const STEAM_GAME_TYPES: [&str; 3] = ["game", "demo", "beta"];

/// Games a look found that wait for the window to offer them, and the wake
/// of the tray, which counts what waits for the window.
#[derive(Default)]
pub struct FoundGames {
    pending: Mutex<Pending>,
    /// Whether what waits may have changed since the tray counted it.
    changed: Mutex<bool>,
    wake: Condvar,
}

#[derive(Default, Clone)]
struct Pending {
    games: Vec<DiscoveredGame>,
    /// The path keys of the programs among them that may be no game, which
    /// the offer leaves unpicked.
    unpicked: HashSet<String>,
}

impl FoundGames {
    /// Drops the programs with the path keys `gone` from what waits, so a
    /// find a look added since it was read stays.
    fn drop_programs(&self, gone: &HashSet<String>) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending
            .games
            .retain(|game| !gone.contains(&path_key(&game.executable_path)));
        pending.unpicked.retain(|program| !gone.contains(program));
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

    /// Notes that what waits for the window may have changed, as a look
    /// found games or the window showed or answered them, so the tray
    /// counts again now.
    pub fn note_change(&self) {
        *self.changed.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.wake.notify_all();
    }

    /// Waits for a change at most `at_most` and takes it.
    pub fn wait_for_change(&self, at_most: Duration) {
        let changed = self.changed.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut changed, _) = self
            .wake
            .wait_timeout_while(changed, at_most, |changed| !*changed)
            .unwrap_or_else(PoisonError::into_inner);
        *changed = false;
    }
}

/// The asks for a look while Vaultime runs, from the tracker for programs
/// that run, from the settings and from a restore, and what the last whole
/// look found of the folders the launchers install games in. Asks that come
/// while a look runs make one more look after it.
#[derive(Default)]
pub struct LookAgain {
    asks: Mutex<Asks>,
    wake: Condvar,
}

#[derive(Default)]
struct Asks {
    /// Whether a look was asked for that has not begun.
    asked: bool,
    /// The path keys of the programs that asked and that no whole look
    /// covered yet.
    open: HashSet<String>,
    /// The folders the launchers install games in, by the last whole look.
    libraries: Vec<String>,
    /// Counts the whole looks that set `libraries`.
    libraries_read: u64,
    /// When the first whole look of the run began, so a folder made since
    /// may hold a game it did not see. It never moves, so whether a folder
    /// is new stays the same through the run.
    first_whole_look_began: Option<SystemTime>,
}

static LOOK_AGAIN: LazyLock<Arc<LookAgain>> = LazyLock::new(Arc::default);

/// The asks of this run.
pub fn look_again() -> Arc<LookAgain> {
    Arc::clone(&LOOK_AGAIN)
}

impl LookAgain {
    fn asks(&self) -> std::sync::MutexGuard<'_, Asks> {
        self.asks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks for a look, as the player turned it on or a restore changed the
    /// library, which may have dropped a game a look added.
    pub fn ask(&self) {
        self.asks().asked = true;
        self.wake.notify_one();
    }

    /// Asks for a look that covers the program with the path key `program`,
    /// which runs. The ask holds until a whole look covered it.
    pub fn ask_for(&self, program: String) {
        let mut asks = self.asks();
        asks.open.insert(program);
        asks.asked = true;
        self.wake.notify_one();
    }

    /// Begins a look: takes the ask and returns the programs it covers.
    fn begin(&self) -> HashSet<String> {
        let mut asks = self.asks();
        asks.asked = false;
        asks.open.clone()
    }

    /// Notes that a look that read every launcher, which began at `began`,
    /// covered `programs` and found the launchers' folders in `libraries`.
    fn covered(&self, programs: &HashSet<String>, libraries: Vec<String>, began: SystemTime) {
        let mut asks = self.asks();
        asks.open.retain(|program| !programs.contains(program));
        asks.first_whole_look_began.get_or_insert(began);
        if asks.libraries != libraries {
            asks.libraries = libraries;
            asks.libraries_read += 1;
        }
    }

    /// Waits for an ask and takes it, or at most `retry` while programs
    /// wait for a look that failed.
    fn wait(&self, retry: Option<Duration>) {
        let mut asks = self.asks();
        while !asks.asked {
            match retry.filter(|_| !asks.open.is_empty()) {
                Some(retry) => {
                    let (back, waited) = self
                        .wake
                        .wait_timeout(asks, retry)
                        .unwrap_or_else(PoisonError::into_inner);
                    asks = back;
                    if waited.timed_out() {
                        return;
                    }
                }
                None => {
                    asks = self.wake.wait(asks).unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }

    /// The folders the launchers install games in, as the last whole look
    /// found them, with how many whole looks changed them, so a reader
    /// tells when they changed.
    pub fn libraries(&self) -> (u64, Vec<String>) {
        let asks = self.asks();
        (asks.libraries_read, asks.libraries.clone())
    }

    /// When the first look of the run that read every launcher began, none
    /// before one.
    pub fn first_whole_look_began(&self) -> Option<SystemTime> {
        self.asks().first_whole_look_began
    }

    /// Whether a look was asked for since the last call.
    #[cfg(test)]
    pub(crate) fn take(&self) -> bool {
        std::mem::take(&mut self.asks().asked)
    }

    /// The programs whose ask holds.
    #[cfg(test)]
    pub(crate) fn open(&self) -> HashSet<String> {
        self.asks().open.clone()
    }

    /// As a whole look that found the launchers' folders in `libraries`.
    #[cfg(test)]
    pub(crate) fn found_libraries(&self, libraries: Vec<String>) {
        self.covered(&HashSet::new(), libraries, SystemTime::now());
    }

    /// As a whole look that began at `began`.
    #[cfg(test)]
    pub(crate) fn looked_whole_at(&self, began: SystemTime) {
        self.asks().first_whole_look_began = Some(began);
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
    /// The marks of programs, install folders and games shown in a list.
    shown: MarkSet,
    /// Those of removed games.
    removed: MarkSet,
}

impl Known {
    fn load(db: &Database) -> Result<Self> {
        db.with_conn(Self::load_in)
    }

    fn load_in(conn: &Connection) -> Result<Self> {
        let marks = offered::marks_in(conn)?;
        Ok(Self {
            installs: games::list_local_games_in(conn)?
                .iter()
                .map(Install::of_game)
                .collect(),
            ignored: ignored::keys_in(conn)?,
            shown: marks.shown,
            removed: marks.removed,
        })
    }

    /// Whether a list showed `game` already.
    fn shown(&self, game: &DiscoveredGame) -> bool {
        Install::of_candidate(game).marked_in(&self.shown)
    }
}

/// Whether the player turned the look for new games off.
pub fn enabled(db: &Database) -> bool {
    settings::get_setting(db, AUTO_DISCOVER_SETTING)
        .ok()
        .flatten()
        .is_none_or(|value| value != "false")
}

/// Looks for new games `AUTO_DISCOVERY_DELAY` after start and again each
/// time `look_again` is asked, on a thread of its own, and keeps what it
/// found for the window. A look that did not read every launcher runs again
/// after `LOOK_RETRY_INTERVAL`, then after twice the last wait up to
/// `LOOK_RETRY_INTERVAL_MAX`, while programs wait for it, see
/// `boot::keep_looking`, so a launcher whose files keep failing seldom has
/// every launcher read again.
pub fn start(app: AppHandle, db: Arc<Database>, assets: AssetManager) {
    spawn_looks(move || keep_finding(&db, &assets, &app.state::<FoundGames>()));
}

/// The same where no window shows what it found, as in the Steam Deck's
/// Game Mode: the games it adds wait in the library for the window.
#[cfg(target_os = "linux")]
pub fn start_alone(db: Arc<Database>, assets: AssetManager) {
    spawn_looks(move || keep_finding(&db, &assets, &FoundGames::default()));
}

/// Runs `looks` on a thread of its own `AUTO_DISCOVERY_DELAY` after start.
fn spawn_looks(looks: impl FnOnce() + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-auto-discovery".into())
        .spawn(move || {
            std::thread::sleep(AUTO_DISCOVERY_DELAY);
            looks();
        });
    if let Err(error) = spawned {
        warn!("could not start looking for new games: {error}");
    }
}

/// Looks for new games, keeping what it found in `found`, now and again
/// each time `look_again` is asked, for as long as Vaultime runs.
fn keep_finding(db: &Arc<Database>, assets: &AssetManager, found: &FoundGames) {
    let again = look_again();
    let look = || {
        let asked = again.begin();
        !enabled(db) || {
            let (whole, added) =
                look_once(db, found, &again, &asked, find, super::steam::app_types);
            scan_artwork(db, assets, added);
            whole
        }
    };
    let whole = look();
    crate::boot::keep_looking(
        whole,
        look,
        |wait| {
            again.wait(wait);
            true
        },
        LOOK_RETRY_INTERVAL,
        LOOK_RETRY_INTERVAL_MAX,
    );
}

/// One look that covers the programs `asked`, with the launchers `find`
/// reads and the types `steam_types` reads. Returns whether it read every
/// launcher, which a panic in a reader ends too, without ending the looks
/// that follow, and the games it added, whose artwork the caller reads on a
/// thread of its own, so the next ask waits for none of it.
fn look_once(
    db: &Database,
    found: &FoundGames,
    again: &LookAgain,
    asked: &HashSet<String>,
    find: impl FnOnce(&Database) -> Result<(Vec<DiscoveredGame>, bool)>,
    steam_types: impl Fn(&HashSet<u32>) -> HashMap<u32, String>,
) -> (bool, Vec<Game>) {
    let looked = catch_unwind(AssertUnwindSafe(|| -> Result<(bool, Vec<Game>)> {
        let began = SystemTime::now();
        let look = look_kind(db)?;
        let (candidates, whole) = find(db)?;
        let libraries = libraries_of(&candidates);
        let taken = take(db, found, candidates, look, asked, steam_types)?;
        info!("the look for new games {taken}");
        if whole {
            again.covered(asked, libraries, began);
        }
        Ok((whole, taken.games))
    }));
    match looked {
        Ok(Ok(done)) => done,
        Ok(Err(error)) => {
            warn!("looking for new games failed: {error}");
            (false, Vec::new())
        }
        Err(panic) => {
            let message = panic
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            warn!("looking for new games stopped short: {message}");
            (false, Vec::new())
        }
    }
}

/// Reads the artwork of `games` on a thread of its own.
fn scan_artwork(db: &Arc<Database>, assets: &AssetManager, games: Vec<Game>) {
    if games.is_empty() {
        return;
    }
    let (db, assets) = (
        Arc::clone(db),
        AssetManager::new(assets.cache_dir().to_path_buf()),
    );
    let spawned = std::thread::Builder::new()
        .name("vaultime-found-artwork".into())
        .spawn(move || {
            for game in &games {
                if let Err(error) = assets::scan_game_assets(&db, &assets, &game.id) {
                    warn!("artwork scan failed for {}: {error}", game.title);
                }
            }
        });
    if let Err(error) = spawned {
        warn!("could not read the artwork of the games found: {error}");
    }
}

/// The folders the launchers that give each game a folder of its own
/// install games in, as the folders around their games' folders, so a game
/// one of them installs later lies in one. Steam's libraries are left out,
/// as the tracker knows them anywhere, and so are folders that hold every
/// program, like a drive or the system's folders for programs, where a game
/// a launcher puts straight in asks as its folder is new instead.
fn libraries_of(candidates: &[DiscoveredGame]) -> Vec<String> {
    let every_program = super::scanner::folders_of_every_program();
    let mut libraries: Vec<String> = Vec::new();
    for game in candidates {
        if game.source == STEAM_SOURCE || !FOLDER_MATCH_LAUNCHERS.contains(&game.source.as_str()) {
            continue;
        }
        let Some(parent) = game
            .install_folder
            .as_deref()
            .and_then(|folder| std::path::Path::new(folder.trim()).parent())
        else {
            continue;
        };
        let parent = parent.to_string_lossy().into_owned();
        let key = folder_key(&parent);
        if below_a_root(&parent)
            && !every_program.contains(&key)
            && !libraries.iter().any(|known| folder_key(known) == key)
        {
            libraries.push(parent);
        }
    }
    libraries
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

/// The games of Steam and the other launchers, those in the library too,
/// and whether every launcher read.
fn find(db: &Database) -> Result<(Vec<DiscoveredGame>, bool)> {
    let found = from_launchers(
        super::steam::discover_steam_games(db),
        super::discover_launcher_games(db),
    )?;
    super::learn_from_launchers(db, &found.0);
    Ok(found)
}

/// Both lists, or the one that worked when the other failed, with whether
/// both did. Fails only when both failed.
fn from_launchers(
    steam: Result<Vec<DiscoveredGame>>,
    launchers: Result<Vec<DiscoveredGame>>,
) -> Result<(Vec<DiscoveredGame>, bool)> {
    match (steam, launchers) {
        (Ok(mut steam), Ok(launchers)) => {
            steam.extend(launchers);
            Ok((steam, true))
        }
        (Ok(games), Err(error)) | (Err(error), Ok(games)) => {
            warn!("part of the look for new games failed: {error}");
            Ok((games, false))
        }
        (Err(error), Err(other)) => {
            warn!("reading the other launchers failed: {other}");
            Err(error)
        }
    }
}

/// What one look did: the games it added, and how many it offered.
#[derive(Debug, Default)]
struct Taken {
    games: Vec<Game>,
    offered: usize,
}

impl std::fmt::Display for Taken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "added {} and offered {}", self.games.len(), self.offered)
    }
}

/// Offers or adds the new games among `candidates`, as `look` says. An Add
/// adds only the games among them, by the types `steam_types` reads for
/// Steam's apps, and offers the rest, which an offer leaves unpicked. A
/// game a list showed before is added once a program it holds runs, one of
/// `asked`, but never offered again.
fn take(
    db: &Database,
    found: &FoundGames,
    candidates: Vec<DiscoveredGame>,
    look: Look,
    asked: &HashSet<String>,
    steam_types: impl Fn(&HashSet<u32>) -> HashMap<u32, String>,
) -> Result<Taken> {
    let known = Known::load(db)?;
    let new = filter_new(candidates, &known, asked);
    let types = steam_types(&steam_ids(&new));
    let (games, others): (Vec<_>, Vec<_>) =
        new.into_iter().partition(|game| is_a_game(game, &types));
    let fresh = |games: Vec<DiscoveredGame>| -> Vec<DiscoveredGame> {
        games
            .into_iter()
            .filter(|game| !known.shown(game))
            .collect()
    };
    let others = fresh(others);
    let mut taken = Taken {
        games: Vec::new(),
        offered: others.len(),
    };
    match look {
        Look::Offer => {
            let games = fresh(games);
            taken.offered += games.len();
            found.add(games, false);
        }
        Look::Add => taken.games = add(db, games, asked)?,
    }
    found.add(others, true);
    if taken.offered > 0 || !taken.games.is_empty() {
        found.note_change();
    }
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
/// lists only games, or a Steam app whose type in `types` is one played.
fn is_a_game(game: &DiscoveredGame, types: &HashMap<u32, String>) -> bool {
    if game.source != STEAM_SOURCE {
        return true;
    }
    game.source_id
        .as_deref()
        .and_then(|id| id.parse().ok())
        .and_then(|id: u32| types.get(&id))
        .is_some_and(|kind| STEAM_GAME_TYPES.contains(&kind.as_str()))
}

/// Adds the new games among `candidates` as discovery adds them: linked to
/// none, as only the player links a game of a PC, and as no change of the
/// player's, so a PC holds nothing of its own until one is played. Their
/// programs are not noted as offered, so a game a restore drops comes back
/// with the next look, while a removal notes its program and folder. Their
/// ids wait for the player's answer, and the caller reads their artwork.
pub(crate) fn add(
    db: &Database,
    candidates: Vec<DiscoveredGame>,
    asked: &HashSet<String>,
) -> Result<Vec<Game>> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let added = db.with_transaction(|conn| {
        let new = filter_new(candidates, &Known::load_in(conn)?, asked);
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
    }
    Ok(added)
}

/// The candidates that are new: no install of the library's games, see
/// `Install`, not ignored, not removed and not shown in a list, by program
/// or folder, each install once. One a list showed is new again once a
/// program it holds runs, one of `asked`.
fn filter_new(
    candidates: Vec<DiscoveredGame>,
    known: &Known,
    asked: &HashSet<String>,
) -> Vec<DiscoveredGame> {
    let mut kept: Vec<Install> = Vec::new();
    candidates
        .into_iter()
        .filter(|game| {
            if game.already_added {
                return false;
            }
            let install = Install::of_candidate(game);
            let program = path_key(&game.executable_path);
            let runs = asked.iter().any(|asked| install.covers(asked));
            let marked =
                install.marked_in(&known.removed) || (!runs && install.marked_in(&known.shown));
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
    let games = still_new(found, pending, &Known::load(db)?);
    // Marked as they are shown, against the library of that moment.
    super::mark_same_games(db, games)
}

/// The games of `read`, what waited, that are still new by `known`, with
/// the others dropped from what waits.
fn still_new(found: &FoundGames, read: Vec<DiscoveredGame>, known: &Known) -> Vec<DiscoveredGame> {
    let mut gone: HashSet<String> = read
        .iter()
        .map(|game| path_key(&game.executable_path))
        .collect();
    let games = filter_new(read, known, &HashSet::new());
    for game in &games {
        gone.remove(&path_key(&game.executable_path));
    }
    found.drop_programs(&gone);
    games
}

/// The added games that wait for an answer and are still in the library,
/// each with what removing it takes along, in one read of the database, so
/// no write between them tells the window more or less than the rows hold.
fn added_games(db: &Database) -> Result<Vec<AddedGame>> {
    db.with_conn(added_games_in)
}

fn added_games_in(conn: &Connection) -> Result<Vec<AddedGame>> {
    let waiting: HashSet<String> = added_ids_in(conn)?.into_iter().collect();
    let added = in_library_in(conn, &waiting)?;
    if added.is_empty() {
        return Ok(Vec::new());
    }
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

/// The games with the ids `ids` that are still in the library.
fn in_library_in(conn: &Connection, ids: &HashSet<String>) -> Result<Vec<Game>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(games::list_local_games_in(conn)?
        .into_iter()
        .filter(|game| ids.contains(&game.id))
        .collect())
}

/// How many games wait for the window, for the tray: the games looks offer
/// that are still new, and the games looks added that wait for an answer
/// and are still in the library. An offered game stops waiting once a list
/// showed it, an added one once the player answered, as closing its dialog
/// does.
pub fn waiting_count(db: &Database, found: &FoundGames) -> Result<usize> {
    let pending = found.get().games;
    let (known, added) = db.with_conn(|conn| {
        let known = if pending.is_empty() {
            None
        } else {
            Some(Known::load_in(conn)?)
        };
        let waiting: HashSet<String> = added_ids_in(conn)?.into_iter().collect();
        Ok((known, in_library_in(conn, &waiting)?.len()))
    })?;
    let offered = known.map_or(0, |known| still_new(found, pending, &known).len());
    Ok(offered + added)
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
/// since, as after a removal or a restore, and tells the tray.
pub fn keep_added(db: &Database, found: &FoundGames, answered: &[String]) -> Result<()> {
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
    })?;
    found.note_change();
    Ok(())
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

    /// Runs one look over `candidates` that no program asked for, with
    /// Steam's app cache naming every app a game, and returns how many games
    /// it added and offered.
    fn look(
        db: &Database,
        found: &FoundGames,
        candidates: Vec<DiscoveredGame>,
        look: Look,
    ) -> usize {
        let taken = take_with(db, found, candidates, look, &HashMap::new(), &[]);
        taken.games.len() + taken.offered
    }

    /// One look for the programs `asked`, with Steam's app cache holding
    /// `types` and every other app a game but the one `MISSING` names, which
    /// it does not hold.
    fn take_with(
        db: &Database,
        found: &FoundGames,
        candidates: Vec<DiscoveredGame>,
        look: Look,
        types: &HashMap<u32, &str>,
        asked: &[&str],
    ) -> Taken {
        const MISSING: u32 = 4_000_000;
        let read = |ids: &HashSet<u32>| {
            ids.iter()
                .filter(|id| **id != MISSING)
                .map(|id| (*id, types.get(id).copied().unwrap_or("game").to_owned()))
                .collect()
        };
        let asked = asked.iter().map(|program| path_key(program)).collect();
        take(db, found, candidates, look, &asked, read).unwrap()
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
    fn keeps_only_unseen_games() {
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
            &HashSet::new(),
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
            &HashSet::new(),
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
    fn failing_launcher_keeps_others() {
        let failed = || Err(VaultimeError::Invalid("unreadable".into()));
        let found = || Ok(vec![candidate("/lib/a/a.exe", "/lib/a")]);

        let read = |steam, launchers| {
            let (games, whole) = from_launchers(steam, launchers).unwrap();
            (games.len(), whole)
        };
        assert_eq!(read(found(), found()), (2, true));
        assert_eq!(read(failed(), found()), (1, false));
        assert_eq!(read(found(), failed()), (1, false));
        assert!(from_launchers(failed(), failed()).is_err());
    }

    #[test]
    fn offers_each_game_once() {
        // Games the player added or ignored meanwhile are left out.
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
        let next_start = filter_new(
            vec![
                candidate("/lib/c/c.exe", "/lib/c"),
                candidate("/lib/d/d.exe", "/lib/d"),
            ],
            &Known::load(&db).unwrap(),
            &HashSet::new(),
        );
        assert_eq!(exes(&next_start), ["/lib/d/d.exe"]);
    }

    #[test]
    fn offer_keeps_finds_meanwhile() {
        // A look adds one while the window reads what waits.
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        found.add(
            vec![
                candidate("/lib/a/a.exe", "/lib/a"),
                candidate("/lib/b/b.exe", "/lib/b"),
            ],
            true,
        );
        let read = found.get().games;
        found.add(vec![candidate("/lib/c/c.exe", "/lib/c")], true);
        library_game(&db, "/lib/a/a.exe", "/lib/a", "epic");

        let shown = still_new(&found, read, &Known::load(&db).unwrap());
        assert_eq!(exes(&shown), ["/lib/b/b.exe"]);
        let waits = found.get();
        assert_eq!(exes(&waits.games), ["/lib/b/b.exe", "/lib/c/c.exe"]);
        let unpicked = ["/lib/b/b.exe", "/lib/c/c.exe"].map(path_key);
        assert_eq!(waits.unpicked, HashSet::from(unpicked));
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

        let taken = take_with(&db, &found, finds, Look::Add, &types, &[]);

        assert_eq!((taken.games.len(), taken.offered), (1, 3));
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
    fn steam_demos_are_added() {
        // Playtests too, while a soundtrack is no game.
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        let finds = vec![
            steam("/lib/demo/demo.exe", "/lib/demo", 219),
            steam("/lib/test/test.exe", "/lib/test", 2_076_040),
            steam("/lib/ost/ost.exe", "/lib/ost", 1_000_010),
        ];
        // As Steam's app cache writes them, lowercase.
        let types = HashMap::from([(219, "demo"), (2_076_040, "beta"), (1_000_010, "music")]);
        let taken = take_with(&db, &found, finds, Look::Add, &types, &[]);
        assert_eq!((taken.games.len(), taken.offered), (2, 1));
        assert_eq!(
            exes(&new_games(&db, &found).unwrap().games),
            ["/lib/ost/ost.exe"]
        );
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
        take_with(&db, &found, finds, Look::Offer, &types, &[]);
        let offer = new_games(&db, &found).unwrap();
        assert_eq!(offer.games.len(), 2);
        assert_eq!(offer.unpicked, ["/lib/we/wallpaper32.exe"]);
    }

    #[test]
    fn look_adds_game_once() {
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        let finds = || vec![candidate("/lib/a/a.exe", "/lib/a")];
        assert_eq!(look(&db, &found, finds(), Look::Add), 1);
        assert_eq!(look(&db, &found, finds(), Look::Add), 0);
        assert_eq!(games::list_local_games(&db).unwrap().len(), 1);
        assert_eq!(waiting(&db), ["/lib/a/a.exe"]);
    }

    #[test]
    fn link_goes_where_match_counts() {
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
    fn added_games_wait_for_answer() {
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

        keep_added(
            &db,
            &after_restart,
            std::slice::from_ref(&new.added[0].game_id),
        )
        .unwrap();
        games::delete_game(&db, &new.added[1].game_id).unwrap();
        assert_eq!(waiting(&db), ["/lib/c/c.exe"]);
        keep_added(&db, &after_restart, &[]).unwrap();
        let left = db.with_conn(added_ids_in).unwrap();
        assert_eq!(left, [new.added[2].game_id.clone()], "the removed one goes");
    }

    #[test]
    fn look_adds_shared_folder_game() {
        // Lutris names the folder distro games share, with an id for each.
        let db = Database::open_in_memory().unwrap();
        let distro = |name: &str| DiscoveredGame {
            source: "lutris".into(),
            source_id: Some(name.into()),
            ..candidate(&format!("/usr/games/{name}"), "/usr/games")
        };
        let found = FoundGames::default();
        look(&db, &found, vec![distro("supertux2")], Look::Add);
        let both = vec![distro("supertux2"), distro("frozen-bubble")];
        assert_eq!(look(&db, &found, both, Look::Add), 1);
        assert_eq!(games::list_local_games(&db).unwrap().len(), 2);
    }

    #[test]
    fn removal_keeps_shared_folder_open() {
        let db = Database::open_in_memory().unwrap();
        let distro = |id: &str, program: &str| DiscoveredGame {
            source: "lutris".into(),
            source_id: Some(id.into()),
            ..candidate(&format!("/usr/games/{program}"), "/usr/games")
        };
        let found = FoundGames::default();
        look(
            &db,
            &found,
            vec![distro("supertux", "supertux2")],
            Look::Add,
        );
        let removed = games::list_local_games(&db).unwrap()[0].id.clone();
        assert!(games::delete_game(&db, &removed).unwrap());

        // The other game comes, the removed one stays out with a new program.
        let finds = vec![
            distro("supertux", "supertux3"),
            distro("frozen-bubble", "frozen-bubble"),
        ];
        assert_eq!(look(&db, &found, finds, Look::Add), 1);
        let left = games::list_local_games(&db).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].title, "/usr/games/frozen-bubble");
    }

    #[test]
    fn old_marks_keep_game_out() {
        // Before launcher ids, a removal and a list marked a game's program
        // and folder, and an update changed both programs since.
        let db = Database::open_in_memory().unwrap();
        for path in ["/usr/games/supertux", "/usr/games"] {
            db.with_conn(|conn| offered::mark_removed_in(conn, &path_key(path)))
                .unwrap();
        }
        offered::remember(&db, &["/opt/games/pingus".into(), "/opt/games".into()]).unwrap();
        let lutris = |program: &str, folder: &str, id: &str| DiscoveredGame {
            source: "lutris".into(),
            source_id: Some(id.into()),
            ..candidate(program, folder)
        };
        let finds = || {
            vec![
                lutris("/usr/games/supertux2", "/usr/games", "supertux"),
                lutris("/opt/games/pingus2", "/opt/games", "pingus"),
            ]
        };
        let found = FoundGames::default();
        assert_eq!(look(&db, &found, finds(), Look::Add), 0);
        assert!(games::list_local_games(&db).unwrap().is_empty());

        // Once both run, the one a list only showed comes.
        let running = ["/usr/games/supertux2", "/opt/games/pingus2"];
        let taken = take_with(&db, &found, finds(), Look::Add, &HashMap::new(), &running);
        let added: Vec<&str> = taken
            .games
            .iter()
            .filter_map(|game| game.executable_path.as_deref())
            .collect();
        assert_eq!(added, ["/opt/games/pingus2"]);
    }

    #[test]
    fn counts_games_until_shown() {
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        assert_eq!(waiting_count(&db, &found).unwrap(), 0);
        look(
            &db,
            &found,
            vec![candidate("/lib/a/a.exe", "/lib/a")],
            Look::Add,
        );
        found.add(
            vec![
                candidate("/lib/b/b.exe", "/lib/b"),
                candidate("/lib/c/c.exe", "/lib/c"),
            ],
            false,
        );
        assert_eq!(waiting_count(&db, &found).unwrap(), 3);

        // The window showed the offer, which remembers its games.
        let offer = new_games(&db, &found).unwrap();
        let shown: Vec<String> = offer
            .games
            .iter()
            .map(|game| game.executable_path.clone())
            .collect();
        offered::remember(&db, &shown).unwrap();
        assert_eq!(waiting_count(&db, &found).unwrap(), 1);
        // Closing the dialog of the added game answers it.
        keep_added(&db, &found, &[offer.added[0].game_id.clone()]).unwrap();
        assert_eq!(waiting_count(&db, &found).unwrap(), 0);
    }

    #[test]
    fn changes_wake_the_tray() {
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        let changed = |found: &FoundGames| *found.changed.lock().unwrap();
        look(&db, &found, Vec::new(), Look::Add);
        assert!(!changed(&found), "a look that found nothing");
        look(
            &db,
            &found,
            vec![candidate("/lib/a/a.exe", "/lib/a")],
            Look::Add,
        );
        assert!(changed(&found));
        // The change came first, so the wait takes it at once.
        found.wait_for_change(Duration::from_secs(60));
        assert!(!changed(&found));
        keep_added(&db, &found, &[]).unwrap();
        assert!(changed(&found));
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
    fn whole_looks_cover_asks() {
        let pc = Pc::new("desktop");
        library_game(&pc.db, "/lib/b/b.exe", "/lib/b", "epic");
        let (again, found) = (LookAgain::default(), FoundGames::default());
        again.ask_for("tunic".into());
        let asked = again.begin();
        let types = |_: &HashSet<u32>| HashMap::new();
        let finds = || vec![candidate("/lib/a/a.exe", "/lib/a")];

        // One launcher failed, so it covers nothing but adds what it read.
        let (whole, added) = look_once(
            &pc.db,
            &found,
            &again,
            &asked,
            |_| Ok((finds(), false)),
            types,
        );
        assert!(!whole);
        assert_eq!(added.len(), 1);
        assert_eq!(again.open(), asked);
        assert_eq!(again.first_whole_look_began(), None);
        // A reader that panics ends that look alone.
        let broken = |_: &Database| -> Result<(Vec<DiscoveredGame>, bool)> {
            panic!("a launcher file that does not read")
        };
        assert!(!look_once(&pc.db, &found, &again, &asked, broken, types).0);
        assert_eq!(again.open(), asked);
        let (whole, _) = look_once(
            &pc.db,
            &found,
            &again,
            &asked,
            |_| Ok((finds(), true)),
            types,
        );
        assert!(whole);
        assert!(again.open().is_empty());
        // Taken before the launchers were read, and kept by a later look.
        let first = again.first_whole_look_began().unwrap();
        assert!(first <= SystemTime::now());
        look_once(
            &pc.db,
            &found,
            &again,
            &asked,
            |_| Ok((finds(), true)),
            types,
        );
        assert_eq!(again.first_whole_look_began(), Some(first));
    }

    #[test]
    fn shown_game_comes_once_run() {
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        let tunic = steam("/lib/tunic/Tunic.exe", "/lib/tunic", 553_420);
        let wallpaper = steam("/lib/we/wallpaper32.exe", "/lib/we", 431_960);
        let types = HashMap::from([(431_960, "application")]);
        offered::remember(
            &db,
            &[
                "/lib/tunic/Tunic.exe".into(),
                "/lib/we/wallpaper32.exe".into(),
            ],
        )
        .unwrap();
        let finds = || vec![tunic.clone(), wallpaper.clone()];
        let taken = take_with(&db, &found, finds(), Look::Add, &types, &[]);
        assert_eq!((taken.games.len(), taken.offered), (0, 0));

        // A program in its folder runs, which no list offers again.
        let running = ["/lib/tunic/bin/Tunic-Win64.exe", "/lib/we/wallpaper32.exe"];
        let taken = take_with(&db, &found, finds(), Look::Add, &types, &running);
        assert_eq!((taken.games.len(), taken.offered), (1, 0));
        assert_eq!(waiting(&db), ["/lib/tunic/Tunic.exe"]);
    }

    #[test]
    fn a_removed_game_never_comes() {
        let db = Database::open_in_memory().unwrap();
        let game = library_game(&db, "/lib/a/a.exe", "/lib/a", "epic");
        games::delete_game(&db, &game.id).unwrap();
        let taken = take_with(
            &db,
            &FoundGames::default(),
            vec![candidate("/lib/a/a.exe", "/lib/a")],
            Look::Add,
            &HashMap::new(),
            &["/lib/a/a.exe"],
        );
        assert_eq!((taken.games.len(), taken.offered), (0, 0));
    }

    #[test]
    fn an_ask_holds_until_covered() {
        let again = LookAgain::default();
        again.ask_for("tunic".into());
        let asked = again.begin();
        assert!(!again.take(), "the look about to run answers it");
        // A look that did not read every launcher covers nothing and runs
        // again while the program waits.
        again.wait(Some(Duration::from_millis(1)));
        assert_eq!(again.open(), asked);
        again.ask_for("hades".into());
        again.covered(&asked, vec!["/riot".into()], SystemTime::now());
        assert_eq!(again.open(), HashSet::from(["hades".into()]));
        assert_eq!(again.libraries(), (1, vec!["/riot".into()]));
        again.ask();
        again.ask();
        again.wait(None);
        again.begin();
        assert!(!again.take(), "two asks make one look");
    }

    #[test]
    fn launcher_folders_hold_their_games() {
        let mut riot = candidate("/riot/VALORANT/VALORANT.exe", "/riot/VALORANT");
        riot.source = "riot".into();
        let mut league = candidate("/riot/League/League.exe", "/riot/League");
        league.source = "riot".into();
        let scan = DiscoveredGame {
            source: "folder_scan".into(),
            ..candidate("/scan/x/x.exe", "/scan/x")
        };
        let steam = steam(
            "/lib/steamapps/common/Tunic/Tunic.exe",
            "/lib/steamapps/common/Tunic",
            1,
        );
        let whole_drive = candidate("/Game.exe", "/");
        assert_eq!(
            libraries_of(&[riot, league, scan, steam, whole_drive]),
            ["/riot"]
        );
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
