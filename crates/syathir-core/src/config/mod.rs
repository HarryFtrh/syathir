pub mod data;
pub mod defaults;
pub mod server;
pub mod services;

pub use data::{CacheConfig, DatabaseConfig, QueueConfig, SearchConfig, StorageConfig};
pub use defaults::*;
pub use server::{CorsConfig, LimiterConfig, SecurityConfig, ServerConfig};
pub use services::{AuthConfig, I18nConfig, MailConfig, NotificationsConfig};

use std::collections::BTreeMap;
use std::env;
use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

use crate::error::{Result, SyathirError};

/// Enumeration of `Env` variants for config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Env {
    #[default]
    Local,
    Development,
    Staging,
    Production,
    Testing,
}

impl Env {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "production" | "prod" => Self::Production,
            "staging" | "stage" => Self::Staging,
            "testing" | "test" => Self::Testing,
            "development" | "dev" => Self::Development,
            _ => Self::Local,
        }
    }

    pub fn from_env() -> Self {
        match env::var("APP_ENV") {
            Ok(v) => Self::parse(&v),
            Err(_) => Self::Local,
        }
    }

    pub fn is_production(self) -> bool {
        matches!(self, Self::Production)
    }

    pub fn is_production_like(self) -> bool {
        matches!(self, Self::Production | Self::Staging)
    }
}

pub fn is_production_like() -> bool {
    Env::from_env().is_production_like()
}

pub fn sql_trace_max_entries() -> usize {
    env_parse("SQL_TRACE_MAX_ENTRIES", DEFAULT_SQL_TRACE_MAX_ENTRIES)
        .unwrap_or(DEFAULT_SQL_TRACE_MAX_ENTRIES)
        .clamp(MIN_SQL_TRACE_MAX_ENTRIES, MAX_SQL_TRACE_MAX_ENTRIES)
}

pub fn parse_trusted_proxies_from_env() -> Vec<String> {
    if let Ok(raw) = env::var("TRUSTED_PROXIES").or_else(|_| env::var("APP_TRUSTED_PROXIES")) {
        let list = split_csv(&raw);
        if !list.is_empty() {
            return list;
        }
    }
    crate::proxy::default_trusted_proxies()
}

pub(crate) fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_bool(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Load `.env` into process environment variables once at application boot, without
/// overwriting variables already set in the OS environment.
///
/// Returns the loaded `.env` path if found, or `None` if no `.env` file was loaded.
pub fn load_dotenv_into_process() -> Option<std::path::PathBuf> {
    dotenvy::dotenv().ok()
}

pub fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

pub fn env_parse<T>(key: &str, default: T) -> Result<T>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    match env::var(key) {
        Ok(v) => v.parse::<T>().map_err(|e| {
            SyathirError::Config(format!("Invalid environment variable `{key}={v}`: {e}"))
        }),
        Err(_) => Ok(default),
    }
}

pub fn env_required(key: &str) -> Result<String> {
    match env::var(key) {
        Ok(v) if !v.trim().is_empty() => Ok(v),
        _ => Err(SyathirError::Config(format!(
            "Missing required environment variable `{key}`"
        ))),
    }
}

pub fn env_bool(key: &str, default: bool) -> bool {
    match env::var(key) {
        Ok(v) => parse_bool(&v),
        Err(_) => default,
    }
}

/// Resolve `APP_KEY` from the environment, failing closed in production or staging if missing or blank,
/// or calling `dev_fallback` in non-production environments.
pub fn resolve_app_secret_with<F>(purpose: &str, dev_fallback: F) -> Result<String>
where
    F: FnOnce() -> String,
{
    if let Ok(key) = env::var("APP_KEY") {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if is_production_like() {
        return Err(SyathirError::Config(format!(
            "APP_KEY must be set in production or staging for {purpose}"
        )));
    }
    Ok(dev_fallback())
}

/// Resolve `APP_KEY` from the environment, failing closed in production or staging if missing or blank,
/// or returning `dev_fallback` in non-production environments.
pub fn resolve_app_secret(purpose: &str, dev_fallback: &str) -> Result<String> {
    resolve_app_secret_with(purpose, || dev_fallback.to_string())
}

pub(super) enum EnvSource<'a> {
    Empty,
    Process,
    Map(&'a BTreeMap<String, String>),
}

impl EnvSource<'_> {
    pub(super) fn var(&self, key: &str) -> Option<String> {
        match self {
            Self::Empty => None,
            Self::Process => env::var(key).ok(),
            Self::Map(m) => m.get(key).cloned(),
        }
    }

    pub(super) fn var_non_empty(&self, key: &str) -> Option<String> {
        self.var(key)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub(super) fn or(&self, key: &str, default: &str) -> String {
        self.var(key).unwrap_or_else(|| default.to_string())
    }

    pub(super) fn parse_mode<T>(&self, key: &str, default: T, strict: bool) -> Result<T>
    where
        T: std::str::FromStr,
        T::Err: std::fmt::Display,
    {
        match self.var(key) {
            Some(v) => match v.parse::<T>() {
                Ok(parsed) => Ok(parsed),
                Err(e) if strict => Err(SyathirError::Config(format!(
                    "Invalid environment variable `{key}={v}`: {e}"
                ))),
                Err(_) => Ok(default),
            },
            None => Ok(default),
        }
    }

    pub(super) fn bool(&self, key: &str, default: bool) -> bool {
        self.var(key).map_or(default, |v| parse_bool(&v))
    }

    pub(super) fn csv_or(&self, key: &str, default_fn: fn() -> Vec<String>) -> Vec<String> {
        self.var(key).map_or_else(default_fn, |raw| split_csv(&raw))
    }

    pub(super) fn optional_with_default(&self, key: &str, default: &str) -> Option<String> {
        match self.var(key) {
            Some(v) => {
                let t = v.trim();
                (!t.is_empty()).then(|| t.to_string())
            }
            None => Some(default.to_string()),
        }
    }
}

/// Configuration options for `AppConfig` in config.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    pub auth: AuthConfig,
    pub queue: QueueConfig,
    pub storage: StorageConfig,
    pub mail: MailConfig,
    pub cache: CacheConfig,
    pub limiter: LimiterConfig,
    pub i18n: I18nConfig,
    pub cors: CorsConfig,
    pub search: SearchConfig,
    pub security: SecurityConfig,
    pub notifications: NotificationsConfig,
}

impl AppConfig {
    pub fn try_listen_addr(&self) -> Result<SocketAddr> {
        self.server.try_listen_addr()
    }

    pub fn listen_addr(&self) -> SocketAddr {
        self.server.listen_addr()
    }

    pub fn from_env() -> Result<Self> {
        let mut map = BTreeMap::new();
        if let Ok(iter) = dotenvy::dotenv_iter() {
            for item in iter.flatten() {
                map.insert(item.0, item.1);
            }
        }
        for (k, v) in env::vars() {
            map.insert(k, v);
        }
        Self::from_map(&map)
    }

    pub fn from_process_env() -> Result<Self> {
        let map: BTreeMap<String, String> = env::vars().collect();
        Self::from_map(&map)
    }

    /// Build an [`AppConfig`] purely from a key-value map without reading or mutating
    /// global process environment variables.
    pub fn from_map(map: &BTreeMap<String, String>) -> Result<Self> {
        let src = EnvSource::Map(map);
        let server = ServerConfig::from_source(&src, true)?;
        let mail = MailConfig::from_source(&src, &server.name);
        Ok(Self {
            database: DatabaseConfig::from_source(&src, true)?,
            auth: AuthConfig::from_source(&src, true)?,
            queue: QueueConfig::from_source(&src, true)?,
            storage: StorageConfig::from_source(&src),
            mail,
            cache: CacheConfig::from_source(&src, true)?,
            limiter: LimiterConfig::from_source(&src, true)?,
            i18n: I18nConfig::from_source(&src),
            cors: CorsConfig::from_source(&src),
            search: SearchConfig::from_source(&src),
            security: SecurityConfig::from_source(&src, true)?,
            notifications: NotificationsConfig::from_source(&src),
            server,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_config_defaults() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.server.name, "Syathir");
        assert_eq!(cfg.server.port, 8000);
        assert_eq!(cfg.database.max_connections, 10);
        assert_eq!(cfg.queue.default_queue, "default");
        assert_eq!(cfg.storage.default_disk, "local");
        assert_eq!(cfg.mail.driver, "log");
        assert_eq!(cfg.search.driver, "memory");
    }

    #[test]
    fn test_env_helpers() {
        assert_eq!(env_or("NON_EXISTENT_KEY_XYZ", "fallback"), "fallback");
        assert_eq!(env_parse("NON_EXISTENT_PORT_XYZ", 3000).unwrap(), 3000);
        assert!(env_required("NON_EXISTENT_REQUIRED_KEY_XYZ").is_err());
    }

    #[test]
    fn test_try_listen_addr_fail_fast() {
        let valid_cfg = ServerConfig {
            host: "192.0.2.100".to_string(),
            port: 8080,
            ..Default::default()
        };
        assert_eq!(
            valid_cfg.try_listen_addr().unwrap().to_string(),
            "192.0.2.100:8080"
        );

        let invalid_cfg = ServerConfig {
            host: "invalid-ip-string".to_string(),
            port: 8080,
            ..Default::default()
        };
        assert!(invalid_cfg.try_listen_addr().is_err());
        assert_eq!(invalid_cfg.listen_addr().to_string(), "127.0.0.1:8080");
    }

    #[test]
    fn test_server_config_is_debug_respects_env() {
        let local_debug = ServerConfig {
            env: Env::Local,
            debug: true,
            ..Default::default()
        };
        assert!(local_debug.is_debug());

        let prod_override = ServerConfig {
            env: Env::Production,
            debug: true,
            ..Default::default()
        };
        assert!(!prod_override.is_debug());
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct EnvGuard {
        key: &'static str,
        prev: Option<String>,
    }

    impl EnvGuard {
        fn set(key: &'static str, val: &str) -> Self {
            let prev = env::var(key).ok();
            env::set_var(key, val);
            Self { key, prev }
        }

        fn remove(key: &'static str) -> Self {
            let prev = env::var(key).ok();
            env::remove_var(key);
            Self { key, prev }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.prev {
                Some(v) => env::set_var(self.key, v),
                None => env::remove_var(self.key),
            }
        }
    }

    #[test]
    fn test_sub_configs_from_env_read_process_while_default_stays_deterministic() {
        let _lock = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _g1 = EnvGuard::set("AUTH_MIN_PASSWORD_LENGTH", "14");
        let _g2 = EnvGuard::set("AUTH_COOKIE_NAME", "custom_env_sid");
        let _g3 = EnvGuard::set("APP_PORT", "9876");
        let _g4 = EnvGuard::set("APP_NAME", "EnvApp");
        let _g5 = EnvGuard::remove("MAIL_FROM_NAME");

        let default_auth = AuthConfig::default();
        assert_eq!(
            default_auth.min_password_length,
            DEFAULT_AUTH_MIN_PASSWORD_LENGTH
        );
        assert_eq!(default_auth.cookie_name, DEFAULT_SESSION_COOKIE_NAME);
        assert_eq!(ServerConfig::default().port, DEFAULT_PORT);

        let env_auth = AuthConfig::from_env();
        assert_eq!(env_auth.min_password_length, 14);
        assert_eq!(env_auth.cookie_name, "custom_env_sid");
        assert_eq!(ServerConfig::from_env().port, 9876);
        assert_eq!(MailConfig::from_env().from_name, "EnvApp");

        // Ensure every other sub-config exposes `from_env()`.
        let _ = LimiterConfig::from_env();
        let _ = CorsConfig::from_env();
        let _ = SecurityConfig::from_env();
        let _ = DatabaseConfig::from_env();
        let _ = QueueConfig::from_env();
        let _ = StorageConfig::from_env();
        let _ = CacheConfig::from_env();
        let _ = SearchConfig::from_env();
        let _ = I18nConfig::from_env();
        let _ = NotificationsConfig::from_env();
    }

    #[test]
    fn test_resolve_app_secret_with_fails_closed_in_staging() {
        let _lock = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _g_env = EnvGuard::set("APP_ENV", "staging");
        let _g_key = EnvGuard::remove("APP_KEY");

        let err = resolve_app_secret_with("jwt", || "dev-fallback".to_string()).unwrap_err();
        assert!(
            err.to_string().contains("production or staging"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_server_config_staging_disables_debug_by_default() {
        let _lock = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _g_env = EnvGuard::set("APP_ENV", "staging");
        let _g_debug = EnvGuard::remove("APP_DEBUG");

        let cfg = ServerConfig::from_env();
        assert_eq!(cfg.env, Env::Staging);
        assert!(!cfg.debug);
        assert!(!cfg.is_debug());

        let staging_forced = ServerConfig {
            env: Env::Staging,
            debug: true,
            ..Default::default()
        };
        assert!(!staging_forced.is_debug());
    }

    #[test]
    fn test_auth_mount_prefix_fallback_precedence() {
        let mut map = BTreeMap::new();
        assert_eq!(
            AppConfig::from_map(&map).unwrap().auth.mount_prefix,
            DEFAULT_AUTH_MOUNT_PREFIX
        );

        map.insert("AUTH_PREFIX".to_string(), "/api/v1/auth".to_string());
        assert_eq!(
            AppConfig::from_map(&map).unwrap().auth.mount_prefix,
            "/api/v1/auth"
        );

        map.insert("AUTH_MOUNT_PREFIX".to_string(), "   ".to_string());
        assert_eq!(
            AppConfig::from_map(&map).unwrap().auth.mount_prefix,
            "/api/v1/auth"
        );

        map.insert("AUTH_MOUNT_PREFIX".to_string(), "/v2/auth".to_string());
        assert_eq!(
            AppConfig::from_map(&map).unwrap().auth.mount_prefix,
            "/v2/auth"
        );
    }
}
