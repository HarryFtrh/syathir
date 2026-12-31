use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

use crate::clickhouse::config::ClickHouseConfig;

/// `ClickHouseClient` type for client.
#[derive(Clone)]
pub struct ClickHouseClient {
    pub config: ClickHouseConfig,
    http: std::result::Result<reqwest::Client, String>,
    buffer: Arc<Mutex<Vec<(String, Value)>>>,
}

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for ClickHouseClient {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or((
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "ClickHouseClient extension missing — set CLICKHOUSE_URL or call app.with_clickhouse(ch)",
            ))
    }
}

pub const MAX_CLICKHOUSE_BUFFER_CAPACITY: usize = 50_000;

pub fn is_valid_sql_ident(ident: &str) -> bool {
    ident.len() <= 128 && crate::validate_sql_ident(ident).is_ok()
}

fn sanitize_header_val(s: &str) -> String {
    s.chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0')
        .collect()
}

fn redact_url_creds(msg: &str) -> String {
    crate::redact_url_credentials_with(msg, "[REDACTED]")
}

const DEFAULT_CLICKHOUSE_MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const CLICKHOUSE_MAX_ERR_BYTES: usize = 64 * 1024;

async fn read_ch_response_bounded(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> std::result::Result<String, String> {
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| e.without_url().to_string())?
    {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "ClickHouse response exceeded maximum size of {max_bytes} bytes"
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS
}

impl ClickHouseClient {
    pub fn new(config: ClickHouseConfig) -> Self {
        let lower_url = config.url.to_ascii_lowercase();
        let is_loopback = lower_url.contains("127.0.0.1")
            || lower_url.contains("localhost")
            || lower_url.contains("[::1]");
        let mut builder = reqwest::Client::builder()
            .timeout(config.timeout)
            .pool_max_idle_per_host(16);
        if is_loopback {
            builder = builder.no_proxy();
        }
        let http = builder
            .build()
            .map_err(|e| format!("Failed to build ClickHouse HTTP client: {e}"));
        Self {
            config,
            http,
            buffer: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn from_env() -> syathir_core::Result<Self> {
        Ok(Self::new(ClickHouseConfig::try_from_env()?))
    }

    pub fn table(&self, table: impl Into<String>) -> crate::clickhouse::query::ClickHouseQuery<'_> {
        crate::clickhouse::query::ClickHouseQuery::new(self, table)
    }

    fn base_url(&self) -> String {
        let raw = self.config.url.trim().trim_end_matches('/');
        if raw.is_empty() {
            crate::clickhouse::config::DEFAULT_CLICKHOUSE_URL.to_string()
        } else if raw.starts_with("http://") || raw.starts_with("https://") {
            raw.to_string()
        } else {
            format!("http://{raw}")
        }
    }

    fn apply_auth(&self, mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(ref user) = self.config.user {
            let clean = sanitize_header_val(user);
            if !clean.is_empty() {
                req = req.header("X-ClickHouse-User", clean);
            }
        }
        if let Some(ref pass) = self.config.password {
            let clean = sanitize_header_val(pass);
            if !clean.is_empty() {
                req = req.header("X-ClickHouse-Key", clean);
            }
        }
        req
    }

    fn build_params_url(
        &self,
        params: &[(&str, &str)],
        extra_query: &str,
    ) -> syathir_core::Result<String> {
        let clean_db = sanitize_header_val(&self.config.database);
        let mut url = format!(
            "{}/?database={}",
            self.base_url(),
            urlencoding::encode(&clean_db),
        );
        for (k, v) in params {
            if !is_valid_sql_ident(k) {
                return Err(syathir_core::SyathirError::Validation(format!(
                    "Invalid ClickHouse parameter name: '{k}'"
                )));
            }
            url.push_str(&format!("&param_{}={}", k, urlencoding::encode(v),));
        }
        if !extra_query.is_empty() {
            url.push('&');
            url.push_str(extra_query);
        }
        Ok(url)
    }

    fn build_query_url(
        &self,
        sql: &str,
        params: &[(&str, &str)],
        extra_query: &str,
    ) -> syathir_core::Result<String> {
        let mut url = self.build_params_url(params, "")?;
        url.push_str("&query=");
        url.push_str(&urlencoding::encode(sql));
        if !extra_query.is_empty() {
            url.push('&');
            url.push_str(extra_query);
        }
        Ok(url)
    }

    async fn send_with_retry(
        &self,
        method: reqwest::Method,
        url: &str,
        body: Option<String>,
        content_type: Option<&str>,
    ) -> syathir_core::Result<String> {
        let http = self
            .http
            .as_ref()
            .map_err(|e| syathir_core::SyathirError::Config(e.clone()))?;
        let max_attempts = self.config.max_retries.max(1);
        let mut last_err = String::new();

        for attempt in 0..max_attempts {
            let mut req = http.request(method.clone(), url);
            req = self.apply_auth(req);
            if let Some(ct) = content_type {
                req = req.header("Content-Type", ct);
            }
            if let Some(ref b) = body {
                req = req.body(b.clone());
            } else if method == reqwest::Method::POST {
                req = req.header(reqwest::header::CONTENT_LENGTH, 0);
            }

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        let max_bytes = syathir_core::env_parse(
                            "CLICKHOUSE_MAX_RESPONSE_BYTES",
                            DEFAULT_CLICKHOUSE_MAX_RESPONSE_BYTES,
                        )
                        .unwrap_or(DEFAULT_CLICKHOUSE_MAX_RESPONSE_BYTES);
                        let text = read_ch_response_bounded(resp, max_bytes)
                            .await
                            .map_err(syathir_core::SyathirError::Database)?;
                        return Ok(text);
                    }
                    let text = read_ch_response_bounded(resp, CLICKHOUSE_MAX_ERR_BYTES)
                        .await
                        .unwrap_or_default();
                    last_err = format!("ClickHouse HTTP {}: {}", status.as_u16(), text.trim());
                    if !is_retryable_status(status) {
                        return Err(syathir_core::SyathirError::Database(last_err));
                    }
                }
                Err(e) => {
                    last_err = format!(
                        "ClickHouse request error: {}",
                        redact_url_creds(&e.to_string())
                    );
                }
            }

            if attempt + 1 < max_attempts {
                let backoff_ms = (50u64.saturating_mul(1u64 << attempt.min(5))).min(2000);
                tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
            }
        }

        Err(syathir_core::SyathirError::Database(last_err))
    }

    pub async fn ping(&self) -> syathir_core::Result<()> {
        let url = format!("{}/ping", self.base_url());
        let resp = self
            .send_with_retry(reqwest::Method::GET, &url, None, None)
            .await?;
        if resp.trim().is_empty() || resp.to_ascii_lowercase().contains("ok") {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Database(format!(
                "Unexpected ClickHouse ping response: {}",
                resp.trim()
            )))
        }
    }

    pub async fn execute(&self, sql: &str, params: &[(&str, &str)]) -> syathir_core::Result<()> {
        let started = std::time::Instant::now();
        let url = self.build_params_url(params, "")?;
        let res = self
            .send_with_retry(
                reqwest::Method::POST,
                &url,
                Some(sql.to_string()),
                Some("text/plain; charset=utf-8"),
            )
            .await;
        tracing::debug!(
            engine = "clickhouse",
            op = "execute",
            db = %self.config.database,
            duration_ms = started.elapsed().as_millis() as u64,
            ok = res.is_ok(),
            "clickhouse execute"
        );
        res?;
        Ok(())
    }

    pub async fn query<T: DeserializeOwned>(
        &self,
        sql: &str,
        params: &[(&str, &str)],
    ) -> syathir_core::Result<Vec<T>> {
        let started = std::time::Instant::now();
        let trimmed = sql.trim().trim_end_matches(';');
        let final_sql = if trimmed.to_ascii_uppercase().contains(" FORMAT ") {
            trimmed.to_string()
        } else {
            format!("{trimmed} FORMAT JSONEachRow")
        };
        let url = self.build_params_url(params, "output_format_json_quote_64bit_integers=0")?;
        let text = self
            .send_with_retry(
                reqwest::Method::POST,
                &url,
                Some(final_sql),
                Some("text/plain; charset=utf-8"),
            )
            .await?;

        let mut rows = Vec::new();
        for line in text.lines() {
            let l = line.trim();
            if l.is_empty() {
                continue;
            }
            let item: T = serde_json::from_str(l).map_err(|e| {
                syathir_core::SyathirError::Database(format!(
                    "ClickHouse JSONEachRow decode error: {e}"
                ))
            })?;
            rows.push(item);
        }
        tracing::debug!(
            engine = "clickhouse",
            op = "query",
            db = %self.config.database,
            rows = rows.len(),
            duration_ms = started.elapsed().as_millis() as u64,
            "clickhouse query"
        );
        Ok(rows)
    }

    pub async fn query_one<T: DeserializeOwned>(
        &self,
        sql: &str,
        params: &[(&str, &str)],
    ) -> syathir_core::Result<Option<T>> {
        let rows = self.query::<T>(sql, params).await?;
        Ok(rows.into_iter().next())
    }

    pub async fn query_scalar<T: DeserializeOwned>(
        &self,
        sql: &str,
        params: &[(&str, &str)],
    ) -> syathir_core::Result<Option<T>> {
        let Some(row) = self
            .query_one::<serde_json::Map<String, Value>>(sql, params)
            .await?
        else {
            return Ok(None);
        };
        let Some((_, val)) = row.into_iter().next() else {
            return Ok(None);
        };
        let parsed: T = serde_json::from_value(val).map_err(|e| {
            syathir_core::SyathirError::Database(format!("ClickHouse scalar decode error: {e}"))
        })?;
        Ok(Some(parsed))
    }

    pub async fn insert_rows<T: Serialize>(
        &self,
        table: &str,
        rows: &[T],
    ) -> syathir_core::Result<usize> {
        if !is_valid_sql_ident(table) {
            return Err(syathir_core::SyathirError::Validation(format!(
                "Invalid ClickHouse table identifier: {table}"
            )));
        }
        if rows.is_empty() {
            return Ok(0);
        }

        let mut values = Vec::with_capacity(rows.len());
        for row in rows {
            values.push(serde_json::to_value(row).map_err(|e| {
                syathir_core::SyathirError::Validation(format!(
                    "ClickHouse row serialization failed: {e}"
                ))
            })?);
        }

        let body = Self::format_json_each_row(&values);
        let extra = if self.config.async_insert {
            let wait = i32::from(self.config.wait_for_async_insert);
            format!("async_insert=1&wait_for_async_insert={wait}")
        } else {
            String::new()
        };
        let sql = format!("INSERT INTO {table} FORMAT JSONEachRow");
        let url = self.build_query_url(&sql, &[], &extra)?;
        self.send_with_retry(
            reqwest::Method::POST,
            &url,
            Some(body),
            Some("application/x-ndjson"),
        )
        .await?;
        Ok(rows.len())
    }

    pub async fn enqueue_typed<T: Serialize>(
        &self,
        table: impl Into<String>,
        row: &T,
    ) -> syathir_core::Result<usize> {
        let val = serde_json::to_value(row).map_err(|e| {
            syathir_core::SyathirError::Validation(format!(
                "ClickHouse row serialization failed: {e}"
            ))
        })?;
        Ok(self.enqueue(table, val).await)
    }

    pub async fn enqueue(&self, table: impl Into<String>, row: Value) -> usize {
        let table_str = table.into();
        if !is_valid_sql_ident(&table_str) {
            tracing::warn!(table = %table_str, "Rejected ClickHouse enqueue: invalid table identifier");
            return self.pending_count().await;
        }

        let mut buf = self.buffer.lock().await;
        if buf.len() >= MAX_CLICKHOUSE_BUFFER_CAPACITY {
            tracing::warn!("ClickHouse batch buffer reached capacity (50000); pruning oldest items to prevent OOM");
            let drop_count = self.config.batch_size.clamp(1, 1000).min(buf.len());
            buf.drain(0..drop_count);
        }
        buf.push((table_str, row));
        let len = buf.len();
        if len >= self.config.batch_size.max(1) {
            tracing::debug!(
                pending = len,
                batch_size = self.config.batch_size,
                "ClickHouse buffer reached configured batch_size"
            );
        }
        len
    }

    pub async fn drain_batches(&self) -> HashMap<String, Vec<Value>> {
        let mut buf = self.buffer.lock().await;
        let mut map: HashMap<String, Vec<Value>> = HashMap::new();
        for (table, row) in buf.drain(..) {
            map.entry(table).or_default().push(row);
        }
        map
    }

    pub fn format_json_each_row(rows: &[Value]) -> String {
        let mut out = String::with_capacity(rows.len() * 128);
        for row in rows {
            if let Ok(line) = serde_json::to_string(row) {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out
    }

    pub fn build_http_request(
        &self,
        table: &str,
        rows: &[Value],
    ) -> syathir_core::Result<(String, String)> {
        if !is_valid_sql_ident(table) {
            return Err(syathir_core::SyathirError::Validation(format!(
                "Invalid ClickHouse table identifier: {table}"
            )));
        }
        let clean_db = sanitize_header_val(&self.config.database);
        let body = Self::format_json_each_row(rows);
        let mut path = format!(
            "/?database={}&query={}",
            urlencoding::encode(&clean_db),
            urlencoding::encode(&format!("INSERT INTO {table} FORMAT JSONEachRow"))
        );
        if self.config.async_insert {
            let wait = i32::from(self.config.wait_for_async_insert);
            path.push_str(&format!("&async_insert=1&wait_for_async_insert={wait}"));
        }
        Ok((path, body))
    }

    pub async fn pending_count(&self) -> usize {
        self.buffer.lock().await.len()
    }

    pub async fn flush(&self) -> syathir_core::Result<usize> {
        let batches = self.drain_batches().await;
        if batches.is_empty() {
            return Ok(0);
        }

        let chunk_size = self.config.batch_size.max(1);
        let mut work_chunks: Vec<(String, Vec<Value>)> = Vec::new();
        for (table, rows) in batches {
            for chunk in rows.chunks(chunk_size) {
                if !chunk.is_empty() {
                    work_chunks.push((table.clone(), chunk.to_vec()));
                }
            }
        }

        struct CancelRequeueGuard {
            buffer: Arc<Mutex<Vec<(String, Value)>>>,
            remaining: Option<Vec<(String, Vec<Value>)>>,
            sent_chunks: usize,
        }
        impl Drop for CancelRequeueGuard {
            fn drop(&mut self) {
                if let Some(chunks) = self.remaining.take() {
                    if self.sent_chunks < chunks.len() {
                        let mut unsent = Vec::new();
                        for (t, rows) in &chunks[self.sent_chunks..] {
                            for row in rows {
                                unsent.push((t.clone(), row.clone()));
                            }
                        }
                        if let Ok(mut buf) = self.buffer.try_lock() {
                            unsent.append(&mut *buf);
                            if unsent.len() > MAX_CLICKHOUSE_BUFFER_CAPACITY {
                                unsent.truncate(MAX_CLICKHOUSE_BUFFER_CAPACITY);
                            }
                            *buf = unsent;
                        } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
                            let buffer = self.buffer.clone();
                            handle.spawn(async move {
                                let mut buf = buffer.lock().await;
                                unsent.append(&mut *buf);
                                if unsent.len() > MAX_CLICKHOUSE_BUFFER_CAPACITY {
                                    unsent.truncate(MAX_CLICKHOUSE_BUFFER_CAPACITY);
                                }
                                *buf = unsent;
                            });
                        }
                    }
                }
            }
        }

        let mut cancel_guard = CancelRequeueGuard {
            buffer: self.buffer.clone(),
            remaining: Some(work_chunks),
            sent_chunks: 0,
        };

        let mut total_rows = 0;
        let total_chunks = cancel_guard.remaining.as_ref().map_or(0, Vec::len);
        for idx in 0..total_chunks {
            let (table, rows_len, path, body) = {
                let Some(chunks) = cancel_guard.remaining.as_ref() else {
                    break;
                };
                let (table, rows) = &chunks[idx];
                if !is_valid_sql_ident(table) {
                    let bad = table.clone();
                    cancel_guard.remaining = None;
                    return Err(syathir_core::SyathirError::Validation(format!(
                        "Invalid ClickHouse table identifier: {bad}"
                    )));
                }
                let (path, body) = self.build_http_request(table, rows)?;
                (table.clone(), rows.len(), path, body)
            };
            let _ = table;
            let url = format!("{}{}", self.base_url(), path);
            let send_res = self
                .send_with_retry(
                    reqwest::Method::POST,
                    &url,
                    Some(body),
                    Some("application/x-ndjson"),
                )
                .await;

            if let Err(err) = send_res {
                if let Some(chunks) = cancel_guard.remaining.take() {
                    let mut buf = self.buffer.lock().await;
                    let mut unsent: Vec<(String, Value)> = Vec::new();
                    for (rem_table, rem_rows) in chunks.into_iter().skip(idx) {
                        for row in rem_rows {
                            unsent.push((rem_table.clone(), row));
                        }
                    }
                    unsent.append(&mut *buf);
                    if unsent.len() > MAX_CLICKHOUSE_BUFFER_CAPACITY {
                        unsent.truncate(MAX_CLICKHOUSE_BUFFER_CAPACITY);
                    }
                    *buf = unsent;
                }
                return Err(err);
            }
            total_rows += rows_len;
            cancel_guard.sent_chunks = idx + 1;
        }
        cancel_guard.remaining = None;

        Ok(total_rows)
    }

    pub fn spawn_worker(&self) -> tokio::task::JoinHandle<()> {
        let client = self.clone();
        let interval = client.config.flush_interval.max(Duration::from_millis(100));
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            loop {
                ticker.tick().await;
                if client.pending_count().await > 0 {
                    if let Err(err) = client.flush().await {
                        tracing::error!(error = %err, "ClickHouse background batch flush failed");
                    }
                }
            }
        })
    }

    pub fn spawn_worker_with_shutdown(
        &self,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<()> {
        let client = self.clone();
        let interval = client.config.flush_interval.max(Duration::from_millis(100));
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        if client.pending_count().await > 0 {
                            if let Err(err) = client.flush().await {
                                tracing::error!(error = %err, "ClickHouse background batch flush failed");
                            }
                        }
                    }
                    changed = shutdown.changed() => {
                        if changed.is_err() || *shutdown.borrow() {
                            if client.pending_count().await > 0 {
                                if let Err(err) = client.flush().await {
                                    tracing::error!(error = %err, "ClickHouse shutdown flush failed");
                                }
                            }
                            break;
                        }
                    }
                }
            }
        })
    }
}

mod urlencoding {
    pub fn encode(s: &str) -> String {
        let mut out = String::with_capacity(s.len() * 3);
        for b in s.bytes() {
            match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(b as char);
                }
                b' ' => out.push_str("%20"),
                _ => {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};
    use serde_json::json;

    #[tokio::test]
    async fn test_clickhouse_client_buffering_and_drain() {
        let client = ClickHouseClient::new(ClickHouseConfig::default());
        assert_eq!(client.pending_count().await, 0);

        client
            .enqueue(
                "orders_log",
                json!({ "id": 1, "status": "pending", "amount": 15000 }),
            )
            .await;
        client
            .enqueue(
                "orders_log",
                json!({ "id": 2, "status": "paid", "amount": 25000 }),
            )
            .await;
        client
            .enqueue("users_audit", json!({ "user_id": 10, "action": "login" }))
            .await;

        assert_eq!(client.pending_count().await, 3);

        let batches = client.drain_batches().await;
        assert_eq!(client.pending_count().await, 0);

        assert_eq!(batches.get("orders_log").unwrap().len(), 2);
        assert_eq!(batches.get("users_audit").unwrap().len(), 1);

        let formatted = ClickHouseClient::format_json_each_row(batches.get("orders_log").unwrap());
        assert!(formatted.contains("\"id\":1"));
        assert!(formatted.contains("\"id\":2"));
        assert_eq!(formatted.lines().count(), 2);

        let (path, _) = client
            .build_http_request("orders_log", batches.get("orders_log").unwrap())
            .unwrap();
        assert!(path.contains("INSERT%20INTO%20orders_log%20FORMAT%20JSONEachRow"));
    }

    #[tokio::test]
    async fn test_clickhouse_http_flush_e2e() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            req_text
        });

        let cfg = ClickHouseConfig {
            url: format!("http://{addr}"),
            database: "analytics".into(),
            max_retries: 1,
            ..Default::default()
        };

        let client = ClickHouseClient::new(cfg);
        client
            .enqueue("events", json!({ "event": "checkout", "total": 99000 }))
            .await;

        let flushed = client.flush().await.unwrap();
        assert_eq!(flushed, 1);
        assert_eq!(client.pending_count().await, 0);

        let received_http = server_task.await.unwrap();
        assert!(received_http.contains(
            "POST /?database=analytics&query=INSERT%20INTO%20events%20FORMAT%20JSONEachRow"
        ));
        assert!(received_http.contains("\"event\":\"checkout\""));
    }

    #[tokio::test]
    async fn test_clickhouse_query_scalar_and_typed_insert_e2e() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        #[derive(Debug, Serialize, Deserialize, PartialEq)]
        struct MetricRow {
            tenant: String,
            total: i64,
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = "{\"tenant\":\"acme\",\"total\":42}\n{\"tenant\":\"beta\",\"total\":99}\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
            req_text
        });

        let cfg = ClickHouseConfig::new(format!("http://{addr}"), "analytics").max_retries(1);
        let client = ClickHouseClient::new(cfg);
        let rows: Vec<MetricRow> = client
            .query(
                "SELECT tenant, total FROM metrics WHERE tenant = {t:String}",
                &[("t", "acme")],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            MetricRow {
                tenant: "acme".into(),
                total: 42
            }
        );

        let req = server_task.await.unwrap();
        assert!(req.contains("param_t=acme"));
        assert!(!req.contains("query="));
        assert!(req.contains(
            "SELECT tenant, total FROM metrics WHERE tenant = {t:String} FORMAT JSONEachRow"
        ));
    }

    #[tokio::test]
    async fn test_clickhouse_flush_failure_preserves_unsent_rows() {
        let cfg = ClickHouseConfig {
            url: "http://127.0.0.1:1".into(),
            database: "analytics\r\nInjected: bad".into(),
            batch_size: 2,
            max_retries: 1,
            timeout: Duration::from_millis(500),
            ..Default::default()
        };

        let client = ClickHouseClient::new(cfg);
        client.enqueue("events", json!({ "id": 1 })).await;
        client.enqueue("events", json!({ "id": 2 })).await;
        client.enqueue("events", json!({ "id": 3 })).await;
        assert_eq!(client.pending_count().await, 3);

        assert!(client.flush().await.is_err());
        assert_eq!(client.pending_count().await, 3);

        let (path, _) = client
            .build_http_request("events", &[json!({"id": 1})])
            .unwrap();
        assert!(!path.contains('\r'));
        assert!(!path.contains('\n'));
    }
}
