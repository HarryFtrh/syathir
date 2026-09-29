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
            let drop_count = 1000.min(buf.len());
            buf.drain(0..drop_count);
        }
        buf.push((table_str, row));
        buf.len()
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
        let body = Self::format_json_each_row(rows);
        let path = format!(
            "/?database={}&query={}",
            self.config.database,
            urlencoding::encode(&format!("INSERT INTO {clean_table} FORMAT JSONEachRow"))
        );
        (path, body)
    }

    /// Current count of pending buffered rows across all tables.
    pub async fn pending_count(&self) -> usize {
        self.buffer.lock().await.len()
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
}
