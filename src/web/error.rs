//! Errors as the API reports them: a status and `{"detail": "<message for the user>"}`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

#[derive(Debug)]
pub struct Error {
    pub status: StatusCode,
    pub detail: String,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(status: StatusCode, detail: impl Into<String>) -> Error {
        Error { status, detail: detail.into() }
    }

    pub fn bad_request(detail: impl Into<String>) -> Error {
        Error::new(StatusCode::BAD_REQUEST, detail)
    }

    pub fn not_found(detail: impl Into<String>) -> Error {
        Error::new(StatusCode::NOT_FOUND, detail)
    }

    pub fn conflict(detail: impl Into<String>) -> Error {
        Error::new(StatusCode::CONFLICT, detail)
    }

    pub fn too_large(detail: impl Into<String>) -> Error {
        Error::new(StatusCode::PAYLOAD_TOO_LARGE, detail)
    }
}

/// A failure of ours, usually the disk. The user gets a hint, the log the reason.
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Error {
        log::error!("Request failed: {error}");
        Error::new(StatusCode::INTERNAL_SERVER_ERROR, "The server could not read or write its data folder.")
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"detail": self.detail}))).into_response()
    }
}
