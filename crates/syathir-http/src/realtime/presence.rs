//! Multi-tab aware real-time presence tracking (online users, active document viewers, typing state).
//!
//! Reference-counts connections per `(channel, user_id)` so a user with two open browser tabs
//! remains online until all tabs disconnect, emitting [`PresenceDiff`] events suitable for
//! broadcasting over [`BroadcastHub`].

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::realtime::broadcast::BroadcastHub;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Snapshot of a user currently present in a channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresenceMember {
    pub user_id: String,
    pub meta: Value,
    pub joined_at_ms: u64,
    pub connections: usize,
}

/// Incremental join/leave diff emitted on presence state transitions.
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

/// Thread-safe presence tracker across named real-time channels/rooms.
#[derive(Clone, Default)]
pub struct PresenceTracker {
    // channel -> (user_id -> PresenceMember)
    channels: Arc<RwLock<HashMap<String, HashMap<String, PresenceMember>>>>,
}

impl PresenceTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a connection joining `channel` for `user_id` with optional metadata.
    ///
    /// If `user_id` is already present (e.g. second browser tab), increments `connections`
    /// and updates `meta`, returning an empty diff (no duplicate "joined" event).
    pub fn join(
        &self,
        channel: impl Into<String>,
        user_id: impl Into<String>,
        meta: Value,
    ) -> PresenceDiff {
        let channel = channel.into();
        let user_id = user_id.into();
        let mut guard = self.channels.write().unwrap_or_else(|e| e.into_inner());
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
            joined_at_ms: now_ms(),
            connections: 1,
        };
        room.insert(user_id, member.clone());
        PresenceDiff {
            channel,
            joins: vec![member],
            leaves: Vec::new(),
        }
    }

    /// Record a connection leaving `channel` for `user_id`.
    ///
    /// Emits a `leave` entry only when the user's last active connection disconnects.
    pub fn leave(&self, channel: &str, user_id: &str) -> PresenceDiff {
        let mut guard = self.channels.write().unwrap_or_else(|e| e.into_inner());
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

    /// List all users currently present in `channel`, sorted by `joined_at_ms`.
    pub fn list(&self, channel: &str) -> Vec<PresenceMember> {
        let guard = self.channels.read().unwrap_or_else(|e| e.into_inner());
        let mut members: Vec<PresenceMember> = guard
            .get(channel)
            .map(|r| r.values().cloned().collect())
            .unwrap_or_default();
        members.sort_by_key(|m| m.joined_at_ms);
        members
    }

    /// Count distinct online users in `channel`.
    pub fn count(&self, channel: &str) -> usize {
        self.channels
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(channel)
            .map(HashMap::len)
            .unwrap_or(0)
    }

    /// Returns `true` if `user_id` has at least one active connection in `channel`.
    pub fn is_online(&self, channel: &str, user_id: &str) -> bool {
        self.channels
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(channel)
            .is_some_and(|r| r.contains_key(user_id))
    }

    /// Broadcast a non-empty [`PresenceDiff`] to subscribers of `diff.channel` via [`BroadcastHub`].
    pub async fn broadcast_diff(hub: &BroadcastHub, diff: &PresenceDiff) {
        if diff.is_empty() {
            return;
        }
        hub.publish(
            &diff.channel,
            "presence_diff",
            json!({
                "joins": diff.joins,
                "leaves": diff.leaves,
            }),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_refcounts_multiple_tabs_and_emits_diffs() {
        let tracker = PresenceTracker::new();

        // Tab 1 joins -> emits join
        let d1 = tracker.join("invoice:102", "user-1", json!({ "name": "Budi" }));
        assert_eq!(d1.joins.len(), 1);
        assert!(d1.leaves.is_empty());
        assert_eq!(tracker.count("invoice:102"), 1);
        assert!(tracker.is_online("invoice:102", "user-1"));

        // Tab 2 joins -> no duplicate join diff, refcount = 2
        let d2 = tracker.join("invoice:102", "user-1", json!({ "name": "Budi", "editing": true }));
        assert!(d2.is_empty());
        assert_eq!(tracker.list("invoice:102")[0].connections, 2);

        // Tab 1 leaves -> still online (refcount = 1), no leave diff
        let d3 = tracker.leave("invoice:102", "user-1");
        assert!(d3.is_empty());
        assert!(tracker.is_online("invoice:102", "user-1"));

        // Tab 2 leaves -> offline, emits leave diff & cleans empty room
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
        assert_eq!(msg.event, "presence_diff");
        assert_eq!(msg.data["joins"][0]["user_id"], "staff-7");
    }
}
