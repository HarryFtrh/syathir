pub mod circuit_breaker;
pub use circuit_breaker::{CircuitBreaker, CircuitState};

use serde::{de::DeserializeOwned, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HttpClientError {
    #[error("Network error: {0}")]
    Network(String),
    #[error("Blocked outbound URL: {0}")]
    BlockedUrl(String),
    #[error("Response body too large: {0}")]
    ResponseTooLarge(String),
    #[error("Serialization / Deserialization error: {0}")]
    Serialization(String),
    #[error("Request timed out after {0:?}")]
    Timeout(Duration),
    #[error("Mock stub not found for request to [{method}] {url}")]
    StubNotFound { method: String, url: String },
    #[error("HTTP client configuration error: {0}")]
    ClientBuild(String),
}

impl HttpClientError {
    pub fn is_retryable(&self) -> bool {
        !matches!(
            self,
            Self::BlockedUrl(_)
                | Self::ResponseTooLarge(_)
                | Self::StubNotFound { .. }
                | Self::Serialization(_)
                | Self::ClientBuild(_)
        )
    }
}

#[derive(Clone, Debug)]
pub struct RecordedRequest {
    pub method: String,
    pub url: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl RecordedRequest {
    pub fn has_header(&self, name: &str) -> bool {
        let needle = name.to_ascii_lowercase();
        self.headers
            .keys()
            .any(|k| k.to_ascii_lowercase() == needle)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let needle = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase() == needle)
            .map(|(_, v)| v.as_str())
    }

    pub fn json<T: DeserializeOwned>(&self) -> Result<T, HttpClientError> {
        serde_json::from_slice(&self.body)
            .map_err(|e| HttpClientError::Serialization(e.to_string()))
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

#[derive(Clone, Debug)]
pub struct HttpResponse {
    status: u16,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl HttpResponse {
    pub fn new(status: u16, body: Vec<u8>) -> Self {
        Self {
            status,
            headers: HashMap::new(),
            body,
        }
    }

    pub fn json<T: Serialize>(value: &T, status: u16) -> Self {
        let body = serde_json::to_vec(value).unwrap_or_default();
        let mut headers = HashMap::new();
        headers.insert("content-type".to_string(), "application/json".to_string());
        Self {
            status,
            headers,
            body,
        }
    }

    pub fn text(content: impl Into<String>, status: u16) -> Self {
        let text = content.into();
        let mut headers = HashMap::new();
        headers.insert("content-type".to_string(), "text/plain".to_string());
        Self {
            status,
            headers,
            body: text.into_bytes(),
        }
    }

    pub fn empty(status: u16) -> Self {
        Self::new(status, Vec::new())
    }

    pub fn with_header(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers
            .insert(key.into().to_ascii_lowercase(), value.into());
        self
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn is_client_error(&self) -> bool {
        (400..500).contains(&self.status)
    }

    pub fn is_server_error(&self) -> bool {
        (500..600).contains(&self.status)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(|s| s.as_str())
    }

    pub fn json_body<T: DeserializeOwned>(&self) -> Result<T, HttpClientError> {
        serde_json::from_slice(&self.body)
            .map_err(|e| HttpClientError::Serialization(e.to_string()))
    }

    pub fn text_body(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.body
    }
}

pub struct HttpFake {
    stubs: RwLock<Vec<(String, HttpResponse)>>,
    recorded: RwLock<Vec<RecordedRequest>>,
}

impl Default for HttpFake {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpFake {
    pub fn new() -> Self {
        Self {
            stubs: RwLock::new(Vec::new()),
            recorded: RwLock::new(Vec::new()),
        }
    }

    pub fn stub(&self, url_pattern: impl Into<String>, response: HttpResponse) {
        let mut guard = self.stubs.write().unwrap_or_else(|e| e.into_inner());
        guard.push((url_pattern.into(), response));
    }

    fn handle(&self, req: RecordedRequest) -> Result<HttpResponse, HttpClientError> {
        let stubs_guard = self.stubs.read().unwrap_or_else(|e| e.into_inner());
        let mut matched: Option<HttpResponse> = None;

        for (pattern, resp) in stubs_guard.iter().rev() {
            if Self::matches_pattern(pattern, &req.url) {
                matched = Some(resp.clone());
                break;
            }
        }

        let mut rec_guard = self.recorded.write().unwrap_or_else(|e| e.into_inner());
        rec_guard.push(req.clone());

        match matched {
            Some(resp) => Ok(resp),
            None => Err(HttpClientError::StubNotFound {
                method: req.method,
                url: req.url,
            }),
        }
    }

    fn matches_pattern(pattern: &str, url: &str) -> bool {
        if pattern == "*" {
            return true;
        }
        if let Some(prefix) = pattern.strip_suffix('*') {
            return url.contains(prefix);
        }
        if let Some(suffix) = pattern.strip_prefix('*') {
            return url.ends_with(suffix);
        }
        url == pattern || url.contains(pattern)
    }

    pub fn recorded(&self) -> Vec<RecordedRequest> {
        self.recorded
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn assert_sent<F>(&self, predicate: F)
    where
        F: Fn(&RecordedRequest) -> bool,
    {
        let rec = self.recorded.read().unwrap_or_else(|e| e.into_inner());
        let found = rec.iter().any(&predicate);
        assert!(
            found,
            "Expected matching HTTP request to be sent, but none matched. Recorded count: {}",
            rec.len()
        );
    }

    pub fn assert_sent_times(&self, url_pattern: &str, count: usize) {
        let rec = self.recorded.read().unwrap_or_else(|e| e.into_inner());
        let matched = rec
            .iter()
            .filter(|r| Self::matches_pattern(url_pattern, &r.url))
            .count();
        assert_eq!(
            matched, count,
            "Expected {count} requests matching [{url_pattern}], but {matched} were recorded."
        );
    }

    pub fn assert_not_sent(&self, url_pattern: &str) {
        self.assert_sent_times(url_pattern, 0);
    }

    pub fn assert_nothing_sent(&self) {
        let rec = self.recorded.read().unwrap_or_else(|e| e.into_inner());
        assert!(
            rec.is_empty(),
            "Expected nothing to be sent, but {} request(s) were recorded.",
            rec.len()
        );
    }
}

#[derive(Clone)]
pub struct HttpClient {
    inner: Result<reqwest::Client, String>,
    inner_no_cross_origin_redirect: Result<reqwest::Client, String>,
    fake: Option<Arc<HttpFake>>,
    allow_private_ips: bool,
    circuit_breaker: Option<Arc<CircuitBreaker>>,
}

impl Default for HttpClient {
    fn default() -> Self {
        Self::new()
    }
}

struct SafeDnsResolver;

impl reqwest::dns::Resolve for SafeDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = syathir_core::proxy::resolve_safe_host(&host)
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn is_sensitive_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization"
            | "cookie"
            | "proxy-authorization"
            | "x-api-key"
            | "api-key"
            | "webhook-signature"
            | "x-webhook-signature"
    )
}

fn has_sensitive_headers(headers: &HashMap<String, String>) -> bool {
    headers.keys().any(|k| is_sensitive_header(k))
}

fn same_origin(a: &reqwest::Url, b: &reqwest::Url) -> bool {
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && a.host_str()
            .zip(b.host_str())
            .is_some_and(|(ha, hb)| ha.eq_ignore_ascii_case(hb))
        && a.port_or_known_default() == b.port_or_known_default()
}

impl HttpClient {
    fn build_reqwest(
        allow_private_ips: bool,
        block_cross_origin_redirects: bool,
    ) -> Result<reqwest::Client, HttpClientError> {
        let timeout_secs = syathir_core::env_parse("HTTP_CLIENT_TIMEOUT_SECS", 30u64)
            .unwrap_or(30)
            .max(1);
        let max_redirects =
            syathir_core::env_parse("HTTP_CLIENT_MAX_REDIRECTS", 10usize).unwrap_or(10);
        let mut builder = reqwest::Client::builder().timeout(Duration::from_secs(timeout_secs));
        if !allow_private_ips {
            builder = builder.dns_resolver(Arc::new(SafeDnsResolver));
        }
        if !allow_private_ips || block_cross_origin_redirects {
            builder = builder.redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= max_redirects {
                    return attempt.error("Too many redirects");
                }
                if block_cross_origin_redirects {
                    if let Some(prev) = attempt.previous().last() {
                        if !same_origin(prev, attempt.url()) {
                            return attempt.error(
                                "Cross-origin redirect blocked when sensitive auth headers are present",
                            );
                        }
                    }
                }
                if !allow_private_ips {
                    if let Err(e) =
                        syathir_core::proxy::validate_outbound_url(attempt.url().as_str())
                    {
                        return attempt.error(e);
                    }
                }
                attempt.follow()
            }));
        }
        builder.build().map_err(|err| {
            HttpClientError::ClientBuild(format!("Failed to build configured HttpClient: {err}"))
        })
    }

    pub fn try_new() -> Result<Self, HttpClientError> {
        let inner = Self::build_reqwest(false, false)?;
        let inner_no_cross_origin_redirect = Self::build_reqwest(false, true)?;
        Ok(Self {
            inner: Ok(inner),
            inner_no_cross_origin_redirect: Ok(inner_no_cross_origin_redirect),
            fake: None,
            allow_private_ips: false,
            circuit_breaker: None,
        })
    }

    pub fn new() -> Self {
        Self {
            inner: Self::build_reqwest(false, false).map_err(|err| {
                tracing::error!(error = %err, "Failed to build configured HttpClient");
                err.to_string()
            }),
            inner_no_cross_origin_redirect: Self::build_reqwest(false, true).map_err(|err| {
                tracing::error!(
                    error = %err,
                    "Failed to build configured HttpClient (no cross-origin redirect)"
                );
                err.to_string()
            }),
            fake: None,
            allow_private_ips: false,
            circuit_breaker: None,
        }
    }

    pub fn with_circuit_breaker(mut self, breaker: Arc<CircuitBreaker>) -> Self {
        self.circuit_breaker = Some(breaker);
        self
    }

    pub fn try_allow_private_ips(mut self, allow: bool) -> Result<Self, HttpClientError> {
        let inner = Self::build_reqwest(allow, false)?;
        let inner_no_cross_origin_redirect = Self::build_reqwest(allow, true)?;
        self.allow_private_ips = allow;
        self.inner = Ok(inner);
        self.inner_no_cross_origin_redirect = Ok(inner_no_cross_origin_redirect);
        Ok(self)
    }

    pub fn allow_private_ips(mut self, allow: bool) -> Self {
        self.allow_private_ips = allow;
        self.inner = Self::build_reqwest(allow, false).map_err(|err| {
            tracing::error!(error = %err, "Failed to build configured HttpClient");
            err.to_string()
        });
        self.inner_no_cross_origin_redirect = Self::build_reqwest(allow, true).map_err(|err| {
            tracing::error!(
                error = %err,
                "Failed to build configured HttpClient (no cross-origin redirect)"
            );
            err.to_string()
        });
        self
    }

    pub fn fake() -> (Self, Arc<HttpFake>) {
        let fake = Arc::new(HttpFake::new());
        let client = Self {
            inner: Err("Fake HttpClient has no network transport".to_string()),
            inner_no_cross_origin_redirect: Err(
                "Fake HttpClient has no network transport".to_string()
            ),
            fake: Some(fake.clone()),
            allow_private_ips: true,
            circuit_breaker: None,
        };
        (client, fake)
    }

    pub fn get(&self, url: impl Into<String>) -> RequestBuilder {
        RequestBuilder::new(self.clone(), "GET", url)
    }

    pub fn post(&self, url: impl Into<String>) -> RequestBuilder {
        RequestBuilder::new(self.clone(), "POST", url)
    }

    pub fn put(&self, url: impl Into<String>) -> RequestBuilder {
        RequestBuilder::new(self.clone(), "PUT", url)
    }

    pub fn patch(&self, url: impl Into<String>) -> RequestBuilder {
        RequestBuilder::new(self.clone(), "PATCH", url)
    }

    pub fn delete(&self, url: impl Into<String>) -> RequestBuilder {
        RequestBuilder::new(self.clone(), "DELETE", url)
    }
}

pub struct RequestBuilder {
    client: HttpClient,
    method: String,
    url: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
    json_error: Option<String>,
    timeout: Option<Duration>,
    retries: usize,
    retry_delay: Duration,
}

impl RequestBuilder {
    fn new(client: HttpClient, method: impl Into<String>, url: impl Into<String>) -> Self {
        let timeout_secs = syathir_core::env_parse("HTTP_CLIENT_TIMEOUT_SECS", 30u64)
            .unwrap_or(30)
            .max(1);
        let retry_delay_ms =
            syathir_core::env_parse("HTTP_CLIENT_RETRY_DELAY_MS", 100u64).unwrap_or(100);
        Self {
            client,
            method: method.into(),
            url: url.into(),
            headers: HashMap::new(),
            body: Vec::new(),
            json_error: None,
            timeout: Some(Duration::from_secs(timeout_secs)),
            retries: 0,
            retry_delay: Duration::from_millis(retry_delay_ms),
        }
    }

    pub fn with_token(self, token: impl Into<String>) -> Self {
        self.with_header("Authorization", format!("Bearer {}", token.into()))
    }

    pub fn with_basic_auth(self, username: &str, password: Option<&str>) -> Self {
        use base64::engine::general_purpose::STANDARD as BASE64;
        use base64::Engine;
        let pass = password.unwrap_or("");
        let raw = format!("{username}:{pass}");
        let encoded = BASE64.encode(raw.as_bytes());
        self.with_header("Authorization", format!("Basic {encoded}"))
    }

    pub fn with_w3c_trace(mut self, ctx: &syathir_core::W3cTraceContext) -> Self {
        let child = ctx.child();
        self.headers
            .insert("traceparent".to_string(), child.to_traceparent());
        if let Some(ref ts) = child.tracestate {
            self.headers.insert("tracestate".to_string(), ts.clone());
        }
        self.headers
            .insert(syathir_core::HEADER_REQUEST_ID.to_string(), child.trace_id);
        self
    }

    pub fn with_baggage(mut self, baggage: &syathir_core::W3cBaggage) -> Self {
        if !baggage.is_empty() {
            self.headers
                .insert("baggage".to_string(), baggage.to_header_value());
        }
        self
    }

    pub fn with_idempotency_key(self, key: impl Into<String>) -> Self {
        self.with_header("Idempotency-Key", key.into())
    }

    pub fn with_priority(self, urgency: u8, incremental: bool) -> Self {
        let u = urgency.min(7);
        let val = if incremental {
            format!("u={u}, i")
        } else {
            format!("u={u}")
        };
        self.with_header("Priority", val)
    }

    pub fn with_header(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(key.into(), value.into());
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    pub fn retry(mut self, times: usize, delay: Duration) -> Self {
        self.retries = times;
        self.retry_delay = delay;
        self
    }

    pub fn query(mut self, key: &str, val: &str) -> Self {
        let (base, fragment) = match self.url.split_once('#') {
            Some((b, f)) => (b, Some(f)),
            None => (self.url.as_str(), None),
        };
        let sep = if base.contains('?') { '&' } else { '?' };
        let encoded_key = urlencoding::encode(key);
        let encoded_val = urlencoding::encode(val);
        self.url = match fragment {
            Some(frag) => format!("{base}{sep}{encoded_key}={encoded_val}#{frag}"),
            None => format!("{base}{sep}{encoded_key}={encoded_val}"),
        };
        self
    }

    pub fn json<T: Serialize>(mut self, value: &T) -> Self {
        self.headers
            .insert("Content-Type".to_string(), "application/json".to_string());
        match serde_json::to_vec(value) {
            Ok(bytes) => {
                self.body = bytes;
                self.json_error = None;
            }
            Err(e) => {
                self.body.clear();
                self.json_error = Some(e.to_string());
            }
        }
        self
    }

    pub fn form(mut self, pairs: &[(&str, &str)]) -> Self {
        self.headers.insert(
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        );
        let encoded: Vec<String> = pairs
            .iter()
            .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
            .collect();
        self.body = encoded.join("&").into_bytes();
        self
    }

    pub fn body(mut self, body: Vec<u8>) -> Self {
        self.body = body;
        self
    }

    pub async fn send(self) -> Result<HttpResponse, HttpClientError> {
        if let Some(err) = self.json_error {
            return Err(HttpClientError::Serialization(err));
        }

        struct CircuitBreakerGuard<'a> {
            cb: &'a CircuitBreaker,
            armed: bool,
        }
        impl Drop for CircuitBreakerGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    self.cb.record_failure();
                }
            }
        }

        let mut cb_guard = if let Some(ref cb) = self.client.circuit_breaker {
            if !cb.allow() {
                return Err(HttpClientError::Network("Circuit breaker is open".into()));
            }
            Some(CircuitBreakerGuard { cb, armed: true })
        } else {
            None
        };
        let mut attempts = 0;
        let max_attempts = self.retries.saturating_add(1);

        loop {
            attempts += 1;
            let result = self.execute_once().await;

            match result {
                Ok(resp) => {
                    let retryable = resp.status == 429 || resp.status >= 500;
                    if !retryable || attempts >= max_attempts {
                        if let Some(ref mut g) = cb_guard {
                            g.armed = false;
                            if resp.status >= 500 {
                                g.cb.record_failure();
                            } else {
                                g.cb.record_success();
                            }
                        }
                        return Ok(resp);
                    }
                    let shift = (attempts - 1).min(6) as u32;
                    let backoff = self.retry_delay.saturating_mul(1u32 << shift);
                    tokio::time::sleep(backoff).await;
                }
                Err(err) if !err.is_retryable() => {
                    if let Some(ref mut g) = cb_guard {
                        g.armed = false;
                        if matches!(
                            err,
                            HttpClientError::BlockedUrl(_) | HttpClientError::ClientBuild(_)
                        ) {
                            g.cb.release_half_open();
                        } else {
                            g.cb.record_failure();
                        }
                    }
                    return Err(err);
                }
                Err(err) if attempts >= max_attempts => {
                    if let Some(ref mut g) = cb_guard {
                        g.armed = false;
                        g.cb.record_failure();
                    }
                    return Err(err);
                }
                Err(_) => {
                    let shift = (attempts - 1).min(6) as u32;
                    let backoff = self.retry_delay.saturating_mul(1u32 << shift);
                    tokio::time::sleep(backoff).await;
                }
            }
        }
    }

    async fn execute_once(&self) -> Result<HttpResponse, HttpClientError> {
        if let Some(fake) = &self.client.fake {
            let req = RecordedRequest {
                method: self.method.clone(),
                url: self.url.clone(),
                headers: self.headers.clone(),
                body: self.body.clone(),
            };
            return fake.handle(req);
        }

        if !self.client.allow_private_ips {
            if let Err(e) = syathir_core::proxy::validate_outbound_url(&self.url) {
                return Err(HttpClientError::BlockedUrl(e.to_string()));
            }
        }

        let method = match self.method.as_str() {
            "GET" => reqwest::Method::GET,
            "POST" => reqwest::Method::POST,
            "PUT" => reqwest::Method::PUT,
            "PATCH" => reqwest::Method::PATCH,
            "DELETE" => reqwest::Method::DELETE,
            _ => reqwest::Method::GET,
        };

        let http_client = if has_sensitive_headers(&self.headers) {
            self.client
                .inner_no_cross_origin_redirect
                .as_ref()
                .map_err(|e| HttpClientError::ClientBuild(e.clone()))?
        } else {
            self.client
                .inner
                .as_ref()
                .map_err(|e| HttpClientError::ClientBuild(e.clone()))?
        };
        let mut req_builder = http_client.request(method, &self.url);

        for (k, v) in &self.headers {
            req_builder = req_builder.header(k, v);
        }

        if let Some(t) = self.timeout {
            req_builder = req_builder.timeout(t);
        }

        if !self.body.is_empty() {
            req_builder = req_builder.body(self.body.clone());
        }

        let resp = req_builder.send().await.map_err(|e| {
            if e.is_timeout() {
                HttpClientError::Timeout(self.timeout.unwrap_or_default())
            } else if e.is_redirect() {
                HttpClientError::BlockedUrl(e.without_url().to_string())
            } else {
                HttpClientError::Network(e.without_url().to_string())
            }
        })?;

        let status = resp.status().as_u16();
        let mut headers = HashMap::new();
        for (k, v) in resp.headers() {
            if let Ok(v_str) = v.to_str() {
                headers.insert(k.as_str().to_string(), v_str.to_string());
            }
        }

        let max_body_bytes =
            syathir_core::env_parse("HTTP_CLIENT_MAX_BODY_BYTES", 32usize * 1024 * 1024)
                .unwrap_or(32 * 1024 * 1024)
                .max(1024);
        if let Some(cl) = resp.content_length() {
            if cl as usize > max_body_bytes {
                return Err(HttpClientError::ResponseTooLarge(format!(
                    "Response body ({cl} bytes) exceeds HTTP_CLIENT_MAX_BODY_BYTES ({max_body_bytes})"
                )));
            }
        }
        let mut resp = resp;
        let mut body = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| HttpClientError::Network(e.without_url().to_string()))?
        {
            if body.len().saturating_add(chunk.len()) > max_body_bytes {
                return Err(HttpClientError::ResponseTooLarge(format!(
                    "Response body exceeded HTTP_CLIENT_MAX_BODY_BYTES ({max_body_bytes})"
                )));
            }
            body.extend_from_slice(&chunk);
        }

        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

pub struct Http;

impl Http {
    fn shared_client() -> HttpClient {
        static SHARED: std::sync::OnceLock<HttpClient> = std::sync::OnceLock::new();
        SHARED.get_or_init(HttpClient::new).clone()
    }

    pub fn get(url: impl Into<String>) -> RequestBuilder {
        Self::shared_client().get(url)
    }

    pub fn post(url: impl Into<String>) -> RequestBuilder {
        Self::shared_client().post(url)
    }

    pub fn put(url: impl Into<String>) -> RequestBuilder {
        Self::shared_client().put(url)
    }

    pub fn delete(url: impl Into<String>) -> RequestBuilder {
        Self::shared_client().delete(url)
    }

    pub fn fake() -> (HttpClient, Arc<HttpFake>) {
        HttpClient::fake()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[tokio::test]
    async fn test_http_client_with_fake_and_assertions() {
        let (client, fake) = HttpClient::fake();

        fake.stub(
            "api.example.com/orders*",
            HttpResponse::json(&serde_json::json!({ "id": 42, "status": "shipped" }), 200),
        );

        let res = client
            .post("https://api.example.com/orders")
            .with_token("secret-token-123")
            .json(&serde_json::json!({ "item": "laptop" }))
            .send()
            .await
            .unwrap();

        assert_eq!(res.status(), 200);
        let val: Value = res.json_body().unwrap();
        assert_eq!(val["id"], 42);

        fake.assert_sent(|r| r.url.contains("orders") && r.has_header("authorization"));
        fake.assert_sent_times("api.example.com/orders*", 1);
        fake.assert_not_sent("api.stripe.com/*");
    }

    #[tokio::test]
    async fn test_http_fake_unmatched_returns_error() {
        let (client, _fake) = HttpClient::fake();
        let res = client.get("https://unregistered-endpoint.org").send().await;
        assert!(matches!(res, Err(HttpClientError::StubNotFound { .. })));
    }

    #[tokio::test]
    async fn test_http_client_propagates_json_serialization_error() {
        struct FailingSerialize;
        impl Serialize for FailingSerialize {
            fn serialize<S: serde::Serializer>(&self, _s: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("cannot serialize"))
            }
        }

        let (client, fake) = HttpClient::fake();
        let err = client
            .post("https://api.example.com/fail")
            .json(&FailingSerialize)
            .send()
            .await
            .unwrap_err();
        assert!(matches!(err, HttpClientError::Serialization(_)));
        fake.assert_nothing_sent();
    }

    #[tokio::test]
    async fn test_http_client_w3c_trace_and_baggage_propagation() {
        let (client, fake) = HttpClient::fake();
        fake.stub("api.service.internal/*", HttpResponse::empty(200));

        let root_trace = syathir_core::W3cTraceContext::new_root();
        let mut baggage = syathir_core::W3cBaggage::new();
        baggage.insert("tenantId", "tenant_99");

        let _ = client
            .get("https://api.service.internal/data")
            .with_w3c_trace(&root_trace)
            .with_baggage(&baggage)
            .with_idempotency_key("idem-key-abc")
            .with_priority(1, true)
            .send()
            .await
            .unwrap();

        fake.assert_sent(|r| {
            let tp = r.header("traceparent").unwrap_or("");
            let bg = r.header("baggage").unwrap_or("");
            let xreq = r.header("request-id").unwrap_or("");
            let idem = r.header("idempotency-key").unwrap_or("");
            let priority = r.header("priority").unwrap_or("");

            tp.starts_with(&format!("00-{}-", root_trace.trace_id))
                && bg.contains("tenantId=tenant_99")
                && xreq == root_trace.trace_id
                && idem == "idem-key-abc"
                && priority == "u=1, i"
        });
    }

    #[tokio::test]
    async fn test_circuit_breaker_opens_and_recovers() {
        let cb = CircuitBreaker::new(2, Duration::from_millis(20));
        assert_eq!(cb.state(), CircuitState::Closed);

        assert!(cb.call(async { Err::<(), _>("timeout 1") }).await.is_err());
        assert_eq!(cb.state(), CircuitState::Closed);

        assert!(cb.call(async { Err::<(), _>("timeout 2") }).await.is_err());
        assert_eq!(cb.state(), CircuitState::Open);
        assert!(!cb.allow());

        let blocked = cb.call(async { Ok::<_, &str>(123) }).await.unwrap_err();
        assert!(blocked.contains("Circuit breaker is open"));

        tokio::time::sleep(Duration::from_millis(25)).await;
        assert_eq!(cb.state(), CircuitState::HalfOpen);
        let ok = cb.call(async { Ok::<_, &str>(42) }).await.unwrap();
        assert_eq!(ok, 42);
        assert_eq!(cb.state(), CircuitState::Closed);
    }

    #[test]
    fn test_http_client_non_retryable_errors_and_sensitive_headers() {
        assert!(!HttpClientError::BlockedUrl("ssrf".into()).is_retryable());
        assert!(!HttpClientError::ResponseTooLarge("too big".into()).is_retryable());
        assert!(HttpClientError::Network("conn reset".into()).is_retryable());

        assert!(is_sensitive_header("Authorization"));
        assert!(is_sensitive_header("Cookie"));
        assert!(is_sensitive_header("Proxy-Authorization"));
        assert!(is_sensitive_header("X-Api-Key"));
        assert!(is_sensitive_header("Api-Key"));
        assert!(is_sensitive_header("Webhook-Signature"));
        assert!(is_sensitive_header("X-Webhook-Signature"));
        assert!(!is_sensitive_header("Accept"));

        let a = reqwest::Url::parse("https://api.example.com/v1").unwrap();
        let b = reqwest::Url::parse("https://api.example.com:443/v2").unwrap();
        let c = reqwest::Url::parse("https://evil.example.net/steal").unwrap();
        assert!(same_origin(&a, &b));
        assert!(!same_origin(&a, &c));
    }

    #[tokio::test]
    async fn test_http_client_try_new_and_build_error_fails_closed() {
        assert!(HttpClient::try_new().is_ok());
        assert!(!HttpClientError::ClientBuild("bad tls".into()).is_retryable());

        let cb = Arc::new(CircuitBreaker::new(1, Duration::from_secs(60)));
        let broken = HttpClient {
            inner: Err("simulated build error".into()),
            inner_no_cross_origin_redirect: Err("simulated build error".into()),
            fake: None,
            allow_private_ips: false,
            circuit_breaker: Some(cb.clone()),
        };

        let err = broken.get("https://example.com").send().await.unwrap_err();
        assert!(matches!(err, HttpClientError::ClientBuild(_)));
        assert_eq!(cb.state(), CircuitState::Closed);
    }

    #[tokio::test]
    async fn test_circuit_breaker_half_open_does_not_deadlock_on_blocked_url() {
        let cb = Arc::new(CircuitBreaker::new(1, Duration::from_millis(15)));
        cb.record_failure();
        assert_eq!(cb.state(), CircuitState::Open);

        tokio::time::sleep(Duration::from_millis(25)).await;
        assert_eq!(cb.state(), CircuitState::HalfOpen);

        let client = HttpClient::new().with_circuit_breaker(cb.clone());
        let err = client
            .get("http://127.0.0.1/internal")
            .send()
            .await
            .unwrap_err();
        assert!(matches!(err, HttpClientError::BlockedUrl(_)));
        assert_eq!(cb.state(), CircuitState::HalfOpen);
        assert!(
            cb.allow(),
            "HalfOpen probe slot must be released after BlockedUrl"
        );
        cb.record_success();
        assert_eq!(cb.state(), CircuitState::Closed);
    }

    #[test]
    fn test_query_preserves_url_fragment() {
        let client = HttpClient::new();
        let req = client
            .get("https://example.com/docs#section")
            .query("lang", "en")
            .query("v", "2");
        assert_eq!(req.url, "https://example.com/docs?lang=en&v=2#section");
    }
}
