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

    /// Automatically scan a directory and load all `.json` files.
    /// E.g. `lang/en.json` -> loaded under `"en"`.
    /// `lang/id.json` -> loaded under `"id"`.
    /// Returns the number of loaded translation files.
    pub async fn load_directory(&self, dir_path: impl AsRef<std::path::Path>) -> Result<usize> {
        let dir = dir_path.as_ref();
        let meta = match tokio::fs::metadata(dir).await {
            Ok(m) if m.is_dir() => m,
            _ => return Ok(0),
        };
        let _ = meta;
        let mut entries = tokio::fs::read_dir(dir).await.map_err(SyathirError::from)?;
        let mut loaded = 0;
        while let Some(entry) = entries.next_entry().await.map_err(SyathirError::from)? {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Ok(ft) = entry.file_type().await {
                    if ft.is_file() {
                        if let Some(locale) = path.file_stem().and_then(|s| s.to_str()) {
                            let content = tokio::fs::read_to_string(&path)
                                .await
                                .map_err(SyathirError::from)?;
                            self.load_json(locale, &content).await?;
                            loaded += 1;
                        }
                    }
                }
            }
        }
        Ok(loaded)
    }

    async fn get_raw(&self, locale: &str, key: &str) -> Option<String> {
        let read = self.translations.read().await;
        let lower_locale = locale.trim().to_lowercase();
        let primary_subtag = lower_locale
            .split(['-', '_'])
            .next()
            .unwrap_or(lower_locale.as_str());

        read.get(&lower_locale)
            .and_then(|map| map.get(key))
            .or_else(|| {
                if primary_subtag != lower_locale {
                    read.get(primary_subtag).and_then(|map| map.get(key))
                } else {
                    None
                }
            })
            .or_else(|| {
                read.get(&self.default_locale.to_lowercase())
                    .and_then(|map| map.get(key))
            })
            .or_else(|| {
                read.get(&self.fallback_locale.to_lowercase())
                    .and_then(|map| map.get(key))
            })
            .cloned()
    }

    /// Check if a translation key exists for a given locale (or fallback).
    pub async fn has(&self, locale: &str, key: &str) -> bool {
        self.get_raw(locale, key).await.is_some()
    }

    /// Shorthand alias for `trans`.
    pub async fn t(&self, locale: &str, key: &str, params: &[(&str, &str)]) -> String {
        self.trans(locale, key, params).await
    }

    /// Translate a key for a given locale, with parameter replacements (`:param`, `{param}`,
    /// `:Param` titlecase, and `:PARAM` uppercase).
    pub async fn trans(&self, locale: &str, key: &str, params: &[(&str, &str)]) -> String {
        let Some(raw) = self.get_raw(locale, key).await else {
            return key.to_string();
        };
        interpolate(&raw, params)
    }

    /// Pluralized translation.
    /// Supports standard `"Singular|Plural"`, explicit counts `"{0} None|{1} One"`,
    /// and ranges `"[2,10] Few|[11,*] Many"`.
    pub async fn choice(
        &self,
        locale: &str,
        key: &str,
        count: usize,
        params: &[(&str, &str)],
    ) -> String {
        let raw = self
            .get_raw(locale, key)
            .await
            .unwrap_or_else(|| key.to_string());
        let parts: Vec<&str> = raw.split('|').collect();

        // 1. Check for explicit condition matches ({0}, {1}, [min,max])
        let mut matched_part = None;
        for part in &parts {
            let trimmed = part.trim();
            if let Some(rest) = trimmed.strip_prefix('{') {
                if let Some((num_str, text)) = rest.split_once('}') {
                    if let Ok(num) = num_str.trim().parse::<usize>() {
                        if num == count {
                            matched_part = Some(text.trim_start());
                            break;
                        }
                        continue;
                    }
                }
            } else if let Some(rest) = trimmed.strip_prefix('[') {
                if let Some((range_str, text)) = rest.split_once(']') {
                    if let Some((min_str, max_str)) = range_str.split_once(',') {
                        let min = min_str.trim().parse::<usize>().unwrap_or(0);
                        let max_unlimited = max_str.trim() == "*";
                        let max = max_str.trim().parse::<usize>().unwrap_or(usize::MAX);
                        if count >= min && (max_unlimited || count <= max) {
                            matched_part = Some(text.trim_start());
                            break;
                        }
                        continue;
                    }
                }
            }
        }

        let selected = matched_part.unwrap_or_else(|| {
            if count == 1 || parts.len() <= 1 {
                parts.first().copied().unwrap_or("")
            } else {
                parts.get(1).copied().unwrap_or(parts[0])
            }
        });

        let count_str = count.to_string();
        let mut all_params: Vec<(&str, &str)> = Vec::with_capacity(params.len() + 1);
        all_params.extend_from_slice(params);
        if !all_params.iter().any(|(k, _)| *k == "count") {
            all_params.push(("count", count_str.as_str()));
        }
        interpolate(selected, &all_params)
    }

    /// Format a number using the locale's conventions.
    pub fn format_number(&self, locale: &str, value: f64, decimals: usize) -> String {
        crate::format::format_number(locale, value, decimals)
    }

    /// Format a monetary amount using the locale's conventions.
    pub fn format_currency(&self, locale: &str, amount: f64, currency: &str) -> String {
        crate::format::format_currency(locale, amount, currency)
    }
}

fn interpolate(template: &str, params: &[(&str, &str)]) -> String {
    let mut sorted_params: Vec<(&str, &str)> = params.to_vec();
    sorted_params.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

    let mut result = template.to_string();
    for (k, v) in sorted_params {
        // Exact `:key` and `{key}`
        result = result.replace(&format!(":{k}"), v);
        result = result.replace(&format!("{{{k}}}"), v);

        // Uppercase `:KEY`
        let upper_k = k.to_ascii_uppercase();
        if upper_k != k {
            result = result.replace(&format!(":{upper_k}"), &v.to_uppercase());
        }

        // Titlecase `:Key`
        let mut chars = k.chars();
        if let Some(first) = chars.next() {
            let title_k = format!("{}{}", first.to_ascii_uppercase(), chars.as_str());
            if title_k != k && title_k != upper_k {
                let mut vchars = v.chars();
                let title_v = match vchars.next() {
                    Some(f) => format!("{}{}", f.to_uppercase(), vchars.as_str()),
                    None => String::new(),
                };
                result = result.replace(&format!(":{title_k}"), &title_v);
            }
        }
    }
    result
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

    #[tokio::test]
    async fn test_placeholder_prefix_ordering_and_subtag_fallback() {
        let translator = Translator::new()
            .with_default_locale("id")
            .with_fallback_locale("en");
        translator
            .load_json(
                "id",
                r#"{"msg": "Halo :user dan :user_name", "count_msg": ":count dari :counter|:count dari :counter"}"#,
            )
            .await
            .unwrap();

        let res = translator
            .trans("id-ID", "msg", &[("user", "Budi"), ("user_name", "BudiSantoso")])
            .await;
        assert_eq!(res, "Halo Budi dan BudiSantoso");

        let choice_res = translator
            .choice("id-ID", "count_msg", 3, &[("counter", "10")])
            .await;
        assert_eq!(choice_res, "3 dari 10");

        assert!(translator.has("id", "msg").await);
        assert!(!translator.has("id", "non_existent_key").await);

        let t_res = translator.t("id", "msg", &[("user", "Andi"), ("user_name", "AndiPratama")]).await;
        assert_eq!(t_res, "Halo Andi dan AndiPratama");
    }
}
