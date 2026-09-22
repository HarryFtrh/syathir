//! InertiaPage data transfer contract matching the Inertia.js 2.0 protocol.

use std::collections::HashMap;
use serde::{Deserialize, Serialize};

/// Canonical page object passed to client adapter.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InertiaPage {
    /// Component name, e.g. "Order/Index".
    pub component: String,
    /// Page properties payload.
    pub props: serde_json::Value,
    /// Target page URL.
    pub url: String,
    /// Server asset version.
    pub version: String,
    /// Optional: Clears client navigation history (Inertia v2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_history: Option<bool>,
    /// Optional: Encrypts page state in browser history (Inertia v2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypt_history: Option<bool>,
    /// Optional: Deferred props grouped by bundle (default, etc.) (Inertia v2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deferred_props: Option<HashMap<String, Vec<String>>>,
    /// Optional: Props to merge/append on client instead of replace (Inertia v2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_props: Option<Vec<String>>,
}

impl InertiaPage {
    /// Create a standard Inertia page object.
    pub fn new(
        component: impl Into<String>,
        props: serde_json::Value,
        url: impl Into<String>,
        version: impl Into<String>,
    ) -> Self {
        Self {
            component: component.into(),
            props,
            url: url.into(),
            version: version.into(),
            clear_history: None,
            encrypt_history: None,
            deferred_props: None,
            merge_props: None,
        }
    }

    /// Set clearHistory flag (Inertia v2).
    pub fn with_clear_history(mut self, clear: bool) -> Self {
        self.clear_history = Some(clear);
        self
    }

    /// Set encryptHistory flag (Inertia v2).
    pub fn with_encrypt_history(mut self, encrypt: bool) -> Self {
        self.encrypt_history = Some(encrypt);
        self
    }

    /// Add a deferred prop key to a group (defaults to "default") (Inertia v2).
    pub fn with_deferred_prop(mut self, group: &str, prop: impl Into<String>) -> Self {
        let map = self.deferred_props.get_or_insert_with(HashMap::new);
        map.entry(group.to_string())
            .or_default()
            .push(prop.into());
        self
    }

    /// Add a prop key to mergeProps list (Inertia v2).
    pub fn with_merge_prop(mut self, prop: impl Into<String>) -> Self {
        let list = self.merge_props.get_or_insert_with(Vec::new);
        list.push(prop.into());
        self
    }
}

