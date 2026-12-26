//! Structured API error types mapped cleanly to HTTP status codes without leaking internals.

use crate::wire::WIRE_SCHEMA_VERSION;
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use imperium_core::CoreError;
use imperium_engine::EngineError;
use imperium_net::NetError;
use serde::Serialize;
use thiserror::Error;

/// Structured JSON error envelope returned for failed REST requests.
#[derive(Debug, Serialize)]
pub struct ErrorEnvelope {
    /// Wire schema version (`1`).
    pub v: u32,
    /// Structured error body.
    pub error: ErrorBody,
}

/// Error code and safe user-facing message.
#[derive(Debug, Serialize)]
pub struct ErrorBody {
    /// Stable machine-readable error code.
    pub code: &'static str,
    /// Human-readable message safe to return to clients.
    pub message: String,
}

/// Unified API error type.
#[derive(Debug, Error)]
pub enum ApiError {
    /// Invalid request syntax, field, or query parameter.
    #[error("{0}")]
    BadRequest(String),
    /// Missing, invalid, expired, or explicitly forbidden auth credential.
    #[error("{0}")]
    Unauthorized(String),
    /// Operation disallowed for the caller's role or auth mode.
    #[error("{0}")]
    Forbidden(String),
    /// Resource not found (also used for cross-owner session lookups to avoid enumeration).
    #[error("{0}")]
    NotFound(String),
    /// State conflict (e.g., replacing draft topology while simulation is running).
    #[error("{0}")]
    Conflict(String),
    /// Request body exceeds configured byte cap.
    #[error("{0}")]
    PayloadTooLarge(String),
    /// Resource limit reached or bounded inbox full.
    #[error("{0}")]
    TooManyRequests(String),
    /// Storage or unexpected internal error (details logged, sanitized message returned).
    #[error("{0}")]
    Internal(String),
}

impl ApiError {
    /// Return `(StatusCode, stable_code, client_message)`.
    pub fn into_parts(self) -> (StatusCode, &'static str, String) {
        match self {
            Self::BadRequest(msg) => (StatusCode::BAD_REQUEST, "bad_request", msg),
            Self::Unauthorized(msg) => (StatusCode::UNAUTHORIZED, "unauthorized", msg),
            Self::Forbidden(msg) => (StatusCode::FORBIDDEN, "forbidden", msg),
            Self::NotFound(msg) => (StatusCode::NOT_FOUND, "not_found", msg),
            Self::Conflict(msg) => (StatusCode::CONFLICT, "conflict", msg),
            Self::PayloadTooLarge(msg) => (StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large", msg),
            Self::TooManyRequests(msg) => (StatusCode::TOO_MANY_REQUESTS, "limit_exceeded", msg),
            Self::Internal(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "internal server error".to_string(),
            ),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if let Self::Internal(ref detail) = self {
            tracing::error!(error = %detail, "internal API error");
        }
        let (status, code, message) = self.into_parts();
        let body = ErrorEnvelope {
            v: WIRE_SCHEMA_VERSION,
            error: ErrorBody { code, message },
        };
        (status, Json(body)).into_response()
    }
}

impl From<CoreError> for ApiError {
    fn from(err: CoreError) -> Self {
        Self::BadRequest(err.to_string())
    }
}

impl From<EngineError> for ApiError {
    fn from(err: EngineError) -> Self {
        Self::BadRequest(err.to_string())
    }
}

impl From<NetError> for ApiError {
    fn from(err: NetError) -> Self {
        Self::BadRequest(err.to_string())
    }
}
