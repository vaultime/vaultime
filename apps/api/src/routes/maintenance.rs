// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Cleanup that runs on a timer, so an account that never uploads again still
//! loses its stale uploads and unused artwork.

use std::time::Duration;

use uuid::Uuid;

use super::backups::prune_stale_pending_backups;
use super::blobs::collect_unreferenced_blobs;
use crate::AppState;
use crate::constants::MAINTENANCE_INTERVAL_SECS;
use crate::error::AppResult;

pub fn spawn_maintenance(state: AppState) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(MAINTENANCE_INTERVAL_SECS));
        loop {
            interval.tick().await;
            if let Err(error) = run(&state).await {
                tracing::error!(error = %error, "maintenance failed");
            }
        }
    });
}

async fn run(state: &AppState) -> AppResult<()> {
    // Looks for one row of each account, not at every image of the server.
    let accounts = sqlx::query_scalar::<_, Uuid>(
        "SELECT a.id FROM cloud_accounts a
         WHERE EXISTS (
                   SELECT 1 FROM cloud_backups b WHERE b.account_id = a.id AND b.status = 'pending'
               )
            OR EXISTS (SELECT 1 FROM cloud_blobs b WHERE b.account_id = a.id)",
    )
    .fetch_all(&state.db)
    .await?;
    for account_id in accounts {
        // An account that is uploading right now is left for the next round,
        // so a long upload never loses its pending backup halfway.
        let Some(_upload) = state.limits.uploads.try_lock(account_id) else {
            continue;
        };
        let cleaned = async {
            prune_stale_pending_backups(state, account_id).await?;
            collect_unreferenced_blobs(state, account_id).await
        };
        if let Err(error) = cleaned.await {
            tracing::error!(%account_id, error = %error, "account cleanup failed");
        }
    }

    crate::failures::prune(&state.db).await?;
    crate::challenges::prune(&state.db).await?;
    super::links::prune(state).await?;
    // Revoked tokens stay until they expire, so a copy that comes back is recognized.
    sqlx::query("DELETE FROM cloud_refresh_tokens WHERE expires_at < NOW()")
        .execute(&state.db)
        .await?;
    Ok(())
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use std::path::PathBuf;

    use sqlx::{AssertSqlSafe, PgPool};
    use uuid::Uuid;

    use super::run;
    use crate::constants::SIGN_IN_FAILURES_FORGOTTEN_SECS;
    use crate::testing::{NewAccount, Server};

    /// An upload of a new account that began two hours ago and never
    /// finished, with the part file it left.
    async fn stale_upload(server: &Server, email: &str) -> (Uuid, PathBuf) {
        server.old_account(email).await;
        let (account, backup) = sqlx::query_as::<_, (Uuid, Uuid)>(
            "INSERT INTO cloud_backups (account_id, storage_key, checksum, size_bytes,
                 backup_created_at, uploaded_at, status)
             SELECT id, id::text || '/' || gen_random_uuid()::text || '.vaultime.enc',
                 repeat('a', 64), 0, NOW(), NOW() - INTERVAL '2 hours', 'pending'
             FROM cloud_accounts WHERE username = $1
             RETURNING account_id, id",
        )
        .bind(email)
        .fetch_one(&server.db)
        .await
        .unwrap();
        let folder = server.state.config.backup_root.join(account.to_string());
        std::fs::create_dir_all(&folder).unwrap();
        let part = folder.join(format!("{backup}.part"));
        std::fs::write(&part, b"half").unwrap();
        (account, part)
    }

    async fn uploads(server: &Server, account: Uuid) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM cloud_backups WHERE account_id = $1")
            .bind(account)
            .fetch_one(&server.db)
            .await
            .unwrap()
    }

    /// The usernames whose rows of `table` are left, each once.
    async fn left_in(server: &Server, table: &str) -> Vec<String> {
        sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT DISTINCT a.username FROM {table} t
             JOIN cloud_accounts a ON a.id = t.account_id ORDER BY a.username"
        )))
        .fetch_all(&server.db)
        .await
        .unwrap()
    }

    #[sqlx::test]
    async fn maintenance_prunes_expired_rows(db: PgPool) {
        let server = Server::new(db);
        // One account's rows expired, the other's run on.
        for (username, lived_secs) in [("anna", -3600_i64), ("bert", 3600)] {
            server.sign_up_device(&NewAccount::new(username)).await;
            let (account, device) = sqlx::query_as::<_, (Uuid, Uuid)>(
                "SELECT a.id, d.id FROM cloud_accounts a
                 JOIN cloud_devices d ON d.account_id = a.id WHERE a.username = $1",
            )
            .bind(username)
            .fetch_one(&server.db)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO cloud_challenges
                     (challenge_hash, account_id, purpose, expires_at, key_generation)
                 VALUES ($1, $2, 'test', NOW() + make_interval(secs => $3), 0)",
            )
            .bind(format!("{username}-challenge"))
            .bind(account)
            .bind(lived_secs)
            .execute(&server.db)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO cloud_links (id, account_id, device_id, state, expires_at)
                 VALUES ($1, $2, $3, 'waiting', NOW() + make_interval(secs => $4))",
            )
            .bind(format!("{username}-link"))
            .bind(account)
            .bind(device)
            .bind(lived_secs)
            .execute(&server.db)
            .await
            .unwrap();
            sqlx::query(
                "UPDATE cloud_refresh_tokens SET expires_at = NOW() + make_interval(secs => $2)
                 WHERE account_id = $1",
            )
            .bind(account)
            .bind(lived_secs)
            .execute(&server.db)
            .await
            .unwrap();
        }
        // A count of wrong passwords that began longer ago than it is kept, and one of now.
        for (name, began_secs_ago) in [
            ("stale", SIGN_IN_FAILURES_FORGOTTEN_SECS + 60),
            ("fresh", 0),
        ] {
            sqlx::query(
                "INSERT INTO cloud_sign_in_failures (name_hash, failures, last_failed_at, counting_since)
                 VALUES ($1, 1, NOW(), NOW() - make_interval(secs => $2))",
            )
            .bind(name)
            .bind(began_secs_ago)
            .execute(&server.db)
            .await
            .unwrap();
        }

        run(&server.state).await.unwrap();
        for table in ["cloud_challenges", "cloud_links", "cloud_refresh_tokens"] {
            assert_eq!(left_in(&server, table).await, ["bert"], "{table}");
        }
        let failures: Vec<String> =
            sqlx::query_scalar("SELECT name_hash FROM cloud_sign_in_failures")
                .fetch_all(&server.db)
                .await
                .unwrap();
        assert_eq!(failures, ["fresh"]);
    }

    #[sqlx::test]
    async fn maintenance_removes_stale_uploads_but_not_one_that_runs(db: PgPool) {
        let server = Server::new(db);
        let (idle, idle_part) = stale_upload(&server, "idle@example.com").await;
        let (busy, busy_part) = stale_upload(&server, "busy@example.com").await;

        let upload = server.state.limits.uploads.try_lock(busy).unwrap();
        run(&server.state).await.unwrap();
        assert_eq!(
            (uploads(&server, idle).await, idle_part.exists()),
            (0, false)
        );
        assert_eq!(
            (uploads(&server, busy).await, busy_part.exists()),
            (1, true)
        );

        drop(upload);
        run(&server.state).await.unwrap();
        assert_eq!(
            (uploads(&server, busy).await, busy_part.exists()),
            (0, false)
        );
    }
}
