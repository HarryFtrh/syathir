use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsolationScopes(pub Vec<(String, String)>);

impl IsolationScopes {

    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn push(&mut self, name: impl Into<String>, id: impl Into<String>) {
        let name_str = name.into();
        let id_str = id.into();
        self.0.retain(|(k, _)| k != &name_str);
        self.0.push((name_str, id_str));
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == name)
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
            .map(|(k, v)| {
                format!(
                    "{}={}",
                    escape_scope_key_part(k),
                    escape_scope_key_part(v)
                )
            })
            .collect::<Vec<_>>()
            .join(":")
    }

    pub fn from_claims(claims: &serde_json::Value) -> Self {
        let mut iso = Self::new();
        if let Some(obj) = claims.as_object() {
            for (key, val) in obj {
                let val_str = match val {
                    serde_json::Value::String(s) => s.trim().to_string(),
                    serde_json::Value::Number(n) => n.to_string(),
                    _ => continue,
                };
                if val_str.is_empty() {
                    continue;
                }

                if let Some(scope_name) = key.strip_suffix("_id") {

                    if !matches!(scope_name, "user" | "sub" | "account" | "session" | "jti" | "client" | "aud" | "device") {
                        iso.push(scope_name, val_str);
                    }
                } else if key == "tenant"
                    || key == "location"
                    || key == "organization"
                    || key == "branch"
                    || key == "workspace"
                    || key == "company"
                    || key == "department"
                {
                    iso.push(key.as_str(), val_str);
                }
            }
        }
        iso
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
