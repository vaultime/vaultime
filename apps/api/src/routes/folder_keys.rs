// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The key of a player's encrypted sync folder, sealed with the account's
//! key, so a PC signed in to the account opens the folder without a code.
//! The server sees that the account has a sync folder, its id, the key's
//! generation and check and when it changed, never the key. A copy lives
//! here rather than in the folder, as a PC removed from the account loses
//! its sign-in and with it the copy of the next key. Each copy is a change
//! the account signs, and an older generation never replaces a newer one.
//! Another key of the same generation replaces a copy only where it names
//! that copy's key, in the same change, so no other copy comes between.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};

use crate::AppState;
use crate::auth::DeviceSession;
use crate::challenges::{Lock, signed_by_session};
use crate::constants::{
    FOLDER_ID_HEX_CHARS, FOLDER_KEY_CHECK_HEX_CHARS, MAX_FOLDER_KEYS_PER_ACCOUNT,
    MAX_SEALED_FOLDER_KEY_HEX_CHARS,
};
use crate::error::{AppError, AppResult};
use crate::models::{FolderKeyRemoval, FolderKeyRequest, FolderKeyResponse};
use crate::replay::Replay;

/// The copy of the key of the sync folder `folder`.
pub async fn get(
    session: DeviceSession,
    State(state): State<AppState>,
    Path(folder): Path<String>,
) -> AppResult<Json<FolderKeyResponse>> {
    let folder = folder_id(&folder)?;
    sqlx::query_as::<_, FolderKeyResponse>(
        "SELECT folder_id, generation, key_check, sealed_key, changed_at
         FROM cloud_folder_keys WHERE account_id = $1 AND folder_id = $2",
    )
    .bind(session.account_id)
    .bind(folder)
    .fetch_optional(&state.db)
    .await?
    .map(Json)
    .ok_or_else(|| AppError::not_found("no key of that sync folder"))
}

/// Keeps the key of the sync folder `folder`, unless the server holds a
/// newer generation of it, or another key of that generation that the
/// request does not name as the one it replaces.
pub async fn put(
    session: DeviceSession,
    State(state): State<AppState>,
    Path(folder): Path<String>,
    replay: Replay,
    (method, uri): (Method, Uri),
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let folder = folder_id(&folder)?;
    let request: FolderKeyRequest = serde_json::from_slice(&body)
        .map_err(|error| AppError::bad_request(format!("the request is not a key: {error}")))?;
    if request.generation == 0 {
        return Err(AppError::bad_request("generation starts at 1"));
    }
    if !is_hex(&request.key_check, FOLDER_KEY_CHECK_HEX_CHARS) {
        return Err(AppError::bad_request("key_check must be 16 bytes as hex"));
    }
    if request
        .replaces
        .as_deref()
        .is_some_and(|replaces| !is_hex(replaces, FOLDER_KEY_CHECK_HEX_CHARS))
    {
        return Err(AppError::bad_request("replaces must be 16 bytes as hex"));
    }
    if request.sealed_key.is_empty()
        || request.sealed_key.len() > MAX_SEALED_FOLDER_KEY_HEX_CHARS
        || !request
            .sealed_key
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(AppError::bad_request("sealed_key must be hex"));
    }
    let signed = signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;

    // One change at a time per account, so the limit and the order hold.
    let mut tx = state.db.begin().await?;
    signed.hold(&mut tx, Lock::Share).await?;
    super::devices::lock_account(&mut tx, "folder-keys", session.account_id).await?;
    let (kept, kept_check, folders) = sqlx::query_as::<_, (Option<i64>, Option<String>, i64)>(
        "SELECT
             (SELECT generation FROM cloud_folder_keys WHERE account_id = $1 AND folder_id = $2),
             (SELECT key_check FROM cloud_folder_keys WHERE account_id = $1 AND folder_id = $2),
             (SELECT COUNT(*) FROM cloud_folder_keys WHERE account_id = $1)",
    )
    .bind(session.account_id)
    .bind(folder)
    .fetch_one(&mut *tx)
    .await?;
    let generation = i64::from(request.generation);
    let key_check = request.key_check.to_ascii_lowercase();
    let replaces = request.replaces.as_deref().map(str::to_ascii_lowercase);
    match kept {
        Some(kept) if kept > generation => {
            return Err(AppError::conflict(
                "the server holds a newer key of that sync folder",
            ));
        }
        // Another key of the same generation, as when two devices changed
        // it at once: the first stays, unless the request names it.
        Some(kept)
            if kept == generation
                && kept_check.as_deref() != Some(key_check.as_str())
                && kept_check != replaces =>
        {
            return Err(AppError::conflict(
                "the server holds another key of that generation",
            ));
        }
        None if folders >= MAX_FOLDER_KEYS_PER_ACCOUNT => {
            return Err(AppError::conflict(format!(
                "an account can keep the keys of up to {MAX_FOLDER_KEYS_PER_ACCOUNT} sync folders"
            )));
        }
        _ => {}
    }
    sqlx::query(
        "INSERT INTO cloud_folder_keys (account_id, folder_id, generation, key_check, sealed_key)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (account_id, folder_id) DO UPDATE
         SET generation = EXCLUDED.generation, key_check = EXCLUDED.key_check,
             sealed_key = EXCLUDED.sealed_key, changed_at = NOW()",
    )
    .bind(session.account_id)
    .bind(folder)
    .bind(generation)
    .bind(key_check)
    .bind(request.sealed_key.to_ascii_lowercase())
    .execute(&mut *tx)
    .await?;
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes the copy of the key of the sync folder `folder` while it is of
/// the key the request names, so a device that let go of the folder never
/// removes the copy of a key another device put there since.
pub async fn delete(
    session: DeviceSession,
    State(state): State<AppState>,
    Path(folder): Path<String>,
    replay: Replay,
    (method, uri): (Method, Uri),
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let folder = folder_id(&folder)?;
    let request: FolderKeyRemoval = serde_json::from_slice(&body)
        .map_err(|error| AppError::bad_request(format!("the request names no key: {error}")))?;
    if !is_hex(&request.key_check, FOLDER_KEY_CHECK_HEX_CHARS) {
        return Err(AppError::bad_request("key_check must be 16 bytes as hex"));
    }
    let signed = signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;

    // Under the lock of the account's changes, as a copy that goes in.
    let mut tx = state.db.begin().await?;
    signed.hold(&mut tx, Lock::Share).await?;
    super::devices::lock_account(&mut tx, "folder-keys", session.account_id).await?;
    let removed = sqlx::query(
        "DELETE FROM cloud_folder_keys WHERE account_id = $1 AND folder_id = $2 AND key_check = $3",
    )
    .bind(session.account_id)
    .bind(folder)
    .bind(request.key_check.to_ascii_lowercase())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if removed == 0 {
        let kept = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM cloud_folder_keys WHERE account_id = $1 AND folder_id = $2",
        )
        .bind(session.account_id)
        .bind(folder)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        return Err(if kept > 0 {
            AppError::conflict("the server holds another key of that sync folder")
        } else {
            AppError::not_found("no key of that sync folder")
        });
    }
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The id of a sync folder as the app writes it, 16 bytes as lowercase hex.
fn folder_id(folder: &str) -> AppResult<&str> {
    if is_hex(folder, FOLDER_ID_HEX_CHARS) && !folder.bytes().any(|byte| byte.is_ascii_uppercase())
    {
        Ok(folder)
    } else {
        Err(AppError::bad_request("not the id of a sync folder"))
    }
}

fn is_hex(text: &str, chars: usize) -> bool {
    text.len() == chars && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_ids_are_lowercase_hex() {
        assert!(folder_id(&"ab".repeat(16)).is_ok());
        assert!(folder_id(&"AB".repeat(16)).is_err());
        assert!(folder_id(&"ab".repeat(15)).is_err());
        assert!(folder_id("../../etc").is_err());
    }
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use axum::http::{Method, StatusCode};
    use serde_json::{Value, json};
    use sqlx::PgPool;

    use crate::constants::MAX_FOLDER_KEYS_PER_ACCOUNT;
    use crate::testing::{NewAccount, Server};

    fn path(folder: usize) -> String {
        format!("/v2/folder-keys/{folder:032x}")
    }

    fn key(generation: u32) -> Value {
        json!({
            "generation": generation,
            "key_check": format!("{generation:032x}"),
            "sealed_key": "01".repeat(73),
        })
    }

    async fn put(
        server: &Server,
        account: &NewAccount,
        token: &str,
        generation: u32,
    ) -> StatusCode {
        server
            .change(account, token, Method::PUT, &path(1), &key(generation))
            .await
            .0
    }

    #[sqlx::test]
    async fn keeps_the_newest_key(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let (status, _) = server
            .send(Method::GET, &path(1), Some(&pc.access), None)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let token = pc.access.as_str();
        assert_eq!(put(&server, &anna, token, 2).await, StatusCode::NO_CONTENT);
        assert_eq!(
            put(&server, &anna, token, 2).await,
            StatusCode::NO_CONTENT,
            "the same again"
        );
        assert_eq!(put(&server, &anna, token, 1).await, StatusCode::CONFLICT);
        let other = json!({
            "generation": 2,
            "key_check": "ff".repeat(16),
            "sealed_key": "01".repeat(73),
        });
        let (status, _) = server
            .change(&anna, token, Method::PUT, &path(1), &other)
            .await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "another key of that generation"
        );
        assert_eq!(put(&server, &anna, token, 3).await, StatusCode::NO_CONTENT);

        // Another device of the account reads it.
        let laptop = server.add_device(&anna, "laptop").await;
        let (status, answer) = server
            .send(Method::GET, &path(1), Some(&laptop.access), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["generation"], 3);
        assert_eq!(answer["key_check"], format!("{:032x}", 3));
        assert_eq!(answer["sealed_key"], "01".repeat(73));

        // Unsigned it changes nothing.
        let (status, _) = server
            .send(Method::PUT, &path(1), Some(&pc.access), Some(key(4)))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // A removal that names an earlier key leaves the copy of the newest.
        let (status, _) = server
            .change(&anna, token, Method::DELETE, &path(1), &removal(2))
            .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = server
            .send(Method::GET, &path(1), Some(&laptop.access), None)
            .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = server
            .change(&anna, token, Method::DELETE, &path(1), &removal(3))
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = server
            .send(Method::GET, &path(1), Some(&laptop.access), None)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = server
            .change(&anna, token, Method::DELETE, &path(1), &removal(3))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn named_copy_is_replaced(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let token = pc.access.as_str();
        assert_eq!(put(&server, &anna, token, 2).await, StatusCode::NO_CONTENT);
        let other = |replaces: &str| {
            json!({
                "generation": 2,
                "key_check": "ff".repeat(16),
                "sealed_key": "02".repeat(73),
                "replaces": replaces,
            })
        };
        // Naming another key replaces nothing.
        let (status, _) = server
            .change(
                &anna,
                token,
                Method::PUT,
                &path(1),
                &other(&"ee".repeat(16)),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = server
            .change(
                &anna,
                token,
                Method::PUT,
                &path(1),
                &other(&format!("{:032x}", 2)),
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, answer) = server
            .send(Method::GET, &path(1), Some(&pc.access), None)
            .await;
        assert_eq!(answer["key_check"], "ff".repeat(16));
        let (status, _) = server
            .change(&anna, token, Method::PUT, &path(1), &other("zz"))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    /// A removal of the copy of the key of generation `generation`.
    fn removal(generation: u32) -> Value {
        json!({ "key_check": format!("{generation:032x}") })
    }

    #[sqlx::test]
    async fn keys_stay_with_their_account(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        server
            .change(&anna, &pc.access, Method::PUT, &path(1), &key(1))
            .await;
        let bob = NewAccount::new("bob");
        let other = server.sign_up_device(&bob).await;
        let (status, _) = server
            .send(Method::GET, &path(1), Some(&other.access), None)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = server
            .change(&bob, &other.access, Method::DELETE, &path(1), &removal(1))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        // A 0.7 sign-in holds no device session.
        let old = server.old_account("old@example.com").await;
        let (status, _) = server
            .send(Method::GET, &path(1), Some(&old.access), None)
            .await;
        assert_ne!(status, StatusCode::OK);
    }

    #[sqlx::test]
    async fn folder_keys_are_limited(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let limit = usize::try_from(MAX_FOLDER_KEYS_PER_ACCOUNT).unwrap();
        for folder in 0..limit {
            let (status, answer) = server
                .change(&anna, &pc.access, Method::PUT, &path(folder), &key(1))
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        }
        let (status, _) = server
            .change(&anna, &pc.access, Method::PUT, &path(limit), &key(1))
            .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = server
            .change(&anna, &pc.access, Method::PUT, &path(0), &key(2))
            .await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "a kept folder still changes"
        );
        let bad = json!({ "generation": 1, "key_check": "zz", "sealed_key": "01" });
        let (status, _) = server
            .change(&anna, &pc.access, Method::PUT, &path(0), &bad)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
