// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Links that let a phone join an account by a QR code a signed-in PC shows.
//! The code holds a secret the server never sees: a link is known by the
//! hash of a token made from it, the phone's request and the grant the PC
//! seals for it stay unreadable here, and the phone collects its session
//! with a claim secret only it holds. The server keeps the order: one phone
//! per link, the account's signature before any session, a few minutes in
//! all. A link stays until it expires, so both sides learn how it ended.

use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::auth::DeviceSession;
use crate::constants::{LINK_LIFETIME_SECS, LINK_SECRET_HEX_CHARS, MAX_LINK_REQUEST_HEX_CHARS};
use crate::error::{AppError, AppResult};
use crate::limits::client_key;
use crate::models::{
    JoinLinkRequest, LinkOpenedResponse, LinkResponse, LinkStateResponse, OpenLinkRequest,
};

/// A link that is still open. The same for every way it can be gone, so a
/// caller learns nothing about links it holds no token of.
fn gone() -> AppError {
    AppError::not_found("this link has ended")
}

/// Opens a link for the device of `session`, ending any other link of its
/// account.
pub async fn open(
    session: DeviceSession,
    State(state): State<AppState>,
    Json(payload): Json<OpenLinkRequest>,
) -> AppResult<(StatusCode, Json<LinkOpenedResponse>)> {
    let id = secret_hex(&payload.id, "id")?;
    let mut tx = state.db.begin().await?;
    sqlx::query("DELETE FROM cloud_links WHERE account_id = $1 OR expires_at < NOW()")
        .bind(session.account_id)
        .execute(&mut *tx)
        .await?;
    let expires_at = sqlx::query_scalar::<_, DateTime<Utc>>(
        "INSERT INTO cloud_links (id, account_id, device_id, state, expires_at)
         VALUES ($1, $2, $3, 'waiting', NOW() + make_interval(secs => $4))
         ON CONFLICT (id) DO NOTHING
         RETURNING expires_at",
    )
    .bind(&id)
    .bind(session.account_id)
    .bind(session.device_id)
    .bind(LINK_LIFETIME_SECS)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::conflict("that link exists already"))?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(LinkOpenedResponse { expires_at })))
}

/// How far a link of the session's account got, with the phone's sealed
/// request once one joined.
pub async fn state(
    session: DeviceSession,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<LinkResponse>> {
    sqlx::query_as::<_, LinkResponse>(
        "SELECT state, request, expires_at FROM cloud_links
         WHERE id = $1 AND account_id = $2 AND expires_at > NOW()",
    )
    .bind(id.to_ascii_lowercase())
    .bind(session.account_id)
    .fetch_optional(&state.db)
    .await?
    .map(Json)
    .ok_or_else(gone)
}

/// Ends a link of the session's account, as when the PC denies the phone or
/// closes the code.
pub async fn end(
    session: DeviceSession,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    sqlx::query("DELETE FROM cloud_links WHERE id = $1 AND account_id = $2")
        .bind(id.to_ascii_lowercase())
        .bind(session.account_id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A phone joins with the token of the QR code and its sealed request. The
/// same request again is a retry. Another one ends the link, as only one
/// phone may use a code.
pub async fn join(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<JoinLinkRequest>,
) -> AppResult<Json<LinkStateResponse>> {
    limit(&state, peer, &headers)?;
    let id = link_id(&payload.token)?;
    let request = sealed_hex(&payload.request, MAX_LINK_REQUEST_HEX_CHARS, "request")?;
    let mut tx = state.db.begin().await?;
    let (link_state, joined) = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT state, request FROM cloud_links
         WHERE id = $1 AND expires_at > NOW() FOR UPDATE",
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(gone)?;
    if link_state == "ended" {
        return Err(gone());
    }
    if joined.as_deref() == Some(request.as_str()) {
        return Ok(Json(LinkStateResponse { state: link_state }));
    }
    if link_state != "waiting" {
        sqlx::query("UPDATE cloud_links SET state = 'ended' WHERE id = $1")
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Err(AppError::conflict(
            "another phone used this code already, so the link ended",
        ));
    }
    sqlx::query("UPDATE cloud_links SET state = 'joined', request = $2 WHERE id = $1")
        .bind(&id)
        .bind(&request)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(LinkStateResponse {
        state: "joined".into(),
    }))
}

/// Drops links that expired.
pub async fn prune(state: &AppState) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_links WHERE expires_at < NOW()")
        .execute(&state.db)
        .await?;
    Ok(())
}

/// Counts a phone's call against its address, apart from sign-ins.
fn limit(state: &AppState, peer: SocketAddr, headers: &HeaderMap) -> AppResult<()> {
    if state
        .limits
        .links_by_client
        .allow(&client_key(peer, headers))
    {
        Ok(())
    } else {
        Err(AppError::too_many_requests())
    }
}

/// The id of the link a token belongs to: the hash of the token's bytes.
fn link_id(token: &str) -> AppResult<String> {
    Ok(hex::encode(Sha256::digest(secret_bytes(token, "token")?)))
}

fn secret_bytes(value: &str, field_name: &str) -> AppResult<Vec<u8>> {
    hex::decode(secret_hex(value, field_name)?)
        .map_err(|_| AppError::bad_request(format!("{field_name} is not hex")))
}

/// A secret or a hash of 32 bytes, as lowercase hex.
fn secret_hex(value: &str, field_name: &str) -> AppResult<String> {
    let value = value.trim();
    if value.len() != LINK_SECRET_HEX_CHARS || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(AppError::bad_request(format!(
            "{field_name} must be {LINK_SECRET_HEX_CHARS} hex digits"
        )));
    }
    Ok(value.to_ascii_lowercase())
}

/// Sealed bytes the server keeps without reading, as lowercase hex.
fn sealed_hex(value: &str, max_chars: usize, field_name: &str) -> AppResult<String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > max_chars
        || !value.len().is_multiple_of(2)
        || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(AppError::bad_request(format!(
            "{field_name} is not sealed text"
        )));
    }
    Ok(value.to_ascii_lowercase())
}

#[cfg(all(test, feature = "db-tests"))]
mod tests {
    use axum::http::{Method, StatusCode};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use sqlx::PgPool;

    use crate::testing::{NewAccount, Server, Session};

    /// The token of a link's QR code and the id the server knows it by.
    fn token(byte: u8) -> (String, String) {
        let bytes = [byte; 32];
        (hex::encode(bytes), hex::encode(Sha256::digest(bytes)))
    }

    async fn open(server: &Server, pc: &Session, id: &str) {
        let body = json!({ "id": id });
        let (status, answer) = server
            .send(Method::POST, "/v2/links", Some(&pc.access), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    async fn join(server: &Server, token: &str, request: &str) -> (StatusCode, Value) {
        let body = json!({ "token": token, "request": request });
        server
            .send(Method::POST, "/v2/links/join", None, Some(body))
            .await
    }

    async fn link_state(server: &Server, pc: &Session, id: &str) -> (StatusCode, Value) {
        let path = format!("/v2/links/{id}");
        server
            .send(Method::GET, &path, Some(&pc.access), None)
            .await
    }

    #[sqlx::test]
    async fn the_pc_reads_the_request_of_the_phone_that_joined(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let (token, id) = token(1);
        open(&server, &pc, &id).await;
        assert_eq!(link_state(&server, &pc, &id).await.1["state"], "waiting");
        let request = "ab".repeat(80);
        assert_eq!(join(&server, &token, &request).await.0, StatusCode::OK);
        // The same request again is a retry.
        assert_eq!(join(&server, &token, &request).await.0, StatusCode::OK);

        let (status, answer) = link_state(&server, &pc, &id).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["state"], "joined");
        assert_eq!(answer["request"], request.as_str());
        let bob = NewAccount::new("bob");
        let bob_pc = server.sign_up_device(&bob).await;
        assert_eq!(
            link_state(&server, &bob_pc, &id).await.0,
            StatusCode::NOT_FOUND
        );
    }

    #[sqlx::test]
    async fn a_second_phone_ends_the_link(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let (token, id) = token(1);
        open(&server, &pc, &id).await;
        let request = "ab".repeat(80);
        assert_eq!(join(&server, &token, &request).await.0, StatusCode::OK);
        let (status, answer) = join(&server, &token, &"ef".repeat(80)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");

        assert_eq!(link_state(&server, &pc, &id).await.1["state"], "ended");
        assert_eq!(
            join(&server, &token, &request).await.0,
            StatusCode::NOT_FOUND
        );
    }

    #[sqlx::test]
    async fn a_link_ends_with_a_newer_one_when_denied_and_when_it_expires(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let request = "ab".repeat(80);
        let (first, first_id) = token(1);
        open(&server, &pc, &first_id).await;
        let (second, second_id) = token(2);
        open(&server, &pc, &second_id).await;
        assert_eq!(
            join(&server, &first, &request).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            link_state(&server, &pc, &first_id).await.0,
            StatusCode::NOT_FOUND
        );

        let path = format!("/v2/links/{second_id}");
        let (status, _) = server
            .send(Method::DELETE, &path, Some(&pc.access), None)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            join(&server, &second, &request).await.0,
            StatusCode::NOT_FOUND
        );

        let (third, third_id) = token(3);
        open(&server, &pc, &third_id).await;
        sqlx::query("UPDATE cloud_links SET expires_at = NOW() - INTERVAL '1 second'")
            .execute(&server.db)
            .await
            .unwrap();
        assert_eq!(
            join(&server, &third, &request).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            link_state(&server, &pc, &third_id).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            join(&server, &token(9).0, &request).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            join(&server, "not a token", &request).await.0,
            StatusCode::BAD_REQUEST
        );
    }
}
