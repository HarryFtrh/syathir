use std::convert::Infallible;

use axum::extract::{FromRequestParts, Request};
use axum::http::header::{HeaderName, HeaderValue, VARY};
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::Response;

pub const HEADER_ACCEPT_CH: &str = "accept-ch";
pub const HEADER_SEC_CH_UA: &str = "sec-ch-ua";
pub const HEADER_SEC_CH_UA_MOBILE: &str = "sec-ch-ua-mobile";
pub const HEADER_SEC_CH_UA_PLATFORM: &str = "sec-ch-ua-platform";
pub const HEADER_SEC_CH_DPR: &str = "sec-ch-dpr";
pub const HEADER_SEC_CH_VIEWPORT_WIDTH: &str = "sec-ch-viewport-width";

/// `ClientHints` type for client hints.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClientHints {
    pub is_mobile: bool,

    pub platform: Option<String>,

    pub brands: Vec<String>,

    pub dpr: Option<f32>,

    pub viewport_width: Option<u32>,
}

impl<S> FromRequestParts<S> for ClientHints
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let is_mobile = parts
            .headers
            .get(HEADER_SEC_CH_UA_MOBILE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.trim() == "?1");

        let platform = parts
            .headers
            .get(HEADER_SEC_CH_UA_PLATFORM)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().trim_matches('"').to_string())
            .filter(|s| !s.is_empty());

        let brands = parts
            .headers
            .get(HEADER_SEC_CH_UA)
            .and_then(|v| v.to_str().ok())
            .map(|s| {
                s.split(',')
                    .map(|b| b.trim().to_string())
                    .filter(|b| !b.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let dpr = parts
            .headers
            .get(HEADER_SEC_CH_DPR)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0);

        let viewport_width = parts
            .headers
            .get(HEADER_SEC_CH_VIEWPORT_WIDTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u32>().ok());

        Ok(Self {
            is_mobile,
            platform,
            brands,
            dpr,
            viewport_width,
        })
    }
}

pub async fn client_hints_middleware(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();

    headers.insert(
        HeaderName::from_static("accept-ch"),
        HeaderValue::from_static(
            "Sec-CH-UA, Sec-CH-UA-Mobile, Sec-CH-UA-Platform, Sec-CH-DPR, Sec-CH-Viewport-Width",
        ),
    );

    let vary_val = if let Some(existing) = headers.get(VARY).and_then(|v| v.to_str().ok()) {
        if !existing.contains("Sec-CH-UA-Mobile") {
            format!("{existing}, Sec-CH-UA-Mobile, Sec-CH-UA-Platform")
        } else {
            existing.to_string()
        }
    } else {
        "Sec-CH-UA-Mobile, Sec-CH-UA-Platform".to_string()
    };

    if let Ok(val) = HeaderValue::from_str(&vary_val) {
        headers.insert(VARY, val);
    }

    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_client_hints_extractor() {
        let req = axum::http::Request::builder()
            .header(HEADER_SEC_CH_UA_MOBILE, "?1")
            .header(HEADER_SEC_CH_UA_PLATFORM, "\"Android\"")
            .header(HEADER_SEC_CH_DPR, "2.5")
            .header(HEADER_SEC_CH_VIEWPORT_WIDTH, "412")
            .body(Body::empty())
            .unwrap();

        let (mut parts, _) = req.into_parts();
        let hints = ClientHints::from_request_parts(&mut parts, &())
            .await
            .unwrap();

        assert!(hints.is_mobile);
        assert_eq!(hints.platform.as_deref(), Some("Android"));
        assert_eq!(hints.dpr, Some(2.5));
        assert_eq!(hints.viewport_width, Some(412));
    }

    #[tokio::test]
    async fn test_client_hints_middleware() {
        let app = Router::new()
            .route("/", get(|| async { "hello" }))
            .layer(axum::middleware::from_fn(client_hints_middleware));

        let req = axum::http::Request::builder()
            .uri("/")
            .body(Body::empty())
            .unwrap();
        let res = app.oneshot(req).await.unwrap();

        let headers = res.headers();
        assert!(headers.contains_key("accept-ch"));
        let vary = headers.get("vary").unwrap().to_str().unwrap();
        assert!(vary.contains("Sec-CH-UA-Mobile"));
    }
}
