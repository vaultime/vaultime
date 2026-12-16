// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::{GameChoice, MergeGame, Plan, Planned, SOURCE};
use crate::constants::ANDROID_SOURCE;
use crate::db::connection::Database;
use crate::db::models::Game;
use crate::db::repo::games;
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeSet, HashMap, HashSet};

/// The games of the incoming sessions that are not here yet, each with the
/// game of this PC it most likely is, or the game it counts as: the one it
/// counts as there, or for a phone game of another device the game of its
/// app, see `app_targets`, which also says the games here that count as one
/// that comes in from now on.
pub(super) fn games_coming(
    local: &Database,
    staged: &Database,
    sessions: &[Planned],
) -> Result<Coming> {
    let this = ledger::this_device().ok();
    let ours = games::list_local_games(local)?;
    let local_links = games::links(local)?;
    let shown_here = |id: &String| local_links.get(id).unwrap_or(id).clone();
    let here = games::list_all_games(local)?;
    let known: HashSet<String> = here.iter().map(|game| game.id.clone()).collect();
    let titles_here: HashMap<&str, &str> = here
        .iter()
        .map(|game| (game.id.as_str(), game.title.as_str()))
        .collect();
    let coming = coming_games(sessions, &known);
    let by_launcher: HashMap<(String, String), String> = ours
        .iter()
        .filter_map(|game| {
            Some((
                (game.launcher_source.clone()?, games::launcher_id(game)?),
                game.id.clone(),
            ))
        })
        .collect();
    // A stand-in's title says only that its row was missing, see
    // `db::dangling`, so it matches no game by title.
    let by_title: HashMap<String, String> = ours
        .iter()
        .filter(|game| !games::is_stand_in(game))
        .map(|game| (comparable_title(&game.title), game.id.clone()))
        .collect();
    let theirs = games::list_all_games(staged)?;
    let their_titles: HashMap<String, String> = theirs
        .iter()
        .map(|game| (game.id.clone(), game.title.clone()))
        .collect();
    let their_links = games::links(staged)?;
    let mut entries = Vec::new();
    for game in theirs
        .into_iter()
        .filter(|game| coming.contains_key(&game.id))
    {
        // A phone game of another device goes by its app alone, whatever the
        // backup that brings it links it to.
        let by_app = phone_app(&game).is_some() && !of_this(&game, this.as_deref());
        // Only a link of a flat map is followed, so a backup cannot bring a
        // chain or a loop.
        let counts_as = their_links
            .get(&game.id)
            .filter(|_| !by_app)
            .filter(|there| **there != game.id && !their_links.contains_key(*there))
            .filter(|there| coming.contains_key(*there) || known.contains(*there))
            .cloned();
        let launcher_match = game
            .launcher_source
            .clone()
            .zip(games::launcher_id(&game))
            .filter(|_| !by_app)
            .and_then(|key| by_launcher.get(&key))
            .cloned();
        entries.push((game, counts_as, launcher_match));
    }
    let (apps, moved) = app_targets(&here, &local_links, &entries, this.as_deref());
    let mut games = Vec::new();
    for (game, counts_as, launcher_match) in entries {
        let (sessions, runtime_ms) = coming[&game.id];
        let same_app = phone_app(&game)
            .filter(|_| !of_this(&game, this.as_deref()))
            .and_then(|app| apps.get(&app))
            .filter(|target| **target != game.id)
            .cloned();
        let counts_as_title = match (&counts_as, &same_app) {
            (Some(there), _) => their_titles.get(there).cloned(),
            (None, Some(first)) => titles_here
                .get(shown_here(first).as_str())
                .map(|title| (*title).to_owned())
                .or_else(|| their_titles.get(first).cloned()),
            (None, None) => None,
        };
        // A match may be an install that counts as another game here, which
        // is then the game to suggest.
        let (suggested_game_id, suggested_because) = match launcher_match {
            _ if counts_as.is_some() || same_app.is_some() => (None, None),
            Some(id) => (Some(shown_here(&id)), Some("launcher".to_owned())),
            None if games::is_stand_in(&game) => (None, None),
            None => match by_title.get(&comparable_title(&game.title)) {
                Some(id) => (Some(shown_here(id)), Some("title".to_owned())),
                None => (None, None),
            },
        };
        games.push(MergeGame {
            counts_as_title,
            hidden: false,
            same_app: same_app.is_some(),
            counts_as: counts_as.or(same_app),
            game_id: game.id,
            title: game.title,
            launcher_source: game.launcher_source,
            sessions,
            runtime_ms,
            suggested_game_id,
            suggested_because,
        });
    }
    mark_hidden(&mut games, local, staged, &their_links, shown_here)?;
    games.sort_by_key(|game| std::cmp::Reverse(game.runtime_ms));
    let new_games = games.iter().map(|game| game.game_id.clone()).collect();
    Ok(Coming {
        games,
        new_games,
        moved,
    })
}

/// Marks the games that come along that show as a hidden game, see
/// `Hidden::shows`, with `their_links` the backup's links, and leaves out
/// their titles, as the preview names those only in a count.
fn mark_hidden(
    games: &mut [MergeGame],
    local: &Database,
    staged: &Database,
    their_links: &HashMap<String, String>,
    shown_here: impl Fn(&String) -> String,
) -> Result<()> {
    let hidden = Hidden {
        here: local.with_conn(hidden_ids)?,
        there: staged.with_conn(hidden_ids)?,
    };
    for game in games {
        game.hidden = hidden.shows(game, their_links.get(&game.game_id), &shown_here);
        if game.hidden {
            game.title.clear();
            game.counts_as_title = None;
        }
    }
    Ok(())
}

/// The games the library leaves out as hidden, here and in the backup.
struct Hidden {
    here: HashSet<String>,
    there: HashSet<String>,
}

impl Hidden {
    /// Whether `game`, which comes along, shows as a hidden game: itself
    /// there, the game the backup links it to, `linked_there`, also one the
    /// merge does not follow, or the game it counts as or most likely is,
    /// there or here, where it shows as the game `shown_here` gives. Its
    /// title would then name a hidden game.
    fn shows(
        &self,
        game: &MergeGame,
        linked_there: Option<&String>,
        shown_here: impl Fn(&String) -> String,
    ) -> bool {
        [
            Some(&game.game_id),
            linked_there,
            game.counts_as.as_ref(),
            game.suggested_game_id.as_ref(),
        ]
        .into_iter()
        .flatten()
        .any(|id| {
            self.there.contains(id) || self.here.contains(id) || self.here.contains(&shown_here(id))
        })
    }
}

/// The games of `conn` the library leaves out as hidden, by the row that
/// shows them, and those not there yet whose choice to hide them waits
/// there, see `choices`.
fn hidden_ids(conn: &Connection) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM games WHERE is_hidden = 1
         UNION SELECT game_id FROM game_choices
         WHERE choice = 'hidden' AND value = '1' AND game_id NOT IN (SELECT id FROM games)",
    )?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Links the games `replaced`, stand-ins that took the rows a backup holds,
/// by their app where they are phone games of another device, as
/// `games_coming` links a phone game that comes along, see `app_targets`.
/// One the player linked already stays as it is, and so does a pair the
/// player unlinked. Returns the games whose link changed, and the games
/// here that show the app as one of them from now on, each with that one,
/// whose cover goes along, see `copy::carry_over`.
pub(super) fn link_replaced_apps(conn: &Connection, replaced: &[String]) -> Result<Relinked> {
    let this = ledger::this_device().ok();
    let links = games::links_in(conn)?;
    let (coming, here): (Vec<Game>, Vec<Game>) = games::list_all_games_in(conn)?
        .into_iter()
        .partition(|game| replaced.contains(&game.id));
    let entries: Vec<(Game, Option<String>, Option<String>)> = coming
        .into_iter()
        .filter(|game| !links.contains_key(&game.id) && !of_this(game, this.as_deref()))
        .filter(|game| phone_app(game).is_some())
        .map(|game| (game, None, None))
        .collect();
    if entries.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let (apps, moved) = app_targets(&here, &links, &entries, this.as_deref());
    let mut made: Vec<(String, String)> = entries
        .iter()
        .filter_map(|(game, ..)| {
            let target = apps.get(&phone_app(game)?)?;
            (*target != game.id).then(|| (game.id.clone(), target.clone()))
        })
        .collect();
    made.extend(moved.iter().cloned());
    let mut changed = Vec::new();
    let mut carried = Vec::new();
    for (game, target) in made {
        if removed_since(conn, &game, &target, i64::MIN)? {
            continue;
        }
        let clock = crate::db::repo::clock::next(conn)?;
        super::copy::link_as(conn, &game, &target, clock)?;
        if moved.contains(&(game.clone(), target.clone())) {
            carried.push((game.clone(), target.clone()));
        }
        changed.extend([game, target]);
    }
    Ok((changed, carried))
}

/// What `link_replaced_apps` changed: the games whose link changed, and the
/// games that show their app as another one from now on, each with that
/// one.
pub(super) type Relinked = (Vec<String>, Vec<(String, String)>);

/// The sessions and the runtime each game that is not here yet comes with.
fn coming_games(sessions: &[Planned], known: &HashSet<String>) -> HashMap<String, (usize, i64)> {
    let mut coming: HashMap<String, (usize, i64)> = HashMap::new();
    for planned in sessions {
        if !known.contains(&planned.session.game_id) {
            let entry = coming.entry(planned.session.game_id.clone()).or_default();
            entry.0 += 1;
            entry.1 += planned.session.runtime_ms;
        }
    }
    coming
}

/// What `games_coming` finds.
pub(super) struct Coming {
    pub(super) games: Vec<MergeGame>,
    pub(super) new_games: HashSet<String>,
    pub(super) moved: Vec<(String, String)>,
}

/// The package of a phone game.
fn phone_app(game: &Game) -> Option<String> {
    (game.launcher_source.as_deref() == Some(ANDROID_SOURCE))
        .then(|| games::launcher_id(game))
        .flatten()
        .filter(|package| !package.is_empty())
}

/// Whether a game names this device as the one it came from, as games of
/// this device do in the backup of another one.
fn of_this(game: &Game, this: Option<&str>) -> bool {
    this.is_some() && game.origin_device_id.as_deref() == this
}

/// The game each phone game of another device that comes in counts as, by
/// its package, so every device shows the app once: the game the app is
/// shown as here when that is a game of this device, the one of a phone game
/// of its own first, else the first phone game of the app from another
/// device by when it was added, here or coming along, as merges copy that
/// time unchanged. So which game shows the app never depends on the way or
/// the order its games came by. When the first one of the games shown as
/// the app here and those that come along is another than the game shown,
/// as for one that comes along or links made before this rule, the game
/// shown counts as it from now on, with the games that counted as that one,
/// each pair returned apart. Games the player unlinked stay apart. A game
/// of this device's own coming back never counts.
fn app_targets(
    here: &[Game],
    links: &HashMap<String, String>,
    coming: &[(Game, Option<String>, Option<String>)],
    this: Option<&str>,
) -> (HashMap<String, String>, Vec<(String, String)>) {
    let shown = |id: &str| links.get(id).map_or(id, String::as_str).to_owned();
    let ours: HashSet<&str> = here
        .iter()
        .filter(|game| game.origin_device_id.is_none() || of_this(game, this))
        .map(|game| game.id.as_str())
        .collect();
    let arriving: Vec<&Game> = coming
        .iter()
        .map(|(game, ..)| game)
        .filter(|game| !of_this(game, this))
        .collect();
    let apps: BTreeSet<String> = arriving.iter().filter_map(|game| phone_app(game)).collect();
    let mut targets = HashMap::new();
    let mut moved = Vec::new();
    for app in apps {
        let here_of_app = of_app(here.iter(), &app);
        let shown_ours = here_of_app
            .iter()
            .filter(|game| ours.contains(game.id.as_str()))
            .chain(
                here_of_app
                    .iter()
                    .filter(|game| !ours.contains(game.id.as_str())),
            )
            .map(|game| shown(&game.id))
            .find(|target| ours.contains(target.as_str()));
        let first_coming = of_app(arriving.iter().copied(), &app)[0];
        let target = match (shown_ours, here_of_app.first()) {
            (Some(target), _) => target,
            (None, Some(first_here)) => {
                let target = shown(&first_here.id);
                // The app counts as another game here already, as before
                // this rule, and follows it.
                if here_of_app.iter().all(|game| game.id != target) {
                    target
                } else {
                    let first = here_of_app
                        .iter()
                        .copied()
                        .filter(|game| shown(&game.id) == target)
                        .chain(std::iter::once(first_coming))
                        .min_by(|a, b| added(a).cmp(&added(b)))
                        .unwrap_or(first_coming);
                    if first.id != target {
                        moved.push((target, first.id.clone()));
                    }
                    first.id.clone()
                }
            }
            (None, None) => first_coming.id.clone(),
        };
        targets.insert(app, target);
    }
    (targets, moved)
}

/// The phone games of `app` among `games`, the first added first.
fn of_app<'a>(games: impl Iterator<Item = &'a Game>, app: &str) -> Vec<&'a Game> {
    let mut list: Vec<&Game> = games
        .filter(|game| phone_app(game).as_deref() == Some(app))
        .collect();
    list.sort_by(|a, b| added(a).cmp(&added(b)));
    list
}

/// When a game was added, by the time of the device that added it, with
/// its id for two added at once.
fn added(game: &Game) -> (&str, &str) {
    (&game.created_at, &game.id)
}

/// Takes the links the backup's library holds between games of PCs, and the
/// removals of links it records, inside the transaction of the merge, so
/// every device shows such games as one game whatever the order their
/// backups came in, unless the player removed that link somewhere later by
/// the logical clock, see `db::repo::clock`. A removal voids every link of
/// its two games made before it, here too, and a link made again after it
/// counts. Of two links of one game, the one made last counts. A game of
/// this device stays the game the other counts as, the way the player links
/// here, and links never chain. Phone games link by their app alone. Returns
/// the games shown for games whose link changed, whose play is worked out
/// again after the merge.
pub(super) fn take_links(conn: &Connection) -> Result<Vec<String>> {
    let mut changed = take_removals(conn, SOURCE)?;
    changed.extend(take_made(conn, SOURCE)?);
    changed.sort();
    changed.dedup();
    Ok(changed)
}

/// Whether `id` is a phone game here, which links by its app alone.
fn is_phone_game(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT launcher_source IS ?2 FROM main.games WHERE id = ?1",
            params![id, ANDROID_SOURCE],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// Whether the player removed the link of `one` and `other` on any device
/// at `clock` or after it.
fn removed_since(conn: &Connection, one: &str, other: &str, clock: i64) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT clock >= ?3 FROM main.game_unlinks
             WHERE game_id = min(?1, ?2) AND other_game_id = max(?1, ?2)",
            params![one, other, clock],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// Takes the removals of the library attached as `schema`, a backup's or
/// that of the database a rescue set aside, and drops the links here they
/// void. Returns the games of those links.
pub(in crate::backup) fn take_removals(conn: &Connection, schema: &str) -> Result<Vec<String>> {
    conn.execute(
        &format!(
            "INSERT INTO main.game_unlinks (game_id, other_game_id, clock, device_id)
             SELECT game_id, other_game_id, clock, device_id FROM {schema}.game_unlinks
             WHERE game_id < other_game_id
             ON CONFLICT(game_id, other_game_id) DO UPDATE
                 SET clock = excluded.clock, device_id = excluded.device_id
                 WHERE excluded.clock > main.game_unlinks.clock"
        ),
        [],
    )?;
    let here: Vec<(String, String, i64)> = {
        let mut stmt =
            conn.prepare("SELECT game_id, linked_game_id, clock FROM main.game_links")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut changed = Vec::new();
    for (game, target, clock) in here {
        if !is_phone_game(conn, &game)?
            && !is_phone_game(conn, &target)?
            && removed_since(conn, &game, &target, clock)?
        {
            conn.execute("DELETE FROM main.game_links WHERE game_id = ?1", [&game])?;
            changed.extend([target, game]);
        }
    }
    Ok(changed)
}

/// Takes the links of the library attached as `schema`, see
/// `take_removals`, that no removal voids and that are newer than the link
/// of their game here. Returns the games now shown for them.
pub(in crate::backup) fn take_made(conn: &Connection, schema: &str) -> Result<Vec<String>> {
    let this = ledger::this_device().ok();
    let origin = |id: &str| -> Result<Option<Option<String>>> {
        conn.query_row(
            "SELECT origin_device_id FROM main.games WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
    };
    let theirs: Vec<(String, String, i64)> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT game_id, linked_game_id, clock FROM {schema}.game_links
             ORDER BY clock, game_id"
        ))?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // Only a link of a flat map counts, as Vaultime writes no other, so a
    // backup cannot bring a chain or a loop.
    let linked_there: HashSet<String> = theirs.iter().map(|(game, ..)| game.clone()).collect();
    let mut changed = Vec::new();
    for (game, target, clock) in theirs {
        let (Some(game_origin), Some(target_origin)) = (origin(&game)?, origin(&target)?) else {
            continue;
        };
        if game == target
            || linked_there.contains(&target)
            || is_phone_game(conn, &game)?
            || is_phone_game(conn, &target)?
            || removed_since(conn, &game, &target, clock)?
        {
            continue;
        }
        let ours = |origin: &Option<String>| origin.is_none() || *origin == this;
        let (from, to) = if ours(&game_origin) && !ours(&target_origin) {
            (target, game)
        } else {
            (game, target)
        };
        let shown = games::shown_id(conn, &to)?;
        if games::shown_id(conn, &from)? == shown {
            continue;
        }
        let made_here: Option<i64> = conn
            .query_row(
                "SELECT clock FROM main.game_links WHERE game_id = ?1",
                [&from],
                |row| row.get(0),
            )
            .optional()?;
        if made_here.is_some_and(|made| made >= clock) {
            continue;
        }
        conn.execute("DELETE FROM main.game_links WHERE game_id = ?1", [&from])?;
        // Links that move along count as made with this one.
        conn.execute(
            "UPDATE main.game_links SET linked_game_id = ?2, clock = MAX(clock, ?3)
             WHERE linked_game_id = ?1",
            params![from, shown, clock],
        )?;
        conn.execute(
            "INSERT INTO main.game_links (game_id, linked_game_id, clock) VALUES (?1, ?2, ?3)",
            params![from, shown, clock],
        )?;
        changed.push(shown);
    }
    Ok(changed)
}

/// A title as compared: lowercase, letters and digits only.
fn comparable_title(title: &str) -> String {
    title
        .chars()
        .filter(|char| char.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The links the player chose, checked, and whether there is one: each from
/// a game that comes in to a game of this PC that counts as no other game.
/// The games here that count as a game that comes in from now on follow it
/// with the games that counted as them. A game that counts as
/// another one on its PC, or a phone game another device's game of its app,
/// follows that game: it counts as what that game counts as here, or as
/// that game itself, so every device shows one game.
pub(super) fn chosen_links(
    db: &Database,
    plan: &Plan,
    choices: &[GameChoice],
) -> Result<(Vec<(String, String)>, bool)> {
    let local_links = games::links(db)?;
    let ours: HashSet<String> = games::list_local_games(db)?
        .into_iter()
        .map(|game| game.id)
        .filter(|id| !local_links.contains_key(id))
        .collect();
    let following: HashMap<&str, &str> = plan
        .preview
        .games
        .iter()
        .filter_map(|game| Some((game.game_id.as_str(), game.counts_as.as_deref()?)))
        .collect();
    let mut chosen: HashMap<&str, &str> = HashMap::new();
    for choice in choices {
        let Some(linked) = &choice.linked_game_id else {
            continue;
        };
        if following.contains_key(choice.game_id.as_str()) {
            continue;
        }
        if !plan.new_games.contains(&choice.game_id) || !ours.contains(linked) {
            return Err(VaultimeError::Invalid(
                concat!(
                    "A game can only be linked to a game of this ",
                    device!(),
                    "."
                )
                .into(),
            ));
        }
        chosen.insert(&choice.game_id, linked);
    }
    let mut links: Vec<(String, String)> = chosen
        .iter()
        .map(|(game, linked)| ((*game).to_owned(), (*linked).to_owned()))
        .collect();
    for (game, there) in &following {
        // A game it follows may follow a game of its app in turn, which
        // follows nothing, so the map stays flat.
        let there = following.get(there).copied().unwrap_or(*there);
        let target = if plan.new_games.contains(there) {
            chosen.get(there).copied().unwrap_or(there)
        } else {
            local_links.get(there).map_or(there, String::as_str)
        };
        links.push(((*game).to_owned(), target.to_owned()));
    }
    for (old, new) in &plan.moved {
        let target = chosen.get(new.as_str()).copied().unwrap_or(new);
        links.push((old.clone(), target.to_owned()));
    }
    Ok((links, !chosen.is_empty()))
}
