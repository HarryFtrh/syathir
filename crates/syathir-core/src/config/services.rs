use serde::{Deserialize, Serialize};

use super::defaults::*;
use super::EnvSource;
use crate::error::Result;

fn default_introspect_roles() -> Vec<String> {
    DEFAULT_INTROSPECT_ROLES
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

fn default_introspect_permissions() -> Vec<String> {
    DEFAULT_INTROSPECT_PERMISSIONS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// Configuration options for `AuthConfig` in services.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthConfig {
    pub token_ttl_secs: Option<u64>,
    pub session_max_age_secs: u64,
    pub remember_me_max_age_secs: u64,
    pub reset_token_ttl_secs: u64,
    pub cookie_name: String,
    pub cookie_path: String,
    pub cookie_same_site: String,
    pub cookie_domain: Option<String>,
    pub min_password_length: usize,
    pub introspect_roles: Vec<String>,
    pub introspect_permissions: Vec<String>,
    pub introspect_scope: String,
    pub mount_prefix: String,
}

impl AuthConfig {
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process, false).unwrap_or_default()
    }

    pub(super) fn from_source(src: &EnvSource<'_>, strict: bool) -> Result<Self> {
        Ok(Self {
            token_ttl_secs: Some(src.parse_mode(
                "AUTH_TOKEN_TTL_SECS",
                DEFAULT_TOKEN_TTL_SECS,
                strict,
            )?),
            session_max_age_secs: src.parse_mode(
                "AUTH_SESSION_MAX_AGE_SECS",
                DEFAULT_SESSION_TTL_SECS,
                strict,
            )?,
            remember_me_max_age_secs: src.parse_mode(
                "AUTH_REMEMBER_ME_MAX_AGE_SECS",
                DEFAULT_REMEMBER_ME_MAX_AGE_SECS,
                strict,
            )?,
            reset_token_ttl_secs: src.parse_mode(
                "AUTH_RESET_TOKEN_TTL_SECS",
                DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS,
                strict,
            )?,
            cookie_name: src.or("AUTH_COOKIE_NAME", DEFAULT_SESSION_COOKIE_NAME),
            cookie_path: src.or("AUTH_COOKIE_PATH", DEFAULT_AUTH_COOKIE_PATH),
            cookie_same_site: src.or("AUTH_COOKIE_SAME_SITE", DEFAULT_AUTH_COOKIE_SAME_SITE),
            cookie_domain: src.var_non_empty("AUTH_COOKIE_DOMAIN"),
            min_password_length: src
                .parse_mode(
                    "AUTH_MIN_PASSWORD_LENGTH",
                    DEFAULT_AUTH_MIN_PASSWORD_LENGTH,
                    strict,
                )?
                .max(1),
            introspect_roles: src.csv_or("AUTH_INTROSPECT_ROLES", default_introspect_roles),
            introspect_permissions: src.csv_or(
                "AUTH_INTROSPECT_PERMISSIONS",
                default_introspect_permissions,
            ),
            introspect_scope: src.or("AUTH_INTROSPECT_SCOPE", DEFAULT_AUTH_INTROSPECT_SCOPE),
            mount_prefix: src
                .var_non_empty("AUTH_MOUNT_PREFIX")
                .or_else(|| src.var_non_empty("AUTH_PREFIX"))
                .unwrap_or_else(|| DEFAULT_AUTH_MOUNT_PREFIX.to_string()),
        })
    }
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty, false).unwrap_or_else(|_| unreachable!())
    }
}

/// Configuration options for `MailConfig` in services.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailConfig {
    pub driver: String,
    pub from_address: String,
    pub from_name: String,
}

impl MailConfig {
    pub fn from_env() -> Self {
        let src = EnvSource::Process;
        let default_from_name = src.or("APP_NAME", DEFAULT_APP_NAME);
        Self::from_source(&src, &default_from_name)
    }

    pub(super) fn from_source(src: &EnvSource<'_>, default_from_name: &str) -> Self {
        Self {
            driver: src.or("MAIL_DRIVER", DEFAULT_MAIL_DRIVER),
            from_address: src.or("MAIL_FROM_ADDRESS", DEFAULT_MAIL_FROM_ADDRESS),
            from_name: src.or("MAIL_FROM_NAME", default_from_name),
        }
    }
}

impl Default for MailConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty, DEFAULT_APP_NAME)
    }
}

/// Configuration options for `I18nConfig` in services.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct I18nConfig {
    pub default_locale: String,
    pub fallback_locale: String,
}

impl I18nConfig {
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process)
    }

    pub(super) fn from_source(src: &EnvSource<'_>) -> Self {
        Self {
            default_locale: src.or("APP_LOCALE", DEFAULT_LOCALE),
            fallback_locale: src.or("APP_FALLBACK_LOCALE", DEFAULT_FALLBACK_LOCALE),
        }
    }
}

impl Default for I18nConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty)
    }
}

/// Configuration options for `NotificationsConfig` in services.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationsConfig {
    pub table_name: String,
}

impl NotificationsConfig {
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process)
    }

    pub(super) fn from_source(src: &EnvSource<'_>) -> Self {
        Self {
            table_name: src.or("NOTIFICATIONS_TABLE", DEFAULT_NOTIFICATIONS_TABLE_NAME),
        }
    }
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty)
    }
}
