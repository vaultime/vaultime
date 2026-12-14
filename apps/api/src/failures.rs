// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Sign-in tries in a row per account name, kept in the database. After
//! `SIGN_IN_FAILURES_BEFORE_WAIT` of them each further try waits twice as
//! long as the last, so guessing stays slow across restarts. A right
//! password or recovery key forgets the count, and it starts over a day
//! after it began, so one address, held to a few tries a day in memory
//! while the server runs, stays below the wait.

use chrono::{DateTime, Duration, Utc};
use sqlx::{PgExecutor, PgPool};

use crate::config::Config;
use crate::constants::{
    SECS_PER_MINUTE, SIGN_IN_FAILURES_BEFORE_WAIT, SIGN_IN_FAILURES_FORGOTTEN_SECS,
    SIGN_IN_FIRST_WAIT_SECS, SIGN_IN_LONGEST_WAIT_SECS,
};
use crate::error::{AppError, AppResult};
use crate::keys::keyed_hash;

/// How a name is kept, so a typed name that belongs to no account is never
/// stored as typed. Keyed with the server's hash secret, so a copy of the
/// database alone cannot be matched against a list of likely names.
pub fn name_key(config: &Config, name: &str) -> String {
    hex::encode(keyed_hash(
        config.hash_secret.as_bytes(),
        "vaultime sign-in name v2",
        name.as_bytes(),
    ))
}

/// Counts a try before its password is checked, and refuses it while the
/// name waits. The count is taken under the row's lock, so tries sent at
/// once cannot all pass before the wait starts. One statement makes or
/// locks the row, so a `forget` or `prune` that drops it meanwhile only
/// makes it anew.
pub async fn attempt(db: &PgPool, key: &str) -> AppResult<()> {
    let mut tx = db.begin().await?;
    let (mut failures, mut retry_after, mut counting_since) =
        sqlx::query_as::<_, (i32, Option<DateTime<Utc>>, DateTime<Utc>)>(
            "INSERT INTO cloud_sign_in_failures AS f (name_hash, failures)
             VALUES ($1, 0)
             ON CONFLICT (name_hash) DO UPDATE SET failures = f.failures
             RETURNING failures, retry_after, counting_since",
        )
        .bind(key)
        .fetch_one(&mut *tx)
        .await?;
    let now = Utc::now();
    if counting_since + Duration::seconds(SIGN_IN_FAILURES_FORGOTTEN_SECS) <= now {
        (failures, retry_after, counting_since) = (0, None, now);
    }
    if let Some(at) = retry_after.filter(|at| *at > now) {
        return Err(waiting((at - now).num_seconds()));
    }
    let failures = failures.saturating_add(1);
    sqlx::query(
        "UPDATE cloud_sign_in_failures
         SET failures = $2, retry_after = $3, counting_since = $4
         WHERE name_hash = $1",
    )
    .bind(key)
    .bind(failures)
    .bind(wait_secs(failures).map(|wait| now + Duration::seconds(wait)))
    .bind(counting_since)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Forgets the count after a right password or recovery key.
pub async fn forget<'e>(db: impl PgExecutor<'e>, key: &str) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_sign_in_failures WHERE name_hash = $1")
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}

/// Drops counts that began over a day ago, names of no account included, as
/// the next try would start them over anyway.
pub async fn prune<'e>(db: impl PgExecutor<'e>) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_sign_in_failures WHERE counting_since < $1")
        .bind(Utc::now() - Duration::seconds(SIGN_IN_FAILURES_FORGOTTEN_SECS))
        .execute(db)
        .await?;
    Ok(())
}

/// The wait after `failures` tries in a row, None before the first.
fn wait_secs(failures: i32) -> Option<i64> {
    let past = failures - SIGN_IN_FAILURES_BEFORE_WAIT;
    if past < 0 {
        return None;
    }
    let doubled = SIGN_IN_FIRST_WAIT_SECS.saturating_mul(1_i64 << past.min(30));
    Some(doubled.min(SIGN_IN_LONGEST_WAIT_SECS))
}

fn waiting(seconds: i64) -> AppError {
    let minutes = (seconds + SECS_PER_MINUTE - 1) / SECS_PER_MINUTE;
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    AppError::TooManyRequests(format!(
        "too many wrong passwords for this account. Try again in {minutes} {unit}."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_doubles_up_to_longest() {
        let before = SIGN_IN_FAILURES_BEFORE_WAIT;
        assert_eq!(wait_secs(before - 1), None);
        assert_eq!(wait_secs(before), Some(SIGN_IN_FIRST_WAIT_SECS));
        assert_eq!(wait_secs(before + 1), Some(SIGN_IN_FIRST_WAIT_SECS * 2));
        assert_eq!(wait_secs(before + 3), Some(SIGN_IN_FIRST_WAIT_SECS * 8));
        assert_eq!(wait_secs(before + 40), Some(SIGN_IN_LONGEST_WAIT_SECS));
        assert_eq!(wait_secs(i32::MAX), Some(SIGN_IN_LONGEST_WAIT_SECS));
    }

    #[test]
    fn one_address_never_reaches_wait() {
        // One day of a name's count can span two days of an address's tries.
        let per_day = i32::try_from(crate::constants::LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT);
        assert!(2 * per_day.unwrap() < SIGN_IN_FAILURES_BEFORE_WAIT);
    }

    #[test]
    fn names_kept_keyed() {
        let config = Config::for_tests();
        let key = name_key(&config, "player@example.com");
        assert_eq!(key.len(), 64);
        assert!(!key.contains("player"));
        assert_ne!(key, name_key(&config, "other@example.com"));
        let other = Config {
            hash_secret: "another-hash-secret".into(),
            ..Config::for_tests()
        };
        assert_ne!(key, name_key(&other, "player@example.com"));
    }

    #[test]
    fn wait_reads_in_whole_minutes() {
        let message = |seconds| match waiting(seconds) {
            AppError::TooManyRequests(message) => message,
            other => panic!("{other:?}"),
        };
        assert!(message(30).ends_with("in 1 minute."));
        assert!(message(60).ends_with("in 1 minute."));
        assert!(message(61).ends_with("in 2 minutes."));
    }
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use sqlx::PgPool;

    #[sqlx::test]
    async fn count_keeps_only_the_wait(db: PgPool) {
        let config = crate::config::Config::for_tests();
        super::attempt(&db, &super::name_key(&config, "anna"))
            .await
            .unwrap();
        let columns: Vec<String> = sqlx::query_scalar(
            "SELECT column_name::TEXT FROM information_schema.columns
             WHERE table_name = 'cloud_sign_in_failures' ORDER BY column_name",
        )
        .fetch_all(&db)
        .await
        .unwrap();
        assert_eq!(
            columns,
            ["counting_since", "failures", "name_hash", "retry_after"]
        );
    }

    #[sqlx::test]
    async fn try_outlasts_forget_meanwhile(db: PgPool) {
        // A right password on another device drops the row the try waits for.
        let config = crate::config::Config::for_tests();
        let key = super::name_key(&config, "anna");
        super::attempt(&db, &key).await.unwrap();
        let mut held = db.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM cloud_sign_in_failures WHERE name_hash = $1 FOR UPDATE")
            .bind(&key)
            .execute(&mut *held)
            .await
            .unwrap();
        let tried = tokio::spawn({
            let (db, key) = (db.clone(), key.clone());
            async move { super::attempt(&db, &key).await }
        });
        crate::testing::until_held_up(&db).await;
        super::forget(&mut *held, &key).await.unwrap();
        held.commit().await.unwrap();
        tried.await.unwrap().unwrap();
        let failures: i32 =
            sqlx::query_scalar("SELECT failures FROM cloud_sign_in_failures WHERE name_hash = $1")
                .bind(&key)
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!(failures, 1);
    }
}
