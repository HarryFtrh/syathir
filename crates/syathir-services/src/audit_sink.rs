use std::path::PathBuf;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

/// Non-blocking JSONL file sink for high-volume audit logs on constrained VPS nodes
/// (avoids adding synchronous PostgreSQL WAL write pressure on 1 vCPU / 2 GB RAM).
#[derive(Clone)]
pub struct AuditFileSink {
    tx: mpsc::Sender<String>,
}

impl AuditFileSink {
    /// Spawn a background writer appending newline-delimited JSON records to `path`.
    /// Drops entries gracefully (`try_send`) if the bounded buffer is saturated so HTTP latency is never blocked.
    pub fn spawn(path: impl Into<PathBuf>, capacity: usize) -> Self {
        let path = path.into();
        let (tx, mut rx) = mpsc::channel::<String>(capacity.max(64));
        tokio::spawn(async move {
            if let Some(parent) = path.parent() {
                if let Err(e) = tokio::fs::create_dir_all(parent).await {
                    tracing::error!(path = %parent.display(), error = %e, "AuditFileSink failed to create parent directory");
                }
            }
            let mut file = match tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .await
            {
                Ok(f) => f,
                Err(e) => {
                    tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to open log file");
                    return;
                }
            };
            while let Some(line) = rx.recv().await {
                if let Err(e) = file.write_all(line.as_bytes()).await {
                    tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to write entry");
                    continue;
                }
                if let Err(e) = file.write_all(b"\n").await {
                    tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to write newline");
                }
            }
            if let Err(e) = file.flush().await {
                tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to flush log file");
            }
        });
        Self { tx }
    }

    /// Enqueue a serializable audit entry without awaiting disk I/O.
    pub fn record<T: serde::Serialize>(&self, entry: &T) -> bool {
        let Ok(json) = serde_json::to_string(entry) else {
            return false;
        };
        self.tx.try_send(json).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn audit_file_sink_writes_jsonl_lines() {
        let path = std::env::temp_dir().join(format!(
            "syathir_audit_sink_test_{}.jsonl",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;

        let sink = AuditFileSink::spawn(&path, 128);
        assert!(sink.record(&serde_json::json!({ "action": "CREATE", "entity": "sales_orders", "id": 1 })));
        assert!(sink.record(&serde_json::json!({ "action": "UPDATE", "entity": "sales_orders", "id": 1 })));
        drop(sink);

        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let content = tokio::fs::read_to_string(&path).await.unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("\"action\":\"CREATE\""));
        let _ = tokio::fs::remove_file(&path).await;
    }
}
