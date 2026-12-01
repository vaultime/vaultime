// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use chrono::{DateTime, Duration, Utc};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::AppState;
use crate::auth::{
    AuthenticatedAccount, check_password_length, check_signup_code, create_access_token,
    generate_refresh_token, hash_password, hash_refresh_token, normalize_email,
    refresh_token_expiry, run_hash, verify_against_dummy, verify_password,
};
use crate::error::{AppError, AppResult};
use crate::failures;
use crate::limits::client_key;
use crate::models::{
    AccountPasswordRow, AuthResponse, AuthUserResponse, ChangePasswordRequest, LoginRequest,
    LogoutRequest, LogoutResponse, RefreshRequest, RefreshTokenAccountRow, SignUpRequest,
};

/// Why a sign-up is turned away while the server takes no new accounts.
pub(super) const NO_NEW_ACCOUNTS: &str = "this server takes no new accounts";

/// Holds back other sign-ups until `tx` ends, so two at once cannot both
/// take the last place under the cap.
pub(super) async fn lock_sign_ups(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> AppResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('accounts', 0))")
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Whether the server still takes accounts under the operator's cap.
pub(super) async fn below_account_cap<'e>(
    executor: impl PgExecutor<'e>,
    cap: Option<i64>,
) -> AppResult<bool> {
    let Some(cap) = cap else {
        return Ok(true);
    };
    let accounts = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM cloud_accounts")
        .fetch_one(executor)
        .await?;
    Ok(accounts < cap)
}

pub async fn sign_up(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<SignUpRequest>,
) -> AppResult<(StatusCode, Json<AuthResponse>)> {
    let client = client_key(peer, &headers);
    if !state.limits.auth_by_client.allow(&client) {
        return Err(AppError::too_many_requests());
    }
    // Before any lookup or hash, so a closed server tells nothing about its
    // accounts and spends no work.
    if !state.config.open_signups {
        return Err(AppError::forbidden(NO_NEW_ACCOUNTS));
    }
    if let Some(digest) = &state.config.signup_code_digest {
        check_signup_code(digest, payload.signup_code.as_deref())?;
    }
    let email = normalize_email(&payload.email)?;
    check_password_length(&payload.password)?;
    if !below_account_cap(&state.db, state.config.max_accounts).await? {
        return Err(AppError::forbidden(NO_NEW_ACCOUNTS));
    }

    let email_taken = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM cloud_accounts WHERE username = $1)",
    )
    .bind(&email)
    .fetch_one(&state.db)
    .await?;
    if email_taken {
        return Err(AppError::conflict(
            "an account with that email already exists",
        ));
    }

    let password = payload.password;
    let password_hash = run_hash(&state, move || hash_password(&password)).await?;

    // The hash ran before, so the transaction holds its connection only briefly.
    let mut tx = state.db.begin().await?;
    lock_sign_ups(&mut tx).await?;
    if !below_account_cap(&mut *tx, state.config.max_accounts).await? {
        return Err(AppError::forbidden(NO_NEW_ACCOUNTS));
    }
    let account_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO cloud_accounts (username, last_login_at) VALUES ($1, NOW()) RETURNING id",
    )
    .bind(&email)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query("INSERT INTO cloud_account_passwords (account_id, password_hash) VALUES ($1, $2)")
        .bind(account_id)
        .bind(password_hash)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    let session = issue_session(&state, account_id, &email, user_agent(&headers)).await?;

    Ok((StatusCode::CREATED, Json(session)))
}

pub async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<LoginRequest>,
) -> AppResult<Json<AuthResponse>> {
    let email = normalize_email(&payload.email)?;
    let client = client_key(peer, &headers);
    let email_and_client = format!("{email} {client}");
    let limits = &state.limits;
    if !limits.auth_by_client.allow(&client)
        || limits
            .failures_by_name_and_client
            .blocked(&email_and_client)
    {
        return Err(AppError::too_many_requests());
    }
    let failures_key = failures::name_key(&email);
    failures::attempt(&state.db, &failures_key).await?;
    // Only failures count here, a right password forgets the stored count.
    let invalid_credentials = || async {
        limits.failures_by_name_and_client.record(&email_and_client);
        Ok::<_, AppError>(AppError::unauthorized("invalid email or password"))
    };

    let row = sqlx::query_as::<_, AccountPasswordRow>(
        r#"
        SELECT a.id, a.username, a.access_state, p.password_hash
        FROM cloud_accounts a
        JOIN cloud_account_passwords p ON p.account_id = a.id
        WHERE a.username = $1
        "#,
    )
    .bind(&email)
    .fetch_optional(&state.db)
    .await?;
    let password = payload.password;
    let Some(row) = row else {
        run_hash(&state, move || verify_against_dummy(&password)).await?;
        return Err(invalid_credentials().await?);
    };

    // The password is checked first so the access state is only revealed to the owner.
    let stored_hash = row.password_hash.clone();
    if !run_hash(&state, move || verify_password(&password, &stored_hash)).await? {
        return Err(invalid_credentials().await?);
    }
    failures::forget(&state.db, &failures_key).await?;
    if row.access_state != "active" {
        return Err(AppError::forbidden("this account is locked"));
    }

    sqlx::query("UPDATE cloud_accounts SET last_login_at = NOW() WHERE id = $1")
        .bind(row.id)
        .execute(&state.db)
        .await?;

    let session = issue_session(&state, row.id, &row.username, user_agent(&headers)).await?;

    Ok(Json(session))
}

pub async fn refresh(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<RefreshRequest>,
) -> AppResult<Json<AuthResponse>> {
    let client = client_key(peer, &headers);
    if !state.limits.auth_by_client.allow(&client) {
        return Err(AppError::too_many_requests());
    }
    let rotated = rotate(
        &state,
        &payload.refresh_token,
        user_agent(&headers),
        SessionKind::Legacy,
    )
    .await?;
    Ok(Json(auth_response(
        &state,
        rotated.account_id,
        &rotated.username,
        rotated.refresh_token,
        rotated.refresh_expires_at,
    )?))
}

/// Which sessions a refresh renews.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionKind {
    /// Sessions of 0.7, which have no device.
    Legacy,
    /// Sessions from 0.8 on, which belong to a device.
    Device,
}

/// A refresh token that replaced the one presented.
pub(super) struct Rotated {
    pub account_id: Uuid,
    pub username: String,
    pub family_id: Uuid,
    pub device_id: Option<Uuid>,
    pub refresh_token: String,
    pub refresh_expires_at: DateTime<Utc>,
}

/// Replaces a refresh token with a new one of its family.
pub(super) async fn rotate(
    state: &AppState,
    presented: &str,
    user_agent: Option<&str>,
    kind: SessionKind,
) -> AppResult<Rotated> {
    let pepper = &state.config.refresh_token_pepper;
    let presented_hash = hash_refresh_token(presented, pepper);
    let refresh_token = generate_refresh_token()?;
    let refresh_expires_at = refresh_token_expiry();

    let mut tx = state.db.begin().await?;

    let row = sqlx::query_as::<_, RefreshTokenAccountRow>(
        r#"
        SELECT t.id, t.family_id, t.revoked_at, t.replaced_at, t.account_id,
               a.username, a.access_state, t.device_id
        FROM cloud_refresh_tokens t
        JOIN cloud_accounts a ON a.id = t.account_id
        WHERE t.token_hash = $1
          AND t.expires_at > NOW()
        FOR UPDATE OF t FOR SHARE OF a
        "#,
    )
    .bind(&presented_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::unauthorized("refresh token is invalid or expired"))?;
    // A session of the other kind is refused before anything changes.
    if row.device_id.is_some() != (kind == SessionKind::Device) {
        return Err(AppError::unauthorized(
            "refresh token is invalid or expired",
        ));
    }

    // A token that a refresh replaced came back, so someone else holds a copy
    // of this session. Ending the whole family locks both out. Right after
    // the refresh, while its replacement went unused, the app most likely
    // never got the answer, so that replacement goes and this token renews
    // once more. A token that signing out or a password change revoked is
    // only refused.
    let grace = Duration::seconds(state.config.refresh_reuse_grace_secs);
    let retried = match row.replaced_at {
        Some(replaced_at) if replaced_at + grace > Utc::now() => {
            // The replacement still stands, unused, and nobody signed out.
            sqlx::query_scalar::<_, bool>(
                "SELECT NOT EXISTS (
                     SELECT 1 FROM cloud_refresh_tokens
                     WHERE family_id = $1 AND replaced_at > $2
                 ) AND EXISTS (
                     SELECT 1 FROM cloud_refresh_tokens
                     WHERE family_id = $1 AND revoked_at IS NULL
                 )",
            )
            .bind(row.family_id)
            .bind(replaced_at)
            .fetch_one(&mut *tx)
            .await?
        }
        _ => false,
    };
    if retried {
        // Marked as replaced, so the unused token counts as reused should it
        // ever come back, as it would in the hands of someone else.
        sqlx::query(
            "UPDATE cloud_refresh_tokens SET revoked_at = NOW(), replaced_at = NOW()
             WHERE family_id = $1 AND revoked_at IS NULL",
        )
        .bind(row.family_id)
        .execute(&mut *tx)
        .await?;
        tracing::info!(account_id = %row.account_id, "a refresh came again right after it renewed, its unused token was replaced");
    } else if row.replaced_at.is_some() {
        sqlx::query(
            "UPDATE cloud_refresh_tokens SET revoked_at = COALESCE(revoked_at, NOW())
             WHERE family_id = $1",
        )
        .bind(row.family_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        tracing::warn!(account_id = %row.account_id, "a replaced refresh token came back, its session was ended");
        return Err(AppError::unauthorized(
            "refresh token is invalid or expired",
        ));
    }

    if row.revoked_at.is_some() && !retried {
        return Err(AppError::unauthorized(
            "refresh token is invalid or expired",
        ));
    }
    if row.access_state != "active" {
        return Err(AppError::forbidden("this account is locked"));
    }

    // A retried token keeps when it was first replaced, so the grace never
    // grows.
    sqlx::query(
        "UPDATE cloud_refresh_tokens
         SET revoked_at = COALESCE(revoked_at, NOW()), replaced_at = COALESCE(replaced_at, NOW()),
             last_used_at = NOW()
         WHERE id = $1",
    )
    .bind(row.id)
    .execute(&mut *tx)
    .await?;

    insert_refresh_token(
        &mut *tx,
        row.account_id,
        row.family_id,
        &hash_refresh_token(&refresh_token, pepper),
        user_agent,
        refresh_expires_at,
        row.device_id,
    )
    .await?;

    tx.commit().await?;

    Ok(Rotated {
        account_id: row.account_id,
        username: row.username,
        family_id: row.family_id,
        device_id: row.device_id,
        refresh_token,
        refresh_expires_at,
    })
}

pub async fn logout(
    State(state): State<AppState>,
    Json(payload): Json<LogoutRequest>,
) -> AppResult<Json<LogoutResponse>> {
    let hashed = hash_refresh_token(&payload.refresh_token, &state.config.refresh_token_pepper);

    sqlx::query(
        r#"
        UPDATE cloud_refresh_tokens
        SET revoked_at = COALESCE(revoked_at, NOW()), last_used_at = NOW()
        WHERE token_hash = $1
        "#,
    )
    .bind(hashed)
    .execute(&state.db)
    .await?;

    Ok(Json(LogoutResponse { success: true }))
}

/// Replaces the password and signs out every device. The caller gets a new session back so it
/// stays signed in.
pub async fn change_password(
    State(state): State<AppState>,
    account: AuthenticatedAccount,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<ChangePasswordRequest>,
) -> AppResult<Json<AuthResponse>> {
    let client = client_key(peer, &headers);
    if !state.limits.auth_by_client.allow(&client) {
        return Err(AppError::too_many_requests());
    }
    check_password_length(&payload.new_password)?;
    let row = sqlx::query_as::<_, AccountPasswordRow>(
        r#"
        SELECT a.id, a.username, a.access_state, p.password_hash
        FROM cloud_accounts a
        JOIN cloud_account_passwords p ON p.account_id = a.id
        WHERE a.id = $1
        "#,
    )
    .bind(account.account_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::unauthorized("access token is invalid or expired"))?;

    // Not 401, the client would take that for an expired access token.
    let (current, stored_hash) = (payload.current_password, row.password_hash.clone());
    if !run_hash(&state, move || verify_password(&current, &stored_hash)).await? {
        return Err(AppError::forbidden("the current password is wrong"));
    }
    let new_password = payload.new_password;
    let password_hash = run_hash(&state, move || hash_password(&new_password)).await?;

    let refresh_token = generate_refresh_token()?;
    let refresh_expires_at = refresh_token_expiry();
    let mut tx = state.db.begin().await?;

    // Waits for refreshes of this account to finish, so the revocation below
    // also sees the tokens they just handed out.
    sqlx::query("SELECT id FROM cloud_accounts WHERE id = $1 FOR UPDATE")
        .bind(row.id)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "UPDATE cloud_account_passwords SET password_hash = $2, password_updated_at = NOW() WHERE account_id = $1",
    )
    .bind(row.id)
    .bind(password_hash)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE cloud_refresh_tokens SET revoked_at = NOW() WHERE account_id = $1 AND revoked_at IS NULL",
    )
    .bind(row.id)
    .execute(&mut *tx)
    .await?;

    insert_refresh_token(
        &mut *tx,
        row.id,
        Uuid::new_v4(),
        &hash_refresh_token(&refresh_token, &state.config.refresh_token_pepper),
        user_agent(&headers),
        refresh_expires_at,
        None,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(auth_response(
        &state,
        row.id,
        &row.username,
        refresh_token,
        refresh_expires_at,
    )?))
}

async fn issue_session(
    state: &AppState,
    account_id: Uuid,
    email: &str,
    user_agent: Option<&str>,
) -> AppResult<AuthResponse> {
    let refresh_token = generate_refresh_token()?;
    let refresh_expires_at = refresh_token_expiry();

    insert_refresh_token(
        &state.db,
        account_id,
        Uuid::new_v4(),
        &hash_refresh_token(&refresh_token, &state.config.refresh_token_pepper),
        user_agent,
        refresh_expires_at,
        None,
    )
    .await?;

    auth_response(state, account_id, email, refresh_token, refresh_expires_at)
}

/// Pairs a stored refresh token with a new access token.
fn auth_response(
    state: &AppState,
    account_id: Uuid,
    email: &str,
    refresh_token: String,
    refresh_expires_at: DateTime<Utc>,
) -> AppResult<AuthResponse> {
    let (access_token, expires_at) = create_access_token(&state.config, account_id, email)?;

    Ok(AuthResponse {
        access_token,
        refresh_token,
        expires_at,
        refresh_expires_at,
        user: AuthUserResponse {
            id: account_id,
            email: email.to_string(),
        },
    })
}

/// Sessions of 0.7 have no device.
pub(super) async fn insert_refresh_token<'e>(
    executor: impl PgExecutor<'e>,
    account_id: Uuid,
    family_id: Uuid,
    token_hash: &str,
    user_agent: Option<&str>,
    expires_at: DateTime<Utc>,
    device_id: Option<Uuid>,
) -> AppResult<()> {
    sqlx::query(
        r#"
        INSERT INTO cloud_refresh_tokens (account_id, family_id, token_hash, user_agent, expires_at, device_id)
        VALUES ($1, $2, $3, $4, $5, $6)
        "#,
    )
    .bind(account_id)
    .bind(family_id)
    .bind(token_hash)
    .bind(user_agent)
    .bind(expires_at)
    .bind(device_id)
    .execute(executor)
    .await?;

    Ok(())
}

pub(super) fn user_agent(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
}

#[cfg(all(test, feature = "db-tests"))]
mod tests {
    use axum::http::{Method, StatusCode};
    use serde_json::json;
    use sqlx::PgPool;

    use crate::testing::{PASSWORD, Server, Session, error_of};

    #[sqlx::test]
    async fn an_account_signs_up_once_and_signs_in_with_its_password(db: PgPool) {
        let server = Server::new(db);
        server.sign_up("player@example.com").await;

        let again = json!({ "email": " Player@Example.com ", "password": PASSWORD });
        let (status, answer) = server
            .send(Method::POST, "/v1/auth/signup", None, Some(again.clone()))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");

        let (status, answer) = server
            .send(Method::POST, "/v1/auth/login", None, Some(again))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["user"]["email"], "player@example.com");

        for (email, password) in [
            ("player@example.com", "wrong horse battery"),
            ("nobody@example.com", PASSWORD),
        ] {
            let (status, answer) = server
                .send(
                    Method::POST,
                    "/v1/auth/login",
                    None,
                    Some(json!({ "email": email, "password": password })),
                )
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
            assert_eq!(error_of(&answer).1, "invalid email or password");
        }
    }

    #[sqlx::test]
    async fn the_account_cap_closes_sign_ups_once_reached(db: PgPool) {
        let server = Server::with(db, |config| config.max_accounts = Some(2));
        let (_, health) = server.send(Method::GET, "/healthz", None, None).await;
        assert_eq!(health["signups_open"], true);
        server.sign_up("first@example.com").await;
        server.sign_up("second@example.com").await;

        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/auth/signup",
                None,
                Some(json!({ "email": "third@example.com", "password": PASSWORD })),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_of(&answer).1, "this server takes no new accounts");
        let (_, health) = server.send(Method::GET, "/healthz", None, None).await;
        assert_eq!(health["signups_open"], false);

        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/auth/login",
                None,
                Some(json!({ "email": "second@example.com", "password": PASSWORD })),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "accounts that exist keep signing in: {answer}"
        );
    }

    #[sqlx::test]
    async fn wrong_passwords_make_a_name_wait_across_restarts(db: PgPool) {
        let login = |email: &str, password: &str| json!({ "email": email, "password": password });
        let server = Server::new(db.clone());
        server.sign_up("player@example.com").await;
        for email in ["player@example.com", "nobody@example.com"] {
            sqlx::query(
                "INSERT INTO cloud_sign_in_failures (name_hash, failures, last_failed_at)
                 VALUES ($1, $2, NOW())",
            )
            .bind(crate::failures::name_key(email))
            .bind(crate::constants::SIGN_IN_FAILURES_BEFORE_WAIT - 1)
            .execute(&db)
            .await
            .unwrap();
            let (status, _) = server
                .send(
                    Method::POST,
                    "/v1/auth/login",
                    None,
                    Some(login(email, "wrong horse battery")),
                )
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }

        // A server started anew keeps the wait, names of no account alike.
        let restarted = Server::new(db.clone());
        for email in ["player@example.com", "nobody@example.com"] {
            let (status, answer) = restarted
                .send(
                    Method::POST,
                    "/v1/auth/login",
                    None,
                    Some(login(email, PASSWORD)),
                )
                .await;
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
            assert_eq!(
                error_of(&answer).1,
                "too many wrong passwords for this account. Try again in 1 minute."
            );
        }

        // Once the wait is over, the right password signs in and the count is gone.
        sqlx::query("UPDATE cloud_sign_in_failures SET retry_after = NOW() - INTERVAL '1 second'")
            .execute(&db)
            .await
            .unwrap();
        let (status, answer) = restarted
            .send(
                Method::POST,
                "/v1/auth/login",
                None,
                Some(login("player@example.com", PASSWORD)),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let kept: Vec<String> = sqlx::query_scalar("SELECT name_hash FROM cloud_sign_in_failures")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(kept, [crate::failures::name_key("nobody@example.com")]);
    }

    #[sqlx::test]
    async fn a_replaced_refresh_token_that_comes_back_ends_the_session(db: PgPool) {
        let server = Server::new(db);
        let first = server.sign_up("player@example.com").await;

        let (status, answer) = server.refresh(&first.refresh).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let second = Session::of(&answer);
        assert_ne!(second.refresh, first.refresh);

        let (status, _) = server.refresh(&first.refresh).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = server.refresh(&second.refresh).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "the whole family ended");
    }

    #[sqlx::test]
    async fn a_refresh_retried_within_the_grace_renews_once(db: PgPool) {
        let server = Server::with(db, |config| config.refresh_reuse_grace_secs = 60);
        let first = server.sign_up("player@example.com").await;
        let (status, _) = server.refresh(&first.refresh).await;
        assert_eq!(status, StatusCode::OK);

        // The app never got the answer and tries the same token again.
        let (status, answer) = server.refresh(&first.refresh).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let retried = Session::of(&answer);
        let (status, answer) = server.refresh(&retried.refresh).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let newest = Session::of(&answer);

        // Once the session moved on, the old token is a copy in other hands.
        let (status, _) = server.refresh(&first.refresh).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = server.refresh(&newest.refresh).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn signing_out_ends_only_that_session(db: PgPool) {
        let server = Server::new(db);
        let first = server.sign_up("player@example.com").await;
        let (_, answer) = server
            .send(
                Method::POST,
                "/v1/auth/login",
                None,
                Some(json!({ "email": "player@example.com", "password": PASSWORD })),
            )
            .await;
        let other = Session::of(&answer);

        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/auth/logout",
                None,
                Some(json!({ "refresh_token": first.refresh })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let (status, _) = server.refresh(&first.refresh).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = server.refresh(&other.refresh).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[sqlx::test]
    async fn a_new_password_signs_out_every_other_session(db: PgPool) {
        let server = Server::new(db);
        let first = server.sign_up("player@example.com").await;
        let change =
            |current: &str, new: &str| json!({ "current_password": current, "new_password": new });

        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/auth/password",
                Some(&first.access),
                Some(change("wrong horse battery", "a much newer password")),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        let (status, _) = server
            .send(
                Method::POST,
                "/v1/auth/password",
                Some(&first.access),
                Some(change(PASSWORD, "short")),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/auth/password",
                Some(&first.access),
                Some(change(PASSWORD, "a much newer password")),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let kept = Session::of(&answer);

        let (status, _) = server.refresh(&first.refresh).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = server.refresh(&kept.refresh).await;
        assert_eq!(status, StatusCode::OK);
        let login = |password: &str| json!({ "email": "player@example.com", "password": password });
        let (status, _) = server
            .send(Method::POST, "/v1/auth/login", None, Some(login(PASSWORD)))
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = server
            .send(
                Method::POST,
                "/v1/auth/login",
                None,
                Some(login("a much newer password")),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
    }

    #[sqlx::test]
    async fn a_locked_account_can_neither_sign_in_nor_renew(db: PgPool) {
        let server = Server::new(db);
        let session = server.sign_up("player@example.com").await;
        sqlx::query("UPDATE cloud_accounts SET access_state = 'locked'")
            .execute(&server.db)
            .await
            .unwrap();

        let (status, answer) = server
            .send(
                Method::POST,
                "/v1/auth/login",
                None,
                Some(json!({ "email": "player@example.com", "password": PASSWORD })),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_of(&answer).1, "this account is locked");
        let (status, _) = server.refresh(&session.refresh).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = server
            .send(Method::GET, "/v1/devices", Some(&session.access), None)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test]
    async fn requests_without_a_valid_token_are_refused(db: PgPool) {
        let server = Server::new(db);
        for token in [None, Some("not-a-token")] {
            let (status, _) = server.send(Method::GET, "/v1/devices", token, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
    }
}
