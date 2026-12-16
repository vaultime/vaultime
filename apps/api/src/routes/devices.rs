// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::tags::device_tag;
use crate::AppState;
use crate::auth::DeviceSession;
use crate::challenges::{Lock, Signed, signed_by_session};
use crate::constants::{
    MAX_DEVICE_FIELD_CHARS, MAX_DEVICE_ROWS_PER_ACCOUNT, MAX_DEVICES_PER_ACCOUNT,
    MAX_SEALED_NAME_CHARS,
};
use crate::error::{AppError, AppResult};
use crate::models::{DeviceResponse, RegisterDeviceRequest};
use crate::replay::{Replay, forget_device_renewals};

/// A device as it registers, its fields checked.
pub(super) struct NewDevice {
    client_device_id: String,
    device_name: String,
    platform: String,
    app_version: String,
    sealed_name: Option<String>,
}

impl NewDevice {
    pub(super) fn of(payload: &RegisterDeviceRequest) -> AppResult<Self> {
        Ok(Self {
            client_device_id: device_tag(&payload.client_device_id, "client_device_id")?.to_owned(),
            device_name: trim_required(&payload.device_name, "device_name")?,
            platform: trim_required(&payload.platform, "platform")?,
            app_version: trim_required(&payload.app_version, "app_version")?,
            sealed_name: sealed_hex(payload.sealed_name.as_deref(), "sealed_name")?,
        })
    }

    pub(super) fn client_device_id(&self) -> &str {
        &self.client_device_id
    }
}

/// Registers a device of the account below `cap` or updates the one with
/// the same id.
pub(super) async fn upsert(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    device: NewDevice,
    cap: Cap,
) -> AppResult<DeviceResponse> {
    let NewDevice {
        client_device_id,
        device_name,
        platform,
        app_version,
        sealed_name,
    } = device;
    has_room_for(tx, account_id, &client_device_id, cap).await?;
    let row = sqlx::query_as::<_, DeviceResponse>(
        r#"
        INSERT INTO cloud_devices (
            account_id,
            client_device_id,
            device_name,
            platform,
            app_version,
            sealed_name
        )
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (account_id, client_device_id)
        DO UPDATE
        SET device_name = EXCLUDED.device_name,
            platform = EXCLUDED.platform,
            app_version = EXCLUDED.app_version,
            sealed_name = EXCLUDED.sealed_name,
            last_seen_at = NOW()
        RETURNING
            id,
            client_device_id,
            device_name,
            platform,
            app_version,
            sealed_name,
            registered_at,
            last_seen_at
        "#,
    )
    .bind(account_id)
    .bind(client_device_id)
    .bind(device_name)
    .bind(platform)
    .bind(app_version)
    .bind(sealed_name)
    .fetch_one(&mut **tx)
    .await?;
    Ok(row)
}

/// The devices of the account, the one seen last first.
pub async fn list_for_device(
    session: DeviceSession,
    State(state): State<AppState>,
) -> AppResult<Json<Vec<DeviceResponse>>> {
    let rows = sqlx::query_as::<_, DeviceResponse>(
        "SELECT id, client_device_id, device_name, platform, app_version, sealed_name,
             registered_at, last_seen_at
         FROM cloud_devices
         WHERE account_id = $1
         ORDER BY last_seen_at DESC, id",
    )
    .bind(session.account_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

/// Removes a device at a request the account signed. Its sessions end with
/// it, so it has to sign in again to reach the account, and its backups
/// stay, without a device.
pub async fn remove_signed(
    session: DeviceSession,
    State(state): State<AppState>,
    Path(device_id): Path<Uuid>,
    replay: Replay,
    (method, uri): (Method, Uri),
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let signed = signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;
    remove_row(&state.db, &signed, device_id, &replay).await
}

/// Updates the name, system and version of the device a session belongs
/// to, as after a rename or an update, a change the account signs. Its id
/// stays.
pub async fn describe_current(
    session: DeviceSession,
    State(state): State<AppState>,
    replay: Replay,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let request: RegisterDeviceRequest = serde_json::from_slice(&body)
        .map_err(|error| AppError::bad_request(format!("the request is not a device: {error}")))?;
    let device = NewDevice::of(&request)?;
    let signed = signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;
    let mut tx = state.db.begin().await?;
    signed.hold(&mut tx, Lock::Share).await?;
    let updated = sqlx::query(
        "UPDATE cloud_devices
         SET device_name = $1, platform = $2, app_version = $3, sealed_name = $4,
             last_seen_at = NOW()
         WHERE id = $5 AND account_id = $6",
    )
    .bind(device.device_name)
    .bind(device.platform)
    .bind(device.app_version)
    .bind(device.sealed_name)
    .bind(session.device_id)
    .bind(session.account_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated == 0 {
        return Err(AppError::not_found("device not found"));
    }
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Takes the account, then the links, then the device with its sessions, in
/// the order a refresh, a claim and a new link take them, so none of them
/// deadlocks with it. The answers kept for its renewals go with them, while
/// the answer of the removal outlives the device, which may be the one that
/// asked.
async fn remove_row(
    db: &PgPool,
    signed: &Signed,
    device_id: Uuid,
    replay: &Replay,
) -> AppResult<StatusCode> {
    let account_id = signed.account_id;
    let mut tx = db.begin().await?;
    signed.hold(&mut tx, Lock::NoKeyUpdate).await?;
    super::links::end_all(&mut *tx, account_id).await?;
    // Rolled back with the rest where the device is none of the account's.
    forget_device_renewals(&mut tx, device_id).await?;
    let removed = sqlx::query("DELETE FROM cloud_devices WHERE id = $1 AND account_id = $2")
        .bind(device_id)
        .bind(account_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if removed == 0 {
        return Err(AppError::not_found("device not found"));
    }
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The devices an account may hold before a new one registers.
#[derive(Clone, Copy)]
pub(super) enum Cap {
    /// Fewer than `MAX_DEVICES_PER_ACCOUNT`, for every new device.
    Devices,
    /// Fewer than `MAX_DEVICE_ROWS_PER_ACCOUNT`, for the device of an account
    /// of 0.7 that moves, which may hold as many devices of 0.7 already,
    /// none of which can remove itself any more. An account moves once.
    Move,
}

/// Checks that the account has a place for the device `client_device_id`,
/// as a device it knows or a new one below `cap`. Holds the account's
/// device lock until `tx` ends, so two registrations at once cannot both
/// take the last free place.
pub(super) async fn has_room_for(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    client_device_id: &str,
    cap: Cap,
) -> AppResult<()> {
    lock_account(tx, "devices", account_id).await?;
    let (known, devices) = sqlx::query_as::<_, (bool, i64)>(
        "SELECT
             EXISTS(SELECT 1 FROM cloud_devices WHERE account_id = $1 AND client_device_id = $2),
             (SELECT COUNT(*) FROM cloud_devices WHERE account_id = $1)",
    )
    .bind(account_id)
    .bind(client_device_id)
    .fetch_one(&mut **tx)
    .await?;
    let most = match cap {
        Cap::Devices => MAX_DEVICES_PER_ACCOUNT,
        Cap::Move => MAX_DEVICE_ROWS_PER_ACCOUNT,
    };
    if !known && devices >= most {
        return Err(AppError::conflict(format!(
            "an account can register up to {MAX_DEVICES_PER_ACCOUNT} devices"
        )));
    }
    Ok(())
}

/// Waits for and holds, until `tx` ends, the lock of `what` for the account,
/// so counts read in `tx` stay true until it commits.
pub(super) async fn lock_account(
    tx: &mut Transaction<'_, Postgres>,
    what: &str,
    account_id: Uuid,
) -> AppResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("{what}:{account_id}"))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

fn trim_required(value: &str, field_name: &str) -> AppResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(AppError::bad_request(format!("{field_name} is required")));
    }
    if trimmed.chars().count() > MAX_DEVICE_FIELD_CHARS {
        return Err(AppError::bad_request(format!("{field_name} is too long")));
    }

    Ok(trimmed.to_string())
}

/// A text the PC sealed with its backup key, which the server keeps without
/// reading: hex digits only. None when the PC sent none.
fn sealed_hex(value: Option<&str>, field_name: &str) -> AppResult<Option<String>> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if value.len() > MAX_SEALED_NAME_CHARS || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(AppError::bad_request(format!(
            "{field_name} is not sealed text"
        )));
    }
    Ok(Some(value.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_name_is_bounded_hex() {
        // A blank name is none, and spaces around one are trimmed.
        assert_eq!(sealed_hex(None, "sealed_name").unwrap(), None);
        assert_eq!(sealed_hex(Some("  "), "sealed_name").unwrap(), None);
        assert_eq!(
            sealed_hex(Some(" 0aF9 "), "sealed_name")
                .unwrap()
                .as_deref(),
            Some("0aF9")
        );
        let longest = "a".repeat(MAX_SEALED_NAME_CHARS);
        assert!(sealed_hex(Some(&longest), "sealed_name").is_ok());
        assert!(sealed_hex(Some(&format!("{longest}a")), "sealed_name").is_err());
        assert!(sealed_hex(Some("Laptop"), "sealed_name").is_err());
    }
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use axum::http::{Method, StatusCode};
    use serde_json::{Value, json};
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::constants::{
        ACCOUNT_BUSY_RETRY_SECS, ANONYMOUS_BUSY_RETRY_SECS, ANONYMOUS_SHARE,
        MAX_DEVICES_PER_ACCOUNT, MAX_REQUESTS_PER_ACCOUNT, MAX_REQUESTS_PER_DEVICE,
    };
    use crate::testing::{NewAccount, Server, error_of, new_id, tag, until_held_up};

    fn device(id: &str, name: &str) -> Value {
        json!({
            "client_device_id": tag(id),
            "device_name": name,
            "platform": "windows",
            "app_version": "0.8.0",
            "sealed_name": "00ff",
        })
    }

    async fn listed(server: &Server, token: &str) -> Vec<Value> {
        let (status, list) = server
            .send(Method::GET, "/v2/devices", Some(token), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{list}");
        list.as_array().unwrap().clone()
    }

    #[sqlx::test]
    async fn busy_device_asked_to_wait(db: PgPool) {
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let pc_id: Uuid = sqlx::query_scalar("SELECT id FROM cloud_devices")
            .fetch_one(&db)
            .await
            .unwrap();
        let phone = server.add_device(&anna, "phone-anna").await;
        let places = &server.state.limits.requests_by_device;
        let held: Vec<_> = (0..MAX_REQUESTS_PER_DEVICE)
            .map(|_| places.hold(pc_id).unwrap())
            .collect();
        let (status, answer) = server
            .send(Method::GET, "/v2/devices", Some(&pc.access), None)
            .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
        assert_eq!(answer["error"]["retry_after_secs"], ACCOUNT_BUSY_RETRY_SECS);
        // The account's other device is not held up.
        listed(&server, &phone.access).await;
        drop(held);
        listed(&server, &pc.access).await;
    }

    #[sqlx::test]
    async fn full_share_spares_signed_in(db: PgPool) {
        // Requests without a checked credential wait, signed-in ones go on.
        let server = Server::new(db);
        let pc = server.sign_up_device(&NewAccount::new("anna")).await;
        let share = &server.state.limits.anonymous;
        let held: Vec<_> = (0..ANONYMOUS_SHARE)
            .map(|_| share.hold(()).unwrap())
            .collect();
        let params = json!({ "username": "anna" });
        let path = "/v2/auth/params";
        let busy = server
            .request(Method::POST, path, (None, None), Some(&params), None)
            .await;
        assert_eq!(
            busy.status,
            StatusCode::SERVICE_UNAVAILABLE,
            "{}",
            busy.body
        );
        assert_eq!(error_of(&busy.body).0, "server_busy");
        let retry = ANONYMOUS_BUSY_RETRY_SECS.to_string();
        assert_eq!(busy.headers["retry-after"], retry.as_str());
        listed(&server, &pc.access).await;
        drop(held);
        let asked = server
            .request(Method::POST, path, (None, None), Some(&params), None)
            .await;
        assert_eq!(asked.status, StatusCode::OK, "{}", asked.body);
    }

    #[sqlx::test]
    async fn busy_account_asked_to_wait(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let account = server.account_id("anna").await;
        let requests = &server.state.limits.requests_by_account;
        let held: Vec<_> = (0..MAX_REQUESTS_PER_ACCOUNT)
            .map(|_| requests.hold(account).unwrap())
            .collect();
        let (status, answer) = server
            .send(Method::GET, "/v2/devices", Some(&pc.access), None)
            .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
        assert_eq!(answer["error"]["retry_after_secs"], ACCOUNT_BUSY_RETRY_SECS);
        // Another account is not held up.
        let ben = server.sign_up_device(&NewAccount::new("ben")).await;
        listed(&server, &ben.access).await;
        drop(held);
        listed(&server, &pc.access).await;
    }

    #[sqlx::test]
    async fn registering_again_updates_device(db: PgPool) {
        // The device it updates then lists first.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await.access;
        let first = listed(&server, &pc).await[0]["id"].clone();
        let (status, answer) = server
            .register_device(&anna, &device("laptop", "Laptop"))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");

        let (status, again) = server
            .register_device(&anna, &device("pc-anna", "Desk upstairs"))
            .await;
        assert_eq!(status, StatusCode::OK, "{again}");
        assert_eq!(again["device"]["id"], first);
        let names: Vec<Value> = listed(&server, &pc)
            .await
            .iter()
            .map(|row| row["device_name"].clone())
            .collect();
        assert_eq!(names, [json!("Desk upstairs"), json!("Laptop")]);
    }

    #[sqlx::test]
    async fn other_account_cannot_touch_device(db: PgPool) {
        // It neither sees nor removes it, and a second removal finds nothing.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let owner = server.sign_up_device(&anna).await.access;
        let bob = NewAccount::new("bob");
        let other = server.sign_up_device(&bob).await.access;
        let (_, laptop) = server
            .register_device(&anna, &device("laptop", "Laptop"))
            .await;
        let path = format!("/v2/devices/{}", laptop["device"]["id"].as_str().unwrap());

        assert_eq!(listed(&server, &other).await.len(), 1);
        let (status, _) = server.delete_signed(&bob, &other, &path).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _) = server.delete_signed(&anna, &owner, &path).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = server.delete_signed(&anna, &owner, &path).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn account_devices_are_capped(db: PgPool) {
        // A known device still registers once the account is full.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        server.sign_up_device(&anna).await;
        sqlx::query(
            "INSERT INTO cloud_devices (account_id, client_device_id, device_name, platform,
                 app_version)
             SELECT a.id, encode(sha256(convert_to('pc-' || n, 'UTF8')), 'hex'), 'PC', 'windows', '0.8.0'
             FROM cloud_accounts a, generate_series(1, $1 - 1) AS n",
        )
        .bind(MAX_DEVICES_PER_ACCOUNT)
        .execute(&server.db)
        .await
        .unwrap();

        let (status, answer) = server
            .register_device(&anna, &device("one-more", "PC"))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        let (status, _) = server
            .register_device(&anna, &device("pc-1", "Renamed"))
            .await;
        assert_eq!(status, StatusCode::OK, "a known device still registers");
    }

    #[sqlx::test]
    async fn fields_required_names_sealed(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        server.sign_up_device(&anna).await;
        let mut no_platform = device("laptop", "Laptop");
        no_platform["platform"] = json!("  ");
        let (status, answer) = server.register_device(&anna, &no_platform).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error_of(&answer).1, "platform is required");

        let mut plain_name = device("laptop", "Laptop");
        plain_name["sealed_name"] = json!("Desk upstairs");
        let (status, _) = server.register_device(&anna, &plain_name).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test]
    async fn device_renames_by_signed_change(db: PgPool) {
        // An unsigned change is refused, and the device's own id stays.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let renamed = json!({
            "client_device_id": tag("ignored"), "device_name": "Vaultime Linux Desktop",
            "platform": "linux", "app_version": "0.8.1", "sealed_name": "aa55",
        });
        let (status, _) = server
            .send(
                Method::POST,
                "/v2/devices/current",
                Some(&pc.access),
                Some(renamed.clone()),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, answer) = server
            .change(
                &anna,
                &pc.access,
                Method::POST,
                "/v2/devices/current",
                &renamed,
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        let (_, list) = server
            .send(Method::GET, "/v2/devices", Some(&pc.access), None)
            .await;
        let row = &list.as_array().unwrap()[0];
        assert_eq!(
            (&row["sealed_name"], &row["app_version"], &row["platform"]),
            (&json!("aa55"), &json!("0.8.1"), &json!("linux"))
        );
        assert_ne!(row["client_device_id"], tag("ignored"));
    }

    #[sqlx::test]
    async fn removed_device_is_signed_out(db: PgPool) {
        // On its next request or renewal, and an unsigned removal is refused.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let phone = server.add_device(&anna, "phone-anna").await;
        let (_, list) = server
            .send(Method::GET, "/v2/devices", Some(&pc.access), None)
            .await;
        let phone_id = list
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["client_device_id"] == tag("phone-anna"));
        let path = format!("/v2/devices/{}", phone_id.unwrap()["id"].as_str().unwrap());

        let (status, _) = server
            .send(Method::DELETE, &path, Some(&pc.access), None)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, answer) = server.delete_signed(&anna, &pc.access, &path).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        let (status, _) = server
            .send(Method::GET, "/v2/devices", Some(&phone.access), None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let renew = json!({ "refresh_token": phone.refresh });
        let (status, _) = server
            .send(Method::POST, "/v2/auth/refresh", None, Some(renew))
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, list) = server
            .send(Method::GET, "/v2/devices", Some(&pc.access), None)
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list.as_array().unwrap().len(), 1);
    }

    #[sqlx::test]
    async fn own_removal_replays(db: PgPool) {
        // The phone removes itself, which ends the session it asked with.
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let phone = server.add_device(&anna, "phone-anna").await;
        let phone_id: Uuid =
            sqlx::query_scalar("SELECT id FROM cloud_devices WHERE client_device_id = $1")
                .bind(tag("phone-anna"))
                .fetch_one(&db)
                .await
                .unwrap();
        let path = format!("/v2/devices/{phone_id}");
        let removal = server
            .signed(&anna, &phone.access, Method::DELETE, &path, None)
            .await;
        let id = new_id();
        let first = server.send_change(&removal, &phone.access, Some(&id)).await;
        assert_eq!(first.status, StatusCode::NO_CONTENT, "{}", first.body);
        let resent = server.send_change(&removal, &phone.access, Some(&id)).await;
        assert_eq!(resent.status, StatusCode::NO_CONTENT);
        assert!(resent.replayed());
        // Also once the token it came with ran out.
        let late = crate::auth::ran_out(&server.state.config, &phone.access);
        let late = server.send_change(&removal, &late, Some(&id)).await;
        assert_eq!(late.status, StatusCode::NO_CONTENT);
        assert!(late.replayed());
        let bare = server.send_change(&removal, &phone.access, None).await;
        assert_eq!(bare.status, StatusCode::UNAUTHORIZED);
        assert_eq!(listed(&server, &pc.access).await.len(), 1);
    }

    #[sqlx::test]
    async fn removal_drops_renewal_answers(db: PgPool) {
        // Those of the removed device's sessions, which no resend gets any
        // more, while the PC's and the removal's own stay.
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        let phone = server.add_device(&anna, "phone-anna").await;
        for session in [&pc, &phone] {
            let body = json!({ "refresh_token": session.refresh });
            let path = "/v2/auth/refresh";
            let id = new_id();
            let renewed = server
                .request(Method::POST, path, (None, None), Some(&body), Some(&id))
                .await;
            assert_eq!(renewed.status, StatusCode::OK, "{}", renewed.body);
        }
        // The scopes of each device's answers, by its name.
        let of = |name: &str| {
            let db = &db;
            let client_device_id = tag(name);
            async move {
                sqlx::query_as::<_, (String, String)>(
                    "SELECT DISTINCT 'device:' || d.id::TEXT, 'family:' || t.family_id::TEXT
                     FROM cloud_devices d JOIN cloud_refresh_tokens t ON t.device_id = d.id
                     WHERE d.client_device_id = $1",
                )
                .bind(client_device_id)
                .fetch_one(db)
                .await
                .unwrap()
            }
        };
        let (pc_device, pc_family) = of("pc-anna").await;
        let (phone_device, phone_family) = of("phone-anna").await;
        let scopes = || {
            let db = &db;
            async move {
                sqlx::query_scalar::<_, String>("SELECT scope FROM cloud_replays ORDER BY scope")
                    .fetch_all(db)
                    .await
                    .unwrap()
            }
        };
        let mut kept = vec![pc_family.clone(), phone_family];
        kept.sort();
        assert_eq!(scopes().await, kept);
        let path = format!("/v2/devices/{}", phone_device.trim_start_matches("device:"));
        let removal = server
            .signed(&anna, &pc.access, Method::DELETE, &path, None)
            .await;
        let removed = server
            .send_change(&removal, &pc.access, Some(&new_id()))
            .await;
        assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
        assert_eq!(scopes().await, [pc_device, pc_family]);
    }

    #[sqlx::test]
    async fn removal_waits_for_device_refresh(db: PgPool) {
        // The token the refresh adds meanwhile goes with the device.
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let pc = server.sign_up_device(&anna).await;
        server.add_device(&anna, "phone-anna").await;
        let phone: Uuid = sqlx::query_scalar(
            "SELECT id FROM cloud_devices WHERE client_device_id = encode(sha256(convert_to('phone-anna', 'UTF8')), 'hex')",
        )
        .fetch_one(&db)
        .await
        .unwrap();

        // A refresh of the phone holds the account and its token, then adds
        // the token that replaces it, as `rotate` does.
        let mut refresh = db.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM cloud_accounts FOR SHARE")
            .execute(&mut *refresh)
            .await
            .unwrap();
        sqlx::query("SELECT 1 FROM cloud_refresh_tokens WHERE device_id = $1 FOR UPDATE")
            .bind(phone)
            .execute(&mut *refresh)
            .await
            .unwrap();
        let path = format!("/v2/devices/{phone}");
        let remove = server.delete_signed(&anna, &pc.access, &path);
        let renew = async {
            until_held_up(&db).await;
            sqlx::query(
                "INSERT INTO cloud_refresh_tokens (account_id, family_id, token_hash, expires_at,
                     device_id)
                 SELECT account_id, family_id, 'renewed', expires_at, device_id
                 FROM cloud_refresh_tokens WHERE device_id = $1",
            )
            .bind(phone)
            .execute(&mut *refresh)
            .await
            .unwrap();
            refresh.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(remove, renew);
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        let left: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM cloud_refresh_tokens WHERE device_id = $1")
                .bind(phone)
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!(left, 0, "the renewed token went with the device");
    }

    #[sqlx::test]
    async fn mutual_removal_removes_one(db: PgPool) {
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await.access;
        let laptop = server.add_device(&anna, "laptop").await.access;
        let desk_id: Uuid =
            sqlx::query_scalar("SELECT id FROM cloud_devices WHERE client_device_id <> encode(sha256(convert_to('laptop', 'UTF8')), 'hex')")
                .fetch_one(&db)
                .await
                .unwrap();

        // The laptop removes the desk while the desk's removal of the laptop
        // holds the account.
        let path = format!("/v2/devices/{desk_id}");
        let challenge = server.challenge(&laptop).await;
        let signature = anna.sign_bytes(&challenge, "DELETE", &path, b"");
        let mut removal = db.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM cloud_accounts FOR NO KEY UPDATE")
            .execute(&mut *removal)
            .await
            .unwrap();
        sqlx::query("DELETE FROM cloud_devices WHERE client_device_id = encode(sha256(convert_to('laptop', 'UTF8')), 'hex')")
            .execute(&mut *removal)
            .await
            .unwrap();
        let late = server.send_signed_bytes(Method::DELETE, &path, &laptop, signature);
        let commit = async {
            until_held_up(&db).await;
            removal.commit().await.unwrap();
        };
        let ((status, answer), ()) = tokio::join!(late, commit);
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        let (status, _) = server
            .send(Method::GET, "/v2/devices", Some(&desk), None)
            .await;
        assert_eq!(status, StatusCode::OK, "the desk stayed");
    }

    #[sqlx::test]
    async fn removed_device_signs_nothing(db: PgPool) {
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await.access;
        let mut pc = server.pc(&anna, "pc-a").await;
        let backup = server.back_up(&anna, &desk, &mut pc, b"evening").await;
        let other = server.pc(&anna, "pc-b").await;
        let changes = [
            (
                Method::POST,
                "/v2/devices/current".to_owned(),
                device("laptop", "Laptop"),
            ),
            (Method::POST, "/v2/writers".to_owned(), other.registration()),
            (Method::DELETE, format!("/v2/backups/{backup}"), Value::Null),
        ];
        for (method, path, body) in changes {
            let laptop = server.add_device(&anna, "laptop").await.access;
            let challenge = server.challenge(&laptop).await;
            let mut removal = db.begin().await.unwrap();
            sqlx::query("SELECT 1 FROM cloud_accounts FOR NO KEY UPDATE")
                .execute(&mut *removal)
                .await
                .unwrap();
            sqlx::query("DELETE FROM cloud_devices WHERE client_device_id = encode(sha256(convert_to('laptop', 'UTF8')), 'hex')")
                .execute(&mut *removal)
                .await
                .unwrap();
            let late = async {
                if method == Method::DELETE {
                    let signature = anna.sign_bytes(&challenge, "DELETE", &path, b"");
                    server
                        .send_signed_bytes(Method::DELETE, &path, &laptop, signature)
                        .await
                } else {
                    let signature = anna.sign_change(&challenge, method.as_str(), &path, &body);
                    server
                        .send_signed(method.clone(), &path, Some(&laptop), &body, signature)
                        .await
                }
            };
            let commit = async {
                until_held_up(&db).await;
                removal.commit().await.unwrap();
            };
            let ((status, answer), ()) = tokio::join!(late, commit);
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}: {answer}");
        }
        let (_, writers) = server
            .send(Method::GET, "/v2/writers", Some(&desk), None)
            .await;
        assert_eq!(writers.as_array().unwrap().len(), 1, "{writers}");
        let (status, _) = server
            .send(
                Method::GET,
                &format!("/v2/backups/{backup}"),
                Some(&desk),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "the backup stayed");
    }
}
