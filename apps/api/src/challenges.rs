// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! One-time challenges an account's signing key signs, so only an app that
//! holds the account key can register a device or change the account. A
//! login key alone, as a proxy's log might hold it, is not enough. A
//! change's challenge belongs to the session that asked for it.

use axum::http::{HeaderMap, Method, Uri};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use sqlx::{PgExecutor, PgPool};
use uuid::Uuid;

use crate::AppState;
use crate::auth::{DeviceSession, random_bytes};
use crate::constants::{
    CHALLENGE_BYTES, CHALLENGE_TTL_SECS, MAX_OPEN_CHALLENGES_PER_ACCOUNT,
    MAX_OPEN_CHALLENGES_PER_SESSION,
};
use crate::error::{AppError, AppResult};
use crate::keys::{signing_key, verify_change};

/// The header that carries a challenge and the account's signature over a request.
pub const SIGNATURE_HEADER: &str = "vaultime-signature";

/// Why a request without a sound signature over an open challenge is refused.
pub const NOT_SIGNED: &str = "the request is not signed by the account";

/// What a challenge may be used for.
#[derive(Clone, Copy)]
pub enum Purpose {
    /// Registering the device after the password was right.
    SignIn,
    /// Setting a new password after the recovery key was right.
    Recovery,
    /// A change a signed-in device makes to the account.
    Change,
}

impl Purpose {
    fn as_str(self) -> &'static str {
        match self {
            Self::SignIn => "sign_in",
            Self::Recovery => "recovery",
            Self::Change => "change",
        }
    }
}

/// Hands out a sign-in or recovery challenge, good once and for a few
/// minutes. Each use keeps its own count, so recoveries never push out
/// sign-ins. Its times come from the database's clock, as the times of
/// changes to the account's keys do.
pub async fn issue(db: &PgPool, account_id: Uuid, purpose: Purpose) -> AppResult<String> {
    let challenge = insert(db, account_id, purpose, None).await?;
    sqlx::query(
        "DELETE FROM cloud_challenges
         WHERE account_id = $1 AND purpose = $2 AND challenge_hash NOT IN (
             SELECT challenge_hash FROM cloud_challenges
             WHERE account_id = $1 AND purpose = $2
             ORDER BY expires_at DESC LIMIT $3
         )",
    )
    .bind(account_id)
    .bind(purpose.as_str())
    .bind(MAX_OPEN_CHALLENGES_PER_ACCOUNT)
    .execute(db)
    .await?;
    Ok(challenge)
}

/// Hands out a challenge for a change the session is about to sign. Each
/// session keeps its own count and asks only so often, so a copied token
/// crowds out no other session's challenges.
pub async fn issue_for_session(state: &AppState, session: &DeviceSession) -> AppResult<String> {
    if !state
        .limits
        .challenges_by_session
        .allow(&session.family_id.to_string())
    {
        return Err(AppError::too_many_requests());
    }
    let challenge = insert(
        &state.db,
        session.account_id,
        Purpose::Change,
        Some(session.family_id),
    )
    .await?;
    sqlx::query(
        "DELETE FROM cloud_challenges
         WHERE family_id = $1 AND challenge_hash NOT IN (
             SELECT challenge_hash FROM cloud_challenges
             WHERE family_id = $1
             ORDER BY expires_at DESC LIMIT $2
         )",
    )
    .bind(session.family_id)
    .bind(MAX_OPEN_CHALLENGES_PER_SESSION)
    .execute(&state.db)
    .await?;
    Ok(challenge)
}

async fn insert(
    db: &PgPool,
    account_id: Uuid,
    purpose: Purpose,
    family_id: Option<Uuid>,
) -> AppResult<String> {
    let challenge = hex::encode(random_bytes::<CHALLENGE_BYTES>()?);
    sqlx::query(
        "INSERT INTO cloud_challenges (challenge_hash, account_id, purpose, expires_at, family_id)
         VALUES ($1, $2, $3, NOW() + make_interval(secs => $4), $5)",
    )
    .bind(digest(&challenge))
    .bind(account_id)
    .bind(purpose.as_str())
    .bind(CHALLENGE_TTL_SECS)
    .bind(family_id)
    .execute(db)
    .await?;
    Ok(challenge)
}

/// Ends every open challenge of the account, so a sign-in or recovery begun
/// before a new password or recovery key cannot finish.
pub async fn end_all<'e>(db: impl PgExecutor<'e>, account_id: Uuid) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_challenges WHERE account_id = $1")
        .bind(account_id)
        .execute(db)
        .await?;
    Ok(())
}

/// Checks that the account's signing key signed this request over one of
/// its challenges, and uses that challenge up. Returns the account.
pub async fn signed_by_account(
    db: &PgPool,
    headers: &HeaderMap,
    request: (&str, &str),
    body: &[u8],
    purpose: Purpose,
) -> AppResult<Uuid> {
    Ok(signed_by_account_at(db, headers, request, body, purpose)
        .await?
        .0)
}

/// `signed_by_account`, with when the challenge was issued.
pub async fn signed_by_account_at(
    db: &PgPool,
    headers: &HeaderMap,
    request: (&str, &str),
    body: &[u8],
    purpose: Purpose,
) -> AppResult<(Uuid, DateTime<Utc>)> {
    let (account_id, issued_at, _) = signed_with(db, headers, request, body, purpose).await?;
    Ok((account_id, issued_at))
}

/// `signed_by_account_at`, with the session a change's challenge belongs to.
async fn signed_with(
    db: &PgPool,
    headers: &HeaderMap,
    request: (&str, &str),
    body: &[u8],
    purpose: Purpose,
) -> AppResult<(Uuid, DateTime<Utc>, Option<Uuid>)> {
    let refused = || AppError::forbidden(NOT_SIGNED);
    let (challenge, signature) = headers
        .get(SIGNATURE_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once('.'))
        .ok_or_else(refused)?;
    // Used up outside the caller's transaction, so even a wrong signature
    // costs the challenge.
    let (account_id, key, issued_at, family_id) =
        sqlx::query_as::<_, (Uuid, String, DateTime<Utc>, Option<Uuid>)>(
            "DELETE FROM cloud_challenges c
             USING cloud_account_keys k
             WHERE c.challenge_hash = $1 AND c.purpose = $2 AND c.expires_at > NOW()
               AND k.account_id = c.account_id
             RETURNING c.account_id, k.signing_key,
                 c.expires_at - make_interval(secs => $3), c.family_id",
        )
        .bind(digest(challenge))
        .bind(purpose.as_str())
        .bind(CHALLENGE_TTL_SECS)
        .fetch_optional(db)
        .await?
        .ok_or_else(refused)?;
    verify_change(&signing_key(&key)?, challenge, request, body, signature)?;
    Ok((account_id, issued_at, family_id))
}

/// Checks a change a signed-in device signed over a challenge it asked for,
/// so a token alone changes nothing.
pub async fn signed_by_session(
    db: &PgPool,
    session: &DeviceSession,
    headers: &HeaderMap,
    (method, uri): (&Method, &Uri),
    body: &[u8],
) -> AppResult<()> {
    let (account_id, _, family_id) = signed_with(
        db,
        headers,
        (method.as_str(), uri.path()),
        body,
        Purpose::Change,
    )
    .await?;
    if account_id != session.account_id || family_id != Some(session.family_id) {
        return Err(AppError::forbidden(NOT_SIGNED));
    }
    Ok(())
}

/// Drops challenges nobody used in time.
pub async fn prune<'e>(db: impl PgExecutor<'e>) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_challenges WHERE expires_at < NOW()")
        .execute(db)
        .await?;
    Ok(())
}

fn digest(challenge: &str) -> String {
    hex::encode(Sha256::digest(challenge.as_bytes()))
}
