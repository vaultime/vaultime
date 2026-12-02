// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The public keys each PC's ledger signs with. An app of 0.7 registers its
//! own here with every upload, from 0.8 on a key enters as the writer of its
//! PC's ledger (`writers.rs`). A PC that merges another one's backup counts
//! that PC's keys only when they are here. A registered key stays.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;

use crate::AppState;
use crate::auth::{AccountSession, AuthenticatedAccount};
use crate::constants::{
    LEDGER_KEY_HEX_CHARS, MAX_DEVICE_FIELD_CHARS, MAX_LEDGER_KEYS_PER_PC,
    MAX_LEDGER_PCS_PER_ACCOUNT,
};
use crate::error::{AppError, AppResult};
use crate::models::{LedgerKeysResponse, RegisterLedgerKeysRequest};

pub async fn register(
    auth: AuthenticatedAccount,
    State(state): State<AppState>,
    Json(payload): Json<RegisterLedgerKeysRequest>,
) -> AppResult<StatusCode> {
    let pc = payload.ledger_device_id.trim();
    if pc.is_empty() || pc.chars().count() > MAX_DEVICE_FIELD_CHARS {
        return Err(AppError::bad_request(
            "ledger_device_id is missing or too long",
        ));
    }
    let keys: BTreeSet<String> = payload
        .public_keys
        .iter()
        .map(|key| key.trim().to_ascii_lowercase())
        .collect();
    if keys.is_empty() || keys.iter().any(|key| !is_public_key(key)) {
        return Err(AppError::bad_request(
            "public_keys must hold Ed25519 public keys as hex",
        ));
    }
    let keys: Vec<String> = keys.into_iter().collect();

    // One registration at a time per account, so the limits below hold.
    let mut tx = state.db.begin().await?;
    super::devices::lock_account(&mut tx, "ledger-keys", auth.account_id).await?;
    let (known_pc, pcs, kept, already) = sqlx::query_as::<_, (bool, i64, i64, i64)>(
        "SELECT
             EXISTS(SELECT 1 FROM cloud_ledger_keys WHERE account_id = $1 AND ledger_device_id = $2),
             (SELECT COUNT(DISTINCT ledger_device_id) FROM cloud_ledger_keys WHERE account_id = $1),
             (SELECT COUNT(*) FROM cloud_ledger_keys WHERE account_id = $1 AND ledger_device_id = $2),
             (SELECT COUNT(*) FROM cloud_ledger_keys
              WHERE account_id = $1 AND ledger_device_id = $2 AND public_key = ANY($3))",
    )
    .bind(auth.account_id)
    .bind(pc)
    .bind(&keys)
    .fetch_one(&mut *tx)
    .await?;
    if !known_pc && pcs >= MAX_LEDGER_PCS_PER_ACCOUNT {
        return Err(AppError::conflict(format!(
            "an account can keep keys of up to {MAX_LEDGER_PCS_PER_ACCOUNT} PCs"
        )));
    }
    let new = i64::try_from(keys.len()).unwrap_or(i64::MAX) - already;
    if kept + new > MAX_LEDGER_KEYS_PER_PC {
        return Err(AppError::conflict(format!(
            "a PC can register up to {MAX_LEDGER_KEYS_PER_PC} keys"
        )));
    }

    sqlx::query(
        "INSERT INTO cloud_ledger_keys (account_id, ledger_device_id, public_key)
         SELECT $1, $2, key FROM UNNEST($3::TEXT[]) AS key
         ON CONFLICT DO NOTHING",
    )
    .bind(auth.account_id)
    .bind(pc)
    .bind(&keys)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Every PC of the account with the keys it registered, the oldest first.
pub async fn list<A: AccountSession>(
    auth: A,
    State(state): State<AppState>,
) -> AppResult<Json<Vec<LedgerKeysResponse>>> {
    let rows = sqlx::query_as::<_, LedgerKeysResponse>(
        "SELECT ledger_device_id,
                ARRAY_AGG(public_key ORDER BY first_seen_at, public_key) AS public_keys
         FROM cloud_ledger_keys
         WHERE account_id = $1
         GROUP BY ledger_device_id
         ORDER BY ledger_device_id",
    )
    .bind(auth.account_id())
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

fn is_public_key(key: &str) -> bool {
    key.len() == LEDGER_KEY_HEX_CHARS && key.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_ed25519_public_keys_as_hex_only() {
        assert!(is_public_key(&"ab".repeat(32)));
        assert!(!is_public_key(&"ab".repeat(31)));
        assert!(!is_public_key(&"zz".repeat(32)));
        assert!(!is_public_key(""));
    }
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use axum::http::{Method, StatusCode};
    use serde_json::{Value, json};
    use sqlx::PgPool;

    use crate::constants::MAX_LEDGER_KEYS_PER_PC;
    use crate::testing::Server;

    fn key(index: i64) -> String {
        format!("{index:064x}")
    }

    async fn register(server: &Server, token: &str, pc: &str, keys: &[String]) -> StatusCode {
        server
            .send(
                Method::POST,
                "/v1/ledger-keys",
                Some(token),
                Some(json!({ "ledger_device_id": pc, "public_keys": keys })),
            )
            .await
            .0
    }

    #[sqlx::test]
    async fn the_keys_of_each_pc_add_up_and_stay(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        let shouted = key(10).to_ascii_uppercase();
        assert_eq!(
            register(&server, &token, "pc-a", &[shouted, key(11)]).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            register(&server, &token, "pc-a", &[key(11), key(12)]).await,
            StatusCode::NO_CONTENT
        );
        register(&server, &token, "pc-b", &[key(20)]).await;

        let (status, list) = server
            .send(Method::GET, "/v1/ledger-keys", Some(&token), None)
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            list,
            json!([
                { "ledger_device_id": "pc-a", "public_keys": [key(10), key(11), key(12)] },
                { "ledger_device_id": "pc-b", "public_keys": [key(20)] },
            ])
        );

        let other = server.sign_up("friend@example.com").await.access;
        let (_, list) = server
            .send(Method::GET, "/v1/ledger-keys", Some(&other), None)
            .await;
        assert_eq!(list, Value::Array(Vec::new()));
    }

    #[sqlx::test]
    async fn only_hex_keys_within_the_limit_are_taken(db: PgPool) {
        let server = Server::new(db);
        let token = server.sign_up("player@example.com").await.access;
        for keys in [
            Vec::new(),
            vec!["not a key".to_owned()],
            vec![key(1)[1..].to_owned()],
        ] {
            assert_eq!(
                register(&server, &token, "pc-a", &keys).await,
                StatusCode::BAD_REQUEST
            );
        }
        assert_eq!(
            register(&server, &token, " ", &[key(1)]).await,
            StatusCode::BAD_REQUEST
        );

        let all: Vec<String> = (0..MAX_LEDGER_KEYS_PER_PC).map(key).collect();
        assert_eq!(
            register(&server, &token, "pc-a", &all).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            register(&server, &token, "pc-a", &[key(MAX_LEDGER_KEYS_PER_PC)]).await,
            StatusCode::CONFLICT
        );
        assert_eq!(
            register(&server, &token, "pc-a", &all[..2]).await,
            StatusCode::NO_CONTENT,
            "keys it already has still register"
        );
    }
}
