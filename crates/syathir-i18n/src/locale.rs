//! Locale identification and parsing.

use std::fmt::Display;

/// Strongly-typed user or request locale.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Locale(pub String);

impl Locale {
    /// Create new locale from string slice.
    pub fn new(code: impl Into<String>) -> Self {
        Self(code.into())
    }

    /// Return lowercase language code (e.g. "en", "id").
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Display for Locale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Parse Accept-Language header value into an ordered list of language codes.
pub fn parse_accept_language(header: &str) -> Vec<String> {
    let mut entries: Vec<(String, f32)> = Vec::new();

    for item in header.split(',') {
        let parts: Vec<&str> = item.trim().split(';').collect();
        let lang = parts[0].trim();
        if lang.is_empty() {
            continue;
        }

        let mut q = 1.0;
        for part in &parts[1..] {
            let p = part.trim();
            if let Some(val) = p.strip_prefix("q=") {
                if let Ok(parsed_q) = val.parse::<f32>() {
                    q = parsed_q;
                }
            }
        }
        if q <= 0.0 || !q.is_finite() {
            continue;
        }
        // Normalize language code, taking base e.g. "id-ID" -> "id"
        let base_lang = lang.split('-').next().unwrap_or(lang).to_lowercase();
        if !base_lang.is_empty()
            && base_lang.len() <= 16
            && base_lang.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            entries.push((base_lang, q));
        }
    }

    entries.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    entries.into_iter().map(|(l, _)| l).collect()
}
