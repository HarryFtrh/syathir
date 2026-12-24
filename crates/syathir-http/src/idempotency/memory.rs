use std::collections::HashMap;

use super::{IdempotencyRecord, StoredRecord};

const IDEMPOTENCY_PRUNE_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Default)]
pub(super) struct IdempotencyInner {
    pub(super) records: HashMap<String, StoredRecord>,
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

    pub(super) fn prune_expired(&mut self, ttl: std::time::Duration) {
        let mut removed_bytes = 0usize;
        self.records.retain(|_, v| {
            if v.created_at.elapsed() <= ttl {
                true
            } else {
                removed_bytes = removed_bytes.saturating_add(Self::entry_size(v));
                false
            }
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
        self.last_prune = Some(std::time::Instant::now());
    }

    pub(super) fn maybe_prune_expired(
        &mut self,
        ttl: std::time::Duration,
        now: std::time::Instant,
        max_entries: usize,
        max_total_bytes: usize,
    ) {
        let due = self
            .last_prune
            .is_none_or(|t| now.saturating_duration_since(t) >= IDEMPOTENCY_PRUNE_COOLDOWN);
        let near_cap = self.records.len() >= max_entries || self.total_bytes >= max_total_bytes;
        if due || near_cap {
            self.prune_expired(ttl);
        }
    }

    pub(super) fn evict_oldest_completed(&mut self) -> bool {
        let oldest_completed_key = self
            .records
            .iter()
            .filter(|(_, v)| matches!(v.record, IdempotencyRecord::Completed { .. }))
            .min_by_key(|(_, v)| v.created_at)
            .map(|(k, _)| k.clone());
        if let Some(evict_key) = oldest_completed_key {
            self.remove_key(&evict_key);
            true
        } else {
            false
        }
    }
}
