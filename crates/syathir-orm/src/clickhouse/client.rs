//! Asynchronous ClickHouse HTTP batch ingestion client.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;

use crate::clickhouse::config::ClickHouseConfig;

/// Asynchronous ClickHouse client with in-memory batching.
#[derive(Clone)]
pub struct ClickHouseClient {
    pub config: ClickHouseConfig,
    buffer: Arc<Mutex<Vec<(String, Value)>>>,
}

/// Maximum capacity of in-memory ClickHouse batch buffer before evicting oldest.
pub const MAX_CLICKHOUSE_BUFFER_CAPACITY: usize = 50_000;

/// Validate whether an identifier is safe for SQL interpolation (alphanumeric + underscore).
pub fn is_valid_sql_ident(ident: &str) -> bool {
    !ident.is_empty()
        && ident.len() <= 128
        && ident.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl ClickHouseClient {
    /// Create a new ClickHouse client with the provided configuration.
    pub fn new(config: ClickHouseConfig) -> Self {
        Self {
            config,
            buffer: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Enqueue an analytical event or model row to the in-memory buffer.
    /// Returns the current pending queue length.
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

    /// Retrieve and drain all buffered rows, grouped by target table name.
    pub async fn drain_batches(&self) -> HashMap<String, Vec<Value>> {
        let mut buf = self.buffer.lock().await;
        let mut map: HashMap<String, Vec<Value>> = HashMap::new();
        for (table, row) in buf.drain(..) {
            map.entry(table).or_default().push(row);
        }
        map
    }

    /// Format a slice of JSON values into ClickHouse `JSONEachRow` format (newline-delimited JSON).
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

    /// Build the raw HTTP POST request string for ClickHouse HTTP interface.
    pub fn build_http_request(&self, table: &str, rows: &[Value]) -> (String, String) {
        let clean_table = if is_valid_sql_ident(table) {
            table
        } else {
            "unnamed_table"
        };
        let clean_db: String = self
            .config
            .database
            .chars()
            .filter(|&c| c != '\r' && c != '\n')
            .collect();
        let body = Self::format_json_each_row(rows);
        let path = format!(
            "/?database={}&query={}",
            urlencoding::encode(&clean_db),
            urlencoding::encode(&format!("INSERT INTO {clean_table} FORMAT JSONEachRow"))
        );
        (path, body)
    }

    /// Current count of pending buffered rows across all tables.
    pub async fn pending_count(&self) -> usize {
        self.buffer.lock().await.len()
    }

    /// Flush all buffered batches to the ClickHouse HTTP server.
    /// Returns the total number of rows successfully ingested.
    pub async fn flush(&self) -> syathir_core::Result<usize> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // Validate transport scheme BEFORE draining batches so buffered rows are never lost on config error.
        let is_https = self.config.url.trim().to_ascii_lowercase().starts_with("https://");
        if is_https {
            return Err(syathir_core::SyathirError::Config(
                "ClickHouse raw TCP client does not implement TLS for https:// URLs (would send X-ClickHouse-Key in plaintext). Use an internal http:// endpoint or a local TLS-terminating proxy.".into(),
            ));
        }

        let batches = self.drain_batches().await;
        if batches.is_empty() {
            return Ok(0);
        }
        let raw_host_port = self
            .config
            .url
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or("localhost:8123")
            .trim()
            .trim_matches(|c| c == '\r' || c == '\n');
        let host_port = if raw_host_port.is_empty() {
            "localhost:8123".to_string()
        } else if raw_host_port.contains(':') {
            raw_host_port.to_string()
        } else {
            format!("{raw_host_port}:8123")
        };

        let chunk_size = self.config.batch_size.max(1);
        let mut work_chunks: Vec<(String, Vec<Value>)> = Vec::new();
        for (table, rows) in batches {
            for chunk in rows.chunks(chunk_size) {
                if !chunk.is_empty() {
                    work_chunks.push((table.clone(), chunk.to_vec()));
                }
            }
        }

        const CLICKHOUSE_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
        const MAX_CLICKHOUSE_RESPONSE_BYTES: u64 = 1024 * 1024; // 1 MiB cap

        let mut total_rows = 0;
        for (idx, (table, rows)) in work_chunks.iter().enumerate() {
            let send_res: syathir_core::Result<()> = tokio::time::timeout(
                CLICKHOUSE_IO_TIMEOUT,
                async {
                    let (path, body) = self.build_http_request(table, rows);
                    let mut headers = format!(
                        "POST {path} HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n",
                        body.len()
                    );
                    if let Some(ref user) = self.config.user {
                        let clean_user: String =
                            user.chars().filter(|&c| c != '\r' && c != '\n').collect();
                        headers.push_str(&format!("X-ClickHouse-User: {clean_user}\r\n"));
                    }
                    if let Some(ref pass) = self.config.password {
                        let clean_pass: String =
                            pass.chars().filter(|&c| c != '\r' && c != '\n').collect();
                        headers.push_str(&format!("X-ClickHouse-Key: {clean_pass}\r\n"));
                    }
                    headers.push_str("\r\n");

                    let mut stream =
                        tokio::net::TcpStream::connect(&host_port).await.map_err(|e| {
                            syathir_core::SyathirError::Database(format!(
                                "ClickHouse connection failed ({host_port}): {e}"
                            ))
                        })?;

                    stream.write_all(headers.as_bytes()).await.map_err(|e| {
                        syathir_core::SyathirError::Database(format!(
                            "ClickHouse write header error: {e}"
                        ))
                    })?;
                    stream.write_all(body.as_bytes()).await.map_err(|e| {
                        syathir_core::SyathirError::Database(format!(
                            "ClickHouse write body error: {e}"
                        ))
                    })?;

                    let mut resp_buf = Vec::with_capacity(512);
                    stream
                        .take(MAX_CLICKHOUSE_RESPONSE_BYTES)
                        .read_to_end(&mut resp_buf)
                        .await
                        .map_err(|e| {
                            syathir_core::SyathirError::Database(format!(
                                "ClickHouse read response error: {e}"
                            ))
                        })?;

                    let resp_str = String::from_utf8_lossy(&resp_buf);
                    if !resp_str.starts_with("HTTP/1.1 200") && !resp_str.starts_with("HTTP/1.0 200") {
                        return Err(syathir_core::SyathirError::Database(format!(
                            "ClickHouse ingestion rejected for table '{table}': {}",
                            resp_str.lines().next().unwrap_or("unknown status")
                        )));
                    }
                    Ok(())
                },
            )
            .await
            .unwrap_or_else(|_| {
                Err(syathir_core::SyathirError::Database(format!(
                    "ClickHouse flush timed out after {}s ({host_port})",
                    CLICKHOUSE_IO_TIMEOUT.as_secs()
                )))
            });

            if let Err(err) = send_res {
                let mut buf = self.buffer.lock().await;
                let mut unsent: Vec<(String, Value)> = Vec::new();
                for (rem_table, rem_rows) in &work_chunks[idx..] {
                    for row in rem_rows {
                        unsent.push((rem_table.clone(), row.clone()));
                    }
                }
                unsent.append(&mut *buf);
                if unsent.len() > MAX_CLICKHOUSE_BUFFER_CAPACITY {
                    unsent.truncate(MAX_CLICKHOUSE_BUFFER_CAPACITY);
                }
                *buf = unsent;
                return Err(err);
            }

            total_rows += rows.len();
        }

        Ok(total_rows)
    }

    /// Spawn a background Tokio worker that periodically flushes buffered ClickHouse batches.
    pub fn spawn_worker(&self) -> tokio::task::JoinHandle<()> {
        let client = self.clone();
        let interval = client
            .config
            .flush_interval
            .max(std::time::Duration::from_millis(100));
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

        let (path, _) = client.build_http_request("orders_log", batches.get("orders_log").unwrap());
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
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            req_text
        });

        let cfg = ClickHouseConfig {
            url: format!("http://{addr}"),
            database: "analytics".into(),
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
        assert!(received_http.contains("POST /?database=analytics&query=INSERT%20INTO%20events%20FORMAT%20JSONEachRow"));
        assert!(received_http.contains("\"event\":\"checkout\""));
    }

    #[tokio::test]
    async fn test_clickhouse_flush_failure_preserves_unsent_rows() {
        let cfg = ClickHouseConfig {
            url: "http://127.0.0.1:1".into(),
            database: "analytics\r\nInjected: bad".into(),
            batch_size: 2,
            ..Default::default()
        };

        let client = ClickHouseClient::new(cfg);
        client.enqueue("events", json!({ "id": 1 })).await;
        client.enqueue("events", json!({ "id": 2 })).await;
        client.enqueue("events", json!({ "id": 3 })).await;
        assert_eq!(client.pending_count().await, 3);

        // Flush to unreachable port must fail AND preserve all 3 rows in the buffer
        assert!(client.flush().await.is_err());
        assert_eq!(client.pending_count().await, 3);

        let (path, _) = client.build_http_request("events", &[json!({"id": 1})]);
        assert!(!path.contains('\r'));
        assert!(!path.contains('\n'));
    }
}
