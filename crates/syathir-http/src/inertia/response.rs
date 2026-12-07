//! Inertia response builder and conversion to Axum Response.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::Serialize;

use super::error::InertiaError;
use super::extractor::Inertia;
use super::headers::{X_INERTIA, X_INERTIA_LOCATION, X_INERTIA_VERSION};
use super::page::InertiaPage;

/// Response payload from an Inertia SSR render server.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct SsrResponse {
    #[serde(default)]
    pub head: Vec<String>,
    pub body: String,
}

#[cfg(feature = "ssr")]
fn ssr_http_client() -> &'static reqwest::Client {
    static SSR_CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    SSR_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(2000))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Inertia response representation satisfying the full protocol specification.
#[derive(Debug, Clone)]
pub struct InertiaResponse {
    pub page: InertiaPage,
    pub is_inertia: bool,
    pub is_partial: bool,
    pub is_version_mismatch: bool,
    pub root_template: String,
    pub ssr_rendered: Option<String>,
    pub partial_data: Vec<String>,
    pub partial_except: Vec<String>,
    pub reset_props: Vec<String>,
}

impl InertiaResponse {
    /// Construct a 409 Conflict version mismatch response.
    pub fn version_mismatch(url: &str, version: &str) -> Self {
        Self {
            page: InertiaPage::new("", serde_json::Value::Null, url, version),
            is_inertia: true,
            is_partial: false,
            is_version_mismatch: true,
            root_template: String::new(),
            ssr_rendered: None,
            partial_data: Vec::new(),
            partial_except: Vec::new(),
            reset_props: Vec::new(),
        }
    }

    /// Override the root HTML template for full-page renders.
    pub fn with_template(mut self, template: impl Into<String>) -> Self {
        self.root_template = template.into();
        self
    }

    /// Inject pre-rendered SSR HTML into this response.
    pub fn with_ssr_rendered(mut self, rendered_html: impl Into<String>) -> Self {
        self.ssr_rendered = Some(rendered_html.into());
        self
    }

    /// Format full HTML document with SSR head elements and rendered DOM body.
    pub fn build_ssr_html(&self, head: &[String], body: &str) -> String {
        let head_content = head.join("\n    ");
        let mut html = self.root_template.clone();

        if html.contains("@vite") {
            let vite_tags = crate::inertia::config::resolve_vite_assets();
            html = html.replace("@vite", &vite_tags);
        }

        if html.contains("@inertiaHead") {
            html = html.replace("@inertiaHead", &head_content);
        } else if let Some(pos) = html.find("</head>") {
            html.insert_str(pos, &format!("    {}\n", head_content));
        }

        if html.contains("@inertia") {
            html.replace("@inertia", body)
        } else {
            format!("{}\n{}", html, body)
        }
    }

    /// Instruct the client to clear navigation history (Inertia v2).
    pub fn with_clear_history(mut self, clear: bool) -> Self {
        self.page = self.page.with_clear_history(clear);
        self
    }

    /// Instruct the client to encrypt page state in browser history (Inertia v2).
    pub fn with_encrypt_history(mut self, encrypt: bool) -> Self {
        self.page = self.page.with_encrypt_history(encrypt);
        self
    }

    /// Mark a prop as deferred in the default group (Inertia v2).
    ///
    /// Deferred props are excluded from the initial render and loaded
    /// asynchronously in the background by the client.
    pub fn with_defer(self, prop: &str) -> Self {
        self.with_deferred_group("default", prop)
    }

    /// Mark a prop as deferred in a specific group bundle (Inertia v2).
    pub fn with_deferred_group(mut self, group: &str, prop: &str) -> Self {
        if self.is_partial {
            if let serde_json::Value::Object(ref mut map) = self.page.props {
                if !self.partial_data.is_empty() && !self.partial_data.iter().any(|d| d == prop) {
                    map.remove(prop);
                }
                if !self.partial_except.is_empty() && self.partial_except.iter().any(|e| e == prop) {
                    map.remove(prop);
                }
            }
        } else {
            let prop_name = prop.to_string();
            if let serde_json::Value::Object(ref mut map) = self.page.props {
                map.remove(&prop_name);
            }
            self.page = self.page.with_deferred_prop(group, prop_name);
        }
        self
    }

    /// Mark a prop to be merged/appended on the client (Inertia v2).
    ///
    /// Ideal for infinite scrolling, pagination, and activity feeds.
    /// If the client included `prop` in `X-Inertia-Reset`, it is omitted from `mergeProps`
    /// so the client replaces rather than merges the prop.
    pub fn with_merge(mut self, prop: impl Into<String>) -> Self {
        let prop_name = prop.into();
        if !self.reset_props.iter().any(|r| r == &prop_name) {
            self.page = self.page.with_merge_prop(prop_name);
        }
        self
    }
}

impl Inertia {
    /// Render an Inertia component with props.
    ///
    /// - Evaluates asset version mismatch on `GET` requests; if mismatched, returns HTTP 409 Conflict.
    /// - Supports Inertia v2 partial reloads: `only` (`X-Inertia-Partial-Data`) and `except` (`X-Inertia-Partial-Except`).
    /// - Propagates serialization errors explicitly via `Result<..., InertiaError>` (no silent nulls).
    pub fn render<T: Serialize>(
        &self,
        component: &str,
        props: T,
    ) -> Result<InertiaResponse, InertiaError> {
        if self.is_version_mismatch() {
            return Ok(InertiaResponse::version_mismatch(
                &self.url,
                &self.config.version,
            ));
        }

        let mut props_val = serde_json::to_value(props).map_err(InertiaError::SerializeProps)?;
        if let serde_json::Value::Object(ref mut map) = props_val {
            for (k, v) in &self.shared_props {
                if !map.contains_key(k) {
                    map.insert(k.clone(), v.clone());
                }
            }
        }
        let is_partial = self.is_inertia
            && self.partial_component.as_deref() == Some(component)
            && (!self.partial_data.is_empty() || !self.partial_except.is_empty());
        if is_partial {
            if let serde_json::Value::Object(ref mut map) = props_val {
                // 1. Partial reload "only"
                if !self.partial_data.is_empty() {
                    map.retain(|k, _| self.partial_data.iter().any(|d| d == k));
                } else if !self.partial_except.is_empty() {
                    // 2. Partial reload "except" (Inertia v2)
                    map.retain(|k, _| !self.partial_except.iter().any(|e| e == k));
                }
            }
        }

        let page = InertiaPage::new(component, props_val, &self.url, &self.config.version);

        Ok(InertiaResponse {
            page,
            is_inertia: self.is_inertia,
            is_partial,
            is_version_mismatch: false,
            root_template: self.config.root_template.clone(),
            ssr_rendered: None,
            partial_data: self.partial_data.clone(),
            partial_except: self.partial_except.clone(),
            reset_props: self.reset_props.clone(),
        })
    }

    /// Render Inertia component with SSR gateway integration.
    ///
    /// If `ssr_enabled` is true and this is an initial cold visit (`!is_inertia`),
    /// it dispatches an HTTP POST request to the SSR server (`ssr_url`).
    /// If SSR fails (server unreachable or error), it gracefully falls back
    /// to standard client-side hydration without failing the request.
    pub async fn render_ssr<T: Serialize>(
        &self,
        component: &str,
        props: T,
    ) -> Result<InertiaResponse, InertiaError> {
        let mut res = self.render(component, props)?;
        if !res.is_inertia && self.config.ssr_enabled {
            #[cfg(feature = "ssr")]
            {
                let client = ssr_http_client();
                match client
                    .post(&self.config.ssr_url)
                    .json(&res.page)
                    .send()
                    .await
                {
                    Ok(resp) => {
                        if resp.status().is_success() {
                            match resp.json::<SsrResponse>().await {
                                Ok(ssr_data) => {
                                    let html = res.build_ssr_html(&ssr_data.head, &ssr_data.body);
                                    res = res.with_ssr_rendered(html);
                                }
                                Err(err) => {
                                    tracing::warn!(
                                        "Failed to deserialize Inertia SSR response for component '{}' from '{}': {}",
                                        component, self.config.ssr_url, err
                                    );
                                }
                            }
                        } else {
                            tracing::warn!(
                                "Inertia SSR server returned status {} for component '{}' at '{}'; falling back to client-side rendering",
                                resp.status(), component, self.config.ssr_url
                            );
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            "Inertia SSR server request failed for component '{}' at '{}': {}",
                            component, self.config.ssr_url, err
                        );
                    }
                }
            }
        }
        Ok(res)
    }
}

impl IntoResponse for InertiaResponse {
    fn into_response(self) -> Response {
        // 1. Asset Version Mismatch: 409 Conflict with X-Inertia-Location header
        if self.is_version_mismatch {
            let mut res = Response::builder()
                .status(StatusCode::CONFLICT)
                .header(header::VARY, "X-Inertia")
                .body(axum::body::Body::empty())
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());

            res.headers_mut()
                .insert(&X_INERTIA, HeaderValue::from_static("true"));
            if let Ok(loc_val) = HeaderValue::try_from(&self.page.url) {
                res.headers_mut().insert(&X_INERTIA_LOCATION, loc_val);
            }
            return res;
        }

        let json_str = match serde_json::to_string(&self.page) {
            Ok(s) => s,
            Err(e) => return InertiaError::SerializePage(e).into_response(),
        };

        // 2. Subsequent Inertia SPA request: return JSON + X-Inertia + X-Inertia-Version
        if self.is_inertia {
            let mut res = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::VARY, "X-Inertia")
                .body(axum::body::Body::from(json_str))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());

            res.headers_mut()
                .insert(&X_INERTIA, HeaderValue::from_static("true"));
            if let Ok(ver_val) = HeaderValue::try_from(&self.page.version) {
                res.headers_mut().insert(&X_INERTIA_VERSION, ver_val);
            }
            res
        } else {
            // 3. Initial browser cold request: return HTML page containing app container (or SSR)
            if let Some(rendered) = self.ssr_rendered {
                return Html(rendered).into_response();
            }

            let app_element = format!(
                r#"<div id="app" data-page='{}'></div>"#,
                escape_html_attribute(&json_str)
            );
            let mut html_content = if self.root_template.contains("@vite") {
                self.root_template
                    .replace("@vite", &super::config::resolve_vite_assets())
            } else {
                self.root_template.clone()
            };
            html_content = if html_content.contains("@inertia") {
                html_content.replace("@inertia", &app_element)
            } else {
                format!("{}\n{}", html_content, app_element)
            };

            Html(html_content).into_response()
        }
    }
}

/// Escape text for safe placement inside single-quoted HTML attributes.
fn escape_html_attribute(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#x27;")
}
