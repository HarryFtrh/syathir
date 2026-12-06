//! Form request — authorize then validate.

#![forbid(unsafe_code)]

mod form_request;
pub mod password;

pub use form_request::{FormReq, FormRequest, FormRequestRejection};
pub use password::Password;
pub use validator;
pub use validator::{Validate, ValidationError, ValidationErrors};

use axum::extract::{Form, FromRequest, FromRequestParts, Query, Request};
use axum::http::request::Parts;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::de::DeserializeOwned;
use serde_json::{json, Map, Value};

/// Extractor that deserializes JSON and runs `Validate` (no authorize step).
#[derive(Debug, Clone, Copy, Default)]
pub struct Validated<T>(pub T);

/// Explicit JSON body extractor that deserializes JSON and runs `Validate`.
/// Supports direct tuple-struct destructuring: `ValidatedJson(payload): ValidatedJson<MyDto>`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidatedJson<T>(pub T);

impl<T> From<Validated<T>> for ValidatedJson<T> {
    fn from(v: Validated<T>) -> Self {
        Self(v.0)
    }
}

impl<T> From<ValidatedJson<T>> for Validated<T> {
    fn from(v: ValidatedJson<T>) -> Self {
        Self(v.0)
    }
}

impl<T> std::ops::Deref for ValidatedJson<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for ValidatedJson<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T> std::ops::Deref for Validated<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for Validated<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Extractor that deserializes URL query parameters and runs `Validate`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidatedQuery<T>(pub T);

impl<T> std::ops::Deref for ValidatedQuery<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for ValidatedQuery<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<S, T> FromRequestParts<S> for ValidatedQuery<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate,
{
    type Rejection = ValidationRejection;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Query(value) = Query::<T>::from_request_parts(parts, state)
            .await
            .map_err(|e| ValidationRejection::message_only(e.to_string()))?;
        value.validate().map_err(ValidationRejection::from_errors)?;
        Ok(ValidatedQuery(value))
    }
}

/// Extractor that deserializes URL-encoded form submissions (`application/x-www-form-urlencoded`) and runs `Validate`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidatedForm<T>(pub T);

impl<T> std::ops::Deref for ValidatedForm<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for ValidatedForm<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<S, T> FromRequest<S> for ValidatedForm<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate,
{
    type Rejection = ValidationRejection;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Form(value) = Form::<T>::from_request(req, state)
            .await
            .map_err(|e| ValidationRejection::message_only(e.to_string()))?;
        value.validate().map_err(ValidationRejection::from_errors)?;
        Ok(ValidatedForm(value))
    }
}

/// Extractor that deserializes URL path parameters and runs `Validate`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidatedPath<T>(pub T);

impl<T> std::ops::Deref for ValidatedPath<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for ValidatedPath<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<S, T> FromRequestParts<S> for ValidatedPath<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate + Send,
{
    type Rejection = ValidationRejection;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let axum::extract::Path(value) = axum::extract::Path::<T>::from_request_parts(parts, state)
            .await
            .map_err(|e| ValidationRejection::message_only(e.to_string()))?;
        value.validate().map_err(ValidationRejection::from_errors)?;
        Ok(ValidatedPath(value))
    }
}

#[derive(Debug)]
pub struct ValidationRejection {
    pub message: String,
    pub errors: Map<String, Value>,
}

impl ValidationRejection {
    pub fn from_errors(errs: ValidationErrors) -> Self {
        Self {
            message: "The given data was invalid.".into(),
            errors: field_errors(errs),
        }
    }

    pub fn message_only(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            errors: Map::new(),
        }
    }
}

impl IntoResponse for ValidationRejection {
    fn into_response(self) -> Response {
        let mut invalid_params = Vec::new();
        for (field, msgs) in &self.errors {
            if let Some(arr) = msgs.as_array() {
                for m in arr {
                    if let Some(s) = m.as_str() {
                        invalid_params.push(json!({
                            "name": field,
                            "reason": s,
                        }));
                    }
                }
            }
        }

        let body = json!({
            "type": "https://syathir.dev/errors/validation",
            "title": "Unprocessable Content",
            "status": 422,
            "detail": self.message,
            "invalid_params": invalid_params,
            // Dual-emit backward-compatible fields
            "success": false,
            "message": self.message,
            "errors": self.errors,
        });

        let mut res = (StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        res
    }
}

impl<S, T> FromRequest<S> for Validated<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate,
{
    type Rejection = ValidationRejection;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = Json::<T>::from_request(req, state)
            .await
            .map_err(|e| ValidationRejection::message_only(e.to_string()))?;
        value.validate().map_err(ValidationRejection::from_errors)?;
        Ok(Validated(value))
    }
}

impl<S, T> FromRequest<S> for ValidatedJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate,
{
    type Rejection = ValidationRejection;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Validated(value) = Validated::<T>::from_request(req, state).await?;
        Ok(ValidatedJson(value))
    }
}

fn collect_validation_errors(
    errs: &ValidationErrors,
    prefix: &str,
    out: &mut std::collections::HashMap<String, Vec<String>>,
) {
    for (field, kind) in errs.errors() {
        let full_key = if prefix.is_empty() {
            field.to_string()
        } else {
            format!("{prefix}.{field}")
        };
        match kind {
            validator::ValidationErrorsKind::Field(field_errs) => {
                let messages = out.entry(full_key).or_default();
                for e in field_errs {
                    messages.push(
                        e.message
                            .as_ref()
                            .map(|m| m.to_string())
                            .unwrap_or_else(|| e.code.to_string()),
                    );
                }
            }
            validator::ValidationErrorsKind::Struct(nested) => {
                collect_validation_errors(nested, &full_key, out);
            }
            validator::ValidationErrorsKind::List(list_map) => {
                let mut indices: Vec<_> = list_map.keys().copied().collect();
                indices.sort_unstable();
                for idx in indices {
                    if let Some(nested) = list_map.get(&idx) {
                        let indexed_prefix = format!("{full_key}.{idx}");
                        collect_validation_errors(nested, &indexed_prefix, out);
                    }
                }
            }
        }
    }
}

/// Field-keyed `{ "field": ["message", ...] }` map from `validator` errors (including nested structs and lists).
pub fn field_errors(errs: ValidationErrors) -> Map<String, Value> {
    let mut raw = std::collections::HashMap::new();
    collect_validation_errors(&errs, "", &mut raw);
    let mut out = Map::new();
    for (field, messages) in raw {
        out.insert(
            field,
            Value::Array(messages.into_iter().map(Value::String).collect()),
        );
    }
    out
}

/// Fluent imperative validator for dynamic, cross-field, and async DB checks
/// (e.g. uniqueness / existence), producing a standard HTTP 422 [`ValidationRejection`].
///
/// # Example
/// ```ignore
/// let mut v = ValidationBag::new();
/// v.require_non_empty("name", &req.name);
/// v.min_len("password", &req.password, 8);
/// v.check("email", is_unique, "The email has already been taken.");
/// v.finish()?;
/// ```
#[derive(Debug, Default, Clone)]
pub struct ValidationBag {
    errors: std::collections::BTreeMap<String, Vec<String>>,
}

impl ValidationBag {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record an error message for `field`.
    pub fn add(&mut self, field: impl Into<String>, message: impl Into<String>) -> &mut Self {
        self.errors
            .entry(field.into())
            .or_default()
            .push(message.into());
        self
    }

    /// Record `message` on `field` when `condition` is `false`.
    pub fn check(
        &mut self,
        field: impl Into<String>,
        condition: bool,
        message: impl Into<String>,
    ) -> &mut Self {
        if !condition {
            self.add(field, message);
        }
        self
    }

    /// Require `value.trim()` to be non-empty.
    pub fn require_non_empty(&mut self, field: impl Into<String>, value: &str) -> &mut Self {
        let field = field.into();
        if value.trim().is_empty() {
            let msg = format!("The {field} field is required.");
            self.add(field, msg);
        }
        self
    }

    /// Require `value.chars().count() >= min`.
    pub fn min_len(&mut self, field: impl Into<String>, value: &str, min: usize) -> &mut Self {
        let field = field.into();
        if value.chars().count() < min {
            let msg = format!("The {field} must be at least {min} characters.");
            self.add(field, msg);
        }
        self
    }

    /// Require `value.chars().count() <= max`.
    pub fn max_len(&mut self, field: impl Into<String>, value: &str, max: usize) -> &mut Self {
        let field = field.into();
        if value.chars().count() > max {
            let msg = format!("The {field} may not be greater than {max} characters.");
            self.add(field, msg);
        }
        self
    }

    /// Returns `true` if no validation errors have been recorded.
    pub fn is_empty(&self) -> bool {
        self.errors.is_empty()
    }

    /// Finalize validation: returns `Ok(())` if clean, or `Err(ValidationRejection)` (HTTP 422).
    pub fn finish(self) -> Result<(), ValidationRejection> {
        if self.errors.is_empty() {
            return Ok(());
        }
        let mut map = Map::new();
        for (field, msgs) in self.errors {
            map.insert(field, Value::Array(msgs.into_iter().map(Value::String).collect()));
        }
        Err(ValidationRejection {
            message: "The given data was invalid.".into(),
            errors: map,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn validation_bag_collects_per_field_errors() {
        let mut ok_bag = ValidationBag::new();
        ok_bag.require_non_empty("name", "Harry");
        ok_bag.min_len("password", "supersecret", 8);
        ok_bag.check("email", true, "taken");
        assert!(ok_bag.is_empty());
        assert!(ok_bag.finish().is_ok());

        let mut bad_bag = ValidationBag::new();
        bad_bag.require_non_empty("name", "   ");
        bad_bag.min_len("password", "123", 8);
        bad_bag.check("email", false, "The email has already been taken.");
        let err = bad_bag.finish().unwrap_err();
        assert!(err.errors.contains_key("name"));
        assert!(err.errors.contains_key("password"));
        assert!(err.errors.contains_key("email"));
        assert_eq!(err.into_response().status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    use super::*;
    use axum::body::Body;
    use axum::http::header::CONTENT_TYPE;
    use axum::http::Request;
    use serde::Deserialize;

    #[derive(Deserialize, Validate, Debug)]
    struct SearchQuery {
        #[validate(length(min = 3))]
        q: String,
        page: Option<u32>,
    }

    #[derive(Deserialize, Validate, Debug)]
    struct LoginForm {
        #[validate(email)]
        email: String,
        #[validate(length(min = 6))]
        password: String,
    }

    #[tokio::test]
    async fn test_validated_query_success_and_failure() {
        // 1. Success query
        let req = Request::builder()
            .uri("/search?q=laptop&page=2")
            .body(Body::empty())
            .unwrap();
        let (mut parts, _) = req.into_parts();
        let res = ValidatedQuery::<SearchQuery>::from_request_parts(&mut parts, &()).await;
        assert!(res.is_ok());
        let validated = res.unwrap();
        assert_eq!(validated.q, "laptop");
        assert_eq!(validated.page, Some(2));

        // 2. Query fails validation (q length < 3)
        let req = Request::builder()
            .uri("/search?q=ab")
            .body(Body::empty())
            .unwrap();
        let (mut parts, _) = req.into_parts();
        let res = ValidatedQuery::<SearchQuery>::from_request_parts(&mut parts, &()).await;
        assert!(res.is_err());
        let rejection = res.err().unwrap();
        assert!(rejection.errors.contains_key("q"));
    }

    #[tokio::test]
    async fn test_validated_form_success_and_failure() {
        // 1. Success form
        let body = "email=admin%40example.com&password=secret123";
        let req = Request::builder()
            .method("POST")
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap();
        let res = ValidatedForm::<LoginForm>::from_request(req, &()).await;
        assert!(res.is_ok());
        let form = res.unwrap();
        assert_eq!(form.email, "admin@example.com");
        assert_eq!(form.password, "secret123");

        // 2. Invalid email format
        let body_err = "email=not-an-email&password=secret123";
        let req_err = Request::builder()
            .method("POST")
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body_err))
            .unwrap();
        let res_err = ValidatedForm::<LoginForm>::from_request(req_err, &()).await;
        assert!(res_err.is_err());
        let rej = res_err.err().unwrap();
        assert!(rej.errors.contains_key("email"));
    }

    #[derive(Deserialize, Validate, Debug)]
    struct AdminActionRequest {
        #[validate(length(min = 3))]
        target: String,
    }

    #[derive(Clone)]
    struct RoleExt(&'static str);

    #[async_trait::async_trait]
    impl FormRequest for AdminActionRequest {
        async fn authorize_with_parts(&self, parts: &axum::http::request::Parts) -> bool {
            parts
                .extensions
                .get::<RoleExt>()
                .is_some_and(|r| r.0 == "admin")
        }
    }

    #[tokio::test]
    async fn test_form_request_authorize_with_parts_inspects_extensions() {
        let mut req_forbidden = Request::builder()
            .method("POST")
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"target":"system"}"#))
            .unwrap();
        req_forbidden.extensions_mut().insert(RoleExt("guest"));
        let res_forbidden = FormReq::<AdminActionRequest>::from_request(req_forbidden, &()).await;
        assert!(matches!(res_forbidden, Err(FormRequestRejection::Forbidden)));

        let mut req_allowed = Request::builder()
            .method("POST")
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"target":"system"}"#))
            .unwrap();
        req_allowed.extensions_mut().insert(RoleExt("admin"));
        let res_allowed = FormReq::<AdminActionRequest>::from_request(req_allowed, &()).await;
        assert!(res_allowed.is_ok());
        assert_eq!(res_allowed.unwrap().target, "system");
    }

    #[derive(Deserialize, Validate, Debug)]
    struct NestedItem {
        #[validate(length(min = 2))]
        sku: String,
    }

    #[derive(Deserialize, Validate, Debug)]
    struct OrderPayload {
        #[validate(nested)]
        primary: NestedItem,
        #[validate(nested)]
        items: Vec<NestedItem>,
    }

    #[test]
    fn test_nested_struct_and_list_field_errors() {
        let payload = OrderPayload {
            primary: NestedItem { sku: "a".into() },
            items: vec![
                NestedItem { sku: "ok".into() },
                NestedItem { sku: "x".into() },
            ],
        };
        let errs = payload.validate().unwrap_err();
        let map = field_errors(errs);
        assert!(map.contains_key("primary.sku"));
        assert!(map.contains_key("items.1.sku"));
        assert!(!map.contains_key("items.0.sku"));
    }

    #[derive(Deserialize, Validate, Debug)]
    struct ProductPath {
        #[validate(range(min = 1, max = 9999))]
        id: u64,
    }

    #[tokio::test]
    async fn test_validated_path_extraction() {
        use tower::ServiceExt;
        let app = axum::Router::new().route(
            "/products/{id}",
            axum::routing::get(|ValidatedPath(path): ValidatedPath<ProductPath>| async move {
                axum::Json(json!({ "id": path.id }))
            }),
        );

        let req = Request::builder()
            .uri("/products/42")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        let req_invalid = Request::builder()
            .uri("/products/0")
            .body(Body::empty())
            .unwrap();
        let res_invalid = app.oneshot(req_invalid).await.unwrap();
        assert_eq!(res_invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
}
