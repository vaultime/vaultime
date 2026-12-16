// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Cleanup that runs on a timer, so an account that never uploads again still
//! loses its stale uploads and unused artwork, fits its limits again after a
//! rotation that failed, and the files the server left behind go: those of
//! unfinished uploads and those of rows that went, which the database notes
//! as each row goes. A cleanup that fails is noted with the account until
//! one succeeds, and the storage answer reports the note to the account's
//! devices.

use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use tokio::fs;
use uuid::Uuid;

use super::backups::{
    UNFINISHED_EXTENSION, bring_back_stamps_ahead, prune_stale_pending_backups,
    remove_file_if_present, rotate_account,
};
use super::blobs::{BLOB_FOLDER, collect_unreferenced_blobs};
use crate::AppState;
use crate::constants::{MAINTENANCE_INTERVAL_SECS, UNNAMED_FILES_LOGGED};
use crate::error::AppResult;
use crate::files::sync_folder;

pub fn spawn_maintenance(state: AppState) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(MAINTENANCE_INTERVAL_SECS));
        loop {
            interval.tick().await;
            run(&state).await;
        }
    });
}

/// One round. Each step runs also when one before it failed, and each that
/// fails says so in the log.
async fn run(state: &AppState) {
    // Looks for one row of each account, not at every image of the server.
    let listed = sqlx::query_scalar::<_, Uuid>(
        "SELECT a.id FROM cloud_accounts a
         WHERE a.cleanup_failed_at IS NOT NULL
            OR EXISTS (SELECT 1 FROM cloud_backups b WHERE b.account_id = a.id)
            OR EXISTS (SELECT 1 FROM cloud_blobs b WHERE b.account_id = a.id)
            OR EXISTS (SELECT 1 FROM cloud_removed_files f WHERE f.account_id = a.id)",
    )
    .fetch_all(&state.db)
    .await;
    let mut accounts: BTreeSet<Uuid> = match listed {
        Ok(accounts) => accounts.into_iter().collect(),
        Err(error) => {
            tracing::error!(error = %error, "listing the accounts to clean up failed");
            BTreeSet::new()
        }
    };
    // The round goes on without the folders when they do not list.
    match account_folders(&state.config.backup_root).await {
        Ok(folders) => accounts.extend(folders),
        Err(error) => tracing::error!(error = %error, "listing the account folders failed"),
    }
    for account_id in accounts {
        // An account that is uploading right now is left for the next round,
        // so a long upload never loses its pending backup halfway.
        let Some(_upload) = state.limits.uploads.try_lock(account_id) else {
            continue;
        };
        // Each step runs also when one before it failed.
        let steps = [
            bring_back_stamps_ahead(state, account_id).await,
            prune_stale_pending_backups(state, account_id).await,
            rotate_account(state, account_id).await,
            collect_unreferenced_blobs(state, account_id).await,
            sweep_files(state, account_id).await,
        ];
        let mut failed = false;
        for error in steps.into_iter().filter_map(Result::err) {
            tracing::error!(%account_id, error = %error, "account cleanup failed");
            failed = true;
        }
        if let Err(error) = note_cleanup(state, account_id, failed).await {
            tracing::error!(%account_id, error = %error, "noting the account cleanup failed");
        }
    }

    let pruned = [
        (
            "counts of wrong passwords",
            crate::failures::prune(&state.db).await,
        ),
        ("challenges", crate::challenges::prune(&state.db).await),
        ("stored answers", crate::replay::prune(&state.db).await),
        ("links", super::links::prune(state).await),
        ("refresh tokens", prune_refresh_tokens(state).await),
    ];
    for (rows, result) in pruned {
        if let Err(error) = result {
            tracing::error!(error = %error, "pruning expired {rows} failed");
        }
    }
}

/// Drops refresh tokens that expired. Revoked ones stay until then, so a
/// copy that comes back is recognized.
async fn prune_refresh_tokens(state: &AppState) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_refresh_tokens WHERE expires_at < NOW()")
        .execute(&state.db)
        .await?;
    Ok(())
}

/// Notes since when the account's cleanup fails, or that it succeeded.
async fn note_cleanup(state: &AppState, account_id: Uuid, failed: bool) -> AppResult<()> {
    let note = if failed {
        "UPDATE cloud_accounts SET cleanup_failed_at = COALESCE(cleanup_failed_at, NOW())
         WHERE id = $1"
    } else {
        "UPDATE cloud_accounts SET cleanup_failed_at = NULL
         WHERE id = $1 AND cleanup_failed_at IS NOT NULL"
    };
    sqlx::query(note)
        .bind(account_id)
        .execute(&state.db)
        .await?;
    Ok(())
}

/// The accounts that have a folder under `root`, which is named by the id.
async fn account_folders(root: &Path) -> std::io::Result<Vec<Uuid>> {
    let mut entries = match fs::read_dir(root).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut accounts = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Ok(account_id) = Uuid::parse_str(name) else {
            continue;
        };
        // Only the form storage keys take, so no other folder counts.
        if entry.file_type().await?.is_dir() && account_id.to_string() == name {
            accounts.push(account_id);
        }
    }
    Ok(accounts)
}

/// Removes the files in the account's folder that the server left behind:
/// those uploads left unfinished, as a server stopped mid upload leaves
/// them, and those noted as their rows went, as a removal that failed leaves
/// them. Notes in the log the other files no row of the account names.
/// Those stay, as the database may be older than them. Runs under the
/// account's upload lock, so no upload writes meanwhile.
async fn sweep_files(state: &AppState, account_id: Uuid) -> AppResult<()> {
    let folder = state.config.backup_root.join(account_id.to_string());
    let (exists, deleted) = sqlx::query_as::<_, (bool, bool)>(
        "SELECT EXISTS (SELECT 1 FROM cloud_accounts WHERE id = $1),
             EXISTS (SELECT 1 FROM cloud_deleted_accounts WHERE account_id = $1)",
    )
    .bind(account_id)
    .fetch_one(&state.db)
    .await?;
    // The sweep of deleted accounts removes the folder of one noted gone.
    // Else its account may be gone, or the database may not be the one of
    // this data folder, as after a restore of the folder alone, and the
    // server cannot tell the two apart.
    if !exists {
        if !deleted {
            tracing::warn!(
                folder = %folder.display(),
                "the database knows no account of this folder, so it stays. Remove it once the account is gone for good"
            );
        }
        return Ok(());
    }
    // In one statement, so a row that goes meanwhile, as a device deletes a
    // backup, is named or noted here, never neither.
    let rows = sqlx::query_as::<_, (String, bool)>(
        "SELECT storage_key, TRUE FROM cloud_backups WHERE account_id = $1
         UNION ALL
         SELECT storage_key, TRUE FROM cloud_blobs WHERE account_id = $1
         UNION ALL
         SELECT storage_key, FALSE FROM cloud_removed_files WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_all(&state.db)
    .await?;
    let mut known = Known::default();
    for (key, named) in rows {
        if named {
            known.named.insert(key);
        } else {
            known.noted.insert(key);
        }
    }
    let prefix = account_id.to_string();
    let mut swept = Swept::default();
    sweep_folder(&folder, &prefix, &known, &mut swept).await?;
    let blobs = format!("{prefix}/{BLOB_FOLDER}");
    sweep_folder(&folder.join(BLOB_FOLDER), &blobs, &known, &mut swept).await?;
    // Every noted file no row names is gone now. A note of one a row names
    // stays with its file until the row goes.
    let gone: Vec<&String> = known.noted.difference(&known.named).collect();
    if !gone.is_empty() {
        sqlx::query(
            "DELETE FROM cloud_removed_files WHERE account_id = $1 AND storage_key = ANY($2)",
        )
        .bind(account_id)
        .bind(gone)
        .execute(&state.db)
        .await?;
    }
    if swept.removed > 0 {
        tracing::info!(%account_id, count = swept.removed, "removed files the server left behind");
    }
    if swept.unnamed > 0 {
        tracing::warn!(
            folder = %folder.display(),
            count = swept.unnamed,
            first = %swept.first_unnamed.join(", "),
            "no row names these files, so they stay, as the database may be older than them. Remove them once you know it is the right one"
        );
    }
    Ok(())
}

/// The storage keys of an account's files that rows name, and of those
/// noted as their rows went.
#[derive(Default)]
struct Known {
    named: HashSet<String>,
    noted: HashSet<String>,
}

/// What a sweep of an account's folder found.
#[derive(Default)]
struct Swept {
    /// How many files the server left behind it removed.
    removed: usize,
    /// How many other files no row names.
    unnamed: usize,
    /// The storage keys of the first `UNNAMED_FILES_LOGGED` of them.
    first_unnamed: Vec<String>,
}

/// Removes the files in `folder` that uploads left unfinished or whose
/// storage key, `prefix` and their name, is noted but not named in `known`,
/// and lists the other ones no row names. Leaves folders alone. Where it
/// removed any, the folder's entries reach the disk before it returns, so
/// no file comes back after a power cut once its note went.
async fn sweep_folder(
    folder: &Path,
    prefix: &str,
    known: &Known,
    swept: &mut Swept,
) -> std::io::Result<()> {
    let mut entries = match fs::read_dir(folder).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let removed_before = swept.removed;
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_type().await?.is_dir() {
            continue;
        }
        let path = entry.path();
        let key = format!("{prefix}/{}", entry.file_name().to_string_lossy());
        if known.named.contains(&key) {
            continue;
        }
        if path.extension() == Some(OsStr::new(UNFINISHED_EXTENSION)) || known.noted.contains(&key)
        {
            remove_file_if_present(&path).await?;
            swept.removed += 1;
        } else {
            swept.unnamed += 1;
            if swept.first_unnamed.len() < UNNAMED_FILES_LOGGED {
                swept.first_unnamed.push(key);
            }
        }
    }
    if swept.removed > removed_before {
        sync_folder(folder).await?;
    }
    Ok(())
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use std::path::{Path, PathBuf};

    use axum::http::{Method, StatusCode};
    use sqlx::{AssertSqlSafe, PgPool};
    use uuid::Uuid;

    use super::run;
    use crate::constants::SIGN_IN_FAILURES_FORGOTTEN_SECS;
    use crate::testing::{NewAccount, Server, allow_deletes, refuse_deletes};

    /// An upload of a new account that began two hours ago and never
    /// finished, with the part file it left.
    async fn stale_upload(server: &Server, email: &str) -> (Uuid, PathBuf) {
        server.old_account(email).await;
        let (account, backup) = sqlx::query_as::<_, (Uuid, Uuid)>(
            "INSERT INTO cloud_backups (account_id, storage_key, checksum, size_bytes,
                 backup_created_at, uploaded_at, status)
             SELECT id, id::text || '/' || gen_random_uuid()::text || '.vaultime.enc',
                 repeat('a', 64), 0, NOW(), NOW() - INTERVAL '2 hours', 'pending'
             FROM cloud_accounts WHERE username = $1
             RETURNING account_id, id",
        )
        .bind(email)
        .fetch_one(&server.db)
        .await
        .unwrap();
        let folder = server.state.config.backup_root.join(account.to_string());
        std::fs::create_dir_all(&folder).unwrap();
        let part = folder.join(format!("{backup}.part"));
        std::fs::write(&part, b"half").unwrap();
        (account, part)
    }

    async fn uploads(server: &Server, account: Uuid) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM cloud_backups WHERE account_id = $1")
            .bind(account)
            .fetch_one(&server.db)
            .await
            .unwrap()
    }

    /// The usernames whose rows of `table` are left, each once.
    async fn left_in(server: &Server, table: &str) -> Vec<String> {
        sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT DISTINCT a.username FROM {table} t
             JOIN cloud_accounts a ON a.id = t.account_id ORDER BY a.username"
        )))
        .fetch_all(&server.db)
        .await
        .unwrap()
    }

    #[sqlx::test]
    async fn maintenance_prunes_expired_rows(db: PgPool) {
        let server = Server::new(db);
        // One account's rows expired, the other's run on.
        for (username, lived_secs) in [("anna", -3600_i64), ("bert", 3600)] {
            server.sign_up_device(&NewAccount::new(username)).await;
            let (account, device) = sqlx::query_as::<_, (Uuid, Uuid)>(
                "SELECT a.id, d.id FROM cloud_accounts a
                 JOIN cloud_devices d ON d.account_id = a.id WHERE a.username = $1",
            )
            .bind(username)
            .fetch_one(&server.db)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO cloud_challenges
                     (challenge_hash, account_id, purpose, expires_at, key_generation)
                 VALUES ($1, $2, 'test', NOW() + make_interval(secs => $3), 0)",
            )
            .bind(format!("{username}-challenge"))
            .bind(account)
            .bind(lived_secs)
            .execute(&server.db)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO cloud_links (id, account_id, device_id, state, expires_at)
                 VALUES ($1, $2, $3, 'waiting', NOW() + make_interval(secs => $4))",
            )
            .bind(format!("{username}-link"))
            .bind(account)
            .bind(device)
            .bind(lived_secs)
            .execute(&server.db)
            .await
            .unwrap();
            sqlx::query(
                "UPDATE cloud_refresh_tokens SET expires_at = NOW() + make_interval(secs => $2)
                 WHERE account_id = $1",
            )
            .bind(account)
            .bind(lived_secs)
            .execute(&server.db)
            .await
            .unwrap();
        }
        // A count of wrong passwords that began longer ago than it is kept, and one of now.
        for (name, began_secs_ago) in [
            ("stale", SIGN_IN_FAILURES_FORGOTTEN_SECS + 60),
            ("fresh", 0),
        ] {
            sqlx::query(
                "INSERT INTO cloud_sign_in_failures (name_hash, failures, counting_since)
                 VALUES ($1, 1, NOW() - make_interval(secs => $2))",
            )
            .bind(name)
            .bind(began_secs_ago)
            .execute(&server.db)
            .await
            .unwrap();
        }

        run(&server.state).await;
        for table in ["cloud_challenges", "cloud_links", "cloud_refresh_tokens"] {
            assert_eq!(left_in(&server, table).await, ["bert"], "{table}");
        }
        let failures: Vec<String> =
            sqlx::query_scalar("SELECT name_hash FROM cloud_sign_in_failures")
                .fetch_all(&server.db)
                .await
                .unwrap();
        assert_eq!(failures, ["fresh"]);
    }

    #[sqlx::test]
    async fn failed_prune_stops_no_other(db: PgPool) {
        // The counts of wrong passwords go first and fail.
        let server = Server::new(db.clone());
        sqlx::query(
            "INSERT INTO cloud_sign_in_failures (name_hash, failures, counting_since)
             VALUES ('stale', 1, NOW() - make_interval(secs => $1))",
        )
        .bind(SIGN_IN_FAILURES_FORGOTTEN_SECS + 60)
        .execute(&db)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO cloud_replays
                 (scope, key_hash, fingerprint, claim, state, claimed_at, expires_at)
             VALUES ('route:/v2/auth/signup', sha256(''::BYTEA), sha256(''::BYTEA),
                 gen_random_uuid(), 'running', NOW() - INTERVAL '1 hour',
                 NOW() - INTERVAL '1 minute')",
        )
        .execute(&db)
        .await
        .unwrap();
        refuse_deletes(&db, "cloud_sign_in_failures").await;
        run(&server.state).await;
        let left = |table: &'static str| {
            let db = &db;
            async move {
                sqlx::query_scalar::<_, i64>(AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                    .fetch_one(db)
                    .await
                    .unwrap()
            }
        };
        assert_eq!(left("cloud_sign_in_failures").await, 1, "its prune failed");
        assert_eq!(left("cloud_replays").await, 0, "the next ones ran");
        allow_deletes(&db, "cloud_sign_in_failures").await;
    }

    #[sqlx::test]
    async fn removes_stale_uploads_not_running(db: PgPool) {
        // An upload that holds its account's lock stays until it lets go.
        let server = Server::new(db);
        let (idle, idle_part) = stale_upload(&server, "idle@example.com").await;
        let (busy, busy_part) = stale_upload(&server, "busy@example.com").await;

        let upload = server.state.limits.uploads.try_lock(busy).unwrap();
        run(&server.state).await;
        assert_eq!(
            (uploads(&server, idle).await, idle_part.exists()),
            (0, false)
        );
        assert_eq!(
            (uploads(&server, busy).await, busy_part.exists()),
            (1, true)
        );

        drop(upload);
        run(&server.state).await;
        assert_eq!(
            (uploads(&server, busy).await, busy_part.exists()),
            (0, false)
        );
    }

    #[sqlx::test]
    async fn runs_with_unreadable_folders(db: PgPool) {
        let server = Server::new(db);
        let (account, _) = stale_upload(&server, "idle@example.com").await;
        // A data folder that is not a folder any more.
        let root = &server.state.config.backup_root;
        std::fs::remove_dir_all(root).unwrap();
        std::fs::write(root, b"not a folder").unwrap();

        run(&server.state).await;
        assert_eq!(uploads(&server, account).await, 0);
        std::fs::remove_file(root).unwrap();
    }

    #[sqlx::test]
    async fn warning_names_few_files(db: PgPool) {
        let (logged, _guard) = crate::connections::tests::capture_logs();
        let server = Server::new(db);
        let (account, _) = stale_upload(&server, "idle@example.com").await;
        let folder = server.state.config.backup_root.join(account.to_string());
        let shown = crate::constants::UNNAMED_FILES_LOGGED;
        let count = shown + 2;
        for index in 0..count {
            std::fs::write(folder.join(format!("unnamed-{index}.vaultime.enc")), b"x").unwrap();
        }

        run(&server.state).await;
        let text = crate::connections::tests::text(&logged);
        assert!(text.contains(&format!("count={count}")), "{text}");
        assert_eq!(text.matches("unnamed-").count(), shown, "{text}");
    }

    #[sqlx::test]
    async fn deleted_account_folder_not_warned(db: PgPool) {
        // The sweep of deleted accounts removes it, a folder of no known account stays.
        let (logged, _guard) = crate::connections::tests::capture_logs();
        let server = Server::new(db.clone());
        server.sign_up_device(&NewAccount::new("anna")).await;
        let root = &server.state.config.backup_root;
        let unknown = Uuid::new_v4();
        for account in [server.account_id("anna").await, unknown] {
            std::fs::create_dir_all(root.join(account.to_string())).unwrap();
        }
        sqlx::query("DELETE FROM cloud_accounts")
            .execute(&db)
            .await
            .unwrap();

        run(&server.state).await;
        let text = crate::connections::tests::text(&logged);
        assert_eq!(text.matches("knows no account").count(), 1, "{text}");
        assert!(text.contains(&unknown.to_string()), "{text}");
    }

    /// The names of the files in `folder`, sorted.
    fn files(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_type().unwrap().is_file())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The id of the image Anna's backups name.
    fn cover() -> String {
        "c0".repeat(32)
    }

    /// Anna's folder once her PC backed up with an image, and the backup's
    /// id.
    async fn backed_up_with_art(server: &Server) -> (PathBuf, String) {
        let anna = NewAccount::new("anna");
        let token = server.sign_up_device(&anna).await.access;
        let mut pc = server.pc(&anna, "pc-a").await;
        server.register_pc(&anna, &token, &mut pc).await;
        let (_, created) = server
            .create_backup(&token, &mut pc, b"one", &[cover()])
            .await;
        let id = created["id"].as_str().unwrap().to_owned();
        let path = format!("/v2/blobs/{}", cover());
        let (status, _) = server
            .raw(Method::PUT, &path, Some(&token), "", b"art".to_vec())
            .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, _) = server.upload(&token, &id, b"one").await;
        assert_eq!(status, StatusCode::OK);
        let account = server.account_id("anna").await.to_string();
        (server.state.config.backup_root.join(account), id)
    }

    async fn notes(server: &Server) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM cloud_removed_files")
            .fetch_one(&server.db)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn sweeps_unfinished_uploads_only(db: PgPool) {
        let server = Server::new(db);
        let (folder, id) = backed_up_with_art(&server).await;
        let (root, cover) = (&server.state.config.backup_root, cover());
        // Files no row names, as of backups made after the dump a database
        // was restored from, stay.
        let newer = [
            format!("{}.vaultime.enc", Uuid::new_v4()),
            format!("blobs/{cover}.{}", Uuid::new_v4()),
        ];
        for file in &newer {
            std::fs::write(folder.join(file), b"newer").unwrap();
        }
        let (kept, kept_art) = (files(&folder), files(&folder.join("blobs")));

        // What a server stopped mid upload leaves.
        for stray in [
            format!("{id}.part"),
            format!("blobs/{cover}.{}.part", Uuid::new_v4()),
        ] {
            std::fs::write(folder.join(stray), b"left").unwrap();
        }
        // The folder of an account the database does not know, which may be
        // a database that is not the one of these files.
        let unknown = root.join(Uuid::new_v4().to_string());
        std::fs::create_dir_all(&unknown).unwrap();
        std::fs::write(unknown.join("backup.vaultime.enc"), b"kept").unwrap();
        run(&server.state).await;

        assert_eq!(files(&folder), kept);
        assert_eq!(files(&folder.join("blobs")), kept_art);
        assert_eq!(files(&unknown), ["backup.vaultime.enc"]);
    }

    #[sqlx::test]
    async fn older_dump_keeps_files(db: PgPool) {
        let server = Server::new(db);
        let (folder, _) = backed_up_with_art(&server).await;
        let (kept, kept_art) = (files(&folder), files(&folder.join("blobs")));
        // A dump from before the backup holds neither its rows nor notes.
        sqlx::raw_sql(
            "DELETE FROM cloud_backups;
             DELETE FROM cloud_blobs;
             DELETE FROM cloud_removed_files;",
        )
        .execute(&server.db)
        .await
        .unwrap();

        run(&server.state).await;
        assert_eq!(files(&folder), kept);
        assert_eq!(files(&folder.join("blobs")), kept_art);
    }

    #[sqlx::test]
    async fn noted_files_go(db: PgPool) {
        let server = Server::new(db);
        let (folder, id) = backed_up_with_art(&server).await;
        let account = server.account_id("anna").await;
        // A removal that took the row and failed to remove the file.
        sqlx::query("DELETE FROM cloud_backups WHERE id = $1")
            .bind(Uuid::parse_str(&id).unwrap())
            .execute(&server.db)
            .await
            .unwrap();
        // An image whose upload stopped before its row was saved.
        let stopped = format!("{}.{}", cover(), Uuid::new_v4());
        std::fs::write(folder.join("blobs").join(&stopped), b"art").unwrap();
        for key in [
            format!("{account}/blobs/{stopped}"),
            format!("{account}/{}.vaultime.enc", Uuid::new_v4()),
        ] {
            sqlx::query(
                "INSERT INTO cloud_removed_files (account_id, storage_key) VALUES ($1, $2)",
            )
            .bind(account)
            .bind(key)
            .execute(&server.db)
            .await
            .unwrap();
        }
        assert_eq!(notes(&server).await, 3);

        run(&server.state).await;
        assert!(!files(&folder).contains(&format!("{id}.vaultime.enc")));
        assert_eq!(
            files(&folder.join("blobs")).len(),
            1,
            "the stored image stays"
        );
        assert_eq!(notes(&server).await, 0);
    }

    #[sqlx::test]
    async fn stored_image_unnoted(db: PgPool) {
        let server = Server::new(db);
        let (folder, _) = backed_up_with_art(&server).await;
        // Saving its row took off the note its file had before.
        assert_eq!(notes(&server).await, 0);
        let art = files(&folder.join("blobs"));
        run(&server.state).await;
        assert_eq!(files(&folder.join("blobs")), art);
    }

    #[sqlx::test]
    async fn noted_and_named_file_stays(db: PgPool) {
        let server = Server::new(db);
        let (folder, id) = backed_up_with_art(&server).await;
        let account = server.account_id("anna").await;
        let key = format!("{account}/{id}.vaultime.enc");
        sqlx::query("INSERT INTO cloud_removed_files (account_id, storage_key) VALUES ($1, $2)")
            .bind(account)
            .bind(&key)
            .execute(&server.db)
            .await
            .unwrap();

        run(&server.state).await;
        assert!(files(&folder).contains(&format!("{id}.vaultime.enc")));
        assert_eq!(notes(&server).await, 1, "the note waits for the row");
    }

    #[sqlx::test]
    async fn deleted_account_notes_nothing(db: PgPool) {
        let server = Server::new(db);
        let (_, id) = backed_up_with_art(&server).await;
        sqlx::query("DELETE FROM cloud_backups WHERE id = $1")
            .bind(Uuid::parse_str(&id).unwrap())
            .execute(&server.db)
            .await
            .unwrap();
        assert_eq!(notes(&server).await, 1);
        // The image goes with the account, and its folder whole.
        sqlx::query("DELETE FROM cloud_accounts")
            .execute(&server.db)
            .await
            .unwrap();
        assert_eq!(notes(&server).await, 1);
    }

    #[sqlx::test]
    async fn note_locks_no_account(db: PgPool) {
        let server = Server::new(db);
        let (_, id) = backed_up_with_art(&server).await;
        // As a deletion of the account holds its row.
        let mut held = server.db.begin().await.unwrap();
        sqlx::query("SELECT id FROM cloud_accounts FOR UPDATE")
            .execute(&mut *held)
            .await
            .unwrap();
        let removal = sqlx::query("DELETE FROM cloud_backups WHERE id = $1")
            .bind(Uuid::parse_str(&id).unwrap())
            .execute(&server.db);
        tokio::time::timeout(std::time::Duration::from_secs(5), removal)
            .await
            .expect("the removal waited for the account")
            .unwrap();
        held.rollback().await.unwrap();
        assert_eq!(notes(&server).await, 1);
    }

    /// Anna's token and three backups of her PC, the newest first, where
    /// the account keeps two, as an upload whose rotation failed leaves them.
    async fn over_its_limits(server: &Server) -> (String, Vec<String>) {
        let anna = NewAccount::new("anna");
        let token = server.sign_up_device(&anna).await.access;
        let mut pc = server.pc(&anna, "pc-a").await;
        let mut ids = Vec::new();
        for content in [b"a1", b"a2"] {
            ids.insert(0, server.back_up(&anna, &token, &mut pc, content).await);
        }
        refuse_deletes(&server.db, "cloud_backups").await;
        ids.insert(0, server.back_up(&anna, &token, &mut pc, b"a3").await);
        (token, ids)
    }

    fn limits(config: &mut crate::config::Config) {
        config.max_complete_backups_per_account = 2;
        config.min_backup_interval_secs = 0;
    }

    async fn listed(server: &Server, token: &str) -> Vec<String> {
        let (status, list) = server
            .send(Method::GET, "/v2/backups", Some(token), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{list}");
        let rows = list.as_array().unwrap().iter();
        rows.map(|row| row["id"].as_str().unwrap().to_owned())
            .collect()
    }

    #[sqlx::test]
    async fn rotates_what_uploads_missed(db: PgPool) {
        let server = Server::with(db, limits);
        let (token, ids) = over_its_limits(&server).await;
        allow_deletes(&server.db, "cloud_backups").await;
        assert_eq!(listed(&server, &token).await, ids);

        run(&server.state).await;
        assert_eq!(listed(&server, &token).await, ids[..2]);
    }

    #[sqlx::test]
    async fn failed_step_holds_none(db: PgPool) {
        let server = Server::with(db, limits);
        over_its_limits(&server).await;
        let account = server.account_id("anna").await.to_string();
        let stray = server
            .state
            .config
            .backup_root
            .join(format!("{account}/{}.part", Uuid::new_v4()));
        std::fs::write(&stray, b"left").unwrap();

        // Rotation fails, as deletes are still refused, and the sweep runs.
        run(&server.state).await;
        assert!(!stray.exists());
    }

    #[sqlx::test]
    async fn failed_cleanup_shows_in_storage(db: PgPool) {
        let server = Server::with(db, limits);
        let (token, _) = over_its_limits(&server).await;
        let failing = async || {
            let (status, storage) = server
                .send(Method::GET, "/v2/storage", Some(&token), None)
                .await;
            assert_eq!(status, StatusCode::OK, "{storage}");
            storage["cleanup_failing_secs"].as_i64()
        };
        // The upload's own failure waits for the maintenance to try again.
        assert_eq!(failing().await, None);

        run(&server.state).await;
        // Seconds since this round, however slow the machine.
        assert!(failing().await.is_some_and(|secs| secs < 60));
        sqlx::query("UPDATE cloud_accounts SET cleanup_failed_at = NOW() - INTERVAL '2 hours'")
            .execute(&server.db)
            .await
            .unwrap();
        // It counts from the first failure, which the next one keeps.
        run(&server.state).await;
        assert!(failing().await.is_some_and(|secs| secs >= 2 * 60 * 60));

        allow_deletes(&server.db, "cloud_backups").await;
        run(&server.state).await;
        assert_eq!(failing().await, None);
    }
}
