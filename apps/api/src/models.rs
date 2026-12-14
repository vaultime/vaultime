// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::FromRow;
use uuid::Uuid;

use crate::keys::KdfSettings;

#[derive(Debug, Deserialize)]
pub struct KdfSettingsRequest {
    pub username: String,
}

/// A new account from 0.8 on, with the keys its app made and its first device.
#[derive(Debug, Deserialize)]
pub struct NewAccountRequest {
    pub username: String,
    pub signup_code: Option<String>,
    #[serde(flatten)]
    pub keys: AccountKeysRequest,
}

/// The keys an app of 0.8 made for an account, and its first device.
#[derive(Debug, Deserialize)]
pub struct AccountKeysRequest {
    pub kdf: KdfSettings,
    pub login_key: String,
    pub recovery_login_key: String,
    pub password_wrap: String,
    pub recovery_wrap: String,
    pub key_id: String,
    pub signing_key: String,
    pub device: RegisterDeviceRequest,
}

/// The move of an account of 0.7: the keys its app made and the password it
/// signed in with on 0.7, which the server checks against the hash it kept.
#[derive(Debug, Deserialize)]
pub struct UpgradeRequest {
    #[serde(flatten)]
    pub keys: AccountKeysRequest,
    pub old_password: String,
}

/// A sign-in of an account from 0.8 on.
#[derive(Debug, Deserialize)]
pub struct LoginKeyRequest {
    pub username: String,
    pub login_key: String,
}

/// What a right login key gets: the wrapped account key, which only the
/// app opens, and a challenge to sign the device's registration with.
#[derive(Debug, Serialize)]
pub struct SignInResponse {
    pub account_id: Uuid,
    pub challenge: String,
    pub password_wrap: String,
    pub key_id: String,
}

/// A sign-in with the recovery key, when the password is forgotten.
#[derive(Debug, Deserialize)]
pub struct RecoverRequest {
    pub username: String,
    pub recovery_login_key: String,
}

/// What a right recovery login key gets: the account key wrapped by the
/// recovery key and a challenge that may only set a new password.
#[derive(Debug, Serialize)]
pub struct RecoveryResponse {
    pub account_id: Uuid,
    pub challenge: String,
    pub recovery_wrap: String,
    pub key_id: String,
}

/// A new password: how it is stretched, its login key and the account key
/// it wraps.
#[derive(Debug, Deserialize)]
pub struct NewPasswordRequest {
    pub kdf: KdfSettings,
    pub login_key: String,
    pub password_wrap: String,
    /// Ends every other session of the account.
    pub sign_out_others: bool,
}

/// What a change of keys from a signed-in device proves: that its player
/// knows the current password, and that the new wraps hold the account's
/// key.
#[derive(Debug, Deserialize)]
pub struct KeyChangeProof {
    pub current_login_key: String,
    pub key_id: String,
}

/// A new password from a signed-in device.
#[derive(Debug, Deserialize)]
pub struct DeviceNewPasswordRequest {
    #[serde(flatten)]
    pub password: NewPasswordRequest,
    #[serde(flatten)]
    pub proof: KeyChangeProof,
}

/// A new recovery key for the account.
#[derive(Debug, Deserialize)]
pub struct NewRecoveryKeyRequest {
    pub recovery_login_key: String,
    pub recovery_wrap: String,
    #[serde(flatten)]
    pub proof: KeyChangeProof,
}

/// A challenge for the account's signing key to sign.
#[derive(Debug, Serialize)]
pub struct ChallengeResponse {
    pub challenge: String,
    /// The request ids the server replays, as the health check names them,
    /// so a device learns it again before each change it signs.
    pub replay: u32,
}

/// New tokens of a session that belongs to a device.
#[derive(Debug, Serialize)]
pub struct TokensResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: DateTime<Utc>,
    pub refresh_expires_at: DateTime<Utc>,
}

/// A session that belongs to one device.
#[derive(Debug, Serialize)]
pub struct SessionResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: DateTime<Utc>,
    pub refresh_expires_at: DateTime<Utc>,
    pub account: AccountResponse,
    pub device: DeviceResponse,
}

/// A link a PC opens, named by the hash of the token its QR code holds.
#[derive(Debug, Deserialize)]
pub struct OpenLinkRequest {
    pub id: String,
}

#[derive(Debug, Serialize)]
pub struct LinkOpenedResponse {
    pub expires_at: DateTime<Utc>,
}

/// How far a link got, and the sealed request of the phone that joined.
#[derive(Debug, Serialize, FromRow)]
pub struct LinkResponse {
    pub state: String,
    pub request: Option<String>,
    pub expires_at: DateTime<Utc>,
}

/// The PC lets the phone in: the device row the phone gets, the hash of
/// the secret it claims with and the grant sealed to it.
#[derive(Debug, Deserialize)]
pub struct ApproveLinkRequest {
    pub device: RegisterDeviceRequest,
    pub claim_hash: String,
    pub grant: String,
}

#[derive(Debug, Deserialize)]
pub struct JoinLinkRequest {
    pub token: String,
    pub request: String,
}

#[derive(Debug, Deserialize)]
pub struct ClaimLinkRequest {
    pub token: String,
    pub claim: String,
}

#[derive(Debug, Serialize)]
pub struct LinkStateResponse {
    pub state: String,
}

#[derive(Debug, Serialize)]
pub struct LinkClaimedResponse {
    pub session: SessionResponse,
    pub grant: String,
}

#[derive(Debug, Serialize)]
pub struct AccountResponse {
    pub id: Uuid,
    pub username: String,
}

#[derive(Debug, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

#[derive(Debug, Deserialize)]
pub struct LogoutRequest {
    pub refresh_token: String,
}

#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: DateTime<Utc>,
    pub refresh_expires_at: DateTime<Utc>,
    pub user: AuthUserResponse,
}

#[derive(Debug, Serialize)]
pub struct AuthUserResponse {
    pub id: Uuid,
    pub email: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct RegisterDeviceRequest {
    pub client_device_id: String,
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
    /// The PC's name sealed with the backup key, as hex. Apps before 0.7
    /// send none.
    #[serde(default)]
    pub sealed_name: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct DeviceResponse {
    pub id: Uuid,
    pub client_device_id: String,
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
    pub sealed_name: Option<String>,
    pub registered_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct LedgerKeysResponse {
    pub ledger_device_id: String,
    pub public_keys: Vec<String>,
}

/// The key of a sync folder, sealed with the account's key.
#[derive(Debug, Deserialize)]
pub struct FolderKeyRequest {
    pub generation: u32,
    /// Tells keys apart without telling anything about them.
    pub key_check: String,
    pub sealed_key: String,
    /// The check of another key of the same generation whose copy this one
    /// replaces, as after two devices changed the key at once and one took
    /// the other's.
    #[serde(default)]
    pub replaces: Option<String>,
}

/// The key whose copy a removal of a sync folder's key expects.
#[derive(Debug, Deserialize)]
pub struct FolderKeyRemoval {
    pub key_check: String,
}

#[derive(Debug, Serialize, FromRow)]
pub struct FolderKeyResponse {
    pub folder_id: String,
    pub generation: i64,
    pub key_check: String,
    pub sealed_key: String,
    pub changed_at: DateTime<Utc>,
}

/// A new backup. When the app made it goes sealed in its metadata, so the
/// server keeps the time it took the backup as its time of creation.
#[derive(Debug, Deserialize)]
pub struct CreateBackupRequest {
    pub label: Option<String>,
    pub checksum: String,
    pub metadata_json: Option<Value>,
    #[serde(default)]
    pub blob_ids: Vec<String>,
}

/// A backup and how it moves its PC's ledger, which the server does
/// together with it.
#[derive(Debug, Deserialize)]
pub struct CreateDeviceBackupRequest {
    #[serde(flatten)]
    pub backup: CreateBackupRequest,
    #[serde(flatten)]
    pub ledger: LedgerMoveRequest,
}

/// How a backup brings its PC's ledger from the entry the server holds,
/// `base`, to `head`, signed by the key that writes it.
#[derive(Debug, Deserialize)]
pub struct LedgerMoveRequest {
    pub ledger_device_id: String,
    pub writer_key: String,
    pub base_sequence: Option<i64>,
    pub base_hash: Option<String>,
    pub head_sequence: i64,
    pub head_hash: String,
    pub writer_signature: String,
    /// The current writer key's consent to `writer_key` taking over, as when
    /// a restore gave the PC a new key.
    pub handover_signature: Option<String>,
}

/// The account moves a PC to `writer_key`, whose next backup continues from
/// `head`.
#[derive(Debug, Deserialize)]
pub struct MoveWriterRequest {
    pub ledger_device_id: String,
    pub writer_key: String,
    pub head_sequence: i64,
    pub head_hash: String,
    /// The PC's other keys, which signed its ledger before or which it took
    /// over, so readers count the play they signed too.
    #[serde(default)]
    pub other_keys: Vec<String>,
}

/// The key that writes a PC's ledger and the newest entry it brought.
#[derive(Debug, Serialize, FromRow)]
pub struct WriterResponse {
    pub ledger_device_id: String,
    pub writer_key: String,
    pub head_sequence: i64,
    pub head_hash: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct StorageResponse {
    pub backup_bytes: i64,
    /// Each image counted as `IMAGE_BLOCK_BYTES` at least, as it fills the
    /// storage.
    pub artwork_bytes: i64,
    pub limit_bytes: i64,
    /// For how many seconds of the server's clock its hourly cleanup of the
    /// account has failed, rotating out old backups, removing unused artwork
    /// and the files the server left behind, or null while it succeeds.
    pub cleanup_failing_secs: Option<i64>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct BackupRecordResponse {
    pub id: Uuid,
    pub label: Option<String>,
    pub storage_key: String,
    pub checksum: String,
    pub size_bytes: i64,
    pub backup_created_at: DateTime<Utc>,
    pub uploaded_at: DateTime<Utc>,
    /// Seconds since `uploaded_at` by the server's clock, never below 0, so
    /// a device judges whether a backup is due without its own clock.
    pub age_secs: i64,
    pub status: String,
    pub client_device_id: Option<String>,
    pub metadata_json: Option<Value>,
    /// Where the backup brought its PC's ledger, from 0.8 on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writer_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_sequence: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_hash: Option<String>,
}

/// A new backup and the artwork it names that the account lacks, which
/// its device uploads before the content.
#[derive(Debug, Serialize)]
pub struct CreatedBackupResponse {
    #[serde(flatten)]
    pub backup: BackupRecordResponse,
    pub missing_blob_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
    pub service: &'static str,
    pub signups_open: bool,
    pub signup_code_required: bool,
    pub sign_in: u32,
    /// The request ids the server takes and answers a resend of from what
    /// it stored, see `REPLAY_VERSION`.
    pub replay: u32,
    /// The server's version, from 0.8 on, for its operator and for apps
    /// that need a newer server.
    pub version: &'static str,
}

#[derive(Debug, FromRow)]
pub struct RefreshTokenAccountRow {
    pub id: Uuid,
    pub family_id: Uuid,
    pub revoked_at: Option<DateTime<Utc>>,
    pub replaced_at: Option<DateTime<Utc>>,
    pub account_id: Uuid,
    pub username: String,
    pub access_state: String,
    pub device_id: Option<Uuid>,
    pub strict_renewal: bool,
}

#[derive(Debug, Serialize)]
pub struct LogoutResponse {
    pub success: bool,
}
