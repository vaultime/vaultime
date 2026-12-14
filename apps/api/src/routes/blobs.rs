// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Artwork blobs: encrypted images stored once per account and shared by every
//! backup that refers to them. Blob ids are keyed hashes of the image, made on
//! the client, so the same image always has the same id and the server cannot
//! tell what it shows. A device uploads only the artwork an unfinished backup
//! of its own names, which its PC's writer key signed, so a token alone adds
//! nothing that takes room.

use std::collections::HashSet;

use axum::Json;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::StatusCode;
use axum::http::header::CONTENT_LENGTH;
use axum::response::Response;
use serde::Deserialize;
use tokio::fs;
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

use super::backups::{
    UNFINISHED_EXTENSION, is_sha256_hex, receive_body, remove_file_if_present, stored_file_response,
};
use crate::AppState;
use crate::auth::{AccountSession, DeviceSession};
use crate::config::Config;
use crate::constants::{
    BLOB_PAGE_IDS, BYTES_PER_GIB, BYTES_PER_KIB, BYTES_PER_MIB, IMAGE_BLOCK_BYTES,
};
use crate::error::{AppError, AppResult};
use crate::files::{make_folder, sync_folder};
use crate::models::StorageResponse;
use crate::requests::{Work, paced_body};

/// The folder in an account's folder that holds its artwork.
pub(super) const BLOB_FOLDER: &str = "blobs";

/// Why artwork no backup of the uploading device names is refused.
const NOT_WANTED: &str = "no backup of this device waits for this artwork";

/// Takes an image an unfinished backup of the device names. One the account
/// holds already, as another device uploaded it meanwhile, only joins the
/// backup.
pub async fn upload_blob(
    session: DeviceSession,
    State(state): State<AppState>,
    AxumPath(blob_id): AxumPath<String>,
    work: Work,
    request: Request,
) -> AppResult<StatusCode> {
    let blob_id = validate_blob_id(&blob_id)?;
    let account_id = session.account_id;
    let upload = state.limits.uploads.lock(account_id).await?;
    // In flight from here on, so the cap of connections never closes it.
    if !work.begin() {
        return Err(AppError::closing());
    }
    let present = blob_exists(&state, account_id, &blob_id).await?;
    let Some(backup_id) = wanting_backup(&state, &session, &blob_id).await? else {
        if present {
            return Ok(StatusCode::OK);
        }
        return Err(AppError::conflict(NOT_WANTED));
    };
    if present {
        let mut tx = state.db.begin().await?;
        receive_wanted(&mut tx, account_id, backup_id, &blob_id).await?;
        tx.commit().await?;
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
    // An image takes a block at least.
    let room = upload_room(&state, account_id).await?;
    if room < IMAGE_BLOCK_BYTES || declared.is_some_and(|bytes| bytes > room) {
        return Err(storage_full(state.config.max_account_bytes));
    }

    let storage_key = format!("{account_id}/{BLOB_FOLDER}/{blob_id}.{}", Uuid::new_v4());
    let root = &state.config.backup_root;
    let final_path = root.join(&storage_key);
    let temp_path = root.join(format!("{storage_key}.{UNFINISHED_EXTENSION}"));
    let folder = final_path.parent().unwrap_or(root);
    make_folder(folder, Some(root)).await?;

    let limit = room.min(max_blob_bytes);
    let received = receive_body(paced_body(request), &temp_path, limit).await;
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
    // Noted as a file the server lets go of before it takes its name, so a
    // server stopped before its row is saved leaves no file for good. Saving
    // the row takes the note off.
    let noted =
        sqlx::query("INSERT INTO cloud_removed_files (account_id, storage_key) VALUES ($1, $2)")
            .bind(account_id)
            .bind(&storage_key)
            .execute(&state.db)
            .await;
    if let Err(error) = noted {
        if let Err(cleanup_error) = remove_file_if_present(&temp_path).await {
            tracing::error!(error = %cleanup_error, "failed to remove partial artwork upload");
        }
        return Err(error.into());
    }
    fs::rename(&temp_path, &final_path).await?;
    // Before the row names it, as the sweep takes a part file no row names.
    sync_folder(folder).await?;

    // In a task of its own, so a request that goes away while the row is
    // saved holds the lock until it is, and no upload or cleanup of the
    // account finds the image half saved.
    let blob = NewBlob {
        account_id,
        backup_id,
        blob_id,
        storage_key,
        size_bytes,
    };
    tokio::spawn(store_blob(state, upload, blob))
        .await
        .map_err(|error| AppError::internal(format!("saving artwork failed: {error}")))??;
    Ok(StatusCode::CREATED)
}

/// An image whose file is in place, for the backup `backup_id`.
struct NewBlob {
    account_id: Uuid,
    backup_id: Uuid,
    blob_id: String,
    storage_key: String,
    size_bytes: i64,
}

/// Saves the row of `blob` and refers its backup to it, holding `upload`
/// until that is done or its file went.
async fn store_blob(state: AppState, upload: OwnedMutexGuard<()>, blob: NewBlob) -> AppResult<()> {
    let stored = async {
        let mut tx = state.db.begin().await?;
        sqlx::query(
            "INSERT INTO cloud_blobs (account_id, id, storage_key, size_bytes)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(blob.account_id)
        .bind(&blob.blob_id)
        .bind(&blob.storage_key)
        .bind(blob.size_bytes)
        .execute(&mut *tx)
        .await?;
        receive_wanted(&mut tx, blob.account_id, blob.backup_id, &blob.blob_id).await?;
        tx.commit().await?;
        AppResult::Ok(())
    }
    .await;
    if stored.is_err() {
        // No row names its new name, so it goes now, or else by its note.
        let file = state.config.backup_root.join(&blob.storage_key);
        if let Err(cleanup_error) = remove_file_if_present(&file).await {
            tracing::error!(error = %cleanup_error, "failed to remove artwork without a row");
        }
    }
    drop(upload);
    stored
}

/// The unfinished backup of the session's device that waits for `blob_id`.
async fn wanting_backup(
    state: &AppState,
    session: &DeviceSession,
    blob_id: &str,
) -> AppResult<Option<Uuid>> {
    Ok(sqlx::query_scalar::<_, Uuid>(
        "SELECT w.backup_id FROM cloud_backup_wanted_blobs w
         JOIN cloud_backups b ON b.id = w.backup_id
         WHERE w.account_id = $1 AND w.blob_id = $2
           AND b.device_id = $3 AND b.status = 'pending'
         LIMIT 1",
    )
    .bind(session.account_id)
    .bind(blob_id)
    .bind(session.device_id)
    .fetch_optional(&state.db)
    .await?)
}

/// Refers the backup `backup_id` to the artwork it waited for, which the
/// account holds now, and notes the upload's progress, so a backup whose
/// artwork is still coming in never counts as abandoned. Refuses the image
/// once the backup went, as when it was deleted while the image came in.
async fn receive_wanted(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    backup_id: Uuid,
    blob_id: &str,
) -> AppResult<()> {
    // Holds the row, so the backup cannot go before this commits.
    sqlx::query_scalar::<_, Uuid>(
        "UPDATE cloud_backups SET uploaded_at = NOW()
         WHERE id = $1 AND status = 'pending'
         RETURNING id",
    )
    .bind(backup_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| AppError::conflict(NOT_WANTED))?;
    sqlx::query(
        "INSERT INTO cloud_backup_blobs (backup_id, account_id, blob_id)
         VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(backup_id)
    .bind(account_id)
    .bind(blob_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("DELETE FROM cloud_backup_wanted_blobs WHERE backup_id = $1 AND blob_id = $2")
        .bind(backup_id)
        .bind(blob_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn download_blob(
    auth: DeviceSession,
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

/// Where a page of the account's images starts.
#[derive(Debug, Deserialize)]
pub struct BlobPage {
    /// The last id of the page before, if any.
    after: Option<String>,
}

/// A page of an account's images after `$2`, bound by a value on every run,
/// so a plan made once for all of them still starts its scan at the page.
const PAGE_QUERY: &str = "SELECT id FROM cloud_blobs
     WHERE account_id = $1 AND id > COALESCE($2::TEXT, '')
     ORDER BY id
     LIMIT $3";

/// The ids of the images the account holds, so a device can tell which of
/// its images are there under names it no longer gives new ones, without
/// naming any of the others that way. A page holds `BLOB_PAGE_IDS` of them
/// in the order of their ids, which are lowercase hex of one length, from
/// the one after `after`. A page with fewer is the last.
pub async fn list_blobs(
    auth: DeviceSession,
    State(state): State<AppState>,
    Query(page): Query<BlobPage>,
) -> AppResult<Json<Vec<String>>> {
    let after = page.after.as_deref().map(validate_blob_id).transpose()?;
    let ids = sqlx::query_scalar::<_, String>(PAGE_QUERY)
        .bind(auth.account_id())
        .bind(after)
        .bind(i64::try_from(BLOB_PAGE_IDS).unwrap_or(i64::MAX))
        .fetch_all(&state.db)
        .await?;
    Ok(Json(ids))
}

pub async fn storage(
    auth: DeviceSession,
    State(state): State<AppState>,
) -> AppResult<Json<StorageResponse>> {
    let (backup_bytes, artwork_bytes, cleanup_failing_secs) =
        usage_parts(&state, auth.account_id()).await?;
    Ok(Json(StorageResponse {
        backup_bytes,
        artwork_bytes,
        limit_bytes: state.config.max_account_bytes,
        // A clock set back since the failure reads as one just now.
        cleanup_failing_secs: cleanup_failing_secs.map(|secs| secs.max(0)),
    }))
}

/// Refers a new backup to its artwork, inside the transaction that creates
/// it: to the images the account holds, and as waiting for the others,
/// which it returns, so its device uploads them next.
pub(super) async fn attach_blobs(
    connection: &mut sqlx::PgConnection,
    account_id: Uuid,
    backup_id: Uuid,
    blob_ids: &[String],
) -> AppResult<Vec<String>> {
    if blob_ids.is_empty() {
        return Ok(Vec::new());
    }
    let present: HashSet<String> = sqlx::query_scalar::<_, String>(
        "INSERT INTO cloud_backup_blobs (backup_id, account_id, blob_id)
         SELECT $1, account_id, id FROM cloud_blobs WHERE account_id = $2 AND id = ANY($3)
         RETURNING blob_id",
    )
    .bind(backup_id)
    .bind(account_id)
    .bind(blob_ids)
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .collect();
    let missing: Vec<String> = blob_ids
        .iter()
        .filter(|id| !present.contains(*id))
        .cloned()
        .collect();
    sqlx::query(
        "INSERT INTO cloud_backup_wanted_blobs (backup_id, account_id, blob_id)
         SELECT $1, $2, id FROM UNNEST($3::TEXT[]) AS id",
    )
    .bind(backup_id)
    .bind(account_id)
    .bind(&missing)
    .execute(&mut *connection)
    .await?;
    Ok(missing)
}

/// How many images the backup `backup_id` still waits for.
pub(super) async fn still_wanted(state: &AppState, backup_id: Uuid) -> AppResult<i64> {
    Ok(sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM cloud_backup_wanted_blobs WHERE backup_id = $1",
    )
    .bind(backup_id)
    .fetch_one(&state.db)
    .await?)
}

/// Deletes artwork no backup refers to once it is older than the grace period.
/// An unfinished backup refers to each image as it comes in, so the grace
/// keeps those of one that went, as a PC that starts anew drops its last,
/// for the PC's next try. Rows go before files: a backup that starts to
/// refer to a blob in the meantime keeps its row, and a blob uploaded again
/// gets a new file name, so removing an old file never touches artwork a
/// backup needs.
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

/// What an upload, a backup's artwork or its content, may still add. While
/// a new backup comes in, an account may go past its storage by up to one
/// backup, since the oldest backups make room only once the new one is
/// stored. A failed upload so never costs an old backup. Artwork that a
/// removed backup left behind counts only past one backup's worth until the
/// cleanup takes it, so an account holds at most its storage and two
/// backups.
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

/// Storage taken by artwork no backup refers to, as a backup that referred
/// to it went, each image a block at least.
async fn unreferenced_usage(state: &AppState, account_id: Uuid) -> AppResult<i64> {
    Ok(sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(SUM(GREATEST(b.size_bytes, $2)), 0)::BIGINT FROM cloud_blobs b
         WHERE b.account_id = $1 AND NOT EXISTS (
             SELECT 1 FROM cloud_backup_blobs r
             WHERE r.account_id = b.account_id AND r.blob_id = b.id
         )",
    )
    .bind(account_id)
    .bind(IMAGE_BLOCK_BYTES)
    .fetch_one(&state.db)
    .await?)
}

/// Storage the account keeps: its backups and the artwork they refer to,
/// each image a block at least. Artwork no backup needs any more goes with
/// the next cleanup.
async fn kept_usage(state: &AppState, account_id: Uuid) -> AppResult<i64> {
    usage_of(state, account_id, false).await
}

/// Storage the account's complete backups keep, with the artwork they
/// refer to, each image a block at least. Old backups make room only for
/// these, so artwork of a backup still coming in never costs one, as its
/// upload may yet fail.
pub(super) async fn complete_usage(state: &AppState, account_id: Uuid) -> AppResult<i64> {
    usage_of(state, account_id, true).await
}

/// `kept_usage`, or with `complete_only` `complete_usage`.
async fn usage_of(state: &AppState, account_id: Uuid, complete_only: bool) -> AppResult<i64> {
    Ok(sqlx::query_scalar::<_, i64>(
        "WITH kept AS (
             SELECT id, size_bytes FROM cloud_backups
             WHERE account_id = $1 AND (NOT $3 OR status = 'complete')
         )
         SELECT
             COALESCE((SELECT SUM(size_bytes) FROM kept), 0)::BIGINT
           + COALESCE((SELECT SUM(GREATEST(b.size_bytes, $2)) FROM cloud_blobs b
                       WHERE b.account_id = $1 AND EXISTS (
                           SELECT 1 FROM cloud_backup_blobs r
                           WHERE r.account_id = b.account_id AND r.blob_id = b.id
                             AND r.backup_id IN (SELECT id FROM kept)
                       )), 0)::BIGINT",
    )
    .bind(account_id)
    .bind(IMAGE_BLOCK_BYTES)
    .bind(complete_only)
    .fetch_one(&state.db)
    .await?)
}

/// The bytes of the account's backups and of its artwork, each image a
/// block at least, and for how many seconds of the server's clock its
/// cleanup has failed, if it does.
async fn usage_parts(state: &AppState, account_id: Uuid) -> AppResult<(i64, i64, Option<i64>)> {
    Ok(sqlx::query_as::<_, (i64, i64, Option<i64>)>(
        "SELECT
             COALESCE((SELECT SUM(size_bytes) FROM cloud_backups WHERE account_id = $1), 0)::BIGINT,
             COALESCE((SELECT SUM(GREATEST(size_bytes, $2)) FROM cloud_blobs
                       WHERE account_id = $1), 0)::BIGINT,
             (SELECT FLOOR(EXTRACT(EPOCH FROM NOW() - cleanup_failed_at))::BIGINT
              FROM cloud_accounts WHERE id = $1)",
    )
    .bind(account_id)
    .bind(IMAGE_BLOCK_BYTES)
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
        "artwork exceeds the {} size limit",
        in_units(max_bytes)
    ))
}

/// `bytes` by the largest unit it fills, whole gibibytes as such, so a
/// limit under a mebibyte never reads as none.
pub(super) fn in_units(bytes: i64) -> String {
    if bytes >= BYTES_PER_GIB && bytes % BYTES_PER_GIB == 0 {
        format!("{} GiB", bytes / BYTES_PER_GIB)
    } else if bytes >= BYTES_PER_MIB {
        format!("{} MiB", bytes / BYTES_PER_MIB)
    } else if bytes >= BYTES_PER_KIB {
        format!("{} KiB", bytes / BYTES_PER_KIB)
    } else {
        format!("{bytes} bytes")
    }
}

pub(super) fn storage_full(max_account_bytes: i64) -> AppError {
    AppError::storage_full(format!(
        "this account's {} of cloud storage is full. Delete older backups to make room.",
        in_units(max_account_bytes)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_in_units() {
        let read = [
            (BYTES_PER_GIB, "1 GiB"),
            (BYTES_PER_GIB * 3 / 2, "1536 MiB"),
            (512 * BYTES_PER_MIB, "512 MiB"),
            (500_000, "488 KiB"),
            (64 * BYTES_PER_KIB, "64 KiB"),
            (512, "512 bytes"),
        ];
        for (bytes, words) in read {
            assert_eq!(in_units(bytes), words);
        }
    }

    #[test]
    fn blob_ids_lowercased_and_deduplicated() {
        let upper = "A".repeat(64);
        let lower = "a".repeat(64);
        let other = "b".repeat(64);
        assert_eq!(
            validate_blob_ids(&[upper, other.clone(), lower.clone()], 3).unwrap(),
            vec![lower, other]
        );
    }

    #[test]
    fn rejects_ids_leaving_folder() {
        assert!(validate_blob_id("../../etc/passwd").is_err());
        assert!(validate_blob_id(&format!("{}/x", "a".repeat(62))).is_err());
    }

    #[test]
    fn ids_per_request_capped() {
        let ids = vec!["a".repeat(64); 3];
        assert!(validate_blob_ids(&ids, 3).is_ok());
        assert!(validate_blob_ids(&ids, 2).is_err());
    }
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use axum::body::Body;
    use axum::http::header::AUTHORIZATION;
    use axum::http::{Method, Request, StatusCode};
    use serde_json::{Value, json};
    use sqlx::PgPool;
    use tower::ServiceExt;

    use crate::constants::{BLOB_PAGE_IDS, IMAGE_BLOCK_BYTES};
    use crate::testing::{NewAccount, Pc, Server, Session, error_of, held_body, until_held_up};

    fn id(index: u8) -> String {
        format!("{index:02x}").repeat(32)
    }

    fn ids(indexes: impl IntoIterator<Item = u8>) -> Vec<String> {
        indexes.into_iter().map(id).collect()
    }

    async fn put(server: &Server, token: &str, blob: &str, content: &[u8]) -> StatusCode {
        server
            .raw(
                Method::PUT,
                &format!("/v2/blobs/{blob}"),
                Some(token),
                "application/octet-stream",
                content.to_vec(),
            )
            .await
            .0
    }

    async fn get(server: &Server, token: &str, blob: &str) -> (StatusCode, Vec<u8>) {
        server
            .raw(
                Method::GET,
                &format!("/v2/blobs/{blob}"),
                Some(token),
                "",
                Vec::new(),
            )
            .await
    }

    /// Anna on her PC, registered to back up.
    async fn anna(server: &Server) -> (NewAccount, Session, Pc) {
        let anna = NewAccount::new("anna");
        let session = server.sign_up_device(&anna).await;
        let mut pc = server.pc(&anna, "pc-anna").await;
        server.register_pc(&anna, &session.access, &mut pc).await;
        (anna, session, pc)
    }

    /// Creates a backup of `content` naming `blobs` and returns its id and
    /// the artwork the server asks for.
    async fn create(
        server: &Server,
        token: &str,
        pc: &mut Pc,
        content: &[u8],
        blobs: &[String],
    ) -> (String, Value) {
        let (status, created) = server.create_backup(token, pc, content, blobs).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        (
            created["id"].as_str().unwrap().to_owned(),
            created["missing_blob_ids"].clone(),
        )
    }

    #[sqlx::test]
    async fn lists_own_images_only(db: PgPool) {
        let server = Server::new(db);
        let (_, desk, mut pc) = anna(&server).await;
        let token = desk.access;
        let both = [id(2), id(1)];
        create(&server, &token, &mut pc, b"one", &both).await;
        for blob in &both {
            assert_eq!(
                put(&server, &token, blob, b"art").await,
                StatusCode::CREATED
            );
        }
        let listed = server
            .send(Method::GET, "/v2/blobs", Some(&token), None)
            .await;
        assert_eq!(listed, (StatusCode::OK, json!(ids([1, 2]))));

        let ben = server.sign_up_device(&NewAccount::new("ben")).await.access;
        let listed = server
            .send(Method::GET, "/v2/blobs", Some(&ben), None)
            .await;
        assert_eq!(listed, (StatusCode::OK, json!([])));
    }

    /// The page of the account's images after `after`.
    async fn page(server: &Server, token: &str, after: Option<&str>) -> Vec<String> {
        let path = match after {
            Some(after) => format!("/v2/blobs?after={after}"),
            None => "/v2/blobs".to_owned(),
        };
        let (status, listed) = server.send(Method::GET, &path, Some(token), None).await;
        assert_eq!(status, StatusCode::OK, "{listed}");
        serde_json::from_value(listed).unwrap()
    }

    #[sqlx::test]
    async fn pages_scan_from_their_place(db: PgPool) {
        // A plan made once for every page, as PostgreSQL may take one after
        // a few runs, still starts the index scan at the page.
        let mut connection = db.acquire().await.unwrap();
        let settings = [
            "SET plan_cache_mode = force_generic_plan",
            "SET enable_seqscan = off",
            "SET enable_bitmapscan = off",
        ];
        for setting in settings {
            sqlx::query(setting)
                .execute(&mut *connection)
                .await
                .unwrap();
        }
        let prepare = format!("PREPARE page(UUID, TEXT, BIGINT) AS {}", super::PAGE_QUERY);
        sqlx::query(sqlx::AssertSqlSafe(prepare))
            .execute(&mut *connection)
            .await
            .unwrap();
        let plan: Vec<String> = sqlx::query_scalar(
            "EXPLAIN EXECUTE page('00000000-0000-0000-0000-000000000000', NULL, 1000)",
        )
        .fetch_all(&mut *connection)
        .await
        .unwrap();
        assert!(
            plan.iter()
                .any(|line| line.contains("Index Cond") && line.contains("id >")),
            "{plan:#?}"
        );
    }

    #[sqlx::test]
    async fn images_listed_in_pages(db: PgPool) {
        let server = Server::new(db);
        let (_, desk, _) = anna(&server).await;
        let token = desk.access;
        // One more than a page, by SQL, as uploads would only take time.
        let mut all: Vec<String> = sqlx::query_scalar(
            "INSERT INTO cloud_blobs (account_id, id, storage_key, size_bytes)
             SELECT a.id, encode(sha256(convert_to('image ' || n, 'UTF8')), 'hex'),
                 a.id::text || '/blobs/' || n, 0
             FROM cloud_accounts a, generate_series(1, $1) AS n
             RETURNING id",
        )
        .bind(i64::try_from(BLOB_PAGE_IDS + 1).unwrap())
        .fetch_all(&server.db)
        .await
        .unwrap();
        all.sort();

        let first = page(&server, &token, None).await;
        assert_eq!(first, all[..BLOB_PAGE_IDS]);
        let rest = page(&server, &token, first.last().map(String::as_str)).await;
        assert_eq!(rest, all[BLOB_PAGE_IDS..]);
        let after_all = page(&server, &token, rest.last().map(String::as_str)).await;
        assert!(after_all.is_empty());
        let (status, _) = server
            .send(Method::GET, "/v2/blobs?after=desk", Some(&token), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test]
    async fn artwork_goes_up_once(db: PgPool) {
        let server = Server::with(db, |config| config.min_backup_interval_secs = 0);
        let (_, desk, mut pc) = anna(&server).await;
        let token = desk.access;
        let (cover, banner) = (id(1), id(2));
        let both = [cover.clone(), banner.clone()];
        let (backup, missing) = create(&server, &token, &mut pc, b"one", &both).await;
        assert_eq!(missing, json!(both));

        assert_eq!(
            put(&server, &token, &cover.to_ascii_uppercase(), b"cover art").await,
            StatusCode::CREATED
        );
        assert_eq!(
            put(&server, &token, &cover, b"cover art").await,
            StatusCode::OK
        );
        // The content waits for all of its artwork.
        let (status, answer) = server.upload(&token, &backup, b"one").await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(
            error_of(&answer),
            (
                "missing_artwork",
                "1 artwork files of this backup are not on the server yet"
            )
        );
        assert_eq!(
            put(&server, &token, &banner, b"banner").await,
            StatusCode::CREATED
        );
        let (status, answer) = server.upload(&token, &backup, b"one").await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            get(&server, &token, &cover).await,
            (StatusCode::OK, b"cover art".to_vec())
        );

        // The next backup of the same images uploads none of them again.
        let (_, missing) = create(&server, &token, &mut pc, b"two", &both).await;
        assert_eq!(missing, json!([]));
        let (_, storage) = server
            .send(Method::GET, "/v2/storage", Some(&token), None)
            .await;
        // Each image takes a block of the storage.
        assert_eq!(
            storage,
            json!({
                "backup_bytes": 3, "artwork_bytes": 2 * IMAGE_BLOCK_BYTES,
                "limit_bytes": 16 * IMAGE_BLOCK_BYTES, "cleanup_failing_secs": null,
            })
        );
    }

    #[sqlx::test]
    async fn token_alone_uploads_nothing(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk, mut pc) = anna(&server).await;
        let phone = server.add_device(&anna, "phone-anna").await.access;

        // Made-up artwork no backup names takes no room, from any device.
        let (status, answer) = server
            .raw(
                Method::PUT,
                &format!("/v2/blobs/{}", id(9)),
                Some(&desk.access),
                "application/octet-stream",
                b"made up".to_vec(),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(String::from_utf8_lossy(&answer).contains("no backup of this device waits"));
        // Nor does artwork of another device's backup.
        create(&server, &desk.access, &mut pc, b"one", &[id(1)]).await;
        assert_eq!(
            put(&server, &phone, &id(1), b"cover").await,
            StatusCode::CONFLICT
        );
        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_blobs")
            .fetch_one(&server.db)
            .await
            .unwrap();
        assert_eq!(stored, 0);
        assert_eq!(
            put(&server, &desk.access, &id(1), b"cover").await,
            StatusCode::CREATED
        );
    }

    #[sqlx::test]
    async fn artwork_list_past_body_limit(db: PgPool) {
        let server = Server::new(db);
        let (_, desk, mut pc) = anna(&server).await;
        let many: Vec<String> = (0..40_000_u32).map(|n| format!("{n:064x}")).collect();
        let (backup, missing) = create(&server, &desk.access, &mut pc, b"one", &many).await;
        assert_eq!(missing.as_array().unwrap().len(), many.len());
        let (status, answer) = server.upload(&desk.access, &backup, b"one").await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(
            error_of(&answer).1,
            "40000 artwork files of this backup are not on the server yet"
        );
    }

    #[sqlx::test]
    async fn cleanup_keeps_new_or_needed(db: PgPool) {
        // Artwork that an unfinished backup needs or that is within the grace period.
        let server = Server::new(db);
        let (_, desk, mut pc) = anna(&server).await;
        let token = desk.access;
        create(&server, &token, &mut pc, b"one", &ids(1..=3)).await;
        for index in 1..=3 {
            assert_eq!(
                put(&server, &token, &id(index), b"art").await,
                StatusCode::CREATED
            );
        }
        // The first lost its backup, the second is what the unfinished backup
        // refers to, and only the third is within the grace period.
        sqlx::query("DELETE FROM cloud_backup_blobs WHERE blob_id = $1")
            .bind(id(1))
            .execute(&server.db)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE cloud_blobs SET uploaded_at = NOW() - INTERVAL '2 hours' WHERE id <> $1",
        )
        .bind(id(3))
        .execute(&server.db)
        .await
        .unwrap();

        let account = server.account_id("anna").await;
        super::collect_unreferenced_blobs(&server.state, account)
            .await
            .unwrap();
        let kept: Vec<String> = sqlx::query_scalar("SELECT id FROM cloud_blobs ORDER BY id")
            .fetch_all(&server.db)
            .await
            .unwrap();
        assert_eq!(kept, ids(2..=3));
        let folder = server.state.config.backup_root.join(account.to_string());
        assert_eq!(std::fs::read_dir(folder.join("blobs")).unwrap().count(), 2);
    }

    #[sqlx::test]
    async fn deleted_backup_refuses_artwork(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk, mut pc) = anna(&server).await;
        let (backup, _) = create(&server, &desk.access, &mut pc, b"one", &[id(1)]).await;
        let (body, read, go) = held_body(b"cover");
        let request = Request::builder()
            .method(Method::PUT)
            .uri(format!("/v2/blobs/{}", id(1)))
            .header(AUTHORIZATION, format!("Bearer {}", desk.access))
            .body(body)
            .unwrap();
        let upload = tokio::spawn(server.router().oneshot(request));
        read.await.unwrap();

        let path = format!("/v2/backups/{backup}");
        let (status, answer) = server.delete_signed(&anna, &desk.access, &path).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        go.send(()).unwrap();
        assert_eq!(
            upload.await.unwrap().unwrap().status(),
            StatusCode::CONFLICT
        );
        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_blobs")
            .fetch_one(&server.db)
            .await
            .unwrap();
        assert_eq!(stored, 0);
        let account = server.account_id("anna").await.to_string();
        let folder = server.state.config.backup_root.join(account);
        assert_eq!(std::fs::read_dir(folder.join("blobs")).unwrap().count(), 0);
    }

    #[sqlx::test]
    async fn image_locked_until_saved(db: PgPool) {
        let server = Server::new(db.clone());
        let (_, desk, mut pc) = anna(&server).await;
        create(&server, &desk.access, &mut pc, b"one", &[id(1)]).await;
        let account = server.account_id("anna").await;
        // A row of the same image that a transaction holds, so the upload's
        // own row waits for it.
        let mut held = db.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO cloud_blobs (account_id, id, storage_key, size_bytes)
             VALUES ($1, $2, 'held', 1)",
        )
        .bind(account)
        .bind(id(1))
        .execute(&mut *held)
        .await
        .unwrap();
        let request = Request::builder()
            .method(Method::PUT)
            .uri(format!("/v2/blobs/{}", id(1)))
            .header(AUTHORIZATION, format!("Bearer {}", desk.access))
            .body(Body::from("cover"))
            .unwrap();
        let upload = tokio::spawn(server.router().oneshot(request));
        until_held_up(&db).await;

        // The device goes away while its row is saved.
        upload.abort();
        assert!(upload.await.unwrap_err().is_cancelled());
        let locks = &server.state.limits.uploads;
        assert!(locks.try_lock(account).is_none());
        held.rollback().await.unwrap();
        for _ in 0..1000 {
            if locks.try_lock(account).is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let key: String = sqlx::query_scalar("SELECT storage_key FROM cloud_blobs")
            .fetch_one(&server.db)
            .await
            .unwrap();
        let file = server.state.config.backup_root.join(key);
        assert_eq!(std::fs::read(file).unwrap(), b"cover");
    }

    #[sqlx::test]
    async fn image_noted_until_saved(db: PgPool) {
        let server = Server::new(db.clone());
        let (_, desk, mut pc) = anna(&server).await;
        create(&server, &desk.access, &mut pc, b"one", &[id(1)]).await;
        let account = server.account_id("anna").await;
        // A row of the same image that a transaction holds, so the upload's
        // own row waits for it.
        let mut held = db.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO cloud_blobs (account_id, id, storage_key, size_bytes)
             VALUES ($1, $2, 'held', 1)",
        )
        .bind(account)
        .bind(id(1))
        .execute(&mut *held)
        .await
        .unwrap();
        let request = Request::builder()
            .method(Method::PUT)
            .uri(format!("/v2/blobs/{}", id(1)))
            .header(AUTHORIZATION, format!("Bearer {}", desk.access))
            .body(Body::from("cover"))
            .unwrap();
        let upload = tokio::spawn(server.router().oneshot(request));
        until_held_up(&db).await;

        // In place under its name, and noted for a server stopped now.
        let noted: Vec<String> = sqlx::query_scalar("SELECT storage_key FROM cloud_removed_files")
            .fetch_all(&server.db)
            .await
            .unwrap();
        assert_eq!(noted.len(), 1);
        assert!(server.state.config.backup_root.join(&noted[0]).is_file());
        held.rollback().await.unwrap();
        assert_eq!(upload.await.unwrap().unwrap().status(), StatusCode::CREATED);
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_removed_files")
            .fetch_one(&server.db)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }

    #[sqlx::test]
    async fn failed_row_leaves_no_file(db: PgPool) {
        // The database refuses the artwork's row after the upload.
        let server = Server::new(db);
        let (_, desk, mut pc) = anna(&server).await;
        create(&server, &desk.access, &mut pc, b"one", &[id(1)]).await;
        sqlx::query("ALTER TABLE cloud_blobs ADD CONSTRAINT refused CHECK (size_bytes < 0)")
            .execute(&server.db)
            .await
            .unwrap();
        assert_eq!(
            put(&server, &desk.access, &id(1), b"cover art").await,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        let account = server.account_id("anna").await;
        let folder = server.state.config.backup_root.join(account.to_string());
        let left = std::fs::read_dir(folder.join("blobs")).unwrap().count();
        assert_eq!(left, 0);
    }

    #[sqlx::test]
    async fn artwork_capped_stays_with_account(db: PgPool) {
        // Too large or not a digest is refused, and another account finds none.
        let server = Server::new(db);
        let (_, desk, mut pc) = anna(&server).await;
        let other = server.sign_up_device(&NewAccount::new("ben")).await.access;
        create(&server, &desk.access, &mut pc, b"one", &ids(3..=4)).await;
        assert_eq!(
            put(&server, &desk.access, &id(3), &[0; 2000]).await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            put(&server, &desk.access, "not-a-digest", b"x").await,
            StatusCode::BAD_REQUEST
        );

        assert_eq!(
            put(&server, &desk.access, &id(4), b"mine").await,
            StatusCode::CREATED
        );
        assert_eq!(get(&server, &other, &id(4)).await.0, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn artwork_fits_past_storage(db: PgPool) {
        // Storage of four blocks, and an upload may pass it by one backup's
        // worth, a block.
        let server = Server::with(db, |config| {
            config.max_account_bytes = 4 * IMAGE_BLOCK_BYTES;
            config.max_backup_bytes = IMAGE_BLOCK_BYTES;
        });
        let (_, desk, mut pc) = anna(&server).await;
        let (backup, _) = create(&server, &desk.access, &mut pc, b"one", &ids(1..=6)).await;
        // Each image takes a block, an empty one too.
        for index in 1..=5 {
            assert_eq!(
                put(&server, &desk.access, &id(index), b"").await,
                StatusCode::CREATED
            );
        }
        assert_eq!(
            put(&server, &desk.access, &id(6), b"").await,
            StatusCode::PAYLOAD_TOO_LARGE
        );
        // Even without the image that found no room, the backup does not fit
        // with its artwork and goes as a whole.
        sqlx::query("DELETE FROM cloud_backup_wanted_blobs")
            .execute(&server.db)
            .await
            .unwrap();
        let (status, answer) = server.upload(&desk.access, &backup, b"one").await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
        let backups: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_backups")
            .fetch_one(&server.db)
            .await
            .unwrap();
        assert_eq!(backups, 0);
    }

    #[sqlx::test]
    async fn unneeded_artwork_counts_against_backup(db: PgPool) {
        // Artwork no backup needs, past one backup's worth of storage.
        let server = Server::with(db, |config| {
            config.min_backup_interval_secs = 0;
            config.max_account_bytes = IMAGE_BLOCK_BYTES;
        });
        let (anna, desk, mut pc) = anna(&server).await;
        server
            .back_up(&anna, &desk.access, &mut pc, &[1; 100])
            .await;
        // A stored backup of 1200 bytes, and an image of 10 bytes that a
        // removed backup left behind, which takes a block.
        sqlx::query("UPDATE cloud_backups SET size_bytes = 1200")
            .execute(&server.db)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO cloud_blobs (account_id, id, storage_key, size_bytes)
             VALUES ($1, repeat('0', 64), 'left', 10)",
        )
        .bind(server.account_id("anna").await)
        .execute(&server.db)
        .await
        .unwrap();
        // Past one backup's worth, 1024 bytes, they count against what a
        // backup adds, so the account never holds more than its storage and
        // two backups.
        let (backup, _) = create(&server, &desk.access, &mut pc, &[9; 1000], &[]).await;
        let (status, answer) = server.upload(&desk.access, &backup, &[9; 1000]).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
    }

    #[sqlx::test]
    async fn devices_share_artwork(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk, mut pc) = anna(&server).await;
        let phone = server.add_device(&anna, "phone-anna").await;
        let (backup, _) = create(&server, &desk.access, &mut pc, b"one", &[id(1)]).await;
        assert_eq!(
            put(&server, &desk.access, &id(1), b"sealed").await,
            StatusCode::CREATED
        );
        server.upload(&desk.access, &backup, b"one").await;

        assert_eq!(
            get(&server, &phone.access, &id(1)).await,
            (StatusCode::OK, b"sealed".to_vec())
        );
        let (_, storage) = server
            .send(Method::GET, "/v2/storage", Some(&phone.access), None)
            .await;
        // The image counts as a block.
        assert_eq!(storage["artwork_bytes"], IMAGE_BLOCK_BYTES);
        // The phone's own backup takes the image the account holds.
        let mut own = server.pc(&anna, "phone-anna").await;
        server.register_pc(&anna, &phone.access, &mut own).await;
        let (_, missing) = create(&server, &phone.access, &mut own, b"two", &[id(1)]).await;
        assert_eq!(missing, json!([]));
    }
}
