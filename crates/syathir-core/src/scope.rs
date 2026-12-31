use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Verified authenticated identity key attached by auth middleware after token/session validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedIdentity(pub String);

/// Marker extension inserted once auth middleware has evaluated the request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AuthEvaluated;

/// `IsolationScopes` type for scope.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsolationScopes(pub Vec<(String, String)>);

fn canonical_scope_key(name: &str) -> &str {
    let trimmed = name.trim();
    trimmed
        .strip_suffix("_id")
        .or_else(|| trimmed.strip_suffix("_ID"))
        .unwrap_or(trimmed)
}

fn scope_keys_alias(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
        || canonical_scope_key(a).eq_ignore_ascii_case(canonical_scope_key(b))
}

impl IsolationScopes {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn push(&mut self, name: impl Into<String>, id: impl Into<String>) {
        let name_str = name.into();
        let id_str = id.into();
        // Deduplicate by canonical alias (case-insensitive, treating `<name>` and `<name>_id`
        // as equivalent) so transport-supplied scopes cannot survive alongside authenticated scopes.
        self.0.retain(|(k, _)| !scope_keys_alias(k, &name_str));
        self.0.push((name_str, id_str));
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| scope_keys_alias(k, name))
            .map(|(_, v)| v.as_str())
    }

    pub fn as_slice(&self) -> Vec<(&str, &str)> {
        self.0
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_key(&self) -> String {
        if self.0.is_empty() {
            return "global".to_string();
        }
        let mut pairs = self.0.clone();
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        pairs
            .iter()
            .map(|(k, v)| format!("{}={}", escape_scope_key_part(k), escape_scope_key_part(v)))
            .collect::<Vec<_>>()
            .join(":")
    }
}

fn escape_scope_key_part(s: &str) -> String {
    if !s.contains(['%', ':', '=']) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        match ch {
            '%' => out.push_str("%25"),
            ':' => out.push_str("%3A"),
            '=' => out.push_str("%3D"),
            other => out.push(other),
        }
    }
    out
}

impl From<HashMap<String, String>> for IsolationScopes {
    fn from(map: HashMap<String, String>) -> Self {
        Self(map.into_iter().collect())
    }
}
