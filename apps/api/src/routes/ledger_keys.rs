// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The public keys each PC's ledger signs with, which enter as the writers
//! of their PC's ledger (`writers.rs`). A PC that merges another one's
//! backup counts that PC's keys only when they are here. A registered key
//! stays until the account's limits make room for a newer one
//! (`writers.rs`), and a merge of play the forgotten key signed then asks the
//! player to confirm it.

use axum::Json;
use axum::extract::State;

use crate::AppState;
use crate::auth::DeviceSession;
use crate::error::AppResult;
use crate::models::LedgerKeysResponse;

/// Every PC of the account with the keys it registered, the oldest first.
pub async fn list(
    auth: DeviceSession,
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
    .bind(auth.account_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use axum::http::{Method, StatusCode};
    use serde_json::json;
    use sqlx::PgPool;

    use crate::testing::{NewAccount, Server, tag};

    #[sqlx::test]
    async fn lists_keys_per_pc(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await.access;
        let (mut a, mut b) = (
            server.pc(&anna, "pc-a").await,
            server.pc(&anna, "pc-b").await,
        );
        server.register_pc(&anna, &desk, &mut a).await;
        server.register_pc(&anna, &desk, &mut b).await;
        // The PC set up again writes with another key, and the first stays.
        let other = server.pc(&anna, "pc-a set up again").await.writer_key();
        let moved = json!({
            "ledger_device_id": tag("pc-a"), "writer_key": other,
            "head_sequence": 1, "head_hash": "cd".repeat(32),
        });
        let (status, _) = server
            .change(&anna, &desk, Method::POST, "/v2/writers", &moved)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (status, list) = server
            .send(Method::GET, "/v2/ledger-keys", Some(&desk), None)
            .await;
        assert_eq!(status, StatusCode::OK);
        let of = |name: &str| {
            list.as_array()
                .unwrap()
                .iter()
                .find(|pc| pc["ledger_device_id"] == tag(name))
                .unwrap()["public_keys"]
                .clone()
        };
        let mut keys: Vec<String> = serde_json::from_value(of("pc-a")).unwrap();
        keys.sort();
        let mut expected = vec![a.writer_key(), other];
        expected.sort();
        assert_eq!(keys, expected);
        assert_eq!(of("pc-b"), json!([b.writer_key()]));

        let ben = server.sign_up_device(&NewAccount::new("ben")).await.access;
        let (_, list) = server
            .send(Method::GET, "/v2/ledger-keys", Some(&ben), None)
            .await;
        assert_eq!(list, json!([]));
    }
}
