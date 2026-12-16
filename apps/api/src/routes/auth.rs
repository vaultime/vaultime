// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::AppState;
use crate::auth::{
    create_access_token, family_to_renew, generate_refresh_token, hash_refresh_token,
    refresh_token_expiry,
};
use crate::error::{AppError, AppResult};
use crate::limits::{Client, Ladder, LimitKey};
use crate::models::{
    AuthResponse, AuthUserResponse, LogoutRequest, LogoutResponse, RefreshRequest,
    RefreshTokenAccountRow,
};
use crate::replay::{Replay, forget_renewals};
use crate::requests::Work;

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

/// Renews a session of 0.7, whose apps send no request id.
pub async fn refresh(
    State(state): State<AppState>,
    Client(client): Client,
    work: Work,
    Json(payload): Json<RefreshRequest>,
) -> AppResult<Json<AuthResponse>> {
    let answer = rotate(
        &state,
        (&payload.refresh_token, &client),
        (SessionKind::Legacy, &Replay::default(), &work),
        |rotated| {
            auth_response(
                &state,
                rotated.account_id,
                &rotated.username,
                rotated.refresh_token.clone(),
                rotated.refresh_expires_at,
            )
        },
    )
    .await?;
    Ok(Json(answer))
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
/// its family, and gives what `answer` makes of it, which a renewal under a
/// request id stores in the same transaction. The renewal counts against
/// its family once the token checked out, so a made-up one costs one lookup
/// and fails, and takes a place among its account's requests in flight
/// once that lookup found the family, held through `work` until its answer
/// went out, as the access token it may send along proves nothing
/// (`limits::places`).
pub(super) async fn rotate<T: Serialize>(
    state: &AppState,
    (presented, client): (&str, &Ladder),
    (kind, replay, work): (SessionKind, &Replay, &Work),
    answer: impl FnOnce(&Rotated) -> AppResult<T>,
) -> AppResult<T> {
    let pepper = &state.config.refresh_token_pepper;
    let presented_hash = hash_refresh_token(presented, pepper);
    let refresh_token = generate_refresh_token()?;
    let refresh_expires_at = refresh_token_expiry();

    // Before any lock, so no more renewals of an account wait for one than
    // it has places. One with a request id took its place with its claim.
    if !replay.sent() {
        family_to_renew(state, work, presented).await?;
    }
    let mut tx = state.db.begin().await?;

    // Holds the account before the token, in the order a password change
    // takes them, so the two never deadlock. A token that went meanwhile is
    // refused at once, as the lookups below would find it neither.
    sqlx::query(
        "SELECT a.id FROM cloud_refresh_tokens t
         JOIN cloud_accounts a ON a.id = t.account_id
         WHERE t.token_hash = $1 AND t.expires_at > NOW()
         FOR SHARE OF a",
    )
    .bind(&presented_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::unauthorized("refresh token is invalid or expired"))?;
    // One renewal of a session at a time, so each sees the tokens the one
    // before it handed out and set aside.
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended('refresh family:' || family_id::text, 0))
         FROM cloud_refresh_tokens WHERE token_hash = $1",
    )
    .bind(&presented_hash)
    .execute(&mut *tx)
    .await?;
    let row = sqlx::query_as::<_, RefreshTokenAccountRow>(
        r#"
        SELECT t.id, t.family_id, t.revoked_at, t.replaced_at, t.account_id,
               a.username, a.access_state, t.device_id, t.strict_renewal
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

    // A token that a renewal replaced came back. In a strict family, one
    // that a request with an id renewed or opened, only the resend of that
    // renewal renews it, which its stored answer answered before this runs,
    // so this is another use and someone else holds a copy. In a family that
    // never sent an id, while no token that renewal handed out was presented
    // and the session goes on, the app most likely never got the answer, so
    // it renews once more, as often as answers get lost, and the unused
    // token is set aside. Any other token that is no longer live, one
    // presented after a token it handed out renewed, or one set aside, which
    // only a copy of a lost answer holds, means someone else holds a copy of
    // this session, and the whole family ends, which locks both out. One
    // that signing out or a password change revoked ended with its family
    // already.
    let renews = match (row.replaced_at, row.revoked_at) {
        (None, None) => true,
        (Some(_), _) if row.strict_renewal => false,
        (Some(replaced_at), _) => {
            handed_out_unused(&mut tx, row.family_id, row.id, replaced_at).await?
        }
        (None, Some(_)) => false,
    };
    if !renews {
        let ended = sqlx::query(
            "UPDATE cloud_refresh_tokens SET revoked_at = NOW()
             WHERE family_id = $1 AND revoked_at IS NULL",
        )
        .bind(row.family_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        if ended > 0 {
            tracing::warn!(account_id = %row.account_id, "a refresh token that was no longer live came back, its session was ended");
        }
        return Err(AppError::unauthorized(
            "refresh token is invalid or expired",
        ));
    }
    if row.access_state != "active" {
        return Err(AppError::forbidden("this account is locked"));
    }
    if row.replaced_at.is_some() {
        sqlx::query(
            "UPDATE cloud_refresh_tokens SET revoked_at = NOW()
             WHERE family_id = $1 AND revoked_at IS NULL",
        )
        .bind(row.family_id)
        .execute(&mut *tx)
        .await?;
        tracing::info!(account_id = %row.account_id, "a renewal came again before its answer was used, its unused token was set aside");
    }

    // Stamped with the time of this transaction, which the token handed out
    // below takes as when it was made, so `handed_out_unused` finds it. A
    // compare and set on what this renewal read, which says whether it
    // applied, so no two renewals of one token both hand one out.
    let replaced = sqlx::query(
        "UPDATE cloud_refresh_tokens
         SET revoked_at = COALESCE(revoked_at, NOW()), replaced_at = NOW()
         WHERE id = $1 AND replaced_at IS NOT DISTINCT FROM $2
           AND revoked_at IS NOT DISTINCT FROM $3",
    )
    .bind(row.id)
    .bind(row.replaced_at)
    .bind(row.revoked_at)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if replaced == 0 {
        return Err(AppError::unauthorized(
            "refresh token is invalid or expired",
        ));
    }

    // A renewal under a request id makes its family strict.
    let strict = row.strict_renewal || replay.sent();
    if strict && !row.strict_renewal {
        sqlx::query("UPDATE cloud_refresh_tokens SET strict_renewal = TRUE WHERE family_id = $1")
            .bind(row.family_id)
            .execute(&mut *tx)
            .await?;
    }
    insert_refresh_token(
        &mut *tx,
        (row.account_id, row.family_id),
        &hash_refresh_token(&refresh_token, pepper),
        refresh_expires_at,
        (row.device_id, strict),
    )
    .await?;

    let rotated = Rotated {
        account_id: row.account_id,
        username: row.username,
        family_id: row.family_id,
        device_id: row.device_id,
        refresh_token,
        refresh_expires_at,
    };
    let answer = answer(&rotated)?;
    forget_renewals(&mut tx, row.family_id, replay).await?;
    // Kept while the token it hands out is good and unused.
    replay
        .store_json_until(&mut tx, &answer, refresh_expires_at)
        .await?;
    tx.commit().await?;
    Ok(answer)
}

/// Whether the session of `family_id` goes on and no token that the last
/// renewal of `token_id`, at `replaced_at`, handed out was presented. Those
/// were made in that renewal's transaction, so they carry its time.
async fn handed_out_unused(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    family_id: Uuid,
    token_id: Uuid,
    replaced_at: DateTime<Utc>,
) -> AppResult<bool> {
    Ok(sqlx::query_scalar::<_, bool>(
        "SELECT COALESCE(BOOL_OR(revoked_at IS NULL), FALSE)
            AND NOT COALESCE(BOOL_OR(replaced_at IS NOT NULL), FALSE)
         FROM cloud_refresh_tokens
         WHERE family_id = $1 AND id <> $2 AND created_at = $3",
    )
    .bind(family_id)
    .bind(token_id)
    .bind(replaced_at)
    .fetch_one(&mut **tx)
    .await?)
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
        SET revoked_at = COALESCE(revoked_at, NOW())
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

/// Sessions of 0.7 have no device. `strict` marks a token of a strict
/// family, see `rotate`.
pub(super) async fn insert_refresh_token<'e>(
    executor: impl PgExecutor<'e>,
    (account_id, family_id): (Uuid, Uuid),
    token_hash: &str,
    expires_at: DateTime<Utc>,
    (device_id, strict): (Option<Uuid>, bool),
) -> AppResult<()> {
    sqlx::query(
        r#"
        INSERT INTO cloud_refresh_tokens
            (account_id, family_id, token_hash, expires_at, device_id, strict_renewal)
        VALUES ($1, $2, $3, $4, $5, $6)
        "#,
    )
    .bind(account_id)
    .bind(family_id)
    .bind(token_hash)
    .bind(expires_at)
    .bind(device_id)
    .bind(strict)
    .execute(executor)
    .await?;

    Ok(())
}

#[cfg(all(test, feature = "db-tests"))]
mod tests {
    use axum::http::{Method, StatusCode};
    use serde_json::json;
    use sqlx::PgPool;

    use futures_util::future::join_all;

    use crate::auth::signup_code_digest;
    use crate::config::Config;
    use crate::constants::{
        MAX_REQUESTS_PER_ACCOUNT, REFRESHES_PER_WINDOW_PER_SESSION, SIGN_UP_CODE_FAILURES_PER_DAY,
    };
    use crate::testing::{NewAccount, Sent, Server, Session, error_of, new_id, until_held_up};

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
    async fn renewal_flood_holds_none_up(db: PgPool) {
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
    async fn account_cap_closes_sign_ups(db: PgPool) {
        // Accounts that exist keep working, and the health check says it.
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
    async fn name_wait_survives_restart(db: PgPool) {
        // Wrong passwords, also for names of no account.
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
    async fn reused_refresh_token_ends_session(db: PgPool) {
        let server = Server::new(db);
        let first = server.old_account("player@example.com").await;

        let (status, answer) = server.refresh(&first.refresh).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let second = Session::of(&answer);
        assert_ne!(second.refresh, first.refresh);
        let (status, answer) = server.refresh(&second.refresh).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let third = Session::of(&answer);

        // The token it handed out renewed, so the old one is a copy.
        let (status, _) = server.refresh(&first.refresh).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = server.refresh(&third.refresh).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "the whole family ended");
    }

    #[sqlx::test]
    async fn old_renewal_takes_one_place(db: PgPool) {
        // Of its account, also when it sends an access token along.
        let server = Server::new(db);
        let old = server.old_account("player@example.com").await;
        let account = server.account_id("player@example.com").await;
        let places = &server.state.limits.requests_by_account;
        let mut held: Vec<_> = (1..MAX_REQUESTS_PER_ACCOUNT)
            .map(|_| places.hold(account).unwrap())
            .collect();
        let renew = |session: Session| {
            let body = json!({ "refresh_token": session.refresh });
            let (server, path) = (&server, "/v1/auth/refresh");
            async move {
                server
                    .send(Method::POST, path, Some(&session.access), Some(body))
                    .await
            }
        };
        let (status, answer) = renew(old).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        held.push(places.hold(account).unwrap());
        let (status, answer) = renew(Session::of(&answer)).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
    }

    #[sqlx::test]
    async fn last_uses_not_kept(db: PgPool) {
        let columns = |table: &'static str| {
            sqlx::query_scalar::<_, String>(
                "SELECT column_name::TEXT FROM information_schema.columns
                 WHERE table_name = $1 ORDER BY column_name",
            )
            .bind(table)
            .fetch_all(&db)
        };
        assert_eq!(
            columns("cloud_refresh_tokens").await.unwrap(),
            [
                "account_id",
                "created_at",
                "device_id",
                "expires_at",
                "family_id",
                "id",
                "replaced_at",
                "revoked_at",
                "strict_renewal",
                "token_hash"
            ]
        );
        let accounts = columns("cloud_accounts").await.unwrap();
        assert!(
            !accounts.iter().any(|column| column == "last_login_at"),
            "{accounts:?}"
        );
    }

    #[sqlx::test]
    async fn lost_renewals_renew_again(db: PgPool) {
        let server = Server::new(db);
        let first = server.old_account("player@example.com").await;
        let (status, answer) = server.refresh(&first.refresh).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let lost = Session::of(&answer);

        // The app never got the answer, nor that of its retry.
        for _ in 0..2 {
            let (status, answer) = server.refresh(&first.refresh).await;
            assert_eq!(status, StatusCode::OK, "{answer}");
        }
        let (status, answer) = server.refresh(&first.refresh).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let kept = Session::of(&answer);
        let (status, answer) = server.refresh(&kept.refresh).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let newest = Session::of(&answer);

        // A token set aside comes back only in other hands.
        let (status, _) = server.refresh(&lost.refresh).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = server.refresh(&newest.refresh).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "the whole family ended");
    }

    /// A renewal of `refresh` on the route of devices, under `id` if given.
    async fn renewal(server: &Server, refresh: &str, id: Option<&str>) -> Sent {
        let body = json!({ "refresh_token": refresh });
        let path = "/v2/auth/refresh";
        server
            .request(Method::POST, path, (None, None), Some(&body), id)
            .await
    }

    fn refresh_of(sent: &Sent) -> &str {
        sent.body["refresh_token"].as_str().unwrap()
    }

    async fn live_tokens(db: &PgPool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM cloud_refresh_tokens WHERE revoked_at IS NULL")
            .fetch_one(db)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn renewal_replays_days_later(db: PgPool) {
        // While the token it handed out stays unused, with no token
        // readable in the table.
        let server = Server::new(db.clone());
        let first = server.sign_up_device(&NewAccount::new("anna")).await;
        let id = new_id();
        let renewed = renewal(&server, &first.refresh, Some(&id)).await;
        assert_eq!(renewed.status, StatusCode::OK, "{}", renewed.body);
        // Its answer stays as long as the token it handed out, past every
        // cleanup meanwhile.
        crate::replay::prune(&db).await.unwrap();
        let expiry = |query: &'static str| {
            let db = &db;
            async move {
                sqlx::query_scalar::<_, chrono::DateTime<chrono::Utc>>(query)
                    .fetch_one(db)
                    .await
                    .unwrap()
            }
        };
        assert_eq!(
            expiry("SELECT expires_at FROM cloud_replays").await,
            expiry("SELECT MAX(expires_at) FROM cloud_refresh_tokens").await
        );
        let resent = renewal(&server, &first.refresh, Some(&id)).await;
        assert_eq!(
            (resent.status, &resent.body),
            (StatusCode::OK, &renewed.body)
        );
        assert!(resent.replayed());
        let dump: Vec<String> = sqlx::query_scalar("SELECT r::TEXT FROM cloud_replays r")
            .fetch_all(&db)
            .await
            .unwrap();
        for key in ["access_token", "refresh_token"] {
            let token = renewed.body[key].as_str().unwrap();
            let hex = hex::encode(token);
            assert!(
                !dump
                    .iter()
                    .any(|row| row.contains(token) || row.contains(&hex)),
                "{key}"
            );
        }

        // Its token renews, which drops the stored answer, so the first
        // renewal's resend is another use of a replaced token now.
        let next = renewal(&server, refresh_of(&renewed), Some(&new_id())).await;
        assert_eq!(next.status, StatusCode::OK, "{}", next.body);
        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_replays")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(stored, 1);
        let late = renewal(&server, &first.refresh, Some(&id)).await;
        assert_eq!(late.status, StatusCode::UNAUTHORIZED);
        let after = renewal(&server, refresh_of(&next), None).await;
        assert_eq!(after.status, StatusCode::UNAUTHORIZED, "the family ended");
    }

    #[sqlx::test]
    async fn ended_family_replays_nothing(db: PgPool) {
        // Its stored renewal would hand out tokens that no longer work.
        let server = Server::new(db);
        let session = server.sign_up_device(&NewAccount::new("anna")).await;
        let id = new_id();
        let renewed = renewal(&server, &session.refresh, Some(&id)).await;
        assert_eq!(renewed.status, StatusCode::OK, "{}", renewed.body);
        let body = json!({ "refresh_token": refresh_of(&renewed) });
        let (status, answer) = server
            .send(Method::POST, "/v2/auth/logout", None, Some(body))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let resent = renewal(&server, &session.refresh, Some(&id)).await;
        assert_eq!(resent.status, StatusCode::UNAUTHORIZED);
        assert!(!resent.replayed());
    }

    #[sqlx::test]
    async fn replaced_copy_ends_family(db: PgPool) {
        // Under any other id, once the family renewed under one.
        let server = Server::new(db.clone());
        let session = server.sign_up_device(&NewAccount::new("anna")).await;
        let renewed = renewal(&server, &session.refresh, Some(&new_id())).await;
        assert_eq!(renewed.status, StatusCode::OK, "{}", renewed.body);
        let copy = renewal(&server, &session.refresh, Some(&new_id())).await;
        assert_eq!(copy.status, StatusCode::UNAUTHORIZED);
        let owner = renewal(&server, refresh_of(&renewed), Some(&new_id())).await;
        assert_eq!(owner.status, StatusCode::UNAUTHORIZED);
        assert_eq!(live_tokens(&db).await, 0);
    }

    #[sqlx::test]
    async fn renewals_never_fork(db: PgPool) {
        // Two renewals of one token under one id: the second waits, then
        // gets the first's answer, and one token stays live.
        let server = Server::new(db.clone());
        let session = server.sign_up_device(&NewAccount::new("anna")).await;
        let id = new_id();
        let mut change = db.begin().await.unwrap();
        sqlx::query("SELECT id FROM cloud_accounts FOR UPDATE")
            .execute(&mut *change)
            .await
            .unwrap();
        let original = renewal(&server, &session.refresh, Some(&id));
        let resend = async {
            until_held_up(&db).await;
            let resent = renewal(&server, &session.refresh, Some(&id)).await;
            change.rollback().await.unwrap();
            resent
        };
        let (first, resent) = tokio::join!(original, resend);
        assert_eq!(first.status, StatusCode::OK, "{}", first.body);
        assert_eq!(resent.status, StatusCode::CONFLICT);
        assert_eq!(error_of(&resent.body).0, "request_in_progress");
        let after = renewal(&server, &session.refresh, Some(&id)).await;
        assert_eq!((after.status, &after.body), (StatusCode::OK, &first.body));
        assert_eq!(live_tokens(&db).await, 1);
    }

    #[sqlx::test]
    async fn chain_kept_without_ids(db: PgPool) {
        // A family that never sent an id renews a token whose answer got
        // lost again, as an app of 0.8 needs.
        let server = Server::new(db);
        let session = server.sign_up_device(&NewAccount::new("anna")).await;
        let lost = renewal(&server, &session.refresh, None).await;
        assert_eq!(lost.status, StatusCode::OK, "{}", lost.body);
        let again = renewal(&server, &session.refresh, None).await;
        assert_eq!(again.status, StatusCode::OK, "{}", again.body);
        let next = renewal(&server, refresh_of(&again), None).await;
        assert_eq!(next.status, StatusCode::OK, "{}", next.body);
    }

    #[sqlx::test]
    async fn strict_family_stays_strict(db: PgPool) {
        // Without an id a current token renews as before, and a replaced
        // one that the chain would renew ends the family.
        let server = Server::new(db.clone());
        let session = server.sign_up_device(&NewAccount::new("anna")).await;
        let first = renewal(&server, &session.refresh, Some(&new_id())).await;
        assert_eq!(first.status, StatusCode::OK, "{}", first.body);
        let second = renewal(&server, refresh_of(&first), None).await;
        assert_eq!(second.status, StatusCode::OK, "{}", second.body);
        let copy = renewal(&server, refresh_of(&first), None).await;
        assert_eq!(copy.status, StatusCode::UNAUTHORIZED);
        let owner = renewal(&server, refresh_of(&second), None).await;
        assert_eq!(owner.status, StatusCode::UNAUTHORIZED);
        assert_eq!(live_tokens(&db).await, 0);
    }

    #[sqlx::test]
    async fn id_sign_up_starts_strict(db: PgPool) {
        // Only an app that sends ids renews a session it opened with one.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let signature = anna.signature_of_body();
        let signed = (None, Some(signature.as_str()));
        let path = "/v2/auth/signup";
        let session = server
            .request(
                Method::POST,
                path,
                signed,
                Some(anna.body()),
                Some(&new_id()),
            )
            .await;
        assert_eq!(session.status, StatusCode::CREATED, "{}", session.body);
        let lost = renewal(&server, refresh_of(&session), None).await;
        assert_eq!(lost.status, StatusCode::OK, "{}", lost.body);
        let again = renewal(&server, refresh_of(&session), None).await;
        assert_eq!(again.status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn refresh_waits_for_password_change(db: PgPool) {
        // It holds no token meanwhile, so the change signs it out.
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
    async fn sign_out_ends_one_session(db: PgPool) {
        // Also with a token a renewal already replaced, and for a session of 0.7.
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
    async fn locked_account_refused_everywhere(db: PgPool) {
        // Neither a sign in nor a renewal nor a request goes, also for 0.7.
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
    async fn requests_without_valid_token_refused(db: PgPool) {
        let server = Server::new(db);
        for path in ["/v1/backups", "/v2/backups"] {
            for token in [None, Some("not-a-token")] {
                let (status, _) = server.send(Method::GET, path, token, None).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED);
            }
        }
    }
}
