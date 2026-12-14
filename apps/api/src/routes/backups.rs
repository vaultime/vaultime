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
use futures_util::TryStreamExt;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{AssertSqlSafe, PgPool, Postgres, Transaction};
use tokio::fs::{self, File};
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio::sync::OwnedMutexGuard;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use super::blobs::{
    attach_blobs, collect_unreferenced_blobs, complete_usage, in_units, still_wanted, storage_full,
    upload_room, validate_blob_ids,
};
use super::writers::{self, Head};
use crate::AppState;
use crate::auth::{AccountSession, DeviceSession};
use crate::challenges::{Lock, Signed, signed_by_session};
use crate::constants::{
    DOWNLOAD_CHUNK_BYTES, IMAGE_BLOCK_BYTES, MAINTENANCE_INTERVAL_SECS, MAX_BACKUP_METADATA_BYTES,
    MAX_BLOB_IDS_PER_BACKUP, MAX_DEVICE_FIELD_CHARS, MAX_DEVICES_PER_ACCOUNT, MAX_LISTED_BACKUPS,
    SECS_PER_MINUTE, UNSTARTED_UPLOAD_SECS, UPLOAD_WRITE_BUFFER_BYTES,
};
use crate::error::{AppError, AppResult, whole_units};
use crate::files::{make_folder, sync_folder};
use crate::models::{
    BackupRecordResponse, CreateBackupRequest, CreateDeviceBackupRequest, CreatedBackupResponse,
};
use crate::replay::Replay;
use crate::requests::{Work, paced_body};

/// The field of a backup's metadata that names the PC it is of.
pub(super) const SOURCE_PC_FIELD: &str = "source_device_id";

/// Why a backup's metadata is refused.
const METADATA_TOO_LARGE: &str = "metadata_json is too large";

/// Whether a backup's `metadata` fits its cap as every list writes it.
pub(super) fn metadata_fits(metadata: &Value) -> bool {
    serde_json::to_vec(metadata).is_ok_and(|json| json.len() <= MAX_BACKUP_METADATA_BYTES)
}

/// Turns `b`, a CTE of `cloud_backups` rows, into `BackupRecordResponse` rows.
const BACKUP_RECORD_SELECT: &str = "
    SELECT b.id, b.label, b.storage_key, b.checksum, b.size_bytes, b.backup_created_at,
           b.uploaded_at, GREATEST(FLOOR(EXTRACT(EPOCH FROM NOW() - b.uploaded_at)), 0)::BIGINT
               AS age_secs,
           b.status, d.client_device_id, b.metadata_json,
           b.writer_key, b.head_sequence, b.head_hash
    FROM b
    LEFT JOIN cloud_devices d ON d.id = b.device_id
";

/// Every backup of the account, the one the server took last first.
pub async fn list_backups<A: AccountSession>(
    auth: A,
    State(state): State<AppState>,
) -> AppResult<Json<Vec<BackupRecordResponse>>> {
    let rows = sqlx::query_as::<_, BackupRecordResponse>(AssertSqlSafe(format!(
        "WITH b AS (SELECT * FROM cloud_backups WHERE account_id = $1)
         {BACKUP_RECORD_SELECT}
         ORDER BY b.taken_order DESC"
    )))
    .bind(auth.account_id())
    .fetch_all(&state.db)
    .await?;

    Ok(Json(rows))
}

/// A backup of a device signed in from 0.8 on. It moves its PC's ledger to
/// the entry it brings, together with the backup's creation, and names the
/// artwork the device uploads next.
pub async fn create_device_backup(
    session: DeviceSession,
    State(state): State<AppState>,
    replay: Replay,
    Json(payload): Json<CreateDeviceBackupRequest>,
) -> AppResult<(StatusCode, Json<CreatedBackupResponse>)> {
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
    // Its PC has keys now, as `advance` takes only a registered PC.
    let pc = payload.ledger.ledger_device_id.trim();
    let held = holds(&mut transaction, session.account_id, pc).await?;
    let backed_up = Holds {
        keys: true,
        backups: true,
    };
    if !room_for_pc(&mut transaction, session.account_id, &[held], backed_up).await? {
        return Err(too_many_pcs());
    }
    let created = insert_backup(
        &mut transaction,
        session.account_id,
        Some(session.device_id),
        backup,
        Some(head),
    )
    .await?;
    replay
        .store_backup(&mut transaction, created.backup.id)
        .await?;
    transaction.commit().await?;

    Ok((StatusCode::CREATED, Json(created)))
}

/// A new backup's answer read anew, as a resend of its creation gets it:
/// the backup as it is now and the images it still waits for, which only
/// get fewer. None once the backup is gone.
pub(crate) async fn created_again(
    db: &PgPool,
    backup_id: Uuid,
) -> AppResult<Option<CreatedBackupResponse>> {
    let Some(backup) = sqlx::query_as::<_, BackupRecordResponse>(AssertSqlSafe(format!(
        "WITH b AS (SELECT * FROM cloud_backups WHERE id = $1)
         {BACKUP_RECORD_SELECT}"
    )))
    .bind(backup_id)
    .fetch_optional(db)
    .await?
    else {
        return Ok(None);
    };
    let missing_blob_ids = sqlx::query_scalar::<_, String>(
        "SELECT blob_id FROM cloud_backup_wanted_blobs WHERE backup_id = $1 ORDER BY blob_id",
    )
    .bind(backup_id)
    .fetch_all(db)
    .await?;
    Ok(Some(CreatedBackupResponse {
        backup,
        missing_blob_ids,
    }))
}

/// The fields of a new backup, checked.
struct NewBackup {
    label: Option<String>,
    checksum: String,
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
        if !metadata_fits(&metadata_json) {
            return Err(AppError::bad_request(METADATA_TOO_LARGE));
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
    bring_back_stamps_ahead(state, account_id).await?;
    // Nothing comes in while this holds the lock, and each image that came
    // noted its backup's progress, so an unfinished backup that made none
    // for so long lost its upload.
    prune_pending_backups(state, account_id, UNSTARTED_UPLOAD_SECS).await?;
    if let Some(pc) = source_pc {
        drop_abandoned_upload(state, account_id, pc).await?;
    }
    enforce_backup_limits(state, account_id, source_pc).await?;
    Ok(upload)
}

/// Brings the times at which the server took the account's backups and
/// images back to now where its clock ran ahead then, so the pause between
/// backups and the waits before an unfinished backup or an unused image goes
/// run from now by the clock as it is, never up to a time it showed ahead.
/// Runs under the account's upload lock, so nothing stamps them meanwhile.
pub(super) async fn bring_back_stamps_ahead(state: &AppState, account_id: Uuid) -> AppResult<()> {
    sqlx::query(
        "WITH backups AS (
             UPDATE cloud_backups SET uploaded_at = NOW()
             WHERE account_id = $1 AND uploaded_at > NOW()
         )
         UPDATE cloud_blobs SET uploaded_at = NOW()
         WHERE account_id = $1 AND uploaded_at > NOW()",
    )
    .bind(account_id)
    .execute(&state.db)
    .await?;
    Ok(())
}

/// Adds a backup that waits for its artwork and its content. The backup and
/// its references to artwork appear together or not at all.
async fn insert_backup(
    transaction: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    device_id: Option<Uuid>,
    backup: NewBackup,
    head: Option<Head>,
) -> AppResult<CreatedBackupResponse> {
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
             VALUES ($1, $2, $3, $4, $5, $6, 0, NOW(), 'pending', $7, $8, $9, $10)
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
    .bind(backup.metadata_json)
    .bind(writer_key)
    .bind(head_sequence)
    .bind(head_hash)
    .fetch_one(&mut **transaction)
    .await?;
    // A number may come back longer than it came, as 1e19 comes back with
    // all its digits, so the cap holds the metadata as every list writes it.
    if !row.metadata_json.as_ref().is_none_or(metadata_fits) {
        return Err(AppError::bad_request(METADATA_TOO_LARGE));
    }
    let missing_blob_ids =
        attach_blobs(transaction, account_id, backup_id, &backup.blob_ids).await?;
    Ok(CreatedBackupResponse {
        backup: row,
        missing_blob_ids,
    })
}

pub async fn upload_backup_content(
    auth: DeviceSession,
    State(state): State<AppState>,
    AxumPath(backup_id): AxumPath<Uuid>,
    work: Work,
    request: Request,
) -> AppResult<Json<BackupRecordResponse>> {
    let upload = state.limits.uploads.lock(auth.account_id()).await?;
    // In flight from here on, so the cap of connections never closes it.
    if !work.begin() {
        return Err(AppError::closing());
    }
    let backup = find_backup(&state, auth.account_id(), backup_id).await?;
    // A device fills only the backups it made, so no other session can drop
    // a PC's unfinished upload with a body that fails.
    let own = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM cloud_backups WHERE id = $1 AND device_id = $2)",
    )
    .bind(backup_id)
    .bind(auth.device_id)
    .fetch_one(&state.db)
    .await?;
    if !own {
        return Err(AppError::forbidden("another device made this backup"));
    }
    // A resend of an upload whose answer got lost. Its content came whole
    // and matched the checksum, which only this backup's content does, so
    // the row answers and the body stays unread.
    if backup.status == "complete" {
        return Ok(Json(backup));
    }
    let wanted = still_wanted(&state, backup_id).await?;
    if wanted > 0 {
        return Err(AppError::missing_artwork(format!(
            "{wanted} artwork files of this backup are not on the server yet"
        )));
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
    let folder = final_path.parent().unwrap_or(root);
    make_folder(folder, Some(root)).await?;

    let max_backup_bytes = state.config.max_backup_bytes;
    let room = upload_room(&state, auth.account_id()).await?;
    let limit = room.clamp(0, max_backup_bytes);
    let received = receive_body(paced_body(request), &temp_path, limit).await;
    let (size_bytes, actual_checksum) = match received {
        Ok(Some(received)) => received,
        Ok(None) => {
            incoming.remove().await?;
            if limit < max_backup_bytes {
                return Err(storage_full(state.config.max_account_bytes));
            }
            return Err(AppError::bad_request(format!(
                "backup exceeds the current {} size limit",
                in_units(max_backup_bytes)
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
    // Before the row names it, as the sweep takes a part file no row names.
    sync_folder(folder).await?;

    let row = match store_backup(&state, auth.account_id(), backup_id, size_bytes).await {
        Ok(row) => row,
        Err(error) => {
            if let Err(cleanup_error) = incoming.remove().await {
                tracing::error!(%backup_id, error = %cleanup_error, "failed to remove a backup that was not stored");
            }
            return Err(error);
        }
    };
    let _upload = incoming.keep();

    // The backup is stored. The maintenance runs what fails here again and
    // reports a failure that stays.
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

/// Marks the backup whose content came in whole as complete, together with
/// the check that it fits beside what rotation never removes, so neither a
/// backup that does not fit nor a check that fails costs an old backup.
async fn store_backup(
    state: &AppState,
    account_id: Uuid,
    backup_id: Uuid,
    size_bytes: i64,
) -> AppResult<BackupRecordResponse> {
    let mut tx = state.db.begin().await?;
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
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?
    // The row can vanish while the body streams in, as when another device
    // deletes the backup or the operator the account.
    .ok_or_else(|| AppError::not_found("backup not found"))?;
    let max_account_bytes = state.config.max_account_bytes;
    let (staying, own) = what_stays_beside(&mut tx, account_id, backup_id).await?;
    if staying > max_account_bytes {
        return Err(no_room(max_account_bytes, own > max_account_bytes));
    }
    tx.commit().await?;
    Ok(row)
}

pub async fn get_backup(
    auth: DeviceSession,
    State(state): State<AppState>,
    AxumPath(backup_id): AxumPath<Uuid>,
) -> AppResult<Json<BackupRecordResponse>> {
    Ok(Json(
        find_backup(&state, auth.account_id(), backup_id).await?,
    ))
}

pub async fn download_backup(
    auth: DeviceSession,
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
    replay: Replay,
    (method, uri): (Method, Uri),
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let signed = signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;
    drop_backup(&state, &signed, backup_id, &replay).await
}

/// Removes a backup, the row in the transaction that holds the signed
/// request and the files after it. An unfinished backup goes also while an
/// upload of its account runs, but its files stay to that upload, which may
/// be writing them and finds its backup gone, or else to the maintenance.
async fn drop_backup(
    state: &AppState,
    signed: &Signed,
    backup_id: Uuid,
    replay: &Replay,
) -> AppResult<StatusCode> {
    let account_id = signed.account_id;
    let upload = state.limits.uploads.try_lock(account_id);
    let mut tx = state.db.begin().await?;
    signed.hold(&mut tx, Lock::Share).await?;
    let (storage_key, status) = sqlx::query_as::<_, (String, String)>(
        "DELETE FROM cloud_backups WHERE id = $1 AND account_id = $2
         RETURNING storage_key, status",
    )
    .bind(backup_id)
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::not_found("backup not found"))?;
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    if upload.is_some() || status == "complete" {
        remove_files_of(state, backup_id, &storage_key).await;
    }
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
/// database calls it stored cannot leave it empty. A body that falls behind its pace
/// (`requests::paced_body`) fails, as the account's upload lock waits for it.
pub(super) async fn receive_body(
    body: Body,
    path: &Path,
    max_bytes: i64,
) -> AppResult<Option<(i64, String)>> {
    let mut writer = BufWriter::with_capacity(UPLOAD_WRITE_BUFFER_BYTES, File::create(path).await?);
    let mut stream = body.into_data_stream();
    let mut hasher = Sha256::new();
    let mut size_bytes = 0_i64;

    while let Some(chunk) = stream.try_next().await.map_err(|error| {
        tracing::debug!(error = %error, "backup upload body failed");
        AppError::bad_request(format!("backup upload was interrupted: {error}"))
    })? {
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

/// One upload at a time per account, no more backups than a list of them
/// may name, and a pause between the backups of a PC, `source_pc`, so PCs
/// of one account each keep their own schedule. A backup that names no PC
/// waits for any. How many PCs may have backups `room_for_pc` holds.
async fn enforce_backup_limits(
    state: &AppState,
    account_id: Uuid,
    source_pc: Option<&str>,
) -> AppResult<()> {
    // A PC counts on its own only once it registered its ledger keys. Any
    // other name a backup gives waits for the account's last backup. The
    // pause goes by the age of the last backup by the database's clock,
    // which set its `uploaded_at`.
    let (held, pending_backups, last_complete_age_secs) =
        sqlx::query_as::<_, (i64, i64, Option<i64>)>(
            r#"
        WITH own AS (
            SELECT EXISTS(
                SELECT 1 FROM cloud_ledger_keys WHERE account_id = $1 AND ledger_device_id = $2
            ) AS counts
        )
        SELECT
            COUNT(*),
            COUNT(*) FILTER (WHERE status = 'pending'),
            FLOOR(EXTRACT(EPOCH FROM NOW() - MAX(uploaded_at) FILTER (
                WHERE status = 'complete'
                  AND (metadata_json->>$3 = $2 OR NOT (SELECT counts FROM own))
            )))::BIGINT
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
    // Rotation keeps an account below this, so only one whose rotation
    // fails gets here, and the hourly cleanup tries again.
    if held >= MAX_LISTED_BACKUPS {
        return Err(AppError::too_soon(
            "this account holds as many backups as the server keeps, wait until its hourly \
             cleanup removed older ones",
            i64::try_from(MAINTENANCE_INTERVAL_SECS).unwrap_or(i64::MAX),
        ));
    }

    let min_interval_secs = state.config.min_backup_interval_secs;
    // `bring_back_stamps_ahead` left none ahead of the clock.
    if let Some(age_secs) = last_complete_age_secs {
        let left = min_interval_secs - age_secs.max(0);
        if left > 0 {
            return Err(AppError::too_soon(
                format!(
                    "wait at least {} between cloud backups",
                    whole_units(min_interval_secs, SECS_PER_MINUTE, "minute")
                ),
                left,
            ));
        }
    }

    Ok(())
}

/// What an account keeps of a PC: whether its ledger keys, which make it
/// count on its own, and whether backups that name it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Holds {
    pub keys: bool,
    pub backups: bool,
}

impl Holds {
    /// Whether the PC is one of those whose newest backup rotation keeps.
    fn counts(self) -> bool {
        self.keys && self.backups
    }
}

/// What the account keeps of the PC `pc` names.
pub(super) async fn holds(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    pc: &str,
) -> AppResult<Holds> {
    let (keys, backups) = sqlx::query_as::<_, (bool, bool)>(
        "SELECT
             EXISTS(SELECT 1 FROM cloud_ledger_keys WHERE account_id = $1 AND ledger_device_id = $2),
             EXISTS(SELECT 1 FROM cloud_backups WHERE account_id = $1 AND metadata_json->>$3 = $2)",
    )
    .bind(account_id)
    .bind(pc)
    .bind(SOURCE_PC_FIELD)
    .fetch_one(&mut **tx)
    .await?;
    Ok(Holds { keys, backups })
}

/// Whether a change after which one PC holds `after`, of the PCs that held
/// `before`, keeps the account within backups of `MAX_DEVICES_PER_ACCOUNT`
/// PCs that count, as its first backup, its first keys or a move to its
/// tag. Rotation keeps the newest backup of each, so only so many may have
/// one, and deleting a PC's backups frees its place. Every such change
/// holds the account's writers lock, so the count holds until it commits.
pub(super) async fn room_for_pc(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    before: &[Holds],
    after: Holds,
) -> AppResult<bool> {
    if !after.counts() || before.iter().any(|held| held.counts()) {
        return Ok(true);
    }
    let pcs = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(DISTINCT b.metadata_json->>$2) FROM cloud_backups b
         WHERE b.account_id = $1 AND EXISTS (
             SELECT 1 FROM cloud_ledger_keys k
             WHERE k.account_id = $1 AND k.ledger_device_id = b.metadata_json->>$2
         )",
    )
    .bind(account_id)
    .bind(SOURCE_PC_FIELD)
    .fetch_one(&mut **tx)
    .await?;
    Ok(pcs < MAX_DEVICES_PER_ACCOUNT)
}

/// The refusal of a change past `room_for_pc`.
pub(super) fn too_many_pcs() -> AppError {
    AppError::conflict(format!(
        "an account can keep backups of up to {MAX_DEVICES_PER_ACCOUNT} PCs, delete those of one it no longer uses"
    ))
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
        remove_files_of(state, backup_id, &storage_key).await;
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
    /// other backup refers to, each image a block at least.
    frees: i64,
}

/// The complete backups of an account, the newest first, each with whether
/// it is the newest of the PC that made it. Rotation keeps those, so every PC
/// can merge the latest of every other one. Only a PC that registered its
/// ledger keys has a newest backup, so the number kept this way stays as
/// limited as those PCs. A backup that names no PC is no PC's newest. The
/// newest is the one the server took last, never by a clock that may have
/// been set back.
async fn complete_backups(state: &AppState, account_id: Uuid) -> AppResult<Vec<Complete>> {
    Ok(sqlx::query_as::<_, Complete>(
        r#"
        SELECT b.id, b.storage_key, b.metadata_json->>$2 AS pc,
               (b.metadata_json->>$2 IN (
                   SELECT ledger_device_id FROM cloud_ledger_keys WHERE account_id = $1
               )
               AND ROW_NUMBER() OVER (
                   PARTITION BY b.metadata_json->>$2
                   ORDER BY b.taken_order DESC
               ) = 1) IS TRUE AS newest,
               (b.size_bytes + COALESCE((
                   SELECT SUM(GREATEST(art.size_bytes, $3))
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
        ORDER BY b.taken_order DESC
        "#,
    )
    .bind(account_id)
    .bind(SOURCE_PC_FIELD)
    .bind(IMAGE_BLOCK_BYTES)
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

/// Rotates and makes room as after an upload, keeping the account's newest
/// backup as an upload keeps the one it stored, so an account whose rotation
/// failed or whose limits shrank fits them again without a new backup.
pub(super) async fn rotate_account(state: &AppState, account_id: Uuid) -> AppResult<()> {
    let newest = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM cloud_backups WHERE account_id = $1 AND status = 'complete'
         ORDER BY taken_order DESC
         LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(&state.db)
    .await?;
    let Some(newest) = newest else {
        return Ok(());
    };
    rotate_complete_backups(state, account_id, newest).await?;
    make_room(state, account_id, newest).await
}

/// Keeps `keep_id`, the newest backup of every PC and others up to
/// `max_complete_backups_per_account`, and deletes the rest in the order of
/// `removal_order`. Runs only once a backup is stored and verified, after
/// its upload or in the hourly upkeep, so an account never loses an old
/// backup for a failed upload.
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

/// The refusal of a backup that does not fit what rotation never removes,
/// which deleting older backups never helps: the storage alone, where the
/// backup with its artwork is `alone` larger, else beside the newest backup
/// of every other PC.
fn no_room(max_account_bytes: i64, alone: bool) -> AppError {
    let storage = in_units(max_account_bytes);
    AppError::storage_full(if alone {
        format!(
            "this backup with its artwork is larger than this account's {storage} of cloud \
             storage. Ask whoever runs the server for more space."
        )
    } else {
        format!(
            "this account's {storage} of cloud storage cannot hold this backup beside the \
             newest backup of every other PC. Delete the backups of a PC you no longer use, or \
             ask whoever runs the server for more space."
        )
    })
}

/// What stays once the backup `backup_id` is in, which has to fit the
/// account's storage: the backup and the newest backup of every other PC
/// that registered its keys, which rotation never removes, with the artwork
/// all of them refer to, each image a block at least. Second, the backup's
/// own part of it: itself with its artwork.
async fn what_stays_beside(
    connection: &mut sqlx::PgConnection,
    account_id: Uuid,
    backup_id: Uuid,
) -> AppResult<(i64, i64)> {
    Ok(sqlx::query_as::<_, (i64, i64)>(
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
                ORDER BY metadata_json->>$3, taken_order DESC
            ) newest
        ), images AS (
            SELECT GREATEST(b.size_bytes, $4) AS bytes, EXISTS (
                       SELECT 1 FROM cloud_backup_blobs r
                       WHERE r.account_id = b.account_id AND r.blob_id = b.id
                         AND r.backup_id = $2
                   ) AS own
            FROM cloud_blobs b
            WHERE b.account_id = $1 AND EXISTS (
                SELECT 1 FROM cloud_backup_blobs r
                WHERE r.account_id = b.account_id AND r.blob_id = b.id
                  AND r.backup_id IN (SELECT id FROM kept)
            )
        )
        SELECT
            COALESCE((SELECT SUM(size_bytes) FROM kept), 0)::BIGINT
              + COALESCE((SELECT SUM(bytes) FROM images), 0)::BIGINT,
            COALESCE((SELECT size_bytes FROM kept WHERE id = $2), 0)::BIGINT
              + COALESCE((SELECT SUM(bytes) FROM images WHERE own), 0)::BIGINT
        "#,
    )
    .bind(account_id)
    .bind(backup_id)
    .bind(SOURCE_PC_FIELD)
    .bind(IMAGE_BLOCK_BYTES)
    .fetch_one(connection)
    .await?)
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
/// what the account's complete backups keep fits its storage, keeping
/// `keep_id`, the backup just stored, and the newest backup of every PC.
/// What each frees is read again after every removal, as artwork that two
/// backups shared is freed by removing the second.
async fn make_room(state: &AppState, account_id: Uuid, keep_id: Uuid) -> AppResult<()> {
    while complete_usage(state, account_id).await? > state.config.max_account_bytes {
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

/// Removes the row before the files, so a removal that fails halfway never
/// leaves a row whose file is gone.
async fn remove_backup(
    state: &AppState,
    account_id: Uuid,
    backup_id: Uuid,
    storage_key: &str,
) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_backups WHERE id = $1 AND account_id = $2")
        .bind(backup_id)
        .bind(account_id)
        .execute(&state.db)
        .await?;
    remove_files_of(state, backup_id, storage_key).await;
    Ok(())
}

/// Removes the files of a backup whose row went. One that fails to go stays
/// for the maintenance, which removes it by the note its row left as it
/// went.
async fn remove_files_of(state: &AppState, backup_id: Uuid, storage_key: &str) {
    if let Err(error) = remove_backup_files(&state.config.backup_root, storage_key, backup_id).await
    {
        tracing::error!(%backup_id, error = %error, "failed to remove the files of a removed backup");
    }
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

/// The extension of the file an upload writes until its content came in
/// whole, when the file takes its own name.
pub(super) const UNFINISHED_EXTENSION: &str = "part";

fn temporary_backup_path(final_path: &Path, backup_id: Uuid) -> PathBuf {
    final_path.with_file_name(format!("{backup_id}.{UNFINISHED_EXTENSION}"))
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
    fn metadata_and_labels_size_capped() {
        let request = |label: &str, metadata_json: Value| CreateBackupRequest {
            label: Some(label.to_owned()),
            checksum: "a".repeat(64),
            metadata_json: Some(metadata_json),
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
    fn room_made_where_most_frees() {
        // The oldest backup of the device that frees the most goes first.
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
    fn temporary_path_beside_backup() {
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

    #[tokio::test]
    async fn trickled_upload_times_out() {
        let root = scratch_dir("trickle");
        let path = root.join("upload.part");
        // A byte well within each pause, for ever, but behind the least rate.
        let trickle = futures_util::stream::unfold((), |()| async {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            Some((Ok::<_, std::io::Error>(Bytes::from_static(b"x")), ()))
        });
        let pace = crate::connections::Pace {
            pause: std::time::Duration::from_secs(60),
            grace: std::time::Duration::from_millis(200),
            least_rate: 1024,
        };
        let body = crate::requests::paced(Body::from_stream(trickle), pace);
        let received = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            receive_body(body, &path, i64::MAX),
        )
        .await;
        assert!(matches!(received, Ok(Err(AppError::BadRequest(_)))));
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

    use crate::constants::{
        IMAGE_BLOCK_BYTES, MAINTENANCE_INTERVAL_SECS, MAX_BACKUP_METADATA_BYTES,
        MAX_DEVICES_PER_ACCOUNT, MAX_LISTED_BACKUPS, UNSTARTED_UPLOAD_SECS,
    };
    use crate::testing::{
        NewAccount, Pc, Server, Session, error_of, held_body, new_id, refuse_deletes, tag,
    };

    fn checksum(content: &[u8]) -> String {
        hex::encode(Sha256::digest(content))
    }

    fn ids(list: &Value) -> Vec<&str> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect()
    }

    /// Anna, signed up on her first PC.
    async fn anna(server: &Server) -> (NewAccount, Session) {
        let anna = NewAccount::new("anna");
        let session = server.sign_up_device(&anna).await;
        (anna, session)
    }

    async fn listed(server: &Server, token: &str) -> Value {
        let (status, list) = server
            .send(Method::GET, "/v2/backups", Some(token), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{list}");
        list
    }

    /// A registered PC of `account`.
    async fn registered(server: &Server, account: &NewAccount, token: &str, name: &str) -> Pc {
        let mut pc = server.pc(account, name).await;
        server.register_pc(account, token, &mut pc).await;
        pc
    }

    #[sqlx::test]
    async fn backup_round_trips_whole(db: PgPool) {
        // Nothing downloads before the upload, and a second upload, unread,
        // gets the stored backup.
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = registered(&server, &anna, &token, "pc-a").await;
        let content = b"sealed backup bytes";

        let (status, created) = server.create_backup(&token, &mut pc, content, &[]).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["status"], "pending");
        let id = created["id"].as_str().unwrap();
        let path = format!("/v2/backups/{id}");
        let download = format!("{path}/download");
        let (status, _) = server
            .raw(Method::GET, &download, Some(&token), "", Vec::new())
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "nothing to download yet");

        let (status, uploaded) = server.upload(&token, id, content).await;
        assert_eq!(status, StatusCode::OK, "{uploaded}");
        assert_eq!(uploaded["status"], "complete");
        assert_eq!(uploaded["size_bytes"], content.len());
        let (status, again) = server.upload(&token, id, b"never read").await;
        assert_eq!(status, StatusCode::OK, "{again}");
        assert_eq!(
            (&again["id"], &again["size_bytes"]),
            (&uploaded["id"], &uploaded["size_bytes"])
        );

        let list = listed(&server, &token).await;
        assert_eq!(ids(&list), [id]);
        assert_eq!(list[0]["metadata_json"]["source_device_id"], tag("pc-a"));
        let (status, downloaded) = server
            .raw(Method::GET, &download, Some(&token), "", Vec::new())
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(downloaded, content);
    }

    #[sqlx::test]
    async fn resent_backup_reads_anew(db: PgPool) {
        // The stored answer is the backup's id, so a resend sees what the
        // backup still waits for, never more than the first answer named.
        let server = Server::new(db.clone());
        let (anna, desk) = anna(&server).await;
        let pc = registered(&server, &anna, &desk.access, "pc-a").await;
        let image = "ab".repeat(32);
        let body = pc.backup(b"history", std::slice::from_ref(&image));
        let id = new_id();
        let token = (Some(desk.access.as_str()), None);
        let create = || server.request(Method::POST, "/v2/backups", token, Some(&body), Some(&id));
        let first = create().await;
        assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
        assert_eq!(first.body["missing_blob_ids"], json!([image]));
        let (status, _) = server
            .raw(
                Method::PUT,
                &format!("/v2/blobs/{image}"),
                Some(&desk.access),
                "application/octet-stream",
                b"art".to_vec(),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED);
        let resent = create().await;
        assert_eq!(resent.status, StatusCode::CREATED, "{}", resent.body);
        assert!(resent.replayed());
        assert_eq!(resent.body["id"], first.body["id"]);
        assert_eq!(resent.body["missing_blob_ids"], json!([]));

        let backup_id = first.body["id"].as_str().unwrap();
        let (status, uploaded) = server.upload(&desk.access, backup_id, b"history").await;
        assert_eq!(status, StatusCode::OK, "{uploaded}");
        assert_eq!(create().await.body["status"], "complete");
        let backups: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_backups")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(backups, 1);

        // Once the backup is gone, a resend says so, as a read of it would.
        let (status, _) = server
            .delete_signed(&anna, &desk.access, &format!("/v2/backups/{backup_id}"))
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let gone = create().await;
        assert_eq!(gone.status, StatusCode::NOT_FOUND, "{}", gone.body);
    }

    #[sqlx::test]
    async fn checksum_mismatch_drops_backup(db: PgPool) {
        // A checksum that is no digest is refused too.
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = registered(&server, &anna, &token, "pc-a").await;
        let mut bad = pc.backup(b"one", &[]);
        bad["checksum"] = json!("not a digest");
        let (status, _) = server
            .send(Method::POST, "/v2/backups", Some(&token), Some(bad))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (_, created) = server.create_backup(&token, &mut pc, b"one", &[]).await;
        let id = created["id"].as_str().unwrap();
        let (status, answer) = server.upload(&token, id, b"two").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        let (status, _) = server
            .send(
                Method::GET,
                &format!("/v2/backups/{id}"),
                Some(&token),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn one_upload_at_a_time(db: PgPool) {
        // A PC also waits between its backups, while another PC is not held up.
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut a = registered(&server, &anna, &token, "pc-a").await;
        let mut b = registered(&server, &anna, &token, "pc-b").await;

        let (_, lost) = server.create_backup(&token, &mut a, b"one", &[]).await;
        let (status, answer) = server.create_backup(&token, &mut b, b"two", &[]).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(
            error_of(&answer).1,
            "a backup upload is already pending for this account"
        );
        // The PC starting again lost its upload, which the new one replaces.
        let (status, pending) = server.create_backup(&token, &mut a, b"one", &[]).await;
        assert_eq!(status, StatusCode::CREATED, "{pending}");
        let (status, _) = server
            .upload(&token, lost["id"].as_str().unwrap(), b"one")
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        server
            .upload(&token, pending["id"].as_str().unwrap(), b"one")
            .await;
        let (status, answer) = server.create_backup(&token, &mut a, b"two", &[]).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(
            error_of(&answer),
            ("too_soon", "wait at least 15 minutes between cloud backups")
        );
        // It says when it takes the next, so a device need not try before.
        let left = answer["error"]["retry_after_secs"].as_i64().unwrap();
        assert!((1..=15 * 60).contains(&left), "{left}");
        let (status, answer) = server.create_backup(&token, &mut b, b"two", &[]).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "another PC is not held up: {answer}"
        );
    }

    #[sqlx::test]
    async fn short_wait_reads_whole_minutes(db: PgPool) {
        // Rounded up, so a wait it names is never too short.
        for (interval_secs, words) in [(30, "1 minute"), (90, "2 minutes")] {
            let server = Server::with(db.clone(), |config| {
                config.min_backup_interval_secs = interval_secs;
            });
            let (anna, desk) = anna(&server).await;
            let mut pc = registered(&server, &anna, &desk.access, "pc-a").await;
            server.back_up(&anna, &desk.access, &mut pc, b"one").await;
            let (_, answer) = server
                .create_backup(&desk.access, &mut pc, b"two", &[])
                .await;
            let expected = format!("wait at least {words} between cloud backups");
            assert_eq!(error_of(&answer), ("too_soon", expected.as_str()));
            sqlx::query("DELETE FROM cloud_accounts")
                .execute(&db)
                .await
                .unwrap();
        }
    }

    #[sqlx::test]
    async fn dated_by_server_clock(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let pc = registered(&server, &anna, &token, "pc-a").await;
        // A time an app sends is not kept.
        let mut body = pc.backup(b"one", &[]);
        body["backup_created_at"] = json!("2001-01-01T00:00:00Z");
        let (status, created) = server
            .send(Method::POST, "/v2/backups", Some(&token), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let made: chrono::DateTime<chrono::Utc> =
            serde_json::from_value(created["backup_created_at"].clone()).unwrap();
        assert!(
            (chrono::Utc::now() - made).num_minutes().abs() < 1,
            "{made}"
        );
    }

    #[sqlx::test]
    async fn age_by_server_clock(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = registered(&server, &anna, &token, "pc-a").await;
        let (_, created) = server.create_backup(&token, &mut pc, b"one", &[]).await;
        assert_eq!(created["age_secs"], 0);
        let (_, uploaded) = server
            .upload(&token, created["id"].as_str().unwrap(), b"one")
            .await;
        assert_eq!(uploaded["age_secs"], 0);
        let age_and_wait = async |pc: &mut Pc| {
            let age = listed(&server, &token).await[0]["age_secs"].as_i64();
            let (_, answer) = server.create_backup(&token, pc, b"two", &[]).await;
            (age, answer["error"]["retry_after_secs"].as_i64())
        };

        // Ten minutes ago by the server's clock, whenever the app made it.
        sqlx::query("UPDATE cloud_backups SET uploaded_at = NOW() - INTERVAL '10 minutes'")
            .execute(&server.db)
            .await
            .unwrap();
        // A minute of room for a slow machine.
        let (age, wait) = age_and_wait(&mut pc).await;
        assert!(age.is_some_and(|age| (600..660).contains(&age)), "{age:?}");
        assert!(
            wait.is_some_and(|wait| (240..=300).contains(&wait)),
            "{wait:?}"
        );
        // Taken while the clock ran a day ahead, it holds up the next backup
        // no longer than the pause.
        sqlx::query("UPDATE cloud_backups SET uploaded_at = NOW() + INTERVAL '1 day'")
            .execute(&server.db)
            .await
            .unwrap();
        assert_eq!(age_and_wait(&mut pc).await, (Some(0), Some(15 * 60)));
    }

    #[sqlx::test]
    async fn clock_back_waits_one_pause(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = registered(&server, &anna, &token, "pc-a").await;
        server.back_up(&anna, &token, &mut pc, b"one").await;
        // Taken while the clock ran a day ahead, which then came back.
        sqlx::query("UPDATE cloud_backups SET uploaded_at = NOW() + INTERVAL '1 day'")
            .execute(&server.db)
            .await
            .unwrap();
        let (status, answer) = server.create_backup(&token, &mut pc, b"two", &[]).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(answer["error"]["retry_after_secs"], 15 * 60);

        // The pause passed since that try.
        sqlx::query("UPDATE cloud_backups SET uploaded_at = uploaded_at - INTERVAL '15 minutes'")
            .execute(&server.db)
            .await
            .unwrap();
        let (status, answer) = server.create_backup(&token, &mut pc, b"two", &[]).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    #[sqlx::test]
    async fn unfinished_ahead_goes_stale(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut a = registered(&server, &anna, &token, "pc-a").await;
        let mut b = registered(&server, &anna, &token, "pc-b").await;
        let image = "ab".repeat(32);
        let (status, _) = server.create_backup(&token, &mut a, b"one", &[image]).await;
        assert_eq!(status, StatusCode::CREATED);
        // An image no backup needs, both taken while the clock ran ahead.
        let account = server.account_id("anna").await;
        sqlx::query(
            "INSERT INTO cloud_blobs (account_id, id, storage_key, size_bytes)
             VALUES ($1, repeat('0', 64), 'left', 10)",
        )
        .bind(account)
        .execute(&server.db)
        .await
        .unwrap();
        for table in ["cloud_backups", "cloud_blobs"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET uploaded_at = NOW() + INTERVAL '1 day'"
            )))
            .execute(&server.db)
            .await
            .unwrap();
        }
        let (status, _) = server.create_backup(&token, &mut b, b"two", &[]).await;
        assert_eq!(status, StatusCode::CONFLICT, "still coming in");

        // Long enough since that try for both to go.
        for table in ["cloud_backups", "cloud_blobs"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET uploaded_at = uploaded_at - INTERVAL '2 hours'"
            )))
            .execute(&server.db)
            .await
            .unwrap();
        }
        let (status, answer) = server.create_backup(&token, &mut b, b"two", &[]).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        super::collect_unreferenced_blobs(&server.state, account)
            .await
            .unwrap();
        let images: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_blobs")
            .fetch_one(&server.db)
            .await
            .unwrap();
        assert_eq!(images, 0);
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
            .uri(format!("/v2/backups/{id}/content"))
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(CONTENT_LENGTH, 3)
            .body(body)
            .unwrap();
        let router = server.router();
        async move { router.oneshot(request).await.unwrap().status() }
    }

    #[sqlx::test]
    async fn broken_upload_spares_other_pcs(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut a = registered(&server, &anna, &token, "pc-a").await;
        let mut b = registered(&server, &anna, &token, "pc-b").await;
        let (_, lost) = server.create_backup(&token, &mut a, b"one", &[]).await;
        let body = Body::from_stream(stream::iter([
            Ok(Bytes::from_static(b"o")),
            Err(std::io::Error::other("the connection broke")),
        ]));
        let status = send_body(&server, &token, lost["id"].as_str().unwrap(), body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, answer) = server.create_backup(&token, &mut b, b"two", &[]).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    #[sqlx::test]
    async fn vanished_upload_spares_other_pcs(db: PgPool) {
        // The device's connection closes while the server waits for the body.
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut a = registered(&server, &anna, &token, "pc-a").await;
        let mut b = registered(&server, &anna, &token, "pc-b").await;
        let (_, lost) = server.create_backup(&token, &mut a, b"one", &[]).await;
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

        let (status, answer) = server.create_backup(&token, &mut b, b"two", &[]).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    #[sqlx::test]
    async fn unstarted_backup_goes_with_next(db: PgPool) {
        // Until its wait for content ran out, it holds other uploads up.
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut a = registered(&server, &anna, &token, "pc-a").await;
        let mut b = registered(&server, &anna, &token, "pc-b").await;
        let content = b"sealed backup bytes";
        let (status, _) = server.create_backup(&token, &mut a, content, &[]).await;
        assert_eq!(status, StatusCode::CREATED);
        // One that may still get its content holds the others up.
        let (status, _) = server.create_backup(&token, &mut b, content, &[]).await;
        assert_eq!(status, StatusCode::CONFLICT);

        sqlx::query("UPDATE cloud_backups SET uploaded_at = NOW() - make_interval(secs => $1)")
            .bind(UNSTARTED_UPLOAD_SECS as f64 + 1.0)
            .execute(&server.db)
            .await
            .unwrap();
        let (status, answer) = server.create_backup(&token, &mut b, content, &[]).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    #[sqlx::test]
    async fn oversized_backup_refused(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = registered(&server, &anna, &token, "pc-a").await;
        let content = vec![7_u8; 2000];
        let (_, created) = server.create_backup(&token, &mut pc, &content, &[]).await;
        let id = created["id"].as_str().unwrap();
        let (status, answer) = server.upload(&token, id, &content).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(listed(&server, &token).await, json!([]));
    }

    #[sqlx::test]
    async fn rotation_keeps_newest_per_pc(db: PgPool) {
        // The account keeps two complete backups at most.
        let server = Server::with(db, |config| {
            config.max_complete_backups_per_account = 2;
            config.min_backup_interval_secs = 0;
        });
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut a = server.pc(&anna, "pc-a").await;
        let mut b = server.pc(&anna, "pc-b").await;

        server.back_up(&anna, &token, &mut a, b"a1").await;
        let b1 = server.back_up(&anna, &token, &mut b, b"b1").await;
        server.back_up(&anna, &token, &mut a, b"a2").await;
        let a3 = server.back_up(&anna, &token, &mut a, b"a3").await;

        let list = listed(&server, &token).await;
        assert_eq!(ids(&list), [a3.as_str(), b1.as_str()]);
    }

    #[sqlx::test]
    async fn clock_set_back_keeps_newest(db: PgPool) {
        let server = Server::with(db, |config| {
            config.max_complete_backups_per_account = 2;
            config.min_backup_interval_secs = 0;
        });
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut a = server.pc(&anna, "pc-a").await;
        let mut b = server.pc(&anna, "pc-b").await;
        let a1 = server.back_up(&anna, &token, &mut a, b"a1").await;
        let b1 = server.back_up(&anna, &token, &mut b, b"b1").await;
        // The server took a1 while its clock ran a day ahead.
        sqlx::query(
            "UPDATE cloud_backups SET uploaded_at = NOW() + INTERVAL '1 day' WHERE id = $1",
        )
        .bind(Uuid::parse_str(&a1).unwrap())
        .execute(&server.db)
        .await
        .unwrap();
        let a2 = server.back_up(&anna, &token, &mut a, b"a2").await;

        super::rotate_account(&server.state, server.account_id("anna").await)
            .await
            .unwrap();
        let list = listed(&server, &token).await;
        assert_eq!(ids(&list), [a2.as_str(), b1.as_str()]);
    }

    #[sqlx::test]
    async fn incoming_artwork_costs_no_backup(db: PgPool) {
        let server = Server::with(db, |config| {
            config.min_backup_interval_secs = 0;
            config.max_account_bytes = 4 * IMAGE_BLOCK_BYTES;
            config.max_backup_bytes = 4 * IMAGE_BLOCK_BYTES;
        });
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = server.pc(&anna, "pc").await;
        let a1 = server.back_up(&anna, &token, &mut pc, &[1; 1000]).await;
        let a2 = server.back_up(&anna, &token, &mut pc, &[2; 1000]).await;
        // A phone's first backup sent its covers, which pass the storage
        // beside the PC's backups, and its content is still to come.
        let mut phone = registered(&server, &anna, &token, "phone").await;
        let covers: Vec<String> = (1..=4_u8).map(|n| format!("{n:02x}").repeat(32)).collect();
        let (status, created) = server
            .create_backup(&token, &mut phone, b"phone", &covers)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        for cover in &covers {
            let path = format!("/v2/blobs/{cover}");
            let (status, _) = server
                .raw(
                    Method::PUT,
                    &path,
                    Some(&token),
                    "application/octet-stream",
                    b"cover".to_vec(),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED);
        }

        // The hourly round.
        super::rotate_account(&server.state, server.account_id("anna").await)
            .await
            .unwrap();
        let list = listed(&server, &token).await;
        let pending = created["id"].as_str().unwrap();
        assert_eq!(ids(&list), [pending, a2.as_str(), a1.as_str()]);
    }

    #[sqlx::test]
    async fn kept_row_keeps_file(db: PgPool) {
        let server = Server::with(db, |config| {
            config.max_complete_backups_per_account = 1;
            config.min_backup_interval_secs = 0;
        });
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = server.pc(&anna, "pc-a").await;
        let a1 = server.back_up(&anna, &token, &mut pc, b"a1").await;
        // Rotation then fails to remove the older backup's row.
        refuse_deletes(&server.db, "cloud_backups").await;
        server.back_up(&anna, &token, &mut pc, b"a2").await;

        let download = format!("/v2/backups/{a1}/download");
        let (status, downloaded) = server
            .raw(Method::GET, &download, Some(&token), "", Vec::new())
            .await;
        assert_eq!((status, downloaded), (StatusCode::OK, b"a1".to_vec()));
    }

    #[sqlx::test]
    async fn frequent_pc_thinned_first(db: PgPool) {
        let server = Server::with(db, |config| {
            config.max_complete_backups_per_account = 4;
            config.min_backup_interval_secs = 0;
        });
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = server.pc(&anna, "pc").await;
        let mut phone = server.pc(&anna, "phone").await;
        let a1 = server.back_up(&anna, &token, &mut pc, b"a1").await;
        let a2 = server.back_up(&anna, &token, &mut pc, b"a2").await;
        let mut phones = Vec::new();
        for n in 1..=4 {
            let content = format!("p{n}");
            phones.push(
                server
                    .back_up(&anna, &token, &mut phone, content.as_bytes())
                    .await,
            );
        }
        let list = listed(&server, &token).await;
        assert_eq!(
            ids(&list),
            [&phones[3], &phones[2], &a2, &a1].map(String::as_str)
        );
    }

    #[sqlx::test]
    async fn large_old_backup_goes_first(db: PgPool) {
        // Before the oldest small backups or those of the device with the most.
        let server = Server::with(db, |config| {
            config.min_backup_interval_secs = 0;
            config.max_account_bytes = 4096;
        });
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = server.pc(&anna, "pc").await;
        let mut phone = server.pc(&anna, "phone").await;
        // Seven small backups of the phone, then two large ones of the pc,
        // pass the 4096 bytes of storage.
        let mut kept = Vec::new();
        for n in 1..=7 {
            kept.insert(
                0,
                server.back_up(&anna, &token, &mut phone, &[n; 300]).await,
            );
        }
        server.back_up(&anna, &token, &mut pc, &[8; 1000]).await;
        kept.insert(0, server.back_up(&anna, &token, &mut pc, &[9; 1000]).await);
        // The older large one of the pc goes, not the oldest backups, the
        // small ones of the phone, nor those of the device with the most.
        let list = listed(&server, &token).await;
        assert_eq!(
            ids(&list),
            kept.iter().map(String::as_str).collect::<Vec<_>>()
        );
    }

    #[sqlx::test]
    async fn backup_without_room_is_refused(db: PgPool) {
        // No room is left beside the newest backup of every PC.
        let server = Server::with(db, |config| {
            config.min_backup_interval_secs = 0;
            config.max_account_bytes = 4096;
        });
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        // Four PCs of 1000 bytes each fill most of the 4096 bytes of storage.
        let mut newest = Vec::new();
        let mut pcs = Vec::new();
        for (n, name) in (1_u8..).zip(["pc-a", "pc-b", "pc-c", "pc-d"]) {
            let mut pc = server.pc(&anna, name).await;
            newest.insert(0, server.back_up(&anna, &token, &mut pc, &[n; 1000]).await);
            pcs.push(pc);
        }

        // A fifth PC does not fit beside them, and they all stay.
        let mut fifth = registered(&server, &anna, &token, "pc-e").await;
        let (_, created) = server
            .create_backup(&token, &mut fifth, &[5; 1000], &[])
            .await;
        let id = created["id"].as_str().unwrap();
        let (status, answer) = server.upload(&token, id, &[5; 1000]).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
        let (code, message) = error_of(&answer);
        assert_eq!(code, "storage_full");
        // Older backups take no room it needs, so the words name what does.
        assert!(message.contains("a PC you no longer use"), "{message}");
        assert_eq!(ids(&listed(&server, &token).await), newest);

        // A PC that has a backup there makes room with its own older one.
        let again = server.back_up(&anna, &token, &mut pcs[0], &[6; 1000]).await;
        newest.pop();
        newest.insert(0, again);
        assert_eq!(ids(&listed(&server, &token).await), newest);
    }

    #[sqlx::test]
    async fn lone_backup_too_large_says_so(db: PgPool) {
        // No other PC takes room, so the words blame none.
        let server = Server::with(db, |config| {
            config.max_account_bytes = 4096;
            config.max_backup_bytes = 8192;
        });
        let (anna, desk) = anna(&server).await;
        let mut pc = registered(&server, &anna, &desk.access, "pc-a").await;
        let (_, created) = server
            .create_backup(&desk.access, &mut pc, &[1; 5000], &[])
            .await;
        let id = created["id"].as_str().unwrap();
        let (status, answer) = server.upload(&desk.access, id, &[1; 5000]).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
        assert_eq!(
            error_of(&answer),
            (
                "storage_full",
                "this backup with its artwork is larger than this account's 4 KiB of cloud \
                 storage. Ask whoever runs the server for more space."
            )
        );
    }

    #[sqlx::test]
    async fn failed_fit_deletes_nothing(db: PgPool) {
        let server = Server::with(db, |config| {
            config.max_complete_backups_per_account = 2;
            config.min_backup_interval_secs = 0;
        });
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut a = server.pc(&anna, "pc-a").await;
        let mut b = server.pc(&anna, "pc-b").await;
        let a1 = server.back_up(&anna, &token, &mut a, b"a1").await;
        let b1 = server.back_up(&anna, &token, &mut b, b"b1").await;
        let (_, created) = server.create_backup(&token, &mut a, b"a2!", &[]).await;
        let (body, read, go) = held_body(b"a2!");
        let id = created["id"].as_str().unwrap();
        let upload = tokio::spawn(send_body(&server, &token, id, body));
        read.await.unwrap();
        // A size no upload makes, after the upload saw its room, so that the
        // sum of the fit check alone passes BIGINT and fails.
        sqlx::query("UPDATE cloud_backups SET size_bytes = $1 WHERE id = $2::uuid")
            .bind(i64::MAX - 1)
            .bind(&b1)
            .execute(&server.db)
            .await
            .unwrap();
        go.send(()).unwrap();

        assert_eq!(upload.await.unwrap(), StatusCode::INTERNAL_SERVER_ERROR);
        let list = listed(&server, &token).await;
        assert_eq!(ids(&list), [b1.as_str(), a1.as_str()]);
    }

    /// A backup of the account `username` in `status` that names no PC, as
    /// an app of 0.7 could leave one.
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
    async fn unnamed_backup_never_stops_rotation(db: PgPool) {
        // A stored backup whose metadata names no source device.
        let server = Server::with(db, |config| {
            config.max_complete_backups_per_account = 1;
            config.min_backup_interval_secs = 0;
        });
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = registered(&server, &anna, &token, "pc-a").await;
        stored_backup(&server, "anna", "complete").await;

        server.back_up(&anna, &token, &mut pc, b"a1").await;
        let a2 = server.back_up(&anna, &token, &mut pc, b"a2").await;
        assert_eq!(ids(&listed(&server, &token).await), [a2.as_str()]);
    }

    #[sqlx::test]
    async fn pc_cap_blocks_new_pcs(db: PgPool) {
        // As many PCs as an account may hold, until one's backups are deleted.
        let server = Server::with(db, |config| config.min_backup_interval_secs = 0);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        // All PCs but the last come in by SQL, as their requests would only
        // take time.
        sqlx::query(
            "WITH pcs AS (
                 SELECT a.id AS account_id, encode(sha256(convert_to('pc-' || n, 'UTF8')), 'hex') AS pc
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
        let mut last = server
            .pc(&anna, &format!("pc-{MAX_DEVICES_PER_ACCOUNT}"))
            .await;
        server.back_up(&anna, &token, &mut last, b"last").await;
        let mut new = registered(&server, &anna, &token, "pc-new").await;
        let (status, answer) = server.create_backup(&token, &mut new, b"new", &[]).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");

        // PCs the account backs up go on.
        let mut first = server.pc(&anna, "pc-1").await;
        server.back_up(&anna, &token, &mut first, b"again").await;

        sqlx::query("DELETE FROM cloud_backups WHERE metadata_json->>'source_device_id' = encode(sha256(convert_to('pc-2', 'UTF8')), 'hex')")
            .execute(&server.db)
            .await
            .unwrap();
        server.back_up(&anna, &token, &mut new, b"new").await;
    }

    #[sqlx::test]
    async fn metadata_comes_back_as_long(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let pc = registered(&server, &anna, &token, "pc-a").await;
        // Numbers and characters JSONB writes in other forms, and numbers it
        // gives back with all their digits, as a list then writes them.
        let sent = json!({
            "source_device_id": tag("pc-a"),
            "large": 1e300, "small": 5e-324, "inexact": 0.1 + 0.2,
            "count": u64::MAX, "below": i64::MIN, "text": "\u{1f}\u{e9}\u{1F3AE}",
            "whole": 1e16, "wider": 1e19, "negative": -1e18,
        });
        let mut back = sent.clone();
        back["whole"] = json!(10_000_000_000_000_000_u64);
        back["wider"] = json!(10_000_000_000_000_000_000_u64);
        back["negative"] = json!(-1_000_000_000_000_000_000_i64);
        let room = MAX_BACKUP_METADATA_BYTES
            - serde_json::to_vec(&back).unwrap().len()
            - r#","summary":"""#.len();
        let with_summary = |chars: usize| {
            let mut body = pc.backup(b"one", &[]);
            body["metadata_json"] = sent.clone();
            body["metadata_json"]["summary"] = json!("a".repeat(chars));
            body
        };

        // Within the cap as it came, past it as a list writes it.
        let (status, refused) = server
            .send(
                Method::POST,
                "/v2/backups",
                Some(&token),
                Some(with_summary(room + 1)),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(error_of(&refused).1, super::METADATA_TOO_LARGE);
        let (status, created) = server
            .send(
                Method::POST,
                "/v2/backups",
                Some(&token),
                Some(with_summary(room)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");

        let list = listed(&server, &token).await;
        let written = serde_json::to_vec(&list[0]["metadata_json"]).unwrap();
        assert_eq!(written.len(), MAX_BACKUP_METADATA_BYTES);
    }

    #[sqlx::test]
    async fn full_account_waits(db: PgPool) {
        let server = Server::with(db, |config| config.min_backup_interval_secs = 0);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = registered(&server, &anna, &token, "pc-a").await;
        // As many backups as a rotation that keeps failing leaves, by SQL.
        sqlx::query(
            "INSERT INTO cloud_backups (account_id, storage_key, checksum, size_bytes,
                 backup_created_at, status)
             SELECT a.id, a.id::text || '/' || n || '.vaultime.enc', repeat('a', 64), 0, NOW(),
                 'complete'
             FROM cloud_accounts a, generate_series(1, $1) AS n",
        )
        .bind(MAX_LISTED_BACKUPS)
        .execute(&server.db)
        .await
        .unwrap();

        let (status, answer) = server.create_backup(&token, &mut pc, b"one", &[]).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(error_of(&answer).0, "too_soon");
        assert_eq!(
            answer["error"]["retry_after_secs"],
            json!(MAINTENANCE_INTERVAL_SECS)
        );
        sqlx::query("DELETE FROM cloud_backups WHERE storage_key LIKE '%/1.vaultime.enc'")
            .execute(&server.db)
            .await
            .unwrap();
        let (status, answer) = server.create_backup(&token, &mut pc, b"one", &[]).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    #[sqlx::test]
    async fn other_account_cannot_reach_backup(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let owner = desk.access;
        let other = server.sign_up_device(&NewAccount::new("ben")).await.access;
        let mut pc = server.pc(&anna, "pc-a").await;
        let id = server.back_up(&anna, &owner, &mut pc, b"mine").await;
        let path = format!("/v2/backups/{id}");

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
        assert_eq!(listed(&server, &other).await, json!([]));
        let (status, _) = server.send(Method::GET, &path, Some(&owner), None).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[sqlx::test]
    async fn unfinished_backup_goes_meanwhile(db: PgPool) {
        let server = Server::new(db);
        let (anna, pc) = anna(&server).await;
        let pending = stored_backup(&server, "anna", "pending").await;
        let complete = stored_backup(&server, "anna", "complete").await;
        let account = server.account_id("anna").await;

        // As an image of another backup comes in.
        let _upload = server.state.limits.uploads.try_lock(account).unwrap();
        for id in [pending, complete] {
            let path = format!("/v2/backups/{id}");
            let (status, answer) = server.delete_signed(&anna, &pc.access, &path).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        }
    }

    #[sqlx::test]
    async fn deleted_upload_leaves_nothing(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = anna(&server).await;
        let token = desk.access;
        let mut pc = registered(&server, &anna, &token, "pc-a").await;
        let (_, created) = server.create_backup(&token, &mut pc, b"one", &[]).await;
        let id = created["id"].as_str().unwrap();
        let (body, read, go) = held_body(b"one");
        let upload = tokio::spawn(send_body(&server, &token, id, body));
        read.await.unwrap();

        let path = format!("/v2/backups/{id}");
        let (status, answer) = server.delete_signed(&anna, &token, &path).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        go.send(()).unwrap();
        assert_eq!(upload.await.unwrap(), StatusCode::NOT_FOUND);
        let account = server.account_id("anna").await.to_string();
        let folder = server.state.config.backup_root.join(account);
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
    }

    #[sqlx::test]
    async fn delete_needs_account_signature(db: PgPool) {
        // A device reads backups with its token, and sessions of 0.7 keep to theirs.
        let server = Server::new(db);
        let (anna, pc) = anna(&server).await;
        let backup = stored_backup(&server, "anna", "complete").await;
        assert_eq!(ids(&listed(&server, &pc.access).await), [backup.as_str()]);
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
        assert_eq!(listed(&server, &pc.access).await, json!([]));

        // Sessions of 0.7 and of 0.8 each keep to their own routes.
        let old = server.old_account("old@example.com").await;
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
