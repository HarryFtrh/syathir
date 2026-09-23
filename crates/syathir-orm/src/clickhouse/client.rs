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
        let mut buf = self.buffer.lock().await;
        buf.push((table.into(), row));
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
        let body = Self::format_json_each_row(rows);
        let path = format!(
            "/?database={}&query={}",
            self.config.database,
            urlencoding::encode(&format!("INSERT INTO {table} FORMAT JSONEachRow"))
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
