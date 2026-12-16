// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Accounts from Vaultime 0.8 on, whose app stretches the password itself
//! and sends only a login key derived from it.

use std::net::SocketAddr;

use argon2::Argon2;
use argon2::password_hash::PasswordVerifier;
use argon2::password_hash::phc::PasswordHash;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use ed25519_dalek::VerifyingKey;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::auth::{
    NO_NEW_ACCOUNTS, SessionKind, below_account_cap, insert_refresh_token, lock_sign_ups, rotate,
};
use super::devices::{Cap, NewDevice, upsert};
use crate::AppState;
use crate::auth::{
    AuthenticatedAccount, DeviceSession, check_signup_code, create_device_access_token,
    generate_refresh_token, hash_refresh_token, refresh_token_expiry,
};
use crate::challenges::{Lock, Purpose, SIGNATURE_HEADER, issue, signed_by_account};
use crate::error::{AppError, AppResult};
use crate::failures;
use crate::keys::{
    KdfSettings, LoginKind, check_key_id, check_wrap, login_hash, new_username, same_hash,
    sign_in_name, signing_key, verify_sign_up, verify_upgrade,
};
use crate::limits::{Client, Proved, client_key};
use crate::models::{
    AccountKeysRequest, AccountResponse, KdfSettingsRequest, LoginKeyRequest, NewAccountRequest,
    RefreshRequest, RegisterDeviceRequest, SessionResponse, SignInResponse, TokensResponse,
    UpgradeRequest,
};
use crate::replay::Replay;
use crate::requests::Work;

/// Why a move whose password of 0.7 is wrong is refused.
const WRONG_OLD_PASSWORD: &str = "the password of the older Vaultime is wrong";

/// Why the move of an account whose server kept no password of 0.7 is refused.
const NO_OLD_PASSWORD: &str = "this server kept no password of the older Vaultime for this account, so it cannot move. \
     Make a new account.";

/// How the app has to stretch the password of an account before it signs
/// in. A name of no account, or of one from 0.7, gets made-up settings that
/// stay the same, so the answer tells nothing about which accounts exist.
pub async fn kdf_settings(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<KdfSettingsRequest>,
) -> AppResult<Json<KdfSettings>> {
    if !state
        .limits
        .auth_by_client
        .allow(&client_key(&state.config, peer, &headers))
    {
        return Err(AppError::too_many_requests());
    }
    let name = sign_in_name(&payload.username)?;
    let stored = sqlx::query_as::<_, KdfSettings>(
        "SELECT k.kdf_salt, k.kdf_memory_kib, k.kdf_passes, k.kdf_lanes
         FROM cloud_accounts a
         JOIN cloud_account_keys k ON k.account_id = a.id
         WHERE a.username = $1",
    )
    .bind(&name)
    .fetch_optional(&state.db)
    .await?;
    Ok(Json(stored.unwrap_or_else(|| {
        KdfSettings::made_up(&name, &state.config.hash_secret)
    })))
}

/// Makes an account from 0.8 on with the keys its app made, registers its
/// first device and signs that device in. The account's signing key signs
/// the request, so the server keeps only a key the app holds.
pub async fn sign_up(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    replay: Replay,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<(StatusCode, Json<SessionResponse>)> {
    if !state
        .limits
        .auth_by_client
        .allow(&client_key(&state.config, peer, &headers))
    {
        return Err(AppError::too_many_requests());
    }
    if !state.config.open_signups {
        return Err(AppError::forbidden(NO_NEW_ACCOUNTS));
    }
    let payload: NewAccountRequest = serde_json::from_slice(&body).map_err(|error| {
        AppError::bad_request(format!("the request is not an account: {error}"))
    })?;
    if let Some(digest) = &state.config.signup_code_digest {
        check_signup_code(&state.db, digest, payload.signup_code.as_deref()).await?;
    }
    let username = new_username(&payload.username)?;
    let keys = NewKeys::of(&payload.keys)?;
    let signature = headers
        .get(SIGNATURE_HEADER)
        .and_then(|value| value.to_str().ok());
    verify_sign_up(&keys.signing_key, &body, signature)?;

    let mut tx = state.db.begin().await?;
    lock_sign_ups(&mut tx).await?;
    if !below_account_cap(&mut *tx, state.config.max_accounts).await? {
        return Err(AppError::forbidden(NO_NEW_ACCOUNTS));
    }
    let taken = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM cloud_accounts WHERE username = $1)",
    )
    .bind(&username)
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Err(AppError::conflict("that username is taken"));
    }
    let account_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO cloud_accounts (username) VALUES ($1) RETURNING id",
    )
    .bind(&username)
    .fetch_one(&mut *tx)
    .await?;
    let device = keys.store(&mut tx, account_id).await?;
    let account = AccountResponse {
        id: account_id,
        username,
    };
    let session = open_session(&mut tx, &state, account, device, (Cap::Devices, &replay)).await?;
    replay
        .store_json(&mut tx, StatusCode::CREATED, &session)
        .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(session)))
}

/// Moves an account of 0.7 to the keys its signed-in app made, once, with
/// the password of 0.7, so a copied sign-in of 0.7 alone cannot move it to
/// someone else's keys. The account keeps its name and backups. Its
/// password and every session of 0.7 end, and the app's device gets a
/// session of 0.8.
pub async fn upgrade(
    account: AuthenticatedAccount,
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    replay: Replay,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Json<SessionResponse>> {
    let payload: UpgradeRequest = serde_json::from_slice(&body)
        .map_err(|error| AppError::bad_request(format!("the request is not keys: {error}")))?;
    let keys = NewKeys::of(&payload.keys)?;
    let signature = headers
        .get(SIGNATURE_HEADER)
        .and_then(|value| value.to_str().ok());
    verify_upgrade(&keys.signing_key, &body, signature)?;
    check_old_password(
        &state,
        peer,
        &headers,
        account.account_id,
        &payload.old_password,
    )
    .await?;

    let mut tx = state.db.begin().await?;
    // Held until the move commits, so a renewal of 0.7 waits for it and its
    // token ends with the rest.
    let username = sqlx::query_scalar::<_, String>(
        "SELECT username FROM cloud_accounts WHERE id = $1 FOR NO KEY UPDATE",
    )
    .bind(account.account_id)
    .fetch_one(&mut *tx)
    .await?;
    let device = keys.store(&mut tx, account.account_id).await?;
    sqlx::query("DELETE FROM cloud_account_passwords WHERE account_id = $1")
        .bind(account.account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE cloud_refresh_tokens SET revoked_at = NOW()
         WHERE account_id = $1 AND revoked_at IS NULL",
    )
    .bind(account.account_id)
    .execute(&mut *tx)
    .await?;
    let account = AccountResponse {
        id: account.account_id,
        username,
    };
    // Also on an account full of devices of 0.7, which cannot remove theirs.
    let session = open_session(&mut tx, &state, account, device, (Cap::Move, &replay)).await?;
    // A resend gets this session, as the move ended the one it came with.
    replay.store_json(&mut tx, StatusCode::OK, &session).await?;
    tx.commit().await?;
    Ok(Json(session))
}

/// Checks the password of 0.7 against the hash its server kept, counted as a
/// sign-in try at the account's name, as a sign-in of 0.7 was.
async fn check_old_password(
    state: &AppState,
    peer: SocketAddr,
    headers: &HeaderMap,
    account_id: Uuid,
    password: &str,
) -> AppResult<()> {
    let (name, hash) = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT a.username, p.password_hash FROM cloud_accounts a
         LEFT JOIN cloud_account_passwords p ON p.account_id = a.id
         WHERE a.id = $1",
    )
    .bind(account_id)
    .fetch_one(&state.db)
    .await?;
    let hash = hash.ok_or_else(|| AppError::forbidden(NO_OLD_PASSWORD))?;
    let client = client_key(&state.config, peer, headers);
    let limits = &state.limits;
    if !limits.auth_by_client.allow(&client) {
        return Err(AppError::too_many_requests());
    }
    limits.try_sign_in(&name, &client)?;
    let failures_key = failures::name_key(&state.config, &name);
    failures::attempt(&state.db, &failures_key).await?;
    if !same_old_password(state, hash, password.to_owned()).await? {
        return Err(AppError::wrong_password(WRONG_OLD_PASSWORD));
    }
    failures::forget(&state.db, &failures_key).await?;
    limits.signed_in(&name, &client, Proved::Password);
    Ok(())
}

/// Whether `password` is the one of `hash`, checked a few at a time
/// (`Limits::old_password_check`).
async fn same_old_password(state: &AppState, hash: String, password: String) -> AppResult<bool> {
    state
        .limits
        .old_password_check(move || {
            let hash = PasswordHash::new(&hash)
                .map_err(|error| AppError::internal(format!("a kept password hash: {error}")))?;
            match Argon2::default().verify_password(password.as_bytes(), &hash) {
                Ok(()) => Ok(true),
                Err(argon2::password_hash::Error::PasswordInvalid) => Ok(false),
                Err(error) => Err(AppError::internal(format!("a kept password hash: {error}"))),
            }
        })
        .await
}

/// The keys an app of 0.8 made for an account, checked.
struct NewKeys<'a> {
    request: &'a AccountKeysRequest,
    login_hash: String,
    recovery_hash: String,
    signing_key: VerifyingKey,
    device: NewDevice,
}

impl<'a> NewKeys<'a> {
    fn of(request: &'a AccountKeysRequest) -> AppResult<Self> {
        request.kdf.check()?;
        let password = login_hash(&LoginKind::Password, &request.login_key)?;
        let recovery = login_hash(&LoginKind::Recovery, &request.recovery_login_key)?;
        check_wrap("password_wrap", &request.password_wrap)?;
        check_wrap("recovery_wrap", &request.recovery_wrap)?;
        check_key_id(&request.key_id)?;
        Ok(Self {
            request,
            login_hash: password,
            recovery_hash: recovery,
            signing_key: signing_key(&request.signing_key)?,
            device: NewDevice::of(&request.device)?,
        })
    }

    /// Stores the keys of an account that has none and hands back its
    /// device. Fails when the account has keys already.
    async fn store(
        self,
        tx: &mut Transaction<'_, Postgres>,
        account_id: Uuid,
    ) -> AppResult<NewDevice> {
        let request = self.request;
        let stored = sqlx::query(
            "INSERT INTO cloud_account_keys (account_id, kdf_salt, kdf_memory_kib, kdf_passes,
                 kdf_lanes, login_hash, recovery_hash, password_wrap, recovery_wrap, key_id,
                 signing_key)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
             ON CONFLICT (account_id) DO NOTHING",
        )
        .bind(account_id)
        .bind(&request.kdf.salt)
        .bind(request.kdf.memory_kib)
        .bind(request.kdf.passes)
        .bind(request.kdf.lanes)
        .bind(&self.login_hash)
        .bind(&self.recovery_hash)
        .bind(&request.password_wrap)
        .bind(&request.recovery_wrap)
        .bind(request.key_id.to_ascii_lowercase())
        .bind(request.signing_key.to_ascii_lowercase())
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if stored == 0 {
            return Err(AppError::conflict("this account has its keys already"));
        }
        Ok(self.device)
    }
}

/// Registers `device` below `cap` and opens a session of it inside `tx`.
/// Its tokens work once `tx` commits. A session that a request with an id
/// opens renews strictly from the start, see `rotate`, as only an app that
/// sends ids renews it.
async fn open_session(
    tx: &mut Transaction<'_, Postgres>,
    state: &AppState,
    account: AccountResponse,
    device: NewDevice,
    (cap, replay): (Cap, &Replay),
) -> AppResult<SessionResponse> {
    Ok(
        open_session_family(tx, state, account, device, (cap, replay))
            .await?
            .0,
    )
}

/// `open_session`, with the family of the session's refresh tokens, which
/// ends the session.
pub(super) async fn open_session_family(
    tx: &mut Transaction<'_, Postgres>,
    state: &AppState,
    account: AccountResponse,
    device: NewDevice,
    (cap, replay): (Cap, &Replay),
) -> AppResult<(SessionResponse, Uuid)> {
    let device = upsert(tx, account.id, device, cap).await?;
    let session = DeviceSession {
        account_id: account.id,
        device_id: device.id,
        family_id: Uuid::new_v4(),
    };
    let refresh_token = generate_refresh_token()?;
    let refresh_expires_at = refresh_token_expiry();
    insert_refresh_token(
        &mut **tx,
        (account.id, session.family_id),
        &hash_refresh_token(&refresh_token, &state.config.refresh_token_pepper),
        refresh_expires_at,
        (Some(device.id), replay.sent()),
    )
    .await?;
    let (access_token, expires_at) = create_device_access_token(&state.config, &session)?;
    let response = SessionResponse {
        access_token,
        refresh_token,
        expires_at,
        refresh_expires_at,
        account,
        device,
    };
    Ok((response, session.family_id))
}

/// Checks a login key. A right one gets the wrapped account key and a
/// challenge the app signs to register its device, which only an app that
/// opened the account key can do.
pub async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<LoginKeyRequest>,
) -> AppResult<Json<SignInResponse>> {
    let name = sign_in_name(&payload.username)?;
    // Before the try counts, as a malformed key never reaches the limit per
    // address that keeps one client from making the owner wait.
    let presented = login_hash(&LoginKind::Password, &payload.login_key)?;
    let client = client_key(&state.config, peer, &headers);
    let limits = &state.limits;
    if !limits.auth_by_client.allow(&client) {
        return Err(AppError::too_many_requests());
    }
    limits.try_sign_in(&name, &client)?;
    let failures_key = failures::name_key(&state.config, &name);
    failures::attempt(&state.db, &failures_key).await?;

    // Read after the account's lock, in a statement of its own, so the
    // challenge carries the generation of the very login key it checked.
    let mut tx = state.db.begin().await?;
    sqlx::query("SELECT 1 FROM cloud_accounts WHERE username = $1 FOR SHARE")
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query_as::<_, (Uuid, String, String, String, String, i64)>(
        "SELECT a.id, a.access_state, k.login_hash, k.password_wrap, k.key_id, k.key_generation
         FROM cloud_accounts a
         JOIN cloud_account_keys k ON k.account_id = a.id
         WHERE a.username = $1",
    )
    .bind(&name)
    .fetch_optional(&mut *tx)
    .await?;
    // An account of 0.7 has no keys and fails like a name of no account.
    let Some((account_id, access_state, _, password_wrap, key_id, generation)) =
        row.filter(|row| same_hash(&row.2, &presented))
    else {
        return Err(AppError::unauthorized("invalid username or password"));
    };
    let challenge = if access_state == "active" {
        Some(issue(&mut tx, account_id, Purpose::SignIn, generation).await?)
    } else {
        None
    };
    tx.commit().await?;
    failures::forget(&state.db, &failures_key).await?;
    limits.signed_in(&name, &client, Proved::Password);
    let challenge = challenge.ok_or_else(|| AppError::forbidden("this account is locked"))?;
    Ok(Json(SignInResponse {
        account_id,
        challenge,
        password_wrap,
        key_id,
    }))
}

/// Registers the device of a sign-in, signed over the sign-in's challenge,
/// and gives it a session of its own.
pub async fn register_device(
    State(state): State<AppState>,
    replay: Replay,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Json<SessionResponse>> {
    let payload: RegisterDeviceRequest = serde_json::from_slice(&body)
        .map_err(|error| AppError::bad_request(format!("the request is not a device: {error}")))?;
    let device = NewDevice::of(&payload)?;
    let signed = signed_by_account(
        &state.db,
        &headers,
        (method.as_str(), uri.path()),
        &body,
        Purpose::SignIn,
    )
    .await?;
    let account_id = signed.account_id;
    let mut tx = state.db.begin().await?;
    signed.hold(&mut tx, Lock::Share).await?;
    let username =
        sqlx::query_scalar::<_, String>("SELECT username FROM cloud_accounts WHERE id = $1")
            .bind(account_id)
            .fetch_one(&mut *tx)
            .await?;
    let account = AccountResponse {
        id: account_id,
        username,
    };
    let session = open_session(&mut tx, &state, account, device, (Cap::Devices, &replay)).await?;
    // A resend gets this session, so no second one stays behind unheld.
    replay.store_json(&mut tx, StatusCode::OK, &session).await?;
    tx.commit().await?;
    Ok(Json(session))
}

/// Renews the session of a device. One under a request id is claimed under
/// its family and renews it strictly from then on, see `rotate`.
pub async fn refresh(
    State(state): State<AppState>,
    Client(client): Client,
    replay: Replay,
    work: Work,
    Json(payload): Json<RefreshRequest>,
) -> AppResult<Json<TokensResponse>> {
    let tokens = rotate(
        &state,
        (&payload.refresh_token, &client),
        (SessionKind::Device, &replay, &work),
        |rotated| {
            let session = DeviceSession {
                account_id: rotated.account_id,
                device_id: rotated
                    .device_id
                    .ok_or_else(|| AppError::unauthorized("refresh token is invalid or expired"))?,
                family_id: rotated.family_id,
            };
            let (access_token, expires_at) = create_device_access_token(&state.config, &session)?;
            Ok(TokensResponse {
                access_token,
                refresh_token: rotated.refresh_token.clone(),
                expires_at,
                refresh_expires_at: rotated.refresh_expires_at,
            })
        },
    )
    .await?;
    Ok(Json(tokens))
}

#[cfg(all(test, feature = "db-tests"))]
mod tests {
    use axum::http::{Method, StatusCode};
    use chrono::Duration;
    use serde_json::{Value, json};
    use sqlx::PgPool;
    use uuid::Uuid;

    use futures_util::future::join_all;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use crate::auth::{ran_out, ran_out_since};
    use crate::challenges::KEYS_CHANGED;
    use crate::constants::{
        ANONYMOUS_SHARE, DEFAULT_KDF_MEMORY_KIB, LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT,
        LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT, MAX_DEVICES_PER_ACCOUNT,
        MAX_REQUESTS_PER_ACCOUNT, MAX_REQUESTS_PER_DEVICE, REFRESH_TOKEN_TTL_DAYS,
        REPLACED_TOKEN_GRACE_SECS, SIGN_IN_FAILURES_BEFORE_WAIT,
    };
    use crate::failures;
    use crate::keys::{LoginKind, login_hash};
    use crate::routes::RENEWAL_PATH;
    use crate::testing::{
        NewAccount, OLD_PASSWORD, Server, Session, error_of, key_change, new_id, tag, until_held_up,
    };

    #[sqlx::test]
    async fn device_signs_in_by_signature(db: PgPool) {
        // The login key begins it, and the account key's signature works once.
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        server
            .sign_up_with_keys(&anna, anna.signature_of_body())
            .await;

        let (status, answer) = server.log_in(" Anna ", &anna.login_key()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["password_wrap"], anna.body()["password_wrap"]);
        let challenge = answer["challenge"].as_str().unwrap().to_owned();
        let phone = json!({
            "client_device_id": tag("phone-anna"), "device_name": "Vaultime Android",
            "platform": "android", "app_version": "0.8.0",
        });
        let signature = anna.sign_change(&challenge, "POST", "/v2/devices/register", &phone);
        let (status, session) = server
            .send_signed(
                Method::POST,
                "/v2/devices/register",
                None,
                &phone,
                signature.clone(),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{session}");
        assert_eq!(session["account"]["username"], "anna");
        let access = session["access_token"].as_str().unwrap().to_owned();
        let (_, devices) = server
            .send(Method::GET, "/v2/devices", Some(&access), None)
            .await;
        assert_eq!(devices.as_array().unwrap().len(), 2);

        // A challenge works once.
        let (status, _) = server
            .send_signed(
                Method::POST,
                "/v2/devices/register",
                None,
                &phone,
                signature,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Only the account key signs: a login key alone registers nothing.
        let (_, answer) = server.log_in("anna", &anna.login_key()).await;
        let challenge = answer["challenge"].as_str().unwrap();
        let stranger = NewAccount::new("mallory");
        let forged = stranger.sign_change(challenge, "POST", "/v2/devices/register", &phone);
        let (status, _) = server
            .send_signed(Method::POST, "/v2/devices/register", None, &phone, forged)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // The wrong signature used the challenge up.
        let signature = anna.sign_change(challenge, "POST", "/v2/devices/register", &phone);
        let (status, _) = server
            .send_signed(
                Method::POST,
                "/v2/devices/register",
                None,
                &phone,
                signature,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test]
    async fn registration_during_password_change_refused(db: PgPool) {
        // Its challenge was handed out before the new password.
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        server.sign_up_device(&anna).await;
        let (_, begun) = server.log_in("anna", &anna.login_key()).await;
        let phone = json!({
            "client_device_id": tag("phone-anna"), "device_name": "Vaultime Android",
            "platform": "android", "app_version": "0.8.0",
        });
        let challenge = begun["challenge"].as_str().unwrap();
        let signature = anna.sign_change(challenge, "POST", "/v2/devices/register", &phone);

        // The challenge is used up while a password change holds the account.
        let change = key_change(&db).await;
        let register = server.send_signed(
            Method::POST,
            "/v2/devices/register",
            None,
            &phone,
            signature,
        );
        let commit = async {
            until_held_up(&db).await;
            change.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(register, commit);
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(error_of(&answer).1, KEYS_CHANGED);
    }

    #[sqlx::test]
    async fn locked_account_registers_nothing(db: PgPool) {
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        server.sign_up_device(&anna).await;
        let (status, answer) = server.log_in("anna", &anna.login_key()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let challenge = answer["challenge"].as_str().unwrap();
        // The operator locks the account after the sign-in began.
        sqlx::query("UPDATE cloud_accounts SET access_state = 'locked'")
            .execute(&db)
            .await
            .unwrap();
        let device = json!({
            "client_device_id": tag("phone"), "device_name": "Vaultime Android",
            "platform": "android", "app_version": "0.8.0",
        });
        let signature = anna.sign_change(challenge, "POST", "/v2/devices/register", &device);
        let (status, answer) = server
            .send_signed(
                Method::POST,
                "/v2/devices/register",
                None,
                &device,
                signature,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_of(&answer).1, "this account is locked");
    }

    #[sqlx::test]
    async fn login_waits_for_new_password(db: PgPool) {
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        server.sign_up_device(&anna).await;

        // The old password arrives while the new one is being written.
        let next = NewAccount::new("anna again");
        let mut change = key_change(&db).await;
        sqlx::query("UPDATE cloud_account_keys SET login_hash = $1")
            .bind(login_hash(&LoginKind::Password, &next.login_key()).unwrap())
            .execute(&mut *change)
            .await
            .unwrap();
        let old_key = anna.login_key();
        let login = server.log_in("anna", &old_key);
        let commit = async {
            until_held_up(&db).await;
            change.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(login, commit);
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        let (status, _) = server.log_in("anna", &next.login_key()).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[sqlx::test]
    async fn parallel_tries_share_one_wait(db: PgPool) {
        // One address alone never starts the name's wait, and a recovery key clears it.
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        server.sign_up_device(&anna).await;
        let login = |key: &str| json!({ "username": "anna", "login_key": key });
        let wrong = "00".repeat(32);

        // One address alone is held up long before the name waits.
        for _ in 0..LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT {
            let (status, _) = server
                .send_from("10.0.0.1", Method::POST, "/v2/auth/login", login(&wrong))
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, _) = server
            .send_from("10.0.0.1", Method::POST, "/v2/auth/login", login(&wrong))
            .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        let (status, _) = server
            .send_from(
                "10.0.0.2",
                Method::POST,
                "/v2/auth/login",
                login(&anna.login_key()),
            )
            .await;
        assert_eq!(status, StatusCode::OK);

        // Near the wait, tries sent at once from many addresses get one place.
        sqlx::query(
            "INSERT INTO cloud_sign_in_failures (name_hash, failures)
             VALUES ($1, $2)",
        )
        .bind(failures::name_key(&server.state.config, "anna"))
        .bind(SIGN_IN_FAILURES_BEFORE_WAIT - 1)
        .execute(&db)
        .await
        .unwrap();
        let tries = (0..12).map(|client| {
            let (server, body) = (&server, login(&wrong));
            async move {
                let client = format!("10.0.1.{client}");
                server
                    .send_from(&client, Method::POST, "/v2/auth/login", body)
                    .await
                    .0
            }
        });
        let mut statuses = join_all(tries).await;
        statuses.sort();
        let mut expected = vec![StatusCode::TOO_MANY_REQUESTS; 11];
        expected.insert(0, StatusCode::UNAUTHORIZED);
        assert_eq!(statuses, expected);

        // The right recovery key forgets the count.
        let recover =
            json!({ "username": "anna", "recovery_login_key": anna.recovery_login_key() });
        let (status, _) = server
            .send_from("10.0.0.3", Method::POST, "/v2/auth/recover", recover)
            .await;
        assert_eq!(status, StatusCode::OK);
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_sign_in_failures")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }

    #[sqlx::test]
    async fn name_count_restarts_after_day(db: PgPool) {
        // Pruning drops the counts that would start over anyway.
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        server.sign_up_device(&anna).await;
        let config = &server.state.config;
        let waiting_since = |began: &'static str| {
            let db = db.clone();
            async move {
                for name in ["anna", "nobody"] {
                    sqlx::query(
                        "INSERT INTO cloud_sign_in_failures
                             (name_hash, failures, retry_after, counting_since)
                         VALUES ($1, $2, NOW() + INTERVAL '1 hour', NOW() - $3::INTERVAL)
                         ON CONFLICT (name_hash) DO UPDATE
                         SET failures = EXCLUDED.failures, retry_after = EXCLUDED.retry_after,
                             counting_since = EXCLUDED.counting_since",
                    )
                    .bind(failures::name_key(config, name))
                    .bind(SIGN_IN_FAILURES_BEFORE_WAIT)
                    .bind(began)
                    .execute(&db)
                    .await
                    .unwrap();
                }
            }
        };
        let wrong = "00".repeat(32);

        waiting_since("23 hours").await;
        let (status, _) = server.log_in("anna", &anna.login_key()).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

        // A day after the count began, the wait is over and the count is new.
        waiting_since("1 day 1 minute").await;
        let (status, _) = server.log_in("nobody", &wrong).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (failed, fresh): (i32, bool) = sqlx::query_as(
            "SELECT failures, counting_since > NOW() - INTERVAL '1 minute'
             FROM cloud_sign_in_failures WHERE name_hash = $1",
        )
        .bind(failures::name_key(&server.state.config, "nobody"))
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!((failed, fresh), (1, true));
        let (status, _) = server.log_in("anna", &anna.login_key()).await;
        assert_eq!(status, StatusCode::OK);

        // Pruning drops counts that would start over anyway.
        waiting_since("1 day 1 minute").await;
        failures::prune(&db).await.unwrap();
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_sign_in_failures")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }

    #[sqlx::test]
    async fn used_up_day_names_hours_left(db: PgPool) {
        // The tries one address has at a name in a day are gone.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        server.sign_up_device(&anna).await;
        let client = server.client();
        for _ in 0..LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT {
            let _ = server.state.limits.try_sign_in("anna", &client);
        }
        let (status, answer) = server.log_in("anna", &anna.login_key()).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
        assert_eq!(
            error_of(&answer).1,
            "too many wrong passwords for this account from here today. Try again in 24 hours."
        );
    }

    #[sqlx::test]
    async fn old_app_moves_account_once(db: PgPool) {
        // A signed in app of 0.7, whose password has to come along and be right.
        let server = Server::new(db);
        let desk = server.old_account("anna@example.com").await;
        // What the move reads first: a renewed sign-in and the old backups.
        let (status, renewed) = server.refresh(&desk.refresh).await;
        assert_eq!(status, StatusCode::OK, "{renewed}");
        let desk = Session::of(&renewed);
        let (status, _) = server
            .send(Method::GET, "/v1/backups", Some(&desk.access), None)
            .await;
        assert_eq!(status, StatusCode::OK);
        let keys = NewAccount::new("anna@example.com");
        let body = keys.upgrade_body(OLD_PASSWORD);
        let upgrade = |body: Value, signature: String| {
            let (server, token) = (&server, desk.access.clone());
            async move {
                server
                    .send_signed(
                        Method::POST,
                        "/v2/auth/upgrade",
                        Some(&token),
                        &body,
                        signature,
                    )
                    .await
            }
        };

        // Only the new keys' signature of a move counts, not of a sign-up.
        let (status, _) = upgrade(body.clone(), keys.signature_of_body()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // The password of 0.7 has to come along and be right, and a wrong
        // one counts.
        let alone = keys.body().clone();
        let (status, _) = upgrade(alone.clone(), keys.signature_of_upgrade(&alone)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let wrong = keys.upgrade_body("not my old password");
        let (status, answer) = upgrade(wrong.clone(), keys.signature_of_upgrade(&wrong)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(
            error_of(&answer),
            (
                "wrong_password",
                "the password of the older Vaultime is wrong"
            )
        );
        let tries: i32 = sqlx::query_scalar("SELECT failures FROM cloud_sign_in_failures")
            .fetch_one(&server.db)
            .await
            .unwrap();
        assert_eq!(tries, 1);
        let (status, session) = upgrade(body.clone(), keys.signature_of_upgrade(&body)).await;
        assert_eq!(status, StatusCode::OK, "{session}");
        assert_eq!(session["account"]["username"], "anna@example.com");
        let access = session["access_token"].as_str().unwrap();
        let (status, _) = server
            .send(Method::GET, "/v2/backups", Some(access), None)
            .await;
        assert_eq!(status, StatusCode::OK);

        // Every session of 0.7 and the old password end, the new keys sign in.
        let (status, answer) = server
            .send(Method::GET, "/v1/backups", Some(&desk.access), None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(error_of(&answer).1.starts_with("this account moved"));
        assert_eq!(
            server.refresh(&desk.refresh).await.0,
            StatusCode::UNAUTHORIZED
        );
        let passwords: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_account_passwords")
            .fetch_one(&server.db)
            .await
            .unwrap();
        assert_eq!(passwords, 0);
        let (status, _) = server.log_in("anna@example.com", &keys.login_key()).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = upgrade(body.clone(), keys.signature_of_upgrade(&body)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let tries: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_sign_in_failures")
            .fetch_one(&server.db)
            .await
            .unwrap();
        assert_eq!(tries, 0, "the right password gave the try back");
    }

    #[sqlx::test]
    async fn sign_up_replays(db: PgPool) {
        // A resend gets the first session, and no second account comes.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let signature = anna.signature_of_body();
        let id = new_id();
        let send = || {
            let signed = (None, Some(signature.as_str()));
            server.request(
                Method::POST,
                "/v2/auth/signup",
                signed,
                Some(anna.body()),
                Some(&id),
            )
        };
        let first = send().await;
        assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
        let resent = send().await;
        assert_eq!(
            (resent.status, &resent.body),
            (StatusCode::CREATED, &first.body)
        );
        assert!(resent.replayed());
        let access = resent.body["access_token"].as_str().unwrap();
        let (status, devices) = server
            .send(Method::GET, "/v2/devices", Some(access), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{devices}");
        let (status, _) = server
            .sign_up_with_keys(&anna, anna.signature_of_body())
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "the name is taken");
    }

    #[sqlx::test]
    async fn registration_replays(db: PgPool) {
        // A resend gets the first session and leaves no second one behind.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        server.sign_up_device(&anna).await;
        let (_, begun) = server.log_in("anna", &anna.login_key()).await;
        let challenge = begun["challenge"].as_str().unwrap();
        let phone = json!({
            "client_device_id": tag("phone-anna"), "device_name": "Vaultime Android",
            "platform": "android", "app_version": "0.9.0",
        });
        let path = "/v2/devices/register";
        let signature = anna.sign_change(challenge, "POST", path, &phone);
        let id = new_id();
        let send = |id: Option<String>| {
            let (server, phone, signed) = (&server, &phone, (None, Some(signature.as_str())));
            async move {
                server
                    .request(Method::POST, path, signed, Some(phone), id.as_deref())
                    .await
            }
        };
        let first = send(Some(id.clone())).await;
        assert_eq!(first.status, StatusCode::OK, "{}", first.body);
        let resent = send(Some(id)).await;
        assert_eq!((resent.status, &resent.body), (StatusCode::OK, &first.body));
        assert!(resent.replayed());
        assert_eq!(send(None).await.status, StatusCode::FORBIDDEN);
        let sessions: i64 = sqlx::query_scalar(
            "SELECT COUNT(DISTINCT t.family_id) FROM cloud_refresh_tokens t
             JOIN cloud_devices d ON d.id = t.device_id WHERE d.client_device_id = $1",
        )
        .bind(tag("phone-anna"))
        .fetch_one(&server.db)
        .await
        .unwrap();
        assert_eq!(sessions, 1);
    }

    #[sqlx::test]
    async fn old_move_replays(db: PgPool) {
        // The move ends the session it came with, and a resend gets the
        // session it handed out.
        let server = Server::new(db);
        let desk = server.old_account("anna@example.com").await;
        let keys = NewAccount::new("anna@example.com");
        let body = keys.upgrade_body(OLD_PASSWORD);
        let signature = keys.signature_of_upgrade(&body);
        let id = new_id();
        let send = |id: Option<String>| {
            let (server, body, signed) = (
                &server,
                &body,
                (Some(desk.access.as_str()), Some(signature.as_str())),
            );
            async move {
                server
                    .request(
                        Method::POST,
                        "/v2/auth/upgrade",
                        signed,
                        Some(body),
                        id.as_deref(),
                    )
                    .await
            }
        };
        let first = send(Some(id.clone())).await;
        assert_eq!(first.status, StatusCode::OK, "{}", first.body);
        let resent = send(Some(id.clone())).await;
        assert_eq!((resent.status, &resent.body), (StatusCode::OK, &first.body));
        assert!(resent.replayed());
        assert_eq!(send(None).await.status, StatusCode::UNAUTHORIZED);
        // Its answer holds a session, so once the token ran out a resend
        // gets none, and the player signs in again with the password.
        let late = crate::auth::ran_out(&server.state.config, &desk.access);
        let signed = (Some(late.as_str()), Some(signature.as_str()));
        let path = "/v2/auth/upgrade";
        let late = server
            .request(Method::POST, path, signed, Some(&body), Some(&id))
            .await;
        assert_eq!(late.status, StatusCode::UNAUTHORIZED);
        assert!(!late.replayed());
        let devices: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_devices")
            .fetch_one(&server.db)
            .await
            .unwrap();
        assert_eq!(devices, 1);
    }

    #[sqlx::test]
    async fn moved_umlaut_name_signs_in(db: PgPool) {
        // A server of 0.7 lowercased only ASCII, so "JÖRG" stayed "jÖrg".
        let server = Server::new(db);
        let desk = server.old_account("jÖrg@example.com").await;
        let keys = NewAccount::new("JÖRG@example.com");
        let body = keys.upgrade_body(OLD_PASSWORD);
        let signature = keys.signature_of_upgrade(&body);
        let (status, answer) = server
            .send_signed(
                Method::POST,
                "/v2/auth/upgrade",
                Some(&desk.access),
                &body,
                signature,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");

        let typed = "JÖRG@Example.com";
        let (_, settings) = server
            .send(
                Method::POST,
                "/v2/auth/params",
                None,
                Some(json!({ "username": typed })),
            )
            .await;
        assert_eq!(settings["salt"], keys.body()["kdf"]["salt"]);
        let (status, answer) = server.log_in(typed, &keys.login_key()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let recover = json!({ "username": typed, "recovery_login_key": keys.recovery_login_key() });
        let (status, answer) = server
            .send(Method::POST, "/v2/auth/recover", None, Some(recover))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        // A wrong try counts where the move counted its password.
        let wrong = NewAccount::new("ben").login_key();
        assert_eq!(
            server.log_in(typed, &wrong).await.0,
            StatusCode::UNAUTHORIZED
        );
        let counted: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM cloud_sign_in_failures WHERE name_hash = $1)",
        )
        .bind(failures::name_key(&server.state.config, "jÖrg@example.com"))
        .fetch_one(&server.db)
        .await
        .unwrap();
        assert!(counted);
    }

    #[sqlx::test]
    async fn old_account_needs_password(db: PgPool) {
        let server = Server::new(db);
        let desk = server.old_account("anna@example.com").await;
        sqlx::query("DELETE FROM cloud_account_passwords")
            .execute(&server.db)
            .await
            .unwrap();
        let keys = NewAccount::new("anna@example.com");
        let body = keys.upgrade_body(OLD_PASSWORD);
        let (status, answer) = server
            .send_signed(
                Method::POST,
                "/v2/auth/upgrade",
                Some(&desk.access),
                &body,
                keys.signature_of_upgrade(&body),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert!(error_of(&answer).1.contains("cannot move"), "{answer}");
    }

    #[sqlx::test]
    async fn old_account_full_of_devices_moves(db: PgPool) {
        // 0.7 can no longer remove a device, and the moving PC is one of them.
        let server = Server::new(db);
        let desk = server.old_account("anna@example.com").await;
        sqlx::query(
            "INSERT INTO cloud_devices (account_id, client_device_id, device_name, platform,
                 app_version)
             SELECT a.id, CASE WHEN n = 1 THEN 'pc-anna@example.com' ELSE 'pc-' || n END,
                 'Vaultime Windows Desktop', 'windows', '0.7.1'
             FROM cloud_accounts a, generate_series(1, $1) AS n",
        )
        .bind(MAX_DEVICES_PER_ACCOUNT)
        .execute(&server.db)
        .await
        .unwrap();
        let keys = NewAccount::new("anna@example.com");
        let body = keys.upgrade_body(OLD_PASSWORD);
        let (status, session) = server
            .send_signed(
                Method::POST,
                "/v2/auth/upgrade",
                Some(&desk.access),
                &body,
                keys.signature_of_upgrade(&body),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{session}");

        // No other device passes the cap.
        let phone = json!({
            "client_device_id": tag("phone"), "device_name": "Phone",
            "platform": "android", "app_version": "0.8.0",
        });
        let (status, answer) = server.register_device(&keys, &phone).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");

        // Its move to tags merges its row of 0.7 into the new one.
        let access = session["access_token"].as_str().unwrap();
        let clear = "pc-anna@example.com";
        let moves = json!({ "tags": [{ "device_id": clear, "tag": tag(clear) }] });
        let (status, answer) = server
            .change(&keys, access, Method::POST, "/v2/tags", &moves)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        let devices: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_devices")
            .fetch_one(&server.db)
            .await
            .unwrap();
        assert_eq!(devices, MAX_DEVICES_PER_ACCOUNT);
    }

    #[sqlx::test]
    async fn full_server_takes_no_account(db: PgPool) {
        // A sign up with keys of 0.8 once the account cap is reached.
        let server = Server::with(db, |config| config.max_accounts = Some(1));
        server.sign_up_device(&NewAccount::new("anna")).await;
        let ben = NewAccount::new("ben");
        let (status, answer) = server
            .sign_up_with_keys(&ben, ben.signature_of_body())
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_of(&answer).1, "this server takes no new accounts");
    }

    #[sqlx::test]
    async fn wrong_key_mimics_unknown_name(db: PgPool) {
        // Both count as failures, and a malformed key is refused before it counts.
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        server
            .sign_up_with_keys(&anna, anna.signature_of_body())
            .await;
        server.old_account("player@example.com").await;
        // A malformed key is refused before it counts.
        let (status, _) = server.log_in("carol", "x").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let wrong = NewAccount::new("ben").login_key();
        for (name, key) in [
            ("anna", wrong.clone()),
            ("nobody", wrong.clone()),
            ("player@example.com", wrong),
        ] {
            let (status, answer) = server.log_in(name, &key).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{name}: {answer}");
            assert_eq!(error_of(&answer).1, "invalid username or password");
        }
        let counted: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_sign_in_failures")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(counted, 3);
        let (status, _) = server.log_in("anna", &anna.login_key()).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[sqlx::test]
    async fn sign_up_gives_device_session(db: PgPool) {
        // The server keeps no password, and sessions of 0.7 and devices stay apart.
        let server = Server::new(db.clone());
        let anna = NewAccount::new("Anna");
        let (status, answer) = server
            .sign_up_with_keys(&anna, anna.signature_of_body())
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        assert_eq!(answer["account"]["username"], "anna");
        assert_eq!(answer["device"]["client_device_id"], tag("pc-anna"));
        let access = answer["access_token"].as_str().unwrap().to_owned();
        let (status, devices) = server
            .send(Method::GET, "/v2/devices", Some(&access), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{devices}");
        assert_eq!(devices.as_array().unwrap().len(), 1);

        // The server keeps how the password was stretched, never the password.
        let (_, settings) = server
            .send(
                Method::POST,
                "/v2/auth/params",
                None,
                Some(json!({ "username": "ANNA" })),
            )
            .await;
        assert_eq!(settings["salt"], anna.body()["kdf"]["salt"]);
        let has_password: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM cloud_account_passwords p
             JOIN cloud_accounts a ON a.id = p.account_id WHERE a.username = 'anna')",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert!(!has_password);

        // A session of 0.7 is no session of a device, and the other way round.
        let old = server.old_account("player@example.com").await;
        let (status, _) = server
            .send(Method::GET, "/v2/devices", Some(&old.access), None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = server
            .send(Method::GET, "/v1/backups", Some(&access), None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // Removing the device ends its session at once.
        sqlx::query("DELETE FROM cloud_devices")
            .execute(&db)
            .await
            .unwrap();
        let (status, _) = server
            .send(Method::GET, "/v2/devices", Some(&access), None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn sign_up_needs_sound_request(db: PgPool) {
        // Its own signature, settings that are strong enough and a free name.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let (status, answer) = server.sign_up_with_keys(&anna, "00".repeat(64)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(
            error_of(&answer).1,
            "the request is not signed by the account"
        );

        let mut weak = NewAccount::new("ben");
        weak.edit(|body| body["kdf"]["memory_kib"] = json!(DEFAULT_KDF_MEMORY_KIB / 2));
        let (status, answer) = server
            .sign_up_with_keys(&weak, weak.signature_of_body())
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");

        let odd = NewAccount::new("anna@example.com");
        let (status, _) = server
            .sign_up_with_keys(&odd, odd.signature_of_body())
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "a new username has no @");

        let (status, _) = server
            .sign_up_with_keys(&anna, anna.signature_of_body())
            .await;
        assert_eq!(status, StatusCode::CREATED);
        let again = NewAccount::new("ANNA");
        let (status, answer) = server
            .sign_up_with_keys(&again, again.signature_of_body())
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(error_of(&answer).1, "that username is taken");
    }

    #[sqlx::test]
    async fn device_session_renews_as_one(db: PgPool) {
        // It never renews on the route of 0.7, nor does a session of 0.7 here.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let (_, session) = server
            .sign_up_with_keys(&anna, anna.signature_of_body())
            .await;
        // Never as a session of 0.7.
        let refresh = session["refresh_token"].as_str().unwrap();
        let (status, _) = server.refresh(refresh).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "the route of 0.7 refuses it"
        );
        let (status, renewed) = server
            .send(
                Method::POST,
                "/v2/auth/refresh",
                None,
                Some(json!({ "refresh_token": refresh })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{renewed}");
        let access = renewed["access_token"].as_str().unwrap();
        let (status, _) = server
            .send(Method::GET, "/v2/devices", Some(access), None)
            .await;
        assert_eq!(status, StatusCode::OK);

        let old = server.old_account("player@example.com").await;
        let (status, _) = server
            .send(
                Method::POST,
                "/v2/auth/refresh",
                None,
                Some(json!({ "refresh_token": old.refresh })),
            )
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn renewal_counts_with_its_device(db: PgPool) {
        // By the token it replaces, which ran out, while the share is full.
        let server = Server::new(db.clone());
        let pc = server.sign_up_device(&NewAccount::new("anna")).await;
        let pc_id: Uuid = sqlx::query_scalar("SELECT id FROM cloud_devices")
            .fetch_one(&db)
            .await
            .unwrap();
        let late = ran_out(&server.state.config, &pc.access);
        let share = &server.state.limits.anonymous;
        let _full: Vec<_> = (0..ANONYMOUS_SHARE)
            .map(|_| share.hold(()).unwrap())
            .collect();
        let renew = || Some(json!({ "refresh_token": pc.refresh }));
        let places = &server.state.limits.requests_by_device;
        let busy: Vec<_> = (0..MAX_REQUESTS_PER_DEVICE)
            .map(|_| places.hold(pc_id).unwrap())
            .collect();
        let (status, answer) = server
            .send(Method::POST, RENEWAL_PATH, Some(&late), renew())
            .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
        drop(busy);
        let (status, answer) = server
            .send(Method::POST, RENEWAL_PATH, Some(&late), renew())
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    #[sqlx::test]
    async fn late_resend_counts_with_device(db: PgPool) {
        // A renewal's answer stays until the token it handed out runs out,
        // so its resend may send a token that ran out a refresh token's
        // life before.
        let server = Server::new(db.clone());
        let pc = server.sign_up_device(&NewAccount::new("anna")).await;
        let ago = Duration::days(REFRESH_TOKEN_TTL_DAYS) + Duration::hours(1);
        let late = ran_out_since(&server.state.config, &pc.access, ago);
        let share = &server.state.limits.anonymous;
        let _full: Vec<_> = (0..ANONYMOUS_SHARE)
            .map(|_| share.hold(()).unwrap())
            .collect();
        let renew = Some(json!({ "refresh_token": pc.refresh }));
        let (status, answer) = server
            .send(Method::POST, RENEWAL_PATH, Some(&late), renew)
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    #[sqlx::test]
    async fn renewal_without_token_shares(db: PgPool) {
        // Also with a forged token or one that ran out too long ago.
        let server = Server::new(db.clone());
        let pc = server.sign_up_device(&NewAccount::new("anna")).await;
        let pc_id: Uuid = sqlx::query_scalar("SELECT id FROM cloud_devices")
            .fetch_one(&db)
            .await
            .unwrap();
        let ben = server.sign_up_device(&NewAccount::new("ben")).await;
        let (claims, _) = pc.access.rsplit_once('.').unwrap();
        let (_, signature) = ben.access.rsplit_once('.').unwrap();
        let forged = format!("{claims}.{signature}");
        let too_old = Duration::seconds(REPLACED_TOKEN_GRACE_SECS) + Duration::minutes(1);
        let old = ran_out_since(&server.state.config, &pc.access, too_old);
        let renew = || Some(json!({ "refresh_token": pc.refresh }));
        let share = &server.state.limits.anonymous;
        let full: Vec<_> = (0..ANONYMOUS_SHARE)
            .map(|_| share.hold(()).unwrap())
            .collect();
        for token in [None, Some(forged.as_str()), Some(old.as_str())] {
            let (status, answer) = server
                .send(Method::POST, RENEWAL_PATH, token, renew())
                .await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
        }
        drop(full);
        // The device's places do not hold it up.
        let places = &server.state.limits.requests_by_device;
        let _busy: Vec<_> = (0..MAX_REQUESTS_PER_DEVICE)
            .map(|_| places.hold(pc_id).unwrap())
            .collect();
        let (status, answer) = server
            .send(Method::POST, RENEWAL_PATH, Some(&old), renew())
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    #[sqlx::test]
    async fn gone_device_holds_no_account_place(db: PgPool) {
        // Renewals with its last token, while the account's places are taken.
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let phone = server.add_device(&anna, "phone-anna").await;
        sqlx::query("DELETE FROM cloud_devices WHERE client_device_id = $1")
            .bind(tag("phone-anna"))
            .execute(&db)
            .await
            .unwrap();
        let account = server.account_id("anna").await;
        let places = &server.state.limits.requests_by_account;
        let full: Vec<_> = (0..MAX_REQUESTS_PER_ACCOUNT)
            .map(|_| places.hold(account).unwrap())
            .collect();
        let (server, config) = (&server, &server.state.config);
        let renew = |session: &Session| {
            let late = ran_out(config, &session.access);
            let body = json!({ "refresh_token": session.refresh });
            async move {
                server
                    .send(Method::POST, RENEWAL_PATH, Some(&late), Some(body))
                    .await
            }
        };
        let (status, answer) = renew(&phone).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        // A session that goes on counts with its account once it renews.
        let (status, answer) = renew(&pc).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
        drop(full);
        let (status, answer) = renew(&pc).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(places.held(account), 0, "the renewal gave its place back");
        // One with a token still good takes one place of the account too.
        let renewed = Session::of(&answer);
        let _most: Vec<_> = (1..MAX_REQUESTS_PER_ACCOUNT)
            .map(|_| places.hold(account).unwrap())
            .collect();
        let body = json!({ "refresh_token": renewed.refresh });
        let (status, answer) = server
            .send(
                Method::POST,
                RENEWAL_PATH,
                Some(&renewed.access),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    /// A renewal as an app writes it to its connection, with `token`, the
    /// request id `id` and `body`.
    fn written_renewal(token: &str, id: Option<&str>, body: &str) -> String {
        let id = id.map_or_else(String::new, |id| format!("idempotency-key: \"{id}\"\r\n"));
        format!(
            "POST {RENEWAL_PATH} HTTP/1.1\r\nhost: vaultime\r\nauthorization: Bearer {token}\r\n\
             {id}content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    #[sqlx::test]
    async fn unread_refusal_ends_connection(db: PgPool) {
        // Of renewals no account answers for, as the tokens of one account's
        // many devices could else hold every connection for a minute.
        let server = Server::new(db);
        let pc = server.sign_up_device(&NewAccount::new("anna")).await;
        let made_up = json!({ "refresh_token": "made-up" }).to_string();
        for (id, body) in [
            (None, made_up.as_str()),
            (Some(new_id()), made_up.as_str()),
            (None, "no renewal"),
        ] {
            let renewal = written_renewal(&pc.access, id.as_deref(), body);
            // Its buffer holds less than one answer.
            let mut app = server.connect(64);
            let closed = async { while app.write_all(renewal.as_bytes()).await.is_ok() {} };
            let closed = tokio::time::timeout(std::time::Duration::from_secs(10), closed).await;
            assert!(closed.is_ok(), "{renewal}");
        }
    }

    #[sqlx::test]
    async fn resent_renewal_counts_with_account(db: PgPool) {
        // Also while the server answers it with the answer it kept.
        let server = Server::new(db);
        let pc = server.sign_up_device(&NewAccount::new("anna")).await;
        let account = server.account_id("anna").await;
        let places = &server.state.limits.requests_by_account;
        let body = json!({ "refresh_token": pc.refresh }).to_string();
        let id = new_id();
        let renewal = written_renewal(&pc.access, Some(&id), &body);
        let mut held: Vec<_> = (1..MAX_REQUESTS_PER_ACCOUNT)
            .map(|_| places.hold(account).unwrap())
            .collect();
        for wanted in [StatusCode::OK, StatusCode::TOO_MANY_REQUESTS] {
            // A first send and a resend take one place each.
            let mut app = server.connect(64 * 1024);
            app.write_all(renewal.as_bytes()).await.unwrap();
            let mut answer = [0_u8; 12];
            app.read_exact(&mut answer).await.unwrap();
            let answer = String::from_utf8_lossy(&answer).into_owned();
            assert_eq!(answer, format!("HTTP/1.1 {}", wanted.as_str()));
            drop(app);
            while let Some(place) = places.hold(account) {
                held.push(place);
            }
        }
    }

    #[sqlx::test]
    async fn every_name_gets_settings(db: PgPool) {
        // Unknown names and accounts of 0.7 get made up ones, others their own.
        let server = Server::new(db.clone());
        let ask = |name: &str| json!({ "username": name });
        let (status, unknown) = server
            .send(Method::POST, "/v2/auth/params", None, Some(ask("Nobody ")))
            .await;
        assert_eq!(status, StatusCode::OK, "{unknown}");
        assert_eq!(unknown["memory_kib"], DEFAULT_KDF_MEMORY_KIB);
        let (_, again) = server
            .send(Method::POST, "/v2/auth/params", None, Some(ask("nobody")))
            .await;
        assert_eq!(
            again, unknown,
            "a name gets the same made-up settings each time"
        );

        // An account from 0.7 has no keys and looks like no account at all.
        server.old_account("player@example.com").await;
        let (_, old) = server
            .send(
                Method::POST,
                "/v2/auth/params",
                None,
                Some(ask("player@example.com")),
            )
            .await;
        assert_eq!(old["memory_kib"], DEFAULT_KDF_MEMORY_KIB);

        sqlx::query(
            "INSERT INTO cloud_account_keys (account_id, kdf_salt, kdf_memory_kib, kdf_passes,
                 kdf_lanes, login_hash, recovery_hash, password_wrap, recovery_wrap, key_id,
                 signing_key)
             SELECT id, '00112233445566778899aabbccddeeff', 131072, 4, 2, '', '', '', '', '', ''
             FROM cloud_accounts WHERE username = 'player@example.com'",
        )
        .execute(&db)
        .await
        .unwrap();
        let (_, stored) = server
            .send(
                Method::POST,
                "/v2/auth/params",
                None,
                Some(ask("Player@Example.com")),
            )
            .await;
        assert_eq!(
            stored,
            json!({ "salt": "00112233445566778899aabbccddeeff", "memory_kib": 131072, "passes": 4, "lanes": 2 })
        );

        let (status, _) = server
            .send(Method::POST, "/v2/auth/params", None, Some(ask("  ")))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
