//! InertiaPage data transfer contract matching the Inertia.js protocol.

use serde::{Deserialize, Serialize};

/// Canonical page object passed to client adapter.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InertiaPage {
    /// Component name, e.g. "Order/Index".
    pub component: String,
    /// Page properties payload.
    pub props: serde_json::Value,
    /// Target page URL.
    pub url: String,
    /// Server asset version.
    pub version: String,
    /// Optional: Clears client navigation history.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_history: Option<bool>,
    /// Optional: Encrypts page state in browser history.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypt_history: Option<bool>,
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
        }
    }

    /// Set clearHistory flag.
    pub fn with_clear_history(mut self, clear: bool) -> Self {
        self.clear_history = Some(clear);
        self
    }

    /// Set encryptHistory flag.
    pub fn with_encrypt_history(mut self, encrypt: bool) -> Self {
        self.encrypt_history = Some(encrypt);
        self
    }
}
