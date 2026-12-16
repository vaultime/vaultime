// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

use axum::extract::FromRequestParts;
use axum::http::header;
use axum::http::request::Parts;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::AppState;
use crate::config::Config;
use crate::connections::SignedIn;
use crate::constants::{
    ACCESS_TOKEN_TTL_MINUTES, REFRESH_TOKEN_BYTES, REFRESH_TOKEN_TTL_DAYS,
    REPLACED_TOKEN_GRACE_SECS, SECS_PER_HOUR, SIGN_UP_CODE_FAILURES_FORGOTTEN_SECS,
    SIGN_UP_CODE_FAILURES_PER_DAY,
};
use crate::error::{AppError, AppResult, whole_units};
use crate::requests::Work;

#[derive(Debug, Clone)]
pub struct AuthenticatedAccount {
    pub account_id: Uuid,
}

/// A session from 0.8 on, which belongs to one device of the account.
#[derive(Debug, Clone)]
pub struct DeviceSession {
    pub account_id: Uuid,
    pub device_id: Uuid,
    pub family_id: Uuid,
}

/// The account of a signed-in caller, for the list of backups an app of
/// 0.8 reads with the session of 0.7 it moves.
pub trait AccountSession: FromRequestParts<AppState, Rejection = AppError> + Send {
    fn account_id(&self) -> Uuid;
}

impl AccountSession for AuthenticatedAccount {
    fn account_id(&self) -> Uuid {
        self.account_id
    }
}

impl AccountSession for DeviceSession {
    fn account_id(&self) -> Uuid {
        self.account_id
    }
}

/// Sessions of 0.7 name the account's email, sessions from 0.8 on the
/// refresh token family and the device instead.
#[derive(Debug, Serialize, Deserialize)]
struct AccessClaims {
    sub: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    exp: usize,
    iat: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sid: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    did: Option<Uuid>,
}

/// Surrounding spaces from `.env` or a pasted message do not count.
pub fn signup_code_digest(code: &str) -> [u8; 32] {
    Sha256::digest(code.trim().as_bytes()).into()
}

/// Checks the code a sign-up sent. Wrong codes count for the whole server
/// in the database, from the first one on, and once
/// `SIGN_UP_CODE_FAILURES_PER_DAY` came within a day of it, no code passes
/// until that day is over, the right one neither, so no number of
/// addresses, no full rate limiter and no restart lets guessing go on. A
/// right code counts nothing. Digests are compared, so how long it takes
/// tells nothing about the code.
pub async fn check_signup_code(
    db: &PgPool,
    expected: &[u8; 32],
    sent: Option<&str>,
) -> AppResult<()> {
    let Some(sent) = sent else {
        return Err(AppError::forbidden("this server needs a sign-up code"));
    };
    // Refused without the row's lock while the day's guesses are used up.
    let used_up = sqlx::query_scalar::<_, i64>(
        "SELECT CEIL(EXTRACT(EPOCH FROM counting_since + make_interval(secs => $1) - NOW()))::BIGINT
         FROM cloud_sign_up_code_failures
         WHERE id = 1 AND failures >= $2 AND counting_since > NOW() - make_interval(secs => $1)",
    )
    .bind(SIGN_UP_CODE_FAILURES_FORGOTTEN_SECS)
    .bind(SIGN_UP_CODE_FAILURES_PER_DAY)
    .fetch_optional(db)
    .await?;
    if let Some(wait_secs) = used_up {
        return Err(too_many_wrong_codes(wait_secs));
    }
    // Locks the row, so codes sent at once are counted one after another.
    let mut tx = db.begin().await?;
    let used_up = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT CASE WHEN failures >= $2 AND counting_since > NOW() - make_interval(secs => $1)
             THEN CEIL(EXTRACT(EPOCH FROM counting_since + make_interval(secs => $1) - NOW()))::BIGINT
         END
         FROM cloud_sign_up_code_failures WHERE id = 1 FOR UPDATE",
    )
    .bind(SIGN_UP_CODE_FAILURES_FORGOTTEN_SECS)
    .bind(SIGN_UP_CODE_FAILURES_PER_DAY)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    if let Some(wait_secs) = used_up {
        return Err(too_many_wrong_codes(wait_secs));
    }
    if signup_code_digest(sent) == *expected {
        return Ok(());
    }
    // The first wrong code, and the first a day after the count began,
    // starts the count.
    sqlx::query(
        "INSERT INTO cloud_sign_up_code_failures AS f (id, failures, counting_since)
         VALUES (1, 1, NOW())
         ON CONFLICT (id) DO UPDATE SET (failures, counting_since) = (
             CASE WHEN f.counting_since <= NOW() - make_interval(secs => $1)
                 THEN 1 ELSE f.failures + 1 END,
             CASE WHEN f.counting_since <= NOW() - make_interval(secs => $1)
                 THEN NOW() ELSE f.counting_since END
         )",
    )
    .bind(SIGN_UP_CODE_FAILURES_FORGOTTEN_SECS)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Err(AppError::forbidden("the sign-up code is not right"))
}

fn too_many_wrong_codes(wait_secs: i64) -> AppError {
    let hours = whole_units(wait_secs, SECS_PER_HOUR, "hour");
    AppError::TooManyRequests(format!(
        "this server took too many wrong sign-up codes today. Try again in {hours}."
    ))
}

pub fn hash_refresh_token(token: &str, pepper: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(pepper.as_bytes());
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn generate_refresh_token() -> AppResult<String> {
    Ok(URL_SAFE_NO_PAD.encode(random_bytes::<REFRESH_TOKEN_BYTES>()?))
}

pub fn random_bytes<const N: usize>() -> AppResult<[u8; N]> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes)?;
    Ok(bytes)
}

pub fn create_access_token(
    config: &Config,
    account_id: Uuid,
    email: &str,
) -> AppResult<(String, DateTime<Utc>)> {
    let issued_at = Utc::now();
    let expires_at = issued_at + Duration::minutes(ACCESS_TOKEN_TTL_MINUTES);
    let claims = AccessClaims {
        sub: account_id.to_string(),
        email: Some(email.to_string()),
        exp: unix_seconds(expires_at),
        iat: unix_seconds(issued_at),
        sid: None,
        did: None,
    };
    sign_claims(config, &claims, expires_at)
}

/// An access token of a session that belongs to one device.
pub fn create_device_access_token(
    config: &Config,
    session: &DeviceSession,
) -> AppResult<(String, DateTime<Utc>)> {
    let issued_at = Utc::now();
    let expires_at = issued_at + Duration::minutes(ACCESS_TOKEN_TTL_MINUTES);
    let claims = AccessClaims {
        sub: session.account_id.to_string(),
        email: None,
        exp: unix_seconds(expires_at),
        iat: unix_seconds(issued_at),
        sid: Some(session.family_id),
        did: Some(session.device_id),
    };
    sign_claims(config, &claims, expires_at)
}

fn sign_claims(
    config: &Config,
    claims: &AccessClaims,
    expires_at: DateTime<Utc>,
) -> AppResult<(String, DateTime<Utc>)> {
    let token = EncodingKey::from_secret(config.access_token_secret.as_bytes())
        .and_then(|key| encode(&Header::default(), claims, &key))
        .map_err(|error| AppError::internal(format!("failed to sign access token: {error}")))?;

    Ok((token, expires_at))
}

/// Checks the HS256 signature and expiry and returns the account id from
/// `sub`, for a session of 0.7.
pub fn decode_access_token(config: &Config, token: &str) -> AppResult<Uuid> {
    let claims = decode_claims(config, token)?;
    if claims.sid.is_some() {
        return Err(AppError::unauthorized("access token is invalid or expired"));
    }
    Uuid::parse_str(&claims.sub)
        .map_err(|_| AppError::unauthorized("access token is invalid or expired"))
}

fn decode_claims(config: &Config, token: &str) -> AppResult<AccessClaims> {
    decode_claims_by(config, token, &Validation::default())
}

/// The claims of `token` once its signature checks, and what else
/// `validation` asks for.
fn decode_claims_by(
    config: &Config,
    token: &str,
    validation: &Validation,
) -> AppResult<AccessClaims> {
    let rejected = || AppError::unauthorized("access token is invalid or expired");

    let key = DecodingKey::from_secret(config.access_token_secret.as_bytes()).map_err(|error| {
        AppError::internal(format!("failed to read the access token secret: {error}"))
    })?;
    let decoded = decode::<AccessClaims>(token, &key, validation).map_err(|error| {
        tracing::debug!(error = %error, "rejected access token");
        rejected()
    })?;
    Ok(decoded.claims)
}

/// The device of a request's access token, from its signature and expiry
/// alone, which reads no database, so a request id is claimed before the
/// session is looked up. None without a sound token of a device.
pub fn device_of_token(config: &Config, parts: &Parts) -> Option<Uuid> {
    let claims = decode_claims(config, bearer_token(parts).ok()?).ok()?;
    claims.sid?;
    claims.did
}

/// `device_of_token` for a token whose signature checks, also once its time
/// ran out. It only looks up the stored answer of a change that ended its
/// session, which holds no secret.
pub fn device_of_late_token(config: &Config, parts: &Parts) -> Option<Uuid> {
    let claims = decode_claims_by(config, bearer_token(parts).ok()?, &late_validation()).ok()?;
    claims.sid?;
    claims.did
}

/// The device of the access token a renewal replaces, which it may send
/// along, from its signature alone, also once it ran out, up to
/// `REPLACED_TOKEN_GRACE_SECS` ago. It reads no database and gives the
/// renewal no authority, which its refresh token alone carries, so it only
/// counts the renewal among its device's places (`limits::places`).
pub fn device_of_replaced_token(config: &Config, parts: &Parts) -> Option<Uuid> {
    let validation = Validation {
        leeway: u64::try_from(REPLACED_TOKEN_GRACE_SECS).ok()?,
        ..Validation::default()
    };
    let claims = decode_claims_by(config, bearer_token(parts).ok()?, &validation).ok()?;
    claims.sid?;
    claims.did
}

/// The family of the refresh token `presented`, which the request of `work`
/// renews, for which it takes a place of its account (`limits::places`).
/// Only a family that still holds a live token, so an ended one replays no
/// tokens that no longer work, and a token of it claims nothing and holds
/// no place. A token that `rotate` would renew is live, or was replaced by
/// one that is.
pub async fn family_to_renew(state: &AppState, work: &Work, presented: &str) -> AppResult<Uuid> {
    let (family, account) = sqlx::query_as::<_, (Uuid, Uuid)>(
        "SELECT t.family_id, t.account_id FROM cloud_refresh_tokens t
         WHERE t.token_hash = $1 AND EXISTS (
             SELECT 1 FROM cloud_refresh_tokens l
             WHERE l.family_id = t.family_id AND l.revoked_at IS NULL
               AND l.expires_at > NOW())",
    )
    .bind(hash_refresh_token(
        presented,
        &state.config.refresh_token_pepper,
    ))
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::unauthorized("refresh token is invalid or expired"))?;
    state.limits.hold_renewal(account, work)?;
    Ok(family)
}

/// Checks the signature and every claim but the token's expiry.
fn late_validation() -> Validation {
    Validation {
        validate_exp: false,
        ..Validation::default()
    }
}

/// `token` signed again as one that ran out an hour ago, for the tests.
#[cfg(all(test, feature = "db-tests"))]
pub fn ran_out(config: &Config, token: &str) -> String {
    ran_out_since(config, token, Duration::hours(1))
}

/// `token` signed again as one that ran out `ago`, for the tests.
#[cfg(all(test, feature = "db-tests"))]
pub fn ran_out_since(config: &Config, token: &str, ago: Duration) -> String {
    let mut claims = decode_claims_by(config, token, &late_validation()).unwrap();
    let expired = Utc::now() - ago;
    claims.exp = unix_seconds(expired);
    claims.iat = unix_seconds(expired - Duration::minutes(ACCESS_TOKEN_TTL_MINUTES));
    sign_claims(config, &claims, expired).unwrap().0
}

/// The account of a request's access token of 0.7, as `device_of_token`.
pub fn old_account_of_token(config: &Config, parts: &Parts) -> Option<Uuid> {
    decode_access_token(config, bearer_token(parts).ok()?).ok()
}

fn bearer_token(parts: &Parts) -> AppResult<&str> {
    parts
        .headers
        .get(header::AUTHORIZATION)
        .ok_or_else(|| AppError::unauthorized("missing Authorization header"))?
        .to_str()
        .map_err(|_| AppError::unauthorized("invalid Authorization header"))?
        .strip_prefix("Bearer ")
        .ok_or_else(|| AppError::unauthorized("expected Bearer token"))
}

/// A valid token is not enough. The device must still belong to the account
/// and its session must not have ended, so removing a device or signing it
/// out takes effect on its next request.
impl FromRequestParts<AppState> for DeviceSession {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> AppResult<Self> {
        let rejected = || AppError::unauthorized("access token is invalid or expired");
        let claims = decode_claims(&state.config, bearer_token(parts)?)?;
        let session = Self {
            account_id: Uuid::parse_str(&claims.sub).map_err(|_| rejected())?,
            device_id: claims.did.ok_or_else(rejected)?,
            family_id: claims.sid.ok_or_else(rejected)?,
        };
        let access_state = sqlx::query_scalar::<_, String>(
            "SELECT a.access_state FROM cloud_accounts a
             WHERE a.id = $1
               AND EXISTS (SELECT 1 FROM cloud_devices d WHERE d.id = $2 AND d.account_id = a.id)
               AND EXISTS (
                   SELECT 1 FROM cloud_refresh_tokens t
                   WHERE t.family_id = $3 AND t.device_id = $2
                     AND t.revoked_at IS NULL AND t.expires_at > NOW()
               )",
        )
        .bind(session.account_id)
        .bind(session.device_id)
        .bind(session.family_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(rejected)?;
        if access_state != "active" {
            return Err(AppError::forbidden("this account is locked"));
        }
        Ok(session)
    }
}

pub fn refresh_token_expiry() -> DateTime<Utc> {
    Utc::now() + Duration::days(REFRESH_TOKEN_TTL_DAYS)
}

fn unix_seconds(value: DateTime<Utc>) -> usize {
    usize::try_from(value.timestamp()).unwrap_or_default()
}

/// A valid token is not enough. The account must still exist and be active, so revoking access
/// takes effect before the token expires. An account that moved to 0.8 takes no session of 0.7.
impl FromRequestParts<AppState> for AuthenticatedAccount {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> AppResult<Self> {
        let account_id = decode_access_token(&state.config, bearer_token(parts)?)?;

        let (access_state, moved) = sqlx::query_as::<_, (String, bool)>(
            "SELECT a.access_state,
                    EXISTS(SELECT 1 FROM cloud_account_keys k WHERE k.account_id = a.id)
             FROM cloud_accounts a WHERE a.id = $1",
        )
        .bind(account_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::unauthorized("access token is invalid or expired"))?;

        if moved {
            return Err(AppError::unauthorized(
                "this account moved to a newer Vaultime. Update the app and sign in again.",
            ));
        }
        if access_state != "active" {
            return Err(AppError::forbidden("this account is locked"));
        }
        Ok(Self { account_id })
    }
}

/// The account of a request's access token whose signature and expiry
/// check, with who sent it: its device, or for a session of 0.7 its
/// account. It reads no database, so a request takes its places among those
/// in flight before anything else (`limits::places`).
pub fn holder_of_token(config: &Config, parts: &Parts) -> Option<(Uuid, SignedIn)> {
    let claims = decode_claims(config, bearer_token(parts).ok()?).ok()?;
    let account = Uuid::parse_str(&claims.sub).ok()?;
    match (claims.sid, claims.did) {
        (Some(_), Some(device)) => Some((account, SignedIn::Device(device))),
        (None, None) => Some((account, SignedIn::OldAccount(account))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Known answers computed with sha2 0.10 and jsonwebtoken 9, so a dependency update that
    // changes how stored tokens verify fails here. The refresh vector also matches Python
    // hashlib, and ACCESS_TOKEN comes from Python hmac.
    const REFRESH_HASH: &str = "a7cd44fe97cd3560610062a1b4f308a6c24e4e7fe06c7ec0d42421475929140d";
    const ACCESS_SECRET: &str = "test-access-secret";
    const PINNED_ACCOUNT_ID: &str = "7f1c1f5e-3c1a-4f7e-9d3b-2a4c5e6f7a8b";
    const ACCESS_TOKEN: &str = "eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzI1NiJ9.eyJzdWIiOiI3ZjFjMWY1ZS0zYzFhLTRmN2UtOWQzYi0yYTRjNWU2ZjdhOGIiLCJlbWFpbCI6InBsYXllckBleGFtcGxlLmNvbSIsImV4cCI6NDEwMjQ0NDgwMCwiaWF0IjoxNzY3MjI1NjAwfQ.HWeMqSOstH2WqjkUHuAmhC3GLFUs_S2pAOPCQr-tm5E";

    fn test_config() -> Config {
        Config {
            access_token_secret: ACCESS_SECRET.into(),
            ..Config::for_tests()
        }
    }

    fn pinned_claims() -> AccessClaims {
        AccessClaims {
            sub: PINNED_ACCOUNT_ID.into(),
            email: Some("player@example.com".into()),
            exp: 4_102_444_800,
            iat: 1_767_225_600,
            sid: None,
            did: None,
        }
    }

    #[test]
    fn widest_device_token_fits() {
        let claims = AccessClaims {
            sub: Uuid::nil().to_string(),
            email: None,
            exp: usize::MAX,
            iat: usize::MAX,
            sid: Some(Uuid::nil()),
            did: Some(Uuid::nil()),
        };
        let (token, _) = sign_claims(&test_config(), &claims, Utc::now()).unwrap();
        assert_eq!(token.len(), crate::constants::ACCESS_TOKEN_MAX_CHARS);
    }

    #[test]
    fn refresh_hash_matches_pinned_vector() {
        assert_eq!(
            hash_refresh_token("test-refresh-token", "test-pepper"),
            REFRESH_HASH
        );
    }

    #[test]
    fn decodes_a_pinned_access_token() {
        let account_id = decode_access_token(&test_config(), ACCESS_TOKEN).unwrap();
        assert_eq!(account_id.to_string(), PINNED_ACCOUNT_ID);

        let decoded = decode::<AccessClaims>(
            ACCESS_TOKEN,
            &DecodingKey::from_secret(ACCESS_SECRET.as_bytes()).unwrap(),
            &Validation::default(),
        )
        .unwrap();
        let expected = pinned_claims();
        assert_eq!(decoded.header.alg, jsonwebtoken::Algorithm::HS256);
        assert_eq!(decoded.claims.email, expected.email);
        assert_eq!(decoded.claims.exp, expected.exp);
        assert_eq!(decoded.claims.iat, expected.iat);
    }

    #[test]
    fn encodes_pinned_access_token() {
        let token = encode(
            &Header::default(),
            &pinned_claims(),
            &EncodingKey::from_secret(ACCESS_SECRET.as_bytes()).unwrap(),
        )
        .unwrap();
        assert_eq!(token, ACCESS_TOKEN);
    }

    #[test]
    fn issued_access_tokens_use_hs256() {
        let config = test_config();
        let account_id = Uuid::new_v4();
        let (token, _) = create_access_token(&config, account_id, "player@example.com").unwrap();
        let header = jsonwebtoken::decode_header(&token).unwrap();
        assert_eq!(header.alg, jsonwebtoken::Algorithm::HS256);
        assert_eq!(decode_access_token(&config, &token).unwrap(), account_id);
    }

    #[test]
    fn device_token_names_session() {
        // It never decodes as an access token of the old kind.
        let config = test_config();
        let session = DeviceSession {
            account_id: Uuid::new_v4(),
            device_id: Uuid::new_v4(),
            family_id: Uuid::new_v4(),
        };
        let (token, _) = create_device_access_token(&config, &session).unwrap();
        let claims = decode_claims(&config, &token).unwrap();
        assert_eq!(claims.sid, Some(session.family_id));
        assert_eq!(claims.did, Some(session.device_id));
        assert_eq!(claims.email, None);
        assert!(matches!(
            decode_access_token(&config, &token),
            Err(AppError::Unauthorized(_))
        ));
    }

    #[test]
    fn rejects_tokens_of_another_secret() {
        let mut config = test_config();
        config.access_token_secret = "another-secret".into();
        assert!(matches!(
            decode_access_token(&config, ACCESS_TOKEN),
            Err(AppError::Unauthorized(_))
        ));
    }

    #[test]
    fn generates_distinct_refresh_tokens() {
        let first = generate_refresh_token().unwrap();
        assert_eq!(first.len(), 43);
        assert_ne!(first, generate_refresh_token().unwrap());
    }

    #[test]
    fn codes_count_without_spaces() {
        let expected = signup_code_digest("river-lantern-42");
        assert_eq!(signup_code_digest(" river-lantern-42\n"), expected);
        assert_ne!(signup_code_digest("River-Lantern-42"), expected);
    }

    #[test]
    fn code_wait_in_whole_hours() {
        let message = |seconds| too_many_wrong_codes(seconds).to_string();
        assert!(message(0).ends_with("in 1 hour."));
        assert!(message(SECS_PER_HOUR).ends_with("in 1 hour."));
        assert!(message(SECS_PER_HOUR + 1).ends_with("in 2 hours."));
    }
}
