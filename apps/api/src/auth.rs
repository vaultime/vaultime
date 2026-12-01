// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

use std::sync::OnceLock;

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{Error as PasswordHashError, PasswordHasher, PasswordVerifier};
use axum::extract::FromRequestParts;
use axum::http::header;
use axum::http::request::Parts;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::AppState;
use crate::config::Config;
use crate::constants::{
    ACCESS_TOKEN_TTL_MINUTES, EMAIL_MAX_CHARS, HASH_QUEUE_WAIT_SECS, MIN_PASSWORD_CHARS,
    REFRESH_TOKEN_BYTES, REFRESH_TOKEN_TTL_DAYS,
};
use crate::error::{AppError, AppResult};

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

/// The account of a signed-in caller, for the routes apps of 0.7 and of 0.8
/// share until 0.7 is gone.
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

pub fn normalize_email(raw: &str) -> AppResult<String> {
    let email = raw.trim().to_ascii_lowercase();
    if email.is_empty() || !email.contains('@') || email.chars().count() > EMAIL_MAX_CHARS {
        return Err(AppError::bad_request("a valid email address is required"));
    }

    Ok(email)
}

pub fn check_password_length(password: &str) -> AppResult<()> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(AppError::bad_request(format!(
            "password must be at least {MIN_PASSWORD_CHARS} characters long"
        )));
    }
    Ok(())
}

pub fn hash_password(password: &str) -> AppResult<String> {
    check_password_length(password)?;
    Ok(Argon2::default()
        .hash_password(password.as_bytes())?
        .to_string())
}

/// Runs a password hash on the blocking pool, a few at a time, so
/// a burst of sign-ins cannot stall the other requests or the memory.
pub async fn run_hash<T: Send + 'static>(
    state: &AppState,
    work: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let _permit = tokio::time::timeout(
        std::time::Duration::from_secs(HASH_QUEUE_WAIT_SECS),
        state.limits.hashing.acquire(),
    )
    .await
    .map_err(|_| AppError::too_many_requests())?
    .map_err(|error| AppError::internal(format!("hashing is closed: {error}")))?;
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| AppError::internal(format!("hashing failed: {error}")))?
}

/// Verifies a password against a throwaway hash, so an unknown email takes
/// as long to reject as a wrong password.
pub fn verify_against_dummy(password: &str) -> AppResult<()> {
    static DUMMY_HASH: OnceLock<String> = OnceLock::new();
    let hash = DUMMY_HASH.get_or_init(|| {
        Argon2::default()
            .hash_password(b"vaultime-unknown-account")
            .map(|hash| hash.to_string())
            .unwrap_or_default()
    });
    if !hash.is_empty() {
        verify_password(password, hash)?;
    }
    Ok(())
}

/// The Argon2 parameters come from the stored PHC string, so hashes created with older defaults
/// keep verifying.
pub fn verify_password(password: &str, stored_hash: &str) -> AppResult<bool> {
    let parsed = PasswordHash::new(stored_hash)
        .map_err(|error| AppError::internal(format!("stored password hash is invalid: {error}")))?;

    match Argon2::default().verify_password(password.as_bytes(), &parsed) {
        Ok(()) => Ok(true),
        Err(PasswordHashError::PasswordInvalid) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Surrounding spaces from `.env` or a pasted message do not count.
pub fn signup_code_digest(code: &str) -> [u8; 32] {
    Sha256::digest(code.trim().as_bytes()).into()
}

/// Compares digests, so how long it takes tells nothing about the code.
pub fn check_signup_code(expected: &[u8; 32], sent: Option<&str>) -> AppResult<()> {
    let Some(sent) = sent else {
        return Err(AppError::forbidden(
            "this server needs a sign-up code, which Vaultime asks for from version 0.7.1 on",
        ));
    };
    if signup_code_digest(sent) != *expected {
        return Err(AppError::forbidden("the sign-up code is not right"));
    }
    Ok(())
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
    let token = encode(
        &Header::default(),
        claims,
        &EncodingKey::from_secret(config.access_token_secret.as_bytes()),
    )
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
    let rejected = || AppError::unauthorized("access token is invalid or expired");

    let decoded = decode::<AccessClaims>(
        token,
        &DecodingKey::from_secret(config.access_token_secret.as_bytes()),
        &Validation::default(),
    )
    .map_err(|error| {
        tracing::debug!(error = %error, "rejected access token");
        rejected()
    })?;
    Ok(decoded.claims)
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

#[cfg(test)]
mod tests {
    use super::*;

    // Known answers computed with argon2 0.5, sha2 0.10 and jsonwebtoken 9, so a dependency
    // update that changes how stored hashes and tokens verify fails here. The refresh vector also
    // matches Python hashlib, and ACCESS_TOKEN comes from Python hmac.
    const REFRESH_HASH: &str = "a7cd44fe97cd3560610062a1b4f308a6c24e4e7fe06c7ec0d42421475929140d";
    const PASSWORD: &str = "correct horse battery";
    const PASSWORD_HASHES: [&str; 2] = [
        "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0c2FsdA$iPOQ5f2O21FsjnBvo1AiFcDuSXciCnKUrXFO+yfgNoM",
        "$argon2id$v=19$m=19456,t=2,p=1$IEwE8AixcRI3RoMdp+C9IA$mrpXCTXBgs8ZvrjuLgA7Fok6qdUhdewblGqYoW6KzYs",
    ];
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
    fn refresh_token_hash_matches_pinned_vector() {
        assert_eq!(
            hash_refresh_token("test-refresh-token", "test-pepper"),
            REFRESH_HASH
        );
    }

    #[test]
    fn verifies_existing_password_hashes() {
        for stored in PASSWORD_HASHES {
            assert!(verify_password(PASSWORD, stored).unwrap());
            assert!(!verify_password("wrong horse battery", stored).unwrap());
        }
    }

    #[test]
    fn new_password_hashes_round_trip() {
        let stored = hash_password(PASSWORD).unwrap();
        assert!(stored.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(verify_password(PASSWORD, &stored).unwrap());
    }

    #[test]
    fn rejects_short_passwords() {
        assert!(matches!(
            hash_password("too-short"),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn decodes_a_pinned_access_token() {
        let account_id = decode_access_token(&test_config(), ACCESS_TOKEN).unwrap();
        assert_eq!(account_id.to_string(), PINNED_ACCOUNT_ID);

        let decoded = decode::<AccessClaims>(
            ACCESS_TOKEN,
            &DecodingKey::from_secret(ACCESS_SECRET.as_bytes()),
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
            &EncodingKey::from_secret(ACCESS_SECRET.as_bytes()),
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
    fn a_device_token_names_its_session_and_is_no_old_token() {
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
    fn rejects_tokens_signed_with_another_secret() {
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
    fn only_the_set_sign_up_code_passes() {
        let expected = signup_code_digest("river-lantern-42");
        assert!(check_signup_code(&expected, Some("river-lantern-42")).is_ok());
        assert!(check_signup_code(&expected, Some(" river-lantern-42\n")).is_ok());
        let refused = |sent| match check_signup_code(&expected, sent) {
            Err(AppError::Forbidden(message)) => message,
            other => panic!("{sent:?} gave {other:?}"),
        };
        assert_eq!(
            refused(Some("River-Lantern-42")),
            "the sign-up code is not right"
        );
        assert_eq!(refused(Some("")), "the sign-up code is not right");
        assert!(refused(None).contains("from version 0.7.1 on"));
    }
}
