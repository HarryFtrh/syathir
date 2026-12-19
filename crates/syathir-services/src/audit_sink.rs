use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot};

enum AuditCmd {
    Line(String),
    Flush(oneshot::Sender<()>),
}

/// Non-blocking JSONL file sink for high-volume audit logs on constrained VPS nodes
/// (avoids adding synchronous PostgreSQL WAL write pressure on 1 vCPU / 2 GB RAM).
/// Supports optional size-based log rotation, dropped-entry metrics, and graceful `flush()`.
#[derive(Clone)]
pub struct AuditFileSink {
    tx: mpsc::Sender<AuditCmd>,
    dropped: Arc<AtomicU64>,
}

async fn rotate_audit_files(path: &PathBuf, max_files: usize) {
    if max_files == 0 {
        let _ = tokio::fs::remove_file(path).await;
        return;
    }
    for i in (1..max_files).rev() {
        let src = PathBuf::from(format!("{}.{i}", path.display()));
        let dst = PathBuf::from(format!("{}.{}", path.display(), i + 1));
        if tokio::fs::metadata(&src).await.is_ok() {
            let _ = tokio::fs::rename(&src, &dst).await;
        }
    }
    let first = PathBuf::from(format!("{}.1", path.display()));
    let _ = tokio::fs::rename(path, &first).await;
}

impl AuditFileSink {
    /// Spawn a background writer appending newline-delimited JSON records to `path`.
    /// Drops entries gracefully (`try_send`) if the bounded buffer is saturated so HTTP latency is never blocked.
    pub fn spawn(path: impl Into<PathBuf>, capacity: usize) -> Self {
        Self::spawn_with_rotation(path, capacity, 0, 0)
    }

    /// Spawn a background writer with size-based log rotation (`max_bytes > 0` rotates when the
    /// active file reaches `max_bytes`, keeping up to `max_files` rotated archives).
    pub fn spawn_with_rotation(
        path: impl Into<PathBuf>,
        capacity: usize,
        max_bytes: u64,
        max_files: usize,
    ) -> Self {
        let path = path.into();
        let (tx, mut rx) = mpsc::channel::<AuditCmd>(capacity.max(64));
        let dropped = Arc::new(AtomicU64::new(0));
        tokio::spawn(async move {
            if let Some(parent) = path.parent() {
                if let Err(e) = tokio::fs::create_dir_all(parent).await {
                    tracing::error!(path = %parent.display(), error = %e, "AuditFileSink failed to create parent directory");
                }
            }
            let open_append = |p: PathBuf| async move {
                let mut opts = tokio::fs::OpenOptions::new();
                opts.create(true).append(true);
                #[cfg(unix)]
                opts.mode(0o600);
                opts.open(&p).await
            };
            let mut file = match open_append(path.clone()).await {
                Ok(f) => f,
                Err(e) => {
                    tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to open log file");
                    return;
                }
            };
            let mut written_bytes = file.metadata().await.map(|m| m.len()).unwrap_or(0);

            while let Some(cmd) = rx.recv().await {
                match cmd {
                    AuditCmd::Line(line) => {
                        let entry_len = line.len() as u64 + 1;
                        if max_bytes > 0 && written_bytes.saturating_add(entry_len) > max_bytes && written_bytes > 0 {
                            let _ = file.flush().await;
                            drop(file);
                            rotate_audit_files(&path, max_files).await;
                            file = match open_append(path.clone()).await {
                                Ok(f) => f,
                                Err(e) => {
                                    tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to reopen rotated log file");
                                    return;
                                }
                            };
                            written_bytes = 0;
                        }
                        if let Err(e) = file.write_all(line.as_bytes()).await {
                            tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to write entry");
                            continue;
                        }
                        if let Err(e) = file.write_all(b"\n").await {
                            tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to write newline");
                            continue;
                        }
                        written_bytes = written_bytes.saturating_add(entry_len);
                    }
                    AuditCmd::Flush(ack) => {
                        let _ = file.flush().await;
                        let _ = ack.send(());
                    }
                }
            }
            if let Err(e) = file.flush().await {
                tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to flush log file");
            }
        });
        Self { tx, dropped }
    }

    /// Enqueue a serializable audit entry without awaiting disk I/O.
    pub fn record<T: serde::Serialize>(&self, entry: &T) -> bool {
        let Ok(json) = serde_json::to_string(entry) else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        if self.tx.try_send(AuditCmd::Line(json)).is_ok() {
            true
        } else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            false
        }
    }

    /// Total number of entries dropped due to channel saturation or serialization failure.
    pub fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Wait until all previously enqueued entries have been flushed to disk (for graceful shutdown).
    pub async fn flush(&self) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self.tx.send(AuditCmd::Flush(ack_tx)).await.is_ok() {
            let _ = ack_rx.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn audit_file_sink_writes_flushes_and_rotates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");

        let sink = AuditFileSink::spawn_with_rotation(&path, 128, 80, 2);
        assert!(sink.record(&serde_json::json!({ "action": "CREATE", "entity": "sales_orders", "id": 1 })));
        assert!(sink.record(&serde_json::json!({ "action": "UPDATE", "entity": "sales_orders", "id": 2 })));
        assert!(sink.record(&serde_json::json!({ "action": "DELETE", "entity": "sales_orders", "id": 3 })));
        sink.flush().await;
        assert_eq!(sink.dropped_count(), 0);

        let rotated = PathBuf::from(format!("{}.1", path.display()));
        assert!(path.exists());
        assert!(rotated.exists(), "expected rotated .1 archive when exceeding max_bytes");
    }
}
