// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A new password, with the recovery key or from a signed-in device, and a
//! new recovery key. Every change is signed by the account's signing key,
//! which only an app that opened the account key holds.

use std::net::SocketAddr;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use serde::de::DeserializeOwned;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::AppState;
use crate::auth::DeviceSession;
use crate::challenges::{Purpose, issue, signed_by_account};
use crate::error::{AppError, AppResult};
use crate::keys::{LoginKind, check_wrap, login_hash, same_hash, sign_in_name};
use crate::limits::client_key;
use crate::models::{
    ChallengeResponse, NewPasswordRequest, NewRecoveryKeyRequest, RecoverRequest, RecoveryResponse,
};

/// A challenge for a change the device is about to sign.
pub async fn challenge(
    session: DeviceSession,
    State(state): State<AppState>,
) -> AppResult<Json<ChallengeResponse>> {
    let challenge = issue(&state.db, session.account_id, Purpose::Change).await?;
    Ok(Json(ChallengeResponse { challenge }))
}

/// Checks a recovery login key. A right one gets the account key wrapped by
/// the recovery key and a challenge that may only set a new password. The
/// key is random and long, so it never waits after wrong tries like a
/// password does, and a forgotten password never locks the owner out.
pub async fn recover(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<RecoverRequest>,
) -> AppResult<Json<RecoveryResponse>> {
    let name = sign_in_name(&payload.username)?;
    let client = client_key(peer, &headers);
    let name_and_client = format!("{name} {client}");
    let limits = &state.limits;
    if !limits.auth_by_client.allow(&client)
        || limits
            .failures_by_email_and_client
            .blocked(&name_and_client)
    {
        return Err(AppError::too_many_requests());
    }
    let presented = login_hash(&LoginKind::Recovery, &payload.recovery_login_key)?;
    let row = sqlx::query_as::<_, (Uuid, String, String, String)>(
        "SELECT a.id, k.recovery_hash, k.recovery_wrap, k.key_id
         FROM cloud_accounts a
         JOIN cloud_account_keys k ON k.account_id = a.id
         WHERE a.username = $1 AND a.access_state = 'active'",
    )
    .bind(&name)
    .fetch_optional(&state.db)
    .await?;
    let Some((account_id, _, recovery_wrap, key_id)) =
        row.filter(|row| same_hash(&row.1, &presented))
    else {
        limits.failures_by_email_and_client.record(&name_and_client);
        return Err(AppError::unauthorized("invalid username or recovery key"));
    };
    let challenge = issue(&state.db, account_id, Purpose::Recovery).await?;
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
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let payload: NewPasswordRequest = parse(&body)?;
    let mut tx = state.db.begin().await?;
    let account_id = signed_by_account(
        &mut tx,
        &headers,
        (method.as_str(), uri.path()),
        &body,
        Purpose::Recovery,
    )
    .await?;
    set_password(&mut tx, account_id, &payload, None).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sets a new password from a signed-in device. The device's own session
/// stays, the others end when the player asks for it.
pub async fn new_password(
    session: DeviceSession,
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let payload: NewPasswordRequest = parse(&body)?;
    let mut tx = state.db.begin().await?;
    signed_by_session(&mut tx, &session, &headers, (&method, &uri), &body).await?;
    set_password(
        &mut tx,
        session.account_id,
        &payload,
        Some(session.family_id),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Replaces the recovery key from a signed-in device, as when the saved one
/// was lost. The old one stops working.
pub async fn new_recovery_key(
    session: DeviceSession,
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let payload: NewRecoveryKeyRequest = parse(&body)?;
    let recovery_hash = login_hash(&LoginKind::Recovery, &payload.recovery_login_key)?;
    check_wrap("recovery_wrap", &payload.recovery_wrap)?;
    let mut tx = state.db.begin().await?;
    signed_by_session(&mut tx, &session, &headers, (&method, &uri), &body).await?;
    sqlx::query(
        "UPDATE cloud_account_keys
         SET recovery_hash = $2, recovery_wrap = $3, updated_at = NOW()
         WHERE account_id = $1",
    )
    .bind(session.account_id)
    .bind(recovery_hash)
    .bind(&payload.recovery_wrap)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Checks a change a signed-in device signed over one of its account's
/// challenges.
async fn signed_by_session(
    tx: &mut Transaction<'_, Postgres>,
    session: &DeviceSession,
    headers: &HeaderMap,
    (method, uri): (&Method, &Uri),
    body: &[u8],
) -> AppResult<()> {
    let account_id = signed_by_account(
        tx,
        headers,
        (method.as_str(), uri.path()),
        body,
        Purpose::Change,
    )
    .await?;
    if account_id != session.account_id {
        return Err(AppError::forbidden(
            "the request is not signed by the account",
        ));
    }
    Ok(())
}

/// Stores how the new password is stretched, its login key and the account
/// key it wraps, and ends the other sessions when asked. `keep` is the
/// session that asked, which stays.
async fn set_password(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    payload: &NewPasswordRequest,
    keep: Option<Uuid>,
) -> AppResult<()> {
    payload.kdf.check()?;
    let login = login_hash(&LoginKind::Password, &payload.login_key)?;
    check_wrap("password_wrap", &payload.password_wrap)?;
    sqlx::query(
        "UPDATE cloud_account_keys
         SET kdf_salt = $2, kdf_memory_kib = $3, kdf_passes = $4, kdf_lanes = $5,
             login_hash = $6, password_wrap = $7, updated_at = NOW()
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

    use crate::testing::{NewAccount, Server, error_of};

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
    async fn the_recovery_key_sets_a_new_password_and_may_end_every_session(db: PgPool) {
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
        let phone = json!({ "client_device_id": "phone", "device_name": "Phone", "platform": "android", "app_version": "0.8.0" });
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
    async fn a_wrong_recovery_key_fails_like_an_unknown_name_and_never_waits(db: PgPool) {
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
    async fn a_signed_in_device_changes_the_password_and_the_recovery_key(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = signed_up(&server, "anna").await;
        let (_, other) = signed_up(&server, "ben").await;

        let challenge_of = |access: String| {
            let server = &server;
            async move {
                let (_, answer) = server
                    .send(Method::GET, "/v2/account/challenge", Some(&access), None)
                    .await;
                answer["challenge"].as_str().unwrap().to_owned()
            }
        };
        // A challenge of another account signs nothing here.
        let foreign = challenge_of(other.clone()).await;
        let (body, login_key) = new_password("anna again", true);
        let signature = anna.sign_change(&foreign, "POST", "/v2/account/password", &body);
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
}
