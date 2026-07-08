use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;

#[derive(Debug)]
pub(crate) enum AppError {
    BadRequest(String),
    Conflict(String),
    Internal(String),
    Io(std::io::Error),
    NotFound(String),
    PayloadTooLarge(String),
    Upstream(String),
}

impl AppError {
    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self::BadRequest(message.into())
    }

    pub(crate) fn conflict(message: impl Into<String>) -> Self {
        Self::Conflict(message.into())
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }

    pub(crate) fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }

    pub(crate) fn payload_too_large(message: impl Into<String>) -> Self {
        Self::PayloadTooLarge(message.into())
    }

    pub(crate) fn upstream(message: impl Into<String>) -> Self {
        Self::Upstream(message.into())
    }
}

impl From<std::io::Error> for AppError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadRequest(error)
            | Self::Conflict(error)
            | Self::Internal(error)
            | Self::NotFound(error)
            | Self::PayloadTooLarge(error)
            | Self::Upstream(error) => formatter.write_str(error),
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, error) = match self {
            Self::BadRequest(error) => (StatusCode::BAD_REQUEST, error),
            Self::Conflict(error) => (StatusCode::CONFLICT, error),
            Self::Internal(error) => {
                tracing::error!(%error, "internal server error");
                (StatusCode::INTERNAL_SERVER_ERROR, error)
            }
            Self::Io(error) => {
                tracing::error!(%error, "i/o error");
                (StatusCode::INTERNAL_SERVER_ERROR, "i/o error".to_string())
            }
            Self::NotFound(error) => (StatusCode::NOT_FOUND, error),
            Self::PayloadTooLarge(error) => (StatusCode::PAYLOAD_TOO_LARGE, error),
            Self::Upstream(error) => (StatusCode::BAD_GATEWAY, error),
        };

        (status, Json(ErrorBody { error })).into_response()
    }
}
