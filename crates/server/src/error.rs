use axum::{Json, http::StatusCode, response::{IntoResponse, Response}};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("{0}")]
    BadRequest(String),
    #[error("Cần đăng nhập")]
    Unauthorized,
    #[error("{0}")]
    Forbidden(String),
    #[error("Không tìm thấy {0}")]
    NotFound(&'static str),
    #[error("{0}")]
    Conflict(String),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

pub type ApiResult<T> = Result<T, ApiError>;

pub fn bad(m: impl Into<String>) -> ApiError {
    ApiError::BadRequest(m.into())
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        if let sqlx::Error::Database(d) = &e {
            match d.constraint() {
                Some("one_open_operation") => return ApiError::Conflict("Đang có thao tác khác chạy trên instance này, thử lại sau".into()),
                Some("instances_name") => return ApiError::Conflict("Project đã có instance trùng tên".into()),
                _ if d.is_unique_violation() => return ApiError::Conflict("Bản ghi đã tồn tại".into()),
                _ if d.is_foreign_key_violation() => return ApiError::Conflict("Bản ghi đang được dùng hoặc tham chiếu không tồn tại".into()),
                _ if d.is_check_violation() => return ApiError::BadRequest("Giá trị ngoài khoảng cho phép".into()),
                _ => {}
            }
        }
        ApiError::Internal(e.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code) = match &self {
            Self::BadRequest(_) => (StatusCode::BAD_REQUEST, "bad_request"),
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
            Self::Forbidden(_) => (StatusCode::FORBIDDEN, "forbidden"),
            Self::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
            Self::Conflict(_) => (StatusCode::CONFLICT, "conflict"),
            Self::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        };
        let message = if let Self::Internal(e) = &self {
            tracing::error!(error = format!("{e:#}"), "lỗi nội bộ");
            "Lỗi hệ thống, vui lòng thử lại".to_string()
        } else {
            self.to_string()
        };
        (status, Json(json!({"error": code, "message": message}))).into_response()
    }
}
