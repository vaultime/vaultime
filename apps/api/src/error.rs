// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

use axum::Json;
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use thiserror::Error;

use crate::constants::{REPLAY_RETRY_AFTER_SECS, REQUEST_ID_BYTES};

pub type AppResult<T> = Result<T, AppError>;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    /// A backup refers to artwork the server does not hold. The client
    /// uploads it and tries again.
    #[error("{0}")]
    MissingArtwork(String),
    /// The account has no room left for the upload.
    #[error("{0}")]
    StorageFull(String),
    /// A backup does not continue from the newest entry the server holds of
    /// its PC's ledger, or another key writes it now.
    #[error("{0}")]
    WriterMoved(String),
    /// A backup sooner after the last one than the server takes, with the
    /// seconds until it takes the next.
    #[error("{message}")]
    TooSoon {
        message: String,
        retry_after_secs: i64,
    },
    #[error("{0}")]
    TooManyRequests(String),
    /// An account with as many requests in flight as it may have, with the
    /// seconds to wait before it asks again.
    #[error("{message}")]
    Busy {
        message: String,
        retry_after_secs: i64,
    },
    /// A request without a checked credential while all such requests in
    /// flight take what they may, with the seconds to wait before it asks
    /// again.
    #[error("{message}")]
    Unavailable {
        message: String,
        retry_after_secs: i64,
    },
    /// A resend of a request whose original still runs under the same id.
    #[error("the first send of this request still runs. Try again in a moment.")]
    InProgress,
    /// A request id that came before with another request.
    #[error("this request id came before with another request")]
    RequestIdReused,
    /// A request id that is not one.
    #[error(
        "Idempotency-Key has to be {digits} lowercase hex digits in double quotes",
        digits = 2 * REQUEST_ID_BYTES
    )]
    BadRequestId,
    /// A route of an older app that this server no longer takes.
    #[error("{0}")]
    Gone(String),
    /// The current password a change of keys proves is not right.
    #[error("{0}")]
    WrongPassword(String),
    #[error("{0}")]
    Configuration(String),
    /// The message is only logged. Clients get a generic one.
    #[error("{0}")]
    Internal(String),
}

impl AppError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::BadRequest(message.into())
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::Unauthorized(message.into())
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::Forbidden(message.into())
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::Conflict(message.into())
    }

    pub fn missing_artwork(message: impl Into<String>) -> Self {
        Self::MissingArtwork(message.into())
    }

    pub fn storage_full(message: impl Into<String>) -> Self {
        Self::StorageFull(message.into())
    }

    pub fn writer_moved(message: impl Into<String>) -> Self {
        Self::WriterMoved(message.into())
    }

    pub fn too_soon(message: impl Into<String>, retry_after_secs: i64) -> Self {
        Self::TooSoon {
            message: message.into(),
            retry_after_secs,
        }
    }

    pub fn gone(message: impl Into<String>) -> Self {
        Self::Gone(message.into())
    }

    pub fn wrong_password(message: impl Into<String>) -> Self {
        Self::WrongPassword(message.into())
    }

    /// The answer of a request whose connection the server asked to close
    /// to make room for a new one, which never goes out.
    pub fn closing() -> Self {
        Self::TooManyRequests(crate::requests::CLOSING.into())
    }

    /// The answer of a request of an account that has as many in flight as
    /// it may.
    pub fn account_busy() -> Self {
        Self::Busy {
            message: "this account has as many requests running as it may. Try again in a moment."
                .into(),
            retry_after_secs: crate::constants::ACCOUNT_BUSY_RETRY_SECS,
        }
    }

    /// The answer of a request of a device that has as many in flight as
    /// it may.
    pub fn device_busy() -> Self {
        Self::Busy {
            message: "this device has as many requests running as it may. Try again in a moment."
                .into(),
            retry_after_secs: crate::constants::ACCOUNT_BUSY_RETRY_SECS,
        }
    }

    /// The answer of a request without a checked credential while all such
    /// requests in flight take what they may.
    pub fn anonymous_busy() -> Self {
        Self::Unavailable {
            message: "the server is busy. Try again in a moment.".into(),
            retry_after_secs: crate::constants::ANONYMOUS_BUSY_RETRY_SECS,
        }
    }

    pub fn too_many_requests() -> Self {
        Self::TooManyRequests("too many attempts. Try again in a few minutes.".into())
    }

    pub fn configuration(message: impl Into<String>) -> Self {
        Self::Configuration(message.into())
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let retry_after_secs = match &self {
            Self::TooSoon {
                retry_after_secs, ..
            }
            | Self::Busy {
                retry_after_secs, ..
            }
            | Self::Unavailable {
                retry_after_secs, ..
            } => Some(*retry_after_secs),
            Self::InProgress => Some(REPLAY_RETRY_AFTER_SECS),
            _ => None,
        };
        // A resend asks again once the header's wait passed.
        let retry_header = matches!(self, Self::InProgress | Self::Unavailable { .. })
            .then_some(retry_after_secs)
            .flatten();
        let (status, code, message) = match self {
            Self::InProgress => (
                StatusCode::CONFLICT,
                "request_in_progress",
                self.to_string(),
            ),
            Self::RequestIdReused => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "idempotency_key_reused",
                self.to_string(),
            ),
            Self::BadRequestId => (
                StatusCode::BAD_REQUEST,
                "bad_idempotency_key",
                self.to_string(),
            ),
            Self::BadRequest(message) => (StatusCode::BAD_REQUEST, "bad_request", message),
            Self::Unauthorized(message) => (StatusCode::UNAUTHORIZED, "unauthorized", message),
            Self::Forbidden(message) => (StatusCode::FORBIDDEN, "forbidden", message),
            Self::NotFound(message) => (StatusCode::NOT_FOUND, "not_found", message),
            Self::Conflict(message) => (StatusCode::CONFLICT, "conflict", message),
            Self::MissingArtwork(message) => (StatusCode::CONFLICT, "missing_artwork", message),
            Self::StorageFull(message) => (StatusCode::PAYLOAD_TOO_LARGE, "storage_full", message),
            Self::WriterMoved(message) => (StatusCode::CONFLICT, "writer_moved", message),
            Self::TooSoon { message, .. } => (StatusCode::CONFLICT, "too_soon", message),
            Self::TooManyRequests(message) | Self::Busy { message, .. } => {
                (StatusCode::TOO_MANY_REQUESTS, "too_many_requests", message)
            }
            Self::Unavailable { message, .. } => {
                (StatusCode::SERVICE_UNAVAILABLE, "server_busy", message)
            }
            Self::WrongPassword(message) => (StatusCode::FORBIDDEN, "wrong_password", message),
            Self::Gone(message) => (StatusCode::GONE, "gone", message),
            Self::Configuration(detail) | Self::Internal(detail) => {
                tracing::error!(error = %detail, "request failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    "internal server error".to_string(),
                )
            }
        };

        let mut response = (
            status,
            Json(ErrorBody {
                error: ErrorDetails {
                    code,
                    message,
                    retry_after_secs,
                },
            }),
        )
            .into_response();
        if let Some(secs) = retry_header {
            response
                .headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from(secs));
        }
        response
    }
}

impl From<sqlx::Error> for AppError {
    fn from(error: sqlx::Error) -> Self {
        if let sqlx::Error::Database(database_error) = &error
            && database_error.is_unique_violation()
        {
            tracing::warn!(error = %error, "unique constraint violation");
            return Self::conflict("resource already exists");
        }

        Self::internal(format!("database error: {error}"))
    }
}

impl From<sqlx::migrate::MigrateError> for AppError {
    fn from(error: sqlx::migrate::MigrateError) -> Self {
        Self::internal(format!("database migration error: {error}"))
    }
}

impl From<std::io::Error> for AppError {
    fn from(error: std::io::Error) -> Self {
        Self::internal(format!("i/o error: {error}"))
    }
}

impl From<getrandom::Error> for AppError {
    fn from(error: getrandom::Error) -> Self {
        Self::internal(format!("system random source failed: {error}"))
    }
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: ErrorDetails,
}

#[derive(Debug, Serialize)]
struct ErrorDetails {
    code: &'static str,
    message: String,
    /// When a refusal for now lifts, in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_secs: Option<i64>,
}

/// `seconds` in words as whole units of `unit_secs`, such as "1 minute" or
/// "3 minutes", rounded up and at least one, so a wait it names never ends
/// too soon.
pub fn whole_units(seconds: i64, unit_secs: i64, unit: &str) -> String {
    let count = seconds
        .max(1)
        .unsigned_abs()
        .div_ceil(unit_secs.unsigned_abs());
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;

    use super::*;

    #[test]
    fn units_round_up() {
        assert_eq!(whole_units(0, 60, "minute"), "1 minute");
        assert_eq!(whole_units(60, 60, "minute"), "1 minute");
        assert_eq!(whole_units(61, 60, "minute"), "2 minutes");
        assert_eq!(
            whole_units(i64::MAX, 1, "second"),
            format!("{} seconds", i64::MAX)
        );
    }

    async fn body_of(error: AppError) -> (StatusCode, serde_json::Value) {
        let response = error.into_response();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn internal_errors_hide_details() {
        let (status, body) = body_of(AppError::internal("database error: secret detail")).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body["error"]["code"], "internal_error");
        assert_eq!(body["error"]["message"], "internal server error");
    }

    #[tokio::test]
    async fn running_original_says_when() {
        let response = AppError::InProgress.into_response();
        assert_eq!(response.headers()[RETRY_AFTER], "1");
        let (status, body) = body_of(AppError::InProgress).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"]["code"], "request_in_progress");
        assert_eq!(body["error"]["retry_after_secs"], 1);
        let (status, body) = body_of(AppError::RequestIdReused).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["error"]["code"], "idempotency_key_reused");
    }

    #[tokio::test]
    async fn busy_server_says_when() {
        let response = AppError::anonymous_busy().into_response();
        assert_eq!(response.headers()[RETRY_AFTER], "10");
        let (status, body) = body_of(AppError::anonymous_busy()).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"]["code"], "server_busy");
        assert_eq!(body["error"]["retry_after_secs"], 10);
    }

    #[tokio::test]
    async fn client_errors_keep_their_message() {
        let (status, body) =
            body_of(AppError::conflict("a backup upload is already pending")).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"]["code"], "conflict");
        assert_eq!(
            body["error"]["message"],
            "a backup upload is already pending"
        );
    }
}
