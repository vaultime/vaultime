// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the player chose for a game: its title, whether it is hidden, a
//! favorite, and whether it steps aside for other games. Each choice is a
//! register with the logical clock, see `clock`, so the newest change wins
//! on every device in whatever order merges bring them, the larger value
//! where two share a number. A register names its game without a reference
//! to it, as a removal of a link does, so one that comes before its game
//! waits for it.
//!
//! A game's row holds what it shows, worked out from the registers and the
//! links by `show_all`, so every reader of a game stays as it is. A game
//! and the games linked to it show the newest choice any of them got that
//! counts for others: one made since the clock, or a flag set before it. A
//! title from before never counts for another game, as nothing tells a
//! launcher's title from a rename, and a stand-in shows the title it was
//! made with, see `db::dangling`. Where none counts, a game shows its own
//! value: its register, or its row where it has none. A linked game's row
//! shows its own values, and an unlinked one shows them again. So the rows
//! follow from the registers and the links alone, the same on every device,
//! though each device keeps its own game as the one the other counts as.

use std::collections::HashMap;

use rusqlite::{Connection, params};

use crate::constants::{CHOICE_BEFORE_CLOCK, CHOICE_OWN_CLOCK};
use crate::db::models::GameMetadata;
use crate::db::repo::{clock, games};
use crate::error::{Result, VaultimeError};

/// A choice the player makes for a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Choice {
    Title,
    Hidden,
    Favorite,
    StepsAside,
}

impl Choice {
    pub(crate) const ALL: [Self; 4] = [Self::Title, Self::Hidden, Self::Favorite, Self::StepsAside];

    /// Its name in `game_choices`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Hidden => "hidden",
            Self::Favorite => "favorite",
            Self::StepsAside => "steps_aside",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|choice| choice.name() == name)
    }

    fn index(self) -> usize {
        self as usize
    }

    fn is_flag(self) -> bool {
        self != Self::Title
    }
}

/// The value of a flag in `game_choices`.
pub(crate) fn flag(on: bool) -> &'static str {
    if on { "1" } else { "0" }
}

/// A game's value of each choice, in the order of `Choice::ALL`.
pub(crate) type Values = [String; 4];

/// The values a game's row holds.
fn row_values(title: &str, hidden: bool, metadata: &GameMetadata) -> Values {
    [
        title.to_owned(),
        flag(hidden).to_owned(),
        flag(metadata.favorite).to_owned(),
        flag(metadata.steps_aside).to_owned(),
    ]
}

/// The values the row of `game_id` holds, what it shows.
pub(crate) fn shown_values(conn: &Connection, game_id: &str) -> Result<Values> {
    let (title, hidden, metadata): (String, bool, String) = conn.query_row(
        "SELECT title, is_hidden, metadata_json FROM main.games WHERE id = ?1",
        [game_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    Ok(row_values(&title, hidden, &read_metadata(&metadata)))
}

fn read_metadata(json: &str) -> GameMetadata {
    serde_json::from_str(json).unwrap_or_default()
}

/// Whether a register counts for the games linked with its game: a choice
/// made since the clock, or a flag set before it.
fn counts_for_others(choice: Choice, value: &str, clock: i64) -> bool {
    clock > 0 || (clock == CHOICE_BEFORE_CLOCK && choice.is_flag() && value == flag(true))
}

/// A register of `game_choices`.
#[derive(Debug, Clone)]
struct Register {
    value: String,
    clock: i64,
}

impl Register {
    fn newer_than(&self, other: &Self) -> bool {
        (self.clock, &self.value) > (other.clock, &other.value)
    }
}

/// A game as `show_all` reads it.
struct Row {
    id: String,
    title: String,
    hidden: bool,
    metadata_json: String,
    metadata: GameMetadata,
    origin: Option<String>,
}

/// The games, links and registers of a library, read at once.
struct Library {
    rows: Vec<Row>,
    links: HashMap<String, String>,
    registers: HashMap<(String, Choice), Register>,
}

impl Library {
    fn read(conn: &Connection) -> Result<Self> {
        let rows = {
            let mut stmt = conn.prepare(
                "SELECT id, title, is_hidden, metadata_json, origin_device_id FROM main.games",
            )?;
            let rows = stmt.query_map([], |row| {
                let metadata_json: String = row.get(3)?;
                Ok(Row {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    hidden: row.get(2)?,
                    metadata: read_metadata(&metadata_json),
                    metadata_json,
                    origin: row.get(4)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let links = {
            let mut stmt = conn.prepare("SELECT game_id, linked_game_id FROM main.game_links")?;
            let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let registers = {
            let mut stmt =
                conn.prepare("SELECT game_id, choice, value, clock FROM main.game_choices")?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })?;
            let mut registers = HashMap::new();
            for row in rows {
                let (game, choice, value, clock) = row?;
                if let Some(choice) = Choice::named(&choice) {
                    registers.insert((game, choice), Register { value, clock });
                }
            }
            registers
        };
        Ok(Self {
            rows,
            links,
            registers,
        })
    }

    fn register(&self, game: &str, choice: Choice) -> Option<&Register> {
        self.registers.get(&(game.to_owned(), choice))
    }

    /// The values `row` holds of its own: its registers, else its row. A
    /// stand-in keeps the title it was made with.
    fn own(&self, row: &Row) -> Values {
        let mut values = row_values(&row.title, row.hidden, &row.metadata);
        for choice in Choice::ALL {
            if choice == Choice::Title && row.metadata.stand_in {
                continue;
            }
            if let Some(register) = self.register(&row.id, choice) {
                values[choice.index()].clone_from(&register.value);
            }
        }
        values
    }

    /// The games linked to each game shown.
    fn members(&self) -> HashMap<&str, Vec<&str>> {
        let mut members: HashMap<&str, Vec<&str>> = HashMap::new();
        for (game, target) in &self.links {
            members
                .entry(target.as_str())
                .or_default()
                .push(game.as_str());
        }
        members
    }

    /// The newest register that counts for the set of the game shown `row`
    /// with its linked `members`, by choice, with the game it belongs to.
    fn winners<'a>(
        &'a self,
        row: &'a Row,
        members: &[&'a str],
    ) -> [Option<(&'a str, &'a Register)>; 4] {
        let mut winners: [Option<(&str, &Register)>; 4] = [None; 4];
        for choice in Choice::ALL {
            if choice == Choice::Title && row.metadata.stand_in {
                continue;
            }
            let ids = std::iter::once(row.id.as_str()).chain(members.iter().copied());
            for id in ids {
                let Some(register) = self.register(id, choice) else {
                    continue;
                };
                if !counts_for_others(choice, &register.value, register.clock) {
                    continue;
                }
                let slot = &mut winners[choice.index()];
                if slot.is_none_or(|(_, best)| register.newer_than(best)) {
                    *slot = Some((id, register));
                }
            }
        }
        winners
    }

    /// What the row of each game shows, by id.
    fn shown(&self) -> HashMap<&str, Values> {
        let members = self.members();
        let mut shown = HashMap::new();
        for row in &self.rows {
            let mut values = self.own(row);
            if !self.links.contains_key(&row.id) {
                let linked = members.get(row.id.as_str()).map_or(&[][..], Vec::as_slice);
                for (choice, winner) in Choice::ALL.into_iter().zip(self.winners(row, linked)) {
                    if let Some((_, register)) = winner {
                        values[choice.index()].clone_from(&register.value);
                    }
                }
            }
            shown.insert(row.id.as_str(), values);
        }
        shown
    }
}

/// Writes the register of `choice` of `game_id`.
fn put(conn: &Connection, game_id: &str, choice: Choice, value: &str, clock: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO main.game_choices (game_id, choice, value, clock) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(game_id, choice) DO UPDATE SET value = excluded.value, clock = excluded.clock",
        params![game_id, choice.name(), value, clock],
    )?;
    Ok(())
}

/// Records the player's `value` of `choice` for `game_id`, inside the
/// caller's transaction, which notes the player's change and runs
/// `show_all`. A flag goes to the game shown, as a status does, and so does
/// the title of a game shown. The title of a game that counts as another
/// one is its own name, which the game it counts as keeps apart from: that
/// game keeps its title by a choice of its own made right after. Returns
/// whether anything changed, as a value the game shows already records
/// nothing.
pub(crate) fn choose(
    conn: &Connection,
    game_id: &str,
    choice: Choice,
    value: &str,
) -> Result<bool> {
    if choice == Choice::Title && value.trim().is_empty() {
        return Err(VaultimeError::Invalid("A game needs a title.".into()));
    }
    // A title that differs only in the spaces around it is the same one,
    // as an edit of a game's program sends its title along.
    let same = |held: &str| match choice {
        Choice::Title => held.trim() == value.trim(),
        _ => held == value,
    };
    let shown = games::shown_id(conn, game_id)?;
    if choice.is_flag() || shown == game_id {
        if same(&shown_values(conn, &shown)?[choice.index()]) {
            return Ok(false);
        }
        put(conn, &shown, choice, value, clock::next(conn)?)?;
        return Ok(true);
    }
    // A linked game's row shows its own values.
    if same(&shown_values(conn, game_id)?[choice.index()]) {
        return Ok(false);
    }
    let kept = shown_values(conn, &shown)?;
    put(conn, game_id, choice, value, clock::next(conn)?)?;
    // A stand-in shows the title it was made with whatever is chosen, see
    // `Library::own`, so its placeholder never becomes a choice that travels,
    // and a blank title an older version left in a row is no title to keep.
    let stand_in: bool = conn.query_row(
        &format!("SELECT {} FROM games WHERE id = ?1", games::STAND_IN_SQL),
        [&shown],
        |row| row.get(0),
    )?;
    if !stand_in && !kept[choice.index()].trim().is_empty() {
        put(
            conn,
            &shown,
            choice,
            &kept[choice.index()],
            clock::next(conn)?,
        )?;
    }
    Ok(true)
}

/// After the player linked games to `target`, which showed `before`: where a
/// game of the same device as `target` that joined it would change what it
/// shows, as an install hidden or renamed while it was a game of its own,
/// `target` keeps what it showed by a choice made with the link. A game of
/// another device counts with its choices, as linking across devices is
/// for that. Runs `show_all` when it chose anything.
pub(crate) fn keep_after_link(conn: &Connection, target: &str, before: &Values) -> Result<()> {
    let library = Library::read(conn)?;
    let Some(row) = library.rows.iter().find(|row| row.id == target) else {
        return Ok(());
    };
    let this = crate::integrity::ledger::this_device().ok();
    let device = |row: &Row| row.origin.clone().or_else(|| this.clone());
    let members = library.members();
    let linked = members.get(target).map_or(&[][..], Vec::as_slice);
    let mut kept = Vec::new();
    for (choice, winner) in Choice::ALL.into_iter().zip(library.winners(row, linked)) {
        let Some((game, register)) = winner else {
            continue;
        };
        let joined = library.rows.iter().find(|other| other.id == game);
        if game != target
            && joined.is_some_and(|joined| device(joined) == device(row))
            && register.value != before[choice.index()]
        {
            kept.push(choice);
        }
    }
    for choice in &kept {
        put(
            conn,
            target,
            *choice,
            &before[choice.index()],
            clock::next(conn)?,
        )?;
    }
    if !kept.is_empty() {
        show_all(conn)?;
    }
    Ok(())
}

/// Removes the registers of `game_id`, as the player removed the game.
pub(crate) fn forget(conn: &Connection, game_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM main.game_choices WHERE game_id = ?1",
        [game_id],
    )?;
    Ok(())
}

/// Writes into every game's row what it shows, see the module, and keeps a
/// game's own value in a register of `CHOICE_OWN_CLOCK` while its row shows
/// another game's choice. Returns the games whose switch to step aside
/// changed, whose play is worked out again.
pub(crate) fn show_all(conn: &Connection) -> Result<Vec<String>> {
    let library = Library::read(conn)?;
    let shown = library.shown();
    let mut stepping = Vec::new();
    for row in &library.rows {
        let values = &shown[row.id.as_str()];
        let current = row_values(&row.title, row.hidden, &row.metadata);
        let own = library.own(row);
        for choice in Choice::ALL {
            let register = library.register(&row.id, choice);
            let kept = register.is_some_and(|register| register.clock == CHOICE_OWN_CLOCK);
            let index = choice.index();
            if values[index] != own[index] && register.is_none() {
                put(conn, &row.id, choice, &current[index], CHOICE_OWN_CLOCK)?;
            } else if values[index] == own[index] && kept {
                conn.execute(
                    "DELETE FROM main.game_choices WHERE game_id = ?1 AND choice = ?2",
                    params![row.id, choice.name()],
                )?;
            }
        }
        if *values == current {
            continue;
        }
        write_row(conn, row, values)?;
        if values[Choice::StepsAside.index()] != current[Choice::StepsAside.index()] {
            stepping.push(row.id.clone());
        }
    }
    Ok(stepping)
}

/// Writes `values` into the row of `row`, the rest of its metadata as it is.
fn write_row(conn: &Connection, row: &Row, values: &Values) -> Result<()> {
    let on = |choice: Choice| values[choice.index()] == flag(true);
    let mut metadata = row.metadata.clone();
    metadata.favorite = on(Choice::Favorite);
    metadata.steps_aside = on(Choice::StepsAside);
    let changed = metadata.favorite != row.metadata.favorite
        || metadata.steps_aside != row.metadata.steps_aside;
    let metadata_json = if changed {
        serde_json::to_string(&metadata)
            .map_err(|error| VaultimeError::Database(format!("invalid metadata json: {error}")))?
    } else {
        row.metadata_json.clone()
    };
    conn.execute(
        "UPDATE main.games SET title = ?2, is_hidden = ?3, metadata_json = ?4 WHERE id = ?1",
        params![
            row.id,
            values[Choice::Title.index()],
            on(Choice::Hidden),
            metadata_json
        ],
    )?;
    Ok(())
}

/// The register of `choice` of `game_id`, as its value and clock.
#[cfg(test)]
pub(crate) fn register(
    conn: &Connection,
    game_id: &str,
    choice: Choice,
) -> Result<Option<(String, i64)>> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .query_row(
            "SELECT value, clock FROM main.game_choices WHERE game_id = ?1 AND choice = ?2",
            params![game_id, choice.name()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::connection::Database;
    use crate::db::models::{CreateGame, UpdateGame};
    use crate::db::repo::map_db;

    fn game(db: &Database, title: &str) -> String {
        let input = CreateGame {
            title: title.into(),
            executable_path: Some(format!("/games/{title}.exe")),
            install_folder: None,
            launcher_source: None,
        };
        db.with_conn(|conn| games::create_game_in(conn, &input))
            .unwrap()
            .id
    }

    /// A game of the laptop, as a merge brings one.
    fn laptops(db: &Database, title: &str) -> String {
        let id = game(db, title);
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET origin_device_id = 'laptop' WHERE id = ?1",
                [&id],
            )
            .map_err(map_db)
        })
        .unwrap();
        id
    }

    /// A register as a merge takes it in, then the rows worked out again.
    fn arrives(db: &Database, game_id: &str, choice: Choice, value: &str, clock: i64) {
        db.with_conn(|conn| {
            put(conn, game_id, choice, value, clock)?;
            show_all(conn)
        })
        .unwrap();
    }

    fn shows(db: &Database, game_id: &str) -> Values {
        db.with_conn(|conn| shown_values(conn, game_id)).unwrap()
    }

    fn held(db: &Database, game_id: &str, choice: Choice) -> Option<(String, i64)> {
        db.with_conn(|conn| register(conn, game_id, choice))
            .unwrap()
    }

    fn rename(db: &Database, game_id: &str, title: &str) {
        let input = UpdateGame {
            title: Some(title.into()),
            executable_path: None,
            install_folder: None,
            launcher_source: None,
            is_hidden: None,
        };
        games::update_game(db, game_id, &input).unwrap();
    }

    fn hide(db: &Database, game_id: &str) {
        let input = UpdateGame {
            title: None,
            executable_path: None,
            install_folder: None,
            launcher_source: None,
            is_hidden: Some(true),
        };
        games::update_game(db, game_id, &input).unwrap();
    }

    #[test]
    fn favorite_is_clocked_choice() {
        let db = Database::open_in_memory().unwrap();
        let hades = game(&db, "Hades");
        games::set_favorite(&db, &hades, true).unwrap();
        let (value, first) = held(&db, &hades, Choice::Favorite).unwrap();
        assert_eq!(value, "1");
        assert!(first > 0);
        // The note of the player's change goes with it.
        let this = crate::integrity::ledger::this_device().unwrap();
        assert!(
            db.with_conn(|conn| crate::db::repo::settings::player_changed_on(conn, &this))
                .unwrap()
        );
        // What it shows already records nothing.
        games::set_favorite(&db, &hades, true).unwrap();
        assert_eq!(held(&db, &hades, Choice::Favorite).unwrap().1, first);
        games::set_favorite(&db, &hades, false).unwrap();
        let (value, second) = held(&db, &hades, Choice::Favorite).unwrap();
        assert_eq!(value, "0");
        assert!(second > first);
        assert!(games::set_favorite(&db, "missing", true).is_err());
    }

    #[test]
    fn empty_title_refused() {
        let db = Database::open_in_memory().unwrap();
        let hades = game(&db, "Hades");
        let input = UpdateGame {
            title: Some("  ".into()),
            executable_path: None,
            install_folder: None,
            launcher_source: None,
            is_hidden: None,
        };
        assert!(games::update_game(&db, &hades, &input).is_err());
        rename(&db, &hades, "  Hades II ");
        assert_eq!(shows(&db, &hades)[0], "Hades II");
    }

    #[test]
    fn linked_game_shows_newest_choice() {
        let db = Database::open_in_memory().unwrap();
        let (ours, theirs) = (game(&db, "Hades"), laptops(&db, "Hades"));
        games::link_game(&db, &theirs, Some(&ours)).unwrap();
        // The laptop's player made it a favorite and renamed it.
        arrives(&db, &theirs, Choice::Favorite, "1", clock::of_wall_ms(1));
        arrives(
            &db,
            &theirs,
            Choice::Title,
            "Hades (2018)",
            clock::of_wall_ms(1),
        );
        assert_eq!(shows(&db, &ours)[..3], ["Hades (2018)", "0", "1"]);
        // The linked game's row keeps its own, as its list reads it.
        assert_eq!(shows(&db, &theirs)[0], "Hades (2018)");
        // Its own title waits while the laptop's shows.
        assert_eq!(held(&db, &ours, Choice::Title).unwrap().1, CHOICE_OWN_CLOCK);

        games::set_favorite(&db, &ours, false).unwrap();
        assert_eq!(shows(&db, &ours)[2], "0");
        // Unlinked, each shows its own again.
        games::link_game(&db, &theirs, None).unwrap();
        assert_eq!(shows(&db, &ours)[..3], ["Hades", "0", "0"]);
        assert_eq!(shows(&db, &theirs)[..3], ["Hades (2018)", "0", "1"]);
        assert_eq!(held(&db, &ours, Choice::Title), None);
    }

    #[test]
    fn flag_goes_to_game_shown() {
        let db = Database::open_in_memory().unwrap();
        let (ours, theirs) = (game(&db, "Hades"), laptops(&db, "Hades"));
        games::link_game(&db, &theirs, Some(&ours)).unwrap();
        let shown = games::set_favorite(&db, &theirs, true).unwrap();
        assert_eq!(shown.id, ours);
        assert_eq!(held(&db, &ours, Choice::Favorite).unwrap().0, "1");
        assert_eq!(held(&db, &theirs, Choice::Favorite), None);
        hide(&db, &theirs);
        assert_eq!(shows(&db, &ours)[1], "1");
    }

    #[test]
    fn earlier_flag_counts_title_not() {
        let db = Database::open_in_memory().unwrap();
        let (ours, theirs) = (game(&db, "Hades"), laptops(&db, "Hades"));
        games::link_game(&db, &theirs, Some(&ours)).unwrap();
        // From a library of 0.8: a hidden flag counts for the game shown, a
        // flag cleared or a title does not.
        arrives(&db, &theirs, Choice::Hidden, "1", CHOICE_BEFORE_CLOCK);
        arrives(&db, &theirs, Choice::Favorite, "0", CHOICE_BEFORE_CLOCK);
        arrives(&db, &theirs, Choice::Title, "Old name", CHOICE_BEFORE_CLOCK);
        assert_eq!(shows(&db, &ours)[..3], ["Hades", "1", "0"]);
        // Any choice made since wins.
        arrives(&db, &theirs, Choice::Hidden, "0", clock::of_wall_ms(1));
        assert_eq!(shows(&db, &ours)[1], "0");
    }

    #[test]
    fn install_rename_keeps_game_title() {
        let db = Database::open_in_memory().unwrap();
        let (steam, gog) = (game(&db, "Cyberpunk 2077"), game(&db, "Cyberpunk 2077"));
        games::link_game(&db, &gog, Some(&steam)).unwrap();
        rename(&db, &gog, "Cyberpunk 2077 GOG");
        assert_eq!(shows(&db, &gog)[0], "Cyberpunk 2077 GOG");
        assert_eq!(shows(&db, &steam)[0], "Cyberpunk 2077");
        // The game keeps its title by a choice newer than the install's, so
        // a device that shows the install's set the other way round agrees.
        let (_, install) = held(&db, &gog, Choice::Title).unwrap();
        let (kept, game) = held(&db, &steam, Choice::Title).unwrap();
        assert_eq!(kept, "Cyberpunk 2077");
        assert!(game > install);
    }

    #[test]
    fn linking_install_keeps_shown() {
        let db = Database::open_in_memory().unwrap();
        let (steam, gog) = (game(&db, "Cyberpunk 2077"), game(&db, "Cyberpunk 2077 GOG"));
        hide(&db, &gog);
        games::set_favorite(&db, &gog, true).unwrap();
        // The laptop's copy, its own player's favorite.
        let theirs = laptops(&db, "Cyberpunk");
        arrives(&db, &theirs, Choice::Hidden, "1", clock::of_wall_ms(1));

        games::link_game(&db, &gog, Some(&steam)).unwrap();
        assert_eq!(shows(&db, &steam)[..3], ["Cyberpunk 2077", "0", "0"]);
        assert_eq!(shows(&db, &gog)[..3], ["Cyberpunk 2077 GOG", "1", "1"]);
        // A game of another device counts with its newer choices.
        let newer = db.with_conn(clock::next).unwrap();
        arrives(&db, &theirs, Choice::Favorite, "1", newer);
        games::link_game(&db, &theirs, Some(&steam)).unwrap();
        assert_eq!(shows(&db, &steam)[..3], ["Cyberpunk 2077", "0", "1"]);
    }

    #[test]
    fn stand_in_keeps_its_title() {
        let db = Database::open_in_memory().unwrap();
        let stand_in = game(&db, crate::db::dangling::STAND_IN_TITLE);
        games::change_metadata(&db, &stand_in, |metadata| metadata.stand_in = true).unwrap();
        // Its game was renamed on the device it comes from.
        arrives(&db, &stand_in, Choice::Title, "Tunic", clock::of_wall_ms(1));
        arrives(&db, &stand_in, Choice::Hidden, "1", clock::of_wall_ms(1));
        assert_eq!(
            shows(&db, &stand_in)[..2],
            [crate::db::dangling::STAND_IN_TITLE, "1"]
        );
        // An install renamed under it leaves the stand-in's placeholder home.
        let install = game(&db, "Tunic");
        games::link_game(&db, &install, Some(&stand_in)).unwrap();
        rename(&db, &install, "Tunic, demo");
        assert_eq!(
            held(&db, &stand_in, Choice::Title),
            Some(("Tunic".into(), clock::of_wall_ms(1)))
        );
        games::link_game(&db, &install, None).unwrap();
        // Named by the player, it is their game, with their title.
        rename(&db, &stand_in, "Tunic, mine");
        assert_eq!(shows(&db, &stand_in)[0], "Tunic, mine");
    }

    #[test]
    fn blank_title_survives_install_rename() {
        let db = Database::open_in_memory().unwrap();
        let (ours, install) = (game(&db, "Hades"), game(&db, "Hades, demo"));
        // A row an older version left without a title.
        db.with_conn(|conn| {
            conn.execute("UPDATE games SET title = ' ' WHERE id = ?1", [&ours])?;
            Ok(())
        })
        .unwrap();
        games::link_game(&db, &install, Some(&ours)).unwrap();
        rename(&db, &install, "Hades, the demo");
        // The game shows the install's name rather than none, and keeps its own.
        assert_eq!(shows(&db, &ours)[0], "Hades, the demo");
        assert_eq!(
            held(&db, &ours, Choice::Title),
            Some((" ".into(), CHOICE_OWN_CLOCK))
        );
    }

    #[test]
    fn program_edit_keeps_title_unchosen() {
        let db = Database::open_in_memory().unwrap();
        let id = game(&db, "Hades");
        db.with_conn(|conn| {
            conn.execute("UPDATE games SET title = ' Hades ' WHERE id = ?1", [&id])?;
            Ok(())
        })
        .unwrap();
        // The page sends the title along with a new program.
        let input = UpdateGame {
            title: Some(" Hades ".into()),
            executable_path: Some("/games/hades".into()),
            install_folder: None,
            launcher_source: None,
            is_hidden: None,
        };
        games::update_game(&db, &id, &input).unwrap();
        assert_eq!(held(&db, &id, Choice::Title), None);
    }

    #[test]
    fn deleted_game_forgets_choices() {
        let db = Database::open_in_memory().unwrap();
        let hades = game(&db, "Hades");
        games::set_favorite(&db, &hades, true).unwrap();
        assert!(games::delete_game(&db, &hades).unwrap());
        assert_eq!(held(&db, &hades, Choice::Favorite), None);
    }

    #[test]
    fn migration_keeps_flags_shown() {
        // A library of 0.8 with favorites, hidden games and a launcher, and
        // the laptop's game, whose flags say only what it showed when it came.
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::apply_before(&conn, "0028").unwrap();
        conn.execute_batch(
            r#"INSERT INTO games (id, title, is_hidden, metadata_json) VALUES
                 ('hades', 'Hades', 0, '{"favorite":true}'),
                 ('secret', 'Secret', 1, '{}'),
                 ('client', 'Client', 0, '{"steps_aside":true,"launcher_id":"1"}'),
                 ('damaged', 'Damaged', 0, 'not json'),
                 ('copy', 'Hades', 1, '{"favorite":true}');
               INSERT INTO game_links (game_id, linked_game_id) VALUES ('copy', 'hades');
               INSERT INTO devices (id, platform, app_version) VALUES ('laptop', 'linux', '0.8.0');
               INSERT INTO games (id, title, is_hidden, metadata_json, origin_device_id)
                 VALUES ('theirs', 'Celeste', 1, '{"favorite":true}', 'laptop');"#,
        )
        .unwrap();
        let rows = |conn: &Connection| -> Vec<(String, String, bool, String)> {
            let mut stmt = conn
                .prepare("SELECT id, title, is_hidden, metadata_json FROM games ORDER BY id")
                .unwrap();
            stmt.query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        let before = rows(&conn);

        crate::db::migrate::apply_before(&conn, "0029").unwrap();
        assert!(crate::backup::has_fresh_schema(&conn).unwrap());
        let mut stmt = conn
            .prepare(
                "SELECT game_id, choice, value, clock FROM game_choices ORDER BY game_id, choice",
            )
            .unwrap();
        let held: Vec<(String, String, String, i64)> = stmt
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let expected = [
            ("client", "steps_aside"),
            ("hades", "favorite"),
            ("secret", "hidden"),
        ];
        assert_eq!(
            held,
            expected.map(|(game, choice)| (
                game.into(),
                choice.into(),
                "1".into(),
                CHOICE_BEFORE_CLOCK
            ))
        );
        // What the games show stays, also once worked out again.
        show_all(&conn).unwrap();
        assert_eq!(rows(&conn), before);
    }
}
