// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What happens when Vaultime cannot start: the database of a newer version,
//! a damaged database file or a migration that failed. The player decides
//! before anything changes, and a database set aside stays next to the new
//! one, so nothing is lost. The play of this device it holds beyond the
//! backup comes along as far as it reads and checks out, see
//! `backup::restore_after_damage`. A file beside the database says that such
//! a start runs, so the next one puts back what a cut short one set aside,
//! see `undo_cut_short`, instead of going on with an empty library.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use log::{error, info, warn};
use rusqlite::{Connection, ErrorCode, OpenFlags};

use crate::AppContext;
use crate::assets::AssetManager;
use crate::backup::{self, BACKUP_MANIFEST_FILE, auto};
use crate::constants::{AUTO_BACKUP_DIR, AUTO_BACKUP_FOLDER_SETTING, WEBSITE_URL};
use crate::db::connection::Database;
use crate::db::migrate;
use crate::db::repo::is_busy;
use crate::error::VaultimeError;

/// The files SQLite may keep beside a database, which it takes for those of
/// whatever database stands there. A new one has a rollback journal until it
/// is in WAL mode.
const DATABASE_SIDE_FILES: [&str; 3] = ["-wal", "-shm", "-journal"];
/// The file beside the database that holds the stamp of the one set aside
/// while a start from a backup runs.
const RESTORING: &str = ".restoring";

/// Why Vaultime does not start after all.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// The player chose to quit.
    Declined,
    /// What to tell the player before quitting.
    Fatal(String),
}

/// Puts back the database that a start from a backup had set aside when it
/// was cut short, as by a power cut or a kill, so this start asks again.
/// One whose backup already went in, which happens at once, stays.
pub fn undo_cut_short(db_path: &Path) -> Result<(), Stop> {
    let marker = with_suffix(db_path, RESTORING);
    let failed = |problem: std::io::Error| {
        Stop::Fatal(format!(
            "A start from a backup was cut short, and Vaultime could not put its database back. {problem}\n\nA program such as a sync tool or a virus scanner may hold a file in {}. Close it, or wait a moment, and start Vaultime again.",
            db_path.parent().unwrap_or(db_path).display()
        ))
    };
    let stamp = match fs::read_to_string(&marker) {
        Ok(stamp) => stamp,
        Err(problem) if problem.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(problem) => return Err(failed(problem)),
    };
    // Cut short as it was written, it names none, and nothing moved yet.
    if !stamp.is_empty() && stamp.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        let aside = aside_path(db_path, &stamp);
        let finished = aside.exists()
            && holds_a_device(db_path).map_err(|problem| failed(std::io::Error::other(problem)))?;
        if finished {
            info!("the last start from a backup was cut short once the backup was in");
        } else {
            warn!("the last start from a backup was cut short, so the database goes back");
            put_back(&aside, db_path).map_err(failed)?;
        }
    }
    fs::remove_file(&marker).map_err(failed)
}

/// Whether a device is registered in the database at `db_path`, as in every
/// one a restore finished, and in none it only began. Fails while another
/// program holds it, which tells neither.
fn holds_a_device(db_path: &Path) -> rusqlite::Result<bool> {
    if !db_path.exists() {
        return Ok(false);
    }
    // For writing, as the one cut short may have changes to take in first.
    let held =
        Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_WRITE).and_then(|conn| {
            conn.query_row("SELECT EXISTS(SELECT 1 FROM devices)", [], |row| row.get(0))
        });
    match held {
        Err(error)
            if is_busy(&error) || error.sqlite_error_code() == Some(ErrorCode::CannotOpen) =>
        {
            Err(error)
        }
        held => Ok(held.unwrap_or(false)),
    }
}

/// Opens the database. When it does not open, `ask` decides whether to set
/// it aside and start from the newest automatic backup. Returns the
/// database and, after a restore, what to tell the player.
pub fn open_database(
    context: &AppContext,
    assets: &AssetManager,
    db_path: &Path,
    ask: impl FnOnce(&str, &Path) -> bool,
) -> Result<(Database, Option<String>), Stop> {
    let failure = match Database::open(db_path) {
        Ok(database) => return Ok((database, None)),
        Err(failure) => failure,
    };
    error!("the database did not open: {failure}");
    // Nothing is wrong with a database another program holds, so it is not
    // set aside for an older backup.
    if matches!(failure, VaultimeError::Busy(_)) {
        return Err(Stop::Fatal(format!(
            "Another program is using Vaultime's database, like a sync tool or a virus scanner, or your account may not write to it. Close that program or wait a moment, then start Vaultime again.\n\nThe database is {}.",
            db_path.display()
        )));
    }

    let readable = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok();
    if let Some(newer) = readable
        .as_ref()
        .and_then(|conn| migrate::newer_migration(conn).ok().flatten())
    {
        return Err(Stop::Fatal(format!(
            "This Vaultime is older than the one that last used its data (it added {newer}). Install the newest Vaultime from {WEBSITE_URL} and start it again."
        )));
    }
    let folder = backup_folder(readable.as_ref(), &context.app_dir);
    // Closed before the file is set aside, which Windows refuses while open.
    drop(readable);

    let mut reason = failure.user_message();
    if !reason.ends_with('.') {
        reason.push('.');
    }
    let Some(newest) = auto::newest_to_recover(&context.app_dir, &folder, &context.device_id)
    else {
        let data = context.app_dir.join(AUTO_BACKUP_DIR);
        let looked = if folder == data {
            folder.display().to_string()
        } else {
            format!("{} or {}", folder.display(), data.display())
        };
        return Err(Stop::Fatal(format!(
            "Vaultime could not open its database. {reason}\n\nThere is no automatic backup in {looked} to start from. The database is {}.",
            db_path.display()
        )));
    };
    if !ask(&reason, &newest) {
        return Err(Stop::Declined);
    }
    // The restore signs with this device's key, which may wait for the
    // credential store. The player just agreed to it, so the store may ask.
    if let Err(problem) = crate::integrity::ledger::hold_key_as_player() {
        return Err(Stop::Fatal(format!(
            "The automatic backup of {} did not restore. {}\n\nNothing changed. The database is {}.",
            saved_at(&newest),
            problem.user_message(),
            db_path.display()
        )));
    }

    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let marker = with_suffix(db_path, RESTORING);
    let aside = write_marker(&marker, &stamp)
        .and_then(|()| set_aside(db_path, &stamp))
        .map_err(|problem| {
            // What did not go back yet goes with the next start.
            if put_back(&aside_path(db_path, &stamp), db_path).is_ok() {
                let _ = fs::remove_file(&marker);
            }
            Stop::Fatal(format!(
                "Vaultime could not set its database aside. {problem}\n\nNothing changed. The database is {}.",
                db_path.display()
            ))
        })?;
    match restore_into_new(context, assets, db_path, &newest, &aside) {
        Ok((database, rescued)) => {
            // One left behind is read by the next start, which finds the
            // restored database.
            if let Err(problem) = fs::remove_file(&marker) {
                warn!("could not remove {}: {problem}", marker.display());
            }
            info!(
                "started from {} after the database did not open, the old one is {}, {rescued:?}",
                newest.display(),
                aside.display()
            );
            Ok((database, Some(started_note(&newest, &aside, &rescued))))
        }
        Err(problem) => {
            let now = match put_back(&aside, db_path) {
                Ok(()) => {
                    let _ = fs::remove_file(&marker);
                    format!("Nothing changed. The database is {}.", db_path.display())
                }
                Err(undo) => {
                    warn!("the database did not go back: {undo}");
                    format!(
                        "The database is kept as {}, and the next start puts it back.",
                        aside.display()
                    )
                }
            };
            Err(Stop::Fatal(format!(
                "The automatic backup of {} did not restore. {}\n\n{now}",
                saved_at(&newest),
                problem.user_message(),
            )))
        }
    }
}

/// The question `open_database` asks before it starts from `backup`.
pub fn restore_question(reason: &str, backup: &Path) -> String {
    format!(
        "Vaultime could not open its database. {reason}\n\nIt can set the database aside and start from the newest automatic backup, saved {}. It then takes in the play recorded after that from the database set aside, as far as it still reads and passes its checks. The rest stays only in the database set aside.\n\nWhen another program may be using the file, quit and start Vaultime again later.",
        saved_at(backup)
    )
}

/// What the player reads after a start from `backup` in place of the
/// database now at `aside`, of which `rescued` came along.
fn started_note(backup: &Path, aside: &Path, rescued: &backup::Rescued) -> String {
    let saved = saved_at(backup);
    let started = match rescued.taken {
        0 => format!("Vaultime started from the automatic backup of {saved}."),
        1 => format!(
            "Vaultime started from the automatic backup of {saved} and took in the session recorded after it from the database it could not open."
        ),
        taken => format!(
            "Vaultime started from the automatic backup of {saved} and took in the {taken} sessions recorded after it from the database it could not open."
        ),
    };
    let rest = match (&rescued.problem, rescued.left) {
        (Some(problem), _) => format!(
            " Play recorded after the backup stays only in the database it could not open. {}.",
            problem.trim_end_matches('.')
        ),
        (None, 0) => String::new(),
        (None, 1) => " One session recorded after it did not read or did not pass its checks and stays only there.".to_owned(),
        (None, left) => format!(
            " {left} sessions recorded after it did not read or did not pass their checks and stay only there."
        ),
    };
    let removed = match rescued.removed {
        0 => String::new(),
        1 => " One session removed after the backup stays removed.".to_owned(),
        removed => format!(" {removed} sessions removed after the backup stay removed."),
    };
    let cut_short = if rescued.cut_short {
        " Part of the database it could not open did not read, so more play, notes or other changes may stay only there."
    } else {
        ""
    };
    format!(
        "{started}{rest}{removed}{cut_short}\n\nThe database it could not open is kept as {}.",
        aside.display()
    )
}

/// Where automatic backups go, read from the database that did not open
/// where it still answers.
fn backup_folder(readable: Option<&Connection>, app_dir: &Path) -> PathBuf {
    readable
        .and_then(|conn| {
            conn.query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [AUTO_BACKUP_FOLDER_SETTING],
                |row| row.get::<_, String>(0),
            )
            .ok()
        })
        .filter(|folder| !folder.trim().is_empty())
        .map_or_else(|| app_dir.join(AUTO_BACKUP_DIR), PathBuf::from)
}

/// When a backup finished, from its manifest, which is written last.
fn saved_at(backup: &Path) -> String {
    fs::metadata(backup.join(BACKUP_MANIFEST_FILE))
        .and_then(|metadata| metadata.modified())
        .map_or_else(
            |_| "an unknown time".into(),
            |modified| {
                DateTime::<Local>::from(modified)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            },
        )
}

/// The name of the database set aside with `stamp`.
fn aside_path(db_path: &Path, stamp: &str) -> PathBuf {
    with_suffix(db_path, &format!(".damaged-{stamp}"))
}

/// Writes the stamp of the database about to be set aside, so that it is on
/// the disk before anything moves.
fn write_marker(marker: &Path, stamp: &str) -> std::io::Result<()> {
    let mut file = fs::File::create(marker)?;
    file.write_all(stamp.as_bytes())?;
    backup::sync_written(&file)?;
    marker.parent().map_or(Ok(()), backup::sync_dir)
}

/// Renames the database with `stamp`, and its side files to match, so the
/// copy set aside opens with everything it had. The database goes last, so
/// one that stands under its new name is whole there, see `put_back`.
/// Returns that name. When one of them cannot be renamed, the ones renamed
/// already go back, so nothing changed.
fn set_aside(db_path: &Path, stamp: &str) -> std::io::Result<PathBuf> {
    let aside = aside_path(db_path, stamp);
    for suffix in DATABASE_SIDE_FILES.into_iter().chain([""]) {
        let (from, to) = (with_suffix(db_path, suffix), with_suffix(&aside, suffix));
        if !suffix.is_empty() && !from.exists() {
            continue;
        }
        if let Err(problem) = backup::move_durably(&from, &to) {
            if let Err(undo) = put_back(&aside, db_path) {
                warn!("could not put {} back: {undo}", db_path.display());
            }
            return Err(problem);
        }
    }
    Ok(aside)
}

/// Undoes `set_aside`, also one that was cut short, or this itself. While
/// the database stands under the name `aside`, every file at its old name is
/// of the new one and goes, the new one closed. Then the files set aside
/// come back, the database first, as what is at its old name after that is
/// its own.
fn put_back(aside: &Path, db_path: &Path) -> std::io::Result<()> {
    let files = || std::iter::once("").chain(DATABASE_SIDE_FILES);
    if aside.exists() {
        for suffix in files() {
            match fs::remove_file(with_suffix(db_path, suffix)) {
                Err(problem) if problem.kind() != std::io::ErrorKind::NotFound => {
                    return Err(problem);
                }
                _ => {}
            }
        }
    }
    for suffix in files() {
        let old = with_suffix(aside, suffix);
        if old.is_file() {
            backup::move_durably(&old, &with_suffix(db_path, suffix))?;
        }
    }
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", path.display()))
}

/// Restores `backup` into a new database at `db_path` with what came along
/// from the one set aside at `aside`. The new database is closed again when
/// the restore fails.
fn restore_into_new(
    context: &AppContext,
    assets: &AssetManager,
    db_path: &Path,
    backup: &Path,
    aside: &Path,
) -> crate::error::Result<(Database, backup::Rescued)> {
    let database = Database::open(db_path)?;
    // A restore keeps the settings that stay with a PC from the database it
    // replaces, here a new one without any. A backup of this PC has them.
    if backup::inspect_local_backup(&database, backup)?.source_device_id == context.device_id {
        backup::take_device_settings(&database, backup)?;
    }
    let rescued = backup::restore_after_damage(&database, assets, context, backup, aside)?;
    Ok((database, rescued))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> crate::test_support::Scratch {
        let root = crate::test_support::scratch("recovery");
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// A data folder whose database holds one finished session and has an
    /// automatic backup of it.
    fn played_and_backed_up() -> (
        crate::test_support::Scratch,
        AppContext,
        AssetManager,
        PathBuf,
    ) {
        crate::integrity::ledger::act_as(Some(&crate::integrity::ledger::test_pc("test-device")));
        let root = folder();
        let context = AppContext {
            app_dir: root.to_path_buf(),
            device_id: "test-device".into(),
            app_version: "0.1.0".into(),
        };
        let assets = AssetManager::new(context.app_dir.join(crate::constants::ASSET_CACHE_DIR));
        let db_path = context.app_dir.join(crate::constants::DATABASE_FILE);
        let db = Database::open(&db_path).unwrap();
        crate::db::repo::devices::ensure_device(&db, &context.device_id, "test", "0.1.0").unwrap();
        let game = crate::db::repo::games::create_game(
            &db,
            &crate::db::models::CreateGame {
                title: "Rescued".into(),
                executable_path: Some("rescued.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let session =
            crate::db::repo::sessions::create_session(&db, &game.id, &context.device_id).unwrap();
        crate::db::repo::sessions::end_session(
            &db,
            &session.id,
            60_000,
            60_000,
            0,
            crate::integrity::STATUS_LOCAL,
        )
        .unwrap();
        crate::db::repo::settings::set_setting(&db, crate::constants::WINDOW_SIZE_SETTING, "large")
            .unwrap();
        auto::back_up_now(&db, &assets, &context).unwrap();
        (root, context, assets, db_path)
    }

    fn damage(db_path: &Path) {
        fs::write(db_path, "this is no database").unwrap();
        for suffix in DATABASE_SIDE_FILES {
            let _ = fs::remove_file(with_suffix(db_path, suffix));
        }
    }

    #[test]
    fn damaged_database_set_aside() {
        // The newest automatic backup takes its place.
        let (_scratch, context, assets, db_path) = played_and_backed_up();
        damage(&db_path);

        let mut asked = None;
        let (database, note) = open_database(&context, &assets, &db_path, |reason, backup| {
            asked = Some((reason.to_owned(), backup.to_path_buf()));
            true
        })
        .unwrap();
        let (reason, backup) = asked.unwrap();
        assert!(reason.contains("not a database"), "{reason}");
        assert!(backup.starts_with(context.app_dir.join(AUTO_BACKUP_DIR)));
        let restored = crate::db::repo::sessions::list_all_sessions(&database).unwrap();
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].runtime_ms, 60_000);
        assert_eq!(restored[0].integrity_status, crate::integrity::STATUS_LOCAL);
        // The window size stays with this PC, as in the backup.
        assert_eq!(
            crate::db::repo::settings::get_setting(
                &database,
                crate::constants::WINDOW_SIZE_SETTING
            )
            .unwrap()
            .as_deref(),
            Some("large")
        );
        let note = note.unwrap();
        let aside: Vec<_> = fs::read_dir(&context.app_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".damaged-"))
            .collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(
            fs::read_to_string(aside[0].path()).unwrap(),
            "this is no database"
        );
        assert!(note.contains(&*aside[0].path().to_string_lossy()), "{note}");
        assert!(
            note.contains("stays only in the database it could not open. Its file does not read"),
            "{note}"
        );
        drop(database);
        fs::remove_dir_all(&context.app_dir).unwrap();
    }

    /// Play after the backup of `played_and_backed_up`: a session that ended
    /// after it and a session still running. Returns their ids.
    fn played_after_the_backup(db_path: &Path, device: &str) -> [String; 2] {
        use crate::db::repo::sessions;
        let db = Database::open(db_path).unwrap();
        let game = &sessions::list_all_sessions(&db).unwrap()[0].game_id;
        let ended = sessions::create_session(&db, game, device).unwrap();
        sessions::end_session(
            &db,
            &ended.id,
            90_000,
            90_000,
            0,
            crate::integrity::STATUS_LOCAL,
        )
        .unwrap();
        let running = sessions::create_session(&db, game, device).unwrap();
        [ended.id, running.id]
    }

    /// Keeps the database at `db_path` from opening while it still reads, as
    /// a migration that fails does, after `change`.
    fn fail_migrations(db_path: &Path, change: &str) {
        Connection::open(db_path)
            .unwrap()
            .execute_batch(&format!(
                "{change} DELETE FROM _migrations WHERE name = (SELECT MIN(name) FROM _migrations);"
            ))
            .unwrap();
    }

    #[test]
    fn start_takes_in_newer_play() {
        let (_scratch, context, assets, db_path) = played_and_backed_up();
        let [ended, running] = played_after_the_backup(&db_path, &context.device_id);
        fail_migrations(&db_path, "");

        let (database, note) = open_database(&context, &assets, &db_path, |_, _| true).unwrap();
        let note = note.unwrap();
        assert!(
            note.contains(
                "took in the 2 sessions recorded after it from the database it could not open."
            ),
            "{note}"
        );
        let ids: Vec<String> = crate::db::repo::sessions::list_all_sessions(&database)
            .unwrap()
            .into_iter()
            .map(|session| session.id)
            .collect();
        assert!(ids.contains(&ended) && ids.contains(&running), "{ids:?}");
    }

    #[test]
    fn note_counts_unchecked_play() {
        let (_scratch, context, assets, db_path) = played_and_backed_up();
        let [ended, _] = played_after_the_backup(&db_path, &context.device_id);
        // Raised by hand, so the row no longer matches its events.
        fail_migrations(
            &db_path,
            &format!("UPDATE sessions SET runtime_ms = runtime_ms * 10 WHERE id = '{ended}';"),
        );

        let (_database, note) = open_database(&context, &assets, &db_path, |_, _| true).unwrap();
        let note = note.unwrap();
        assert!(
            note.contains(
                "and took in the session recorded after it from the database it could not open. One session recorded after it did not read or did not pass its checks and stays only there."
            ),
            "{note}"
        );
    }

    #[test]
    fn note_tells_unread_part() {
        let rescued = backup::Rescued {
            cut_short: true,
            ..backup::Rescued::default()
        };
        // Also where no session came, so it names the database it means.
        let note = started_note(Path::new("backup"), Path::new("aside"), &rescued);
        assert!(
            note.contains("Part of the database it could not open did not read, so more play, notes or other changes may stay only there."),
            "{note}"
        );
    }

    #[test]
    fn declined_restore_changes_nothing() {
        // A restore that fails changes nothing either.
        let (_scratch, context, assets, db_path) = played_and_backed_up();
        damage(&db_path);
        let files = |dir: &Path| {
            let mut names: Vec<_> = fs::read_dir(dir)
                .unwrap()
                .filter_map(Result::ok)
                .map(|entry| entry.file_name())
                .collect();
            names.sort();
            names
        };
        let before = files(&context.app_dir);

        let declined = open_database(&context, &assets, &db_path, |_, _| false).err();
        assert_eq!(declined, Some(Stop::Declined));
        assert_eq!(files(&context.app_dir), before);

        // A backup whose database was no database when it was made checks
        // out, but does not restore.
        let backup =
            auto::newest_complete(&context.app_dir.join(AUTO_BACKUP_DIR), &context.device_id)
                .unwrap();
        fs::write(backup.join(crate::constants::DATABASE_FILE), "damaged too").unwrap();
        crate::backup::testing::reseal(&backup);
        let failed = open_database(&context, &assets, &db_path, |_, _| true).err();
        assert!(
            matches!(&failed, Some(Stop::Fatal(message)) if message.contains("did not restore")),
            "{failed:?}"
        );
        assert_eq!(files(&context.app_dir), before);
        assert_eq!(fs::read_to_string(&db_path).unwrap(), "this is no database");
        fs::remove_dir_all(&context.app_dir).unwrap();
    }

    #[test]
    fn broken_backup_yields_to_older() {
        let (_scratch, context, assets, db_path) = played_and_backed_up();
        let backups = context.app_dir.join(AUTO_BACKUP_DIR);
        let first = auto::newest_complete(&backups, &context.device_id).unwrap();
        {
            let db = Database::open(&db_path).unwrap();
            let game = crate::db::repo::games::list_all_games(&db).unwrap()[0]
                .id
                .clone();
            let session =
                crate::db::repo::sessions::create_session(&db, &game, &context.device_id).unwrap();
            crate::db::repo::sessions::end_session(
                &db,
                &session.id,
                60_000,
                60_000,
                0,
                crate::integrity::STATUS_LOCAL,
            )
            .unwrap();
            auto::back_up_now(&db, &assets, &context).unwrap();
        }
        // The newest lost the end of its database, as in a power cut.
        let newest = auto::newest_complete(&backups, &context.device_id).unwrap();
        assert_ne!(newest, first);
        let database = newest.join(crate::constants::DATABASE_FILE);
        let length = fs::metadata(&database).unwrap().len();
        fs::File::options()
            .write(true)
            .open(&database)
            .unwrap()
            .set_len(length / 2)
            .unwrap();
        damage(&db_path);

        let mut asked = None;
        let (database, _) = open_database(&context, &assets, &db_path, |_, backup| {
            asked = Some(backup.to_path_buf());
            true
        })
        .unwrap();
        assert_eq!(asked, Some(first));
        assert_eq!(
            crate::db::repo::sessions::list_all_sessions(&database)
                .unwrap()
                .len(),
            1
        );
        drop(database);
        fs::remove_dir_all(&context.app_dir).unwrap();
    }

    #[test]
    fn newer_database_never_replaced() {
        let (_scratch, context, assets, db_path) = played_and_backed_up();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute(
                "INSERT INTO _migrations (name) VALUES ('9999_from_a_newer_version')",
                [],
            )
            .unwrap();
        }
        let refused = open_database(&context, &assets, &db_path, |_, _| {
            panic!("a newer database must not be offered for a restore")
        })
        .err();
        assert!(
            matches!(&refused, Some(Stop::Fatal(message)) if message.contains("older than the one")),
            "{refused:?}"
        );
        fs::remove_dir_all(&context.app_dir).unwrap();
    }

    #[test]
    fn without_backup_names_database_path() {
        // No automatic backup exists, so the database stays as it is.
        let root = folder();
        let context = AppContext {
            app_dir: root.to_path_buf(),
            device_id: "test-device".into(),
            app_version: "0.1.0".into(),
        };
        let assets = AssetManager::new(context.app_dir.join(crate::constants::ASSET_CACHE_DIR));
        let db_path = context.app_dir.join(crate::constants::DATABASE_FILE);
        damage(&db_path);
        let stopped = open_database(&context, &assets, &db_path, |_, _| true).err();
        assert!(
            matches!(&stopped, Some(Stop::Fatal(message)) if message.contains("no automatic backup")),
            "{stopped:?}"
        );
        assert_eq!(fs::read_to_string(&db_path).unwrap(), "this is no database");
        fs::remove_dir_all(&context.app_dir).unwrap();
    }

    #[test]
    fn data_folder_backups_stay_offered() {
        // The backup folder the player picked is away.
        let (_scratch, context, assets, db_path) = played_and_backed_up();
        let away = context.app_dir.join("away");
        {
            let db = Database::open(&db_path).unwrap();
            crate::db::repo::settings::set_setting(
                &db,
                AUTO_BACKUP_FOLDER_SETTING,
                &away.to_string_lossy(),
            )
            .unwrap();
        }
        // The migrations then run again and fail, while the database answers.
        Connection::open(&db_path)
            .unwrap()
            .execute("DELETE FROM _migrations", [])
            .unwrap();

        let mut asked = None;
        let (database, _) = open_database(&context, &assets, &db_path, |_, backup| {
            asked = Some(backup.to_path_buf());
            true
        })
        .unwrap();
        assert!(
            asked
                .unwrap()
                .starts_with(context.app_dir.join(AUTO_BACKUP_DIR))
        );
        assert_eq!(
            crate::db::repo::sessions::list_all_sessions(&database)
                .unwrap()
                .len(),
            1
        );
        drop(database);

        // With no backup in either folder, it names both.
        for backup in fs::read_dir(context.app_dir.join(AUTO_BACKUP_DIR)).unwrap() {
            fs::remove_dir_all(backup.unwrap().path()).unwrap();
        }
        {
            let db = Database::open(&db_path).unwrap();
            crate::db::repo::settings::set_setting(
                &db,
                AUTO_BACKUP_FOLDER_SETTING,
                &away.to_string_lossy(),
            )
            .unwrap();
        }
        Connection::open(&db_path)
            .unwrap()
            .execute("DELETE FROM _migrations", [])
            .unwrap();
        let stopped = open_database(&context, &assets, &db_path, |_, _| true).err();
        assert!(
            matches!(&stopped, Some(Stop::Fatal(message))
                if message.contains(&*away.to_string_lossy())
                    && message.contains(&*context.app_dir.join(AUTO_BACKUP_DIR).to_string_lossy())),
            "{stopped:?}"
        );
        fs::remove_dir_all(&context.app_dir).unwrap();
    }

    #[test]
    fn set_aside_database_returns_whole() {
        let root = folder();
        let db_path = root.join("vaultime.db");
        fs::write(&db_path, "damaged").unwrap();
        fs::write(with_suffix(&db_path, "-wal"), "log").unwrap();

        let aside = set_aside(&db_path, "20261020T000000Z").unwrap();
        assert!(!db_path.exists());
        assert_eq!(fs::read_to_string(&aside).unwrap(), "damaged");
        assert_eq!(
            fs::read_to_string(with_suffix(&aside, "-wal")).unwrap(),
            "log"
        );

        // A new database that failed to restore goes, the old one returns.
        fs::write(&db_path, "new").unwrap();
        fs::write(with_suffix(&db_path, "-shm"), "new").unwrap();
        put_back(&aside, &db_path).unwrap();
        assert_eq!(fs::read_to_string(&db_path).unwrap(), "damaged");
        assert_eq!(
            fs::read_to_string(with_suffix(&db_path, "-wal")).unwrap(),
            "log"
        );
        assert!(!with_suffix(&db_path, "-shm").exists());
        assert!(!aside.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cut_short_start_asks_again() {
        let (_scratch, context, assets, db_path) = played_and_backed_up();
        damage(&db_path);
        fs::write(with_suffix(&db_path, "-wal"), "log").unwrap();
        let marker = with_suffix(&db_path, RESTORING);
        let stamp = "20261020T000000Z";
        let read = |suffix: &str| fs::read_to_string(with_suffix(&db_path, suffix)).ok();
        let whole = || {
            assert_eq!(read("").as_deref(), Some("this is no database"));
            assert_eq!(read("-wal").as_deref(), Some("log"));
            assert!(read("-shm").is_none());
            assert!(read("-journal").is_none());
            assert!(!marker.exists());
            assert!(!aside_path(&db_path, stamp).exists());
        };

        // Down before anything moved, with the stamp on the disk or not.
        for written in [stamp, ""] {
            write_marker(&marker, written).unwrap();
            undo_cut_short(&db_path).unwrap();
            whole();
        }
        // Down between the log and the database.
        write_marker(&marker, stamp).unwrap();
        let aside = aside_path(&db_path, stamp);
        fs::rename(with_suffix(&db_path, "-wal"), with_suffix(&aside, "-wal")).unwrap();
        undo_cut_short(&db_path).unwrap();
        whole();
        // Down with a new database that holds nothing yet.
        write_marker(&marker, stamp).unwrap();
        set_aside(&db_path, stamp).unwrap();
        drop(Database::open(&db_path).unwrap());
        fs::write(with_suffix(&db_path, "-shm"), "new").unwrap();
        undo_cut_short(&db_path).unwrap();
        whole();
        // Down in the first write of the new one, whose journal SQLite
        // would play back into whatever database stands beside it.
        write_marker(&marker, stamp).unwrap();
        set_aside(&db_path, stamp).unwrap();
        fs::write(&db_path, "").unwrap();
        fs::write(with_suffix(&db_path, "-journal"), "new").unwrap();
        undo_cut_short(&db_path).unwrap();
        whole();
        // Down as the database went back and its log did not yet.
        write_marker(&marker, stamp).unwrap();
        set_aside(&db_path, stamp).unwrap();
        fs::rename(&aside, &db_path).unwrap();
        undo_cut_short(&db_path).unwrap();
        whole();

        // So the start asks again, and what it restores stays, also when it
        // goes down right after.
        fs::remove_file(with_suffix(&db_path, "-wal")).unwrap();
        let (database, _) = open_database(&context, &assets, &db_path, |_, _| true).unwrap();
        assert!(!marker.exists());
        // As a kill leaves it, the play still in its log.
        let killed = context.app_dir.join("killed.db");
        for suffix in ["", "-wal"] {
            fs::copy(with_suffix(&db_path, suffix), with_suffix(&killed, suffix)).unwrap();
        }
        assert!(holds_a_device(&killed).unwrap());
        drop(database);
        let kept = fs::read_dir(&context.app_dir)
            .unwrap()
            .filter_map(Result::ok)
            .find_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.split_once(".damaged-").map(|(_, at)| at.to_owned())
            })
            .unwrap();
        write_marker(&marker, &kept).unwrap();
        undo_cut_short(&db_path).unwrap();
        assert!(!marker.exists());
        assert!(aside_path(&db_path, &kept).exists());
        let database = Database::open(&db_path).unwrap();
        let sessions = crate::db::repo::sessions::list_all_sessions(&database).unwrap();
        assert_eq!(sessions.len(), 1);
    }

    #[test]
    fn held_restore_is_not_undone() {
        let (_scratch, context, assets, db_path) = played_and_backed_up();
        damage(&db_path);
        drop(open_database(&context, &assets, &db_path, |_, _| true).unwrap());
        let name = |entry: fs::DirEntry| entry.file_name().to_string_lossy().into_owned();
        let stamp = fs::read_dir(&context.app_dir)
            .unwrap()
            .find_map(|entry| Some(name(entry.ok()?).split_once(".damaged-")?.1.to_owned()))
            .unwrap();
        write_marker(&with_suffix(&db_path, RESTORING), &stamp).unwrap();
        let holder = Connection::open(&db_path).unwrap();
        holder
            .execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; CREATE TABLE held (x);")
            .unwrap();
        assert!(matches!(undo_cut_short(&db_path), Err(Stop::Fatal(_))));
        holder.execute_batch("ROLLBACK;").unwrap();
        drop(holder);
        undo_cut_short(&db_path).unwrap();
        let database = Database::open(&db_path).unwrap();
        let sessions = crate::db::repo::sessions::list_all_sessions(&database).unwrap();
        assert_eq!(sessions.len(), 1);
    }

    #[test]
    fn failed_set_aside_keeps_database() {
        // The database cannot be set aside whole, as its log is in the way.
        let root = folder();
        let db_path = root.join("vaultime.db");
        fs::write(&db_path, "damaged").unwrap();
        fs::write(with_suffix(&db_path, "-wal"), "log").unwrap();
        // Something in the way of the log's new name.
        let stamp = "20261020T000000Z";
        fs::create_dir_all(root.join(format!("vaultime.db.damaged-{stamp}-wal/inside"))).unwrap();

        assert!(set_aside(&db_path, stamp).is_err());
        assert_eq!(fs::read_to_string(&db_path).unwrap(), "damaged");
        assert_eq!(
            fs::read_to_string(with_suffix(&db_path, "-wal")).unwrap(),
            "log"
        );
        assert!(!root.join(format!("vaultime.db.damaged-{stamp}")).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn held_database_offers_no_restore() {
        let (_scratch, context, assets, db_path) = played_and_backed_up();
        // A program that keeps the file to itself, so not even reading works.
        let holder = Connection::open(&db_path).unwrap();
        holder
            .execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; CREATE TABLE held (x);")
            .unwrap();
        let refused = open_database(&context, &assets, &db_path, |_, _| {
            panic!("a busy database must not be offered for a restore")
        })
        .err();
        assert!(
            matches!(&refused, Some(Stop::Fatal(message)) if message.contains("Another program")),
            "{refused:?}"
        );
        holder.execute_batch("ROLLBACK;").unwrap();
        drop(holder);
        fs::remove_dir_all(&context.app_dir).unwrap();
    }

    /// A scanner may hold the file itself, not a lock in it, and let others
    /// read it or not.
    #[cfg(windows)]
    #[test]
    fn scanned_database_offers_no_restore() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let (_scratch, context, assets, db_path) = played_and_backed_up();
        for shared in [0, FILE_SHARE_READ] {
            let holder = fs::OpenOptions::new()
                .read(true)
                .share_mode(shared)
                .open(&db_path)
                .unwrap();
            let refused = open_database(&context, &assets, &db_path, |_, _| {
                panic!("a scanned database must not be offered for a restore")
            })
            .err();
            assert!(
                matches!(&refused, Some(Stop::Fatal(message)) if message.contains("Another program")),
                "{shared}: {refused:?}"
            );
            drop(holder);
        }
        assert!(open_database(&context, &assets, &db_path, |_, _| false).is_ok());
    }

    #[test]
    fn backup_folder_read_from_database() {
        // With no database to ask, it is the data folder's own.
        let root = folder();
        let db_path = root.join("vaultime.db");
        assert_eq!(backup_folder(None, &root), root.join(AUTO_BACKUP_DIR));
        {
            let db = Database::open(&db_path).unwrap();
            crate::db::repo::settings::set_setting(&db, AUTO_BACKUP_FOLDER_SETTING, "D:\\Backups")
                .unwrap();
        }
        let conn = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(
            backup_folder(Some(&conn), &root),
            PathBuf::from("D:\\Backups")
        );
        drop(conn);
        fs::remove_dir_all(root).unwrap();
    }
}
