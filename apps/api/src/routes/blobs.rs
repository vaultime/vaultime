// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Artwork blobs: encrypted images stored once per account and shared by every
//! backup that refers to them. Blob ids are keyed hashes of the image, made on
//! the client, so the same image always has the same id and the server cannot
//! tell what it shows.

use std::collections::HashSet;

use axum::Json;
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::StatusCode;
use axum::http::header::CONTENT_LENGTH;
use axum::response::Response;
use tokio::fs;
use uuid::Uuid;

use super::backups::{is_sha256_hex, receive_body, remove_file_if_present, stored_file_response};
use crate::AppState;
use crate::auth::AccountSession;
use crate::config::Config;
use crate::constants::{BYTES_PER_GIB, BYTES_PER_MIB, MAX_BLOB_IDS_PER_REQUEST};
use crate::error::{AppError, AppResult};
use crate::models::{MissingBlobsRequest, MissingBlobsResponse, StorageResponse};

pub async fn missing_blobs<A: AccountSession>(
    auth: A,
    State(state): State<AppState>,
    Json(payload): Json<MissingBlobsRequest>,
) -> AppResult<Json<MissingBlobsResponse>> {
    let ids = validate_blob_ids(&payload.ids, MAX_BLOB_IDS_PER_REQUEST)?;
    let present: HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT id FROM cloud_blobs WHERE account_id = $1 AND id = ANY($2)",
    )
    .bind(auth.account_id())
    .bind(&ids)
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .collect();

    Ok(Json(MissingBlobsResponse {
        missing: ids.into_iter().filter(|id| !present.contains(id)).collect(),
    }))
}

pub async fn upload_blob<A: AccountSession>(
    auth: A,
    State(state): State<AppState>,
    AxumPath(blob_id): AxumPath<String>,
    request: Request,
) -> AppResult<StatusCode> {
    let blob_id = validate_blob_id(&blob_id)?;
    let _upload = state.limits.uploads.lock(auth.account_id()).await?;
    if blob_exists(&state, auth.account_id(), &blob_id).await? {
        return Ok(StatusCode::OK);
    }

    // The declared length turns a hopeless upload away before it starts.
    let declared = request
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse::<i64>().ok());
    let max_blob_bytes = state.config.max_backup_bytes;
    if declared.is_some_and(|bytes| bytes > max_blob_bytes) {
        return Err(too_large(max_blob_bytes));
    }
    let room = artwork_room(&state, auth.account_id(), declared).await?;
    if room <= 0 || declared.is_some_and(|bytes| bytes > room) {
        return Err(storage_full(state.config.max_account_bytes));
    }

    let storage_key = format!("{}/blobs/{blob_id}.{}", auth.account_id(), Uuid::new_v4());
    let final_path = state.config.backup_root.join(&storage_key);
    let temp_path = state.config.backup_root.join(format!("{storage_key}.part"));
    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent).await?;
    }

    let limit = room.min(max_blob_bytes);
    let received = receive_body(request.into_body(), &temp_path, limit).await;
    let size_bytes = match received {
        Ok(Some((size_bytes, _))) => size_bytes,
        Ok(None) => {
            remove_file_if_present(&temp_path).await?;
            return Err(if limit < max_blob_bytes {
                storage_full(state.config.max_account_bytes)
            } else {
                too_large(max_blob_bytes)
            });
        }
        Err(error) => {
            if let Err(cleanup_error) = remove_file_if_present(&temp_path).await {
                tracing::error!(error = %cleanup_error, "failed to remove partial artwork upload");
            }
            return Err(error);
        }
    };
    fs::rename(&temp_path, &final_path).await?;

    let inserted = match sqlx::query(
        "INSERT INTO cloud_blobs (account_id, id, storage_key, size_bytes)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (account_id, id) DO NOTHING",
    )
    .bind(auth.account_id())
    .bind(&blob_id)
    .bind(&storage_key)
    .bind(size_bytes)
    .execute(&state.db)
    .await
    {
        Ok(done) => done.rows_affected(),
        Err(error) => {
            // Its name is new, so without a row no cleanup would find it.
            if let Err(cleanup_error) = remove_file_if_present(&final_path).await {
                tracing::error!(error = %cleanup_error, "failed to remove artwork without a row");
            }
            return Err(error.into());
        }
    };

    // Another upload of the same image won the race, its copy stays.
    if inserted == 0 {
        remove_file_if_present(&final_path).await?;
        return Ok(StatusCode::OK);
    }
    Ok(StatusCode::CREATED)
}

pub async fn download_blob<A: AccountSession>(
    auth: A,
    State(state): State<AppState>,
    AxumPath(blob_id): AxumPath<String>,
) -> AppResult<Response> {
    let blob_id = validate_blob_id(&blob_id)?;
    let (storage_key, size_bytes) = sqlx::query_as::<_, (String, i64)>(
        "SELECT storage_key, size_bytes FROM cloud_blobs WHERE account_id = $1 AND id = $2",
    )
    .bind(auth.account_id())
    .bind(&blob_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::not_found("artwork not found"))?;

    stored_file_response(
        &state.config.backup_root.join(&storage_key),
        size_bytes,
        "artwork file is missing on disk",
    )
    .await
}

pub async fn storage<A: AccountSession>(
    auth: A,
    State(state): State<AppState>,
) -> AppResult<Json<StorageResponse>> {
    let (backup_bytes, artwork_bytes) = usage_parts(&state, auth.account_id()).await?;
    Ok(Json(StorageResponse {
        backup_bytes,
        artwork_bytes,
        limit_bytes: state.config.max_account_bytes,
    }))
}

/// Refers a new backup to its artwork, inside the transaction that creates
/// it. Fails with `missing_artwork` when the account lacks any of the blobs.
pub(super) async fn attach_blobs(
    connection: &mut sqlx::PgConnection,
    account_id: Uuid,
    backup_id: Uuid,
    blob_ids: &[String],
) -> AppResult<()> {
    if blob_ids.is_empty() {
        return Ok(());
    }
    let attached = sqlx::query(
        "INSERT INTO cloud_backup_blobs (backup_id, account_id, blob_id)
         SELECT $1, account_id, id FROM cloud_blobs WHERE account_id = $2 AND id = ANY($3)",
    )
    .bind(backup_id)
    .bind(account_id)
    .bind(blob_ids)
    .execute(connection)
    .await?
    .rows_affected();

    let missing = blob_ids.len() - usize::try_from(attached).unwrap_or(blob_ids.len());
    if missing > 0 {
        return Err(AppError::missing_artwork(format!(
            "{missing} artwork files of this backup are not on the server"
        )));
    }
    Ok(())
}

/// Deletes artwork no backup refers to once it is older than the grace period,
/// which protects artwork uploaded for a backup that is still being put
/// together. Rows go before files: a backup that starts to refer to a blob in
/// the meantime keeps its row, and a blob uploaded again gets a new file name,
/// so removing an old file never touches artwork a backup needs.
pub(super) async fn collect_unreferenced_blobs(
    state: &AppState,
    account_id: Uuid,
) -> AppResult<()> {
    let removed = sqlx::query_scalar::<_, String>(
        "DELETE FROM cloud_blobs b
         WHERE b.account_id = $1
           AND b.uploaded_at < NOW() - make_interval(secs => $2)
           AND NOT EXISTS (
               SELECT 1 FROM cloud_backup_blobs r
               WHERE r.account_id = b.account_id AND r.blob_id = b.id
           )
         RETURNING b.storage_key",
    )
    .bind(account_id)
    .bind(state.config.stale_pending_backup_secs)
    .fetch_all(&state.db)
    .await?;

    for storage_key in &removed {
        if let Err(error) =
            remove_file_if_present(&state.config.backup_root.join(storage_key)).await
        {
            tracing::error!(%account_id, error = %error, "failed to remove unused artwork");
        }
    }
    if !removed.is_empty() {
        tracing::info!(%account_id, count = removed.len(), "removed unused artwork");
    }
    Ok(())
}

/// What a backup's content may still add. While a new backup comes in, an
/// account may go past its storage by up to one backup, since the oldest
/// backups make room only once the new one is stored. A failed upload so
/// never costs an old backup. Artwork no backup refers to counts only past
/// one backup's worth, so made-up artwork cannot take the room the next
/// backup needs, and an account holds at most its storage and two backups.
pub(super) async fn upload_room(state: &AppState, account_id: Uuid) -> AppResult<i64> {
    let config = &state.config;
    let stray = unreferenced_usage(state, account_id).await?;
    let counted = stray.saturating_sub(config.max_backup_bytes).max(0);
    Ok(room_beside(
        config,
        kept_usage(state, account_id).await?.saturating_add(counted),
    ))
}

/// What an upload may add to an account that stores `usage` bytes.
fn room_beside(config: &Config, usage: i64) -> i64 {
    config
        .max_account_bytes
        .saturating_add(config.max_backup_bytes)
        .saturating_sub(usage)
}

/// What an artwork upload may add. Up to the account's storage anything
/// goes, as a backup's artwork arrives before the backup that refers to it.
/// Past it only while the artwork no backup refers to stays within one
/// backup's worth. An upload `declared` to fit below the storage, the usual
/// case, needs no sum of that artwork.
async fn artwork_room(state: &AppState, account_id: Uuid, declared: Option<i64>) -> AppResult<i64> {
    let usage = sqlx::query_scalar::<_, i64>(
        "SELECT
             COALESCE((SELECT SUM(size_bytes) FROM cloud_backups WHERE account_id = $1), 0)::BIGINT
           + COALESCE((SELECT SUM(size_bytes) FROM cloud_blobs WHERE account_id = $1), 0)::BIGINT",
    )
    .bind(account_id)
    .fetch_one(&state.db)
    .await?;
    let config = &state.config;
    let below_storage = config.max_account_bytes.saturating_sub(usage);
    if declared.is_some_and(|bytes| bytes < below_storage) {
        return Ok(below_storage);
    }
    let unreferenced = unreferenced_usage(state, account_id).await?;
    let past_storage = config.max_backup_bytes.saturating_sub(unreferenced);
    Ok(room_beside(config, usage).min(below_storage.max(past_storage)))
}

/// Storage taken by artwork no backup refers to, as a backup's artwork
/// arrives before the backup or a backup that referred to it went.
async fn unreferenced_usage(state: &AppState, account_id: Uuid) -> AppResult<i64> {
    Ok(sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(SUM(b.size_bytes), 0)::BIGINT FROM cloud_blobs b
         WHERE b.account_id = $1 AND NOT EXISTS (
             SELECT 1 FROM cloud_backup_blobs r
             WHERE r.account_id = b.account_id AND r.blob_id = b.id
         )",
    )
    .bind(account_id)
    .fetch_one(&state.db)
    .await?)
}

/// Storage the account keeps: its backups and the artwork they refer to.
/// Artwork no backup needs any more goes with the next cleanup.
pub(super) async fn kept_usage(state: &AppState, account_id: Uuid) -> AppResult<i64> {
    Ok(sqlx::query_scalar::<_, i64>(
        "SELECT
             COALESCE((SELECT SUM(size_bytes) FROM cloud_backups WHERE account_id = $1), 0)::BIGINT
           + COALESCE((SELECT SUM(b.size_bytes) FROM cloud_blobs b
                       WHERE b.account_id = $1 AND EXISTS (
                           SELECT 1 FROM cloud_backup_blobs r
                           WHERE r.account_id = b.account_id AND r.blob_id = b.id
                       )), 0)::BIGINT",
    )
    .bind(account_id)
    .fetch_one(&state.db)
    .await?)
}

async fn usage_parts(state: &AppState, account_id: Uuid) -> AppResult<(i64, i64)> {
    Ok(sqlx::query_as::<_, (i64, i64)>(
        "SELECT
             COALESCE((SELECT SUM(size_bytes) FROM cloud_backups WHERE account_id = $1), 0)::BIGINT,
             COALESCE((SELECT SUM(size_bytes) FROM cloud_blobs WHERE account_id = $1), 0)::BIGINT",
    )
    .bind(account_id)
    .fetch_one(&state.db)
    .await?)
}

async fn blob_exists(state: &AppState, account_id: Uuid, blob_id: &str) -> AppResult<bool> {
    Ok(sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM cloud_blobs WHERE account_id = $1 AND id = $2)",
    )
    .bind(account_id)
    .bind(blob_id)
    .fetch_one(&state.db)
    .await?)
}

/// Blob ids in lower case, without duplicates, in their first order, at
/// most `max` of them.
pub(super) fn validate_blob_ids(ids: &[String], max: usize) -> AppResult<Vec<String>> {
    if ids.len() > max {
        return Err(AppError::bad_request(format!(
            "at most {max} artwork ids per request"
        )));
    }
    let mut seen = HashSet::new();
    let mut valid = Vec::with_capacity(ids.len());
    for id in ids {
        let id = validate_blob_id(id)?;
        if seen.insert(id.clone()) {
            valid.push(id);
        }
    }
    Ok(valid)
}

fn validate_blob_id(id: &str) -> AppResult<String> {
    if is_sha256_hex(id) {
        Ok(id.to_ascii_lowercase())
    } else {
        Err(AppError::bad_request(
            "artwork ids are 64-character hex digests",
        ))
    }
}

fn too_large(max_bytes: i64) -> AppError {
    AppError::bad_request(format!(
        "artwork exceeds the {} MiB size limit",
        max_bytes / BYTES_PER_MIB
    ))
}

pub(super) fn storage_full(max_account_bytes: i64) -> AppError {
    let limit = if max_account_bytes % BYTES_PER_GIB == 0 {
        format!("{} GiB", max_account_bytes / BYTES_PER_GIB)
    } else {
        format!("{} MiB", max_account_bytes / BYTES_PER_MIB)
    };
    AppError::storage_full(format!(
        "this account's {limit} of cloud storage is full. Delete older backups to make room."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_ids_are_lowercased_and_deduplicated() {
        let upper = "A".repeat(64);
        let lower = "a".repeat(64);
        let other = "b".repeat(64);
        assert_eq!(
            validate_blob_ids(&[upper, other.clone(), lower.clone()], 3).unwrap(),
            vec![lower, other]
        );
    }

    #[test]
    fn rejects_ids_that_could_leave_the_folder() {
        assert!(validate_blob_id("../../etc/passwd").is_err());
        assert!(validate_blob_id(&format!("{}/x", "a".repeat(62))).is_err());
    }

    #[test]
    fn a_request_names_a_limited_number_of_ids() {
        let ids = vec!["a".repeat(64); 3];
        assert!(validate_blob_ids(&ids, 3).is_ok());
        assert!(validate_blob_ids(&ids, 2).is_err());
    }
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use axum::http::{Method, StatusCode};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::constants::MAX_BLOB_IDS_PER_REQUEST;
    use crate::testing::{NewAccount, Server, error_of};

    fn id(index: u8) -> String {
        format!("{index:02x}").repeat(32)
    }

    async fn put(server: &Server, token: &str, blob: &str, content: &[u8]) -> StatusCode {
        server
            .raw(
                Method::PUT,
                &format!("/v1/blobs/{blob}"),
                Some(token),
                "application/octet-stream",
                content.to_vec(),
            )
            .await
            .0
    }

    async fn missing(server: &Server, token: &str, ids: &[String]) -> Value {
        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/blobs/missing",
                Some(token),
                Some(json!({ "ids": ids })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["missing"].clone()
    }

    fn backup_with(blobs: &[String]) -> Value {
        json!({
            "checksum": "ab".repeat(32),
            "backup_created_at": "2026-11-29T20:00:00Z",
            "blob_ids": blobs,
        })
    }

    #[sqlx::test]
    async fn artwork_goes_up_once_and_backups_need_all_of_theirs(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        let (cover, banner) = (id(1), id(2));
        assert_eq!(
            missing(&server, &token, &[cover.clone(), banner.clone()]).await,
            json!([cover, banner])
        );

        assert_eq!(
            put(&server, &token, &cover.to_ascii_uppercase(), b"cover art").await,
            StatusCode::CREATED
        );
        assert_eq!(
            put(&server, &token, &cover, b"cover art").await,
            StatusCode::OK
        );
        assert_eq!(
            missing(&server, &token, &[cover.clone(), banner.clone()]).await,
            json!([banner])
        );
        let (status, downloaded) = server
            .raw(
                Method::GET,
                &format!("/v1/blobs/{cover}"),
                Some(&token),
                "",
                Vec::new(),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(downloaded, b"cover art");

        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/backups",
                Some(&token),
                Some(backup_with(&[cover.clone(), banner])),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(error_of(&answer).0, "missing_artwork");
        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/backups",
                Some(&token),
                Some(backup_with(&[cover])),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");

        let (_, storage) = server
            .send(Method::GET, "/v1/storage", Some(&token), None)
            .await;
        assert_eq!(
            storage,
            json!({ "backup_bytes": 0, "artwork_bytes": 9, "limit_bytes": 4096 })
        );
    }

    #[sqlx::test]
    async fn a_backup_refers_to_more_artwork_than_one_missing_check_asks_about(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        // Past the ids of a missing check and past axum's default body limit.
        let many: Vec<String> = (0..40_000_u32).map(|n| format!("{n:064x}")).collect();
        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/blobs/missing",
                Some(&token),
                Some(json!({ "ids": &many[..=MAX_BLOB_IDS_PER_REQUEST] })),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/backups",
                Some(&token),
                Some(backup_with(&many)),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(
            error_of(&answer),
            (
                "missing_artwork",
                "40000 artwork files of this backup are not on the server"
            )
        );
    }

    #[sqlx::test]
    async fn the_cleanup_keeps_new_artwork_and_what_an_unfinished_backup_needs(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        for index in 1..=3 {
            assert_eq!(
                put(&server, &token, &id(index), b"art").await,
                StatusCode::CREATED
            );
        }
        // Only the third is within the grace period, the second is what an
        // unfinished backup refers to.
        sqlx::query(
            "UPDATE cloud_blobs SET uploaded_at = NOW() - INTERVAL '2 hours' WHERE id <> $1",
        )
        .bind(id(3))
        .execute(&server.db)
        .await
        .unwrap();
        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/backups",
                Some(&token),
                Some(backup_with(&[id(2)])),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");

        let account = sqlx::query_scalar::<_, Uuid>("SELECT id FROM cloud_accounts")
            .fetch_one(&server.db)
            .await
            .unwrap();
        super::collect_unreferenced_blobs(&server.state, account)
            .await
            .unwrap();
        let all = [id(1), id(2), id(3)];
        assert_eq!(missing(&server, &token, &all).await, json!([id(1)]));
        let folder = server.state.config.backup_root.join(account.to_string());
        assert_eq!(std::fs::read_dir(folder.join("blobs")).unwrap().count(), 2);
    }

    #[sqlx::test]
    async fn artwork_whose_row_fails_leaves_no_file(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        sqlx::query("ALTER TABLE cloud_blobs ADD CONSTRAINT refused CHECK (size_bytes < 0)")
            .execute(&server.db)
            .await
            .unwrap();
        assert_eq!(
            put(&server, &token, &id(1), b"cover art").await,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        let account = sqlx::query_scalar::<_, Uuid>("SELECT id FROM cloud_accounts")
            .fetch_one(&server.db)
            .await
            .unwrap();
        let folder = server.state.config.backup_root.join(account.to_string());
        let left = std::fs::read_dir(folder.join("blobs")).unwrap().count();
        assert_eq!(left, 0);
    }

    #[sqlx::test]
    async fn artwork_has_a_size_limit_and_stays_with_its_account(db: PgPool) {
        let server = Server::new(db);
        let owner = server.sign_up("player@example.com").await.access;
        let other = server.sign_up("friend@example.com").await.access;
        assert_eq!(
            put(&server, &owner, &id(3), &[0; 2000]).await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            put(&server, &owner, "not-a-digest", b"x").await,
            StatusCode::BAD_REQUEST
        );

        assert_eq!(
            put(&server, &owner, &id(4), b"mine").await,
            StatusCode::CREATED
        );
        let (status, _) = server
            .raw(
                Method::GET,
                &format!("/v1/blobs/{}", id(4)),
                Some(&other),
                "",
                Vec::new(),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(missing(&server, &other, &[id(4)]).await, json!([id(4)]));
    }

    #[sqlx::test]
    async fn artwork_no_backup_needs_keeps_the_room_a_backup_needs(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await.access;
        let art = vec![7_u8; 1000];
        let put_art = |index: u8| {
            let (server, pc, art) = (&server, pc.clone(), art.clone());
            async move {
                let path = format!("/v2/blobs/{}", id(index));
                let octets = "application/octet-stream";
                server
                    .raw(Method::PUT, &path, Some(&pc), octets, art)
                    .await
                    .0
            }
        };

        // Up to the storage, 4096 bytes here, artwork comes in before its backup.
        for index in 1..=4 {
            assert_eq!(put_art(index).await, StatusCode::CREATED);
        }
        // Past it only within one backup's worth, 1024 bytes, of artwork no
        // backup refers to.
        assert_eq!(put_art(5).await, StatusCode::PAYLOAD_TOO_LARGE);
        let backup_of_pc = |status: &'static str, content: &[u8]| {
            let (db, checksum) = (server.db.clone(), hex::encode(Sha256::digest(content)));
            async move {
                let backup = Uuid::new_v4();
                sqlx::query(
                    "INSERT INTO cloud_backups (id, account_id, device_id, storage_key, checksum,
                         size_bytes, backup_created_at, status)
                     SELECT $1, account_id, id,
                         account_id::text || '/' || $1::text || '.vaultime.enc',
                         $2, 0, NOW(), $3
                     FROM cloud_devices WHERE client_device_id = 'pc-anna'",
                )
                .bind(backup)
                .bind(checksum)
                .bind(status)
                .execute(&db)
                .await
                .unwrap();
                backup
            }
        };
        // Once a backup refers to all of it, made-up artwork may take that
        // one backup's worth.
        let stored = backup_of_pc("complete", b"").await;
        sqlx::query(
            "INSERT INTO cloud_backup_blobs (backup_id, account_id, blob_id)
             SELECT $1, account_id, id FROM cloud_blobs",
        )
        .bind(stored)
        .execute(&server.db)
        .await
        .unwrap();
        assert_eq!(put_art(5).await, StatusCode::CREATED);
        assert_eq!(put_art(6).await, StatusCode::PAYLOAD_TOO_LARGE);

        // That artwork leaves the next backup its room past the storage.
        let content = vec![9_u8; 1000];
        let backup = backup_of_pc("pending", &content).await;
        let path = format!("/v2/backups/{backup}/content");
        let octets = "application/octet-stream";
        let (status, answer) = server
            .raw(Method::PUT, &path, Some(&pc), octets, content)
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&answer)
        );
    }

    #[sqlx::test]
    async fn artwork_no_backup_needs_counts_against_a_backup_past_one_backup(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await.access;
        let octets = "application/octet-stream";
        // Made-up artwork may fill the storage, 4096 bytes here.
        for index in 1..=4 {
            let path = format!("/v2/blobs/{}", id(index));
            let (status, _) = server
                .raw(Method::PUT, &path, Some(&pc), octets, vec![7_u8; 1000])
                .await;
            assert_eq!(status, StatusCode::CREATED);
        }
        let content = vec![9_u8; 1000];
        let backup = |status: &'static str, size: i64, content: &[u8]| {
            let (db, checksum) = (server.db.clone(), hex::encode(Sha256::digest(content)));
            async move {
                let backup = Uuid::new_v4();
                sqlx::query(
                    "INSERT INTO cloud_backups (id, account_id, device_id, storage_key, checksum,
                         size_bytes, backup_created_at, status)
                     SELECT $1, account_id, id,
                         account_id::text || '/' || $1::text || '.vaultime.enc',
                         $2, $3, NOW(), $4
                     FROM cloud_devices WHERE client_device_id = 'pc-anna'",
                )
                .bind(backup)
                .bind(checksum)
                .bind(size)
                .bind(status)
                .execute(&db)
                .await
                .unwrap();
                backup
            }
        };
        // Past one backup's worth, 1024 bytes, it counts against what a
        // backup adds, so the account never holds more than the storage and
        // two backups.
        backup("complete", 1200, b"").await;
        let pending = backup("pending", 0, &content).await;
        let path = format!("/v2/backups/{pending}/content");
        let (status, _) = server
            .raw(Method::PUT, &path, Some(&pc), octets, content)
            .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[sqlx::test]
    async fn devices_of_0_8_share_their_account_artwork_and_keys(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let phone = server.add_device(&anna, "phone-anna").await;
        let cover = id(1);
        let path = format!("/v2/blobs/{cover}");
        let octets = "application/octet-stream";
        let (status, _) = server
            .raw(
                Method::PUT,
                &path,
                Some(&pc.access),
                octets,
                b"sealed".to_vec(),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, answer) = server
            .send(
                Method::POST,
                "/v2/blobs/missing",
                Some(&phone.access),
                Some(json!({ "ids": [cover, id(2)] })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["missing"], json!([id(2)]));
        let (status, bytes) = server
            .raw(Method::GET, &path, Some(&phone.access), octets, Vec::new())
            .await;
        assert_eq!(
            (status, bytes.as_slice()),
            (StatusCode::OK, b"sealed".as_slice())
        );
        let (_, storage) = server
            .send(Method::GET, "/v2/storage", Some(&phone.access), None)
            .await;
        assert_eq!(storage["artwork_bytes"], 6);
        let (status, keys) = server
            .send(Method::GET, "/v2/ledger-keys", Some(&phone.access), None)
            .await;
        assert_eq!((status, keys), (StatusCode::OK, json!([])));
        let (status, list) = server
            .send(Method::GET, "/v2/backups", Some(&phone.access), None)
            .await;
        assert_eq!((status, list), (StatusCode::OK, json!([])));
    }
}
