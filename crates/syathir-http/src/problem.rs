use axum::http::header::CONTENT_TYPE;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

pub const PROBLEM_JSON_MIME: &str = "application/problem+json";

/// `InvalidParam` type for problem.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InvalidParam {
    pub name: String,
    pub reason: String,
}

impl InvalidParam {
    pub fn new(name: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            reason: reason.into(),
        }
    }
}

/// `ProblemDetails` type for problem.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProblemDetails {
    #[serde(rename = "type")]
    pub r#type: String,

    pub title: String,

    pub status: u16,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,

    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub invalid_params: Vec<InvalidParam>,

    #[serde(flatten, skip_serializing_if = "serde_json::Map::is_empty", default)]
    pub extensions: serde_json::Map<String, serde_json::Value>,
}

impl ProblemDetails {
    pub fn new(status: StatusCode, title: impl Into<String>) -> Self {
        Self {
            r#type: "about:blank".to_string(),
            title: title.into(),
            status: status.as_u16(),
            detail: None,
            instance: None,
            invalid_params: Vec::new(),
            extensions: serde_json::Map::new(),
        }
    }

    pub fn r#type(mut self, uri: impl Into<String>) -> Self {
        self.r#type = uri.into();
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn instance(mut self, instance: impl Into<String>) -> Self {
        self.instance = Some(instance.into());
        self
    }

    pub fn invalid_param(mut self, name: impl Into<String>, reason: impl Into<String>) -> Self {
        self.invalid_params.push(InvalidParam::new(name, reason));
        self
    }

    pub fn with_invalid_param(self, name: impl Into<String>, reason: impl Into<String>) -> Self {
        self.invalid_param(name, reason)
    }

    pub fn extension(
        mut self,
        key: impl Into<String>,
        value: impl Into<serde_json::Value>,
    ) -> Self {
        self.extensions.insert(key.into(), value.into());
        self
    }

    /// Attach uniform `success: false` and `message` fields matching [`crate::ApiError`]
    /// so HTTP middleware responses share the same client-facing envelope.
    pub fn with_api_envelope(mut self) -> Self {
        if !self.extensions.contains_key("success") {
            self.extensions
                .insert("success".to_string(), serde_json::Value::Bool(false));
        }
        if !self.extensions.contains_key("message") {
            let msg = self.detail.clone().unwrap_or_else(|| self.title.clone());
            self.extensions
                .insert("message".to_string(), serde_json::Value::String(msg));
        }
        self
    }

    pub fn bad_request(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "Bad Request").detail(detail)
    }

    pub fn unauthorized(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "Unauthorized").detail(detail)
    }

    pub fn forbidden(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "Forbidden").detail(detail)
    }

    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "Resource Not Found").detail(detail)
    }

    pub fn method_not_allowed(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed").detail(detail)
    }

    pub fn conflict(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "Conflict").detail(detail)
    }

    pub fn unprocessable_entity(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "Unprocessable Entity").detail(detail)
    }

    pub fn too_many_requests(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, "Too Many Requests").detail(detail)
    }

    pub fn internal_server_error(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error").detail(detail)
    }

    /// Map a raw PostgreSQL/MySQL/SQLite database error string into a clean RFC 9457 ProblemDetails
    /// (409 Conflict for unique violations, 400 for FK violations, 422 for CHECK / NOT NULL).
    pub fn from_db_error(context: &str, raw_error: &str) -> Self {
        Self::from_db_error_inner(context, raw_error, syathir_core::is_production_like())
    }

    fn from_db_error_inner(context: &str, raw_error: &str, is_prod: bool) -> Self {
        let lower = raw_error.to_ascii_lowercase();
        let constraint = extract_quoted_constraint(raw_error);

        let mut problem = if lower.contains("23505")
            || lower.contains("1062")
            || lower.contains("unique constraint")
            || lower.contains("duplicate entry")
            || lower.contains("duplicate key")
        {
            Self::conflict(format!("{context}: duplicate record already exists"))
                .r#type(syathir_core::problem_type_uri("db-unique-violation"))
        } else if lower.contains("23503")
            || lower.contains("1451")
            || lower.contains("1452")
            || lower.contains("foreign key constraint")
        {
            Self::bad_request(format!(
                "{context}: invalid data reference or record is still in use"
            ))
            .r#type(syathir_core::problem_type_uri("db-foreign-key-violation"))
        } else if lower.contains("23514")
            || lower.contains("3819")
            || lower.contains("check constraint")
        {
            Self::unprocessable_entity(format!(
                "{context}: input value violates database check constraint"
            ))
            .r#type(syathir_core::problem_type_uri("db-check-violation"))
        } else if lower.contains("23502")
            || lower.contains("1048")
            || lower.contains("not-null constraint")
            || lower.contains("not null constraint")
            || lower.contains("cannot be null")
        {
            Self::unprocessable_entity(format!("{context}: required field must not be null"))
                .r#type(syathir_core::problem_type_uri("db-not-null-violation"))
        } else if is_prod {
            tracing::error!(context, error = %raw_error, "Database error sanitized in response");
            Self::bad_request(format!("{context}: database operation failed"))
        } else {
            Self::bad_request(format!("{context}: {raw_error}"))
        };

        if !is_prod {
            if let Some(c) = constraint {
                problem = problem.extension("constraint", c);
            }
        }
        problem
    }
}

fn extract_quoted_constraint(raw: &str) -> Option<String> {
    let marker = "constraint \"";
    let start = raw.find(marker)? + marker.len();
    let rest = &raw[start..];
    let end = rest.find('"')?;
    let name = &rest[..end];
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

impl IntoResponse for ProblemDetails {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let body = serde_json::to_string(&self).unwrap_or_else(|_| {
            r#"{"type":"about:blank","title":"Internal Server Error","status":500}"#.to_string()
        });

        Response::builder()
            .status(status)
            .header(CONTENT_TYPE, PROBLEM_JSON_MIME)
            .body(axum::body::Body::from(body))
            .unwrap_or_else(|_| status.into_response())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rfc9457_serialization_and_structure() {
        let problem = ProblemDetails::unprocessable_entity("Validation failed for input payload")
            .r#type("https://syathir.dev/problems/validation-failed")
            .instance("/api/v1/users")
            .invalid_param("email", "Must be a valid email format")
            .invalid_param("age", "Must be greater than 18")
            .extension("trace_code", "VAL-9921");

        let json_str = serde_json::to_string(&problem).unwrap();
        let val: serde_json::Value = serde_json::from_str(&json_str).unwrap();

        assert_eq!(
            val["type"],
            "https://syathir.dev/problems/validation-failed"
        );
        assert_eq!(val["title"], "Unprocessable Entity");
        assert_eq!(val["status"], 422);
        assert_eq!(val["detail"], "Validation failed for input payload");
        assert_eq!(val["instance"], "/api/v1/users");
        assert_eq!(val["trace_code"], "VAL-9921");

        let params = val["invalid_params"].as_array().unwrap();
        assert_eq!(params.len(), 2);
        assert_eq!(params[0]["name"], "email");
        assert_eq!(params[0]["reason"], "Must be a valid email format");
    }

    #[test]
    fn test_rfc9457_into_response() {
        let problem = ProblemDetails::not_found("User 42 does not exist");
        let res = problem.into_response();

        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            res.headers().get(CONTENT_TYPE).unwrap(),
            "application/problem+json"
        );
    }

    #[test]
    fn test_from_db_error_sqlite_and_mysql() {
        let sqlite_null =
            ProblemDetails::from_db_error("create_item", "UNIQUE constraint failed: items.sku");
        assert_eq!(sqlite_null.status, 409);
        assert!(sqlite_null
            .detail
            .as_deref()
            .unwrap()
            .contains("duplicate record"));

        let mysql_fk = ProblemDetails::from_db_error(
            "delete_user",
            "Cannot delete or update a parent row: a foreign key constraint fails (1451)",
        );
        assert_eq!(mysql_fk.status, 400);
        assert!(mysql_fk.r#type.contains("db-foreign-key-violation"));
    }

    #[test]
    fn test_from_db_error_omits_constraint_in_production_like_mode() {
        let raw = r#"duplicate key value violates unique constraint "users_email_key" (23505)"#;

        let prod_problem = ProblemDetails::from_db_error_inner("create_user", raw, true);
        assert_eq!(prod_problem.status, 409);
        assert!(!prod_problem.extensions.contains_key("constraint"));

        let dev_problem = ProblemDetails::from_db_error_inner("create_user", raw, false);
        assert_eq!(dev_problem.status, 409);
        assert_eq!(
            dev_problem
                .extensions
                .get("constraint")
                .and_then(|v| v.as_str()),
            Some("users_email_key")
        );
    }
}
