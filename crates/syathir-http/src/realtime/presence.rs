use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::realtime::broadcast::BroadcastHub;

/// `PresenceMember` type for presence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresenceMember {
    pub user_id: String,
    pub meta: Value,
    pub joined_at_ms: u64,
    pub connections: usize,
}

/// `PresenceDiff` type for presence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresenceDiff {
    pub channel: String,
    pub joins: Vec<PresenceMember>,
    pub leaves: Vec<PresenceMember>,
}

impl PresenceDiff {
    pub fn is_empty(&self) -> bool {
        self.joins.is_empty() && self.leaves.is_empty()
    }
}

const DEFAULT_MAX_PRESENCE_CHANNELS: usize = 10_000;

/// `PresenceTracker` type for presence.
#[derive(Clone)]
pub struct PresenceTracker {
    channels: Arc<RwLock<HashMap<String, HashMap<String, PresenceMember>>>>,
    max_channels: usize,
}

impl Default for PresenceTracker {
    fn default() -> Self {
        let max_channels =
            syathir_core::env_parse("PRESENCE_MAX_CHANNELS", DEFAULT_MAX_PRESENCE_CHANNELS)
                .unwrap_or(DEFAULT_MAX_PRESENCE_CHANNELS)
                .max(16);
        Self {
            channels: Arc::new(RwLock::new(HashMap::new())),
            max_channels,
        }
    }
}

impl PresenceTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_channels(mut self, max_channels: usize) -> Self {
        self.max_channels = max_channels.max(16);
        self
    }

    pub fn join(
        &self,
        channel: impl Into<String>,
        user_id: impl Into<String>,
        meta: Value,
    ) -> PresenceDiff {
        let channel = channel.into();
        let user_id = user_id.into();
        let mut guard = self
            .channels
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.contains_key(&channel) && guard.len() >= self.max_channels {
            return PresenceDiff {
                channel,
                joins: Vec::new(),
                leaves: Vec::new(),
            };
        }
        let room = guard.entry(channel.clone()).or_default();

        if let Some(existing) = room.get_mut(&user_id) {
            existing.connections += 1;
            if !meta.is_null() {
                existing.meta = meta;
            }
            return PresenceDiff {
                channel,
                joins: Vec::new(),
                leaves: Vec::new(),
            };
        }

        let member = PresenceMember {
            user_id: user_id.clone(),
            meta,
            joined_at_ms: syathir_core::now_ms(),
            connections: 1,
        };
        room.insert(user_id, member.clone());
        PresenceDiff {
            channel,
            joins: vec![member],
            leaves: Vec::new(),
        }
    }

    pub fn leave(&self, channel: &str, user_id: &str) -> PresenceDiff {
        let mut guard = self
            .channels
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut leaves = Vec::new();

        if let Some(room) = guard.get_mut(channel) {
            let remove_user = if let Some(member) = room.get_mut(user_id) {
                if member.connections > 1 {
                    member.connections -= 1;
                    false
                } else {
                    true
                }
            } else {
                false
            };

            if remove_user {
                if let Some(mut departed) = room.remove(user_id) {
                    departed.connections = 0;
                    leaves.push(departed);
                }
            }

            if room.is_empty() {
                guard.remove(channel);
            }
        }

        PresenceDiff {
            channel: channel.to_string(),
            joins: Vec::new(),
            leaves,
        }
    }

    pub fn list(&self, channel: &str) -> Vec<PresenceMember> {
        let guard = self
            .channels
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut members: Vec<PresenceMember> = guard
            .get(channel)
            .map(|r| r.values().cloned().collect())
            .unwrap_or_default();
        members.sort_by_key(|m| m.joined_at_ms);
        members
    }

    pub fn count(&self, channel: &str) -> usize {
        self.channels
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(channel)
            .map_or(0, HashMap::len)
    }

    pub fn is_online(&self, channel: &str, user_id: &str) -> bool {
        self.channels
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(channel)
            .is_some_and(|r| r.contains_key(user_id))
    }

    pub async fn broadcast_diff(hub: &BroadcastHub, diff: &PresenceDiff) {
        if diff.is_empty() {
            return;
        }
        hub.publish(&diff.channel, "syathir:presence_diff", json!(diff))
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_refcounts_multiple_tabs_and_emits_diffs() {
        let tracker = PresenceTracker::new();

        let d1 = tracker.join("invoice:102", "user-1", json!({ "name": "Alice" }));
        assert_eq!(d1.joins.len(), 1);
        assert!(d1.leaves.is_empty());
        assert_eq!(tracker.count("invoice:102"), 1);
        assert!(tracker.is_online("invoice:102", "user-1"));

        let d2 = tracker.join(
            "invoice:102",
            "user-1",
            json!({ "name": "Alice", "editing": true }),
        );
        assert!(d2.is_empty());
        assert_eq!(tracker.list("invoice:102")[0].connections, 2);

        let d3 = tracker.leave("invoice:102", "user-1");
        assert!(d3.is_empty());
        assert!(tracker.is_online("invoice:102", "user-1"));

        let d4 = tracker.leave("invoice:102", "user-1");
        assert_eq!(d4.leaves.len(), 1);
        assert_eq!(d4.leaves[0].user_id, "user-1");
        assert!(!tracker.is_online("invoice:102", "user-1"));
        assert_eq!(tracker.count("invoice:102"), 0);
    }

    #[tokio::test]
    async fn presence_broadcasts_diff_over_broadcast_hub() {
        let hub = BroadcastHub::new();
        let mut rx = hub.subscribe("orders:live").await;
        let tracker = PresenceTracker::new();

        let diff = tracker.join("orders:live", "staff-7", json!({ "role": "sales" }));
        PresenceTracker::broadcast_diff(&hub, &diff).await;

        let msg = rx.recv().await.unwrap();
        assert_eq!(msg.channel, "orders:live");
        assert_eq!(msg.event, "syathir:presence_diff");
        assert_eq!(msg.data["channel"], "orders:live");
        assert_eq!(msg.data["joins"][0]["user_id"], "staff-7");
    }
}
