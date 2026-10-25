//! Translation storage, parameter substitution, and pluralization.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use syathir_core::{Result, SyathirError};
use tokio::sync::RwLock;

/// Translation engine for localized strings.
#[derive(Clone)]
pub struct Translator {
    translations: Arc<RwLock<HashMap<String, HashMap<String, String>>>>,
    default_locale: String,
    fallback_locale: String,
}

pub const DEFAULT_LOCALE: &str = syathir_core::config::DEFAULT_LOCALE;
pub const DEFAULT_FALLBACK_LOCALE: &str = syathir_core::config::DEFAULT_FALLBACK_LOCALE;

impl Default for Translator {
    fn default() -> Self {
        let default_locale = syathir_core::env_or("APP_LOCALE", DEFAULT_LOCALE);
        let fallback_locale = syathir_core::env_or("APP_FALLBACK_LOCALE", DEFAULT_FALLBACK_LOCALE);
        Self {
            translations: Arc::new(RwLock::new(HashMap::new())),
            default_locale,
            fallback_locale,
        }
    }
}

impl Translator {
    /// Create a new translator with default "en" locale.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a translator from typed [`syathir_core::config::I18nConfig`].
    pub fn from_config(config: &syathir_core::config::I18nConfig) -> Self {
        Self {
            translations: Arc::new(RwLock::new(HashMap::new())),
            default_locale: config.default_locale.clone(),
            fallback_locale: config.fallback_locale.clone(),
        }
    }

    /// Set default locale.
    pub fn with_default_locale(mut self, locale: impl Into<String>) -> Self {
        self.default_locale = locale.into();
        self
    }

    /// Set fallback locale.
    pub fn with_fallback_locale(mut self, locale: impl Into<String>) -> Self {
        self.fallback_locale = locale.into();
        self
    }

    /// Load translations from JSON string for a given locale.
    /// Supports nested JSON object hierarchy (e.g. `{"auth": {"failed": "..."}}` -> `"auth.failed"`).
    pub async fn load_json(&self, locale: &str, json_str: &str) -> Result<()> {
        let root: Value = serde_json::from_str(json_str)
            .map_err(|e| SyathirError::Validation(format!("Invalid i18n JSON: {e}")))?;

        let mut flattened = HashMap::new();
        flatten_json("", &root, &mut flattened);

        let mut write = self.translations.write().await;
        let map = write.entry(locale.to_lowercase()).or_default();
        map.extend(flattened);

        Ok(())
    }

    /// Translate a key for a given locale, with parameter replacements (`:param`).
    pub async fn trans(&self, locale: &str, key: &str, params: &[(&str, &str)]) -> String {
        let read = self.translations.read().await;

        let template = read
            .get(&locale.to_lowercase())
            .and_then(|map| map.get(key))
            .or_else(|| {
                read.get(&self.fallback_locale.to_lowercase())
                    .and_then(|map| map.get(key))
            });

        let Some(text) = template else {
            return key.to_string();
        };

        let mut result = text.clone();
        for (k, v) in params {
            let placeholder = format!(":{k}");
            result = result.replace(&placeholder, v);
        }

        result
    }

    /// Pluralized translation.
    /// Format: `"Singular|Plural"`
    pub async fn choice(
        &self,
        locale: &str,
        key: &str,
        count: usize,
        params: &[(&str, &str)],
    ) -> String {
        let raw = {
            let read = self.translations.read().await;
            read.get(&locale.to_lowercase())
                .and_then(|map| map.get(key))
                .or_else(|| {
                    read.get(&self.fallback_locale.to_lowercase())
                        .and_then(|map| map.get(key))
                })
                .cloned()
                .unwrap_or_else(|| key.to_string())
        };
        let parts: Vec<&str> = raw.split('|').collect();

        let selected = if count == 1 || parts.len() <= 1 {
            parts.first().copied().unwrap_or("")
        } else {
            parts.get(1).copied().unwrap_or(parts[0])
        };

        let mut out = selected.to_string();
        out = out.replace(":count", &count.to_string());
        for (k, v) in params {
            let placeholder = format!(":{k}");
            out = out.replace(&placeholder, v);
        }
        out
    }
}

fn flatten_json(prefix: &str, value: &Value, out: &mut HashMap<String, String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let new_key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten_json(&new_key, v, out);
            }
        }
        Value::String(s) => {
            out.insert(prefix.to_string(), s.clone());
        }
        Value::Number(n) => {
            out.insert(prefix.to_string(), n.to_string());
        }
        Value::Bool(b) => {
            out.insert(prefix.to_string(), b.to_string());
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_choice_preserves_pipe_in_param_values() {
        let translator = Translator::new();
        translator
            .load_json(
                "en",
                r#"{"items": ":count item (:label)|:count items (:label)"}"#,
            )
            .await
            .unwrap();

        let s = translator
            .choice("en", "items", 2, &[("label", "A|B")])
            .await;
        assert_eq!(s, "2 items (A|B)");
    }
}
