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

async fn rotate_audit_files(path: &std::path::Path, max_files: usize) -> std::io::Result<()> {
    if max_files == 0 {
        match tokio::fs::remove_file(path).await {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
    }
    for i in (1..max_files).rev() {
        let src = PathBuf::from(format!("{}.{i}", path.display()));
        let dst = PathBuf::from(format!("{}.{}", path.display(), i + 1));
        if tokio::fs::metadata(&src).await.is_ok() {
            tokio::fs::rename(&src, &dst).await?;
        }
    }
    let first = PathBuf::from(format!("{}.1", path.display()));
    match tokio::fs::rename(path, &first).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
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
        let dropped_bg = dropped.clone();
        tokio::spawn(async move {
            let open_append = |p: PathBuf| async move {
                if let Some(parent) = p.parent() {
                    if !parent.as_os_str().is_empty() {
                        tokio::fs::create_dir_all(parent).await?;
                    }
                }
                let mut opts = tokio::fs::OpenOptions::new();
                opts.create(true).append(true);
                #[cfg(unix)]
                opts.mode(0o600);
                opts.open(&p).await
            };
            let mut file_state: Option<(tokio::fs::File, u64)> = match open_append(path.clone())
                .await
            {
                Ok(f) => {
                    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
                    Some((f, len))
                }
                Err(e) => {
                    tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to open log file; will retry on next write");
                    None
                }
            };
            let mut pending_rotation = false;

            while let Some(cmd) = rx.recv().await {
                match cmd {
                    AuditCmd::Line(mut line) => {
                        line.push('\n');
                        let entry_len = line.len() as u64;

                        if file_state.is_none() {
                            if pending_rotation {
                                if let Err(e) = rotate_audit_files(&path, max_files).await {
                                    tracing::error!(path = %path.display(), error = %e, "AuditFileSink rotation retry failed");
                                    dropped_bg.fetch_add(1, Ordering::Relaxed);
                                    continue;
                                }
                                pending_rotation = false;
                            }
                            match open_append(path.clone()).await {
                                Ok(f) => {
                                    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
                                    file_state = Some((f, len));
                                }
                                Err(e) => {
                                    tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to open log file; will retry on next write");
                                    dropped_bg.fetch_add(1, Ordering::Relaxed);
                                    continue;
                                }
                            }
                        }

                        let should_rotate = max_bytes > 0
                            && (pending_rotation
                                || file_state.as_ref().is_some_and(|(_, written_bytes)| {
                                    written_bytes.saturating_add(entry_len) > max_bytes
                                        && *written_bytes > 0
                                }));
                        if should_rotate {
                            if let Some((ref mut file, _)) = file_state {
                                let _ = file.flush().await;
                            }
                            file_state = None;
                            if let Err(e) = rotate_audit_files(&path, max_files).await {
                                tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to rotate log file; will retry on next write");
                                pending_rotation = true;
                                dropped_bg.fetch_add(1, Ordering::Relaxed);
                                continue;
                            }
                            pending_rotation = false;
                            match open_append(path.clone()).await {
                                Ok(f) => {
                                    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
                                    file_state = Some((f, len));
                                }
                                Err(e) => {
                                    tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to reopen rotated log file; will retry on next write");
                                    dropped_bg.fetch_add(1, Ordering::Relaxed);
                                    continue;
                                }
                            }
                        }

                        if let Some((ref mut file, ref mut written_bytes)) = file_state {
                            if let Err(e) = file.write_all(line.as_bytes()).await {
                                tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to write entry");
                                file_state = None;
                                dropped_bg.fetch_add(1, Ordering::Relaxed);
                                continue;
                            }
                            *written_bytes = written_bytes.saturating_add(entry_len);
                        }
                    }
                    AuditCmd::Flush(ack) => {
                        if let Some((ref mut file, _)) = file_state {
                            let _ = file.flush().await;
                        }
                        let _ = ack.send(());
                    }
                }
            }
            if let Some((ref mut file, _)) = file_state {
                if let Err(e) = file.flush().await {
                    tracing::error!(path = %path.display(), error = %e, "AuditFileSink failed to flush log file");
                }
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
        assert!(sink
            .record(&serde_json::json!({ "action": "CREATE", "entity": "sales_orders", "id": 1 })));
        assert!(sink
            .record(&serde_json::json!({ "action": "UPDATE", "entity": "sales_orders", "id": 2 })));
        assert!(sink
            .record(&serde_json::json!({ "action": "DELETE", "entity": "sales_orders", "id": 3 })));
        sink.flush().await;
        assert_eq!(sink.dropped_count(), 0);

        let rotated = PathBuf::from(format!("{}.1", path.display()));
        assert!(path.exists());
        assert!(
            rotated.exists(),
            "expected rotated .1 archive when exceeding max_bytes"
        );
    }

    #[tokio::test]
    async fn audit_file_sink_retries_open_and_rotate_and_frames_lines() {
        // Case 1: initial open fails because parent path is a regular file; sink recovers once removed.
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("blocker");
        tokio::fs::write(&blocker, b"not-a-dir").await.unwrap();
        let path = blocker.join("audit.jsonl");

        let sink = AuditFileSink::spawn(&path, 64);
        assert!(sink.record(&serde_json::json!({ "step": "before_fix" })));
        sink.flush().await;
        assert_eq!(sink.dropped_count(), 1);

        tokio::fs::remove_file(&blocker).await.unwrap();
        assert!(sink.record(&serde_json::json!({ "step": "after_fix" })));
        sink.flush().await;
        assert_eq!(sink.dropped_count(), 1);
        let content = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(content.ends_with('\n'));
        let parsed: serde_json::Value = serde_json::from_str(content.trim()).unwrap();
        assert_eq!(parsed["step"], "after_fix");

        // Case 2: rotation fails because `.1` target is a directory; sink recovers once removed.
        let dir2 = tempfile::tempdir().unwrap();
        let path2 = dir2.path().join("audit.jsonl");
        let rotated_dir = PathBuf::from(format!("{}.1", path2.display()));
        tokio::fs::create_dir(&rotated_dir).await.unwrap();

        let sink2 = AuditFileSink::spawn_with_rotation(&path2, 64, 50, 1);
        assert!(sink2.record(&serde_json::json!({ "msg": "first entry fills file" })));
        assert!(sink2.record(&serde_json::json!({ "msg": "triggers rotate failure" })));
        sink2.flush().await;
        assert!(sink2.dropped_count() >= 1);

        tokio::fs::remove_dir(&rotated_dir).await.unwrap();
        assert!(sink2.record(&serde_json::json!({ "msg": "after rotate recovery" })));
        sink2.flush().await;
        assert!(rotated_dir.is_file());
        let active = tokio::fs::read_to_string(&path2).await.unwrap();
        assert!(active.ends_with('\n'));
        let active_json: serde_json::Value = serde_json::from_str(active.trim()).unwrap();
        assert_eq!(active_json["msg"], "after rotate recovery");
    }
}
