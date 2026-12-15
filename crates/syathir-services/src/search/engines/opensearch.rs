use async_trait::async_trait;
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use syathir_core::{Result, SyathirError};

use crate::search::document::SearchDocument;
use crate::search::engine::SearchEngine;
use crate::search::engines::elasticsearch::{
    redact_err, validate_es_field, validate_es_index, validate_es_scope_key, ElasticsearchAuth,
    ElasticsearchEngine,
};
use crate::search::query::{RawSearchResult, SearchQuery};

type HmacSha256 = Hmac<Sha256>;

pub const DEFAULT_OPENSEARCH_TIMEOUT_SECS: u64 = 15;
pub const DEFAULT_OPENSEARCH_MAX_RETRIES: usize = 3;

#[derive(Clone, Debug, Default)]
pub enum OpenSearchAuth {
    #[default]
    None,
    ApiKey(String),
    Bearer(String),
    Basic {
        user: String,
        password: String,
    },
    /// AWS Signature Version 4 (for Amazon OpenSearch Service / OpenSearch Serverless).
    /// `service` is typically `"es"` (managed) or `"aoss"` (Serverless).
    AwsSigV4 {
        access_key: String,
        secret_key: String,
        session_token: Option<String>,
        region: String,
        service: String,
    },
}

impl From<OpenSearchAuth> for ElasticsearchAuth {
    fn from(auth: OpenSearchAuth) -> Self {
        match auth {
            OpenSearchAuth::None | OpenSearchAuth::AwsSigV4 { .. } => ElasticsearchAuth::None,
            OpenSearchAuth::ApiKey(k) => ElasticsearchAuth::ApiKey(k),
            OpenSearchAuth::Bearer(t) => ElasticsearchAuth::Bearer(t),
            OpenSearchAuth::Basic { user, password } => ElasticsearchAuth::Basic { user, password },
        }
    }
}

fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 429 | 502 | 503 | 504)
}

fn utc_amz_timestamps(unix_secs: u64) -> (String, String) {
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3600;
    let min = (secs_of_day % 3600) / 60;
    let sec = secs_of_day % 60;

    // Howard Hinnant civil_from_days algorithm (no external chrono required).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    let date_stamp = format!("{year:04}{m:02}{d:02}");
    let amz_date = format!("{date_stamp}T{hour:02}{min:02}{sec:02}Z");
    (date_stamp, amz_date)
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let mut mac = HmacSha256::new_from_slice(key)
        .map_err(|e| SyathirError::Internal(format!("SigV4 HMAC init failed: {e}")))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().to_vec())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sign_aws_sigv4(
    method: &str,
    host_header: &str,
    path_and_query: &str,
    payload: &[u8],
    access_key: &str,
    secret_key: &str,
    session_token: Option<&str>,
    region: &str,
    service: &str,
    unix_secs: u64,
) -> Result<Vec<(String, String)>> {
    let (date_stamp, amz_date) = utc_amz_timestamps(unix_secs);
    let (canonical_uri, raw_query) = match path_and_query.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path_and_query, ""),
    };
    let canonical_uri = if canonical_uri.is_empty() { "/" } else { canonical_uri };

    let mut query_pairs: Vec<(&str, &str)> = raw_query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|kv| kv.split_once('=').unwrap_or((kv, "")))
        .collect();
    query_pairs.sort();
    let canonical_query: String = query_pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");

    let payload_hash = hex::encode(Sha256::digest(payload));

    let mut canonical_headers = format!(
        "host:{host_header}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n"
    );
    let mut signed_headers = "host;x-amz-content-sha256;x-amz-date".to_string();
    if let Some(tok) = session_token {
        canonical_headers.push_str(&format!("x-amz-security-token:{tok}\n"));
        signed_headers.push_str(";x-amz-security-token");
    }

    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let canonical_request_hash = hex::encode(Sha256::digest(canonical_request.as_bytes()));

    let credential_scope = format!("{date_stamp}/{region}/{service}/aws4_request");
    let string_to_sign =
        format!("AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{canonical_request_hash}");

    let k_date = hmac_sha256(format!("AWS4{secret_key}").as_bytes(), date_stamp.as_bytes())?;
    let k_region = hmac_sha256(&k_date, region.as_bytes())?;
    let k_service = hmac_sha256(&k_region, service.as_bytes())?;
    let k_signing = hmac_sha256(&k_service, b"aws4_request")?;
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes())?);

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );

    let mut out = vec![
        ("x-amz-date".to_string(), amz_date),
        ("x-amz-content-sha256".to_string(), payload_hash),
        ("Authorization".to_string(), authorization),
    ];
    if let Some(tok) = session_token {
        out.push(("x-amz-security-token".to_string(), tok.to_string()));
    }
    Ok(out)
}

#[derive(Clone)]
pub struct OpenSearchEngine {
    inner: ElasticsearchEngine,
    auth: OpenSearchAuth,
    timeout: Duration,
    tls_insecure: bool,
    max_retries: usize,
}

impl OpenSearchEngine {
    pub fn new(host: impl Into<String>, auth: OpenSearchAuth) -> Self {
        let timeout = Duration::from_secs(
            syathir_core::env_parse("OPENSEARCH_TIMEOUT_SECS", DEFAULT_OPENSEARCH_TIMEOUT_SECS)
                .unwrap_or(DEFAULT_OPENSEARCH_TIMEOUT_SECS),
        );
        let max_retries = syathir_core::env_parse(
            "OPENSEARCH_MAX_RETRIES",
            DEFAULT_OPENSEARCH_MAX_RETRIES,
        )
        .unwrap_or(DEFAULT_OPENSEARCH_MAX_RETRIES)
        .max(1);
        let es_auth: ElasticsearchAuth = auth.clone().into();
        Self {
            inner: ElasticsearchEngine::new(host, es_auth).with_timeout(timeout),
            auth,
            timeout,
            tls_insecure: false,
            max_retries,
        }
    }

    pub fn with_api_key(host: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self::new(host, OpenSearchAuth::ApiKey(api_key.into()))
    }

    pub fn with_bearer(host: impl Into<String>, token: impl Into<String>) -> Self {
        Self::new(host, OpenSearchAuth::Bearer(token.into()))
    }

    pub fn with_basic_auth(
        host: impl Into<String>,
        user: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self::new(
            host,
            OpenSearchAuth::Basic {
                user: user.into(),
                password: password.into(),
            },
        )
    }

    /// Create an OpenSearch engine authenticated with AWS Signature Version 4.
    /// Use `service = "es"` for managed Amazon OpenSearch Service or `"aoss"` for Serverless.
    pub fn with_aws_sigv4(
        host: impl Into<String>,
        access_key: impl Into<String>,
        secret_key: impl Into<String>,
        session_token: Option<String>,
        region: impl Into<String>,
        service: impl Into<String>,
    ) -> Self {
        Self::new(
            host,
            OpenSearchAuth::AwsSigV4 {
                access_key: access_key.into(),
                secret_key: secret_key.into(),
                session_token,
                region: region.into(),
                service: service.into(),
            },
        )
    }

    pub fn from_config(config: &syathir_core::config::SearchConfig) -> Self {
        let auth = if let (Ok(region), Ok(ak), Ok(sk)) = (
            std::env::var("OPENSEARCH_AWS_REGION"),
            std::env::var("AWS_ACCESS_KEY_ID"),
            std::env::var("AWS_SECRET_ACCESS_KEY"),
        ) {
            if !region.trim().is_empty() && !ak.trim().is_empty() && !sk.trim().is_empty() {
                OpenSearchAuth::AwsSigV4 {
                    access_key: ak,
                    secret_key: sk,
                    session_token: std::env::var("AWS_SESSION_TOKEN")
                        .ok()
                        .filter(|s| !s.trim().is_empty()),
                    region,
                    service: syathir_core::env_or("OPENSEARCH_AWS_SERVICE", "es"),
                }
            } else {
                OpenSearchAuth::None
            }
        } else if let Some(ref key) = config.opensearch_api_key {
            if key.starts_with("Bearer ") {
                OpenSearchAuth::Bearer(key.trim_start_matches("Bearer ").to_string())
            } else {
                OpenSearchAuth::ApiKey(key.clone())
            }
        } else if let (Some(ref user), Some(ref pass)) =
            (&config.opensearch_user, &config.opensearch_password)
        {
            OpenSearchAuth::Basic {
                user: user.clone(),
                password: pass.clone(),
            }
        } else {
            OpenSearchAuth::None
        };
        let mut engine = Self::new(&config.opensearch_url, auth);
        if config.opensearch_tls_insecure {
            engine = engine.with_insecure_tls(true);
        }
        engine
    }

    /// Allow self-signed TLS certificates (useful for OpenSearch's default HTTPS dev containers).
    /// Do NOT enable in production unless connecting over a private trusted network.
    pub fn with_insecure_tls(mut self, allow_insecure: bool) -> Self {
        self.tls_insecure = allow_insecure;
        let pool_idle: usize = syathir_core::env_parse("SEARCH_HTTP_POOL_IDLE", 16).unwrap_or(16);
        let mut builder = reqwest::Client::builder()
            .timeout(self.timeout)
            .pool_max_idle_per_host(pool_idle);
        if allow_insecure {
            builder = builder.danger_accept_invalid_certs(true);
        }
        if let Ok(client) = builder.build() {
            self.inner = self.inner.with_client(client);
        }
        self
    }

    pub fn with_max_retries(mut self, max_retries: usize) -> Self {
        self.max_retries = max_retries.max(1);
        self
    }

    pub fn with_scope_fields<I, S>(mut self, fields: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.inner = self.inner.with_scope_fields(fields);
        self
    }

    pub fn with_refresh(mut self, refresh: impl Into<String>) -> Self {
        self.inner = self.inner.with_refresh(refresh);
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        let tls_insecure = self.tls_insecure;
        self.with_insecure_tls(tls_insecure)
    }

    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.inner = self.inner.with_client(client);
        self
    }

    fn host_header(&self) -> String {
        let stripped = self
            .inner
            .host()
            .strip_prefix("https://")
            .or_else(|| self.inner.host().strip_prefix("http://"))
            .unwrap_or(self.inner.host());
        stripped
            .split('/')
            .next()
            .unwrap_or(stripped)
            .to_string()
    }

    async fn send_with_retry(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&[u8]>,
        content_type: Option<&str>,
        op: &str,
    ) -> Result<(reqwest::StatusCode, String)> {
        let max_attempts = self.max_retries.max(1);
        let mut last_err = String::new();
        let payload = body.unwrap_or(&[]);

        for attempt in 0..max_attempts {
            let mut req = if matches!(self.auth, OpenSearchAuth::AwsSigV4 { .. }) {
                let url = format!("{}{}", self.inner.host(), path);
                let mut r = self.inner.client().request(method.clone(), url);
                if let OpenSearchAuth::AwsSigV4 {
                    ref access_key,
                    ref secret_key,
                    ref session_token,
                    ref region,
                    ref service,
                } = self.auth
                {
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let sig_headers = sign_aws_sigv4(
                        method.as_str(),
                        &self.host_header(),
                        path,
                        payload,
                        access_key,
                        secret_key,
                        session_token.as_deref(),
                        region,
                        service,
                        now,
                    )?;
                    for (k, v) in sig_headers {
                        r = r.header(k, v);
                    }
                }
                r
            } else {
                self.inner.request(method.clone(), path)
            };

            if let Some(ct) = content_type {
                req = req.header("Content-Type", ct);
            }
            if let Some(b) = body {
                req = req.body(b.to_vec());
            }

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    if !is_retryable_status(status) || attempt + 1 >= max_attempts {
                        return Ok((status, text));
                    }
                    last_err = format!("OpenSearch {op} HTTP {}: {text}", status.as_u16());
                }
                Err(e) => {
                    last_err = format!("OpenSearch {op} failed: {}", redact_err(&e));
                    if attempt + 1 >= max_attempts {
                        return Err(SyathirError::Internal(last_err));
                    }
                }
            }

            let backoff_ms = 100u64.saturating_mul(1u64 << attempt.min(5));
            tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
        }

        Err(SyathirError::Internal(last_err))
    }

    async fn send_json_with_retry(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        op: &str,
    ) -> Result<Value> {
        let encoded = match body {
            Some(v) => Some(serde_json::to_vec(v).map_err(|e| {
                SyathirError::Validation(format!("OpenSearch {op} JSON encode error: {e}"))
            })?),
            None => None,
        };
        let ct = encoded.as_ref().map(|_| "application/json");
        let (status, text) = self
            .send_with_retry(method, path, encoded.as_deref(), ct, op)
            .await?;
        let parsed: Value = serde_json::from_str(&text).map_err(|e| {
            SyathirError::Internal(format!(
                "OpenSearch {op} decode error (HTTP {}): {e}",
                status.as_u16()
            ))
        })?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch {op} HTTP {}: {parsed}",
                status.as_u16()
            )));
        }
        Ok(parsed)
    }

    pub async fn ping(&self) -> Result<()> {
        let (status, text) = self
            .send_with_retry(reqwest::Method::GET, "/", None, None, "ping")
            .await?;
        if status.is_success() {
            Ok(())
        } else {
            Err(SyathirError::Internal(format!(
                "OpenSearch ping returned HTTP {}: {text}",
                status.as_u16()
            )))
        }
    }

    pub async fn cluster_health(&self) -> Result<Value> {
        self.send_json_with_retry(reqwest::Method::GET, "/_cluster/health", None, "cluster_health")
            .await
    }

    pub async fn create_index(&self, index: &str, body: Value) -> Result<()> {
        let idx = validate_es_index(index)?;
        let encoded = serde_json::to_vec(&body)
            .map_err(|e| SyathirError::Validation(format!("OpenSearch create_index encode: {e}")))?;
        let (status, text) = self
            .send_with_retry(
                reqwest::Method::PUT,
                &format!("/{idx}"),
                Some(&encoded),
                Some("application/json"),
                "create_index",
            )
            .await?;
        if status.is_success()
            || (status.as_u16() == 400
                && (text.contains("resource_already_exists_exception")
                    || !text.contains("\"error\"")))
        {
            return Ok(());
        }
        Err(SyathirError::Internal(format!(
            "OpenSearch create_index HTTP {}: {text}",
            status.as_u16()
        )))
    }

    pub async fn delete_index(&self, index: &str) -> Result<()> {
        let idx = validate_es_index(index)?;
        let (status, text) = self
            .send_with_retry(
                reqwest::Method::DELETE,
                &format!("/{idx}"),
                None,
                None,
                "delete_index",
            )
            .await?;
        if status.is_success() || status.as_u16() == 404 {
            Ok(())
        } else {
            Err(SyathirError::Internal(format!(
                "OpenSearch delete_index HTTP {}: {text}",
                status.as_u16()
            )))
        }
    }

    pub async fn put_mapping(&self, index: &str, mapping: Value) -> Result<Value> {
        let idx = validate_es_index(index)?;
        self.send_json_with_retry(
            reqwest::Method::PUT,
            &format!("/{idx}/_mapping"),
            Some(&mapping),
            "put_mapping",
        )
        .await
    }

    pub async fn get_mapping(&self, index: &str) -> Result<Value> {
        let idx = validate_es_index(index)?;
        self.send_json_with_retry(
            reqwest::Method::GET,
            &format!("/{idx}/_mapping"),
            None,
            "get_mapping",
        )
        .await
    }

    pub async fn set_alias(&self, index: &str, alias: &str) -> Result<Value> {
        let idx = validate_es_index(index)?;
        let al = validate_es_index(alias)?;
        let payload = json!({
            "actions": [
                { "add": { "index": idx, "alias": al } }
            ]
        });
        self.send_json_with_retry(reqwest::Method::POST, "/_aliases", Some(&payload), "set_alias")
            .await
    }

    pub async fn remove_alias(&self, index: &str, alias: &str) -> Result<Value> {
        let idx = validate_es_index(index)?;
        let al = validate_es_index(alias)?;
        let payload = json!({
            "actions": [
                { "remove": { "index": idx, "alias": al } }
            ]
        });
        self.send_json_with_retry(
            reqwest::Method::POST,
            "/_aliases",
            Some(&payload),
            "remove_alias",
        )
        .await
    }

    /// Atomically switch `alias` from `old_index` to `new_index` in a single `/_aliases` call
    /// for zero-downtime reindexing.
    pub async fn swap_alias(
        &self,
        old_index: &str,
        new_index: &str,
        alias: &str,
    ) -> Result<Value> {
        let old_idx = validate_es_index(old_index)?;
        let new_idx = validate_es_index(new_index)?;
        let al = validate_es_index(alias)?;
        let payload = json!({
            "actions": [
                { "remove": { "index": old_idx, "alias": al } },
                { "add": { "index": new_idx, "alias": al } }
            ]
        });
        self.send_json_with_retry(
            reqwest::Method::POST,
            "/_aliases",
            Some(&payload),
            "swap_alias",
        )
        .await
    }

    pub async fn reindex(&self, source_index: &str, dest_index: &str) -> Result<Value> {
        let src = validate_es_index(source_index)?;
        let dst = validate_es_index(dest_index)?;
        let payload = json!({
            "source": { "index": src },
            "dest": { "index": dst }
        });
        self.send_json_with_retry(
            reqwest::Method::POST,
            "/_reindex?refresh=true",
            Some(&payload),
            "reindex",
        )
        .await
    }

    pub async fn count(&self, index: &str, query: Option<Value>) -> Result<u64> {
        let idx = validate_es_index(index)?;
        let body = query.map(|q| json!({ "query": q }));
        let resp = self
            .send_json_with_retry(
                reqwest::Method::POST,
                &format!("/{idx}/_count"),
                body.as_ref(),
                "count",
            )
            .await?;
        Ok(resp.get("count").and_then(|v| v.as_u64()).unwrap_or(0))
    }

    pub async fn search_raw(&self, index: &str, dsl: Value) -> Result<Value> {
        let idx = validate_es_index(index)?;
        self.send_json_with_retry(
            reqwest::Method::POST,
            &format!("/{idx}/_search"),
            Some(&dsl),
            "search_raw",
        )
        .await
    }

    pub async fn bulk_raw(&self, ndjson: String) -> Result<Value> {
        let (status, text) = self
            .send_with_retry(
                reqwest::Method::POST,
                "/_bulk?refresh=wait_for",
                Some(ndjson.as_bytes()),
                Some("application/x-ndjson"),
                "bulk_raw",
            )
            .await?;
        let parsed: Value = serde_json::from_str(&text)
            .map_err(|e| SyathirError::Internal(format!("OpenSearch bulk_raw decode error: {e}")))?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch bulk_raw HTTP {}: {parsed}",
                status.as_u16()
            )));
        }
        Ok(parsed)
    }

    /// Create a Point-in-Time (PIT) snapshot for deep pagination (`search_after` > 10,000 docs).
    /// Returns the `pit_id`.
    pub async fn create_pit(&self, index: &str, keep_alive: &str) -> Result<String> {
        let idx = validate_es_index(index)?;
        let ka = keep_alive.trim();
        if ka.is_empty() || !ka.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(SyathirError::Validation(format!(
                "Invalid OpenSearch PIT keep_alive '{keep_alive}' (expected e.g. '2m')"
            )));
        }
        let body = self
            .send_json_with_retry(
                reqwest::Method::POST,
                &format!("/{idx}/_search/point_in_time?keep_alive={ka}"),
                None,
                "create_pit",
            )
            .await?;
        body.get("pit_id")
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .ok_or_else(|| {
                SyathirError::Internal(format!("OpenSearch create_pit missing pit_id: {body}"))
            })
    }

    /// Close and release a Point-in-Time (PIT) snapshot.
    pub async fn delete_pit(&self, pit_id: &str) -> Result<Value> {
        let payload = json!({ "pit_id": [pit_id] });
        self.send_json_with_retry(
            reqwest::Method::DELETE,
            "/_search/point_in_time",
            Some(&payload),
            "delete_pit",
        )
        .await
    }

    /// Execute a deep-pagination `search_after` query using a Point-in-Time (`pit_id`).
    pub async fn search_after(
        &self,
        pit_id: &str,
        keep_alive: &str,
        query: Value,
        sort: Value,
        search_after: Option<Vec<Value>>,
        size: usize,
    ) -> Result<Value> {
        let mut dsl = serde_json::Map::new();
        dsl.insert("size".into(), json!(size.max(1)));
        dsl.insert("query".into(), query);
        dsl.insert("sort".into(), sort);
        dsl.insert(
            "pit".into(),
            json!({ "id": pit_id, "keep_alive": keep_alive }),
        );
        if let Some(after) = search_after {
            dsl.insert("search_after".into(), Value::Array(after));
        }
        self.send_json_with_retry(
            reqwest::Method::POST,
            "/_search",
            Some(&Value::Object(dsl)),
            "search_after",
        )
        .await
    }

    /// Build an OpenSearch native `knn` query DSL body (for vector / semantic / RAG search).
    pub fn build_knn_dsl(
        vector_field: &str,
        vector: &[f32],
        k: usize,
        filter: Option<Value>,
    ) -> Result<Value> {
        let field = validate_es_field(vector_field)?;
        if vector.is_empty() {
            return Err(SyathirError::Validation(
                "OpenSearch k-NN query vector cannot be empty".into(),
            ));
        }
        let k = k.max(1);
        let mut knn_obj = serde_json::Map::new();
        knn_obj.insert("vector".into(), json!(vector));
        knn_obj.insert("k".into(), json!(k));
        if let Some(f) = filter {
            knn_obj.insert("filter".into(), f);
        }
        Ok(json!({
            "size": k,
            "query": {
                "knn": {
                    field: Value::Object(knn_obj)
                }
            }
        }))
    }

    /// Execute an OpenSearch native k-NN vector search (supports optional pre-filter for multi-tenant RAG).
    pub async fn knn_search(
        &self,
        index: &str,
        vector_field: &str,
        vector: &[f32],
        k: usize,
        filter: Option<Value>,
    ) -> Result<Value> {
        let dsl = Self::build_knn_dsl(vector_field, vector, k, filter)?;
        self.search_raw(index, dsl).await
    }

    /// Build a Hybrid Search DSL combining BM25 (`multi_match`) and k-NN vector similarity.
    /// If `use_hybrid_clause` is true, wraps both in OpenSearch's `hybrid` query (for use with a
    /// normalization/RRF `search_pipeline`); otherwise combines them in a standard `bool.should`
    /// query that works out-of-the-box without creating a pipeline first.
    #[allow(clippy::too_many_arguments)]
    pub fn build_hybrid_dsl(
        text_fields: &[&str],
        query_text: &str,
        vector_field: &str,
        vector: &[f32],
        k: usize,
        filter: Option<Value>,
        use_hybrid_clause: bool,
    ) -> Result<Value> {
        if text_fields.is_empty() {
            return Err(SyathirError::Validation(
                "OpenSearch hybrid search requires at least one text field".into(),
            ));
        }
        let safe_fields: Vec<&str> = text_fields
            .iter()
            .map(|f| validate_es_field(f))
            .collect::<Result<Vec<_>>>()?;
        let vfield = validate_es_field(vector_field)?;
        if vector.is_empty() {
            return Err(SyathirError::Validation(
                "OpenSearch hybrid search vector cannot be empty".into(),
            ));
        }
        let k = k.max(1);
        let bm25 = json!({
            "multi_match": {
                "query": query_text,
                "fields": safe_fields
            }
        });
        let mut knn_inner = serde_json::Map::new();
        knn_inner.insert("vector".into(), json!(vector));
        knn_inner.insert("k".into(), json!(k));
        if let Some(ref f) = filter {
            knn_inner.insert("filter".into(), f.clone());
        }
        let knn = json!({ "knn": { vfield: Value::Object(knn_inner) } });

        if use_hybrid_clause {
            let bm25_clause = match filter {
                Some(f) => json!({ "bool": { "must": [bm25], "filter": [f] } }),
                None => bm25,
            };
            Ok(json!({
                "size": k,
                "query": {
                    "hybrid": {
                        "queries": [bm25_clause, knn]
                    }
                }
            }))
        } else {
            let mut bool_obj = serde_json::Map::new();
            bool_obj.insert("should".into(), json!([bm25, knn]));
            bool_obj.insert("minimum_should_match".into(), json!(1));
            if let Some(f) = filter {
                bool_obj.insert("filter".into(), json!([f]));
            }
            Ok(json!({
                "size": k,
                "query": {
                    "bool": Value::Object(bool_obj)
                }
            }))
        }
    }

    /// Execute a Hybrid Search (BM25 + k-NN vector). Pass `search_pipeline = Some("my-rrf-pipeline")`
    /// to use OpenSearch's native `hybrid` normalization/RRF pipeline, or `None` for immediate
    /// `bool.should` hybrid scoring without pipeline setup.
    #[allow(clippy::too_many_arguments)]
    pub async fn hybrid_search(
        &self,
        index: &str,
        text_fields: &[&str],
        query_text: &str,
        vector_field: &str,
        vector: &[f32],
        k: usize,
        filter: Option<Value>,
        search_pipeline: Option<&str>,
    ) -> Result<Value> {
        let idx = validate_es_index(index)?;
        let use_pipeline = search_pipeline.is_some();
        let dsl = Self::build_hybrid_dsl(
            text_fields,
            query_text,
            vector_field,
            vector,
            k,
            filter,
            use_pipeline,
        )?;
        let path = if let Some(pipe) = search_pipeline {
            let safe_pipe = validate_es_index(pipe)?;
            format!("/{idx}/_search?search_pipeline={safe_pipe}")
        } else {
            format!("/{idx}/_search")
        };
        self.send_json_with_retry(reqwest::Method::POST, &path, Some(&dsl), "hybrid_search")
            .await
    }

    /// Build a prefix/autocomplete suggestion DSL (`match_phrase_prefix`).
    pub fn build_suggest_dsl(
        field: &str,
        prefix: &str,
        size: usize,
        filter: Option<Value>,
    ) -> Result<Value> {
        let safe_field = validate_es_field(field)?;
        let mut bool_obj = serde_json::Map::new();
        bool_obj.insert(
            "must".into(),
            json!([{ "match_phrase_prefix": { safe_field: { "query": prefix } } }]),
        );
        if let Some(f) = filter {
            bool_obj.insert("filter".into(), json!([f]));
        }
        Ok(json!({
            "size": size.max(1),
            "_source": [safe_field],
            "query": {
                "bool": Value::Object(bool_obj)
            }
        }))
    }

    /// Run an autocomplete / prefix suggestion query and return the matching string values.
    pub async fn suggest(
        &self,
        index: &str,
        field: &str,
        prefix: &str,
        size: usize,
        filter: Option<Value>,
    ) -> Result<Vec<String>> {
        let dsl = Self::build_suggest_dsl(field, prefix, size, filter)?;
        let resp = self.search_raw(index, dsl).await?;
        let mut suggestions = Vec::new();
        if let Some(hits) = resp.pointer("/hits/hits").and_then(|v| v.as_array()) {
            for hit in hits {
                if let Some(val) = hit
                    .pointer(&format!("/_source/{field}"))
                    .and_then(|v| v.as_str())
                {
                    suggestions.push(val.to_string());
                }
            }
        }
        Ok(suggestions)
    }

    /// Execute an OpenSearch SQL plugin query (`POST /_plugins/_sql`).
    pub async fn sql_query(&self, sql: &str) -> Result<Value> {
        self.send_json_with_retry(
            reqwest::Method::POST,
            "/_plugins/_sql",
            Some(&json!({ "query": sql })),
            "sql_query",
        )
        .await
    }

    /// Execute an OpenSearch PPL (Piped Processing Language) query (`POST /_plugins/_ppl`).
    pub async fn ppl_query(&self, ppl: &str) -> Result<Value> {
        self.send_json_with_retry(
            reqwest::Method::POST,
            "/_plugins/_ppl",
            Some(&json!({ "query": ppl })),
            "ppl_query",
        )
        .await
    }
}

#[async_trait]
impl SearchEngine for OpenSearchEngine {
    fn name(&self) -> &'static str {
        "opensearch"
    }

    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult> {
        let idx = validate_es_index(&query.index)?;

        let mut must = Vec::new();
        let term = query.term.trim();
        if !term.is_empty() {
            must.push(json!({
                "simple_query_string": {
                    "query": term,
                    "default_operator": "AND",
                    "flags": "AND|OR|PHRASE|PREFIX",
                    "lenient": true
                }
            }));
        }

        let mut filter = Vec::new();
        for (scope_k, scope_v) in &query.scopes {
            let safe_k = validate_es_scope_key(scope_k)?;
            filter.push(json!({
                "term": { format!("_scopes.{safe_k}.keyword"): scope_v }
            }));
        }
        for (k, v) in &query.filters {
            let safe_k = validate_es_field(k)?;
            let field_key = if v.is_string() {
                format!("{safe_k}.keyword")
            } else {
                safe_k.to_string()
            };
            filter.push(json!({ "term": { field_key: v } }));
        }

        let os_query = if must.is_empty() && filter.is_empty() {
            json!({ "match_all": {} })
        } else {
            json!({ "bool": { "must": must, "filter": filter } })
        };

        let mut body = serde_json::Map::new();
        body.insert("query".into(), os_query);
        body.insert("from".into(), json!(query.offset()));
        body.insert("size".into(), json!(query.per_page));
        body.insert("track_total_hits".into(), json!(true));
        if let Some(ref sort_field) = query.sort_field {
            let safe_sort = validate_es_field(sort_field)?;
            let order = if query.sort_ascending { "asc" } else { "desc" };
            body.insert("sort".into(), json!([{ safe_sort: { "order": order } }]));
        }

        let encoded = serde_json::to_vec(&Value::Object(body))
            .map_err(|e| SyathirError::Validation(format!("OpenSearch search encode: {e}")))?;
        let (status, text) = self
            .send_with_retry(
                reqwest::Method::POST,
                &format!("/{idx}/_search"),
                Some(&encoded),
                Some("application/json"),
                "search",
            )
            .await?;
        if status.as_u16() == 404 {
            return Ok(RawSearchResult::new(Vec::new(), 0, query.page, query.per_page));
        }
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch search HTTP {}: {text}",
                status.as_u16()
            )));
        }
        let payload: Value = serde_json::from_str(&text)
            .map_err(|e| SyathirError::Internal(format!("OpenSearch search decode error: {e}")))?;

        let total = payload
            .pointer("/hits/total/value")
            .and_then(|v| v.as_u64())
            .or_else(|| payload.pointer("/hits/total").and_then(|v| v.as_u64()))
            .unwrap_or(0);

        let mut docs = Vec::new();
        if let Some(hits) = payload.pointer("/hits/hits").and_then(|v| v.as_array()) {
            for hit in hits {
                let id = hit
                    .get("_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let mut fields = hit
                    .get("_source")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                let mut scopes = std::collections::HashMap::new();
                if let Some(Value::Object(raw_scopes)) = fields.remove("_scopes") {
                    for (sk, sv) in raw_scopes {
                        if let Some(s) = sv.as_str() {
                            scopes.insert(sk, s.to_string());
                        }
                    }
                }
                docs.push(SearchDocument { id, fields, scopes });
            }
        }
        Ok(RawSearchResult::new(docs, total, query.page, query.per_page))
    }

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        if docs.is_empty() {
            return Ok(());
        }
        let idx = validate_es_index(index)?;
        let mut ndjson = String::new();
        for doc in docs {
            let meta = json!({ "index": { "_index": idx, "_id": doc.id } });
            let mut src = doc.fields.clone();
            if !doc.scopes.is_empty() {
                let mut sc = serde_json::Map::new();
                for (k, v) in &doc.scopes {
                    let safe_k = validate_es_scope_key(k)?;
                    sc.insert(safe_k.to_string(), Value::String(v.clone()));
                }
                src.insert("_scopes".into(), Value::Object(sc));
            }
            ndjson.push_str(&meta.to_string());
            ndjson.push('\n');
            ndjson.push_str(&Value::Object(src).to_string());
            ndjson.push('\n');
        }
        let body = self.bulk_raw(ndjson).await?;
        if body.get("errors").and_then(|v| v.as_bool()) == Some(true) {
            return Err(SyathirError::Internal(format!(
                "OpenSearch bulk index reported item errors: {body}"
            )));
        }
        Ok(())
    }

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let idx = validate_es_index(index)?;
        let mut ndjson = String::new();
        for id in ids {
            let meta = json!({ "delete": { "_index": idx, "_id": id } });
            ndjson.push_str(&meta.to_string());
            ndjson.push('\n');
        }
        let _ = self.bulk_raw(ndjson).await?;
        Ok(())
    }

    async fn delete_documents_scoped(
        &self,
        index: &str,
        ids: &[String],
        tenant_id: Option<&str>,
    ) -> Result<()> {
        let Some(tid) = tenant_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return self.delete_documents(index, ids).await;
        };
        if ids.is_empty() {
            return Ok(());
        }
        let idx = validate_es_index(index)?;
        let payload = json!({
            "query": {
                "bool": {
                    "filter": [
                        { "ids": { "values": ids } },
                        { "term": { "_scopes.tenant.keyword": tid } }
                    ]
                }
            }
        });
        let encoded = serde_json::to_vec(&payload)
            .map_err(|e| SyathirError::Validation(format!("OpenSearch delete_scoped encode: {e}")))?;
        let (status, text) = self
            .send_with_retry(
                reqwest::Method::POST,
                &format!("/{idx}/_delete_by_query?refresh=true&conflicts=proceed"),
                Some(&encoded),
                Some("application/json"),
                "delete_documents_scoped",
            )
            .await?;
        if status.is_success() || status.as_u16() == 404 {
            Ok(())
        } else {
            Err(SyathirError::Internal(format!(
                "OpenSearch delete_documents_scoped HTTP {}: {text}",
                status.as_u16()
            )))
        }
    }

    async fn flush_index(&self, index: &str) -> Result<()> {
        let idx = validate_es_index(index)?;
        let payload = json!({ "query": { "match_all": {} } });
        let encoded = serde_json::to_vec(&payload)
            .map_err(|e| SyathirError::Validation(format!("OpenSearch flush encode: {e}")))?;
        let (status, text) = self
            .send_with_retry(
                reqwest::Method::POST,
                &format!("/{idx}/_delete_by_query?refresh=true&conflicts=proceed"),
                Some(&encoded),
                Some("application/json"),
                "flush_index",
            )
            .await?;
        if status.is_success() || status.as_u16() == 404 {
            Ok(())
        } else {
            Err(SyathirError::Internal(format!(
                "OpenSearch flush_index HTTP {}: {text}",
                status.as_u16()
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_opensearch_engine_name_and_from_config() {
        let cfg = syathir_core::config::SearchConfig {
            driver: "opensearch".into(),
            opensearch_url: "https://localhost:9200".into(),
            opensearch_user: Some("admin".into()),
            opensearch_password: Some("StrongPass#123".into()),
            opensearch_tls_insecure: true,
            ..Default::default()
        };

        let engine = OpenSearchEngine::from_config(&cfg);
        assert_eq!(engine.name(), "opensearch");
        assert!(engine.tls_insecure);
    }

    #[test]
    fn test_opensearch_knn_dsl_builder_with_filter() {
        let dsl = OpenSearchEngine::build_knn_dsl(
            "embedding",
            &[0.1, 0.2, 0.3],
            5,
            Some(json!({ "term": { "_scopes.tenant.keyword": "t1" } })),
        )
        .expect("valid knn dsl");
        assert_eq!(dsl["size"], 5);
        assert_eq!(dsl["query"]["knn"]["embedding"]["k"], 5);
        assert_eq!(
            dsl["query"]["knn"]["embedding"]["filter"]["term"]["_scopes.tenant.keyword"],
            "t1"
        );
    }

    #[test]
    fn test_opensearch_knn_dsl_rejects_empty_vector_and_bad_field() {
        assert!(OpenSearchEngine::build_knn_dsl("embedding", &[], 5, None).is_err());
        assert!(OpenSearchEngine::build_knn_dsl("_invalid", &[0.1], 5, None).is_err());
    }

    #[test]
    fn test_opensearch_hybrid_and_suggest_dsl_builders() {
        let hybrid_bool = OpenSearchEngine::build_hybrid_dsl(
            &["title", "description"],
            "lakban bening",
            "embedding",
            &[0.5, 0.5, 0.0],
            10,
            Some(json!({ "term": { "_scopes.tenant.keyword": "t1" } })),
            false,
        )
        .expect("bool hybrid dsl");
        assert_eq!(hybrid_bool["size"], 10);
        assert_eq!(hybrid_bool["query"]["bool"]["should"].as_array().unwrap().len(), 2);

        let hybrid_pipe = OpenSearchEngine::build_hybrid_dsl(
            &["title"],
            "lakban",
            "embedding",
            &[0.5, 0.5, 0.0],
            5,
            None,
            true,
        )
        .expect("pipeline hybrid dsl");
        assert_eq!(hybrid_pipe["query"]["hybrid"]["queries"].as_array().unwrap().len(), 2);

        let suggest = OpenSearchEngine::build_suggest_dsl("title", "Lakb", 5, None)
            .expect("suggest dsl");
        assert_eq!(suggest["size"], 5);
        assert_eq!(
            suggest["query"]["bool"]["must"][0]["match_phrase_prefix"]["title"]["query"],
            "Lakb"
        );
    }

    #[test]
    fn test_aws_sigv4_signing_produces_valid_authorization_header() {
        // 2024-01-15T12:00:00Z = 1705320000
        let headers = sign_aws_sigv4(
            "POST",
            "search-demo.ap-southeast-1.es.amazonaws.com",
            "/products/_search?size=10",
            b"{\"query\":{\"match_all\":{}}}",
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            Some("FwoGZXIvYXdzEXAMPLE"),
            "ap-southeast-1",
            "es",
            1_705_320_000,
        )
        .expect("sigv4 headers");

        let map: std::collections::HashMap<String, String> = headers.into_iter().collect();
        assert_eq!(map.get("x-amz-date").map(String::as_str), Some("20240115T120000Z"));
        assert!(map.contains_key("x-amz-content-sha256"));
        assert_eq!(
            map.get("x-amz-security-token").map(String::as_str),
            Some("FwoGZXIvYXdzEXAMPLE")
        );
        let auth = map.get("Authorization").unwrap();
        assert!(auth.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20240115/ap-southeast-1/es/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date;x-amz-security-token, Signature="
        ));
        assert_eq!(auth.split("Signature=").nth(1).unwrap().len(), 64);
    }
}
