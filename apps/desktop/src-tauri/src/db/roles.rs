// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What every table and setting is to backups, restores and the page, in
//! one place: what a restore does with it, how an automatic backup's
//! fingerprint reads it, whether it stays with a PC and whether the page
//! may change it. A table or setting without an entry here fails a test,
//! so a new one always gets a decision.

use crate::constants::{
    APPEARANCE_ACCENT_SETTING, APPEARANCE_GAME_SETTING, APPEARANCE_GROUND_SETTING,
    APPEARANCE_MODE_SETTING, ARTWORK_BACKFILL_SETTING, AUTO_BACKUP_ENABLED_SETTING,
    AUTO_BACKUP_FOLDER_SETTING, AUTO_DISCOVER_SETTING, AWAY_TIMER_SETTING,
    BACKGROUND_ACTIVE_SETTING, BACKGROUND_BLUR_SETTING, BACKGROUND_DIM_SETTING,
    BACKGROUND_SOURCE_SETTING, CLOSE_TO_TRAY_SETTING, CLOUD_AUTO_BACKUP_SETTING,
    CLOUD_BACKUP_SETTING, CLOUD_LINK_TRUST_SETTING, CLOUD_MISSED_ARTWORK_SETTING,
    CLOUD_SERVER_SETTING, CLOUD_UPLOADED_SETTING, FOUND_GAMES_ADDED_SETTING,
    IDLE_THRESHOLD_SETTING, JOURNAL_SCREENSHOTS_SETTING, LAUNCHER_IDS_BACKFILL_SETTING,
    LIBRARY_GROUP_SETTING, LIBRARY_SORT_SETTING, MERGED_BACKUPS_SETTING, MERGED_HEADS_SETTING,
    MONTH_RECAP_PUT_AWAY_SETTING, PAUSE_NOTICE_HIDDEN_SETTING, PLAY_SLICES_TRUST_SETTING,
    PLAY_SLICES_VERSION_SETTING, PLAYER_CHANGES_SETTING, SYNC_FOLDER_SEALED_SETTING,
    SYNC_FOLDER_SETTING, SYNC_RECOVERY_UNCONFIRMED_SETTING, TEXT_SIZE_SETTING,
    USAGE_CLOCK_GUESS_SETTING, USAGE_READ_CLOCK_SETTING, USAGE_READ_PACKAGES_SETTING,
    USAGE_READ_UNTIL_SETTING, WHATS_NEW_SEEN_SETTING, WINDOW_LOOK_SETTING, WINDOW_SIZE_SETTING,
};

/// What a restore does with a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Restore {
    /// Takes the backup's rows in place of this PC's.
    Copied,
    /// Empties it, as the restore works it out again from the others before
    /// it commits.
    Rebuilt,
    /// Keeps this PC's rows.
    Kept,
    /// Keeps this PC's rows, which a backup of this PC restored into a new
    /// database brings back, like the settings of `Scope::ThisPc`.
    ThisPc,
}

/// How the fingerprint of an automatic backup reads a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fingerprint {
    /// Every row.
    EveryRow,
    /// By its newest rows or their number, or not at all, see `fingerprint`.
    Otherwise,
}

pub(crate) struct Table {
    pub(crate) name: &'static str,
    pub(crate) restore: Restore,
    pub(crate) fingerprint: Fingerprint,
    /// False for this PC's own rows, which a backup leaves out.
    pub(crate) in_backups: bool,
}

const fn table(
    name: &'static str,
    restore: Restore,
    fingerprint: Fingerprint,
    in_backups: bool,
) -> Table {
    Table {
        name,
        restore,
        fingerprint,
        in_backups,
    }
}

/// Every table, parents before the tables whose foreign keys name them.
/// Session events and ledger entries only grow, sessions change only with
/// one of those, the slices and spans are a cache, the programs seen running
/// stay on this PC, and each backup adds to the history of backups, so the
/// fingerprint reads them otherwise.
const TABLES: &[Table] = &[
    table("devices", Restore::Copied, Fingerprint::EveryRow, true),
    table("games", Restore::Copied, Fingerprint::EveryRow, true),
    table("game_links", Restore::Copied, Fingerprint::EveryRow, true),
    table("game_unlinks", Restore::Copied, Fingerprint::EveryRow, true),
    table("game_choices", Restore::Copied, Fingerprint::EveryRow, true),
    table(
        "earlier_playtime",
        Restore::Copied,
        Fingerprint::EveryRow,
        true,
    ),
    table("game_assets", Restore::Copied, Fingerprint::EveryRow, true),
    table(
        "game_status_changes",
        Restore::Copied,
        Fingerprint::EveryRow,
        true,
    ),
    table("sessions", Restore::Copied, Fingerprint::Otherwise, true),
    table(
        "session_events",
        Restore::Copied,
        Fingerprint::Otherwise,
        true,
    ),
    table(
        "session_notes",
        Restore::Copied,
        Fingerprint::EveryRow,
        true,
    ),
    table("settings", Restore::Copied, Fingerprint::EveryRow, true),
    table(
        "backup_snapshots",
        Restore::Copied,
        Fingerprint::Otherwise,
        true,
    ),
    table(
        "ignored_programs",
        Restore::Copied,
        Fingerprint::EveryRow,
        true,
    ),
    table(
        "ledger_entries",
        Restore::Copied,
        Fingerprint::Otherwise,
        true,
    ),
    table(
        "play_slices",
        Restore::Rebuilt,
        Fingerprint::Otherwise,
        true,
    ),
    table("play_spans", Restore::Rebuilt, Fingerprint::Otherwise, true),
    table(
        "offered_programs",
        Restore::ThisPc,
        Fingerprint::EveryRow,
        true,
    ),
    table(
        "offered_launcher_games",
        Restore::ThisPc,
        Fingerprint::EveryRow,
        true,
    ),
    table(
        "seen_programs",
        Restore::Kept,
        Fingerprint::Otherwise,
        false,
    ),
    table("_migrations", Restore::Kept, Fingerprint::EveryRow, true),
];

/// The tables a restore does `restore` with, parents first.
pub(crate) fn tables_restored(restore: Restore) -> impl DoubleEndedIterator<Item = &'static str> {
    TABLES
        .iter()
        .filter(move |table| table.restore == restore)
        .map(|table| table.name)
}

/// The tables whose rows a backup leaves out.
pub(crate) fn tables_left_out_of_backups() -> impl Iterator<Item = &'static str> {
    TABLES
        .iter()
        .filter(|table| !table.in_backups)
        .map(|table| table.name)
}

/// Whether the fingerprint reads every row of `name`. A table this version
/// does not know is read whole, which can only make a backup more likely.
pub(crate) fn fingerprint_reads_every_row(name: &str) -> bool {
    TABLES
        .iter()
        .find(|table| table.name == name)
        .is_none_or(|table| table.fingerprint == Fingerprint::EveryRow)
}

/// Where a setting's value goes in a backup and a restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// With the library: a restore takes the backup's value.
    Library,
    /// With this PC: a restore keeps the local value, so a backup cannot
    /// send the daily backups or their copies to a folder of its choosing,
    /// the window and its text keep sizes made for this screen, and cloud
    /// backup and its server stay as this PC's sign-in has them.
    ThisPc,
    /// The look, which stays with this PC like the background picture that
    /// backups leave out. A PC that never chose one takes the backup's, so a
    /// new PC looks like the one it came from.
    Look,
    /// Dropped by a restore, as the next start works it out again.
    Rebuilt,
}

pub(crate) struct Setting {
    pub(crate) key: &'static str,
    pub(crate) scope: Scope,
    /// The page may change it. The others belong to the core.
    pub(crate) page: bool,
    /// The tracker keeps it with the library until the revision moves.
    pub(crate) tracker: bool,
}

const fn setting(key: &'static str, scope: Scope, page: bool, tracker: bool) -> Setting {
    Setting {
        key,
        scope,
        page,
        tracker,
    }
}

const SETTINGS: &[Setting] = &[
    setting(IDLE_THRESHOLD_SETTING, Scope::Library, true, true),
    setting(BACKGROUND_ACTIVE_SETTING, Scope::Library, true, true),
    setting(CLOSE_TO_TRAY_SETTING, Scope::Library, true, false),
    setting(AUTO_BACKUP_ENABLED_SETTING, Scope::Library, true, false),
    setting(AUTO_BACKUP_FOLDER_SETTING, Scope::ThisPc, true, false),
    setting(CLOUD_AUTO_BACKUP_SETTING, Scope::Library, true, false),
    setting(CLOUD_BACKUP_SETTING, Scope::ThisPc, true, false),
    setting(CLOUD_SERVER_SETTING, Scope::ThisPc, true, false),
    setting(CLOUD_UPLOADED_SETTING, Scope::ThisPc, false, false),
    setting(CLOUD_MISSED_ARTWORK_SETTING, Scope::ThisPc, false, false),
    setting(CLOUD_LINK_TRUST_SETTING, Scope::Rebuilt, false, false),
    setting(LIBRARY_SORT_SETTING, Scope::Library, true, false),
    setting(LIBRARY_GROUP_SETTING, Scope::Library, true, false),
    setting(AUTO_DISCOVER_SETTING, Scope::Library, true, false),
    setting(JOURNAL_SCREENSHOTS_SETTING, Scope::Library, true, false),
    setting(APPEARANCE_MODE_SETTING, Scope::Look, true, false),
    setting(APPEARANCE_GROUND_SETTING, Scope::Look, true, false),
    setting(APPEARANCE_ACCENT_SETTING, Scope::Look, true, false),
    setting(BACKGROUND_DIM_SETTING, Scope::Look, true, false),
    setting(BACKGROUND_BLUR_SETTING, Scope::Look, true, false),
    setting(BACKGROUND_SOURCE_SETTING, Scope::Look, true, false),
    setting(APPEARANCE_GAME_SETTING, Scope::Look, true, false),
    setting(WHATS_NEW_SEEN_SETTING, Scope::ThisPc, true, false),
    setting(PAUSE_NOTICE_HIDDEN_SETTING, Scope::ThisPc, true, false),
    setting(MONTH_RECAP_PUT_AWAY_SETTING, Scope::ThisPc, true, false),
    setting(USAGE_CLOCK_GUESS_SETTING, Scope::ThisPc, false, false),
    setting(SYNC_FOLDER_SETTING, Scope::ThisPc, false, false),
    setting(SYNC_FOLDER_SEALED_SETTING, Scope::ThisPc, false, false),
    setting(
        SYNC_RECOVERY_UNCONFIRMED_SETTING,
        Scope::ThisPc,
        false,
        false,
    ),
    setting(WINDOW_SIZE_SETTING, Scope::ThisPc, false, false),
    setting(TEXT_SIZE_SETTING, Scope::ThisPc, true, false),
    setting(WINDOW_LOOK_SETTING, Scope::ThisPc, false, false),
    setting(AWAY_TIMER_SETTING, Scope::ThisPc, false, false),
    setting(FOUND_GAMES_ADDED_SETTING, Scope::ThisPc, false, false),
    setting(USAGE_READ_UNTIL_SETTING, Scope::Rebuilt, false, false),
    setting(USAGE_READ_CLOCK_SETTING, Scope::Rebuilt, false, false),
    setting(USAGE_READ_PACKAGES_SETTING, Scope::Rebuilt, false, false),
    setting(PLAY_SLICES_VERSION_SETTING, Scope::Rebuilt, false, false),
    setting(PLAY_SLICES_TRUST_SETTING, Scope::Rebuilt, false, false),
    setting(ARTWORK_BACKFILL_SETTING, Scope::Library, false, false),
    setting(LAUNCHER_IDS_BACKFILL_SETTING, Scope::Library, false, false),
    setting(MERGED_BACKUPS_SETTING, Scope::Library, false, false),
    setting(MERGED_HEADS_SETTING, Scope::Library, false, false),
    setting(PLAYER_CHANGES_SETTING, Scope::Library, false, false),
];

/// The settings of `scope`.
pub(crate) fn settings_of(scope: Scope) -> impl Iterator<Item = &'static str> {
    SETTINGS
        .iter()
        .filter(move |setting| setting.scope == scope)
        .map(|setting| setting.key)
}

/// The settings that stay with a PC, the look among them.
pub(crate) fn settings_of_this_pc() -> impl Iterator<Item = &'static str> {
    settings_of(Scope::ThisPc).chain(settings_of(Scope::Look))
}

/// Whether the page may change `key`. Same as `SETTINGS` in
/// `lib/settings.ts`.
pub fn page_may_set(key: &str) -> bool {
    SETTINGS
        .iter()
        .any(|setting| setting.page && setting.key == key)
}

/// Whether the tracker keeps `key` with the library.
pub(crate) fn tracker_keeps(key: &str) -> bool {
    SETTINGS
        .iter()
        .any(|setting| setting.tracker && setting.key == key)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::db::connection::Database;

    #[test]
    fn every_table_has_one_role() {
        let db = Database::open_in_memory().unwrap();
        let tables: BTreeSet<String> = db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT name FROM sqlite_master
                     WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                )?;
                let names = stmt
                    .query_map([], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(names)
            })
            .unwrap();
        let named: Vec<&str> = TABLES.iter().map(|table| table.name).collect();
        let unique: BTreeSet<String> = named.iter().map(|name| (*name).to_owned()).collect();
        assert_eq!(unique.len(), named.len(), "a table is named twice");
        assert_eq!(unique, tables);
    }

    #[test]
    fn every_setting_has_one_role() {
        let declared: BTreeSet<&str> = include_str!("../constants.rs")
            .split("_SETTING: &str =")
            .skip(1)
            .filter_map(|rest| rest.split('"').nth(1))
            .collect();
        let named: Vec<&str> = SETTINGS.iter().map(|setting| setting.key).collect();
        let unique: BTreeSet<&str> = named.iter().copied().collect();
        assert_eq!(unique.len(), named.len(), "a setting is named twice");
        assert_eq!(unique, declared);
    }

    #[test]
    fn page_lists_changeable_settings() {
        let source = include_str!("../../../src/lib/settings.ts");
        let start = source.find("export const SETTINGS = {").unwrap();
        let block = &source[start..start + source[start..].find("} as const;").unwrap()];
        let listed: Vec<&str> = block
            .lines()
            .filter_map(|line| line.split_once("(\""))
            .filter_map(|(_, rest)| rest.split_once('"'))
            .map(|(key, _)| key)
            .collect();
        let unique: BTreeSet<&str> = listed.iter().copied().collect();
        assert_eq!(unique.len(), listed.len(), "a key twice in SETTINGS");
        let page: BTreeSet<&str> = SETTINGS
            .iter()
            .filter(|setting| setting.page)
            .map(|setting| setting.key)
            .collect();
        assert_eq!(unique, page);
    }

    #[test]
    fn parent_tables_come_first() {
        // Tables come after every table their foreign keys name.
        let db = Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT \"table\" FROM pragma_foreign_key_list(?1)")?;
            for (position, table) in TABLES.iter().enumerate() {
                let parents = stmt
                    .query_map([table.name], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for parent in parents {
                    let at = TABLES.iter().position(|table| table.name == parent);
                    assert!(
                        at.is_some_and(|at| at < position),
                        "{} names {parent}",
                        table.name
                    );
                }
            }
            Ok(())
        })
        .unwrap();
    }
}
