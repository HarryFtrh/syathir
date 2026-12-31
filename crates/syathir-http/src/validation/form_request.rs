use std::collections::BTreeMap;

use async_trait::async_trait;
use axum::extract::{Form, FromRequest, Request};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::de::DeserializeOwned;
use serde_json::{json, Map, Value};
use validator::Validate;

use super::{field_errors, ValidationRejection};

/// Trait defining `FormRequest` behavior for form request.
#[async_trait]
pub trait FormRequest: DeserializeOwned + Validate + Send + Sync {
    async fn authorize(&self) -> bool {
        true
    }

    async fn authorize_with_parts(&self, _parts: &axum::http::request::Parts) -> bool {
        self.authorize().await
    }

    /// Optional asynchronous validation hook executed after `authorize_with_parts` and
    /// `validator::Validate` pass — ideal for database checks such as `DbRule::unique_except`
    /// or `DbRule::exists_scoped`.
    async fn validate_async(
        &self,
        _parts: &axum::http::request::Parts,
    ) -> Result<(), BTreeMap<String, Vec<String>>> {
        Ok(())
    }
}

/// `FormReq` type for form request.
#[derive(Debug)]
pub struct FormReq<T>(pub T);

impl<T> std::ops::Deref for FormReq<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for FormReq<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Enumeration of `FormRequestRejection` variants for form request.
#[derive(Debug)]
pub enum FormRequestRejection {
    Forbidden,
    Validation(ValidationRejection),
    #[cfg(feature = "inertia")]
    InertiaRedirect {
        location: String,
        errors: BTreeMap<String, Vec<String>>,
    },
    Other(String),
}

impl IntoResponse for FormRequestRejection {
    fn into_response(self) -> Response {
        match self {
            Self::Forbidden => {
                let body = json!({
                    "type": syathir_core::problem_type_uri("forbidden"),
                    "title": "Forbidden",
                    "status": 403,
                    "detail": "This action is unauthorized.",
                    "success": false,
                    "message": "This action is unauthorized.",
                });
                let mut res = (StatusCode::FORBIDDEN, Json(body)).into_response();
                res.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/problem+json"),
                );
                res
            }
            Self::Validation(v) => v.into_response(),
            #[cfg(feature = "inertia")]
            Self::InertiaRedirect { location, errors } => {
                let inertia = crate::inertia::Inertia {
                    is_inertia: true,
                    method: axum::http::Method::POST,
                    ..Default::default()
                };
                inertia.redirect_with_errors(location, errors)
            }
            Self::Other(message) => {
                let body = json!({
                    "type": syathir_core::problem_type_uri("validation"),
                    "title": "Unprocessable Content",
                    "status": 422,
                    "detail": message,
                    "success": false,
                    "message": message,
                    "errors": {},
                });
                let mut res = (StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response();
                res.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/problem+json"),
                );
                res
            }
        }
    }
}

#[cfg(feature = "inertia")]
fn map_to_btree(map: &Map<String, Value>) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    for (k, v) in map {
        let msgs = match v {
            Value::Array(arr) => arr
                .iter()
                .filter_map(|item| item.as_str().map(String::from))
                .collect(),
            Value::String(s) => vec![s.clone()],
            _ => Vec::new(),
        };
        if !msgs.is_empty() {
            out.insert(k.clone(), msgs);
        }
    }
    out
}

fn btree_to_map(errors: BTreeMap<String, Vec<String>>) -> Map<String, Value> {
    let mut out = Map::new();
    for (k, msgs) in errors {
        out.insert(
            k,
            Value::Array(msgs.into_iter().map(Value::String).collect()),
        );
    }
    out
}

#[cfg(feature = "inertia")]
fn inertia_referer_path(parts: &axum::http::request::Parts) -> Option<String> {
    let is_inertia = parts
        .headers
        .get(&crate::inertia::X_INERTIA)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    if !is_inertia {
        return None;
    }

    let referer = parts
        .headers
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok())?
        .trim();
    if referer.bytes().any(|b| b <= 0x1f || b == 0x7f) {
        return None;
    }
    if referer.starts_with('/') && !referer.starts_with("//") && !referer.starts_with("/\\") {
        return Some(referer.to_string());
    }

    // Extract path+query only when Referer host matches the request Host header (prevents open redirect).
    let req_host = parts
        .headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| !h.is_empty())?;
    let referer_lower = referer.to_ascii_lowercase();
    let after_scheme = if referer_lower.starts_with("https://") {
        &referer[8..]
    } else if referer_lower.starts_with("http://") {
        &referer[7..]
    } else {
        return None;
    };
    let (ref_host, path) = match after_scheme.find('/') {
        Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
        None => (after_scheme, "/"),
    };
    if ref_host.eq_ignore_ascii_case(req_host)
        && !path.starts_with("//")
        && !path.starts_with("/\\")
        && !path.bytes().any(|b| b <= 0x1f || b == 0x7f)
    {
        Some(path.to_string())
    } else {
        None
    }
}

impl<S, T> FromRequest<S> for FormReq<T>
where
    S: Send + Sync,
    T: FormRequest,
{
    type Rejection = FormRequestRejection;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let (parts, body) = req.into_parts();
        let is_form_urlencoded = parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| {
                ct.to_ascii_lowercase()
                    .starts_with("application/x-www-form-urlencoded")
            });

        let rebuilt_req = Request::from_parts(parts.clone(), body);
        let value = if is_form_urlencoded {
            match Form::<T>::from_request(rebuilt_req, state).await {
                Ok(Form(v)) => v,
                Err(e) => {
                    let msg = e.to_string();
                    #[cfg(feature = "inertia")]
                    if let Some(location) = inertia_referer_path(&parts) {
                        let mut errors = BTreeMap::new();
                        errors.insert("_form".to_string(), vec![msg]);
                        return Err(FormRequestRejection::InertiaRedirect { location, errors });
                    }
                    return Err(FormRequestRejection::Other(msg));
                }
            }
        } else {
            match Json::<T>::from_request(rebuilt_req, state).await {
                Ok(Json(v)) => v,
                Err(e) => {
                    let msg = e.to_string();
                    #[cfg(feature = "inertia")]
                    if let Some(location) = inertia_referer_path(&parts) {
                        let mut errors = BTreeMap::new();
                        errors.insert("_form".to_string(), vec![msg]);
                        return Err(FormRequestRejection::InertiaRedirect { location, errors });
                    }
                    return Err(FormRequestRejection::Other(msg));
                }
            }
        };

        if !value.authorize_with_parts(&parts).await {
            return Err(FormRequestRejection::Forbidden);
        }

        if let Err(errs) = value.validate() {
            let errors_map = field_errors(errs);
            #[cfg(feature = "inertia")]
            if let Some(location) = inertia_referer_path(&parts) {
                return Err(FormRequestRejection::InertiaRedirect {
                    location,
                    errors: map_to_btree(&errors_map),
                });
            }
            return Err(FormRequestRejection::Validation(ValidationRejection {
                message: "The given data was invalid.".into(),
                errors: errors_map,
            }));
        }

        if let Err(async_errors) = value.validate_async(&parts).await {
            if !async_errors.is_empty() {
                #[cfg(feature = "inertia")]
                if let Some(location) = inertia_referer_path(&parts) {
                    return Err(FormRequestRejection::InertiaRedirect {
                        location,
                        errors: async_errors,
                    });
                }
                return Err(FormRequestRejection::Validation(ValidationRejection {
                    message: "The given data was invalid.".into(),
                    errors: btree_to_map(async_errors),
                }));
            }
        }

        Ok(Self(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use serde::Deserialize;

    #[derive(Debug, Deserialize, Validate)]
    struct CreateUserReq {
        #[validate(length(min = 3, message = "Name too short"))]
        name: String,
    }

    #[async_trait]
    impl FormRequest for CreateUserReq {
        async fn validate_async(
            &self,
            _parts: &axum::http::request::Parts,
        ) -> Result<(), BTreeMap<String, Vec<String>>> {
            if self.name.eq_ignore_ascii_case("taken") {
                let mut errs = BTreeMap::new();
                errs.insert("name".into(), vec!["Name is already taken".into()]);
                return Err(errs);
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn form_req_accepts_urlencoded_and_runs_validate_async() {
        let req = Request::builder()
            .method("POST")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("name=Alice"))
            .unwrap();
        let extracted = FormReq::<CreateUserReq>::from_request(req, &())
            .await
            .expect("valid urlencoded form");
        assert_eq!(extracted.name, "Alice");

        let dup_req = Request::builder()
            .method("POST")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"name":"taken"}"#))
            .unwrap();
        let err = FormReq::<CreateUserReq>::from_request(dup_req, &())
            .await
            .unwrap_err();
        let resp = err.into_response();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[cfg(feature = "inertia")]
    #[tokio::test]
    async fn form_req_redirects_303_with_signed_flash_errors_for_inertia() {
        let req = Request::builder()
            .method("POST")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "app.example.com")
            .header(header::REFERER, "https://app.example.com/users/create")
            .header("x-inertia", "true")
            .body(Body::from(r#"{"name":"ab"}"#))
            .unwrap();
        let err = FormReq::<CreateUserReq>::from_request(req, &())
            .await
            .unwrap_err();
        let resp = err.into_response();
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            resp.headers().get(header::LOCATION).unwrap(),
            "/users/create"
        );
        let set_cookie = resp
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(set_cookie.starts_with("syathir_flash="));
    }
}
