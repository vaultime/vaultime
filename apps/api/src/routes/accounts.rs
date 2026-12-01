// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Accounts from Vaultime 0.8 on, whose app stretches the password itself
//! and sends only a login key derived from it.

use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;

use crate::AppState;
use crate::error::{AppError, AppResult};
use crate::keys::{KdfSettings, sign_in_name};
use crate::limits::client_key;
use crate::models::KdfSettingsRequest;

/// How the app has to stretch the password of an account before it signs
/// in. A name of no account, or of one from 0.7, gets made-up settings that
/// stay the same, so the answer tells nothing about which accounts exist.
pub async fn kdf_settings(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<KdfSettingsRequest>,
) -> AppResult<Json<KdfSettings>> {
    if !state
        .limits
        .auth_by_client
        .allow(&client_key(peer, &headers))
    {
        return Err(AppError::too_many_requests());
    }
    let name = sign_in_name(&payload.username)?;
    let stored = sqlx::query_as::<_, KdfSettings>(
        "SELECT k.kdf_salt, k.kdf_memory_kib, k.kdf_passes, k.kdf_lanes
         FROM cloud_accounts a
         JOIN cloud_account_keys k ON k.account_id = a.id
         WHERE a.username = $1",
    )
    .bind(&name)
    .fetch_optional(&state.db)
    .await?;
    Ok(Json(stored.unwrap_or_else(|| {
        KdfSettings::made_up(&name, &state.config.access_token_secret)
    })))
}

#[cfg(all(test, feature = "db-tests"))]
mod tests {
    use axum::http::{Method, StatusCode};
    use serde_json::json;
    use sqlx::PgPool;

    use crate::constants::DEFAULT_KDF_MEMORY_KIB;
    use crate::testing::Server;

    #[sqlx::test]
    async fn every_name_gets_settings_and_an_account_its_own(db: PgPool) {
        let server = Server::new(db.clone());
        let ask = |name: &str| json!({ "username": name });
        let (status, unknown) = server
            .send(Method::POST, "/v2/auth/params", None, Some(ask("Nobody ")))
            .await;
        assert_eq!(status, StatusCode::OK, "{unknown}");
        assert_eq!(unknown["memory_kib"], DEFAULT_KDF_MEMORY_KIB);
        let (_, again) = server
            .send(Method::POST, "/v2/auth/params", None, Some(ask("nobody")))
            .await;
        assert_eq!(
            again, unknown,
            "a name gets the same made-up settings each time"
        );

        // An account from 0.7 has no keys and looks like no account at all.
        server.sign_up("player@example.com").await;
        let (_, old) = server
            .send(
                Method::POST,
                "/v2/auth/params",
                None,
                Some(ask("player@example.com")),
            )
            .await;
        assert_eq!(old["memory_kib"], DEFAULT_KDF_MEMORY_KIB);

        sqlx::query(
            "INSERT INTO cloud_account_keys (account_id, kdf_salt, kdf_memory_kib, kdf_passes,
                 kdf_lanes, login_hash, recovery_hash, password_wrap, recovery_wrap, key_id,
                 signing_key)
             SELECT id, '00112233445566778899aabbccddeeff', 131072, 4, 2, '', '', '', '', '', ''
             FROM cloud_accounts WHERE username = 'player@example.com'",
        )
        .execute(&db)
        .await
        .unwrap();
        let (_, stored) = server
            .send(
                Method::POST,
                "/v2/auth/params",
                None,
                Some(ask("Player@Example.com")),
            )
            .await;
        assert_eq!(
            stored,
            json!({ "salt": "00112233445566778899aabbccddeeff", "memory_kib": 131072, "passes": 4, "lanes": 2 })
        );

        let (status, _) = server
            .send(Method::POST, "/v2/auth/params", None, Some(ask("  ")))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
