// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

mod account_deletion;
mod accounts;
mod auth;
mod backups;
mod blobs;
mod devices;
mod folder_keys;
mod ledger_keys;
mod links;
mod maintenance;
mod recovery;
mod tags;
mod writers;

pub use account_deletion::spawn_sweep;
pub(crate) use backups::created_again;
pub(crate) use links::link_id;
pub use maintenance::spawn_maintenance;

use axum::extract::DefaultBodyLimit;
use axum::handler::Handler;
use axum::middleware::from_fn_with_state;
use axum::routing::{any, delete, get, post, put};
use axum::{Json, Router, extract::State};
use tower_http::trace::TraceLayer;

use crate::AppState;
use crate::auth::{AuthenticatedAccount, DeviceSession};
use crate::constants::{
    MAX_BACKUP_REQUEST_BYTES, MAX_OLD_APP_REQUEST_BYTES, MAX_PUBLIC_REQUEST_BYTES,
    MAX_REQUEST_BYTES, REPLAY_VERSION, SIGN_IN_VERSION,
};
use crate::error::AppError;
use crate::limits;
use crate::models::HealthResponse;
use crate::replay::{self, Scope};
use crate::requests::body_limit;

/// The route that renews a device's sign-in.
pub const RENEWAL_PATH: &str = "/v2/auth/refresh";
/// The route that renews a session of 0.7.
const OLD_RENEWAL_PATH: &str = "/v1/auth/refresh";
/// The routes of renewals, whose places follow their refresh token
/// (`limits::places`).
pub const RENEWAL_PATHS: [&str; 2] = [RENEWAL_PATH, OLD_RENEWAL_PATH];

// No CORS headers: only the app calls the server, from its core, so no web
// page can make the browsers of its visitors sign in or sign up. Each body
// has its limits by the most its route takes, see `body_limit`. Each
// request first takes its places among those in flight, see
// `limits::places`. A change an app may send again takes a request id,
// claimed before the route's own checks, see `replay.rs`.
pub(crate) fn router(state: AppState) -> Router {
    let device = || from_fn_with_state((state.clone(), Scope::Device), replay::claimed);
    let ending = || from_fn_with_state((state.clone(), Scope::Ending), replay::claimed);
    let old_account = || from_fn_with_state((state.clone(), Scope::OldAccount), replay::claimed);
    let link = || from_fn_with_state((state.clone(), Scope::Link), replay::claimed);
    let route = || from_fn_with_state((state.clone(), Scope::Route), replay::claimed);
    let family = || from_fn_with_state((state.clone(), Scope::Family), replay::claimed);
    // The routes that take no session, which anyone may call. A device's
    // sign-in and a recovered password are signed with the account's key,
    // which the server checks only once their body came.
    let public = Router::new()
        .route("/healthz", get(health))
        // What an app of 0.8 reads of an account of 0.7 before it moves it.
        .route(OLD_RENEWAL_PATH, post(auth::refresh))
        .route("/v1/auth/logout", post(auth::logout))
        .route("/v2/auth/params", post(accounts::kdf_settings))
        .route("/v2/auth/signup", post(accounts::sign_up.layer(route())))
        .route("/v2/auth/login", post(accounts::login))
        .route(RENEWAL_PATH, post(accounts::refresh.layer(family())))
        .route("/v2/auth/logout", post(auth::logout))
        .route(
            "/v2/devices/register",
            post(accounts::register_device.layer(route())),
        )
        .route("/v2/auth/recover", post(recovery::recover))
        .route(
            "/v2/auth/recover/password",
            post(recovery::recovered_password.layer(route())),
        )
        .route("/v2/links/join", post(links::join))
        .route("/v2/links/claim", post(links::claim.layer(link())))
        .route_layer(body_limit(MAX_PUBLIC_REQUEST_BYTES));
    Router::new()
        .route(
            "/v2/account",
            delete(account_deletion::delete_account.layer(ending())),
        )
        .route("/v2/account/challenge", get(recovery::challenge))
        .route(
            "/v2/account/password",
            post(recovery::new_password.layer(device())),
        )
        .route(
            "/v2/account/recovery",
            post(recovery::new_recovery_key.layer(device())),
        )
        .route("/v2/links", post(links::open.layer(device())))
        .route("/v2/links/{id}", get(links::state).delete(links::end))
        .route(
            "/v2/links/{id}/approve",
            post(links::approve.layer(device())),
        )
        .route("/v2/devices", get(devices::list_for_device))
        .route(
            "/v2/devices/current",
            post(devices::describe_current.layer(device())),
        )
        .route(
            "/v2/devices/{device_id}",
            delete(devices::remove_signed.layer(ending())),
        )
        .route("/v2/ledger-keys", get(ledger_keys::list))
        .route(
            "/v2/folder-keys/{folder}",
            get(folder_keys::get)
                .put(folder_keys::put.layer(device()))
                .delete(folder_keys::delete.layer(device())),
        )
        .route(
            "/v2/writers",
            get(writers::list).post(writers::move_writer.layer(device())),
        )
        .route("/v2/tags", post(tags::move_to_tags.layer(device())))
        .route(
            "/v2/backups/{backup_id}",
            get(backups::get_backup).delete(backups::delete_signed_backup.layer(device())),
        )
        .route(
            "/v2/backups/{backup_id}/download",
            get(backups::download_backup),
        )
        .route("/v2/blobs", get(blobs::list_blobs))
        .route("/v2/blobs/{blob_id}", get(blobs::download_blob))
        .route("/v2/storage", get(blobs::storage))
        .route_layer(body_limit(MAX_REQUEST_BYTES))
        .route(
            "/v1/backups",
            get(backups::list_backups::<AuthenticatedAccount>)
                .fallback(dropped)
                .layer(body_limit(MAX_OLD_APP_REQUEST_BYTES)),
        )
        .route(
            "/v1/{*rest}",
            any(dropped).layer(body_limit(MAX_OLD_APP_REQUEST_BYTES)),
        )
        .route(
            "/v2/auth/upgrade",
            post(accounts::upgrade.layer(old_account()))
                .route_layer(body_limit(MAX_OLD_APP_REQUEST_BYTES)),
        )
        .route(
            "/v2/backups",
            get(backups::list_backups::<DeviceSession>)
                .post(backups::create_device_backup.layer(device()))
                .route_layer(body_limit(MAX_BACKUP_REQUEST_BYTES)),
        )
        // Uploads pace the bodies they stream, see `requests::paced_body`.
        .route(
            "/v2/backups/{backup_id}/content",
            put(backups::upload_backup_content),
        )
        .route("/v2/blobs/{blob_id}", put(blobs::upload_blob))
        .merge(public)
        // Before any route, so its places bound the claim of an id too.
        .layer(from_fn_with_state(state.clone(), limits::places))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Answers a route of 0.7 that this server no longer takes, so an app of
/// 0.7 says what to do instead of failing without a word.
async fn dropped() -> AppError {
    AppError::gone(
        "this server takes accounts and backups only from Vaultime 0.8 or later. Update Vaultime.",
    )
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    // A database that does not answer says nothing about the cap, and a
    // sign-up checks it again anyway.
    let below_cap = state.config.open_signups
        && auth::below_account_cap(&state.db, state.config.max_accounts)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(error = %error, "could not count the accounts");
                true
            });
    Json(HealthResponse {
        status: "ok",
        service: "vaultime-api",
        signups_open: below_cap,
        signup_code_required: state.config.signup_code_digest.is_some(),
        sign_in: SIGN_IN_VERSION,
        replay: REPLAY_VERSION,
        version: env!("CARGO_PKG_VERSION"),
    })
}

#[cfg(test)]
mod tests {
    use std::future::pending;
    use std::net::SocketAddr;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;
    use crate::config::Config;
    use crate::connections::PlainListener;
    use crate::constants::{ANONYMOUS_SHARE, AUTH_REQUESTS_PER_WINDOW_PER_CLIENT};
    use crate::requests::{Deadlines, serve};

    /// How long a test waits for an answer that comes at once.
    const ANSWER_WAIT: Duration = Duration::from_secs(5);

    /// Serves the routes with `config` behind a proxy, as the tests' one
    /// lists this machine as a proxy.
    async fn serve_with(config: Config) -> SocketAddr {
        serve_under(config, Deadlines::proxied()).await
    }

    /// The same under `deadlines`.
    async fn serve_under(config: Config, deadlines: Deadlines) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let proxies = config.trusted_proxies.clone();
        let app = router(AppState::for_tests(config));
        let listener = PlainListener::new(listener, proxies);
        tokio::spawn(serve(listener, app, deadlines, pending()));
        address
    }

    /// The head of a JSON request to `path` with a body of `bytes`.
    fn head(path: &str, bytes: usize) -> String {
        format!(
            "POST {path} HTTP/1.1\r\nhost: localhost\r\ncontent-type: application/json\r\n\
             content-length: {bytes}\r\n\r\n"
        )
    }

    #[test]
    fn public_bodies_fit() {
        use crate::constants::{
            DEVICE_TAG_HEX_CHARS, KDF_SALT_BYTES, KEY_ID_BYTES, LINK_SECRET_HEX_CHARS,
            LOGIN_KEY_BYTES, MAX_DEVICE_FIELD_CHARS, MAX_LINK_REQUEST_HEX_CHARS,
            MAX_SEALED_NAME_CHARS, MAX_SIGNUP_CODE_BYTES, MAX_WRAP_HEX_CHARS,
            SIGN_IN_NAME_MAX_CHARS, USERNAME_MAX_CHARS,
        };
        use crate::models::{JoinLinkRequest, LoginKeyRequest, NewAccountRequest};

        // Four bytes in UTF-8, the most a character takes as the app sends it.
        let wide = |chars: usize| "\u{1F3AE}".repeat(chars);
        let hex = |chars: usize| "a".repeat(chars);
        let sign_up = serde_json::json!({
            "username": hex(USERNAME_MAX_CHARS),
            "signup_code": wide(MAX_SIGNUP_CODE_BYTES / 4),
            "kdf": {
                "salt": hex(2 * KDF_SALT_BYTES),
                "memory_kib": i32::MAX, "passes": i32::MAX, "lanes": i32::MAX,
            },
            "login_key": hex(2 * LOGIN_KEY_BYTES),
            "recovery_login_key": hex(2 * LOGIN_KEY_BYTES),
            "password_wrap": hex(MAX_WRAP_HEX_CHARS),
            "recovery_wrap": hex(MAX_WRAP_HEX_CHARS),
            "key_id": hex(2 * KEY_ID_BYTES),
            "signing_key": hex(64),
            "device": {
                "client_device_id": hex(DEVICE_TAG_HEX_CHARS),
                "device_name": wide(MAX_DEVICE_FIELD_CHARS),
                "platform": wide(MAX_DEVICE_FIELD_CHARS),
                "app_version": wide(MAX_DEVICE_FIELD_CHARS),
                "sealed_name": hex(MAX_SEALED_NAME_CHARS),
            },
        });
        let join = serde_json::json!({
            "token": hex(LINK_SECRET_HEX_CHARS),
            "request": hex(MAX_LINK_REQUEST_HEX_CHARS),
        });
        let login = serde_json::json!({
            "username": wide(SIGN_IN_NAME_MAX_CHARS),
            "login_key": hex(2 * LOGIN_KEY_BYTES),
        });
        for body in [&sign_up, &join, &login] {
            let bytes = serde_json::to_vec(body).unwrap().len();
            assert!(bytes <= MAX_PUBLIC_REQUEST_BYTES, "{bytes} bytes");
        }
        // The cap is worked out from the join, the largest.
        assert_eq!(
            serde_json::to_vec(&join).unwrap().len(),
            MAX_PUBLIC_REQUEST_BYTES
        );
        // The requests the routes read, so the test follows their fields.
        serde_json::from_value::<NewAccountRequest>(sign_up).unwrap();
        serde_json::from_value::<JoinLinkRequest>(join).unwrap();
        serde_json::from_value::<LoginKeyRequest>(login).unwrap();
    }

    #[test]
    fn signed_in_bodies_fit() {
        use crate::constants::{
            DEVICE_TAG_HEX_CHARS, FOLDER_KEY_CHECK_HEX_CHARS, KDF_SALT_BYTES, KEY_ID_BYTES,
            LEDGER_KEY_HEX_CHARS, LEDGER_SIGNATURE_HEX_CHARS, LINK_SECRET_HEX_CHARS,
            LOGIN_KEY_BYTES, MAX_BACKUP_METADATA_BYTES, MAX_BLOB_IDS_PER_BACKUP,
            MAX_DEVICE_FIELD_CHARS, MAX_LEDGER_KEYS_PER_PC, MAX_LINK_GRANT_HEX_CHARS,
            MAX_SEALED_FOLDER_KEY_HEX_CHARS, MAX_SEALED_NAME_CHARS, MAX_TAG_MOVES_PER_REQUEST,
            MAX_WRAP_HEX_CHARS, SHA256_HEX_CHARS,
        };
        use crate::models::{
            ApproveLinkRequest, CreateDeviceBackupRequest, DeviceNewPasswordRequest,
            FolderKeyRequest, MoveWriterRequest, NewRecoveryKeyRequest, OpenLinkRequest,
            RegisterDeviceRequest,
        };
        use serde_json::{Value, json};

        // A control character, which JSON writes as six bytes, the most.
        let widest = |chars: usize| "\u{1f}".repeat(chars);
        let hex = |chars: usize| "a".repeat(chars);
        let bytes = |body: &Value| serde_json::to_vec(body).unwrap().len();
        let device = json!({
            "client_device_id": hex(DEVICE_TAG_HEX_CHARS),
            "device_name": widest(MAX_DEVICE_FIELD_CHARS),
            "platform": widest(MAX_DEVICE_FIELD_CHARS),
            "app_version": widest(MAX_DEVICE_FIELD_CHARS),
            "sealed_name": hex(MAX_SEALED_NAME_CHARS),
        });
        let kdf = json!({
            "salt": hex(2 * KDF_SALT_BYTES),
            "memory_kib": i32::MIN, "passes": i32::MIN, "lanes": i32::MIN,
        });
        let approve = json!({
            "device": device,
            "claim_hash": hex(SHA256_HEX_CHARS),
            "grant": hex(MAX_LINK_GRANT_HEX_CHARS),
        });
        let password = json!({
            "kdf": kdf,
            "login_key": hex(2 * LOGIN_KEY_BYTES),
            "password_wrap": hex(MAX_WRAP_HEX_CHARS),
            "sign_out_others": false,
            "current_login_key": hex(2 * LOGIN_KEY_BYTES),
            "key_id": hex(2 * KEY_ID_BYTES),
        });
        let recovery = json!({
            "recovery_login_key": hex(2 * LOGIN_KEY_BYTES),
            "recovery_wrap": hex(MAX_WRAP_HEX_CHARS),
            "current_login_key": hex(2 * LOGIN_KEY_BYTES),
            "key_id": hex(2 * KEY_ID_BYTES),
        });
        let folder_key = json!({
            "generation": u32::MAX,
            "key_check": hex(FOLDER_KEY_CHECK_HEX_CHARS),
            "sealed_key": hex(MAX_SEALED_FOLDER_KEY_HEX_CHARS),
            "replaces": hex(FOLDER_KEY_CHECK_HEX_CHARS),
        });
        let writer = json!({
            "ledger_device_id": hex(DEVICE_TAG_HEX_CHARS),
            "writer_key": hex(LEDGER_KEY_HEX_CHARS),
            "head_sequence": i64::MAX,
            "head_hash": hex(SHA256_HEX_CHARS),
            "other_keys": vec![hex(LEDGER_KEY_HEX_CHARS); MAX_LEDGER_KEYS_PER_PC as usize - 1],
        });
        let link = json!({ "id": hex(LINK_SECRET_HEX_CHARS) });
        let moves = json!({
            "tags": vec![
                json!({
                    "device_id": widest(MAX_DEVICE_FIELD_CHARS),
                    "tag": hex(DEVICE_TAG_HEX_CHARS),
                });
                MAX_TAG_MOVES_PER_REQUEST
            ],
        });
        for body in [
            &device,
            &approve,
            &password,
            &recovery,
            &folder_key,
            &writer,
            &link,
        ] {
            assert!(bytes(body) <= MAX_REQUEST_BYTES, "{} bytes", bytes(body));
        }
        // The cap is worked out from the move to tags, the largest.
        assert_eq!(bytes(&moves), MAX_REQUEST_BYTES);
        let backup = json!({
            "label": widest(MAX_DEVICE_FIELD_CHARS),
            "checksum": hex(SHA256_HEX_CHARS),
            "metadata_json": hex(MAX_BACKUP_METADATA_BYTES - r#""""#.len()),
            "blob_ids": vec![hex(SHA256_HEX_CHARS); MAX_BLOB_IDS_PER_BACKUP],
            "ledger_device_id": hex(DEVICE_TAG_HEX_CHARS),
            "writer_key": hex(LEDGER_KEY_HEX_CHARS),
            "base_sequence": i64::MAX,
            "base_hash": hex(SHA256_HEX_CHARS),
            "head_sequence": i64::MAX,
            "head_hash": hex(SHA256_HEX_CHARS),
            "writer_signature": hex(LEDGER_SIGNATURE_HEX_CHARS),
            "handover_signature": hex(LEDGER_SIGNATURE_HEX_CHARS),
        });
        assert_eq!(bytes(&backup), MAX_BACKUP_REQUEST_BYTES);
        // The requests the routes read, so the test follows their fields.
        serde_json::from_value::<RegisterDeviceRequest>(device).unwrap();
        serde_json::from_value::<ApproveLinkRequest>(approve).unwrap();
        serde_json::from_value::<DeviceNewPasswordRequest>(password).unwrap();
        serde_json::from_value::<NewRecoveryKeyRequest>(recovery).unwrap();
        serde_json::from_value::<FolderKeyRequest>(folder_key).unwrap();
        serde_json::from_value::<MoveWriterRequest>(writer).unwrap();
        serde_json::from_value::<OpenLinkRequest>(link).unwrap();
        serde_json::from_value::<tags::MovesRequest>(moves).unwrap();
        serde_json::from_value::<CreateDeviceBackupRequest>(backup).unwrap();
    }

    #[test]
    fn answers_fit() {
        use chrono::{DateTime, NaiveDate, Utc};
        use serde::Serialize;
        use serde_json::json;
        use uuid::Uuid;

        use crate::constants::{
            ACCESS_TOKEN_MAX_CHARS, BLOB_PAGE_IDS, CHALLENGE_BYTES, DEVICE_TAG_HEX_CHARS,
            FOLDER_ID_HEX_CHARS, FOLDER_KEY_CHECK_HEX_CHARS, KDF_SALT_BYTES, KEY_ID_BYTES,
            LEDGER_KEY_HEX_CHARS, MAX_BACKUP_LIST_BYTES, MAX_BACKUP_METADATA_BYTES,
            MAX_BACKUP_RECORD_BYTES, MAX_BLOB_IDS_PER_BACKUP, MAX_BLOB_PAGE_BYTES,
            MAX_CREATED_BACKUP_BYTES, MAX_DEVICE_BYTES, MAX_DEVICE_FIELD_CHARS,
            MAX_DEVICE_LIST_BYTES, MAX_DEVICE_ROWS_PER_ACCOUNT, MAX_LEDGER_KEY_LIST_BYTES,
            MAX_LEDGER_KEYS_PER_PC, MAX_LEDGER_PCS_PER_ACCOUNT, MAX_LINK_GRANT_HEX_CHARS,
            MAX_LINK_REQUEST_HEX_CHARS, MAX_LISTED_BACKUPS, MAX_SEALED_FOLDER_KEY_HEX_CHARS,
            MAX_SEALED_NAME_CHARS, MAX_SESSION_BYTES, MAX_SINGLE_ANSWER_BYTES, MAX_WRAP_HEX_CHARS,
            MAX_WRITER_LIST_BYTES, REFRESH_TOKEN_BYTES, SHA256_HEX_CHARS, SIGN_IN_NAME_MAX_CHARS,
            base64_chars,
        };
        use crate::keys::KdfSettings;
        use crate::models::{
            AccountResponse, AuthResponse, AuthUserResponse, BackupRecordResponse,
            ChallengeResponse, CreatedBackupResponse, DeviceResponse, FolderKeyResponse,
            LedgerKeysResponse, LinkClaimedResponse, LinkOpenedResponse, LinkResponse,
            LinkStateResponse, LogoutResponse, RecoveryResponse, SessionResponse, SignInResponse,
            StorageResponse, TokensResponse, WriterResponse,
        };

        fn bytes(answer: &impl Serialize) -> usize {
            serde_json::to_vec(answer).unwrap().len()
        }
        fn times<T>(count: i64, make: impl Fn() -> T) -> Vec<T> {
            (0..count).map(|_| make()).collect()
        }
        // A control character, which JSON writes as six bytes, the most.
        let widest = |chars: usize| "\u{1f}".repeat(chars);
        let hex = |chars: usize| "a".repeat(chars);
        // The widest time chrono reads, with the microseconds PostgreSQL keeps.
        let latest: DateTime<Utc> = NaiveDate::MAX
            .and_hms_micro_opt(23, 59, 59, 999_999)
            .unwrap()
            .and_utc();
        let device = || DeviceResponse {
            id: Uuid::nil(),
            client_device_id: widest(MAX_DEVICE_FIELD_CHARS),
            device_name: widest(MAX_DEVICE_FIELD_CHARS),
            platform: widest(MAX_DEVICE_FIELD_CHARS),
            app_version: widest(MAX_DEVICE_FIELD_CHARS),
            sealed_name: Some(hex(MAX_SEALED_NAME_CHARS)),
            registered_at: latest,
            last_seen_at: latest,
        };
        let writer = || WriterResponse {
            ledger_device_id: hex(DEVICE_TAG_HEX_CHARS),
            writer_key: hex(LEDGER_KEY_HEX_CHARS),
            head_sequence: i64::MAX,
            head_hash: hex(SHA256_HEX_CHARS),
            updated_at: latest,
        };
        let keys = || LedgerKeysResponse {
            ledger_device_id: widest(MAX_DEVICE_FIELD_CHARS),
            public_keys: vec![hex(LEDGER_KEY_HEX_CHARS); MAX_LEDGER_KEYS_PER_PC as usize],
        };
        let record = || BackupRecordResponse {
            id: Uuid::nil(),
            label: Some(widest(MAX_DEVICE_FIELD_CHARS)),
            storage_key: format!("{}/{}.vaultime.enc", Uuid::nil(), Uuid::nil()),
            checksum: hex(SHA256_HEX_CHARS),
            size_bytes: i64::MAX,
            backup_created_at: latest,
            uploaded_at: latest,
            age_secs: i64::MAX,
            status: "complete".into(),
            client_device_id: Some(widest(MAX_DEVICE_FIELD_CHARS)),
            metadata_json: Some(json!({
                "summary": hex(MAX_BACKUP_METADATA_BYTES - r#"{"summary":""}"#.len()),
            })),
            writer_key: Some(hex(LEDGER_KEY_HEX_CHARS)),
            head_sequence: Some(i64::MAX),
            head_hash: Some(hex(SHA256_HEX_CHARS)),
        };
        let session = || SessionResponse {
            access_token: hex(ACCESS_TOKEN_MAX_CHARS),
            refresh_token: hex(base64_chars(REFRESH_TOKEN_BYTES)),
            expires_at: latest,
            refresh_expires_at: latest,
            account: AccountResponse {
                id: Uuid::nil(),
                username: widest(SIGN_IN_NAME_MAX_CHARS),
            },
            device: device(),
        };

        // Each list is worked out from its longest item and as many of them
        // as the caps let an account hold.
        assert_eq!(bytes(&device()), MAX_DEVICE_BYTES);
        assert_eq!(
            bytes(&times(MAX_DEVICE_ROWS_PER_ACCOUNT, device)),
            MAX_DEVICE_LIST_BYTES
        );
        assert_eq!(
            bytes(&times(MAX_LEDGER_PCS_PER_ACCOUNT, writer)),
            MAX_WRITER_LIST_BYTES
        );
        assert_eq!(
            bytes(&times(MAX_LEDGER_PCS_PER_ACCOUNT, keys)),
            MAX_LEDGER_KEY_LIST_BYTES
        );
        assert_eq!(bytes(&record()), MAX_BACKUP_RECORD_BYTES);
        assert_eq!(
            bytes(&times(MAX_LISTED_BACKUPS, record)),
            MAX_BACKUP_LIST_BYTES
        );
        let created = CreatedBackupResponse {
            backup: record(),
            missing_blob_ids: vec![hex(SHA256_HEX_CHARS); MAX_BLOB_IDS_PER_BACKUP],
        };
        assert_eq!(bytes(&created), MAX_CREATED_BACKUP_BYTES);
        assert_eq!(
            bytes(&vec![hex(SHA256_HEX_CHARS); BLOB_PAGE_IDS]),
            MAX_BLOB_PAGE_BYTES
        );

        // The answers that list nothing fit the largest of them, a claim.
        assert_eq!(bytes(&session()), MAX_SESSION_BYTES);
        let claim = LinkClaimedResponse {
            session: session(),
            grant: hex(MAX_LINK_GRANT_HEX_CHARS),
        };
        assert_eq!(bytes(&claim), MAX_SINGLE_ANSWER_BYTES);
        // It is the largest answer stored for a resend too.
        assert_eq!(
            crate::replay::sealed_bytes(&claim),
            crate::constants::REPLAY_ANSWER_MAX_BYTES
        );
        let link = LinkResponse {
            state: "approved".into(),
            request: Some(hex(MAX_LINK_REQUEST_HEX_CHARS)),
            expires_at: latest,
        };
        let email = widest(SIGN_IN_NAME_MAX_CHARS);
        let (old_token, _) =
            crate::auth::create_access_token(&Config::for_tests(), Uuid::nil(), &email).unwrap();
        let old = AuthResponse {
            access_token: old_token,
            refresh_token: hex(base64_chars(REFRESH_TOKEN_BYTES)),
            expires_at: latest,
            refresh_expires_at: latest,
            user: AuthUserResponse {
                id: Uuid::nil(),
                email,
            },
        };
        let challenge = || hex(2 * CHALLENGE_BYTES);
        let sign_in = SignInResponse {
            account_id: Uuid::nil(),
            challenge: challenge(),
            password_wrap: hex(MAX_WRAP_HEX_CHARS),
            key_id: hex(2 * KEY_ID_BYTES),
        };
        let recovery = RecoveryResponse {
            account_id: Uuid::nil(),
            challenge: challenge(),
            recovery_wrap: hex(MAX_WRAP_HEX_CHARS),
            key_id: hex(2 * KEY_ID_BYTES),
        };
        let tokens = TokensResponse {
            access_token: hex(ACCESS_TOKEN_MAX_CHARS),
            refresh_token: hex(base64_chars(REFRESH_TOKEN_BYTES)),
            expires_at: latest,
            refresh_expires_at: latest,
        };
        let folder_key = FolderKeyResponse {
            folder_id: hex(FOLDER_ID_HEX_CHARS),
            generation: i64::MIN,
            key_check: hex(FOLDER_KEY_CHECK_HEX_CHARS),
            sealed_key: hex(MAX_SEALED_FOLDER_KEY_HEX_CHARS),
            changed_at: latest,
        };
        let storage = StorageResponse {
            backup_bytes: i64::MIN,
            artwork_bytes: i64::MIN,
            limit_bytes: i64::MIN,
            cleanup_failing_secs: Some(i64::MIN),
        };
        let health = HealthResponse {
            status: "ok",
            service: "vaultime-api",
            signups_open: false,
            signup_code_required: false,
            sign_in: u32::MAX,
            replay: u32::MAX,
            version: env!("CARGO_PKG_VERSION"),
        };
        let kdf = KdfSettings {
            salt: hex(2 * KDF_SALT_BYTES),
            memory_kib: i32::MIN,
            passes: i32::MIN,
            lanes: i32::MIN,
        };
        // The longest state a link names.
        let state = LinkStateResponse {
            state: "approved".into(),
        };
        let opened = LinkOpenedResponse { expires_at: latest };
        let logout = LogoutResponse { success: false };
        for size in [
            bytes(&link),
            bytes(&record()),
            bytes(&old),
            bytes(&sign_in),
            bytes(&recovery),
            bytes(&ChallengeResponse {
                challenge: challenge(),
                replay: u32::MAX,
            }),
            bytes(&tokens),
            bytes(&folder_key),
            bytes(&storage),
            bytes(&health),
            bytes(&kdf),
            bytes(&state),
            bytes(&opened),
            bytes(&logout),
        ] {
            assert!(size < MAX_SINGLE_ANSWER_BYTES, "{size} bytes");
        }
    }

    #[tokio::test]
    async fn large_public_body_refused() {
        let address = serve_with(Config::for_tests()).await;
        for path in ["/v2/auth/signup", "/v2/auth/login", "/v2/links/join"] {
            let mut stream = TcpStream::connect(address).await.unwrap();
            let head = head(path, MAX_PUBLIC_REQUEST_BYTES + 1);
            // Without a byte of the body.
            stream.write_all(head.as_bytes()).await.unwrap();
            let mut answer = [0_u8; 12];
            tokio::time::timeout(ANSWER_WAIT, stream.read_exact(&mut answer))
                .await
                .unwrap_or_else(|_| panic!("{path} waited for the body"))
                .unwrap();
            assert_eq!(&answer, b"HTTP/1.1 413", "{path}");
        }
    }

    #[tokio::test]
    async fn public_body_paced() {
        // A body that falls behind the least rate ends right after its
        // grace, however much its route takes.
        let deadlines = Deadlines {
            grace: Duration::ZERO,
            least_rate: u64::try_from(MAX_PUBLIC_REQUEST_BYTES).unwrap(),
            ..Deadlines::proxied()
        };
        let address = serve_under(Config::for_tests(), deadlines).await;
        let mut stream = TcpStream::connect(address).await.unwrap();
        let head = head("/v2/auth/login", MAX_PUBLIC_REQUEST_BYTES);
        stream.write_all(head.as_bytes()).await.unwrap();
        let (mut reading, mut writing) = stream.split();
        let trickle = async {
            loop {
                if writing.write_all(b" ").await.is_err() {
                    return pending::<()>().await;
                }
                tokio::time::sleep(ANSWER_WAIT / 50).await;
            }
        };
        let mut answer = [0_u8; 10];
        tokio::select! {
            read = tokio::time::timeout(ANSWER_WAIT, reading.read_exact(&mut answer)) => {
                read.expect("the body outlived its deadline").unwrap();
            }
            () = trickle => unreachable!(),
        }
        assert!(answer.starts_with(b"HTTP/1.1 4"), "{answer:?}");
    }

    /// Sends one request and returns the whole answer.
    async fn send(address: SocketAddr, request_line: &str, body: &str) -> String {
        send_with(address, request_line, "", body).await
    }

    /// The same with `headers`, each line ending in CRLF.
    async fn send_with(
        address: SocketAddr,
        request_line: &str,
        headers: &str,
        body: &str,
    ) -> String {
        let mut stream = TcpStream::connect(address).await.unwrap();
        let request = format!(
            "{request_line} HTTP/1.1\r\nhost: localhost\r\ncontent-type: application/json\r\n\
             {headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        answer
    }

    #[cfg(feature = "db-tests")]
    #[sqlx::test]
    async fn old_apps_told_to_update(db: sqlx::PgPool) {
        use axum::http::{Method, StatusCode};
        use serde_json::json;

        use crate::testing::{Server, error_of};

        let server = Server::new(db);
        for (method, path) in [
            (Method::POST, "/v1/auth/signup"),
            (Method::POST, "/v1/backups"),
            (Method::GET, "/v1/backups/some-id/download"),
            (Method::GET, "/v1/storage"),
        ] {
            let (status, answer) = server.send(method, path, None, Some(json!({}))).await;
            assert_eq!(status, StatusCode::GONE, "{path}: {answer}");
            assert!(error_of(&answer).1.contains("Update Vaultime"), "{answer}");
        }
        // A backup of 0.7 that names more images than a body of 0.8 holds.
        let images = vec!["a".repeat(64); MAX_REQUEST_BYTES / 64];
        let body = json!({ "blob_ids": images });
        let (status, answer) = server
            .send(Method::POST, "/v1/backups", None, Some(body))
            .await;
        assert_eq!(status, StatusCode::GONE, "{answer}");
    }

    #[tokio::test]
    async fn listed_proxy_names_client() {
        let unlisted = Config {
            trusted_proxies: Vec::new(),
            ..Config::for_tests()
        };
        let own_certificate = Config {
            own_certificate: true,
            ..Config::for_tests()
        };
        // The tests' configuration lists this machine as a proxy.
        for (config, expected) in [
            (Config::for_tests(), "403"),
            (unlisted, "429"),
            (own_certificate, "429"),
        ] {
            let address = serve_with(config).await;

            // Each request names another client, as anyone can.
            let mut last = String::new();
            for client in 0..=AUTH_REQUESTS_PER_WINDOW_PER_CLIENT {
                let forwarded = format!("x-forwarded-for: 2001:db8:{client:x}::1\r\n");
                last = send_with(address, "POST /v2/auth/signup", &forwarded, "{}").await;
            }
            assert!(
                last.starts_with(&format!("HTTP/1.1 {expected} ")),
                "{expected}: {last}"
            );
        }
    }

    #[tokio::test]
    async fn share_counts_whole_bodies() {
        // A body still on its way holds no place of the share, one that
        // came whole does. The test server has no database.
        let config = Config {
            open_signups: false,
            ..Config::for_tests()
        };
        let state = AppState::for_tests(config);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let listener = PlainListener::new(listener, state.config.trusted_proxies.clone());
        let app = router(state.clone());
        tokio::spawn(serve(listener, app, Deadlines::proxied(), pending()));
        let share = &state.limits.anonymous;
        let mut held: Vec<_> = (1..ANONYMOUS_SHARE)
            .map(|_| share.hold(()).unwrap())
            .collect();
        let mut slow = TcpStream::connect(address).await.unwrap();
        let head = head("/v2/auth/params", MAX_PUBLIC_REQUEST_BYTES);
        slow.write_all(head.as_bytes()).await.unwrap();
        // So the server takes its head first.
        tokio::time::sleep(ANSWER_WAIT / 50).await;
        let health = send(address, "GET /healthz", "").await;
        assert!(health.starts_with("HTTP/1.1 200 "), "{health}");
        held.push(share.hold(()).unwrap());
        let health = send(address, "GET /healthz", "").await;
        assert!(health.starts_with("HTTP/1.1 503 "), "{health}");
        assert!(
            health.to_lowercase().contains("retry-after: 10"),
            "{health}"
        );
        let params = send(address, "POST /v2/auth/params", r#"{"username":"anna"}"#).await;
        assert!(params.starts_with("HTTP/1.1 503 "), "{params}");
        // A route that reads no body takes its place once it answered.
        let unread = send(address, "GET /healthz", "x").await;
        assert!(unread.starts_with("HTTP/1.1 503 "), "{unread}");
        drop((held, slow));
    }

    #[tokio::test]
    async fn closed_sign_ups_answer_403() {
        // The test server has no database, so the answer comes before it.
        let config = Config {
            open_signups: false,
            ..Config::for_tests()
        };
        let address = serve_with(config).await;

        let health = send(address, "GET /healthz", "").await;
        assert!(
            health.ends_with(
                &format!(
                    r#"{{"status":"ok","service":"vaultime-api","signups_open":false,"signup_code_required":false,"sign_in":2,"replay":1,"version":"{}"}}"#,
                    env!("CARGO_PKG_VERSION")
                )
            ),
            "{health}"
        );
        let sign_up = send(address, "POST /v2/auth/signup", &sign_up_body(None)).await;
        assert!(sign_up.starts_with("HTTP/1.1 403 "), "{sign_up}");
        assert!(
            sign_up.ends_with(
                r#"{"error":{"code":"forbidden","message":"this server takes no new accounts"}}"#
            ),
            "{sign_up}"
        );
    }

    /// A sign-up of 0.8 whose keys are only placeholders, which the server
    /// checks after the sign-up code.
    fn sign_up_body(code: Option<&str>) -> String {
        serde_json::json!({
            "username": "anna",
            "signup_code": code,
            "kdf": { "salt": "00", "memory_kib": 1, "passes": 1, "lanes": 1 },
            "login_key": "00", "recovery_login_key": "00",
            "password_wrap": "00", "recovery_wrap": "00",
            "key_id": "00", "signing_key": "00",
            "device": {
                "client_device_id": "pc", "device_name": "PC",
                "platform": "windows", "app_version": "0.8.0",
            },
        })
        .to_string()
    }

    #[tokio::test]
    async fn codeless_sign_up_answers_403() {
        // Sign ups need a code here, and the test server has no database.
        let config = Config {
            open_signups: true,
            signup_code_digest: Some(crate::auth::signup_code_digest("river-lantern-42")),
            ..Config::for_tests()
        };
        let address = serve_with(config).await;

        let health = send(address, "GET /healthz", "").await;
        assert!(
            health.contains(r#""signups_open":true,"signup_code_required":true,"sign_in":2,"#),
            "{health}"
        );
        // A code that was sent at all counts in the database, see routes/auth.rs.
        let sign_up = send(address, "POST /v2/auth/signup", &sign_up_body(None)).await;
        assert!(sign_up.starts_with("HTTP/1.1 403 "), "{sign_up}");
        assert!(
            sign_up.ends_with(
                r#"{"error":{"code":"forbidden","message":"this server needs a sign-up code"}}"#
            ),
            "{sign_up}"
        );
    }

    #[tokio::test]
    async fn closed_sign_ups_ignore_code() {
        // The right code comes while sign ups are closed.
        let config = Config {
            open_signups: false,
            signup_code_digest: Some(crate::auth::signup_code_digest("river-lantern-42")),
            ..Config::for_tests()
        };
        let address = serve_with(config).await;

        let body = sign_up_body(Some("river-lantern-42"));
        let sign_up = send(address, "POST /v2/auth/signup", &body).await;
        assert!(sign_up.starts_with("HTTP/1.1 403 "), "{sign_up}");
        assert!(
            sign_up.contains("this server takes no new accounts"),
            "{sign_up}"
        );
    }
}
