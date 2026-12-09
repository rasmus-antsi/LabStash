use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use sqlx::error::ErrorKind;

/// The body of every error response.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ErrorBody {
    /// What went wrong, and for 422 usually how to fix it.
    pub error: String,
}

/// The one error type handlers return. Responds with `{"error": "..."}`.
#[derive(Debug)]
pub enum AppError {
    /// No key, or the key is unknown, revoked, expired, or its actor is disabled.
    Unauthorized,
    /// Known caller, but the role or key scopes don't allow this.
    Forbidden,
    /// The resource named in the URL path doesn't exist.
    NotFound,
    /// A unique rule was broken (duplicate code, label, ...).
    Conflict(String),
    /// The request is well-formed but refers to something missing or breaks a rule.
    Unprocessable(String),
    /// axum refused the request before a handler ran (bad JSON, bad path or query,
    /// unknown route). Keeps axum's status and message.
    Rejected(StatusCode, String),
    /// Anything unexpected. Details are logged, not sent to the client.
    Internal(String),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            AppError::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized".to_string()),
            AppError::Forbidden => (StatusCode::FORBIDDEN, "forbidden".to_string()),
            AppError::NotFound => (StatusCode::NOT_FOUND, "not found".to_string()),
            AppError::Conflict(m) => (StatusCode::CONFLICT, m),
            AppError::Unprocessable(m) => (StatusCode::UNPROCESSABLE_ENTITY, m),
            AppError::Rejected(status, m) => (status, m),
            AppError::Internal(m) => {
                tracing::error!("internal error: {m}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal error".to_string(),
                )
            }
        };
        (status, Json(ErrorBody { error: message })).into_response()
    }
}

/// Lets `?` turn database errors into the right status. Constraint failures
/// are the client's fault; everything else is ours.
impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &err {
            match db.kind() {
                ErrorKind::UniqueViolation => return AppError::Conflict(db.message().to_string()),
                // SQLite doesn't say which reference failed.
                ErrorKind::ForeignKeyViolation => {
                    return AppError::Unprocessable("referenced record does not exist".to_string());
                }
                ErrorKind::CheckViolation | ErrorKind::NotNullViolation => {
                    return AppError::Unprocessable(db.message().to_string());
                }
                _ => {}
            }
        }
        AppError::Internal(err.to_string())
    }
}
