// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The folders of deleted accounts. Each account keeps its backups and
//! artwork in a folder named by its id. The database notes each account
//! that is deleted, whichever way it went, and the sweep removes the folders
//! of those accounts only, so a database that merely lacks an account, as an
//! empty or a wrong one does, never costs a folder.

use std::io::ErrorKind;
use std::time::Duration;

use uuid::Uuid;

use crate::AppState;
use crate::constants::MAINTENANCE_INTERVAL_SECS;
use crate::error::AppResult;

/// Sweeps at the start and then as often as the other upkeep runs.
pub fn spawn_sweep(state: AppState) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(MAINTENANCE_INTERVAL_SECS));
        loop {
            interval.tick().await;
            if let Err(error) = sweep(&state).await {
                tracing::error!(error = %error, "the sweep of folders of deleted accounts failed");
            }
        }
    });
}

/// Removes the folders of the accounts noted as deleted. One that an upload
/// still writes into waits for the next sweep.
async fn sweep(state: &AppState) -> AppResult<()> {
    // An account that is there again, as after a restore of the database,
    // keeps its folder.
    let deleted = sqlx::query_scalar::<_, Uuid>(
        "SELECT d.account_id FROM cloud_deleted_accounts d
         WHERE NOT EXISTS (SELECT 1 FROM cloud_accounts a WHERE a.id = d.account_id)",
    )
    .fetch_all(&state.db)
    .await?;
    for account_id in deleted {
        let Some(_upload) = state.limits.uploads.try_lock(account_id) else {
            continue;
        };
        remove_folder(state, account_id).await?;
    }
    Ok(())
}

/// Removes the folder of a deleted account's backups and artwork, then the
/// note of the account. A folder that does not go keeps its note for the
/// next sweep.
async fn remove_folder(state: &AppState, account_id: Uuid) -> AppResult<()> {
    let folder = state.config.backup_root.join(account_id.to_string());
    match tokio::fs::remove_dir_all(folder).await {
        Ok(()) => tracing::info!(%account_id, "removed the folder of a deleted account"),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            tracing::error!(
                %account_id,
                error = %error,
                "the folder of a deleted account stays until the next sweep"
            );
            return Ok(());
        }
    }
    sqlx::query("DELETE FROM cloud_deleted_accounts WHERE account_id = $1")
        .bind(account_id)
        .execute(&state.db)
        .await?;
    Ok(())
}

#[cfg(all(test, feature = "db-tests"))]
mod tests {
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::sweep;
    use crate::testing::{NewAccount, Server};

    async fn notes(db: &PgPool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM cloud_deleted_accounts")
            .fetch_one(db)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn sweep_removes_deleted_folders(db: PgPool) {
        let server = Server::new(db.clone());
        let root = server.state.config.backup_root.clone();
        let mut folders = Vec::new();
        for name in ["anna", "ben", "carol"] {
            server.sign_up_device(&NewAccount::new(name)).await;
            let path = root.join(server.account_id(name).await.to_string());
            std::fs::create_dir_all(path.join("blobs")).unwrap();
            std::fs::write(path.join("blobs").join("image"), b"art").unwrap();
            folders.push(path);
        }
        let [anna, ben, carol] = folders.try_into().unwrap();
        // As after a restore into an empty database, a folder no account
        // owns that the database never saw go.
        let unknown = root.join(Uuid::new_v4().to_string());
        std::fs::create_dir_all(&unknown).unwrap();
        let carol_id = server.account_id("carol").await;
        sqlx::query("DELETE FROM cloud_accounts WHERE username IN ('ben', 'carol')")
            .execute(&db)
            .await
            .unwrap();

        let upload = server.state.limits.uploads.try_lock(carol_id).unwrap();
        sweep(&server.state).await.unwrap();
        assert!(!ben.exists());
        assert!(anna.exists() && unknown.exists());
        assert!(carol.exists(), "an upload still writes into it");
        assert_eq!(notes(&db).await, 1);

        drop(upload);
        sweep(&server.state).await.unwrap();
        assert!(!carol.exists());
        assert_eq!(notes(&db).await, 0);
        assert!(anna.exists() && unknown.exists());
    }
}
