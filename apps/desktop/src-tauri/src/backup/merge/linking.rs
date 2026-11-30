// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::{GameChoice, MergeGame, Plan, Planned};
use crate::db::connection::Database;
use crate::db::repo::games;
use crate::error::{Result, VaultimeError};
use std::collections::{HashMap, HashSet};

/// The games of the incoming sessions that are not here yet, each with the
/// game of this PC it most likely is, or the game it counts as there.
pub(super) fn games_coming(
    local: &Database,
    staged: &Database,
    sessions: &[Planned],
) -> Result<(Vec<MergeGame>, HashSet<String>)> {
    let ours = games::list_local_games(local)?;
    let local_links = games::links(local)?;
    let shown_here = |id: &String| local_links.get(id).unwrap_or(id).clone();
    let known: HashSet<String> = games::list_all_games(local)?
        .into_iter()
        .map(|game| game.id)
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
    let mut games = Vec::new();
    for game in theirs
        .into_iter()
        .filter(|game| coming.contains_key(&game.id))
    {
        let (sessions, runtime_ms) = coming[&game.id];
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
            .and_then(|key| by_launcher.get(&key));
        // A match may be an install that counts as another game here, which
        // is then the game to suggest.
        let (suggested_game_id, suggested_because) = match launcher_match {
            _ if counts_as.is_some() => (None, None),
            Some(id) => (Some(shown_here(id)), Some("launcher".to_owned())),
            None => match by_title.get(&comparable_title(&game.title)) {
                Some(id) => (Some(shown_here(id)), Some("title".to_owned())),
                None => (None, None),
            },
        };
        games.push(MergeGame {
            counts_as_title: counts_as
                .as_ref()
                .and_then(|there| their_titles.get(there).cloned()),
            counts_as,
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

/// A title as compared: lowercase, letters and digits only.
fn comparable_title(title: &str) -> String {
    title
        .chars()
        .filter(|char| char.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The links the player chose, checked: each from a game that comes in to a
/// game of this PC that counts as no other game. A game that counts as
/// another one on its PC follows that game: it counts as what that game
/// counts as here, or as that game itself, so both PCs show one game.
pub(super) fn chosen_links(
    db: &Database,
    plan: &Plan,
    choices: &[GameChoice],
) -> Result<Vec<(String, String)>> {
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
    for (game, there) in following {
        let target = if plan.new_games.contains(there) {
            chosen.get(there).copied().unwrap_or(there)
        } else {
            local_links.get(there).map_or(there, String::as_str)
        };
        links.push((game.to_owned(), target.to_owned()));
    }
    Ok(links)
}
