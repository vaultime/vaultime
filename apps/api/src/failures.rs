// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Wrong passwords in a row per account name, kept in the database. After
//! `SIGN_IN_FAILURES_BEFORE_WAIT` of them each further try waits twice as
//! long as the last, so guessing stays slow across restarts. A right
//! password forgets the count.

use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};
use sqlx::PgExecutor;

use crate::constants::{
    SIGN_IN_FAILURES_BEFORE_WAIT, SIGN_IN_FAILURES_FORGOTTEN_SECS, SIGN_IN_FIRST_WAIT_SECS,
    SIGN_IN_LONGEST_WAIT_SECS,
};
use crate::error::{AppError, AppResult};

/// How a name is kept, so a typed name that belongs to no account is never
/// stored as typed.
pub fn name_key(name: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"vaultime sign-in name v1\n");
    hasher.update(name.as_bytes());
    hex::encode(hasher.finalize())
}

/// Refuses a sign-in while the name waits after too many wrong passwords.
pub async fn check<'e>(db: impl PgExecutor<'e>, key: &str) -> AppResult<()> {
    let retry_after = sqlx::query_scalar::<_, Option<chrono::DateTime<Utc>>>(
        "SELECT retry_after FROM cloud_sign_in_failures WHERE name_hash = $1",
    )
    .bind(key)
    .fetch_optional(db)
    .await?
    .flatten();
    match retry_after {
        Some(at) if at > Utc::now() => Err(waiting((at - Utc::now()).num_seconds())),
        _ => Ok(()),
    }
}

/// Counts a wrong password and sets the wait once there were enough.
pub async fn record<'e>(db: impl PgExecutor<'e> + Copy, key: &str) -> AppResult<()> {
    let failures = sqlx::query_scalar::<_, i32>(
        "INSERT INTO cloud_sign_in_failures (name_hash, failures, last_failed_at)
         VALUES ($1, 1, NOW())
         ON CONFLICT (name_hash) DO UPDATE
         SET failures = cloud_sign_in_failures.failures + 1, last_failed_at = NOW()
         RETURNING failures",
    )
    .bind(key)
    .fetch_one(db)
    .await?;
    if let Some(wait) = wait_secs(failures) {
        sqlx::query("UPDATE cloud_sign_in_failures SET retry_after = $2 WHERE name_hash = $1")
            .bind(key)
            .bind(Utc::now() + Duration::seconds(wait))
            .execute(db)
            .await?;
    }
    Ok(())
}

/// Forgets the count after a right password.
pub async fn forget<'e>(db: impl PgExecutor<'e>, key: &str) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_sign_in_failures WHERE name_hash = $1")
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}

/// Drops counts nobody added to for a day, names of no account included.
pub async fn prune<'e>(db: impl PgExecutor<'e>) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_sign_in_failures WHERE last_failed_at < $1")
        .bind(Utc::now() - Duration::seconds(SIGN_IN_FAILURES_FORGOTTEN_SECS))
        .execute(db)
        .await?;
    Ok(())
}

/// The wait after `failures` wrong passwords in a row, None before the first.
fn wait_secs(failures: i32) -> Option<i64> {
    let past = failures - SIGN_IN_FAILURES_BEFORE_WAIT;
    if past < 0 {
        return None;
    }
    let doubled = SIGN_IN_FIRST_WAIT_SECS.saturating_mul(1_i64 << past.min(30));
    Some(doubled.min(SIGN_IN_LONGEST_WAIT_SECS))
}

fn waiting(seconds: i64) -> AppError {
    let minutes = (seconds + 59) / 60;
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    AppError::TooManyRequests(format!(
        "too many wrong passwords for this account. Try again in {minutes} {unit}."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_up_to_its_longest() {
        let before = SIGN_IN_FAILURES_BEFORE_WAIT;
        assert_eq!(wait_secs(before - 1), None);
        assert_eq!(wait_secs(before), Some(SIGN_IN_FIRST_WAIT_SECS));
        assert_eq!(wait_secs(before + 1), Some(SIGN_IN_FIRST_WAIT_SECS * 2));
        assert_eq!(wait_secs(before + 3), Some(SIGN_IN_FIRST_WAIT_SECS * 8));
        assert_eq!(wait_secs(before + 40), Some(SIGN_IN_LONGEST_WAIT_SECS));
        assert_eq!(wait_secs(i32::MAX), Some(SIGN_IN_LONGEST_WAIT_SECS));
    }

    #[test]
    fn names_are_kept_as_hashes() {
        let key = name_key("player@example.com");
        assert_eq!(key.len(), 64);
        assert!(!key.contains("player"));
        assert_ne!(key, name_key("other@example.com"));
    }

    #[test]
    fn the_wait_reads_in_whole_minutes() {
        let message = |seconds| match waiting(seconds) {
            AppError::TooManyRequests(message) => message,
            other => panic!("{other:?}"),
        };
        assert!(message(30).ends_with("in 1 minute."));
        assert!(message(61).ends_with("in 2 minutes."));
    }
}
