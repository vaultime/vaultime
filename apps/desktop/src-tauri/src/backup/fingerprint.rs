// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a backup would hold, as one hash. An automatic backup of a database
//! and artwork that did not change since the last one would add nothing, so
//! it is left out.

use std::collections::HashSet;
use std::path::{Component, Path};
use std::time::UNIX_EPOCH;

use rusqlite::Connection;
use rusqlite::types::ValueRef;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::db::connection::Database;
use crate::error::{Result, VaultimeError};
use crate::hex;
use crate::integrity::ledger;

/// Whose changes a fingerprint reads.
#[derive(Clone, Copy)]
enum Scope<'a> {
    /// Everything a backup holds.
    Backup,
    /// What an upload of `device` brings the account: what it recorded or
    /// changed itself, with the keys it counts as its own, and the play of
    /// the devices outside `in_account`, the devices with a backup there.
    Upload {
        device: &'a str,
        keys: &'a HashSet<String>,
        in_account: &'a HashSet<String>,
    },
}

/// What a cloud upload of this device brings the account that
/// `in_account`, the devices with a backup there, do not hold. On a phone,
/// which syncs through its backups every few minutes over any network, the
/// play of the others that a merge brings counts only for devices without a
/// backup in the account, so it alone makes no upload due, while every
/// change of the player's counts. Elsewhere it is `of_backup`.
pub(crate) fn of_upload(
    db: &Database,
    artwork_dir: &Path,
    in_account: &HashSet<String>,
) -> Result<String> {
    if let (Ok(device), Ok(keys)) = (ledger::this_device(), ledger::own_keys())
        && db.with_conn(|conn| ledger::is_phone(conn, &device))?
    {
        return of_own_changes(db, artwork_dir, &device, &keys, in_account);
    }
    of_backup(db, artwork_dir)
}

/// What a backup of `db` and the artwork in `artwork_dir` would hold, as a
/// hash: the newest session event and ledger entry, the number of sessions,
/// every row of the other tables, settings without the time they were
/// written, and the path, size and change time of every artwork file. Read
/// before a copy, it never covers more than the copy holds.
pub(crate) fn of_backup(db: &Database, artwork_dir: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    db.with_conn(|conn| hash_tables(conn, &mut hasher, Scope::Backup))?;
    hash_files(artwork_dir, &mut hasher, None)?;
    Ok(hex::encode(&hasher.finalize()))
}

/// What `device` recorded or changed itself, read as `of_backup` reads a
/// backup: its sessions, its ledger entries but those a merge writes, its
/// own row and the artwork files of its games, the same for the devices
/// outside `in_account`, and the rest whole, as the player may link, picture,
/// mark and note the games and sessions of any device. The play that a merge
/// copies in from the devices in it leaves it as it is.
fn of_own_changes(
    db: &Database,
    artwork_dir: &Path,
    device: &str,
    keys: &HashSet<String>,
    in_account: &HashSet<String>,
) -> Result<String> {
    let scope = Scope::Upload {
        device,
        keys,
        in_account,
    };
    let mut hasher = Sha256::new();
    let games = db.with_conn(|conn| {
        hash_tables(conn, &mut hasher, scope)?;
        ids(conn, &counted_games(), &bound(scope))
    })?;
    hash_files(artwork_dir, &mut hasher, Some(&games))?;
    Ok(hex::encode(&hasher.finalize()))
}

/// The first column of every row of `query`, with what `bound` names.
fn ids(conn: &Connection, query: &str, bound: &[String]) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare(query).map_err(read_failed)?;
    let params = rusqlite::params_from_iter(named(&stmt, bound));
    stmt.query_map(params, |row| row.get::<_, String>(0))
        .map_err(read_failed)?
        .collect::<rusqlite::Result<_>>()
        .map_err(read_failed)
}

/// The values of `bound` up to the last one `stmt` names.
fn named<'a>(stmt: &rusqlite::Statement<'_>, bound: &'a [String]) -> &'a [String] {
    bound.get(..stmt.parameter_count()).unwrap_or(bound)
}

fn read_failed(error: rusqlite::Error) -> VaultimeError {
    VaultimeError::Backup(format!(
        "failed to read the database for its fingerprint: {error}"
    ))
}

/// What the queries of `scope` name: in an upload `?1` the device, `?2` the
/// devices with a backup in the account and `?3` the device's keys, both as
/// JSON arrays. Bound rather than written into them, as the hash reads the
/// queries too, so a device that joins the account changes only what they
/// find.
fn bound(scope: Scope<'_>) -> Vec<String> {
    let list = |ids: &HashSet<String>| serde_json::to_string(ids).unwrap_or_default();
    match scope {
        Scope::Backup => Vec::new(),
        Scope::Upload {
            device,
            keys,
            in_account,
        } => vec![device.to_owned(), list(in_account), list(keys)],
    }
}

/// The condition that `column` names the device of an upload or a device
/// outside the account.
fn counted(column: &str) -> String {
    format!("({column} = ?1 OR {column} NOT IN (SELECT value FROM json_each(?2)))")
}

/// The games whose artwork files an upload counts: the device's own and
/// those a merge brought from devices outside the account.
fn counted_games() -> String {
    format!(
        "SELECT id FROM games WHERE origin_device_id IS NULL OR {}",
        counted("origin_device_id")
    )
}

/// The queries that read the sessions and the ledger of `scope`.
fn history_queries(scope: Scope<'_>) -> Vec<String> {
    match scope {
        Scope::Backup => vec![
            "SELECT id, hash_self FROM session_events ORDER BY rowid DESC LIMIT 1".to_owned(),
            "SELECT key_id, sequence, hash_self FROM ledger_entries ORDER BY rowid DESC LIMIT 1"
                .to_owned(),
            "SELECT COUNT(*) FROM sessions".to_owned(),
        ],
        Scope::Upload { .. } => vec![
            format!(
                "SELECT e.id, e.hash_self FROM session_events e
                 JOIN sessions s ON s.id = e.session_id
                 WHERE {} ORDER BY e.rowid DESC LIMIT 1",
                counted("s.device_id")
            ),
            // A merge vouches for sessions it took in and trusts keys, the
            // entry types `adopted` and `trusted` of the ledger.
            "SELECT key_id, sequence, hash_self FROM ledger_entries
             WHERE key_id IN (SELECT value FROM json_each(?3))
               AND entry_type NOT IN ('adopted', 'trusted')
             ORDER BY rowid DESC LIMIT 1"
                .to_owned(),
            format!(
                "SELECT COUNT(*) FROM sessions WHERE {}",
                counted("device_id")
            ),
        ],
    }
}

/// The query that reads every row of `table` that `scope` covers. An
/// upload leaves out the rows of the devices in the account, which a merge
/// writes.
fn rows_query(table: &str, scope: Scope<'_>) -> String {
    match (table, scope) {
        ("devices", Scope::Upload { .. }) => {
            format!("SELECT * FROM devices WHERE {}", counted("id"))
        }
        _ => format!("SELECT * FROM \"{table}\""),
    }
}

fn hash_tables(conn: &Connection, hasher: &mut Sha256, scope: Scope<'_>) -> Result<()> {
    let failed = read_failed;
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .map_err(failed)?;
    let tables = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(failed)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failed)?;
    let mut queries = history_queries(scope);
    for table in tables
        .iter()
        .filter(|table| crate::db::roles::fingerprint_reads_every_row(table))
    {
        // A setting written again with the same value is no change.
        // A merge notes the newest backup it took of each PC, also one that
        // brought nothing, and merging that one again would bring nothing.
        // An upload notes itself, and images that come later change no row.
        // A restore drops what the next start works out again, like how far
        // a phone read its usage history, which moves with every read.
        queries.push(if table == "settings" {
            let left_out = [
                crate::constants::MERGED_BACKUPS_SETTING,
                crate::constants::MERGED_HEADS_SETTING,
                crate::constants::CLOUD_UPLOADED_SETTING,
                crate::constants::CLOUD_MISSED_ARTWORK_SETTING,
            ]
            .into_iter()
            .chain(crate::db::roles::settings_of(
                crate::db::roles::Scope::Rebuilt,
            ))
            .map(|key| format!("'{key}'"))
            .collect::<Vec<_>>()
            .join(", ");
            format!("SELECT key, value FROM settings WHERE key NOT IN ({left_out})")
        } else {
            rows_query(table, scope)
        });
    }
    let bound = bound(scope);
    for query in &queries {
        hasher.update(query.as_bytes());
        let mut stmt = conn.prepare(query).map_err(failed)?;
        let width = stmt.column_count();
        let params = rusqlite::params_from_iter(named(&stmt, &bound));
        let mut rows = stmt.query(params).map_err(failed)?;
        while let Some(row) = rows.next().map_err(failed)? {
            for column in 0..width {
                hash_value(hasher, row.get_ref(column).map_err(failed)?);
            }
        }
    }
    Ok(())
}

/// Hashes a value with its kind, so values of other kinds never read alike.
fn hash_value(hasher: &mut Sha256, value: ValueRef<'_>) {
    match value {
        ValueRef::Null => hasher.update(b"n"),
        ValueRef::Integer(number) => {
            hasher.update(b"i");
            hasher.update(number.to_le_bytes());
        }
        ValueRef::Real(number) => {
            hasher.update(b"r");
            hasher.update(number.to_le_bytes());
        }
        ValueRef::Text(bytes) => hash_bytes(hasher, b"t", bytes),
        ValueRef::Blob(bytes) => hash_bytes(hasher, b"b", bytes),
    }
}

/// Hashes bytes after their kind and length, so where they end is known.
fn hash_bytes(hasher: &mut Sha256, kind: &[u8], bytes: &[u8]) {
    hasher.update(kind);
    hasher.update(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
    hasher.update(bytes);
}

/// Hashes the path, size and change time of every file below `dir`, with
/// `games` only those in the folders of these games and beside them.
fn hash_files(dir: &Path, hasher: &mut Sha256, games: Option<&HashSet<String>>) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    let failed = |error: walkdir::Error| {
        VaultimeError::Backup(format!(
            "failed to list the artwork for its fingerprint: {error}"
        ))
    };
    for entry in WalkDir::new(dir).min_depth(1).sort_by_file_name() {
        let entry = entry.map_err(failed)?;
        if crate::assets::art::is_derived(entry.path()) {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            // Gone since the folder was listed, as the backup will find it.
            Err(error)
                if error.io_error().map(std::io::Error::kind)
                    == Some(std::io::ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(error) => return Err(failed(error)),
        };
        if !meta.is_file() {
            continue;
        }
        let changed = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos());
        let path = entry.path().strip_prefix(dir).unwrap_or(entry.path());
        let mut parts = path.components();
        if let (Some(games), Some(Component::Normal(folder)), Some(_)) =
            (games, parts.next(), parts.next())
            && !games.contains(folder.to_string_lossy().as_ref())
        {
            continue;
        }
        hash_bytes(hasher, b"f", path.to_string_lossy().as_bytes());
        hasher.update(meta.len().to_le_bytes());
        hasher.update(changed.to_le_bytes());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::db::models::CreateGame;
    use crate::db::repo::{
        annotations, backup_snapshots, devices, game_assets, games, map_db, seen, sessions,
        settings,
    };
    use crate::integrity::STATUS_LOCAL;

    #[test]
    fn phone_print_skips_merged_play() {
        // Every change of the player shows, also to games of another device.
        let phone = crate::backup::testing::Pc::phone("phone");
        let pc = crate::backup::testing::Pc::new("pc");
        let own = phone.game("Neon Drift", None);
        phone.play(&own, 20);
        let theirs = pc.game("Hades", None);
        let session = pc.play(&theirs, 30);
        let cover = pc.assets.cache_dir().join(&theirs).join("cover.jpg");
        fs::create_dir_all(cover.parent().unwrap()).unwrap();
        fs::write(&cover, b"cover").unwrap();
        game_assets::create_asset(
            &pc.db,
            &theirs,
            "cover",
            "user_picked",
            "/games/cover.jpg",
            Some(&cover.to_string_lossy()),
            None,
        )
        .unwrap();
        phone.merge(
            &pc.back_up(),
            &[crate::backup::merge::GameChoice {
                game_id: theirs.clone(),
                linked_game_id: None,
            }],
        );
        assert!(
            phone
                .assets
                .cache_dir()
                .join(&theirs)
                .join("cover.jpg")
                .is_file()
        );
        pc.play(&theirs, 10);
        let backup = pc.back_up();

        phone.act();
        let keys = ledger::own_keys().unwrap();
        let in_account = HashSet::from(["pc".to_owned()]);
        let print = |in_account: &HashSet<String>| {
            of_own_changes(
                &phone.db,
                phone.assets.cache_dir(),
                "phone",
                &keys,
                in_account,
            )
            .unwrap()
        };
        let everything = || of_backup(&phone.db, phone.assets.cache_dir()).unwrap();
        let alone = HashSet::new();
        let (before, whole, without_pc) = (print(&in_account), everything(), print(&alone));
        let merged = phone.merge(&backup, &[]);
        assert_eq!(merged.sessions_added, 1);
        assert_ne!(everything(), whole, "a backup holds what the merge brought");
        assert_eq!(
            print(&in_account),
            before,
            "the play a merge brought alone changed nothing"
        );
        assert_ne!(
            print(&alone),
            without_pc,
            "play of a device with no backup in the account reaches it with the phone's"
        );
        let print = || print(&in_account);
        let mut prints = vec![before];
        phone.play(&own, 10);
        prints.push(print());
        phone.act();
        settings::set_setting(&phone.db, "look", "light").unwrap();
        prints.push(print());
        // What the player does with the games and sessions of another device.
        annotations::set_game_status(&phone.db, &theirs, "finished").unwrap();
        prints.push(print());
        annotations::set_session_note(&phone.db, &session, "A long evening").unwrap();
        prints.push(print());
        games::set_favorite(&phone.db, &theirs, true).unwrap();
        prints.push(print());
        games::link_game(&phone.db, &theirs, Some(&own)).unwrap();
        prints.push(print());
        let picture = phone.assets.cache_dir().join(&own).join("cover.png");
        fs::create_dir_all(picture.parent().unwrap()).unwrap();
        fs::write(&picture, b"icon").unwrap();
        prints.push(print());
        let changed: HashSet<_> = prints.iter().collect();
        assert_eq!(changed.len(), prints.len(), "each change of its own shows");
    }

    #[test]
    fn follows_only_what_backup_holds() {
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "pc", "linux", "0.1.0").unwrap();
        let artwork = crate::test_support::scratch("fingerprint");
        fs::create_dir_all(&artwork).unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Hades".into(),
                executable_path: Some("/games/hades.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        settings::set_setting(&db, "look", "dark").unwrap();
        let print = || of_backup(&db, &artwork).unwrap();
        let first = print();
        assert_eq!(print(), first);

        // A setting written again, a program seen running, a backup noted,
        // the usage history read further.
        db.with_conn(|conn| {
            conn.execute("UPDATE settings SET updated_at = '2000-01-01 00:00:00'", [])
                .map_err(map_db)
        })
        .unwrap();
        settings::set_setting(&db, "look", "dark").unwrap();
        settings::set_setting(&db, crate::constants::MERGED_BACKUPS_SETTING, "{}").unwrap();
        settings::set_setting(
            &db,
            crate::constants::USAGE_READ_UNTIL_SETTING,
            "1764600000000",
        )
        .unwrap();
        seen::add_front_time(&db, "/games/other.exe", "Other", 60).unwrap();
        for derived in ["cover.thumb.jpg", "cover.tint.json", "cover.tint.0f3a.tmp"] {
            fs::write(artwork.join(derived), b"made from the cover").unwrap();
        }
        backup_snapshots::create_snapshot(&db, Some("pc"), "sum", Some("/backups/1"), None)
            .unwrap();
        assert_eq!(print(), first);

        let mut prints = vec![first];
        settings::set_setting(&db, "look", "light").unwrap();
        prints.push(print());
        games::set_favorite(&db, &game.id, true).unwrap();
        prints.push(print());
        let session = sessions::create_session(&db, &game.id, "pc").unwrap();
        prints.push(print());
        sessions::end_session(&db, &session.id, 60_000, 60_000, 0, STATUS_LOCAL).unwrap();
        prints.push(print());
        annotations::set_session_note(&db, &session.id, "A long evening").unwrap();
        prints.push(print());
        annotations::set_game_status(&db, &game.id, "finished").unwrap();
        prints.push(print());
        let copy = games::create_game(
            &db,
            &CreateGame {
                title: "Hades, second copy".into(),
                executable_path: Some("/games/copy/hades.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        prints.push(print());
        games::link_game(&db, &copy.id, Some(&game.id)).unwrap();
        prints.push(print());
        game_assets::create_asset(&db, &game.id, "cover", "scan", "/art/cover.jpg", None, None)
            .unwrap();
        prints.push(print());
        // Only a ledger entry, as when the key of another PC is trusted.
        db.with_conn(|conn| {
            crate::integrity::ledger::trust_keys(
                conn,
                "laptop",
                &std::collections::HashSet::from(["ab".repeat(32)]),
            )
        })
        .unwrap();
        prints.push(print());
        fs::write(artwork.join("cover.jpg"), b"cover").unwrap();
        prints.push(print());
        fs::write(artwork.join("cover.jpg"), b"other cover").unwrap();
        prints.push(print());
        let changed: std::collections::HashSet<_> = prints.iter().collect();
        assert_eq!(changed.len(), prints.len(), "each change shows");
        fs::remove_dir_all(&artwork).ok();
    }
}
