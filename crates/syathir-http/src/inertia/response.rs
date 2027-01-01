use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::Serialize;

use super::error::InertiaError;
use super::extractor::Inertia;
use super::headers::{X_INERTIA, X_INERTIA_LOCATION, X_INERTIA_VERSION};
use super::page::InertiaPage;

/// Response or result type `SsrResponse` for response.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct SsrResponse {
    #[serde(default)]
    pub head: Vec<String>,
    pub body: String,
}

#[cfg(feature = "ssr")]
fn ssr_http_client() -> Option<&'static reqwest::Client> {
    static SSR_CLIENT: std::sync::OnceLock<Option<reqwest::Client>> = std::sync::OnceLock::new();
    SSR_CLIENT
        .get_or_init(|| {
            let timeout_ms = syathir_core::env_parse("INERTIA_SSR_TIMEOUT_MS", 2000u64)
                .unwrap_or(2000)
                .max(50);
            match reqwest::Client::builder()
                .timeout(std::time::Duration::from_millis(timeout_ms))
                .redirect(reqwest::redirect::Policy::none())
                .dns_resolver(std::sync::Arc::new(
                    crate::client::MetadataBlockingDnsResolver,
                ))
                .build()
            {
                Ok(c) => Some(c),
                Err(e) => {
                    tracing::error!(error = %e, "Failed to initialize Inertia SSR HTTP client");
                    None
                }
            }
        })
        .as_ref()
}

/// Response or result type `InertiaResponse` for response.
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
    pub clear_flash_cookie: bool,
}

impl InertiaResponse {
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
            clear_flash_cookie: false,
        }
    }

    pub fn with_template(mut self, template: impl Into<String>) -> Self {
        self.root_template = template.into();
        self
    }

    pub fn with_ssr_rendered(mut self, rendered_html: impl Into<String>) -> Self {
        self.ssr_rendered = Some(rendered_html.into());
        self
    }

    pub fn build_ssr_html(&self, head: &[String], body: &str) -> String {
        let head_content = head.join("\n    ");
        let has_vite = self.root_template.contains("@vite");
        let vite_tags = if has_vite {
            crate::inertia::config::resolve_vite_assets()
        } else {
            String::new()
        };

        let mut out = String::with_capacity(
            self.root_template.len() + head_content.len() + body.len() + vite_tags.len(),
        );
        let mut rest = self.root_template.as_str();
        let mut head_inserted = false;
        let mut body_inserted = false;

        while let Some(pos) = rest.find('@') {
            out.push_str(&rest[..pos]);
            let after = &rest[pos..];
            if let Some(rem) = after.strip_prefix("@inertiaHead") {
                out.push_str(&head_content);
                head_inserted = true;
                rest = rem;
            } else if let Some(rem) = after.strip_prefix("@inertia") {
                out.push_str(body);
                body_inserted = true;
                rest = rem;
            } else if let Some(rem) = after.strip_prefix("@vite") {
                out.push_str(&vite_tags);
                rest = rem;
            } else {
                out.push('@');
                rest = &after[1..];
            }
        }
        out.push_str(rest);

        if !head_inserted {
            if let Some(pos) = out.find("</head>") {
                out.insert_str(pos, &format!("    {head_content}\n"));
            }
        }
        if !body_inserted {
            out.push('\n');
            out.push_str(body);
        }
        out
    }

    pub fn with_clear_history(mut self, clear: bool) -> Self {
        self.page = self.page.with_clear_history(clear);
        self
    }

    pub fn with_encrypt_history(mut self, encrypt: bool) -> Self {
        self.page = self.page.with_encrypt_history(encrypt);
        self
    }

    pub fn with_defer(self, prop: &str) -> Self {
        self.with_deferred_group("default", prop)
    }

    pub fn with_deferred_group(mut self, group: &str, prop: &str) -> Self {
        if self.is_partial {
            if let serde_json::Value::Object(ref mut map) = self.page.props {
                if !self.partial_data.iter().any(|d| d == prop) {
                    map.remove(prop);
                }
                if !self.partial_except.is_empty() && self.partial_except.iter().any(|e| e == prop)
                {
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

    pub fn with_merge(mut self, prop: impl Into<String>) -> Self {
        let prop_name = prop.into();
        if !self.reset_props.iter().any(|r| r == &prop_name) {
            self.page = self.page.with_merge_prop(prop_name);
        }
        self
    }
}

impl Inertia {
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
                let should_insert = match map.get(k) {
                    None => true,
                    Some(existing)
                        if (k == "flash" || k == "errors") && self.has_consumed_flash =>
                    {
                        existing.is_null()
                            || existing.as_object().is_some_and(serde_json::Map::is_empty)
                    }
                    _ => false,
                };
                if should_insert {
                    map.insert(k.clone(), v.clone());
                }
            }
        }
        let is_partial = self.is_inertia
            && self.partial_component.as_deref() == Some(component)
            && (!self.partial_data.is_empty() || !self.partial_except.is_empty());
        if is_partial {
            if let serde_json::Value::Object(ref mut map) = props_val {
                if !self.partial_data.is_empty() {
                    map.retain(|k, _| self.partial_data.iter().any(|d| d == k));
                }
                if !self.partial_except.is_empty() {
                    map.retain(|k, _| !self.partial_except.iter().any(|e| e == k));
                }
            }
        }

        let clear_flash_cookie = if !self.has_consumed_flash {
            false
        } else if !is_partial {
            true
        } else {
            props_val
                .as_object()
                .is_some_and(|map| map.contains_key("flash") || map.contains_key("errors"))
        };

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
            clear_flash_cookie,
        })
    }

    pub async fn render_ssr<T: Serialize>(
        &self,
        component: &str,
        props: T,
    ) -> Result<InertiaResponse, InertiaError> {
        #[cfg_attr(not(feature = "ssr"), allow(unused_mut))]
        let mut res = self.render(component, props)?;
        if !res.is_inertia && self.config.ssr_enabled {
            #[cfg(feature = "ssr")]
            {
                if let Err(err) =
                    crate::client::validate_not_cloud_metadata_url(&self.config.ssr_url)
                {
                    tracing::warn!(
                        "Blocked Inertia SSR URL '{}': {err}; falling back to client-side rendering",
                        self.config.ssr_url
                    );
                    return Ok(res);
                }
                let Some(client) = ssr_http_client() else {
                    return Ok(res);
                };
                match client
                    .post(&self.config.ssr_url)
                    .json(&res.page)
                    .send()
                    .await
                {
                    Ok(mut resp) => {
                        if resp.status().is_success() {
                            let max_bytes = syathir_core::env_parse(
                                "INERTIA_SSR_MAX_BODY_BYTES",
                                16 * 1024 * 1024usize,
                            )
                            .unwrap_or(16 * 1024 * 1024);
                            let mut buf = Vec::new();
                            let mut exceeded = false;
                            let mut read_err = None;
                            loop {
                                match resp.chunk().await {
                                    Ok(Some(chunk)) => {
                                        if buf.len().saturating_add(chunk.len()) > max_bytes {
                                            exceeded = true;
                                            break;
                                        }
                                        buf.extend_from_slice(&chunk);
                                    }
                                    Ok(None) => break,
                                    Err(err) => {
                                        read_err = Some(err);
                                        break;
                                    }
                                }
                            }
                            if exceeded {
                                tracing::warn!(
                                    "Inertia SSR response exceeded {} bytes for component '{}'; falling back to client-side rendering",
                                    max_bytes, component
                                );
                            } else if let Some(err) = read_err {
                                tracing::warn!(
                                    "Failed to read Inertia SSR response body for component '{}' from '{}': {}",
                                    component, self.config.ssr_url, err
                                );
                            } else {
                                match serde_json::from_slice::<SsrResponse>(&buf) {
                                    Ok(ssr_data) => {
                                        let html =
                                            res.build_ssr_html(&ssr_data.head, &ssr_data.body);
                                        res = res.with_ssr_rendered(html);
                                    }
                                    Err(err) => {
                                        tracing::warn!(
                                            "Failed to deserialize Inertia SSR response for component '{}' from '{}': {}",
                                            component, self.config.ssr_url, err
                                        );
                                    }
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
                            component,
                            self.config.ssr_url,
                            err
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
        if self.is_version_mismatch {
            let mut res = Response::builder()
                .status(StatusCode::CONFLICT)
                .header(header::VARY, "X-Inertia")
                .body(axum::body::Body::empty())
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());

            res.headers_mut()
                .insert(&X_INERTIA, HeaderValue::from_static("true"));
            // Guard against protocol-relative open redirects (`//evil.com/path` or `/\evil.com`).
            let safe_loc = if self.page.url.starts_with("//")
                || self.page.url.starts_with("/\\")
                || !self.page.url.starts_with('/')
            {
                "/"
            } else {
                self.page.url.as_str()
            };
            if let Ok(loc_val) = HeaderValue::try_from(safe_loc) {
                res.headers_mut().insert(&X_INERTIA_LOCATION, loc_val);
            }
            return res;
        }

        let json_str = match serde_json::to_string(&self.page) {
            Ok(s) => s,
            Err(e) => return InertiaError::SerializePage(e).into_response(),
        };

        let mut res = if self.is_inertia {
            let mut r = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::VARY, "X-Inertia")
                .body(axum::body::Body::from(json_str))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());

            r.headers_mut()
                .insert(&X_INERTIA, HeaderValue::from_static("true"));
            if let Ok(ver_val) = HeaderValue::try_from(&self.page.version) {
                r.headers_mut().insert(&X_INERTIA_VERSION, ver_val);
            }
            r
        } else if let Some(rendered) = self.ssr_rendered {
            let mut r = Html(rendered).into_response();
            r.headers_mut()
                .insert(header::VARY, HeaderValue::from_static("X-Inertia"));
            r
        } else {
            let safe_script_json = escape_json_for_script(&json_str);
            let app_element = format!(
                r#"<script data-page="app" type="application/json">{safe_script_json}</script><div id="app" data-page='{}'></div>"#,
                crate::security::escape_html(&json_str)
            );
            let mut html_content = if self.root_template.contains("@vite") {
                self.root_template
                    .replace("@vite", &super::config::resolve_vite_assets())
            } else {
                self.root_template.clone()
            };
            html_content = html_content.replace("@inertiaHead", "");
            html_content = if html_content.contains("@inertia") {
                html_content.replace("@inertia", &app_element)
            } else {
                format!("{html_content}\n{app_element}")
            };

            let mut r = Html(html_content).into_response();
            r.headers_mut()
                .insert(header::VARY, HeaderValue::from_static("X-Inertia"));
            r
        };

        if self.clear_flash_cookie {
            let clear = super::flash::build_clear_flash_cookie(false);
            if let Ok(val) = HeaderValue::from_str(&clear) {
                res.headers_mut().append(header::SET_COOKIE, val);
            }
        }
        res
    }
}

/// Escapes `<`, `>`, `&`, U+2028, and U+2029 so serialized JSON can be safely embedded
/// inside `<script data-page="app" type="application/json">...</script>` (Inertia v3).
fn escape_json_for_script(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for ch in json.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod script_escape_tests {
    use super::*;
    use axum::body::to_bytes;

    #[test]
    fn escape_json_for_script_neutralizes_script_breakout_and_line_separators() {
        let raw = r#"{"html":"</script><!--<script>&","ls":"\u2028\u2029"}"#
            .replace("\\u2028", "\u{2028}")
            .replace("\\u2029", "\u{2029}");
        let escaped = escape_json_for_script(&raw);
        assert!(!escaped.contains("</script>"));
        assert!(!escaped.contains("<!--"));
        assert!(!escaped.contains('<'));
        assert!(!escaped.contains('>'));
        assert!(!escaped.contains('&'));
        assert!(!escaped.contains('\u{2028}'));
        assert!(!escaped.contains('\u{2029}'));
        assert!(escaped.contains("\\u003c/script\\u003e"));
        assert!(escaped.contains("\\u2028\\u2029"));
    }

    #[tokio::test]
    async fn full_page_html_emits_escaped_inertia_v3_script_and_v2_div() {
        let page = InertiaPage::new(
            "Welcome",
            serde_json::json!({ "xss": "</script><img onerror=alert(1)>" }),
            "/",
            "1",
        );
        let resp = InertiaResponse {
            page,
            is_inertia: false,
            is_partial: false,
            is_version_mismatch: false,
            root_template: crate::inertia::config::default_root_template(),
            ssr_rendered: None,
            partial_data: Vec::new(),
            partial_except: Vec::new(),
            reset_props: Vec::new(),
            clear_flash_cookie: false,
        }
        .into_response();
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        let html = String::from_utf8(body.to_vec()).unwrap();
        assert!(html.contains(r#"<script data-page="app" type="application/json">"#));
        assert!(html.contains(r#"<div id="app" data-page='"#));
        assert!(!html.contains("</script><img"));
        assert!(!html.contains("@inertiaHead"));
    }
}
