use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldChange {
    pub old: Value,
    pub new: Value,
}

#[derive(Debug, Clone)]
pub struct DirtyTracker {
    original: Map<String, Value>,
}

impl DirtyTracker {

    pub fn capture<T: Serialize>(model: &T) -> Self {
        let original = match serde_json::to_value(model) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        Self { original }
    }

    pub fn get_original(&self, field: &str) -> Option<&Value> {
        self.original.get(field)
    }

    pub fn is_dirty<T: Serialize>(&self, current: &T, field: &str) -> bool {
        let Ok(Value::Object(curr)) = serde_json::to_value(current) else {
            return false;
        };
        self.original.get(field) != curr.get(field)
    }

    pub fn any_dirty<T: Serialize>(&self, current: &T) -> bool {
        !self.diff(current).is_empty()
    }

    pub fn dirty_fields<T: Serialize>(&self, current: &T) -> Vec<String> {
        self.diff(current).into_keys().collect()
    }

    pub fn diff<T: Serialize>(&self, current: &T) -> BTreeMap<String, FieldChange> {
        let mut changes = BTreeMap::new();
        let Ok(Value::Object(curr)) = serde_json::to_value(current) else {
            return changes;
        };

        for (k, new_val) in &curr {
            let old_val = self.original.get(k).cloned().unwrap_or(Value::Null);
            if old_val != *new_val {
                changes.insert(
                    k.clone(),
                    FieldChange {
                        old: old_val,
                        new: new_val.clone(),
                    },
                );
            }
        }
        for (k, old_val) in &self.original {
            if !curr.contains_key(k) {
                changes.insert(
                    k.clone(),
                    FieldChange {
                        old: old_val.clone(),
                        new: Value::Null,
                    },
                );
            }
        }
        changes
    }

    pub fn sync<T: Serialize>(&mut self, current: &T) {
        if let Ok(Value::Object(map)) = serde_json::to_value(current) {
            self.original = map;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize)]
    struct Invoice {
        id: i64,
        status: String,
        total: i64,
    }

    #[test]
    fn dirty_tracker_detects_changes_originals_and_sync() {
        let mut inv = Invoice {
            id: 10,
            status: "draft".into(),
            total: 50_000,
        };
        let mut tracker = DirtyTracker::capture(&inv);
        assert!(!tracker.any_dirty(&inv));

        inv.status = "posted".into();
        inv.total = 75_000;

        assert!(tracker.any_dirty(&inv));
        assert!(tracker.is_dirty(&inv, "status"));
        assert!(tracker.is_dirty(&inv, "total"));
        assert!(!tracker.is_dirty(&inv, "id"));
        assert_eq!(tracker.get_original("status"), Some(&Value::from("draft")));
        assert_eq!(tracker.dirty_fields(&inv), vec!["status", "total"]);

        let diff = tracker.diff(&inv);
        assert_eq!(diff["total"].old, Value::from(50_000));
        assert_eq!(diff["total"].new, Value::from(75_000));

        tracker.sync(&inv);
        assert!(!tracker.any_dirty(&inv));
        assert_eq!(tracker.get_original("status"), Some(&Value::from("posted")));
    }
}
