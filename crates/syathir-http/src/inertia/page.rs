use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// `InertiaPage` type for page.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InertiaPage {
    pub component: String,

    pub props: serde_json::Value,

    pub url: String,

    pub version: String,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_history: Option<bool>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypt_history: Option<bool>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub deferred_props: Option<HashMap<String, Vec<String>>>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_props: Option<Vec<String>>,
}

impl InertiaPage {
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

    pub fn with_clear_history(mut self, clear: bool) -> Self {
        self.clear_history = Some(clear);
        self
    }

    pub fn with_encrypt_history(mut self, encrypt: bool) -> Self {
        self.encrypt_history = Some(encrypt);
        self
    }

    pub fn with_deferred_prop(mut self, group: &str, prop: impl Into<String>) -> Self {
        let map = self.deferred_props.get_or_insert_with(HashMap::new);
        map.entry(group.to_string()).or_default().push(prop.into());
        self
    }

    pub fn with_merge_prop(mut self, prop: impl Into<String>) -> Self {
        let list = self.merge_props.get_or_insert_with(Vec::new);
        list.push(prop.into());
        self
    }
}
