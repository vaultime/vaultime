// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

use std::cmp::Reverse;
use std::collections::{HashMap, VecDeque};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::Response;
use chrono::{DateTime, Duration, Utc};
use futures_util::TryStreamExt;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{AssertSqlSafe, Postgres, Transaction};
use tokio::fs::{self, File};
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio::sync::OwnedMutexGuard;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use super::blobs::{
    attach_blobs, collect_unreferenced_blobs, kept_usage, storage_full, upload_room,
    validate_blob_ids,
};
use super::writers::{self, Head};
use crate::AppState;
use crate::auth::{AccountSession, AuthenticatedAccount, DeviceSession};
use crate::challenges::signed_by_session;
use crate::constants::{
    BYTES_PER_MIB, DOWNLOAD_CHUNK_BYTES, MAX_BACKUP_METADATA_BYTES, MAX_BLOB_IDS_PER_BACKUP,
    MAX_DEVICE_FIELD_CHARS, MAX_DEVICES_PER_ACCOUNT, SECS_PER_MINUTE, UNSTARTED_UPLOAD_SECS,
    UPLOAD_IDLE_SECS, UPLOAD_WRITE_BUFFER_BYTES,
};
use crate::error::{AppError, AppResult};
use crate::models::{BackupRecordResponse, CreateBackupRequest, CreateDeviceBackupRequest};

/// The field of a backup's metadata that names the PC it is of.
const SOURCE_PC_FIELD: &str = "source_device_id";

/// Turns `b`, a CTE of `cloud_backups` rows, into `BackupRecordResponse` rows.
const BACKUP_RECORD_SELECT: &str = "
    SELECT b.id, b.label, b.storage_key, b.checksum, b.size_bytes, b.backup_created_at,
           b.uploaded_at, b.status, d.client_device_id, b.metadata_json,
           b.writer_key, b.head_sequence, b.head_hash
    FROM b
    LEFT JOIN cloud_devices d ON d.id = b.device_id
";

pub async fn list_backups<A: AccountSession>(
    auth: A,
    State(state): State<AppState>,
) -> AppResult<Json<Vec<BackupRecordResponse>>> {
    let rows = sqlx::query_as::<_, BackupRecordResponse>(AssertSqlSafe(format!(
        "WITH b AS (SELECT * FROM cloud_backups WHERE account_id = $1)
         {BACKUP_RECORD_SELECT}
         ORDER BY b.uploaded_at DESC"
    )))
    .bind(auth.account_id())
    .fetch_all(&state.db)
    .await?;

    Ok(Json(rows))
}

pub async fn create_backup(
    auth: AuthenticatedAccount,
    State(state): State<AppState>,
    Json(payload): Json<CreateBackupRequest>,
) -> AppResult<(StatusCode, Json<BackupRecordResponse>)> {
    let backup = NewBackup::of(&payload)?;
    let _upload = start_upload(&state, auth.account_id, backup.source_pc.as_deref()).await?;

    let client_device_id = payload
        .client_device_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    // An app of 0.7 can no longer register a device, so a backup names one
    // only while the account still lists the device it registered before.
    let device_id = match client_device_id {
        None => None,
        Some(client_device_id) => {
            sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM cloud_devices WHERE account_id = $1 AND client_device_id = $2",
            )
            .bind(auth.account_id)
            .bind(client_device_id)
            .fetch_optional(&state.db)
            .await?
        }
    };

    let mut transaction = state.db.begin().await?;
    let row = insert_backup(&mut transaction, auth.account_id, device_id, backup, None).await?;
    transaction.commit().await?;

    Ok((StatusCode::CREATED, Json(row)))
}

/// A backup of a device signed in from 0.8 on. It moves its PC's ledger to
/// the entry it brings, together with the backup's creation.
pub async fn create_device_backup(
    session: DeviceSession,
    State(state): State<AppState>,
    Json(payload): Json<CreateDeviceBackupRequest>,
) -> AppResult<(StatusCode, Json<BackupRecordResponse>)> {
    let backup = NewBackup::of(&payload.backup)?;
    if backup.source_pc.as_deref() != Some(payload.ledger.ledger_device_id.trim()) {
        return Err(AppError::bad_request(format!(
            "metadata_json.{SOURCE_PC_FIELD} must name the PC of the ledger"
        )));
    }
    writers::check(
        &state.db,
        session.account_id,
        &payload.ledger,
        &backup.checksum,
    )
    .await?;
    let _upload = start_upload(&state, session.account_id, backup.source_pc.as_deref()).await?;

    let mut transaction = state.db.begin().await?;
    let head = writers::advance(
        &mut transaction,
        session.account_id,
        &payload.ledger,
        &backup.checksum,
    )
    .await?;
    let row = insert_backup(
        &mut transaction,
        session.account_id,
        Some(session.device_id),
        backup,
        Some(head),
    )
    .await?;
    transaction.commit().await?;

    Ok((StatusCode::CREATED, Json(row)))
}

/// The fields of a new backup, checked.
struct NewBackup {
    label: Option<String>,
    checksum: String,
    backup_created_at: DateTime<Utc>,
    metadata_json: Value,
    source_pc: Option<String>,
    blob_ids: Vec<String>,
}

impl NewBackup {
    fn of(payload: &CreateBackupRequest) -> AppResult<Self> {
        let checksum = payload.checksum.trim();
        if checksum.is_empty() {
            return Err(AppError::bad_request("checksum is required"));
        }
        if !is_sha256_hex(checksum) {
            return Err(AppError::bad_request(
                "checksum must be a 64-character SHA-256 hex digest",
            ));
        }
        let metadata_json = payload.metadata_json.clone().unwrap_or_default();
        if metadata_json.to_string().len() > MAX_BACKUP_METADATA_BYTES {
            return Err(AppError::bad_request("metadata_json is too large"));
        }
        let source_pc = metadata_json
            .get(SOURCE_PC_FIELD)
            .and_then(Value::as_str)
            .map(str::to_owned);
        let label = payload
            .label
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if label.is_some_and(|label| label.chars().count() > MAX_DEVICE_FIELD_CHARS) {
            return Err(AppError::bad_request("label is too long"));
        }
        Ok(Self {
            label: label.map(str::to_owned),
            checksum: checksum.to_owned(),
            backup_created_at: payload.backup_created_at,
            metadata_json,
            source_pc,
            blob_ids: validate_blob_ids(&payload.blob_ids, MAX_BLOB_IDS_PER_BACKUP)?,
        })
    }
}

/// Takes the account's upload lock once a new backup of `source_pc` may
/// start.
async fn start_upload(
    state: &AppState,
    account_id: Uuid,
    source_pc: Option<&str>,
) -> AppResult<OwnedMutexGuard<()>> {
    let upload = state.limits.uploads.lock(account_id).await?;
    // No content comes in while this holds the lock, so an unfinished backup
    // whose content did not start by now never gets it.
    let unstarted = UNSTARTED_UPLOAD_SECS.min(state.config.stale_pending_backup_secs);
    prune_pending_backups(state, account_id, unstarted).await?;
    if let Some(pc) = source_pc {
        drop_abandoned_upload(state, account_id, pc).await?;
    }
    enforce_backup_limits(state, account_id, source_pc).await?;
    Ok(upload)
}

/// Adds a backup that waits for its content. The backup and its references
/// to artwork appear together or not at all.
async fn insert_backup(
    transaction: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    device_id: Option<Uuid>,
    backup: NewBackup,
    head: Option<Head>,
) -> AppResult<BackupRecordResponse> {
    let backup_id = Uuid::new_v4();
    let storage_key = format!("{account_id}/{backup_id}.vaultime.enc");
    let (writer_key, head_sequence, head_hash) = match head {
        Some(head) => (Some(head.writer_key), Some(head.sequence), Some(head.hash)),
        None => (None, None, None),
    };
    let row = sqlx::query_as::<_, BackupRecordResponse>(AssertSqlSafe(format!(
        "WITH b AS (
             INSERT INTO cloud_backups (
                 id,
                 account_id,
                 device_id,
                 label,
                 storage_key,
                 checksum,
                 size_bytes,
                 backup_created_at,
                 status,
                 metadata_json,
                 writer_key,
                 head_sequence,
                 head_hash
             )
             VALUES ($1, $2, $3, $4, $5, $6, 0, $7, 'pending', $8, $9, $10, $11)
             RETURNING *
         )
         {BACKUP_RECORD_SELECT}"
    )))
    .bind(backup_id)
    .bind(account_id)
    .bind(device_id)
    .bind(backup.label)
    .bind(storage_key)
    .bind(backup.checksum)
    .bind(backup.backup_created_at)
    .bind(backup.metadata_json)
    .bind(writer_key)
    .bind(head_sequence)
    .bind(head_hash)
    .fetch_one(&mut **transaction)
    .await?;
    attach_blobs(transaction, account_id, backup_id, &backup.blob_ids).await?;
    Ok(row)
}

pub async fn upload_backup_content<A: AccountSession>(
    auth: A,
    State(state): State<AppState>,
    AxumPath(backup_id): AxumPath<Uuid>,
    request: Request,
) -> AppResult<Json<BackupRecordResponse>> {
    let upload = state.limits.uploads.lock(auth.account_id()).await?;
    let backup = find_backup(&state, auth.account_id(), backup_id).await?;
    // A device fills only the backups it made, so no other session can drop
    // a PC's unfinished upload with a body that fails.
    if let Some(device_id) = auth.device_id() {
        let own = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM cloud_backups WHERE id = $1 AND device_id = $2)",
        )
        .bind(backup_id)
        .bind(device_id)
        .fetch_one(&state.db)
        .await?;
        if !own {
            return Err(AppError::forbidden("another device made this backup"));
        }
    }
    if backup.status == "complete" {
        return Err(AppError::conflict(
            "backup content has already been uploaded",
        ));
    }
    let incoming = Incoming {
        upload: Some(upload),
        state: state.clone(),
        account_id: auth.account_id(),
        backup_id,
        storage_key: backup.storage_key.clone(),
    };

    let root = &state.config.backup_root;
    let final_path = backup_path(root, &backup.storage_key);
    let temp_path = temporary_backup_path(&final_path, backup_id);
    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent).await?;
    }

    let max_backup_bytes = state.config.max_backup_bytes;
    let room = upload_room(&state, auth.account_id()).await?;
    let limit = room.clamp(0, max_backup_bytes);
    let received = receive_body(request.into_body(), &temp_path, limit).await;
    let (size_bytes, actual_checksum) = match received {
        Ok(Some(received)) => received,
        Ok(None) => {
            incoming.remove().await?;
            if limit < max_backup_bytes {
                return Err(storage_full(state.config.max_account_bytes));
            }
            return Err(AppError::bad_request(format!(
                "backup exceeds the current {} MiB size limit",
                max_backup_bytes / BYTES_PER_MIB
            )));
        }
        Err(error) => {
            if let Err(cleanup_error) = incoming.remove().await {
                tracing::error!(%backup_id, error = %cleanup_error, "failed to remove partial upload");
            }
            return Err(error);
        }
    };

    if !actual_checksum.eq_ignore_ascii_case(&backup.checksum) {
        incoming.remove().await?;
        return Err(AppError::bad_request(
            "uploaded backup checksum does not match declared checksum",
        ));
    }

    fs::rename(&temp_path, &final_path).await?;

    let row = sqlx::query_as::<_, BackupRecordResponse>(AssertSqlSafe(format!(
        "WITH b AS (
             UPDATE cloud_backups
             SET size_bytes = $1,
                 status = 'complete',
                 uploaded_at = NOW()
             WHERE id = $2 AND account_id = $3
             RETURNING *
         )
         {BACKUP_RECORD_SELECT}"
    )))
    .bind(size_bytes)
    .bind(backup_id)
    .bind(auth.account_id())
    .fetch_optional(&state.db)
    .await?;
    let _upload = incoming.keep();

    // The row can vanish while the body streams in, as when the operator
    // deletes the account.
    let Some(row) = row else {
        remove_file_if_present(&final_path).await?;
        return Err(AppError::not_found("backup not found"));
    };

    // A backup that does not fit beside what rotation never removes goes
    // again before anything old is rotated out, so a failed upload never
    // costs an old backup.
    match fits_beside_what_stays(&state, auth.account_id(), backup_id).await {
        Ok(true) => {}
        Ok(false) => {
            remove_backup(&state, auth.account_id(), backup_id, &backup.storage_key).await?;
            return Err(storage_full(state.config.max_account_bytes));
        }
        Err(error) => {
            tracing::error!(account_id = %auth.account_id(), error = %error, "size check failed");
        }
    }
    if let Err(error) = rotate_complete_backups(&state, auth.account_id(), backup_id).await {
        tracing::error!(account_id = %auth.account_id(), error = %error, "backup rotation failed");
    }
    if let Err(error) = make_room(&state, auth.account_id(), backup_id).await {
        tracing::error!(account_id = %auth.account_id(), error = %error, "making room failed");
    }
    if let Err(error) = collect_unreferenced_blobs(&state, auth.account_id()).await {
        tracing::error!(account_id = %auth.account_id(), error = %error, "artwork cleanup failed");
    }

    Ok(Json(row))
}

pub async fn get_backup<A: AccountSession>(
    auth: A,
    State(state): State<AppState>,
    AxumPath(backup_id): AxumPath<Uuid>,
) -> AppResult<Json<BackupRecordResponse>> {
    Ok(Json(
        find_backup(&state, auth.account_id(), backup_id).await?,
    ))
}

pub async fn download_backup<A: AccountSession>(
    auth: A,
    State(state): State<AppState>,
    AxumPath(backup_id): AxumPath<Uuid>,
) -> AppResult<Response> {
    let backup = find_backup(&state, auth.account_id(), backup_id).await?;
    if backup.status != "complete" {
        return Err(AppError::conflict(
            "backup content is not ready for download",
        ));
    }

    stored_file_response(
        &backup_path(&state.config.backup_root, &backup.storage_key),
        backup.size_bytes,
        "backup file is missing on disk",
    )
    .await
}

/// Streams a stored backup or blob of `size_bytes` to the client.
pub(super) async fn stored_file_response(
    path: &Path,
    size_bytes: i64,
    missing: &'static str,
) -> AppResult<Response> {
    let file = match File::open(path).await {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(AppError::not_found(missing));
        }
        Err(error) => return Err(error.into()),
    };

    let stream = ReaderStream::with_capacity(file, DOWNLOAD_CHUNK_BYTES);
    let mut response = Response::new(Body::from_stream(stream));
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(CONTENT_LENGTH, HeaderValue::from(size_bytes));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

/// Deletes a backup at a request the account signed.
pub async fn delete_signed_backup(
    session: DeviceSession,
    State(state): State<AppState>,
    AxumPath(backup_id): AxumPath<Uuid>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;
    drop_backup(&state, session.account_id, backup_id).await
}

/// Removes a backup, but not an unfinished one while an upload of its
/// account runs, which may be writing its content.
async fn drop_backup(state: &AppState, account_id: Uuid, backup_id: Uuid) -> AppResult<StatusCode> {
    let upload = state.limits.uploads.try_lock(account_id);
    let backup = find_backup(state, account_id, backup_id).await?;
    if upload.is_none() && backup.status != "complete" {
        return Err(AppError::conflict("this backup is still uploading"));
    }
    remove_backup(state, account_id, backup.id, &backup.storage_key).await?;
    // A running upload may be referring a new backup to that artwork.
    if upload.is_some()
        && let Err(error) = collect_unreferenced_blobs(state, account_id).await
    {
        tracing::error!(%account_id, error = %error, "artwork cleanup failed");
    }

    Ok(StatusCode::NO_CONTENT)
}

async fn find_backup(
    state: &AppState,
    account_id: Uuid,
    backup_id: Uuid,
) -> AppResult<BackupRecordResponse> {
    sqlx::query_as::<_, BackupRecordResponse>(AssertSqlSafe(format!(
        "WITH b AS (SELECT * FROM cloud_backups WHERE id = $1 AND account_id = $2)
         {BACKUP_RECORD_SELECT}"
    )))
    .bind(backup_id)
    .bind(account_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::not_found("backup not found"))
}

/// Streams the body to `path` and returns its size and SHA-256 hex digest. Returns `None` as soon
/// as the body grows past `max_bytes`. The file is on disk once this returns, so a crash after the
/// database calls it stored cannot leave it empty.
pub(super) async fn receive_body(
    body: Body,
    path: &Path,
    max_bytes: i64,
) -> AppResult<Option<(i64, String)>> {
    let mut writer = BufWriter::with_capacity(UPLOAD_WRITE_BUFFER_BYTES, File::create(path).await?);
    let mut stream = body.into_data_stream();
    let mut hasher = Sha256::new();
    let mut size_bytes = 0_i64;

    let idle = std::time::Duration::from_secs(UPLOAD_IDLE_SECS);
    while let Some(chunk) = tokio::time::timeout(idle, stream.try_next())
        .await
        .map_err(|_| AppError::bad_request("the upload stalled"))?
        .map_err(|error| {
            tracing::debug!(error = %error, "backup upload body failed");
            AppError::bad_request("backup upload was interrupted")
        })?
    {
        size_bytes = size_bytes.saturating_add(i64::try_from(chunk.len()).unwrap_or(i64::MAX));
        if size_bytes > max_bytes {
            return Ok(None);
        }
        hasher.update(&chunk);
        writer.write_all(&chunk).await?;
    }
    writer.flush().await?;
    writer.get_ref().sync_all().await?;

    Ok(Some((size_bytes, hex::encode(hasher.finalize()))))
}

/// One upload at a time per account, and a pause between the backups of a
/// PC, `source_pc`, so PCs of one account each keep their own schedule. A
/// backup that names no PC waits for any.
async fn enforce_backup_limits(
    state: &AppState,
    account_id: Uuid,
    source_pc: Option<&str>,
) -> AppResult<()> {
    // A PC counts on its own only once it registered its ledger keys. Any
    // other name a backup gives waits for the account's last backup. The
    // newest backup of each PC that counts stays, so only so many may have
    // one at a time, and deleting a PC's backups frees its place.
    let (pending_backups, last_complete_at, new_pc, pcs_backed_up) =
        sqlx::query_as::<_, (i64, Option<DateTime<Utc>>, bool, i64)>(
            r#"
        WITH counted AS (
            SELECT DISTINCT ledger_device_id AS pc FROM cloud_ledger_keys WHERE account_id = $1
        ), own AS (
            SELECT EXISTS(SELECT 1 FROM counted WHERE pc = $2) AS counts
        )
        SELECT
            COUNT(*) FILTER (WHERE status = 'pending'),
            MAX(uploaded_at) FILTER (
                WHERE status = 'complete'
                  AND (metadata_json->>$3 = $2 OR NOT (SELECT counts FROM own))
            ),
            (SELECT counts FROM own)
                AND NOT COALESCE(BOOL_OR(metadata_json->>$3 = $2), FALSE),
            COUNT(DISTINCT metadata_json->>$3)
                FILTER (WHERE metadata_json->>$3 IN (SELECT pc FROM counted))
        FROM cloud_backups
        WHERE account_id = $1
        "#,
        )
        .bind(account_id)
        .bind(source_pc)
        .bind(SOURCE_PC_FIELD)
        .fetch_one(&state.db)
        .await?;

    if pending_backups >= state.config.max_pending_backups_per_account {
        return Err(AppError::conflict(
            "a backup upload is already pending for this account",
        ));
    }
    if new_pc && pcs_backed_up >= MAX_DEVICES_PER_ACCOUNT {
        return Err(AppError::conflict(format!(
            "an account can keep backups of up to {MAX_DEVICES_PER_ACCOUNT} PCs, delete those of one it no longer uses"
        )));
    }

    let min_interval_secs = state.config.min_backup_interval_secs;
    if let Some(last_complete_at) = last_complete_at {
        let left = (last_complete_at + Duration::seconds(min_interval_secs)) - Utc::now();
        if left > Duration::zero() {
            return Err(AppError::too_soon(
                format!(
                    "wait at least {} minutes between cloud backups",
                    min_interval_secs / SECS_PER_MINUTE
                ),
                left.num_seconds().max(1),
            ));
        }
    }

    Ok(())
}

/// Drops the account's unfinished backups that waited longer than the
/// operator allows for their content.
pub(super) async fn prune_stale_pending_backups(
    state: &AppState,
    account_id: Uuid,
) -> AppResult<()> {
    prune_pending_backups(state, account_id, state.config.stale_pending_backup_secs).await
}

/// Drops the account's unfinished backups older than `older_than_secs`.
async fn prune_pending_backups(
    state: &AppState,
    account_id: Uuid,
    older_than_secs: i64,
) -> AppResult<()> {
    let stale = sqlx::query_as::<_, (Uuid, String)>(
        r#"
        DELETE FROM cloud_backups
        WHERE account_id = $1
          AND status = 'pending'
          AND uploaded_at < NOW() - make_interval(secs => $2)
        RETURNING id, storage_key
        "#,
    )
    .bind(account_id)
    .bind(older_than_secs)
    .fetch_all(&state.db)
    .await?;
    remove_pending_files(state, stale).await;
    Ok(())
}

/// Drops an upload of `pc` that never finished. A PC uploads one backup at a
/// time, so one that starts another lost the first, as a phone does when
/// Android ends the app, and it would hold up every PC of the account until
/// it counts as stale. Only a PC that registered its keys counts as itself.
async fn drop_abandoned_upload(state: &AppState, account_id: Uuid, pc: &str) -> AppResult<()> {
    let abandoned = sqlx::query_as::<_, (Uuid, String)>(
        r#"
        DELETE FROM cloud_backups
        WHERE account_id = $1
          AND status = 'pending'
          AND metadata_json->>$3 = $2
          AND EXISTS (
              SELECT 1 FROM cloud_ledger_keys
              WHERE account_id = $1 AND ledger_device_id = $2
          )
        RETURNING id, storage_key
        "#,
    )
    .bind(account_id)
    .bind(pc)
    .bind(SOURCE_PC_FIELD)
    .fetch_all(&state.db)
    .await?;
    remove_pending_files(state, abandoned).await;
    Ok(())
}

async fn remove_pending_files(state: &AppState, removed: Vec<(Uuid, String)>) {
    for (backup_id, storage_key) in removed {
        if let Err(error) =
            remove_backup_files(&state.config.backup_root, &storage_key, backup_id).await
        {
            tracing::error!(%backup_id, error = %error, "failed to remove an unfinished backup upload");
        }
    }
}

/// A complete backup of an account, as rotation sees it.
#[derive(Debug, sqlx::FromRow)]
struct Complete {
    id: Uuid,
    storage_key: String,
    /// The PC it names, if any.
    pc: Option<String>,
    /// Whether it is the newest of the PC that made it, which rotation keeps.
    newest: bool,
    /// The bytes removing it frees: its own and those of the artwork that no
    /// other backup refers to.
    frees: i64,
}

/// The complete backups of an account, the newest first, each with whether
/// it is the newest of the PC that made it. Rotation keeps those, so every PC
/// can merge the latest of every other one. Only a PC that registered its
/// ledger keys has a newest backup, so the number kept this way stays as
/// limited as those PCs. A backup that names no PC is no PC's newest.
async fn complete_backups(state: &AppState, account_id: Uuid) -> AppResult<Vec<Complete>> {
    Ok(sqlx::query_as::<_, Complete>(
        r#"
        SELECT b.id, b.storage_key, b.metadata_json->>$2 AS pc,
               (b.metadata_json->>$2 IN (
                   SELECT ledger_device_id FROM cloud_ledger_keys WHERE account_id = $1
               )
               AND ROW_NUMBER() OVER (
                   PARTITION BY b.metadata_json->>$2
                   ORDER BY b.uploaded_at DESC, b.id DESC
               ) = 1) IS TRUE AS newest,
               (b.size_bytes + COALESCE((
                   SELECT SUM(art.size_bytes)
                   FROM cloud_backup_blobs mine
                   JOIN cloud_blobs art
                     ON art.account_id = mine.account_id AND art.id = mine.blob_id
                   WHERE mine.backup_id = b.id
                     AND NOT EXISTS (
                         SELECT 1 FROM cloud_backup_blobs other
                         WHERE other.account_id = mine.account_id
                           AND other.blob_id = mine.blob_id
                           AND other.backup_id <> b.id
                     )
               ), 0))::BIGINT AS frees
        FROM cloud_backups b
        WHERE b.account_id = $1 AND b.status = 'complete'
        ORDER BY b.uploaded_at DESC, b.id DESC
        "#,
    )
    .bind(account_id)
    .bind(SOURCE_PC_FIELD)
    .fetch_all(&state.db)
    .await?)
}

/// The backups rotation may remove, in the order it removes them: never
/// `keep_id` or the newest of a PC, and first the oldest of the PC with the
/// most backups, so one that backs up often, like a phone, does not push out
/// the history of the others. Between PCs with as many, the older backup
/// goes first. Backups that name no PC count as one more PC.
fn removal_order(backups: &[Complete], keep_id: Uuid) -> Vec<&Complete> {
    let mut counts: HashMap<Option<&str>, usize> = HashMap::new();
    let mut removable: HashMap<Option<&str>, VecDeque<(usize, &Complete)>> = HashMap::new();
    // Oldest first, numbered by age.
    for (age, backup) in backups.iter().rev().enumerate() {
        let pc = backup.pc.as_deref();
        *counts.entry(pc).or_default() += 1;
        if backup.id != keep_id && !backup.newest {
            removable.entry(pc).or_default().push_back((age, backup));
        }
    }
    let mut order = Vec::new();
    loop {
        let next = removable
            .iter()
            .filter_map(|(pc, queue)| Some((*pc, queue.front()?.0)))
            .max_by_key(|(pc, oldest)| (counts.get(pc).copied().unwrap_or(0), Reverse(*oldest)));
        let Some((pc, _)) = next else {
            return order;
        };
        if let Some((_, backup)) = removable.get_mut(&pc).and_then(VecDeque::pop_front) {
            order.push(backup);
        }
        if let Some(count) = counts.get_mut(&pc) {
            *count = count.saturating_sub(1);
        }
    }
}

/// Keeps `keep_id`, the newest backup of every PC and others up to
/// `max_complete_backups_per_account`, and deletes the rest in the order of
/// `removal_order`. Runs only after a new backup is stored and verified, so
/// an account never loses an old backup for a failed upload.
async fn rotate_complete_backups(
    state: &AppState,
    account_id: Uuid,
    keep_id: Uuid,
) -> AppResult<()> {
    let backups = complete_backups(state, account_id).await?;
    let max = usize::try_from(state.config.max_complete_backups_per_account).unwrap_or(usize::MAX);
    let excess = backups.len().saturating_sub(max);
    for backup in removal_order(&backups, keep_id).into_iter().take(excess) {
        remove_backup(state, account_id, backup.id, &backup.storage_key).await?;
        tracing::info!(%account_id, backup_id = %backup.id, "rotated out old backup");
    }
    Ok(())
}

/// Whether the backup `backup_id` fits the account's storage beside the
/// newest backup of every other PC that registered its keys, which rotation
/// never removes, with the artwork all of them refer to.
async fn fits_beside_what_stays(
    state: &AppState,
    account_id: Uuid,
    backup_id: Uuid,
) -> AppResult<bool> {
    let staying = sqlx::query_scalar::<_, i64>(
        r#"
        WITH kept AS (
            SELECT id, size_bytes FROM cloud_backups WHERE account_id = $1 AND id = $2
            UNION
            SELECT id, size_bytes FROM (
                SELECT DISTINCT ON (metadata_json->>$3) id, size_bytes
                FROM cloud_backups
                WHERE account_id = $1 AND status = 'complete'
                  AND metadata_json->>$3 IN (
                      SELECT ledger_device_id FROM cloud_ledger_keys WHERE account_id = $1
                  )
                ORDER BY metadata_json->>$3, uploaded_at DESC, id DESC
            ) newest
        )
        SELECT
            COALESCE((SELECT SUM(size_bytes) FROM kept), 0)::BIGINT
          + COALESCE((SELECT SUM(b.size_bytes) FROM cloud_blobs b
                      WHERE b.account_id = $1 AND EXISTS (
                          SELECT 1 FROM cloud_backup_blobs r
                          WHERE r.account_id = b.account_id AND r.blob_id = b.id
                            AND r.backup_id IN (SELECT id FROM kept)
                      )), 0)::BIGINT
        "#,
    )
    .bind(account_id)
    .bind(backup_id)
    .bind(SOURCE_PC_FIELD)
    .fetch_one(&state.db)
    .await?;
    Ok(staying <= state.config.max_account_bytes)
}

/// The backup that making room removes next: of the oldest backup of each
/// PC that rotation may remove, never `keep_id` or the newest of a PC, the
/// one that frees the most bytes, and of two that free as many the older.
/// So a large old backup goes before many small ones, and a PC's history is
/// thinned from its oldest end only.
fn next_to_make_room(backups: &[Complete], keep_id: Uuid) -> Option<&Complete> {
    let mut oldest: HashMap<Option<&str>, (usize, &Complete)> = HashMap::new();
    // Oldest first, numbered by age.
    for (age, backup) in backups.iter().rev().enumerate() {
        if backup.id != keep_id && !backup.newest {
            oldest.entry(backup.pc.as_deref()).or_insert((age, backup));
        }
    }
    oldest
        .into_values()
        .max_by_key(|(age, backup)| (backup.frees, Reverse(*age)))
        .map(|(_, backup)| backup)
}

/// Rotates out complete backups in the order of `next_to_make_room` until
/// what the account keeps fits its storage, keeping `keep_id`, the backup
/// just stored, and the newest backup of every PC. What each frees is read
/// again after every removal, as artwork that two backups shared is freed
/// by removing the second.
async fn make_room(state: &AppState, account_id: Uuid, keep_id: Uuid) -> AppResult<()> {
    while kept_usage(state, account_id).await? > state.config.max_account_bytes {
        let backups = complete_backups(state, account_id).await?;
        let Some(backup) = next_to_make_room(&backups, keep_id) else {
            break;
        };
        remove_backup(state, account_id, backup.id, &backup.storage_key).await?;
        tracing::info!(%account_id, backup_id = %backup.id, "rotated out an old backup to make room");
    }
    Ok(())
}

/// A backup whose content is coming in, with the account's upload lock.
/// Unless its content came in whole it goes again, also when the request
/// is dropped as the client went away, so an upload that broke off holds
/// up no other device of the account until it counts as stale.
struct Incoming {
    /// Held until the backup went, so no other upload starts meanwhile
    /// and finds it pending.
    upload: Option<OwnedMutexGuard<()>>,
    state: AppState,
    account_id: Uuid,
    backup_id: Uuid,
    storage_key: String,
}

impl Incoming {
    /// Removes the backup now, as its upload failed. One that fails to go
    /// is tried once more as this drops, still holding the lock.
    async fn remove(mut self) -> AppResult<()> {
        remove_backup(
            &self.state,
            self.account_id,
            self.backup_id,
            &self.storage_key,
        )
        .await?;
        self.upload = None;
        Ok(())
    }

    /// Keeps the backup, whose content came in whole, and hands back the
    /// lock for what follows.
    fn keep(mut self) -> Option<OwnedMutexGuard<()>> {
        self.upload.take()
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        let Some(upload) = self.upload.take() else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let state = self.state.clone();
        let (account_id, backup_id) = (self.account_id, self.backup_id);
        let storage_key = std::mem::take(&mut self.storage_key);
        runtime.spawn(async move {
            if let Err(error) = remove_backup(&state, account_id, backup_id, &storage_key).await {
                tracing::error!(%backup_id, error = %error, "failed to remove an upload that broke off");
            }
            drop(upload);
        });
    }
}

/// Removes files before the row. If file removal fails the row stays, so the delete can be
/// retried and nothing is left orphaned on disk.
async fn remove_backup(
    state: &AppState,
    account_id: Uuid,
    backup_id: Uuid,
    storage_key: &str,
) -> AppResult<()> {
    remove_backup_files(&state.config.backup_root, storage_key, backup_id).await?;

    sqlx::query("DELETE FROM cloud_backups WHERE id = $1 AND account_id = $2")
        .bind(backup_id)
        .bind(account_id)
        .execute(&state.db)
        .await?;

    Ok(())
}

async fn remove_backup_files(
    root: &Path,
    storage_key: &str,
    backup_id: Uuid,
) -> std::io::Result<()> {
    let final_path = backup_path(root, storage_key);
    remove_file_if_present(&temporary_backup_path(&final_path, backup_id)).await?;
    remove_file_if_present(&final_path).await
}

pub(super) async fn remove_file_if_present(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path).await {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn backup_path(root: &Path, storage_key: &str) -> PathBuf {
    root.join(storage_key)
}

fn temporary_backup_path(final_path: &Path, backup_id: Uuid) -> PathBuf {
    final_path.with_file_name(format!("{backup_id}.part"))
}

pub(super) fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vaultime-api-{name}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn backup_metadata_and_labels_have_a_size_limit() {
        let request = |label: &str, metadata_json: Value| CreateBackupRequest {
            label: Some(label.to_owned()),
            checksum: "a".repeat(64),
            backup_created_at: Utc::now(),
            metadata_json: Some(metadata_json),
            client_device_id: None,
            blob_ids: Vec::new(),
        };
        let fits = "x".repeat(MAX_BACKUP_METADATA_BYTES - r#"{"note":""}"#.len());
        assert!(NewBackup::of(&request("Evening", json!({ "note": fits }))).is_ok());
        let over = json!({ "note": format!("{fits}x") });
        assert!(NewBackup::of(&request("Evening", over)).is_err());
        let longest = "é".repeat(MAX_DEVICE_FIELD_CHARS);
        assert!(NewBackup::of(&request(&longest, Value::Null)).is_ok());
        assert!(NewBackup::of(&request(&format!("{longest}a"), Value::Null)).is_err());
    }

    fn complete(pc: &str, newest: bool, frees: i64) -> Complete {
        Complete {
            id: Uuid::new_v4(),
            storage_key: String::new(),
            pc: Some(pc.to_owned()),
            newest,
            frees,
        }
    }

    #[test]
    fn room_is_made_from_the_oldest_backup_of_a_pc_that_frees_the_most() {
        // The newest first, as the account lists them.
        let mut backups = vec![
            complete("phone", true, 10),
            complete("pc", true, 10),
            complete("phone", false, 10),
            complete("pc", false, 900),
            complete("phone", false, 10),
            complete("pc", false, 50),
            complete("phone", false, 10),
        ];
        let ids: Vec<Uuid> = backups.iter().map(|backup| backup.id).collect();
        let mut removed = Vec::new();
        // The phone's newest was just stored.
        let keep_id = ids[0];
        while let Some(next) = next_to_make_room(&backups, keep_id) {
            let id = next.id;
            removed.push(ids.iter().position(|known| *known == id).unwrap());
            backups.retain(|backup| backup.id != id);
        }
        assert_eq!(removed, [5, 3, 6, 4, 2]);
        assert_eq!(backups.len(), 2, "the newest of each stay");

        // Of two that free as many, the older goes.
        let backups = [
            complete("tablet", true, 10),
            complete("phone", true, 10),
            complete("phone", false, 10),
            complete("tablet", false, 10),
        ];
        let next = next_to_make_room(&backups, backups[0].id).unwrap();
        assert_eq!(next.id, backups[3].id);
    }

    #[test]
    fn validates_sha256_hex() {
        assert!(is_sha256_hex(&"a".repeat(64)));
        assert!(is_sha256_hex(&"F".repeat(64)));
        assert!(!is_sha256_hex(&"a".repeat(63)));
        assert!(!is_sha256_hex(&"g".repeat(64)));
    }

    #[test]
    fn temporary_path_sits_next_to_the_backup() {
        let backup_id = Uuid::new_v4();
        let final_path = backup_path(Path::new("/srv/backups"), "account/file.vaultime.enc");
        assert_eq!(
            temporary_backup_path(&final_path, backup_id),
            Path::new("/srv/backups/account").join(format!("{backup_id}.part"))
        );
    }

    #[tokio::test]
    async fn removes_final_and_partial_files() {
        let root = scratch_dir("remove");
        let backup_id = Uuid::new_v4();
        let storage_key = format!("account/{backup_id}.vaultime.enc");
        let final_path = backup_path(&root, &storage_key);
        let temp_path = temporary_backup_path(&final_path, backup_id);
        std::fs::create_dir_all(final_path.parent().unwrap()).unwrap();
        std::fs::write(&final_path, b"backup").unwrap();
        std::fs::write(&temp_path, b"partial").unwrap();

        remove_backup_files(&root, &storage_key, backup_id)
            .await
            .unwrap();
        assert!(!final_path.exists());
        assert!(!temp_path.exists());

        // Missing files are not an error, so deletes can be retried.
        remove_backup_files(&root, &storage_key, backup_id)
            .await
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn receives_bodies_within_the_limit() {
        let root = scratch_dir("receive");
        let path = root.join("upload.part");

        let received = receive_body(Body::from("vaultime"), &path, 1024)
            .await
            .unwrap();
        let expected = hex::encode(Sha256::digest(b"vaultime"));
        assert_eq!(received, Some((8, expected)));
        assert_eq!(std::fs::read(&path).unwrap(), b"vaultime");

        assert_eq!(
            receive_body(Body::from("vaultime"), &path, 4)
                .await
                .unwrap(),
            None
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use axum::body::{Body, Bytes};
    use axum::extract::Request;
    use axum::http::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE};
    use axum::http::{Method, StatusCode};
    use futures_util::stream;
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use sqlx::PgPool;
    use tower::ServiceExt;
    use uuid::Uuid;

    use crate::constants::{MAX_DEVICES_PER_ACCOUNT, UNSTARTED_UPLOAD_SECS};
    use crate::testing::{NewAccount, Server, error_of};

    fn checksum(content: &[u8]) -> String {
        hex::encode(Sha256::digest(content))
    }

    fn backup_of(pc: &str, content: &[u8]) -> Value {
        json!({
            "label": "Evening",
            "checksum": checksum(content),
            "backup_created_at": "2026-11-29T20:00:00Z",
            "metadata_json": { "source_device_id": pc },
            "blob_ids": [],
        })
    }

    async fn create(server: &Server, token: &str, body: Value) -> (StatusCode, Value) {
        server
            .send(Method::POST, "/v1/backups", Some(token), Some(body))
            .await
    }

    async fn upload(server: &Server, token: &str, id: &str, content: &[u8]) -> (StatusCode, Value) {
        let (status, bytes) = server
            .raw(
                Method::PUT,
                &format!("/v1/backups/{id}/content"),
                Some(token),
                "application/octet-stream",
                content.to_vec(),
            )
            .await;
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// Creates and uploads a backup of `pc`, returning its id.
    async fn back_up(server: &Server, token: &str, pc: &str, content: &[u8]) -> String {
        let (status, created) = create(server, token, backup_of(pc, content)).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let id = created["id"].as_str().unwrap().to_owned();
        let (status, answer) = upload(server, token, &id, content).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        id
    }

    async fn register_keys(server: &Server, token: &str, pc: &str, key: char) {
        let (status, _) = server
            .send(
                Method::POST,
                "/v1/ledger-keys",
                Some(token),
                Some(
                    json!({ "ledger_device_id": pc, "public_keys": [key.to_string().repeat(64)] }),
                ),
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    fn ids(list: &Value) -> Vec<&str> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect()
    }

    #[sqlx::test]
    async fn a_backup_goes_up_and_comes_back_whole(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        let content = b"sealed backup bytes";

        let (status, created) = create(&server, &token, backup_of("pc-a", content)).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["status"], "pending");
        let id = created["id"].as_str().unwrap();
        let path = format!("/v1/backups/{id}");
        let (status, _) = server
            .raw(
                Method::GET,
                &format!("{path}/download"),
                Some(&token),
                "",
                Vec::new(),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "nothing to download yet");

        let (status, uploaded) = upload(&server, &token, id, content).await;
        assert_eq!(status, StatusCode::OK, "{uploaded}");
        assert_eq!(uploaded["status"], "complete");
        assert_eq!(uploaded["size_bytes"], content.len());
        let (status, again) = upload(&server, &token, id, content).await;
        assert_eq!(status, StatusCode::CONFLICT, "{again}");

        let (_, list) = server
            .send(Method::GET, "/v1/backups", Some(&token), None)
            .await;
        assert_eq!(ids(&list), [id]);
        assert_eq!(list[0]["metadata_json"]["source_device_id"], "pc-a");
        let (status, downloaded) = server
            .raw(
                Method::GET,
                &format!("{path}/download"),
                Some(&token),
                "",
                Vec::new(),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(downloaded, content);
    }

    #[sqlx::test]
    async fn a_backup_that_differs_from_its_checksum_is_dropped(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        let mut bad = backup_of("pc-a", b"one");
        bad["checksum"] = json!("not a digest");
        let (status, _) = create(&server, &token, bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (_, created) = create(&server, &token, backup_of("pc-a", b"one")).await;
        let id = created["id"].as_str().unwrap();
        let (status, answer) = upload(&server, &token, id, b"two").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        let (status, _) = server
            .send(
                Method::GET,
                &format!("/v1/backups/{id}"),
                Some(&token),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn one_upload_at_a_time_and_a_pause_between_backups_of_a_pc(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        register_keys(&server, &token, "pc-a", 'a').await;
        register_keys(&server, &token, "pc-b", 'b').await;

        let (_, lost) = create(&server, &token, backup_of("pc-a", b"one")).await;
        let (status, answer) = create(&server, &token, backup_of("pc-b", b"two")).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(
            error_of(&answer).1,
            "a backup upload is already pending for this account"
        );
        // The PC starting again lost its upload, which the new one replaces.
        let (status, pending) = create(&server, &token, backup_of("pc-a", b"one")).await;
        assert_eq!(status, StatusCode::CREATED, "{pending}");
        let (status, _) = upload(&server, &token, lost["id"].as_str().unwrap(), b"one").await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        upload(&server, &token, pending["id"].as_str().unwrap(), b"one").await;
        let (status, answer) = create(&server, &token, backup_of("pc-a", b"two")).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(
            error_of(&answer),
            ("too_soon", "wait at least 15 minutes between cloud backups")
        );
        // It says when it takes the next, so a device need not try before.
        let left = answer["error"]["retry_after_secs"].as_i64().unwrap();
        assert!((1..=15 * 60).contains(&left), "{left}");
        let (status, answer) = create(&server, &token, backup_of("pc-b", b"two")).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "another PC is not held up: {answer}"
        );
    }

    /// Sends `body` as the content of the backup `id` and answers with the
    /// status the server gave.
    fn send_body(
        server: &Server,
        token: &str,
        id: &str,
        body: Body,
    ) -> impl Future<Output = StatusCode> + Send + 'static {
        let request = Request::builder()
            .method(Method::PUT)
            .uri(format!("/v1/backups/{id}/content"))
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(CONTENT_LENGTH, 3)
            .body(body)
            .unwrap();
        let router = server.router();
        async move { router.oneshot(request).await.unwrap().status() }
    }

    #[sqlx::test]
    async fn an_upload_that_broke_off_holds_up_no_other_pc(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        register_keys(&server, &token, "pc-a", 'a').await;
        register_keys(&server, &token, "pc-b", 'b').await;
        let (_, lost) = create(&server, &token, backup_of("pc-a", b"one")).await;
        let body = Body::from_stream(stream::iter([
            Ok(Bytes::from_static(b"o")),
            Err(std::io::Error::other("the connection broke")),
        ]));
        let status = send_body(&server, &token, lost["id"].as_str().unwrap(), body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, answer) = create(&server, &token, backup_of("pc-b", b"two")).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    #[sqlx::test]
    async fn an_upload_whose_device_went_away_holds_up_no_other_pc(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        register_keys(&server, &token, "pc-a", 'a').await;
        register_keys(&server, &token, "pc-b", 'b').await;
        let (_, lost) = create(&server, &token, backup_of("pc-a", b"one")).await;
        // A body that never ends, which says when the upload reads it.
        let (reading, read) = tokio::sync::oneshot::channel();
        let body = Body::from_stream(stream::once(async move {
            let _ = reading.send(());
            std::future::pending::<Result<Bytes, std::io::Error>>().await
        }));
        let upload = tokio::spawn(send_body(
            &server,
            &token,
            lost["id"].as_str().unwrap(),
            body,
        ));
        read.await.unwrap();
        // As the server drops the request of a connection that closed.
        upload.abort();
        assert!(upload.await.unwrap_err().is_cancelled());

        let (status, answer) = create(&server, &token, backup_of("pc-b", b"two")).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    #[sqlx::test]
    async fn a_backup_whose_content_never_started_goes_with_the_next_upload(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        let content = b"sealed backup bytes";
        let (status, _) = create(&server, &token, backup_of("pc-a", content)).await;
        assert_eq!(status, StatusCode::CREATED);
        // One that may still get its content holds the others up.
        let (status, _) = create(&server, &token, backup_of("pc-b", content)).await;
        assert_eq!(status, StatusCode::CONFLICT);

        sqlx::query("UPDATE cloud_backups SET uploaded_at = NOW() - make_interval(secs => $1)")
            .bind(UNSTARTED_UPLOAD_SECS as f64 + 1.0)
            .execute(&server.db)
            .await
            .unwrap();
        let (status, answer) = create(&server, &token, backup_of("pc-b", content)).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    #[sqlx::test]
    async fn a_backup_over_the_size_limit_is_refused(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        let content = vec![7_u8; 2000];
        let (_, created) = create(&server, &token, backup_of("pc-a", &content)).await;
        let id = created["id"].as_str().unwrap();
        let (status, answer) = upload(&server, &token, id, &content).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        let (_, list) = server
            .send(Method::GET, "/v1/backups", Some(&token), None)
            .await;
        assert_eq!(list, json!([]));
    }

    #[sqlx::test]
    async fn old_backups_rotate_out_and_the_newest_of_each_pc_stays(db: PgPool) {
        let server = Server::with(db, |config| {
            config.max_complete_backups_per_account = 2;
            config.min_backup_interval_secs = 0;
        });
        let token = server.sign_up("player@example.com").await.access;
        register_keys(&server, &token, "pc-a", 'a').await;
        register_keys(&server, &token, "pc-b", 'b').await;

        back_up(&server, &token, "pc-a", b"a1").await;
        let b1 = back_up(&server, &token, "pc-b", b"b1").await;
        back_up(&server, &token, "pc-a", b"a2").await;
        let a3 = back_up(&server, &token, "pc-a", b"a3").await;

        let (_, list) = server
            .send(Method::GET, "/v1/backups", Some(&token), None)
            .await;
        assert_eq!(ids(&list), [a3.as_str(), b1.as_str()]);
    }

    #[sqlx::test]
    async fn a_pc_that_backs_up_often_is_thinned_first(db: PgPool) {
        let server = Server::with(db, |config| {
            config.max_complete_backups_per_account = 4;
            config.min_backup_interval_secs = 0;
        });
        let token = server.sign_up("player@example.com").await.access;
        register_keys(&server, &token, "pc", 'a').await;
        register_keys(&server, &token, "phone", 'b').await;
        let a1 = back_up(&server, &token, "pc", b"a1").await;
        let a2 = back_up(&server, &token, "pc", b"a2").await;
        let mut phone = Vec::new();
        for n in 1..=4 {
            phone.push(back_up(&server, &token, "phone", format!("p{n}").as_bytes()).await);
        }
        let (_, list) = server
            .send(Method::GET, "/v1/backups", Some(&token), None)
            .await;
        assert_eq!(
            ids(&list),
            [&phone[3], &phone[2], &a2, &a1].map(String::as_str)
        );
    }

    #[sqlx::test]
    async fn room_is_made_first_from_a_large_old_backup(db: PgPool) {
        let server = Server::with(db, |config| config.min_backup_interval_secs = 0);
        let token = server.sign_up("player@example.com").await.access;
        register_keys(&server, &token, "pc", 'a').await;
        register_keys(&server, &token, "phone", 'b').await;
        // Seven small backups of the phone, then two large ones of the pc,
        // pass the 4096 bytes of storage.
        let mut kept = Vec::new();
        for n in 1..=7 {
            kept.insert(0, back_up(&server, &token, "phone", &[n; 300]).await);
        }
        back_up(&server, &token, "pc", &[8; 1000]).await;
        kept.insert(0, back_up(&server, &token, "pc", &[9; 1000]).await);
        // The older large one of the pc goes, not the oldest backups, the
        // small ones of the phone, nor those of the device with the most.
        let (_, list) = server
            .send(Method::GET, "/v1/backups", Some(&token), None)
            .await;
        assert_eq!(
            ids(&list),
            kept.iter().map(String::as_str).collect::<Vec<_>>()
        );
    }

    #[sqlx::test]
    async fn a_backup_that_does_not_fit_beside_the_newest_of_every_pc_goes(db: PgPool) {
        let server = Server::with(db, |config| config.min_backup_interval_secs = 0);
        let token = server.sign_up("player@example.com").await.access;
        // Four PCs of 1000 bytes each fill most of the 4096 bytes of storage.
        let mut newest = Vec::new();
        for (n, pc) in (1_u8..).zip(["pc-a", "pc-b", "pc-c", "pc-d"]) {
            register_keys(&server, &token, pc, 'a').await;
            newest.insert(0, back_up(&server, &token, pc, &[n; 1000]).await);
        }

        // A fifth PC does not fit beside them, and they all stay.
        register_keys(&server, &token, "pc-e", 'e').await;
        let (_, created) = create(&server, &token, backup_of("pc-e", &[5; 1000])).await;
        let id = created["id"].as_str().unwrap();
        let (status, answer) = upload(&server, &token, id, &[5; 1000]).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
        assert_eq!(error_of(&answer).0, "storage_full");
        let (_, list) = server
            .send(Method::GET, "/v1/backups", Some(&token), None)
            .await;
        assert_eq!(ids(&list), newest);

        // A PC that has a backup there makes room with its own older one.
        let again = back_up(&server, &token, "pc-a", &[6; 1000]).await;
        newest.pop();
        newest.insert(0, again);
        let (_, list) = server
            .send(Method::GET, "/v1/backups", Some(&token), None)
            .await;
        assert_eq!(ids(&list), newest);
    }

    #[sqlx::test]
    async fn a_backup_that_names_no_pc_never_stops_rotation(db: PgPool) {
        let server = Server::with(db, |config| {
            config.max_complete_backups_per_account = 1;
            config.min_backup_interval_secs = 0;
        });
        let token = server.sign_up("player@example.com").await.access;
        register_keys(&server, &token, "pc-a", 'a').await;
        let mut nameless = backup_of("pc-a", b"none");
        nameless["metadata_json"] = Value::Null;
        let (_, created) = create(&server, &token, nameless).await;
        let (status, _) = upload(&server, &token, created["id"].as_str().unwrap(), b"none").await;
        assert_eq!(status, StatusCode::OK);

        back_up(&server, &token, "pc-a", b"a1").await;
        let a2 = back_up(&server, &token, "pc-a", b"a2").await;
        let (_, list) = server
            .send(Method::GET, "/v1/backups", Some(&token), None)
            .await;
        assert_eq!(ids(&list), [a2.as_str()]);
    }

    #[sqlx::test]
    async fn so_many_pcs_keep_backups_until_one_is_deleted(db: PgPool) {
        let server = Server::with(db, |config| config.min_backup_interval_secs = 0);
        let token = server.sign_up("player@example.com").await.access;
        // All PCs but the last come in by SQL, as their requests would only
        // take time.
        sqlx::query(
            "WITH pcs AS (
                 SELECT a.id AS account_id, 'pc-' || n AS pc
                 FROM cloud_accounts a, generate_series(1, $1 - 1) AS n
             ), keys AS (
                 INSERT INTO cloud_ledger_keys (account_id, ledger_device_id, public_key)
                 SELECT account_id, pc, repeat('a', 64) FROM pcs
             )
             INSERT INTO cloud_backups (account_id, storage_key, checksum, size_bytes,
                 backup_created_at, uploaded_at, metadata_json)
             SELECT account_id, account_id::text || '/' || pc || '.vaultime.enc', repeat('a', 64),
                 0, NOW(), NOW() - INTERVAL '1 hour', jsonb_build_object('source_device_id', pc)
             FROM pcs",
        )
        .bind(MAX_DEVICES_PER_ACCOUNT)
        .execute(&server.db)
        .await
        .unwrap();
        let last = format!("pc-{MAX_DEVICES_PER_ACCOUNT}");
        register_keys(&server, &token, &last, 'a').await;
        back_up(&server, &token, &last, b"last").await;
        register_keys(&server, &token, "pc-new", 'a').await;
        let (status, answer) = create(&server, &token, backup_of("pc-new", b"new")).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");

        // PCs the account backs up go on, and so does a name without keys.
        back_up(&server, &token, "pc-1", b"again").await;
        back_up(&server, &token, "unregistered", b"other").await;

        sqlx::query("DELETE FROM cloud_backups WHERE metadata_json->>'source_device_id' = 'pc-2'")
            .execute(&server.db)
            .await
            .unwrap();
        back_up(&server, &token, "pc-new", b"new").await;
    }

    #[sqlx::test]
    async fn another_account_cannot_reach_a_backup(db: PgPool) {
        let server = Server::new(db);
        let owner = server.sign_up("player@example.com").await.access;
        let other = server.sign_up("friend@example.com").await.access;
        let id = back_up(&server, &owner, "pc-a", b"mine").await;
        let path = format!("/v1/backups/{id}");

        let (status, _) = server.send(Method::GET, &path, Some(&other), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = server
            .raw(
                Method::GET,
                &format!("{path}/download"),
                Some(&other),
                "",
                Vec::new(),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (_, list) = server
            .send(Method::GET, "/v1/backups", Some(&other), None)
            .await;
        assert_eq!(list, json!([]));
        let (status, _) = server.send(Method::GET, &path, Some(&owner), None).await;
        assert_eq!(status, StatusCode::OK);
    }

    /// A backup of the account `username` in `status`, as the uploads of 0.8
    /// leave one.
    async fn stored_backup(server: &Server, username: &str, status: &str) -> String {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO cloud_backups (id, account_id, storage_key, checksum, size_bytes,
                 backup_created_at, status)
             SELECT $1, id, id::text || '/' || $1::text || '.vaultime.enc', $2, 0, NOW(), $4
             FROM cloud_accounts WHERE username = $3",
        )
        .bind(id)
        .bind(checksum(b""))
        .bind(username)
        .bind(status)
        .execute(&server.db)
        .await
        .unwrap();
        id.to_string()
    }

    #[sqlx::test]
    async fn an_unfinished_backup_stays_while_an_upload_runs(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let pending = stored_backup(&server, "anna", "pending").await;
        let complete = stored_backup(&server, "anna", "complete").await;
        let account = sqlx::query_scalar::<_, Uuid>("SELECT id FROM cloud_accounts")
            .fetch_one(&server.db)
            .await
            .unwrap();
        let (pending, complete) = (
            format!("/v2/backups/{pending}"),
            format!("/v2/backups/{complete}"),
        );

        let upload = server.state.limits.uploads.try_lock(account).unwrap();
        let (status, answer) = server.delete_signed(&anna, &pc.access, &pending).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(error_of(&answer).1, "this backup is still uploading");
        let (status, answer) = server.delete_signed(&anna, &pc.access, &complete).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        drop(upload);
        let (status, answer) = server.delete_signed(&anna, &pc.access, &pending).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
    }

    #[sqlx::test]
    async fn a_device_reads_backups_and_deletes_only_what_the_account_signs(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let backup = stored_backup(&server, "anna", "complete").await;
        let (status, list) = server
            .send(Method::GET, "/v2/backups", Some(&pc.access), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(ids(&list), [backup.as_str()]);
        let path = format!("/v2/backups/{backup}");
        let (status, _) = server
            .send(Method::GET, &path, Some(&pc.access), None)
            .await;
        assert_eq!(status, StatusCode::OK);

        // A token alone deletes nothing, and neither does another account's key.
        let (status, _) = server
            .send(Method::DELETE, &path, Some(&pc.access), None)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let mallory = NewAccount::new("mallory");
        let (status, _) = server.delete_signed(&mallory, &pc.access, &path).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, answer) = server.delete_signed(&anna, &pc.access, &path).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        let (_, list) = server
            .send(Method::GET, "/v2/backups", Some(&pc.access), None)
            .await;
        assert_eq!(list, json!([]));

        // Sessions of 0.7 and of 0.8 each keep to their own routes.
        let old = server.sign_up("old@example.com").await;
        let (status, _) = server
            .send(Method::GET, "/v2/backups", Some(&old.access), None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = server
            .send(Method::GET, "/v1/backups", Some(&pc.access), None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}
