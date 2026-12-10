// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use chrono::{DateTime, Duration, Utc};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::AppState;
use crate::auth::{
    create_access_token, generate_refresh_token, hash_refresh_token, refresh_token_expiry,
};
use crate::error::{AppError, AppResult};
use crate::limits::{Client, Ladder, LimitKey};
use crate::models::{
    AuthResponse, AuthUserResponse, LogoutRequest, LogoutResponse, RefreshRequest,
    RefreshTokenAccountRow,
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

pub async fn refresh(
    State(state): State<AppState>,
    Client(client): Client,
    headers: HeaderMap,
    Json(payload): Json<RefreshRequest>,
) -> AppResult<Json<AuthResponse>> {
    let rotated = rotate(
        &state,
        (&payload.refresh_token, &client),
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

/// Replaces a refresh token, `presented` by `client`, with a new one of
/// its family. The renewal counts against its family once the token
/// checked out, so a made-up one costs one lookup and fails.
pub(super) async fn rotate(
    state: &AppState,
    (presented, client): (&str, &Ladder),
    user_agent: Option<&str>,
    kind: SessionKind,
) -> AppResult<Rotated> {
    let pepper = &state.config.refresh_token_pepper;
    let presented_hash = hash_refresh_token(presented, pepper);
    let refresh_token = generate_refresh_token()?;
    let refresh_expires_at = refresh_token_expiry();

    let mut tx = state.db.begin().await?;

    // Holds the account before the token, in the order a password change
    // takes them, so the two never deadlock.
    sqlx::query(
        "SELECT a.id FROM cloud_refresh_tokens t
         JOIN cloud_accounts a ON a.id = t.account_id
         WHERE t.token_hash = $1 AND t.expires_at > NOW()
         FOR SHARE OF a",
    )
    .bind(&presented_hash)
    .execute(&mut *tx)
    .await?;
    let row = sqlx::query_as::<_, RefreshTokenAccountRow>(
        r#"
        SELECT t.id, t.family_id, t.revoked_at, t.replaced_at, t.account_id,
               a.username, a.access_state, t.device_id
        FROM cloud_refresh_tokens t
        JOIN cloud_accounts a ON a.id = t.account_id
        WHERE t.token_hash = $1
          AND t.expires_at > NOW()
        FOR UPDATE OF t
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
    let family = LimitKey::of(&row.family_id.to_string(), client);
    if !state.limits.refreshes_by_session.allow(&family) {
        return Err(AppError::too_many_requests());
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

    let mut tx = state.db.begin().await?;
    // A renewal and a signed change hold the account while they run, so
    // the sign-out waits for them and the token a renewal hands out ends
    // with the rest.
    sqlx::query(
        "SELECT 1 FROM cloud_refresh_tokens t
         JOIN cloud_accounts a ON a.id = t.account_id
         WHERE t.token_hash = $1
         FOR NO KEY UPDATE OF a",
    )
    .bind(&hashed)
    .fetch_optional(&mut *tx)
    .await?;
    // The whole family ends, so a token that a lost answer left behind, or
    // one handed out after it, never keeps the session alive.
    sqlx::query(
        r#"
        UPDATE cloud_refresh_tokens
        SET revoked_at = COALESCE(revoked_at, NOW()), last_used_at = NOW()
        WHERE family_id = (SELECT family_id FROM cloud_refresh_tokens WHERE token_hash = $1)
        "#,
    )
    .bind(hashed)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Json(LogoutResponse { success: true }))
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

    use futures_util::future::join_all;

    use crate::auth::signup_code_digest;
    use crate::config::Config;
    use crate::constants::{REFRESHES_PER_WINDOW_PER_SESSION, SIGN_UP_CODE_FAILURES_PER_DAY};
    use crate::testing::{NewAccount, Server, Session, error_of, until_held_up};

    fn with_code(config: &mut Config) {
        config.signup_code_digest = Some(signup_code_digest("river-lantern-42"));
    }

    /// The keys of `name` with `code` as its sign-up code.
    fn sending(name: &str, code: &str) -> NewAccount {
        let mut account = NewAccount::new(name);
        account.edit(|body| body["signup_code"] = json!(code));
        account
    }

    async fn sign_up(server: &Server, account: &NewAccount) -> (StatusCode, serde_json::Value) {
        server
            .sign_up_with_keys(account, account.signature_of_body())
            .await
    }

    async fn code_failures(db: &PgPool) -> i32 {
        sqlx::query_scalar("SELECT failures FROM cloud_sign_up_code_failures")
            .fetch_one(db)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn wrong_codes_count_server_wide(db: PgPool) {
        let server = Server::with(db.clone(), with_code);
        // A right code starts no count.
        let (status, answer) = sign_up(&server, &sending("first", "river-lantern-42")).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let counted: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_sign_up_code_failures")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(counted, 0);
        sqlx::query(
            "INSERT INTO cloud_sign_up_code_failures (id, failures, counting_since)
             VALUES (1, $1, NOW() - INTERVAL '90 minutes')",
        )
        .bind(SIGN_UP_CODE_FAILURES_PER_DAY - 1)
        .execute(&db)
        .await
        .unwrap();
        let (status, answer) = sign_up(&server, &sending("guess", "river-lantern-41")).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_of(&answer).1, "the sign-up code is not right");

        // The day's guesses are used up, so the right code waits too, also
        // after a restart.
        let anna = sending("anna", " river-lantern-42 ");
        for server in [&server, &Server::with(db.clone(), with_code)] {
            let (status, answer) = sign_up(server, &anna).await;
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
            assert_eq!(
                error_of(&answer).1,
                "this server took too many wrong sign-up codes today. Try again in 23 hours."
            );
        }

        // A day after the count began, the right code gets in, and the next
        // wrong one starts the count over.
        sqlx::query(
            "UPDATE cloud_sign_up_code_failures SET counting_since = NOW() - INTERVAL '1 day 1 minute'",
        )
        .execute(&db)
        .await
        .unwrap();
        let (status, answer) = sign_up(&server, &anna).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let (status, _) = sign_up(&server, &sending("again", "river-lantern-43")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(code_failures(&db).await, 1);
    }

    #[sqlx::test]
    async fn parallel_codes_count_singly(db: PgPool) {
        let server = Server::with(db.clone(), with_code);
        sqlx::query(
            "INSERT INTO cloud_sign_up_code_failures (id, failures, counting_since)
             VALUES (1, $1, NOW())",
        )
        .bind(SIGN_UP_CODE_FAILURES_PER_DAY - 2)
        .execute(&db)
        .await
        .unwrap();
        let guesses: Vec<NewAccount> = (0..6)
            .map(|n| sending(&format!("guess{n}"), &format!("guess-{n}-1234")))
            .collect();
        let answers = join_all(guesses.iter().map(|guess| sign_up(&server, guess))).await;
        let count = |wanted| {
            answers
                .iter()
                .filter(|(status, _)| *status == wanted)
                .count()
        };
        assert_eq!(
            (
                count(StatusCode::FORBIDDEN),
                count(StatusCode::TOO_MANY_REQUESTS)
            ),
            (2, 4),
            "{answers:?}"
        );
        assert_eq!(code_failures(&db).await, SIGN_UP_CODE_FAILURES_PER_DAY);
    }

    #[sqlx::test]
    async fn renewals_keep_sign_ins(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let mut session = server.sign_up_device(&anna).await;
        let old = server.old_account("player@example.com").await;
        let (status, answer) = server.refresh(&old.refresh).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        // A session renews as often as it may, which counts by the session.
        for _ in 0..REFRESHES_PER_WINDOW_PER_SESSION {
            let (status, answer) = renew(&server, &session.refresh).await;
            assert_eq!(status, StatusCode::OK, "{answer}");
            session = Session::of(&answer);
        }
        let (status, _) = renew(&server, &session.refresh).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        let (status, answer) = server.log_in("anna", &anna.login_key()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    async fn renew(server: &Server, refresh: &str) -> (StatusCode, serde_json::Value) {
        let body = json!({ "refresh_token": refresh });
        server
            .send(Method::POST, "/v2/auth/refresh", None, Some(body))
            .await
    }

    #[sqlx::test]
    async fn flood_of_made_up_renewals_holds_none_up(db: PgPool) {
        let server = Server::new(db);
        let session = server.sign_up_device(&NewAccount::new("anna")).await;
        // From the same address, more than any one session may renew.
        for n in 0..=REFRESHES_PER_WINDOW_PER_SESSION {
            let (status, _) = renew(&server, &format!("made-up-{n}")).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, answer) = renew(&server, &session.refresh).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    #[sqlx::test]
    async fn the_account_cap_closes_sign_ups_once_reached(db: PgPool) {
        let server = Server::with(db, |config| config.max_accounts = Some(2));
        let (_, health) = server.send(Method::GET, "/healthz", None, None).await;
        assert_eq!(health["signups_open"], true);
        server.old_account("first@example.com").await;
        let second = server.sign_up_device(&NewAccount::new("second")).await;

        let third = NewAccount::new("third");
        let (status, answer) = server
            .sign_up_with_keys(&third, third.signature_of_body())
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_of(&answer).1, "this server takes no new accounts");
        let (_, health) = server.send(Method::GET, "/healthz", None, None).await;
        assert_eq!(health["signups_open"], false);

        let (status, answer) = server
            .send(
                Method::POST,
                "/v2/auth/refresh",
                None,
                Some(json!({ "refresh_token": second.refresh })),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "accounts that exist keep working: {answer}"
        );
    }

    #[sqlx::test]
    async fn made_up_settings_follow_secret(db: PgPool) {
        let settings = |adjust: fn(&mut crate::config::Config)| {
            let server = Server::with(db.clone(), adjust);
            async move {
                let body = json!({ "username": "nobody" });
                let (status, answer) = server
                    .send(Method::POST, "/v2/auth/params", None, Some(body))
                    .await;
                assert_eq!(status, StatusCode::OK, "{answer}");
                answer
            }
        };
        let first = settings(|_| {}).await;
        assert_eq!(
            settings(|config| config.access_token_secret = "another-access-secret".into()).await,
            first,
            "a new access token secret tells nothing about which names have accounts"
        );
        assert_ne!(
            settings(|config| config.hash_secret = "another-hash-secret".into()).await,
            first
        );
    }

    #[sqlx::test]
    async fn wrong_passwords_make_a_name_wait_across_restarts(db: PgPool) {
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        server.sign_up_device(&anna).await;
        let wrong = NewAccount::new("ben").login_key();
        for name in ["anna", "nobody"] {
            sqlx::query(
                "INSERT INTO cloud_sign_in_failures (name_hash, failures)
                 VALUES ($1, $2)",
            )
            .bind(crate::failures::name_key(&server.state.config, name))
            .bind(crate::constants::SIGN_IN_FAILURES_BEFORE_WAIT - 1)
            .execute(&db)
            .await
            .unwrap();
            let (status, _) = server.log_in(name, &wrong).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }

        // A server started anew keeps the wait, names of no account alike.
        let restarted = Server::new(db.clone());
        for name in ["anna", "nobody"] {
            let (status, answer) = restarted.log_in(name, &anna.login_key()).await;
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
        let (status, answer) = restarted.log_in("anna", &anna.login_key()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let kept: Vec<String> = sqlx::query_scalar("SELECT name_hash FROM cloud_sign_in_failures")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(
            kept,
            [crate::failures::name_key(&restarted.state.config, "nobody")]
        );
    }

    #[sqlx::test]
    async fn a_replaced_refresh_token_that_comes_back_ends_the_session(db: PgPool) {
        let server = Server::new(db);
        let first = server.old_account("player@example.com").await;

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
        let first = server.old_account("player@example.com").await;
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
    async fn a_refresh_waits_for_a_password_change_without_holding_its_token(db: PgPool) {
        let server = Server::new(db.clone());
        let desk = server.sign_up_device(&NewAccount::new("anna")).await;

        // A password change holds the account, then signs the others out.
        let mut change = db.begin().await.unwrap();
        sqlx::query("SELECT id FROM cloud_accounts FOR UPDATE")
            .execute(&mut *change)
            .await
            .unwrap();
        let body = json!({ "refresh_token": desk.refresh });
        let refresh = server.send(Method::POST, "/v2/auth/refresh", None, Some(body));
        let sign_out = async {
            until_held_up(&db).await;
            sqlx::query("UPDATE cloud_refresh_tokens SET revoked_at = NOW()")
                .execute(&mut *change)
                .await
                .unwrap();
            change.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(refresh, sign_out);
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
    }

    #[sqlx::test]
    async fn signing_out_ends_only_that_session(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let phone = server.add_device(&anna, "phone-anna").await;
        let old = server.old_account("player@example.com").await;
        let refresh = |path: &'static str, token: String| {
            let server = &server;
            async move {
                let body = json!({ "refresh_token": token });
                server.send(Method::POST, path, None, Some(body)).await.0
            }
        };

        // The app signs out with a token a renewal already replaced, as when
        // the answer of that renewal got lost, and the renewed one ends too.
        let (status, renewed) = server
            .send(
                Method::POST,
                "/v2/auth/refresh",
                None,
                Some(json!({ "refresh_token": pc.refresh })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{renewed}");
        let renewed = Session::of(&renewed);
        for (path, token) in [
            ("/v2/auth/logout", pc.refresh.clone()),
            ("/v1/auth/logout", old.refresh.clone()),
        ] {
            let body = json!({ "refresh_token": token });
            let (status, answer) = server.send(Method::POST, path, None, Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{answer}");
        }
        assert_eq!(
            refresh("/v2/auth/refresh", renewed.refresh).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            refresh("/v1/auth/refresh", old.refresh).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            refresh("/v2/auth/refresh", phone.refresh).await,
            StatusCode::OK
        );
    }

    #[sqlx::test]
    async fn sign_out_waits_for_renewal(db: PgPool) {
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        // A renewal under way holds the account and hands out the next token
        // of the session, which only its commit shows.
        let mut renewal = db.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM cloud_accounts FOR SHARE")
            .execute(&mut *renewal)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO cloud_refresh_tokens (account_id, family_id, token_hash, expires_at, device_id)
             SELECT account_id, family_id, 'renewed', expires_at, device_id FROM cloud_refresh_tokens",
        )
        .execute(&mut *renewal)
        .await
        .unwrap();
        let body = json!({ "refresh_token": pc.refresh });
        let sign_out = server.send(Method::POST, "/v2/auth/logout", None, Some(body));
        let commit = async {
            until_held_up(&db).await;
            renewal.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(sign_out, commit);
        assert_eq!(status, StatusCode::OK, "{answer}");
        let open: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM cloud_refresh_tokens WHERE revoked_at IS NULL",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(open, 0, "the renewed token ended too");
    }

    #[sqlx::test]
    async fn a_locked_account_can_neither_sign_in_nor_go_on(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let old = server.old_account("player@example.com").await;
        sqlx::query("UPDATE cloud_accounts SET access_state = 'locked'")
            .execute(&server.db)
            .await
            .unwrap();

        let (status, answer) = server.log_in("anna", &anna.login_key()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_of(&answer).1, "this account is locked");
        let renew = |token: &str| json!({ "refresh_token": token });
        let (status, _) = server
            .send(
                Method::POST,
                "/v2/auth/refresh",
                None,
                Some(renew(&pc.refresh)),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = server.refresh(&old.refresh).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        for (path, token) in [("/v2/devices", &pc.access), ("/v1/backups", &old.access)] {
            let (status, _) = server.send(Method::GET, path, Some(token), None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
    }

    #[sqlx::test]
    async fn requests_without_a_valid_token_are_refused(db: PgPool) {
        let server = Server::new(db);
        for path in ["/v1/backups", "/v2/backups"] {
            for token in [None, Some("not-a-token")] {
                let (status, _) = server.send(Method::GET, path, token, None).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED);
            }
        }
    }
}
