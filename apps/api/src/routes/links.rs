// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Links that let a phone join an account by a QR code a signed-in PC shows.
//! The code holds a secret the server never sees: a link is known by the
//! hash of a token made from it, the phone's request and the grant the PC
//! seals for it stay unreadable here, and the phone collects its session
//! with a claim secret only it holds. The server keeps the order: one phone
//! per link, the account's signature before any session, a few minutes in
//! all. A link stays until it expires, so both sides learn how it ended.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::PgExecutor;
use uuid::Uuid;

use super::accounts::open_session_family;
use super::devices::{Cap, NewDevice, has_room_for};
use crate::AppState;
use crate::auth::DeviceSession;
use crate::challenges::{Lock, signed_by_session};
use crate::constants::{
    LINK_LIFETIME_SECS, LINK_SECRET_HEX_CHARS, MAX_LINK_GRANT_HEX_CHARS, MAX_LINK_REQUEST_HEX_CHARS,
};
use crate::error::{AppError, AppResult};
use crate::keys::same_hash;
use crate::limits::{Client, Ladder, LimitKey};
use crate::models::{
    AccountResponse, ApproveLinkRequest, ClaimLinkRequest, JoinLinkRequest, LinkClaimedResponse,
    LinkOpenedResponse, LinkResponse, LinkStateResponse, OpenLinkRequest, RegisterDeviceRequest,
};
use crate::replay::Replay;

/// The refusal of a link that is not open, or not to the caller. The same
/// for every way it can be gone, so a caller learns nothing about links it
/// holds no token of.
fn gone() -> AppError {
    AppError::not_found("this link has ended")
}

/// Opens a link for the device of `session`, ending any other link of its
/// account.
pub async fn open(
    session: DeviceSession,
    State(state): State<AppState>,
    replay: Replay,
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
    let opened = LinkOpenedResponse { expires_at };
    replay
        .store_json(&mut tx, StatusCode::CREATED, &opened)
        .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(opened)))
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

/// The PC lets the phone that joined in, a change the account signs. The
/// phone may then claim its session.
pub async fn approve(
    session: DeviceSession,
    State(state): State<AppState>,
    Path(id): Path<String>,
    replay: Replay,
    (method, uri): (Method, Uri),
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let payload: ApproveLinkRequest = serde_json::from_slice(&body)
        .map_err(|error| AppError::bad_request(format!("the request is no approval: {error}")))?;
    let device = NewDevice::of(&payload.device)?;
    let claim_hash = secret_hex(&payload.claim_hash, "claim_hash")?;
    let grant = sealed_hex(&payload.grant, MAX_LINK_GRANT_HEX_CHARS, "grant")?;
    let signed = signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;

    let mut tx = state.db.begin().await?;
    signed.hold(&mut tx, Lock::Share).await?;
    let own =
        sqlx::query_scalar::<_, String>("SELECT client_device_id FROM cloud_devices WHERE id = $1")
            .bind(session.device_id)
            .fetch_one(&mut *tx)
            .await?;
    if own == device.client_device_id() {
        return Err(AppError::bad_request(
            "a phone cannot join as the PC that lets it in",
        ));
    }
    has_room_for(
        &mut tx,
        session.account_id,
        device.client_device_id(),
        Cap::Devices,
    )
    .await?;
    let approved = sqlx::query(
        r#"UPDATE cloud_links
           SET state = 'approved', approved_device = $3, claim_hash = $4, "grant" = $5
           WHERE id = $1 AND account_id = $2 AND state = 'joined' AND expires_at > NOW()"#,
    )
    .bind(id.to_ascii_lowercase())
    .bind(session.account_id)
    .bind(
        serde_json::to_value(&payload.device)
            .map_err(|error| AppError::internal(error.to_string()))?,
    )
    .bind(&claim_hash)
    .bind(&grant)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if approved == 0 {
        let open = sqlx::query_scalar::<_, String>(
            "SELECT state FROM cloud_links
             WHERE id = $1 AND account_id = $2 AND expires_at > NOW()",
        )
        .bind(id.to_ascii_lowercase())
        .bind(session.account_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(gone)?;
        return Err(AppError::conflict(format!(
            "no phone waits to be let in, the link is {open}"
        )));
    }
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A phone joins with the token of the QR code and its sealed request. The
/// same request again is a retry. Another one ends the link, as only one
/// phone may use a code.
pub async fn join(
    State(state): State<AppState>,
    Client(client): Client,
    Json(payload): Json<JoinLinkRequest>,
) -> AppResult<Json<LinkStateResponse>> {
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
    limit(&state, &id, &client)?;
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

/// The phone asks for its session. Until the PC lets it in it waits, then
/// it gets a session and the grant. A resend under the claim's id gets that
/// answer again, and while it waits each ask runs anew. Asking again under
/// no or another id, as an app of 0.8 does after a lost answer, ends the
/// session it got before and gives a new one.
pub async fn claim(
    State(state): State<AppState>,
    Client(client): Client,
    replay: Replay,
    Json(payload): Json<ClaimLinkRequest>,
) -> AppResult<Response> {
    let id = link_id(&payload.token)?;
    let presented = hex::encode(Sha256::digest(secret_bytes(&payload.claim, "claim")?));
    let mut tx = state.db.begin().await?;
    // The account before the link, in the order a password change takes them.
    let owner = sqlx::query_scalar::<_, Uuid>("SELECT account_id FROM cloud_links WHERE id = $1")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(gone)?;
    limit(&state, &id, &client)?;
    sqlx::query("SELECT 1 FROM cloud_accounts WHERE id = $1 FOR NO KEY UPDATE")
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            Option<Value>,
            Option<String>,
            Option<String>,
            Option<Uuid>,
        ),
    >(
        r#"SELECT account_id, state, approved_device, claim_hash, "grant", session_family
           FROM cloud_links WHERE id = $1 AND expires_at > NOW() FOR UPDATE"#,
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(gone)?;
    let (account_id, link_state, approved_device, claim_hash, grant, family) = row;
    match link_state.as_str() {
        "waiting" | "joined" => {
            return Ok((
                StatusCode::ACCEPTED,
                Json(LinkStateResponse { state: link_state }),
            )
                .into_response());
        }
        "approved" | "claimed" => {}
        _ => return Err(gone()),
    }
    // A wrong secret changes nothing, so the right phone can still claim.
    let (Some(approved_device), Some(claim_hash), Some(grant)) =
        (approved_device, claim_hash, grant)
    else {
        return Err(gone());
    };
    if !same_hash(&claim_hash, &presented) {
        return Err(gone());
    }
    let (username, access_state) = sqlx::query_as::<_, (String, String)>(
        "SELECT username, access_state FROM cloud_accounts WHERE id = $1",
    )
    .bind(account_id)
    .fetch_one(&mut *tx)
    .await?;
    if access_state != "active" {
        return Err(AppError::forbidden("this account is locked"));
    }
    if let Some(family) = family {
        sqlx::query(
            "UPDATE cloud_refresh_tokens SET revoked_at = NOW()
             WHERE family_id = $1 AND revoked_at IS NULL",
        )
        .bind(family)
        .execute(&mut *tx)
        .await?;
    }
    let device: RegisterDeviceRequest = serde_json::from_value(approved_device)
        .map_err(|error| AppError::internal(error.to_string()))?;
    let account = AccountResponse {
        id: account_id,
        username,
    };
    let (session, family) = open_session_family(
        &mut tx,
        &state,
        account,
        NewDevice::of(&device)?,
        (Cap::Devices, &replay),
    )
    .await?;
    sqlx::query("UPDATE cloud_links SET state = 'claimed', session_family = $2 WHERE id = $1")
        .bind(&id)
        .bind(family)
        .execute(&mut *tx)
        .await?;
    let claimed = LinkClaimedResponse { session, grant };
    replay.store_json(&mut tx, StatusCode::OK, &claimed).await?;
    tx.commit().await?;
    Ok(Json(claimed).into_response())
}

/// Ends every link of the account, as when a device goes or the password or
/// recovery key changes. A phone let in may claim its link again until it
/// expires, which would bring a removed or signed out phone back.
pub(super) async fn end_all<'e>(executor: impl PgExecutor<'e>, account_id: Uuid) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_links WHERE account_id = $1")
        .bind(account_id)
        .execute(executor)
        .await?;
    Ok(())
}

/// Drops links that expired.
pub async fn prune(state: &AppState) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_links WHERE expires_at < NOW()")
        .execute(&state.db)
        .await?;
    Ok(())
}

/// Counts a phone's call against the link `id`, once it checked out, so a
/// made-up token costs one lookup and fails, and no flood from the phone's
/// network holds it up.
fn limit(state: &AppState, id: &str, client: &Ladder) -> AppResult<()> {
    if state.limits.links_by_link.allow(&LimitKey::of(id, client)) {
        Ok(())
    } else {
        Err(AppError::too_many_requests())
    }
}

/// The id of the link a token belongs to: the hash of the token's bytes.
pub(crate) fn link_id(token: &str) -> AppResult<String> {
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

    use crate::constants::MAX_LINK_GRANT_HEX_CHARS;
    use crate::testing::{
        NewAccount, Server, Session, new_id, tag, until_claims_free, until_held_up,
    };

    /// The token of a link's QR code and the id the server knows it by.
    fn token(byte: u8) -> (String, String) {
        let bytes = [byte; 32];
        (hex::encode(bytes), hex::encode(Sha256::digest(bytes)))
    }

    fn approval(device: &str, claim: &str) -> Value {
        json!({
            "device": {
                "client_device_id": tag(device), "device_name": "Vaultime Android",
                "platform": "android", "app_version": "0.8.0", "sealed_name": "0a0b",
            },
            "claim_hash": hex::encode(Sha256::digest(hex::decode(claim).unwrap())),
            "grant": "cd".repeat(64),
        })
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

    async fn claim(server: &Server, token: &str, claim: &str) -> (StatusCode, Value) {
        let body = json!({ "token": token, "claim": claim });
        server
            .send(Method::POST, "/v2/links/claim", None, Some(body))
            .await
    }

    async fn approve(
        server: &Server,
        account: &NewAccount,
        pc: &Session,
        id: &str,
        body: &Value,
    ) -> (StatusCode, Value) {
        let path = format!("/v2/links/{id}/approve");
        server
            .change(account, &pc.access, Method::POST, &path, body)
            .await
    }

    async fn link_state(server: &Server, pc: &Session, id: &str) -> (StatusCode, Value) {
        let path = format!("/v2/links/{id}");
        server
            .send(Method::GET, &path, Some(&pc.access), None)
            .await
    }

    #[sqlx::test]
    async fn approved_phone_gets_session(db: PgPool) {
        // A retry joins again, and a claim asked again replaces the first session.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let (token, id) = token(1);
        open(&server, &pc, &id).await;
        let request = "ab".repeat(80);
        assert_eq!(join(&server, &token, &request).await.0, StatusCode::OK);
        // The same request again is a retry.
        assert_eq!(join(&server, &token, &request).await.0, StatusCode::OK);
        let secret = "22".repeat(32);
        let (status, answer) = claim(&server, &token, &secret).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
        assert_eq!(answer["state"], "joined");

        let (status, answer) = link_state(&server, &pc, &id).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["state"], "joined");
        assert_eq!(answer["request"], request.as_str());
        let (status, answer) =
            approve(&server, &anna, &pc, &id, &approval("phone-1", &secret)).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");

        let (status, answer) = claim(&server, &token, &secret).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["grant"], "cd".repeat(64));
        assert_eq!(answer["session"]["account"]["username"], "anna");
        assert_eq!(
            answer["session"]["device"]["client_device_id"],
            tag("phone-1")
        );
        let phone = Session::of(&answer["session"]);
        let (status, devices) = server
            .send(Method::GET, "/v2/devices", Some(&phone.access), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{devices}");
        assert_eq!(devices.as_array().unwrap().len(), 2);
        assert_eq!(link_state(&server, &pc, &id).await.1["state"], "claimed");

        // A lost answer: asking again ends the first session for a new one.
        let (status, answer) = claim(&server, &token, &secret).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let renewed = Session::of(&answer["session"]);
        let refresh = |token: &str| json!({ "refresh_token": token });
        let (status, _) = server
            .send(
                Method::POST,
                "/v2/auth/refresh",
                None,
                Some(refresh(&phone.refresh)),
            )
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, answer) = server
            .send(
                Method::POST,
                "/v2/auth/refresh",
                None,
                Some(refresh(&renewed.refresh)),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    #[sqlx::test]
    async fn largest_grant_taken(db: PgPool) {
        // One with the largest authority beside every ledger key, and none
        // longer.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let (token, id) = token(1);
        open(&server, &pc, &id).await;
        assert_eq!(
            join(&server, &token, &"ab".repeat(80)).await.0,
            StatusCode::OK
        );
        let secret = "22".repeat(32);
        let mut body = approval("phone-1", &secret);
        body["grant"] = json!("cd".repeat(MAX_LINK_GRANT_HEX_CHARS / 2 + 1));
        assert_eq!(
            approve(&server, &anna, &pc, &id, &body).await.0,
            StatusCode::BAD_REQUEST
        );
        let largest = "cd".repeat(MAX_LINK_GRANT_HEX_CHARS / 2);
        body["grant"] = json!(largest);
        let (status, answer) = approve(&server, &anna, &pc, &id, &body).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        let (status, answer) = claim(&server, &token, &secret).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["grant"], largest.as_str());
    }

    #[sqlx::test]
    async fn claim_replays_its_session(db: PgPool) {
        // While it waits, each ask under the same id runs anew.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let (token, id) = token(1);
        open(&server, &pc, &id).await;
        assert_eq!(
            join(&server, &token, &"ab".repeat(80)).await.0,
            StatusCode::OK
        );
        let secret = "22".repeat(32);
        let body = json!({ "token": token, "claim": secret });
        let request_id = new_id();
        let ask = || {
            server.request(
                Method::POST,
                "/v2/links/claim",
                (None, None),
                Some(&body),
                Some(&request_id),
            )
        };
        let waiting = ask().await;
        assert_eq!(waiting.status, StatusCode::ACCEPTED, "{}", waiting.body);
        assert!(!waiting.replayed());
        // An ask in the moment before its claim went would be told to wait.
        until_claims_free(&server.db).await;
        let (status, answer) =
            approve(&server, &anna, &pc, &id, &approval("phone-1", &secret)).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");

        let first = ask().await;
        assert_eq!(first.status, StatusCode::OK, "{}", first.body);
        assert!(!first.replayed());
        let resent = ask().await;
        assert_eq!((resent.status, &resent.body), (StatusCode::OK, &first.body));
        assert!(resent.replayed());
        // The resend ended no session, so the first one renews.
        let phone = Session::of(&first.body["session"]);
        let renew = json!({ "refresh_token": phone.refresh });
        let (status, answer) = server
            .send(Method::POST, "/v2/auth/refresh", None, Some(renew))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    #[sqlx::test]
    async fn signed_out_phone_cannot_reclaim(db: PgPool) {
        // Removed, or signed out by a new password or a new recovery key.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let secret = "22".repeat(32);
        let let_in = |byte: u8| {
            let (server, anna, pc, secret) = (&server, &anna, &pc, &secret);
            async move {
                let (token, id) = token(byte);
                open(server, pc, &id).await;
                assert_eq!(
                    join(server, &token, &"ab".repeat(80)).await.0,
                    StatusCode::OK
                );
                let approval = approval(&format!("phone-{byte}"), secret);
                assert_eq!(
                    approve(server, anna, pc, &id, &approval).await.0,
                    StatusCode::NO_CONTENT
                );
                let (status, answer) = claim(server, &token, secret).await;
                assert_eq!(status, StatusCode::OK, "{answer}");
                (token, answer["session"]["device"]["id"].clone())
            }
        };

        // Removed.
        let (token, phone) = let_in(1).await;
        let path = format!("/v2/devices/{}", phone.as_str().unwrap());
        let (status, _) = server.delete_signed(&anna, &pc.access, &path).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            claim(&server, &token, &secret).await.0,
            StatusCode::NOT_FOUND
        );

        // Signed out by a new password, or after a new recovery key.
        let changes = [
            (
                "/v2/account/password",
                anna.proven(
                    json!({
                        "kdf": anna.body()["kdf"], "login_key": NewAccount::new("again").login_key(),
                        "password_wrap": "cc".repeat(72), "sign_out_others": true,
                    }),
                    &anna.login_key(),
                ),
            ),
            (
                "/v2/account/recovery",
                anna.proven(
                    json!({
                        "recovery_login_key": NewAccount::new("again").recovery_login_key(),
                        "recovery_wrap": "dd".repeat(72),
                    }),
                    &NewAccount::new("again").login_key(),
                ),
            ),
        ];
        for (byte, (path, body)) in (2..).zip(changes) {
            let (token, _) = let_in(byte).await;
            let (status, answer) = server
                .change(&anna, &pc.access, Method::POST, path, &body)
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
            assert_eq!(
                claim(&server, &token, &secret).await.0,
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
    }

    #[sqlx::test]
    async fn second_phone_ends_link(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let (token, id) = token(1);
        open(&server, &pc, &id).await;
        assert_eq!(
            join(&server, &token, &"ab".repeat(80)).await.0,
            StatusCode::OK
        );
        let (status, answer) = join(&server, &token, &"ef".repeat(80)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");

        assert_eq!(link_state(&server, &pc, &id).await.1["state"], "ended");
        let secret = "22".repeat(32);
        assert_eq!(
            claim(&server, &token, &secret).await.0,
            StatusCode::NOT_FOUND
        );
        let (status, _) = approve(&server, &anna, &pc, &id, &approval("phone-1", &secret)).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    #[sqlx::test]
    async fn account_approves_and_phone_claims(db: PgPool) {
        // A token alone, another account or a wrong secret gets nothing.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let (token, id) = token(1);
        open(&server, &pc, &id).await;
        let secret = "22".repeat(32);
        let body = approval("phone-1", &secret);
        // Nobody joined yet.
        assert_eq!(
            approve(&server, &anna, &pc, &id, &body).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            join(&server, &token, &"ab".repeat(80)).await.0,
            StatusCode::OK
        );

        let path = format!("/v2/links/{id}/approve");
        let (status, _) = server
            .send(Method::POST, &path, Some(&pc.access), Some(body.clone()))
            .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a token alone lets nobody in"
        );
        let own = approval("pc-anna", &secret);
        assert_eq!(
            approve(&server, &anna, &pc, &id, &own).await.0,
            StatusCode::BAD_REQUEST
        );
        let bob = NewAccount::new("bob");
        let bob_pc = server.sign_up_device(&bob).await;
        assert_eq!(
            link_state(&server, &bob_pc, &id).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            approve(&server, &bob, &bob_pc, &id, &body).await.0,
            StatusCode::NOT_FOUND
        );

        assert_eq!(
            approve(&server, &anna, &pc, &id, &body).await.0,
            StatusCode::NO_CONTENT
        );
        // A wrong secret gets nothing and changes nothing.
        assert_eq!(
            claim(&server, &token, &"33".repeat(32)).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(claim(&server, &token, &secret).await.0, StatusCode::OK);
    }

    #[sqlx::test]
    async fn link_ends_replaced_denied_expired(db: PgPool) {
        // Unknown or malformed tokens find no link either.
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

        assert_eq!(join(&server, &second, &request).await.0, StatusCode::OK);
        let path = format!("/v2/links/{second_id}");
        let (status, _) = server
            .send(Method::DELETE, &path, Some(&pc.access), None)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            claim(&server, &second, &"22".repeat(32)).await.0,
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

    #[sqlx::test]
    async fn removed_device_lets_no_phone(db: PgPool) {
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let laptop = server.add_device(&anna, "laptop").await;
        let (token, id) = token(1);
        open(&server, &pc, &id).await;
        assert_eq!(
            join(&server, &token, &"ab".repeat(80)).await.0,
            StatusCode::OK
        );
        let secret = "22".repeat(32);
        assert_eq!(
            claim(&server, &token, &secret).await.0,
            StatusCode::ACCEPTED
        );

        // The laptop lets the phone in while its removal holds the account.
        let path = format!("/v2/links/{id}/approve");
        let body = approval("phone-1", &secret);
        let challenge = server.challenge(&laptop.access).await;
        let signature = anna.sign_change(&challenge, "POST", &path, &body);
        let mut removal = db.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM cloud_accounts FOR NO KEY UPDATE")
            .execute(&mut *removal)
            .await
            .unwrap();
        sqlx::query("DELETE FROM cloud_devices WHERE client_device_id = encode(sha256(convert_to('laptop', 'UTF8')), 'hex')")
            .execute(&mut *removal)
            .await
            .unwrap();
        let late = server.send_signed(Method::POST, &path, Some(&laptop.access), &body, signature);
        let commit = async {
            until_held_up(&db).await;
            removal.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(late, commit);
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        assert_eq!(link_state(&server, &pc, &id).await.1["state"], "joined");
    }
}
