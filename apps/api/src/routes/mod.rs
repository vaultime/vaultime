// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

mod accounts;
mod auth;
mod backups;
mod blobs;
mod devices;
mod folder_keys;
mod ledger_keys;
mod links;
mod maintenance;
mod recovery;
mod writers;

pub use maintenance::spawn_maintenance;

use std::net::SocketAddr;

use axum::extract::DefaultBodyLimit;
use axum::extract::connect_info::IntoMakeServiceWithConnectInfo;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router, extract::State};
use tower_http::trace::TraceLayer;

use crate::AppState;
use crate::auth::{AuthenticatedAccount, DeviceSession};
use crate::constants::{MAX_BACKUP_REQUEST_BYTES, SIGN_IN_VERSION};
use crate::models::HealthResponse;

/// The routes as a service that hands each request its peer address, which
/// the rate limits count.
pub fn service(state: AppState) -> IntoMakeServiceWithConnectInfo<Router, SocketAddr> {
    router(state).into_make_service_with_connect_info::<SocketAddr>()
}

// No CORS headers: only the app calls the server, from its core, so no web
// page can make the browsers of its visitors sign in or sign up.
pub(crate) fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(health))
        .route("/v1/auth/signup", post(auth::sign_up))
        .route("/v1/auth/refresh", post(auth::refresh))
        .route("/v1/auth/logout", post(auth::logout))
        .route("/v2/auth/params", post(accounts::kdf_settings))
        .route("/v2/auth/signup", post(accounts::sign_up))
        .route("/v2/auth/login", post(accounts::login))
        .route("/v2/auth/refresh", post(accounts::refresh))
        .route("/v2/auth/logout", post(auth::logout))
        .route("/v2/devices/register", post(accounts::register_device))
        .route("/v2/auth/upgrade", post(accounts::upgrade))
        .route("/v2/auth/recover", post(recovery::recover))
        .route(
            "/v2/auth/recover/password",
            post(recovery::recovered_password),
        )
        .route("/v2/account/challenge", get(recovery::challenge))
        .route("/v2/account/password", post(recovery::new_password))
        .route("/v2/account/recovery", post(recovery::new_recovery_key))
        .route("/v2/links", post(links::open))
        .route("/v2/links/join", post(links::join))
        .route("/v2/links/claim", post(links::claim))
        .route("/v2/links/{id}", get(links::state).delete(links::end))
        .route("/v2/links/{id}/approve", post(links::approve))
        .route("/v2/devices", get(devices::list_for_device))
        .route("/v2/devices/current", post(devices::describe_current))
        .route("/v2/devices/{device_id}", delete(devices::remove_signed))
        .route("/v2/ledger-keys", get(ledger_keys::list::<DeviceSession>))
        .route(
            "/v2/folder-keys/{folder}",
            get(folder_keys::get)
                .put(folder_keys::put)
                .delete(folder_keys::delete),
        )
        .route(
            "/v2/backups",
            get(backups::list_backups::<DeviceSession>)
                .post(backups::create_device_backup)
                .layer(DefaultBodyLimit::max(MAX_BACKUP_REQUEST_BYTES)),
        )
        .route(
            "/v2/backups/{backup_id}/content",
            put(backups::upload_backup_content::<DeviceSession>),
        )
        .route("/v2/writers", get(writers::list).post(writers::move_writer))
        .route(
            "/v2/backups/{backup_id}",
            get(backups::get_backup::<DeviceSession>).delete(backups::delete_signed_backup),
        )
        .route(
            "/v2/backups/{backup_id}/download",
            get(backups::download_backup::<DeviceSession>),
        )
        .route(
            "/v2/blobs/missing",
            post(blobs::missing_blobs::<DeviceSession>),
        )
        .route(
            "/v2/blobs/{blob_id}",
            get(blobs::download_blob::<DeviceSession>).put(blobs::upload_blob::<DeviceSession>),
        )
        .route("/v2/storage", get(blobs::storage::<DeviceSession>))
        .route(
            "/v1/ledger-keys",
            get(ledger_keys::list::<AuthenticatedAccount>).post(ledger_keys::register),
        )
        .route(
            "/v1/backups",
            get(backups::list_backups::<AuthenticatedAccount>)
                .post(backups::create_backup)
                .layer(DefaultBodyLimit::max(MAX_BACKUP_REQUEST_BYTES)),
        )
        .route(
            "/v1/backups/{backup_id}",
            get(backups::get_backup::<AuthenticatedAccount>),
        )
        .route(
            "/v1/backups/{backup_id}/content",
            put(backups::upload_backup_content::<AuthenticatedAccount>),
        )
        .route(
            "/v1/backups/{backup_id}/download",
            get(backups::download_backup::<AuthenticatedAccount>),
        )
        .route(
            "/v1/blobs/missing",
            post(blobs::missing_blobs::<AuthenticatedAccount>),
        )
        .route(
            "/v1/blobs/{blob_id}",
            get(blobs::download_blob::<AuthenticatedAccount>)
                .put(blobs::upload_blob::<AuthenticatedAccount>),
        )
        .route("/v1/storage", get(blobs::storage::<AuthenticatedAccount>))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    // A database that does not answer says nothing about the cap, and a
    // sign-up checks it again anyway.
    let below_cap = state.config.open_signups
        && auth::below_account_cap(&state.db, state.config.max_accounts)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(error = %error, "could not count the accounts");
                true
            });
    Json(HealthResponse {
        status: "ok",
        service: "vaultime-api",
        signups_open: below_cap,
        signup_code_required: state.config.signup_code_digest.is_some(),
        sign_in: SIGN_IN_VERSION,
        version: env!("CARGO_PKG_VERSION"),
    })
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;
    use crate::config::Config;
    use crate::constants::AUTH_REQUESTS_PER_WINDOW_PER_CLIENT;

    /// Sends one request and returns the whole answer.
    async fn send(address: SocketAddr, request_line: &str, body: &str) -> String {
        send_with(address, request_line, "", body).await
    }

    /// The same with `headers`, each line ending in CRLF.
    async fn send_with(
        address: SocketAddr,
        request_line: &str,
        headers: &str,
        body: &str,
    ) -> String {
        let mut stream = TcpStream::connect(address).await.unwrap();
        let request = format!(
            "{request_line} HTTP/1.1\r\nhost: localhost\r\ncontent-type: application/json\r\n\
             {headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        answer
    }

    #[tokio::test]
    async fn a_server_with_its_own_certificate_counts_requests_by_their_peer() {
        for own_certificate in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let config = Config {
                open_signups: false,
                own_certificate,
                ..Config::for_tests()
            };
            let app = service(AppState::for_tests(config));
            tokio::spawn(async move { axum::serve(listener, app).await });

            // Each request names another client, as anyone can.
            let mut last = String::new();
            for client in 0..=AUTH_REQUESTS_PER_WINDOW_PER_CLIENT {
                let forwarded = format!("x-forwarded-for: 2001:db8:{client:x}::1\r\n");
                last = send_with(address, "POST /v2/auth/signup", &forwarded, "{}").await;
            }
            let expected = if own_certificate { "429" } else { "403" };
            assert!(
                last.starts_with(&format!("HTTP/1.1 {expected} ")),
                "{own_certificate}: {last}"
            );
        }
    }

    #[tokio::test]
    async fn closed_sign_ups_answer_403_without_the_database() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let config = Config {
            open_signups: false,
            ..Config::for_tests()
        };
        let app = service(AppState::for_tests(config));
        tokio::spawn(async move { axum::serve(listener, app).await });

        let health = send(address, "GET /healthz", "").await;
        assert!(
            health.ends_with(
                &format!(
                    r#"{{"status":"ok","service":"vaultime-api","signups_open":false,"signup_code_required":false,"sign_in":2,"version":"{}"}}"#,
                    env!("CARGO_PKG_VERSION")
                )
            ),
            "{health}"
        );
        let body = r#"{"email":"player@example.com","password":"correct horse battery"}"#;
        let sign_up = send(address, "POST /v1/auth/signup", body).await;
        assert!(sign_up.starts_with("HTTP/1.1 403 "), "{sign_up}");
        assert!(
            sign_up.ends_with(
                r#"{"error":{"code":"forbidden","message":"this server takes no new accounts"}}"#
            ),
            "{sign_up}"
        );
    }

    #[tokio::test]
    async fn a_sign_up_without_the_code_answers_403_without_the_database() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let config = Config {
            open_signups: true,
            signup_code_digest: Some(crate::auth::signup_code_digest("river-lantern-42")),
            ..Config::for_tests()
        };
        let app = service(AppState::for_tests(config));
        tokio::spawn(async move { axum::serve(listener, app).await });

        let health = send(address, "GET /healthz", "").await;
        assert!(
            health.contains(r#""signups_open":true,"signup_code_required":true,"sign_in":2,"#),
            "{health}"
        );
        for (body, message) in [
            (
                r#"{"email":"player@example.com","password":"correct horse battery"}"#,
                "this server needs a sign-up code, which Vaultime asks for from version 0.7.1 on",
            ),
            (
                r#"{"email":"player@example.com","password":"correct horse battery","signup_code":"guess-1234"}"#,
                "the sign-up code is not right",
            ),
        ] {
            let sign_up = send(address, "POST /v1/auth/signup", body).await;
            assert!(sign_up.starts_with("HTTP/1.1 403 "), "{sign_up}");
            assert!(
                sign_up.ends_with(&format!(
                    r#"{{"error":{{"code":"forbidden","message":"{message}"}}}}"#
                )),
                "{sign_up}"
            );
        }
        // The right code gets on to the email, still before the database.
        let body = r#"{"email":"no address","password":"correct horse battery","signup_code":" river-lantern-42 "}"#;
        let sign_up = send(address, "POST /v1/auth/signup", body).await;
        assert!(sign_up.starts_with("HTTP/1.1 400 "), "{sign_up}");
        assert!(
            sign_up.contains("a valid email address is required"),
            "{sign_up}"
        );
    }

    #[tokio::test]
    async fn closed_sign_ups_stay_closed_with_a_code_set() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let config = Config {
            open_signups: false,
            signup_code_digest: Some(crate::auth::signup_code_digest("river-lantern-42")),
            ..Config::for_tests()
        };
        let app = service(AppState::for_tests(config));
        tokio::spawn(async move { axum::serve(listener, app).await });

        let body = r#"{"email":"player@example.com","password":"correct horse battery","signup_code":"river-lantern-42"}"#;
        let sign_up = send(address, "POST /v1/auth/signup", body).await;
        assert!(sign_up.starts_with("HTTP/1.1 403 "), "{sign_up}");
        assert!(
            sign_up.contains("this server takes no new accounts"),
            "{sign_up}"
        );
    }
}
