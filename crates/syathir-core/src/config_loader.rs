//! Layered multi-environment configuration loader (`config/default.toml` -> `config/{env}.toml` -> `.env` / OS env).
//!
//! Zero external TOML crate dependency: parses flat `[section]` + `key = value` TOML files cleanly
//! and merges them under environment variables (OS env and `.env` always take highest precedence).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::config::AppConfig;
use crate::error::Result;

/// Parse a flat/sectioned TOML config document into `SECTION_KEY -> value` entries.
pub fn parse_layered_toml(content: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut section = String::new();

    for raw_line in content.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1]
                .trim()
                .replace('.', "_")
                .to_ascii_uppercase();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key_part = k.trim().replace('-', "_").to_ascii_uppercase();
        if key_part.is_empty() {
            continue;
        }
        let val = unquote_toml_value(v.trim());
        let env_key = canonical_env_key(&section, &key_part);
        map.insert(env_key, val);
    }

    map
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_single && !in_double => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote_toml_value(raw: &str) -> String {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        raw[1..raw.len() - 1].to_string()
    } else {
        raw.to_string()
    }
}

fn canonical_env_key(section: &str, key: &str) -> String {
    match (section, key) {
        ("", k) => k.to_string(),
        ("APP" | "SERVER", "HOST") => "APP_HOST".to_string(),
        ("APP" | "SERVER", "PORT") => "APP_PORT".to_string(),
        ("APP" | "SERVER", "NAME") => "APP_NAME".to_string(),
        ("APP" | "SERVER", "ENV") => "APP_ENV".to_string(),
        ("APP" | "SERVER", "DEBUG") => "APP_DEBUG".to_string(),
        ("APP" | "SERVER", "LOG_LEVEL") => "LOG_LEVEL".to_string(),
        ("APP" | "SERVER", "TRUSTED_PROXIES") => "TRUSTED_PROXIES".to_string(),
        ("CACHE", "REDIS_URL") => "REDIS_URL".to_string(),
        ("DATABASE", "URL") => "DATABASE_URL".to_string(),
        ("DATABASE", "REPLICA_URL") => "DATABASE_REPLICA_URL".to_string(),
        ("DATABASE", "MAX_CONNECTIONS") => "DB_MAX_CONNECTIONS".to_string(),
        ("DATABASE", "MIN_CONNECTIONS") => "DB_MIN_CONNECTIONS".to_string(),
        ("DATABASE", "CONNECT_TIMEOUT") => "DB_CONNECT_TIMEOUT".to_string(),
        ("DATABASE", "IDLE_TIMEOUT_SECS") => "DB_IDLE_TIMEOUT_SECS".to_string(),
        ("DATABASE", "MAX_LIFETIME_SECS") => "DB_MAX_LIFETIME_SECS".to_string(),
        ("DATABASE", "LOGGING") => "DB_LOGGING".to_string(),
        ("DATABASE", "AUTO_ENSURE_TABLES") => "DB_AUTO_ENSURE_TABLES".to_string(),
        ("DATABASE", "SQLITE_FOREIGN_KEYS") => "DB_SQLITE_FOREIGN_KEYS".to_string(),
        ("DATABASE", "SQLITE_BUSY_TIMEOUT_SECS") => "DB_SQLITE_BUSY_TIMEOUT_SECS".to_string(),
        ("DATABASE", "SQLITE_JOURNAL_MODE") => "DB_SQLITE_JOURNAL_MODE".to_string(),
        ("DATABASE", "SQLITE_FILENAME") => "SQLITE_FILENAME".to_string(),
        ("I18N", "DEFAULT_LOCALE") => "APP_LOCALE".to_string(),
        ("I18N", "FALLBACK_LOCALE") => "APP_FALLBACK_LOCALE".to_string(),
        ("LIMITER", "KEY_BY") => "LIMITER_KEY".to_string(),
        ("SEARCH", k)
            if k.starts_with("MEILISEARCH_")
                || k.starts_with("ELASTICSEARCH_")
                || k.starts_with("OPENSEARCH_") =>
        {
            k.to_string()
        }
        ("SECURITY", "BODY_LIMIT_BYTES") => "APP_BODY_LIMIT_BYTES".to_string(),
        ("SECURITY", "CSRF_COOKIE_NAME") => "CSRF_COOKIE_NAME".to_string(),
        ("SECURITY", "CSRF_HEADER_NAME") => "CSRF_HEADER_NAME".to_string(),
        ("SECURITY", k) if k.starts_with("CORS_") => k.to_string(),
        ("SECURITY", "TRUST_PROXY_HEADERS") => "TRUST_PROXY_HEADERS".to_string(),
        (sec, k) if k.starts_with(&format!("{sec}_")) => k.to_string(),
        (sec, k) => format!("{sec}_{k}"),
    }
}

/// Load `config/default.toml`, then `config/{APP_ENV}.toml`, `.env`, and OS environment
/// variables into a merged key-value map (OS env > `.env` > `config/{APP_ENV}.toml` > `config/default.toml`)
/// without mutating global process environment variables.
pub fn load_layered_config_files(root: impl AsRef<Path>) -> BTreeMap<String, String> {
    let root = root.as_ref();

    let mut dotenv_entries = BTreeMap::new();
    if let Ok(iter) = dotenvy::from_path_iter(root.join(".env")) {
        for item in iter.flatten() {
            dotenv_entries.insert(item.0, item.1);
        }
    }

    let mut merged = BTreeMap::new();
    let default_path = root.join("config/default.toml");
    if let Ok(text) = fs::read_to_string(&default_path) {
        merged.extend(parse_layered_toml(&text));
    }

    let env_name = std::env::var("APP_ENV")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            dotenv_entries
                .get("APP_ENV")
                .filter(|s| !s.trim().is_empty())
                .cloned()
        })
        .or_else(|| merged.get("APP_ENV").cloned())
        .unwrap_or_else(|| "local".to_string())
        .trim()
        .to_ascii_lowercase();

    let is_safe_env = !env_name.is_empty()
        && !env_name.contains("..")
        && env_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if is_safe_env {
        let env_path = root.join(format!("config/{env_name}.toml"));
        if let Ok(text) = fs::read_to_string(&env_path) {
            merged.extend(parse_layered_toml(&text));
        }
    }

    merged.extend(dotenv_entries);
    for (k, v) in std::env::vars() {
        merged.insert(k, v);
    }

    merged
}

impl AppConfig {
    /// Load configuration using layered files (`config/default.toml` -> `config/{APP_ENV}.toml`)
    /// with `.env` and OS environment variables taking highest precedence, without mutating
    /// process-wide environment variables.
    pub fn load_layered(root: impl AsRef<Path>) -> Result<Self> {
        let merged = load_layered_config_files(root);
        Self::from_map(&merged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_layered_toml_sections_and_comments() {
        let toml = r#"
# App settings
[server]
host = "0.0.0.0" # bind all
port = 9000
log_level = "info"

[database]
url = "postgres://postgres:secret@localhost:5432/app"
max_connections = 25

[cache]
driver = "redis"
prefix = "my_app"
"#;
        let parsed = parse_layered_toml(toml);
        assert_eq!(parsed.get("APP_HOST").map(String::as_str), Some("0.0.0.0"));
        assert_eq!(parsed.get("APP_PORT").map(String::as_str), Some("9000"));
        assert_eq!(parsed.get("LOG_LEVEL").map(String::as_str), Some("info"));
        assert_eq!(
            parsed.get("DATABASE_URL").map(String::as_str),
            Some("postgres://postgres:secret@localhost:5432/app")
        );
        assert_eq!(
            parsed.get("DB_MAX_CONNECTIONS").map(String::as_str),
            Some("25")
        );
        assert_eq!(
            parsed.get("CACHE_DRIVER").map(String::as_str),
            Some("redis")
        );
        assert_eq!(
            parsed.get("CACHE_PREFIX").map(String::as_str),
            Some("my_app")
        );
    }

    #[test]
    fn layered_loader_applies_env_file_override_over_default() {
        let dir = std::env::temp_dir().join(format!(
            "syathir_cfg_layered_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join("config")).unwrap();
        fs::write(
            dir.join("config/default.toml"),
            "[server]\nenv = \"staging\"\nport = 8000\n[cache]\ndriver = \"memory\"\n",
        )
        .unwrap();
        fs::write(
            dir.join("config/staging.toml"),
            "[server]\nport = 8080\n[cache]\ndriver = \"redis\"\n",
        )
        .unwrap();

        let merged = load_layered_config_files(&dir);
        assert_eq!(merged.get("APP_PORT").map(String::as_str), Some("8080"));
        assert_eq!(
            merged.get("CACHE_DRIVER").map(String::as_str),
            Some("redis")
        );

        let cfg = AppConfig::load_layered(&dir).unwrap();
        assert_eq!(cfg.server.port, 8080);
        assert_eq!(cfg.cache.driver, "redis");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn from_map_is_pure_and_isolated() {
        let mut map = BTreeMap::new();
        map.insert("APP_NAME".to_string(), "PureApp".to_string());
        map.insert("APP_ENV".to_string(), "production".to_string());
        map.insert("APP_DEBUG".to_string(), "true".to_string());
        map.insert("APP_PORT".to_string(), "9191".to_string());
        map.insert("CACHE_DRIVER".to_string(), "redis".to_string());

        let cfg = AppConfig::from_map(&map).unwrap();
        assert_eq!(cfg.server.name, "PureApp");
        assert_eq!(cfg.server.env, crate::config::Env::Production);
        assert!(!cfg.server.debug);
        assert_eq!(cfg.server.port, 9191);
        assert_eq!(cfg.cache.driver, "redis");
    }

    #[test]
    fn canonical_toml_mappings_populate_app_config() {
        let toml = r#"
[server]
trusted_proxies = "10.0.0.1, 10.0.0.0/8"

[cache]
redis_url = "redis://127.0.0.1:6379/2"

[security]
body_limit_bytes = 8388608
cors_allowed_origins = "https://example.com"
cors_allowed_methods = "GET,POST"
cors_allowed_headers = "Authorization,Content-Type"
cors_allow_credentials = true

[limiter]
key_by = "ip"

[database]
idle_timeout_secs = 120
max_lifetime_secs = 900
sqlite_foreign_keys = false
sqlite_busy_timeout_secs = 15
sqlite_journal_mode = "DELETE"
sqlite_filename = "custom.sqlite"

[i18n]
default_locale = "fr"
fallback_locale = "de"

[search]
driver = "meilisearch"
meilisearch_host = "http://127.0.0.1:7700"
elasticsearch_url = "http://127.0.0.1:9200"
opensearch_url = "https://127.0.0.1:9201"
"#;
        let parsed = parse_layered_toml(toml);
        let cfg = AppConfig::from_map(&parsed).unwrap();

        assert_eq!(cfg.server.trusted_proxies, vec!["10.0.0.1", "10.0.0.0/8"]);
        assert_eq!(
            cfg.cache.redis_url.as_deref(),
            Some("redis://127.0.0.1:6379/2")
        );
        assert_eq!(cfg.security.body_limit_bytes, 8_388_608);
        assert_eq!(cfg.cors.allowed_origins, vec!["https://example.com"]);
        assert_eq!(cfg.cors.allowed_methods, vec!["GET", "POST"]);
        assert_eq!(
            cfg.cors.allowed_headers,
            vec!["Authorization", "Content-Type"]
        );
        assert!(cfg.cors.allow_credentials);
        assert_eq!(cfg.limiter.key_by, "ip");
        assert_eq!(cfg.database.idle_timeout_secs, 120);
        assert_eq!(cfg.database.max_lifetime_secs, 900);
        assert!(!cfg.database.sqlite_foreign_keys);
        assert_eq!(cfg.database.sqlite_busy_timeout_secs, 15);
        assert_eq!(cfg.database.sqlite_journal_mode, "DELETE");
        assert_eq!(cfg.database.sqlite_filename, "custom.sqlite");
        assert_eq!(cfg.i18n.default_locale, "fr");
        assert_eq!(cfg.i18n.fallback_locale, "de");
        assert_eq!(cfg.search.meilisearch_host, "http://127.0.0.1:7700");
        assert_eq!(cfg.search.elasticsearch_url, "http://127.0.0.1:9200");
        assert_eq!(cfg.search.opensearch_url, "https://127.0.0.1:9201");
    }
}
