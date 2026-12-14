// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A new password, with the recovery key or from a signed-in device, and a
//! new recovery key. Every change is signed by the account's signing key,
//! which only an app that opened the account key holds. One from a device
//! also proves the current password, so whoever reaches an unlocked device
//! cannot lock its owner out.

use std::net::SocketAddr;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use serde::de::DeserializeOwned;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::links;
use crate::AppState;
use crate::auth::DeviceSession;
use crate::challenges::{
    Lock, Purpose, Signed, end_all, issue, issue_for_session, signed_by_account, signed_by_session,
};
use crate::constants::REPLAY_VERSION;
use crate::error::{AppError, AppResult};
use crate::failures;
use crate::keys::{LoginKind, check_key_id, check_wrap, login_hash, same_hash, sign_in_name};
use crate::limits::{Client, Ladder, LimitKey, Proved, client_key};
use crate::models::{
    ChallengeResponse, DeviceNewPasswordRequest, KeyChangeProof, NewPasswordRequest,
    NewRecoveryKeyRequest, RecoverRequest, RecoveryResponse,
};
use crate::replay::Replay;

/// Why a change of keys whose current password is wrong is refused.
const WRONG_PASSWORD: &str = "the current password is wrong";

/// Why a change of keys that wraps another key than the account's is refused.
const OTHER_KEY: &str =
    "this device holds another key than the account's, so sign out and sign in again";

/// A challenge for a change the device is about to sign.
pub async fn challenge(
    session: DeviceSession,
    State(state): State<AppState>,
    Client(client): Client,
) -> AppResult<Json<ChallengeResponse>> {
    let challenge = issue_for_session(&state, &session, &client).await?;
    Ok(Json(ChallengeResponse {
        challenge,
        replay: REPLAY_VERSION,
    }))
}

/// Checks a recovery login key. A right one gets the account key wrapped by
/// the recovery key and a challenge that may only set a new password. The
/// key is random and long, so wrong tries never make the name wait as a
/// password's do, and they count apart from the password's at each address,
/// so a forgotten password never locks the owner out.
pub async fn recover(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<RecoverRequest>,
) -> AppResult<Json<RecoveryResponse>> {
    let name = sign_in_name(&payload.username)?;
    let presented = login_hash(&LoginKind::Recovery, &payload.recovery_login_key)?;
    let client = client_key(&state.config, peer, &headers);
    let limits = &state.limits;
    if !limits.auth_by_client.allow(&client) || !limits.try_recovery(&name, &client) {
        return Err(AppError::too_many_requests());
    }
    // Read after the account's lock, in a statement of its own, so the
    // challenge carries the generation of the very recovery key it checked.
    let mut tx = state.db.begin().await?;
    sqlx::query("SELECT 1 FROM cloud_accounts WHERE username = $1 FOR SHARE")
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query_as::<_, (Uuid, String, String, String, String, i64)>(
        "SELECT a.id, a.access_state, k.recovery_hash, k.recovery_wrap, k.key_id, k.key_generation
         FROM cloud_accounts a
         JOIN cloud_account_keys k ON k.account_id = a.id
         WHERE a.username = $1",
    )
    .bind(&name)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((account_id, access_state, _, recovery_wrap, key_id, generation)) =
        row.filter(|row| same_hash(&row.2, &presented))
    else {
        return Err(AppError::unauthorized("invalid username or recovery key"));
    };
    let challenge = if access_state == "active" {
        Some(issue(&mut tx, account_id, Purpose::Recovery, generation).await?)
    } else {
        None
    };
    tx.commit().await?;
    failures::forget(&state.db, &failures::name_key(&state.config, &name)).await?;
    limits.signed_in(&name, &client, Proved::RecoveryKey);
    let challenge = challenge.ok_or_else(|| AppError::forbidden("this account is locked"))?;
    Ok(Json(RecoveryResponse {
        account_id,
        challenge,
        recovery_wrap,
        key_id,
    }))
}

/// Sets a new password with the recovery key, signed over the recovery's
/// challenge. Every session may be ended with it.
pub async fn recovered_password(
    State(state): State<AppState>,
    replay: Replay,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let payload: NewPasswordRequest = parse(&body)?;
    let signed = signed_by_account(
        &state.db,
        &headers,
        (method.as_str(), uri.path()),
        &body,
        Purpose::Recovery,
    )
    .await?;
    let mut tx = state.db.begin().await?;
    set_password(&mut tx, &signed, &payload, None, None).await?;
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sets a new password from a signed-in device that proves the current
/// one. The device's own session stays, the others end when the player asks
/// for it.
pub async fn new_password(
    session: DeviceSession,
    State(state): State<AppState>,
    Client(client): Client,
    replay: Replay,
    (method, uri): (Method, Uri),
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let payload: DeviceNewPasswordRequest = parse(&body)?;
    let signed = signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;
    let current = CurrentPassword::counted(&state, &client, &session, &payload.proof).await?;
    let mut tx = state.db.begin().await?;
    set_password(
        &mut tx,
        &signed,
        &payload.password,
        Some(session.family_id),
        Some(&current),
    )
    .await?;
    current.passed(&state, &mut tx).await?;
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The current password a change of keys from a device proves, counted as
/// a sign-in try at the account's name before it is checked, as a sign-in
/// is, by the session that asks, so no flood from its network stops it.
pub(super) struct CurrentPassword {
    presented: String,
    key_id: String,
    name: String,
    client: LimitKey,
}

impl CurrentPassword {
    pub(super) async fn counted(
        state: &AppState,
        client: &Ladder,
        session: &DeviceSession,
        proof: &KeyChangeProof,
    ) -> AppResult<Self> {
        // Before the try counts, as for a sign-in.
        let presented = login_hash(&LoginKind::Password, &proof.current_login_key)?;
        check_key_id(&proof.key_id)?;
        let name =
            sqlx::query_scalar::<_, String>("SELECT username FROM cloud_accounts WHERE id = $1")
                .bind(session.account_id)
                .fetch_one(&state.db)
                .await?;
        let client = LimitKey::of(&session.family_id.to_string(), client);
        let limits = &state.limits;
        if !limits.auth_by_client.allow(&client) {
            return Err(AppError::too_many_requests());
        }
        limits.try_sign_in(&name, &client)?;
        failures::attempt(&state.db, &failures::name_key(&state.config, &name)).await?;
        Ok(Self {
            presented,
            key_id: proof.key_id.trim().to_ascii_lowercase(),
            name,
            client,
        })
    }

    /// Checks the password and the key against the account's keys, which
    /// `tx` reads after it took the account's lock.
    pub(super) async fn check(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        account_id: Uuid,
    ) -> AppResult<()> {
        let (login_hash, key_id) = sqlx::query_as::<_, (String, String)>(
            "SELECT login_hash, key_id FROM cloud_account_keys WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_one(&mut **tx)
        .await?;
        if !same_hash(&login_hash, &self.presented) {
            return Err(AppError::wrong_password(WRONG_PASSWORD));
        }
        if !key_id.eq_ignore_ascii_case(&self.key_id) {
            return Err(AppError::conflict(OTHER_KEY));
        }
        Ok(())
    }

    /// Forgets the tries at the name in `tx`, the change's own transaction,
    /// as a right password at a sign-in does, so a change that committed
    /// never answers with an error of the count. The password was right, so
    /// the address gets its tries back also where the change then fails.
    pub(super) async fn passed(
        &self,
        state: &AppState,
        tx: &mut Transaction<'_, Postgres>,
    ) -> AppResult<()> {
        failures::forget(&mut **tx, &failures::name_key(&state.config, &self.name)).await?;
        state
            .limits
            .signed_in(&self.name, &self.client, Proved::Password);
        Ok(())
    }
}

/// Replaces the recovery key from a signed-in device that proves the
/// current password, as when the saved one was lost. The old one stops
/// working.
pub async fn new_recovery_key(
    session: DeviceSession,
    State(state): State<AppState>,
    Client(client): Client,
    replay: Replay,
    (method, uri): (Method, Uri),
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let payload: NewRecoveryKeyRequest = parse(&body)?;
    let recovery_hash = login_hash(&LoginKind::Recovery, &payload.recovery_login_key)?;
    check_wrap("recovery_wrap", &payload.recovery_wrap)?;
    let signed = signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;
    let current = CurrentPassword::counted(&state, &client, &session, &payload.proof).await?;
    let mut tx = state.db.begin().await?;
    signed.hold(&mut tx, Lock::Update).await?;
    current.check(&mut tx, session.account_id).await?;
    sqlx::query(
        "UPDATE cloud_account_keys
         SET recovery_hash = $2, recovery_wrap = $3, key_generation = key_generation + 1
         WHERE account_id = $1",
    )
    .bind(session.account_id)
    .bind(recovery_hash)
    .bind(&payload.recovery_wrap)
    .execute(&mut *tx)
    .await?;
    end_all(&mut *tx, session.account_id).await?;
    links::end_all(&mut *tx, session.account_id).await?;
    current.passed(&state, &mut tx).await?;
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stores how the new password is stretched, its login key and the account
/// key it wraps, ends sign-ins and links begun with the old one, and ends
/// the other sessions when asked. `keep` is the session that asked, which
/// stays.
async fn set_password(
    tx: &mut Transaction<'_, Postgres>,
    signed: &Signed,
    payload: &NewPasswordRequest,
    keep: Option<Uuid>,
    current: Option<&CurrentPassword>,
) -> AppResult<()> {
    payload.kdf.check()?;
    let login = login_hash(&LoginKind::Password, &payload.login_key)?;
    check_wrap("password_wrap", &payload.password_wrap)?;
    let account_id = signed.account_id;
    // Also waits for refreshes of this account to finish, so signing the
    // others out sees the tokens they just handed out.
    signed.hold(tx, Lock::Update).await?;
    if let Some(current) = current {
        current.check(tx, account_id).await?;
    }
    sqlx::query(
        "UPDATE cloud_account_keys
         SET kdf_salt = $2, kdf_memory_kib = $3, kdf_passes = $4, kdf_lanes = $5,
             login_hash = $6, password_wrap = $7, key_generation = key_generation + 1
         WHERE account_id = $1",
    )
    .bind(account_id)
    .bind(&payload.kdf.salt)
    .bind(payload.kdf.memory_kib)
    .bind(payload.kdf.passes)
    .bind(payload.kdf.lanes)
    .bind(login)
    .bind(&payload.password_wrap)
    .execute(&mut **tx)
    .await?;
    end_all(&mut **tx, account_id).await?;
    links::end_all(&mut **tx, account_id).await?;
    if payload.sign_out_others {
        sqlx::query(
            "UPDATE cloud_refresh_tokens SET revoked_at = NOW()
             WHERE account_id = $1 AND revoked_at IS NULL
               AND family_id IS DISTINCT FROM $2",
        )
        .bind(account_id)
        .bind(keep)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> AppResult<T> {
    serde_json::from_slice(body)
        .map_err(|error| AppError::bad_request(format!("the request is not readable: {error}")))
}

#[cfg(all(test, feature = "db-tests"))]
mod tests {
    use axum::http::{Method, StatusCode};
    use serde_json::{Value, json};
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::challenges::KEYS_CHANGED;
    use crate::constants::{
        CHALLENGES_PER_WINDOW_PER_SESSION, LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT,
        MAX_OPEN_CHALLENGES_PER_SESSION,
    };
    use crate::keys::{LoginKind, login_hash};
    use crate::testing::{
        NewAccount, Server, allow_deletes, error_of, key_change, new_id, refuse_deletes, tag,
        until_held_up,
    };

    /// What the app sends for a new password made from `seed`.
    fn new_password(seed: &str, sign_out_others: bool) -> (Value, String) {
        let next = NewAccount::new(seed);
        let body = json!({
            "kdf": next.body()["kdf"],
            "login_key": next.login_key(),
            "password_wrap": "cc".repeat(72),
            "sign_out_others": sign_out_others,
        });
        (body, next.login_key())
    }

    async fn signed_up(server: &Server, name: &str) -> (NewAccount, String) {
        let account = NewAccount::new(name);
        let (_, session) = server
            .sign_up_with_keys(&account, account.signature_of_body())
            .await;
        (
            account,
            session["access_token"].as_str().unwrap().to_owned(),
        )
    }

    #[sqlx::test]
    async fn keys_keep_no_change_time(db: PgPool) {
        // Nothing reads when a password or recovery key last changed.
        let columns: Vec<String> = sqlx::query_scalar(
            "SELECT column_name::TEXT FROM information_schema.columns
             WHERE table_name = 'cloud_account_keys' ORDER BY column_name",
        )
        .fetch_all(&db)
        .await
        .unwrap();
        assert!(
            !columns.iter().any(|column| column == "updated_at"),
            "{columns:?}"
        );
    }

    #[sqlx::test]
    async fn challenge_names_replay(db: PgPool) {
        let server = Server::new(db);
        let (_, access) = signed_up(&server, "anna").await;
        let (status, answer) = server
            .send(Method::GET, "/v2/account/challenge", Some(&access), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["replay"], 1);
        let (_, health) = server.send(Method::GET, "/healthz", None, None).await;
        assert_eq!(health["replay"], 1);
    }

    #[sqlx::test]
    async fn recovered_password_replays(db: PgPool) {
        // The resend reaches no spent challenge and changes nothing again.
        let server = Server::new(db);
        let (anna, _) = signed_up(&server, "anna").await;
        let recover =
            json!({ "username": "anna", "recovery_login_key": anna.recovery_login_key() });
        let (_, begun) = server
            .send(Method::POST, "/v2/auth/recover", None, Some(recover))
            .await;
        let challenge = begun["challenge"].as_str().unwrap();
        let path = "/v2/auth/recover/password";
        let (body, login_key) = new_password("anna again", true);
        let signature = anna.sign_change(challenge, "POST", path, &body);
        let id = new_id();
        let send = || {
            let signed = (None, Some(signature.as_str()));
            server.request(Method::POST, path, signed, Some(&body), Some(&id))
        };
        let first = send().await;
        assert_eq!(first.status, StatusCode::NO_CONTENT, "{}", first.body);
        let resent = send().await;
        assert_eq!(resent.status, StatusCode::NO_CONTENT);
        assert!(resent.replayed());
        let (status, _) = server.log_in("anna", &login_key).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[sqlx::test]
    async fn recovery_key_sets_new_password(db: PgPool) {
        // Its challenge sets nothing else, and here every session ends.
        let server = Server::new(db);
        let (anna, access) = signed_up(&server, "anna").await;
        let (status, answer) = server
            .send(
                Method::POST,
                "/v2/auth/recover",
                None,
                Some(
                    json!({ "username": "anna", "recovery_login_key": anna.recovery_login_key() }),
                ),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["recovery_wrap"], anna.body()["recovery_wrap"]);
        let challenge = answer["challenge"].as_str().unwrap();

        // The recovery's challenge sets a password and nothing else.
        let phone = json!({ "client_device_id": tag("phone"), "device_name": "Phone", "platform": "android", "app_version": "0.8.0" });
        let wrong_use = anna.sign_change(challenge, "POST", "/v2/devices/register", &phone);
        let (status, _) = server
            .send_signed(
                Method::POST,
                "/v2/devices/register",
                None,
                &phone,
                wrong_use,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (_, answer) = server
            .send(
                Method::POST,
                "/v2/auth/recover",
                None,
                Some(
                    json!({ "username": "anna", "recovery_login_key": anna.recovery_login_key() }),
                ),
            )
            .await;
        let challenge = answer["challenge"].as_str().unwrap();
        let (body, login_key) = new_password("anna again", true);
        let signature = anna.sign_change(challenge, "POST", "/v2/auth/recover/password", &body);
        let (status, answer) = server
            .send_signed(
                Method::POST,
                "/v2/auth/recover/password",
                None,
                &body,
                signature,
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");

        let (status, _) = server.log_in("anna", &anna.login_key()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "the old password is gone");
        let (status, _) = server.log_in("anna", &login_key).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = server
            .send(Method::GET, "/v2/devices", Some(&access), None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "every session ended");
    }

    #[sqlx::test]
    async fn wrong_recovery_key_fails_alike(db: PgPool) {
        // It fails as an unknown name does, and never counts toward a wait.
        let server = Server::new(db.clone());
        signed_up(&server, "anna").await;
        let wrong = NewAccount::new("ben").recovery_login_key();
        for name in ["anna", "nobody"] {
            let (status, answer) = server
                .send(
                    Method::POST,
                    "/v2/auth/recover",
                    None,
                    Some(json!({ "username": name, "recovery_login_key": wrong })),
                )
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
            assert_eq!(error_of(&answer).1, "invalid username or recovery key");
        }
        let counted: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_sign_in_failures")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(counted, 0);
    }

    #[sqlx::test]
    async fn locked_account_recovery_reads_locked(db: PgPool) {
        // Only the right recovery key learns it, a wrong one fails as usual.
        let server = Server::new(db);
        let (anna, _) = signed_up(&server, "anna").await;
        sqlx::query("UPDATE cloud_accounts SET access_state = 'locked'")
            .execute(&server.db)
            .await
            .unwrap();
        let recover = |key: String| {
            let server = &server;
            async move {
                let body = json!({ "username": "anna", "recovery_login_key": key });
                server
                    .send(Method::POST, "/v2/auth/recover", None, Some(body))
                    .await
            }
        };
        let (status, answer) = recover(anna.recovery_login_key()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_of(&answer).1, "this account is locked");
        let (status, _) = recover(NewAccount::new("ben").recovery_login_key()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn wrong_passwords_spare_recovery_key(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        server.sign_up_device(&anna).await;
        let login = |key: String| json!({ "username": "anna", "login_key": key });
        let from_home = |path: &'static str, body: Value| {
            let server = &server;
            async move { server.send_from("10.0.0.1", Method::POST, path, body).await }
        };
        for _ in 0..LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT {
            from_home("/v2/auth/login", login("00".repeat(32))).await;
        }
        let (status, _) = from_home("/v2/auth/login", login(anna.login_key())).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

        // A right recovery key gives the password its tries back too.
        let recover =
            json!({ "username": "anna", "recovery_login_key": anna.recovery_login_key() });
        let (status, answer) = from_home("/v2/auth/recover", recover).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let (status, _) = from_home("/v2/auth/login", login(anna.login_key())).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[sqlx::test]
    async fn device_changes_password_and_recovery(db: PgPool) {
        // Another account's challenge changes nothing, and the device stays signed in.
        let server = Server::new(db);
        let (anna, desk) = signed_up(&server, "anna").await;
        let (ben, other) = signed_up(&server, "ben").await;

        let challenge_of = |access: String| {
            let server = &server;
            async move {
                let (_, answer) = server
                    .send(Method::GET, "/v2/account/challenge", Some(&access), None)
                    .await;
                answer["challenge"].as_str().unwrap().to_owned()
            }
        };
        // Another account's challenge, signed by that account, changes
        // nothing here.
        let foreign = challenge_of(other.clone()).await;
        let (body, login_key) = new_password("anna again", true);
        let body = anna.proven(body, &anna.login_key());
        let signature = ben.sign_change(&foreign, "POST", "/v2/account/password", &body);
        let (status, _) = server
            .send_signed(
                Method::POST,
                "/v2/account/password",
                Some(&desk),
                &body,
                signature,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let challenge = challenge_of(desk.clone()).await;
        let signature = anna.sign_change(&challenge, "POST", "/v2/account/password", &body);
        let (status, answer) = server
            .send_signed(
                Method::POST,
                "/v2/account/password",
                Some(&desk),
                &body,
                signature,
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        let (status, _) = server.log_in("anna", &login_key).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = server
            .send(Method::GET, "/v2/devices", Some(&desk), None)
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the device that asked stays signed in"
        );

        let fresh = NewAccount::new("anna recovery");
        let body = json!({
            "recovery_login_key": fresh.recovery_login_key(),
            "recovery_wrap": "dd".repeat(72),
        });
        let body = anna.proven(body, &login_key);
        let challenge = challenge_of(desk.clone()).await;
        let signature = anna.sign_change(&challenge, "POST", "/v2/account/recovery", &body);
        let (status, answer) = server
            .send_signed(
                Method::POST,
                "/v2/account/recovery",
                Some(&desk),
                &body,
                signature,
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        let recover = |key: String| json!({ "username": "anna", "recovery_login_key": key });
        let (status, _) = server
            .send(
                Method::POST,
                "/v2/auth/recover",
                None,
                Some(recover(anna.recovery_login_key())),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "the old recovery key is gone"
        );
        let (status, answer) = server
            .send(
                Method::POST,
                "/v2/auth/recover",
                None,
                Some(recover(fresh.recovery_login_key())),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer["recovery_wrap"], "dd".repeat(72));
    }
    #[sqlx::test]
    async fn new_password_ends_begun_challenges(db: PgPool) {
        // Begun sign ins end, other sessions only when the change asks for it.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await.access;
        let phone = server.add_device(&anna, "phone-anna").await.access;
        let (_, begun) = server.log_in("anna", &anna.login_key()).await;
        let challenge = begun["challenge"].as_str().unwrap();
        let path = "/v2/account/password";

        let (body, kept) = new_password("anna kept", false);
        let body = anna.proven(body, &anna.login_key());
        let (status, _) = server.change(&anna, &desk, Method::POST, path, &body).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let devices = |token: String| {
            let server = &server;
            async move {
                server
                    .send(Method::GET, "/v2/devices", Some(&token), None)
                    .await
                    .0
            }
        };
        assert_eq!(devices(phone.clone()).await, StatusCode::OK);
        let tablet = json!({
            "client_device_id": tag("tablet-anna"), "device_name": "Vaultime Android",
            "platform": "android", "app_version": "0.8.0",
        });
        let signature = anna.sign_change(challenge, "POST", "/v2/devices/register", &tablet);
        let (status, _) = server
            .send_signed(
                Method::POST,
                "/v2/devices/register",
                None,
                &tablet,
                signature,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "begun with the old password");

        let (body, alone) = new_password("anna alone", true);
        let body = anna.proven(body, &kept);
        let (status, _) = server.change(&anna, &desk, Method::POST, path, &body).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(devices(phone).await, StatusCode::UNAUTHORIZED);
        assert_eq!(devices(desk.clone()).await, StatusCode::OK);

        // A recovery begun before a new recovery key cannot finish either.
        let recover =
            json!({ "username": "anna", "recovery_login_key": anna.recovery_login_key() });
        let (_, begun) = server
            .send(Method::POST, "/v2/auth/recover", None, Some(recover))
            .await;
        let fresh = NewAccount::new("anna recovery");
        let body = json!({
            "recovery_login_key": fresh.recovery_login_key(),
            "recovery_wrap": "dd".repeat(72),
        });
        let body = anna.proven(body, &alone);
        let (status, _) = server
            .change(&anna, &desk, Method::POST, "/v2/account/recovery", &body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (body, _) = new_password("anna recovered", true);
        let challenge = begun["challenge"].as_str().unwrap();
        let signature = anna.sign_change(challenge, "POST", "/v2/auth/recover/password", &body);
        let (status, _) = server
            .send_signed(
                Method::POST,
                "/v2/auth/recover/password",
                None,
                &body,
                signature,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test]
    async fn password_change_revokes_running_refresh(db: PgPool) {
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await.access;
        let account: Uuid = sqlx::query_scalar("SELECT id FROM cloud_accounts")
            .fetch_one(&db)
            .await
            .unwrap();

        // A refresh holds the account as it hands out a token, as `rotate` does.
        let mut refresh = db.begin().await.unwrap();
        sqlx::query("SELECT id FROM cloud_accounts WHERE id = $1 FOR SHARE")
            .bind(account)
            .execute(&mut *refresh)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO cloud_refresh_tokens (account_id, family_id, token_hash, expires_at)
             VALUES ($1, $2, 'handed out meanwhile', NOW() + INTERVAL '1 day')",
        )
        .bind(account)
        .bind(Uuid::new_v4())
        .execute(&mut *refresh)
        .await
        .unwrap();
        let (body, _) = new_password("anna alone", true);
        let body = anna.proven(body, &anna.login_key());
        let change = server.change(&anna, &desk, Method::POST, "/v2/account/password", &body);
        let finish = async {
            until_held_up(&db).await;
            refresh.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(change, finish);
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");

        let revoked: bool = sqlx::query_scalar(
            "SELECT revoked_at IS NOT NULL FROM cloud_refresh_tokens
             WHERE token_hash = 'handed out meanwhile'",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert!(revoked);
    }

    /// A new recovery key, made from `seed`, as the app sends it.
    fn new_recovery_key(seed: &str) -> Value {
        json!({
            "recovery_login_key": NewAccount::new(seed).recovery_login_key(),
            "recovery_wrap": "dd".repeat(72),
        })
    }

    /// What a device sends to describe itself, a change that leaves the keys.
    fn description() -> Value {
        json!({
            "client_device_id": tag("pc"), "device_name": "PC",
            "platform": "windows", "app_version": "0.8.0",
        })
    }

    #[sqlx::test]
    async fn device_password_needs_proof(db: PgPool) {
        let server = Server::new(db.clone());
        let (anna, desk) = signed_up(&server, "anna").await;
        let path = "/v2/account/password";
        let (body, next) = new_password("anna again", false);
        let tries = || {
            sqlx::query_scalar::<_, i32>("SELECT failures FROM cloud_sign_in_failures")
                .fetch_optional(&db)
        };

        // A wrong password is refused and counts like a wrong sign-in.
        let wrong = anna.proven(body.clone(), &NewAccount::new("ben").login_key());
        let (status, answer) = server
            .change(&anna, &desk, Method::POST, path, &wrong)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(
            error_of(&answer),
            ("wrong_password", "the current password is wrong")
        );
        assert_eq!(tries().await.unwrap(), Some(1));
        // So does a wrap of another key than the account's.
        let mut other = anna.proven(body.clone(), &anna.login_key());
        other["key_id"] = NewAccount::new("ben").body()["key_id"].clone();
        let (status, answer) = server
            .change(&anna, &desk, Method::POST, path, &other)
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        let mut without = body.clone();
        without["key_id"] = anna.body()["key_id"].clone();
        let (status, _) = server
            .change(&anna, &desk, Method::POST, path, &without)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "a proof is needed");
        let (status, _) = server.log_in("anna", &next).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "the password stayed");

        // The right one changes it and gives the tries back.
        let right = anna.proven(body, &anna.login_key());
        let (status, answer) = server
            .change(&anna, &desk, Method::POST, path, &right)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        assert_eq!(tries().await.unwrap(), None);
        let (status, _) = server.log_in("anna", &next).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[sqlx::test]
    async fn recovery_key_needs_proof(db: PgPool) {
        let server = Server::new(db.clone());
        let (anna, desk) = signed_up(&server, "anna").await;
        let path = "/v2/account/recovery";
        let recover = |key: String| {
            server.send(
                Method::POST,
                "/v2/auth/recover",
                None,
                Some(json!({ "username": "anna", "recovery_login_key": key })),
            )
        };
        let body = new_recovery_key("anna's new key");
        let wrong = anna.proven(body.clone(), &NewAccount::new("ben").login_key());
        let (status, answer) = server
            .change(&anna, &desk, Method::POST, path, &wrong)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_of(&answer).0, "wrong_password");
        let (status, _) = server.change(&anna, &desk, Method::POST, path, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "a proof is needed");
        assert_eq!(recover(anna.recovery_login_key()).await.0, StatusCode::OK);

        let right = anna.proven(body.clone(), &anna.login_key());
        let (status, answer) = server
            .change(&anna, &desk, Method::POST, path, &right)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        let fresh = body["recovery_login_key"].as_str().unwrap().to_owned();
        assert_eq!(recover(fresh).await.0, StatusCode::OK);
    }

    #[sqlx::test]
    async fn key_change_answers_what_committed(db: PgPool) {
        let server = Server::new(db.clone());
        let (anna, desk) = signed_up(&server, "anna").await;
        let tries = "cloud_sign_in_failures";

        // The count of tries fails to go, as when the database restarts.
        refuse_deletes(&db, tries).await;
        let (body, next) = new_password("anna again", false);
        let body = anna.proven(body, &anna.login_key());
        let (status, _) = server
            .change(&anna, &desk, Method::POST, "/v2/account/password", &body)
            .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        allow_deletes(&db, tries).await;
        let (status, _) = server.log_in("anna", &next).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "the password stayed");

        refuse_deletes(&db, tries).await;
        let body = anna.proven(new_recovery_key("anna's new key"), &anna.login_key());
        let (status, _) = server
            .change(&anna, &desk, Method::POST, "/v2/account/recovery", &body)
            .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        allow_deletes(&db, tries).await;
        let recover =
            json!({ "username": "anna", "recovery_login_key": anna.recovery_login_key() });
        let (status, _) = server
            .send(Method::POST, "/v2/auth/recover", None, Some(recover))
            .await;
        assert_eq!(status, StatusCode::OK, "the recovery key stayed");
    }

    #[sqlx::test]
    async fn key_changes_count_generation(db: PgPool) {
        let server = Server::new(db.clone());
        let (anna, desk) = signed_up(&server, "anna").await;
        let generation = || {
            sqlx::query_scalar::<_, i64>("SELECT key_generation FROM cloud_account_keys")
                .fetch_one(&db)
        };
        server.add_device(&anna, "phone").await;
        let (status, _) = server
            .change(
                &anna,
                &desk,
                Method::POST,
                "/v2/devices/current",
                &description(),
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            generation().await.unwrap(),
            0,
            "a sign-in and a change keep it"
        );

        let (body, again) = new_password("anna again", false);
        let body = anna.proven(body, &anna.login_key());
        let (status, _) = server
            .change(&anna, &desk, Method::POST, "/v2/account/password", &body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(generation().await.unwrap(), 1);
        let recovery = anna.proven(new_recovery_key("anna's new key"), &again);
        let (status, _) = server
            .change(
                &anna,
                &desk,
                Method::POST,
                "/v2/account/recovery",
                &recovery,
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(generation().await.unwrap(), 2);
        let (_, answer) = server
            .send(
                Method::POST,
                "/v2/auth/recover",
                None,
                Some(json!({ "username": "anna", "recovery_login_key": recovery["recovery_login_key"] })),
            )
            .await;
        let (body, _) = new_password("anna third", false);
        let challenge = answer["challenge"].as_str().unwrap();
        let signature = anna.sign_change(challenge, "POST", "/v2/auth/recover/password", &body);
        let (status, _) = server
            .send_signed(
                Method::POST,
                "/v2/auth/recover/password",
                None,
                &body,
                signature,
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(generation().await.unwrap(), 3);
    }

    #[sqlx::test]
    async fn stale_recovery_cannot_finish(db: PgPool) {
        let server = Server::new(db.clone());
        let (anna, _) = signed_up(&server, "anna").await;
        let recover = || {
            server.send(
                Method::POST,
                "/v2/auth/recover",
                None,
                Some(
                    json!({ "username": "anna", "recovery_login_key": anna.recovery_login_key() }),
                ),
            )
        };

        // The recovery's challenge is used up while a new recovery key holds
        // the account.
        let (_, answer) = recover().await;
        let (body, _) = new_password("anna again", true);
        let challenge = answer["challenge"].as_str().unwrap();
        let signature = anna.sign_change(challenge, "POST", "/v2/auth/recover/password", &body);
        let change = key_change(&db).await;
        let finish = server.send_signed(
            Method::POST,
            "/v2/auth/recover/password",
            None,
            &body,
            signature,
        );
        let commit = async {
            until_held_up(&db).await;
            change.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(finish, commit);
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(error_of(&answer).1, KEYS_CHANGED);
    }

    #[sqlx::test]
    async fn recovery_waits_for_new_key(db: PgPool) {
        let server = Server::new(db.clone());
        let (anna, _) = signed_up(&server, "anna").await;
        let recover = || {
            server.send(
                Method::POST,
                "/v2/auth/recover",
                None,
                Some(
                    json!({ "username": "anna", "recovery_login_key": anna.recovery_login_key() }),
                ),
            )
        };

        // The old recovery key arrives while the new one is being written.
        let mut change = key_change(&db).await;
        let next = NewAccount::new("anna's new key").recovery_login_key();
        sqlx::query("UPDATE cloud_account_keys SET recovery_hash = $1")
            .bind(login_hash(&LoginKind::Recovery, &next).unwrap())
            .execute(&mut *change)
            .await
            .unwrap();
        let commit = async {
            until_held_up(&db).await;
            change.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(recover(), commit);
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
    }

    #[sqlx::test]
    async fn change_before_new_password_refused(db: PgPool) {
        let server = Server::new(db.clone());
        let (anna, _) = signed_up(&server, "anna").await;
        let laptop = server.add_device(&anna, "laptop").await.access;

        // The laptop's new recovery key, signed while another device's new
        // password holds the account.
        let body = anna.proven(new_recovery_key("the laptop's key"), &anna.login_key());
        let challenge = server.challenge(&laptop).await;
        let signature = anna.sign_change(&challenge, "POST", "/v2/account/recovery", &body);
        let change = key_change(&db).await;
        let late = server.send_signed(
            Method::POST,
            "/v2/account/recovery",
            Some(&laptop),
            &body,
            signature,
        );
        let commit = async {
            until_held_up(&db).await;
            change.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(late, commit);
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        let (status, _) = server
            .send(
                Method::POST,
                "/v2/auth/recover",
                None,
                Some(
                    json!({ "username": "anna", "recovery_login_key": anna.recovery_login_key() }),
                ),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "the recovery key stayed");
    }

    #[sqlx::test]
    async fn open_challenges_per_session(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = signed_up(&server, "anna").await;
        let laptop = server.add_device(&anna, "laptop").await.access;
        server.log_in("anna", &anna.login_key()).await;
        let (stolen, kept) = (
            server.challenge(&laptop).await,
            server.challenge(&laptop).await,
        );
        let mut challenges = Vec::new();
        for _ in 0..=MAX_OPEN_CHALLENGES_PER_SESSION {
            challenges.push(server.challenge(&desk).await);
        }
        let send = |token: &str, challenge: &str| {
            let body = description();
            let signature = anna.sign_change(challenge, "POST", "/v2/devices/current", &body);
            let (server, token) = (&server, token.to_owned());
            async move {
                server
                    .send_signed(
                        Method::POST,
                        "/v2/devices/current",
                        Some(&token),
                        &body,
                        signature,
                    )
                    .await
                    .0
            }
        };
        // Challenges for changes never push out a sign-in's or another
        // session's.
        let open: Vec<(String, i64)> = sqlx::query_as(
            "SELECT purpose, COUNT(*) FROM cloud_challenges GROUP BY purpose ORDER BY purpose",
        )
        .fetch_all(&server.db)
        .await
        .unwrap();
        let expected = [
            ("change", MAX_OPEN_CHALLENGES_PER_SESSION + 2),
            ("sign_in", 1),
        ];
        assert_eq!(
            open,
            expected.map(|(purpose, count)| (purpose.to_owned(), count))
        );
        assert_eq!(send(&desk, &challenges[0]).await, StatusCode::FORBIDDEN);
        assert_eq!(
            send(&desk, challenges.last().unwrap()).await,
            StatusCode::NO_CONTENT
        );
        // A challenge serves only the session that asked for it.
        assert_eq!(send(&desk, &stolen).await, StatusCode::FORBIDDEN);
        assert_eq!(send(&laptop, &kept).await, StatusCode::NO_CONTENT);
    }

    #[sqlx::test]
    async fn challenges_per_session_limited(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = signed_up(&server, "anna").await;
        let laptop = server.add_device(&anna, "laptop").await.access;
        for _ in 0..CHALLENGES_PER_WINDOW_PER_SESSION {
            server.challenge(&desk).await;
        }
        let (status, _) = server
            .send(Method::GET, "/v2/account/challenge", Some(&desk), None)
            .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        server.challenge(&laptop).await;
    }
}
