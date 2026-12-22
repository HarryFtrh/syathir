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
        ("DATABASE", "URL") => "DATABASE_URL".to_string(),
        ("DATABASE", "REPLICA_URL") => "DATABASE_REPLICA_URL".to_string(),
        ("DATABASE", "MAX_CONNECTIONS") => "DB_MAX_CONNECTIONS".to_string(),
        ("DATABASE", "MIN_CONNECTIONS") => "DB_MIN_CONNECTIONS".to_string(),
        ("DATABASE", "CONNECT_TIMEOUT") => "DB_CONNECT_TIMEOUT".to_string(),
        ("DATABASE", "LOGGING") => "DB_LOGGING".to_string(),
        ("DATABASE", "AUTO_ENSURE_TABLES") => "DB_AUTO_ENSURE_TABLES".to_string(),
        ("SECURITY", "CSRF_COOKIE_NAME") => "CSRF_COOKIE_NAME".to_string(),
        ("SECURITY", "CSRF_HEADER_NAME") => "CSRF_HEADER_NAME".to_string(),
        ("SECURITY", "CORS_ALLOWED_ORIGINS") => "CORS_ALLOWED_ORIGINS".to_string(),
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
}
