// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::{GameChoice, MergeGame, Plan, Planned};
use crate::constants::ANDROID_SOURCE;
use crate::db::connection::Database;
use crate::db::models::Game;
use crate::db::repo::games;
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger;
use std::collections::{HashMap, HashSet};

/// The games of the incoming sessions that are not here yet, each with the
/// game of this PC it most likely is, or the game it counts as: the one it
/// counts as there, or for a phone game the first game of other devices of
/// the same app, see `first_of_each_app`.
pub(super) fn games_coming(
    local: &Database,
    staged: &Database,
    sessions: &[Planned],
) -> Result<(Vec<MergeGame>, HashSet<String>)> {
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
    let mut coming: HashMap<String, (usize, i64)> = HashMap::new();
    for planned in sessions {
        if !known.contains(&planned.session.game_id) {
            let entry = coming.entry(planned.session.game_id.clone()).or_default();
            entry.0 += 1;
            entry.1 += planned.session.runtime_ms;
        }
    }
    let by_launcher: HashMap<(String, String), String> = ours
        .iter()
        .filter_map(|game| {
            Some((
                (game.launcher_source.clone()?, games::launcher_id(game)?),
                game.id.clone(),
            ))
        })
        .collect();
    let by_title: HashMap<String, String> = ours
        .iter()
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
        // Only a link of a flat map is followed, so a backup cannot bring a
        // chain or a loop.
        let counts_as = their_links
            .get(&game.id)
            .filter(|there| **there != game.id && !their_links.contains_key(*there))
            .filter(|there| coming.contains_key(*there) || known.contains(*there))
            .cloned();
        let launcher_match = game
            .launcher_source
            .clone()
            .zip(games::launcher_id(&game))
            .and_then(|key| by_launcher.get(&key))
            .cloned();
        entries.push((game, counts_as, launcher_match));
    }
    let apps = first_of_each_app(&here, &entries, this.as_deref());
    let mut games = Vec::new();
    for (game, counts_as, launcher_match) in entries {
        let (sessions, runtime_ms) = coming[&game.id];
        let same_app = phone_app(&game)
            .filter(|_| !of_this(&game, this.as_deref()))
            .filter(|_| counts_as.is_none() && launcher_match.is_none())
            .and_then(|app| apps.get(&app))
            .filter(|first| **first != game.id)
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
            None => match by_title.get(&comparable_title(&game.title)) {
                Some(id) => (Some(shown_here(id)), Some("title".to_owned())),
                None => (None, None),
            },
        };
        games.push(MergeGame {
            counts_as_title,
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
    games.sort_by_key(|game| std::cmp::Reverse(game.runtime_ms));
    let new_games = games.iter().map(|game| game.game_id.clone()).collect();
    Ok((games, new_games))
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
/// its package: the first one of another device here, else the first that
/// comes along and counts as no other game, so every device shows the app
/// once. A game of this device's own, here or coming back, never counts.
fn first_of_each_app(
    here: &[Game],
    coming: &[(Game, Option<String>, Option<String>)],
    this: Option<&str>,
) -> HashMap<String, String> {
    let mut known: Vec<&Game> = here
        .iter()
        .filter(|game| game.origin_device_id.is_some() && !of_this(game, this))
        .collect();
    let mut arriving: Vec<&Game> = coming
        .iter()
        .filter(|(game, counts_as, matched)| {
            counts_as.is_none() && matched.is_none() && !of_this(game, this)
        })
        .map(|(game, ..)| game)
        .collect();
    for list in [&mut known, &mut arriving] {
        list.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    }
    let mut first = HashMap::new();
    for game in known.into_iter().chain(arriving) {
        if let Some(app) = phone_app(game) {
            first.entry(app).or_insert_with(|| game.id.clone());
        }
    }
    first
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
/// a game that comes in to a game of this PC that counts as no other game. A game that counts as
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
    Ok((links, !chosen.is_empty()))
}
