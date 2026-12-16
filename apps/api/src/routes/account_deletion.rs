// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Deleting an account from one of its signed-in devices, which proves
//! the current password, and the folders of deleted accounts. Every row of
//! the account goes in one transaction, the answers kept for its resends
//! too but the deletion's own, and then the folder named by its id that
//! keeps its backups and artwork. The database notes each account
//! that is deleted, whichever way it went, and the sweep removes the folders
//! of those accounts only, so a database that merely lacks an account, as an
//! empty or a wrong one does, never costs a folder.

use std::io::ErrorKind;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use uuid::Uuid;

use super::recovery::CurrentPassword;
use crate::AppState;
use crate::auth::DeviceSession;
use crate::challenges::{Lock, signed_by_session};
use crate::constants::MAINTENANCE_INTERVAL_SECS;
use crate::error::{AppError, AppResult};
use crate::files::sync_folder;
use crate::limits::Client;
use crate::models::KeyChangeProof;
use crate::replay::{Replay, forget_account};

/// Deletes the account of the device's session with its devices,
/// sessions, keys, backups and artwork. The change is signed over a
/// challenge of the session and proves the current password, counted as
/// a sign-in try, so whoever reaches an unlocked device cannot delete the
/// account.
pub async fn delete_account(
    session: DeviceSession,
    State(state): State<AppState>,
    Client(client): Client,
    replay: Replay,
    (method, uri): (Method, Uri),
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let proof: KeyChangeProof = serde_json::from_slice(&body)
        .map_err(|error| AppError::bad_request(format!("the request is not readable: {error}")))?;
    let signed = signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;
    let account_id = session.account_id;
    let current = CurrentPassword::counted(&state, &client, &session, &proof).await?;
    // Held until the folder is gone, so no upload writes into it meanwhile.
    let upload = state.limits.uploads.try_lock(account_id);
    let mut tx = state.db.begin().await?;
    signed.hold(&mut tx, Lock::Update).await?;
    current.check(&mut tx, account_id).await?;
    // While its devices, sessions and links still name them.
    forget_account(&mut tx, account_id, &replay).await?;
    sqlx::query("DELETE FROM cloud_accounts WHERE id = $1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    current.passed(&state, &mut tx).await?;
    // The answer outlives the account, as its row names none, for a day.
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    tracing::info!(%account_id, "an account was deleted");
    // An upload that runs writes into the folder, which the sweep takes.
    if upload.is_some()
        && let Err(error) = remove_folder(&state, account_id).await
    {
        tracing::error!(%account_id, error = %error, "the folder of a deleted account waits for the sweep");
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Sweeps at the start and then as often as the other upkeep runs.
pub fn spawn_sweep(state: AppState) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(MAINTENANCE_INTERVAL_SECS));
        loop {
            interval.tick().await;
            if let Err(error) = sweep(&state).await {
                tracing::error!(error = %error, "the sweep of folders of deleted accounts failed");
            }
        }
    });
}

/// Removes the folders of the accounts noted as deleted. One that an upload
/// still writes into waits for the next sweep.
async fn sweep(state: &AppState) -> AppResult<()> {
    // An account that is there again, as after a restore of the database,
    // keeps its folder.
    let deleted = sqlx::query_scalar::<_, Uuid>(
        "SELECT d.account_id FROM cloud_deleted_accounts d
         WHERE NOT EXISTS (SELECT 1 FROM cloud_accounts a WHERE a.id = d.account_id)",
    )
    .fetch_all(&state.db)
    .await?;
    for account_id in deleted {
        let Some(_upload) = state.limits.uploads.try_lock(account_id) else {
            continue;
        };
        remove_folder(state, account_id).await?;
    }
    Ok(())
}

/// Removes the folder of a deleted account's backups and artwork, then the
/// note of the account and the notes of its files. A folder that does not go
/// keeps them for the next sweep. Its removal reaches the disk before the
/// notes go, also where an earlier sweep removed it, so a power cut never
/// brings back a folder that no note names.
async fn remove_folder(state: &AppState, account_id: Uuid) -> AppResult<()> {
    let root = &state.config.backup_root;
    let removed = match tokio::fs::remove_dir_all(root.join(account_id.to_string())).await {
        Ok(()) => true,
        Err(error) if error.kind() == ErrorKind::NotFound => false,
        Err(error) => {
            tracing::error!(
                %account_id,
                error = %error,
                "the folder of a deleted account stays until the next sweep"
            );
            return Ok(());
        }
    };
    if let Err(error) = sync_folder(root).await {
        tracing::error!(
            %account_id,
            error = %error,
            "the removal of the folder of a deleted account did not reach the disk, so the next sweep tries again"
        );
        return Ok(());
    }
    if removed {
        tracing::info!(%account_id, "removed the folder of a deleted account");
    }
    sqlx::query(
        "WITH files AS (DELETE FROM cloud_removed_files WHERE account_id = $1)
         DELETE FROM cloud_deleted_accounts WHERE account_id = $1",
    )
    .bind(account_id)
    .execute(&state.db)
    .await?;
    Ok(())
}

#[cfg(all(test, feature = "db-tests"))]
mod tests {
    use axum::http::{Method, StatusCode};
    use serde_json::{Value, json};
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::sweep;
    use crate::challenges::{KEYS_CHANGED, NOT_SIGNED};
    use crate::testing::{
        NewAccount, Server, Session, error_of, key_change, new_id, until_held_up,
    };

    const PATH: &str = "/v2/account";

    /// What the app sends to delete `account`, proving `password` as the
    /// login key of the current password.
    fn proof(account: &NewAccount, password: &str) -> Value {
        account.proven(json!({}), password)
    }

    /// The rows that name `account` in any table, each table with an
    /// account column included, also ones added later.
    async fn rows(db: &PgPool, account: Uuid) -> i64 {
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT table_name::TEXT FROM information_schema.columns
             WHERE table_schema = 'public' AND column_name = 'account_id'",
        )
        .fetch_all(db)
        .await
        .unwrap();
        let mut count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM cloud_accounts WHERE id = $1")
                .bind(account)
                .fetch_one(db)
                .await
                .unwrap();
        for table in tables {
            // The name comes from the database's own catalog.
            let query = format!("SELECT COUNT(*) FROM {table} WHERE account_id = $1");
            count += sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(query))
                .bind(account)
                .fetch_one(db)
                .await
                .unwrap();
        }
        count
    }

    /// `name` signed up on a PC with a backup that names one image.
    async fn with_backup(server: &Server, name: &str) -> (NewAccount, Session, Uuid) {
        let account = NewAccount::new(name);
        let session = server.sign_up_device(&account).await;
        let mut pc = server.pc(&account, &format!("pc-{name}")).await;
        server.register_pc(&account, &session.access, &mut pc).await;
        let image = "ab".repeat(32);
        let (status, created) = server
            .create_backup(
                &session.access,
                &mut pc,
                b"history",
                std::slice::from_ref(&image),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let path = format!("/v2/blobs/{image}");
        let type_ = "application/octet-stream";
        let (status, _) = server
            .raw(
                Method::PUT,
                &path,
                Some(&session.access),
                type_,
                b"art".to_vec(),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = created["id"].as_str().unwrap();
        let (status, answer) = server.upload(&session.access, id, b"history").await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let account_id = server.account_id(name).await;
        (account, session, account_id)
    }

    #[sqlx::test]
    async fn deletion_removes_rows_and_files(db: PgPool) {
        let server = Server::new(db.clone());
        let (anna, desk, anna_id) = with_backup(&server, "anna").await;
        let phone = server.add_device(&anna, "phone-anna").await;
        let (_, _, ben_id) = with_backup(&server, "ben").await;
        // A wrong password left a count at the name.
        let (status, _) = server.log_in("anna", &"00".repeat(32)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let folder = |id: Uuid| server.state.config.backup_root.join(id.to_string());
        assert!(folder(anna_id).exists() && rows(&db, anna_id).await > 0);
        // A removal that failed left a note of a file.
        sqlx::query("INSERT INTO cloud_removed_files VALUES ($1, 'left')")
            .bind(anna_id)
            .execute(&db)
            .await
            .unwrap();

        let body = proof(&anna, &anna.login_key());
        let (status, answer) = server
            .change(&anna, &desk.access, Method::DELETE, PATH, &body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        assert_eq!(rows(&db, anna_id).await, 0);
        assert!(!folder(anna_id).exists());
        let failures: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_sign_in_failures")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(failures, 0);
        let (status, _) = server
            .send(Method::GET, "/v2/devices", Some(&phone.access), None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // Another account keeps all of its own, and the name is free.
        assert!(folder(ben_id).exists() && rows(&db, ben_id).await > 0);
        server.sign_up_device(&NewAccount::new("anna")).await;
    }

    #[sqlx::test]
    async fn deletion_replays_once_gone(db: PgPool) {
        let server = Server::new(db.clone());
        let (anna, desk, anna_id) = with_backup(&server, "anna").await;
        let body = proof(&anna, &anna.login_key());
        let deletion = server
            .signed(&anna, &desk.access, Method::DELETE, PATH, Some(body))
            .await;
        let id = new_id();
        let first = server.send_change(&deletion, &desk.access, Some(&id)).await;
        assert_eq!(first.status, StatusCode::NO_CONTENT, "{}", first.body);
        assert_eq!(rows(&db, anna_id).await, 0);
        // Its session went with the account, and a resend still learns how
        // the deletion went.
        let resent = server.send_change(&deletion, &desk.access, Some(&id)).await;
        assert_eq!(resent.status, StatusCode::NO_CONTENT);
        assert!(resent.replayed());
        // Also once the token it came with ran out.
        let late = crate::auth::ran_out(&server.state.config, &desk.access);
        let late = server.send_change(&deletion, &late, Some(&id)).await;
        assert_eq!(late.status, StatusCode::NO_CONTENT);
        assert!(late.replayed());
        let bare = server.send_change(&deletion, &desk.access, None).await;
        assert_eq!(bare.status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn deletion_drops_kept_answers(db: PgPool) {
        // All of the account's but the deletion's own, while another
        // account keeps its own.
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let mut renewed = Vec::new();
        for account in [&anna, &NewAccount::new("ben")] {
            let session = server.sign_up_device(account).await;
            let body = json!({ "refresh_token": session.refresh });
            let path = "/v2/auth/refresh";
            let id = new_id();
            let sent = server
                .request(Method::POST, path, (None, None), Some(&body), Some(&id))
                .await;
            assert_eq!(sent.status, StatusCode::OK, "{}", sent.body);
            renewed.push(Session::of(&sent.body));
        }
        let desk = &renewed[0];
        let token = (Some(desk.access.as_str()), None);
        let link = json!({ "id": "ab".repeat(32) });
        let opened = server
            .request(
                Method::POST,
                "/v2/links",
                token,
                Some(&link),
                Some(&new_id()),
            )
            .await;
        assert_eq!(opened.status, StatusCode::CREATED, "{}", opened.body);
        let scope = |query: &'static str| {
            let db = &db;
            async move {
                sqlx::query_scalar::<_, String>(query)
                    .fetch_one(db)
                    .await
                    .unwrap()
            }
        };
        let desk_scope = scope(
            "SELECT 'device:' || d.id::TEXT FROM cloud_devices d
             JOIN cloud_accounts a ON a.id = d.account_id WHERE a.username = 'anna'",
        )
        .await;
        let ben_scope = scope(
            "SELECT DISTINCT 'family:' || t.family_id::TEXT FROM cloud_refresh_tokens t
             JOIN cloud_accounts a ON a.id = t.account_id WHERE a.username = 'ben'",
        )
        .await;
        let scopes = || {
            let db = &db;
            async move {
                sqlx::query_scalar::<_, String>("SELECT scope FROM cloud_replays ORDER BY scope")
                    .fetch_all(db)
                    .await
                    .unwrap()
            }
        };
        assert_eq!(scopes().await.len(), 3);

        let body = proof(&anna, &anna.login_key());
        let deletion = server
            .signed(&anna, &desk.access, Method::DELETE, PATH, Some(body))
            .await;
        let deleted = server
            .send_change(&deletion, &desk.access, Some(&new_id()))
            .await;
        assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
        assert_eq!(scopes().await, [desk_scope, ben_scope]);
    }

    #[sqlx::test]
    async fn late_token_claims_nothing(db: PgPool) {
        // A token that ran out only looks up an answer kept already.
        let server = Server::new(db.clone());
        let (anna, desk, anna_id) = with_backup(&server, "anna").await;
        let body = proof(&anna, &anna.login_key());
        let deletion = server
            .signed(&anna, &desk.access, Method::DELETE, PATH, Some(body))
            .await;
        let before = rows(&db, anna_id).await;
        let late = crate::auth::ran_out(&server.state.config, &desk.access);
        let sent = server.send_change(&deletion, &late, Some(&new_id())).await;
        assert_eq!(sent.status, StatusCode::UNAUTHORIZED);
        assert!(!sent.replayed());
        let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_replays")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(kept, 0);
        assert_eq!(rows(&db, anna_id).await, before);
    }

    #[sqlx::test]
    async fn a_wrong_password_deletes_nothing(db: PgPool) {
        let server = Server::new(db.clone());
        let (anna, desk, anna_id) = with_backup(&server, "anna").await;
        let before = rows(&db, anna_id).await;
        let wrong = NewAccount::new("ben").login_key();
        let (status, answer) = server
            .change(
                &anna,
                &desk.access,
                Method::DELETE,
                PATH,
                &proof(&anna, &wrong),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_of(&answer).0, "wrong_password");
        // A token alone, without the account's signature, deletes nothing either.
        let body = proof(&anna, &anna.login_key());
        let (status, answer) = server
            .send(Method::DELETE, PATH, Some(&desk.access), Some(body))
            .await;
        assert_eq!(
            (status, error_of(&answer).1),
            (StatusCode::FORBIDDEN, NOT_SIGNED)
        );
        assert_eq!(rows(&db, anna_id).await, before);
        let counted: i32 = sqlx::query_scalar("SELECT failures FROM cloud_sign_in_failures")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(counted, 1, "the wrong password counts as a sign-in try");
        assert!(
            server
                .state
                .config
                .backup_root
                .join(anna_id.to_string())
                .exists()
        );
    }

    #[sqlx::test]
    async fn key_change_keeps_account(db: PgPool) {
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await;
        let anna_id = server.account_id("anna").await;
        let body = proof(&anna, &anna.login_key());
        let challenge = server.challenge(&desk.access).await;
        let signature = anna.sign_change(&challenge, "DELETE", PATH, &body);
        let change = key_change(&db).await;
        let delete = server.send_signed(Method::DELETE, PATH, Some(&desk.access), &body, signature);
        let commit = async {
            until_held_up(&db).await;
            change.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(delete, commit);
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(error_of(&answer).1, KEYS_CHANGED);
        assert!(rows(&db, anna_id).await > 0);
    }

    #[sqlx::test]
    async fn sweep_takes_busy_folder(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk, anna_id) = with_backup(&server, "anna").await;
        let upload = server.state.limits.uploads.try_lock(anna_id).unwrap();
        let body = proof(&anna, &anna.login_key());
        let (status, answer) = server
            .change(&anna, &desk.access, Method::DELETE, PATH, &body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        let folder = server.state.config.backup_root.join(anna_id.to_string());
        assert!(folder.exists());
        drop(upload);
        sweep(&server.state).await.unwrap();
        assert!(!folder.exists());
    }

    async fn notes(db: &PgPool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM cloud_deleted_accounts")
            .fetch_one(db)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn sweep_removes_deleted_folders(db: PgPool) {
        let server = Server::new(db.clone());
        let root = server.state.config.backup_root.clone();
        let mut folders = Vec::new();
        for name in ["anna", "ben", "carol"] {
            server.sign_up_device(&NewAccount::new(name)).await;
            let path = root.join(server.account_id(name).await.to_string());
            std::fs::create_dir_all(path.join("blobs")).unwrap();
            std::fs::write(path.join("blobs").join("image"), b"art").unwrap();
            folders.push(path);
        }
        let [anna, ben, carol] = folders.try_into().unwrap();
        // As after a restore into an empty database, a folder no account
        // owns that the database never saw go.
        let unknown = root.join(Uuid::new_v4().to_string());
        std::fs::create_dir_all(&unknown).unwrap();
        let carol_id = server.account_id("carol").await;
        sqlx::query("DELETE FROM cloud_accounts WHERE username IN ('ben', 'carol')")
            .execute(&db)
            .await
            .unwrap();

        let upload = server.state.limits.uploads.try_lock(carol_id).unwrap();
        sweep(&server.state).await.unwrap();
        assert!(!ben.exists());
        assert!(anna.exists() && unknown.exists());
        assert!(carol.exists(), "an upload still writes into it");
        assert_eq!(notes(&db).await, 1);

        drop(upload);
        sweep(&server.state).await.unwrap();
        assert!(!carol.exists());
        assert_eq!(notes(&db).await, 0);
        assert!(anna.exists() && unknown.exists());
    }

    // Only Linux writes a folder's entries to disk, and the server runs there.
    #[cfg(unix)]
    #[sqlx::test]
    async fn note_waits_for_synced_root(db: PgPool) {
        // The test's root was never made, so its sync fails.
        let server = Server::new(db.clone());
        server.sign_up_device(&NewAccount::new("anna")).await;
        sqlx::query("DELETE FROM cloud_accounts")
            .execute(&db)
            .await
            .unwrap();
        sweep(&server.state).await.unwrap();
        assert_eq!(notes(&db).await, 1);
    }
}
