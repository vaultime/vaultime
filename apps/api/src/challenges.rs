// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! One-time challenges an account's signing key signs, so only an app that
//! holds the account key can register a device or change the account. A
//! login key alone, as a proxy's log might hold it, is not enough.
//!
//! Each challenge carries the generation of the account's keys it was
//! issued under, read under the account's lock, which every change of the
//! password or the recovery key takes and counts up. A signed request
//! counts only once `Signed::hold` finds that generation still in place,
//! under the same lock in the transaction that makes the change, so a
//! sign-in, recovery or change begun before a key change never lands after
//! it. A change's challenge also belongs to the session that asked for it.

use axum::http::{HeaderMap, Method, Uri};
use sha2::{Digest, Sha256};
use sqlx::{PgExecutor, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::AppState;
use crate::auth::{DeviceSession, random_bytes};
use crate::constants::{
    CHALLENGE_BYTES, CHALLENGE_TTL_SECS, MAX_OPEN_CHALLENGES_PER_ACCOUNT,
    MAX_OPEN_CHALLENGES_PER_SESSION,
};
use crate::error::{AppError, AppResult};
use crate::keys::{signing_key, verify_change};
use crate::limits::{Ladder, LimitKey};

/// The header that carries a challenge and the account's signature over a request.
pub const SIGNATURE_HEADER: &str = "vaultime-signature";

/// Why a request without a sound signature over an open challenge is refused.
pub const NOT_SIGNED: &str = "the request is not signed by the account";

/// Why a request begun before a change of the account's keys is refused.
pub const KEYS_CHANGED: &str =
    "the password or the recovery key of this account changed meanwhile, so try again";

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

/// How `Signed::hold` locks the account: as strongly as the rest of the
/// transaction will, which then never waits for a stronger lock while
/// another transaction waits for its.
#[derive(Clone, Copy)]
pub enum Lock {
    Share,
    NoKeyUpdate,
    Update,
}

/// The generation of the account's keys under a shared lock of the account,
/// which a change of its keys waits for, or `None` for an account without
/// keys.
pub async fn key_generation(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
) -> AppResult<Option<i64>> {
    Ok(locked_generation(tx, account_id, Lock::Share).await?)
}

async fn locked_generation(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    lock: Lock,
) -> sqlx::Result<Option<i64>> {
    let lock_account = match lock {
        Lock::Share => "SELECT 1 FROM cloud_accounts WHERE id = $1 FOR SHARE",
        Lock::NoKeyUpdate => "SELECT 1 FROM cloud_accounts WHERE id = $1 FOR NO KEY UPDATE",
        Lock::Update => "SELECT 1 FROM cloud_accounts WHERE id = $1 FOR UPDATE",
    };
    sqlx::query(lock_account)
        .bind(account_id)
        .execute(&mut **tx)
        .await?;
    // A statement of its own, whose snapshot comes after the lock, so it
    // reads what a change of keys that held the account committed.
    sqlx::query_scalar("SELECT key_generation FROM cloud_account_keys WHERE account_id = $1")
        .bind(account_id)
        .fetch_optional(&mut **tx)
        .await
}

/// Hands out a sign-in or recovery challenge, good once and for a few
/// minutes. `generation` is the one `tx` read under the account's lock
/// together with the key it checked. Each use keeps its own count, so
/// recoveries never push out sign-ins. Its times come from the database's
/// clock.
pub async fn issue(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    purpose: Purpose,
    generation: i64,
) -> AppResult<String> {
    let challenge = insert(tx, account_id, purpose, generation, None).await?;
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
    .execute(&mut **tx)
    .await?;
    Ok(challenge)
}

/// Hands out a challenge for a change the session is about to sign. Each
/// session keeps its own count and asks only so often, so a copied token
/// crowds out no other session's challenges.
pub async fn issue_for_session(
    state: &AppState,
    session: &DeviceSession,
    client: &Ladder,
) -> AppResult<String> {
    let key = LimitKey::of(&session.family_id.to_string(), client);
    if !state.limits.challenges_by_session.allow(&key) {
        return Err(AppError::too_many_requests());
    }
    let mut tx = state.db.begin().await?;
    let generation = key_generation(&mut tx, session.account_id)
        .await?
        .ok_or_else(|| AppError::forbidden(NOT_SIGNED))?;
    let challenge = insert(
        &mut tx,
        session.account_id,
        Purpose::Change,
        generation,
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
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(challenge)
}

async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    purpose: Purpose,
    generation: i64,
    family_id: Option<Uuid>,
) -> AppResult<String> {
    let challenge = hex::encode(random_bytes::<CHALLENGE_BYTES>()?);
    sqlx::query(
        "INSERT INTO cloud_challenges
             (challenge_hash, account_id, purpose, expires_at, key_generation, family_id)
         VALUES ($1, $2, $3, NOW() + make_interval(secs => $4), $5, $6)",
    )
    .bind(digest(&challenge))
    .bind(account_id)
    .bind(purpose.as_str())
    .bind(CHALLENGE_TTL_SECS)
    .bind(generation)
    .bind(family_id)
    .execute(&mut **tx)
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

/// A request the account signed over a challenge that is now used up. It
/// counts only once `hold` passed in the transaction that makes the change.
#[must_use = "a signed request counts only once held"]
pub struct Signed {
    pub account_id: Uuid,
    generation: i64,
    /// The session a change's challenge belongs to.
    family_id: Option<Uuid>,
}

impl Signed {
    /// Locks the account in `tx` and checks that its keys are those the
    /// challenge was issued under, that the operator did not lock it and
    /// that the session that asked for it still stands. A change of keys, a
    /// lock or a sign-out that committed first refuses the request, and one
    /// that comes later waits for `tx`.
    pub async fn hold(&self, tx: &mut Transaction<'_, Postgres>, lock: Lock) -> AppResult<()> {
        let generation = locked_generation(tx, self.account_id, lock).await?;
        if generation != Some(self.generation) {
            return Err(AppError::conflict(KEYS_CHANGED));
        }
        let active = sqlx::query_scalar::<_, bool>(
            "SELECT access_state = 'active' FROM cloud_accounts WHERE id = $1",
        )
        .bind(self.account_id)
        .fetch_one(&mut **tx)
        .await?;
        if !active {
            return Err(AppError::forbidden("this account is locked"));
        }
        if let Some(family_id) = self.family_id {
            let stands = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (
                     SELECT 1 FROM cloud_refresh_tokens
                     WHERE family_id = $1 AND revoked_at IS NULL AND expires_at > NOW()
                 )",
            )
            .bind(family_id)
            .fetch_one(&mut **tx)
            .await?;
            if !stands {
                return Err(AppError::unauthorized("access token is invalid or expired"));
            }
        }
        Ok(())
    }
}

/// Checks that the account's signing key signed this request over one of
/// its challenges for `purpose`, and uses that challenge up.
pub async fn signed_by_account(
    db: &PgPool,
    headers: &HeaderMap,
    request: (&str, &str),
    body: &[u8],
    purpose: Purpose,
) -> AppResult<Signed> {
    let refused = || AppError::forbidden(NOT_SIGNED);
    let (challenge, signature) = headers
        .get(SIGNATURE_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once('.'))
        .ok_or_else(refused)?;
    // Used up outside the caller's transaction, so even a wrong signature
    // costs the challenge.
    let (account_id, key, generation, family_id) =
        sqlx::query_as::<_, (Uuid, String, i64, Option<Uuid>)>(
            "DELETE FROM cloud_challenges c
             USING cloud_account_keys k
             WHERE c.challenge_hash = $1 AND c.purpose = $2 AND c.expires_at > NOW()
               AND k.account_id = c.account_id
             RETURNING c.account_id, k.signing_key, c.key_generation, c.family_id",
        )
        .bind(digest(challenge))
        .bind(purpose.as_str())
        .fetch_optional(db)
        .await?
        .ok_or_else(refused)?;
    verify_change(&signing_key(&key)?, challenge, request, body, signature)?;
    Ok(Signed {
        account_id,
        generation,
        family_id,
    })
}

/// Checks a change a signed-in device signed over a challenge it asked for,
/// so a token alone changes nothing.
pub async fn signed_by_session(
    db: &PgPool,
    session: &DeviceSession,
    headers: &HeaderMap,
    (method, uri): (&Method, &Uri),
    body: &[u8],
) -> AppResult<Signed> {
    let signed = signed_by_account(
        db,
        headers,
        (method.as_str(), uri.path()),
        body,
        Purpose::Change,
    )
    .await?;
    if signed.account_id != session.account_id || signed.family_id != Some(session.family_id) {
        return Err(AppError::forbidden(NOT_SIGNED));
    }
    Ok(signed)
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
