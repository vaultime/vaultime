// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A new password and a new recovery key from a signed-in device. Every change is signed by the account's signing key,
//! which only an app that opened the account key holds.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use serde::de::DeserializeOwned;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::AppState;
use crate::auth::DeviceSession;
use crate::challenges::{Purpose, issue, signed_by_account};
use crate::error::{AppError, AppResult};
use crate::keys::{LoginKind, check_wrap, login_hash};
use crate::models::{ChallengeResponse, NewPasswordRequest, NewRecoveryKeyRequest};

/// A challenge for a change the device is about to sign.
pub async fn challenge(
    session: DeviceSession,
    State(state): State<AppState>,
) -> AppResult<Json<ChallengeResponse>> {
    let challenge = issue(&state.db, session.account_id, Purpose::Change).await?;
    Ok(Json(ChallengeResponse { challenge }))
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

    use crate::testing::{NewAccount, Server};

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
        let stored: String = sqlx::query_scalar(
            "SELECT k.recovery_wrap FROM cloud_account_keys k
             JOIN cloud_accounts a ON a.id = k.account_id WHERE a.username = 'anna'",
        )
        .fetch_one(&server.db)
        .await
        .unwrap();
        assert_eq!(stored, "dd".repeat(72));
    }
}
