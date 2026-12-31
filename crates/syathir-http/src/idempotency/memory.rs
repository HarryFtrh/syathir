use std::collections::{HashMap, VecDeque};

use super::{IdempotencyRecord, StoredRecord};

const IDEMPOTENCY_PRUNE_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Default)]
pub(super) struct IdempotencyInner {
    pub(super) records: HashMap<String, StoredRecord>,
    pub(super) completed_order: VecDeque<(String, std::time::Instant)>,
    pub(super) total_bytes: usize,
    pub(super) last_prune: Option<std::time::Instant>,
}

impl IdempotencyInner {
    fn entry_size(rec: &StoredRecord) -> usize {
        match &rec.record {
            IdempotencyRecord::Processing => 0,
            IdempotencyRecord::Completed { body, .. } => body.len(),
        }
    }

    pub(super) fn remove_key(&mut self, key: &str) {
        if let Some(old) = self.records.remove(key) {
            self.total_bytes = self.total_bytes.saturating_sub(Self::entry_size(&old));
        }
    }

    pub(super) fn prune_expired(
        &mut self,
        ttl: std::time::Duration,
        processing_ttl: std::time::Duration,
    ) {
        let mut removed_bytes = 0usize;
        self.records.retain(|_, v| {
            let effective_ttl = match v.record {
                IdempotencyRecord::Processing => processing_ttl,
                IdempotencyRecord::Completed { .. } => ttl,
            };
            if v.created_at.elapsed() <= effective_ttl {
                true
            } else {
                removed_bytes = removed_bytes.saturating_add(Self::entry_size(v));
                false
            }
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
        self.completed_order.retain(|(k, ts)| {
            self.records.get(k).is_some_and(|v| {
                matches!(v.record, IdempotencyRecord::Completed { .. }) && v.created_at == *ts
            })
        });
        self.last_prune = Some(std::time::Instant::now());
    }

    pub(super) fn maybe_prune_expired(
        &mut self,
        ttl: std::time::Duration,
        processing_ttl: std::time::Duration,
        now: std::time::Instant,
        _max_entries: usize,
        _max_total_bytes: usize,
    ) {
        let due = self
            .last_prune
            .is_none_or(|t| now.saturating_duration_since(t) >= IDEMPOTENCY_PRUNE_COOLDOWN);
        if due {
            self.prune_expired(ttl, processing_ttl);
        }
    }

    pub(super) fn evict_oldest_completed(&mut self) -> bool {
        while let Some((evict_key, ts)) = self.completed_order.pop_front() {
            let is_live_match = self.records.get(&evict_key).is_some_and(|v| {
                matches!(v.record, IdempotencyRecord::Completed { .. }) && v.created_at == ts
            });
            if is_live_match {
                self.remove_key(&evict_key);
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn prune_expired_compacts_completed_order_queue() {
        let mut inner = IdempotencyInner::default();
        for i in 0..50 {
            let key = format!("k-{i}");
            let created_at = std::time::Instant::now() - Duration::from_secs(10);
            inner.records.insert(
                key.clone(),
                StoredRecord {
                    record: IdempotencyRecord::Completed {
                        status_code: 200,
                        headers: vec![("content-type".into(), "application/json".into())],
                        body: axum::body::Bytes::from_static(b"{}"),
                    },
                    request_hash: None,
                    owner: None,
                    created_at,
                },
            );
            inner.completed_order.push_back((key, created_at));
            inner.total_bytes += 2;
        }
        assert_eq!(inner.completed_order.len(), 50);

        inner.prune_expired(Duration::from_secs(1), Duration::from_secs(1));
        assert!(inner.records.is_empty());
        assert_eq!(inner.total_bytes, 0);
        assert!(
            inner.completed_order.is_empty(),
            "prune_expired must compact stale completed_order entries to prevent OOM"
        );
    }
}
