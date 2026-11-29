// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The real routes on a database of their own, for the tests that need
//! PostgreSQL. `scripts/api-tests.sh` runs them, CI runs them with a
//! PostgreSQL service.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::AppState;
use crate::config::Config;
use crate::limits::Limits;

pub const PASSWORD: &str = "correct horse battery";

/// No test answer comes near this.
const MAX_ANSWER_BYTES: usize = 64 * 1024 * 1024;

pub struct Server {
    router: Router,
    pub db: PgPool,
    backup_root: PathBuf,
}

/// The tokens of one signed in app.
pub struct Session {
    pub access: String,
    pub refresh: String,
}

impl Session {
    pub fn of(answer: &Value) -> Self {
        let token = |key: &str| {
            answer[key]
                .as_str()
                .unwrap_or_else(|| panic!("no {key} in {answer}"))
                .to_owned()
        };
        Self {
            access: token("access_token"),
            refresh: token("refresh_token"),
        }
    }
}

impl Server {
    /// Open sign-ups and the limits of `Config::for_tests`.
    pub fn new(db: PgPool) -> Self {
        Self::with(db, |_| {})
    }

    pub fn with(db: PgPool, adjust: impl FnOnce(&mut Config)) -> Self {
        let backup_root =
            std::env::temp_dir().join(format!("vaultime-api-test-{}", Uuid::new_v4()));
        let mut config = Config {
            open_signups: true,
            backup_root: backup_root.clone(),
            ..Config::for_tests()
        };
        adjust(&mut config);
        let state = AppState {
            config: Arc::new(config),
            db: db.clone(),
            limits: Arc::new(Limits::new()),
        };
        let router = crate::routes::router(state)
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40_000))));
        Self {
            router,
            db,
            backup_root,
        }
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (status, bytes) = match body {
            Some(body) => {
                self.raw(
                    method,
                    path,
                    token,
                    "application/json",
                    body.to_string().into_bytes(),
                )
                .await
            }
            None => self.raw(method, path, token, "", Vec::new()).await,
        };
        let answer = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        (status, answer)
    }

    /// A request with a body of any type, answered as bytes.
    pub async fn raw(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        content_type: &str,
        body: Vec<u8>,
    ) -> (StatusCode, Vec<u8>) {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if !content_type.is_empty() {
            request = request.header(header::CONTENT_TYPE, content_type);
        }
        let response = self
            .router
            .clone()
            .oneshot(request.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAX_ANSWER_BYTES)
            .await
            .unwrap();
        (status, bytes.to_vec())
    }

    pub async fn sign_up(&self, email: &str) -> Session {
        let (status, answer) = self
            .send(
                Method::POST,
                "/v1/auth/signup",
                None,
                Some(json!({ "email": email, "password": PASSWORD })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        Session::of(&answer)
    }

    pub async fn refresh(&self, refresh_token: &str) -> (StatusCode, Value) {
        self.send(
            Method::POST,
            "/v1/auth/refresh",
            None,
            Some(json!({ "refresh_token": refresh_token })),
        )
        .await
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.backup_root);
    }
}

/// The code and message of an error answer.
pub fn error_of(answer: &Value) -> (&str, &str) {
    (
        answer["error"]["code"].as_str().unwrap_or_default(),
        answer["error"]["message"].as_str().unwrap_or_default(),
    )
}
