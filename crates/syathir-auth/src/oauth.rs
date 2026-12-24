use serde::{Deserialize, Serialize};
use serde_json::Value;
use syathir_core::{Result, SyathirError};

#[derive(Clone, Serialize, Deserialize)]
pub struct SocialUser {
    pub id: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub token: String,
    pub raw: Value,
}

impl std::fmt::Debug for SocialUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SocialUser")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("email", &self.email)
            .field("avatar_url", &self.avatar_url)
            .field("token", &"[REDACTED]")
            .field("raw", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SocialProvider {
    Google,
    GitHub,
    Custom {
        auth_url: String,
        token_url: String,
        userinfo_url: String,
    },
}

#[derive(Clone)]
enum OAuthStateBackend {
    Memory(
        std::sync::Arc<
            tokio::sync::RwLock<std::collections::HashMap<String, (String, std::time::Instant)>>,
        >,
    ),
    #[cfg(feature = "database")]
    Database {
        db: std::sync::Arc<syathir_orm::DatabaseConnection>,
        table_name: String,
    },
    #[cfg(feature = "redis")]
    Redis {
        conn: syathir_redis::SharedRedisConn,
        prefix: String,
    },
}

/// Server-side one-time OAuth state + PKCE verifier store with automatic expiry pruning.
/// Supports in-memory (dev), Database, and Redis backends for multi-node deployments.
#[derive(Clone)]
pub struct OAuthStateStore {
    backend: OAuthStateBackend,
}

impl Default for OAuthStateStore {
    fn default() -> Self {
        Self::new()
    }
}

impl OAuthStateStore {
    pub fn new() -> Self {
        Self {
            backend: OAuthStateBackend::Memory(std::sync::Arc::new(tokio::sync::RwLock::new(
                std::collections::HashMap::new(),
            ))),
        }
    }

    /// Create a multi-node database-backed OAuth state store (auto-ensures `auth_oauth_states`).
    #[cfg(feature = "database")]
    pub async fn database(db: std::sync::Arc<syathir_orm::DatabaseConnection>) -> Result<Self> {
        Self::database_with_options(db, true).await
    }

    /// Create a multi-node database-backed OAuth state store, optionally running DDL to ensure
    /// `auth_oauth_states`.
    #[cfg(feature = "database")]
    pub async fn database_with_options(
        db: std::sync::Arc<syathir_orm::DatabaseConnection>,
        ensure_table: bool,
    ) -> Result<Self> {
        let store = Self {
            backend: OAuthStateBackend::Database {
                db,
                table_name: syathir_core::env_or("AUTH_OAUTH_STATES_TABLE", "auth_oauth_states"),
            },
        };
        if ensure_table {
            store.ensure_table().await?;
        }
        Ok(store)
    }

    /// Create a multi-node Redis-backed OAuth state store.
    #[cfg(feature = "redis")]
    pub fn redis(url: &str) -> Result<Self> {
        let client = redis::Client::open(url).map_err(|e| {
            SyathirError::Config(format!("Invalid Redis URL for OAuthStateStore: {e}"))
        })?;
        let prefix =
            syathir_core::env_or("AUTH_OAUTH_STATE_REDIS_PREFIX", "syathir:auth:oauth_state");
        Ok(Self {
            backend: OAuthStateBackend::Redis {
                conn: syathir_redis::SharedRedisConn::new(client),
                prefix,
            },
        })
    }

    #[cfg(feature = "database")]
    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::ConnectionTrait;
        let OAuthStateBackend::Database { db, table_name } = &self.backend else {
            return Ok(());
        };
        let tbl = syathir_orm::validate_sql_ident(table_name)?;
        let ddl = match db.get_database_backend() {
            syathir_orm::DatabaseBackend::MySql => format!(
                "CREATE TABLE IF NOT EXISTS {tbl} (\
                    state_key VARCHAR(255) PRIMARY KEY, \
                    code_verifier TEXT NOT NULL, \
                    expires_at_ms BIGINT NOT NULL\
                )"
            ),
            _ => format!(
                "CREATE TABLE IF NOT EXISTS {tbl} (\
                    state_key TEXT PRIMARY KEY, \
                    code_verifier TEXT NOT NULL, \
                    expires_at_ms BIGINT NOT NULL\
                )"
            ),
        };
        db.execute_unprepared(&ddl)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn store(&self, state: &str, code_verifier: &str, ttl_secs: u64) {
        let ttl = ttl_secs.max(60);
        match &self.backend {
            OAuthStateBackend::Memory(entries) => {
                let max_states = syathir_core::env_parse("AUTH_OAUTH_MAX_STATES", 10_000usize)
                    .unwrap_or(10_000)
                    .max(16);
                let now = std::time::Instant::now();
                let mut map = entries.write().await;
                map.retain(|_, (_, exp)| *exp > now);
                if map.len() >= max_states {
                    let evict_count = (max_states / 10).max(1);
                    let mut by_exp: Vec<(String, std::time::Instant)> =
                        map.iter().map(|(k, (_, exp))| (k.clone(), *exp)).collect();
                    by_exp.sort_unstable_by_key(|(_, exp)| *exp);
                    for (k, _) in by_exp.into_iter().take(evict_count) {
                        map.remove(&k);
                    }
                }
                let expires_at = now
                    .checked_add(std::time::Duration::from_secs(ttl))
                    .or_else(|| now.checked_add(std::time::Duration::from_secs(86_400 * 365)))
                    .unwrap_or(now);
                map.insert(state.to_string(), (code_verifier.to_string(), expires_at));
            }
            #[cfg(feature = "database")]
            OAuthStateBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let Ok(tbl) = syathir_orm::validate_sql_ident(table_name) else {
                    return;
                };
                let backend = db.get_database_backend();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let exp_ms = now_ms.saturating_add((ttl as i64).saturating_mul(1000));
                let (p1, p2, p3) = if backend == syathir_orm::DatabaseBackend::Postgres {
                    ("$1", "$2", "$3")
                } else {
                    ("?", "?", "?")
                };
                let del_exp = format!("DELETE FROM {tbl} WHERE expires_at_ms <= {p1}");
                let _ = db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        del_exp,
                        vec![now_ms.into()],
                    ))
                    .await;
                let sql = match backend {
                    syathir_orm::DatabaseBackend::MySql => format!(
                        "REPLACE INTO {tbl} (state_key, code_verifier, expires_at_ms) VALUES ({p1}, {p2}, {p3})"
                    ),
                    _ => format!(
                        "INSERT INTO {tbl} (state_key, code_verifier, expires_at_ms) VALUES ({p1}, {p2}, {p3}) \
                         ON CONFLICT (state_key) DO UPDATE SET code_verifier = EXCLUDED.code_verifier, expires_at_ms = EXCLUDED.expires_at_ms"
                    ),
                };
                let _ = db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        sql,
                        vec![
                            state.to_string().into(),
                            code_verifier.to_string().into(),
                            exp_ms.into(),
                        ],
                    ))
                    .await;
            }
            #[cfg(feature = "redis")]
            OAuthStateBackend::Redis { conn, prefix } => {
                use redis::AsyncCommands;
                if let Ok(mut c) = conn.get().await {
                    let key = format!("{prefix}:{state}");
                    if let Err(e) = c.set_ex::<_, _, ()>(key, code_verifier, ttl).await {
                        if e.is_io_error() || e.is_connection_dropped() {
                            conn.invalidate().await;
                        }
                    }
                }
            }
        }
    }

    /// Peek the value associated with an unexpired state key without consuming it.
    pub async fn peek(&self, state: &str) -> Option<String> {
        match &self.backend {
            OAuthStateBackend::Memory(entries) => {
                let now = std::time::Instant::now();
                let map = entries.read().await;
                map.get(state)
                    .filter(|(_, exp)| *exp > now)
                    .map(|(verifier, _)| verifier.clone())
            }
            #[cfg(feature = "database")]
            OAuthStateBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name).ok()?;
                let backend = db.get_database_backend();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let p1 = backend.placeholder(1);
                let p2 = backend.placeholder(2);
                let sel_sql = format!(
                    "SELECT code_verifier FROM {tbl} WHERE state_key = {p1} AND expires_at_ms > {p2}"
                );
                let row = db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        sel_sql,
                        vec![state.to_string().into(), now_ms.into()],
                    ))
                    .await
                    .ok()??;
                row.try_get::<String>("", "code_verifier").ok()
            }
            #[cfg(feature = "redis")]
            OAuthStateBackend::Redis { conn, prefix } => {
                let mut c = conn.get().await.ok()?;
                let key = format!("{prefix}:{state}");
                match redis::cmd("GET")
                    .arg(&key)
                    .query_async::<Option<String>>(&mut c)
                    .await
                {
                    Ok(v) => v,
                    Err(e) => {
                        if e.is_io_error() || e.is_connection_dropped() {
                            conn.invalidate().await;
                        }
                        None
                    }
                }
            }
        }
    }

    pub async fn consume(&self, state: &str) -> Option<String> {
        match &self.backend {
            OAuthStateBackend::Memory(entries) => {
                let now = std::time::Instant::now();
                let mut map = entries.write().await;
                map.retain(|_, (_, exp)| *exp > now);
                map.remove(state).map(|(verifier, _)| verifier)
            }
            #[cfg(feature = "database")]
            OAuthStateBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name).ok()?;
                let backend = db.get_database_backend();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let p1 = backend.placeholder(1);
                let p2 = backend.placeholder(2);
                let sel_sql = format!(
                    "SELECT code_verifier FROM {tbl} WHERE state_key = {p1} AND expires_at_ms > {p2}"
                );
                let row = db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        sel_sql,
                        vec![state.to_string().into(), now_ms.into()],
                    ))
                    .await
                    .ok()??;
                let verifier: String = row.try_get("", "code_verifier").ok()?;
                let del_sql = format!("DELETE FROM {tbl} WHERE state_key = {p1}");
                let res = db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        del_sql,
                        vec![state.to_string().into()],
                    ))
                    .await
                    .ok()?;
                if res.rows_affected() == 0 {
                    return None;
                }
                Some(verifier)
            }
            #[cfg(feature = "redis")]
            OAuthStateBackend::Redis { conn, prefix } => {
                let mut c = conn.get().await.ok()?;
                let key = format!("{prefix}:{state}");
                match redis::cmd("GETDEL")
                    .arg(&key)
                    .query_async::<Option<String>>(&mut c)
                    .await
                {
                    Ok(v) => v,
                    Err(e) => {
                        if e.is_io_error() || e.is_connection_dropped() {
                            conn.invalidate().await;
                        }
                        None
                    }
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct OAuth {
    provider: SocialProvider,
    client_id: String,
    client_secret: String,
    redirect_uri: String,
    scopes: Vec<String>,
    user_agent: String,
    #[cfg(feature = "oauth")]
    client: reqwest::Client,
}

impl std::fmt::Debug for OAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuth")
            .field("provider", &self.provider)
            .field("client_id", &self.client_id)
            .field("client_secret", &"[REDACTED]")
            .field("redirect_uri", &self.redirect_uri)
            .field("scopes", &self.scopes)
            .finish()
    }
}

#[cfg(feature = "oauth")]
struct SafeOAuthDnsResolver;

#[cfg(feature = "oauth")]
impl reqwest::dns::Resolve for SafeOAuthDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = syathir_core::proxy::resolve_safe_host(&host)
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

impl OAuth {
    pub fn try_new(
        provider: SocialProvider,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
        scopes: Vec<String>,
    ) -> Result<Self> {
        #[cfg(feature = "oauth")]
        let timeout_secs = syathir_core::env_parse("OAUTH_HTTP_TIMEOUT_SECS", 10u64)
            .unwrap_or(10)
            .max(1);
        #[cfg(feature = "oauth")]
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(timeout_secs))
            .dns_resolver(std::sync::Arc::new(SafeOAuthDnsResolver))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "failed to build SSRF-hardened OAuth reqwest::Client: {e}"
                ))
            })?;

        Ok(Self {
            provider,
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            redirect_uri: redirect_uri.into(),
            scopes,
            user_agent: "Syathir-OAuth".to_string(),
            #[cfg(feature = "oauth")]
            client,
        })
    }

    /// Panicking convenience wrapper around [`Self::try_new`].
    /// Prefer [`Self::try_new`] in production code so HTTP client errors return `Err`.
    pub fn new(
        provider: SocialProvider,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
        scopes: Vec<String>,
    ) -> Self {
        Self::try_new(provider, client_id, client_secret, redirect_uri, scopes)
            .expect("failed to build SSRF-hardened OAuth reqwest::Client")
    }

    #[cfg_attr(not(feature = "oauth"), allow(unused_mut, unused_variables))]
    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        #[cfg(feature = "oauth")]
        if let Ok(client) = reqwest::Client::builder()
            .timeout(timeout)
            .dns_resolver(std::sync::Arc::new(SafeOAuthDnsResolver))
            .redirect(reqwest::redirect::Policy::none())
            .build()
        {
            self.client = client;
        }
        self
    }

    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = user_agent.into();
        self
    }

    #[cfg(feature = "oauth")]
    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = client;
        self
    }

    pub fn try_generate_state() -> Result<String> {
        crate::token::try_generate_secure_token()
    }

    pub fn try_generate_pkce() -> Result<(String, String)> {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        let verifier = crate::token::try_generate_secure_token()?;
        let digest = Sha256::digest(verifier.as_bytes());
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
        Ok((verifier, challenge))
    }

    pub fn generate_state() -> String {
        crate::token::generate_secure_token()
    }

    pub fn generate_pkce() -> (String, String) {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        let verifier = crate::token::generate_secure_token();
        let digest = Sha256::digest(verifier.as_bytes());
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
        (verifier, challenge)
    }

    pub fn verify_state(expected: &str, actual: &str) -> Result<()> {
        if expected.is_empty()
            || actual.is_empty()
            || !crate::provider::constant_time_compare(expected, actual)
        {
            return Err(SyathirError::Unauthorized);
        }
        Ok(())
    }

    pub fn google(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        Self::new(
            SocialProvider::Google,
            client_id,
            client_secret,
            redirect_uri,
            vec![
                "openid".to_string(),
                "email".to_string(),
                "profile".to_string(),
            ],
        )
    }

    pub fn github(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        Self::new(
            SocialProvider::GitHub,
            client_id,
            client_secret,
            redirect_uri,
            vec!["read:user".to_string(), "user:email".to_string()],
        )
    }

    /// Microsoft Entra ID / Azure AD OAuth2 + OIDC preset.
    /// Pass `tenant = "common"`, `"organizations"`, `"consumers"`, or a specific tenant GUID.
    pub fn microsoft(
        tenant: impl AsRef<str>,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        let raw_t = tenant.as_ref().trim();
        let valid_tenant = !raw_t.is_empty()
            && !raw_t.contains("..")
            && raw_t
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        let t = if valid_tenant { raw_t } else { "common" };
        Self::custom(
            client_id,
            client_secret,
            redirect_uri,
            format!("https://login.microsoftonline.com/{t}/oauth2/v2.0/authorize"),
            format!("https://login.microsoftonline.com/{t}/oauth2/v2.0/token"),
            "https://graph.microsoft.com/oidc/userinfo",
        )
    }

    /// GitLab OAuth2 + OIDC preset (pass `"https://gitlab.com"` or your self-hosted GitLab URL).
    pub fn gitlab(
        base_url: impl AsRef<str>,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        let base = base_url.as_ref().trim().trim_end_matches('/');
        let base = if base.is_empty() {
            "https://gitlab.com"
        } else {
            base
        };
        Self::custom(
            client_id,
            client_secret,
            redirect_uri,
            format!("{base}/oauth/authorize"),
            format!("{base}/oauth/token"),
            format!("{base}/oauth/userinfo"),
        )
        .with_scopes(vec![
            "openid".to_string(),
            "read_user".to_string(),
            "email".to_string(),
            "profile".to_string(),
        ])
    }

    /// Discord OAuth2 preset.
    pub fn discord(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        Self::custom(
            client_id,
            client_secret,
            redirect_uri,
            "https://discord.com/api/oauth2/authorize",
            "https://discord.com/api/oauth2/token",
            "https://discord.com/api/users/@me",
        )
        .with_scopes(vec!["identify".to_string(), "email".to_string()])
    }

    /// Build an `OAuth` client from a parsed OpenID Connect Discovery JSON document
    /// (`/.well-known/openid-configuration`, compatible with Keycloak, Okta, Auth0, Cognito, Authentik).
    pub fn from_oidc_discovery_doc(
        doc: &Value,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Result<Self> {
        let extract_url = |field: &str| -> Result<String> {
            let raw = doc
                .get(field)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    SyathirError::Config(format!(
                        "OIDC discovery document missing required '{field}'"
                    ))
                })?;
            if syathir_core::is_production_like() {
                if !raw.starts_with("https://") {
                    return Err(SyathirError::Config(format!(
                        "OIDC discovery '{field}' must use https:// in production/staging"
                    )));
                }
            } else if !raw.starts_with("https://") && !raw.starts_with("http://") {
                return Err(SyathirError::Config(format!(
                    "OIDC discovery '{field}' must be an http(s):// URL"
                )));
            }
            Ok(raw.to_string())
        };

        let auth_url = extract_url("authorization_endpoint")?;
        let token_url = extract_url("token_endpoint")?;
        let userinfo_url = extract_url("userinfo_endpoint")?;

        Self::try_custom(
            client_id,
            client_secret,
            redirect_uri,
            auth_url,
            token_url,
            userinfo_url,
        )
    }

    /// Automatically discover OAuth2/OIDC endpoints by fetching
    /// `{issuer_url}/.well-known/openid-configuration`.
    #[cfg(feature = "oauth")]
    pub async fn discover_oidc(
        issuer_url: impl AsRef<str>,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Result<Self> {
        let issuer = issuer_url.as_ref().trim().trim_end_matches('/');
        if syathir_core::is_production_like() && !issuer.starts_with("https://") {
            return Err(SyathirError::Config(
                "OIDC issuer_url must use https:// in production/staging".into(),
            ));
        }
        if !issuer.starts_with("https://") && !issuer.starts_with("http://") {
            return Err(SyathirError::Config(
                "OIDC issuer_url must start with https:// or http://".into(),
            ));
        }
        let expected_issuer = issuer
            .strip_suffix("/.well-known/openid-configuration")
            .unwrap_or(issuer);
        let discovery_url = if issuer.ends_with("/.well-known/openid-configuration") {
            issuer.to_string()
        } else {
            format!("{issuer}/.well-known/openid-configuration")
        };
        syathir_core::proxy::validate_outbound_url(&discovery_url)?;
        static OIDC_HTTP_CLIENT: std::sync::OnceLock<Option<reqwest::Client>> =
            std::sync::OnceLock::new();
        let client = OIDC_HTTP_CLIENT
            .get_or_init(|| {
                let timeout_secs = syathir_core::env_parse("OAUTH_HTTP_TIMEOUT_SECS", 10u64)
                    .unwrap_or(10)
                    .max(1);
                reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(timeout_secs))
                    .dns_resolver(std::sync::Arc::new(SafeOAuthDnsResolver))
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .ok()
            })
            .clone()
            .ok_or_else(|| SyathirError::Internal("OIDC HTTP client init failed".into()))?;
        let resp =
            client.get(&discovery_url).send().await.map_err(|e| {
                SyathirError::Internal(format!("OIDC discovery request failed: {e}"))
            })?;
        if !resp.status().is_success() {
            return Err(SyathirError::Config(format!(
                "OIDC discovery endpoint returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        let doc: Value = read_oauth_json_bounded(resp, "OIDC discovery JSON")
            .await
            .map_err(|e| SyathirError::Config(e.to_string()))?;
        let doc_issuer = doc
            .get("issuer")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().trim_end_matches('/'))
            .ok_or_else(|| {
                SyathirError::Config("OIDC discovery document missing required 'issuer'".into())
            })?;
        if doc_issuer != expected_issuer {
            return Err(SyathirError::Config(format!(
                "OIDC discovery issuer mismatch: expected '{expected_issuer}', got '{doc_issuer}'"
            )));
        }
        Self::from_oidc_discovery_doc(&doc, client_id, client_secret, redirect_uri)
    }

    pub fn try_custom(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
        auth_url: impl Into<String>,
        token_url: impl Into<String>,
        userinfo_url: impl Into<String>,
    ) -> Result<Self> {
        Self::try_new(
            SocialProvider::Custom {
                auth_url: auth_url.into(),
                token_url: token_url.into(),
                userinfo_url: userinfo_url.into(),
            },
            client_id,
            client_secret,
            redirect_uri,
            vec![
                "openid".to_string(),
                "email".to_string(),
                "profile".to_string(),
            ],
        )
    }

    pub fn custom(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
        auth_url: impl Into<String>,
        token_url: impl Into<String>,
        userinfo_url: impl Into<String>,
    ) -> Self {
        Self::new(
            SocialProvider::Custom {
                auth_url: auth_url.into(),
                token_url: token_url.into(),
                userinfo_url: userinfo_url.into(),
            },
            client_id,
            client_secret,
            redirect_uri,
            vec![
                "openid".to_string(),
                "email".to_string(),
                "profile".to_string(),
            ],
        )
    }

    pub fn with_scopes(mut self, scopes: Vec<String>) -> Self {
        self.scopes = scopes;
        self
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn client_secret(&self) -> &str {
        &self.client_secret
    }

    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    pub fn redirect_url(&self, state: &str) -> String {
        let scope_str = self.scopes.join(" ");
        match self.provider {
            SocialProvider::Google => {
                format!(
                    "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&access_type=online",
                    urlencoding::encode(&self.client_id),
                    urlencoding::encode(&self.redirect_uri),
                    urlencoding::encode(&scope_str),
                    urlencoding::encode(state)
                )
            }
            SocialProvider::GitHub => {
                format!(
                    "https://github.com/login/oauth/authorize?client_id={}&redirect_uri={}&scope={}&state={}",
                    urlencoding::encode(&self.client_id),
                    urlencoding::encode(&self.redirect_uri),
                    urlencoding::encode(&scope_str),
                    urlencoding::encode(state)
                )
            }
            SocialProvider::Custom { ref auth_url, .. } => {
                let sep = if auth_url.contains('?') { "&" } else { "?" };
                format!(
                    "{auth_url}{sep}response_type=code&client_id={}&redirect_uri={}&scope={}&state={}",
                    urlencoding::encode(&self.client_id),
                    urlencoding::encode(&self.redirect_uri),
                    urlencoding::encode(&scope_str),
                    urlencoding::encode(state)
                )
            }
        }
    }

    pub fn redirect_url_with_pkce(&self, state: &str, code_challenge: &str) -> String {
        let base = self.redirect_url(state);
        format!(
            "{base}&code_challenge={}&code_challenge_method=S256",
            urlencoding::encode(code_challenge)
        )
    }

    #[cfg(feature = "oauth")]
    pub async fn user_from_code(&self, code: &str) -> Result<SocialUser> {
        self.user_from_code_internal(code, None).await
    }

    #[cfg(feature = "oauth")]
    pub async fn user_from_code_with_pkce(
        &self,
        code: &str,
        code_verifier: &str,
    ) -> Result<SocialUser> {
        self.user_from_code_internal(code, Some(code_verifier))
            .await
    }

    #[cfg(feature = "oauth")]
    async fn user_from_code_internal(
        &self,
        code: &str,
        code_verifier: Option<&str>,
    ) -> Result<SocialUser> {
        let http = &self.client;

        match self.provider {
            SocialProvider::Google => self.fetch_google_user(http, code, code_verifier).await,
            SocialProvider::GitHub => self.fetch_github_user(http, code, code_verifier).await,
            SocialProvider::Custom {
                ref token_url,
                ref userinfo_url,
                ..
            } => {
                syathir_core::proxy::validate_outbound_url(token_url)?;
                syathir_core::proxy::validate_outbound_url(userinfo_url)?;
                self.fetch_custom_user(http, code, code_verifier, token_url, userinfo_url)
                    .await
            }
        }
    }

    #[cfg(feature = "oauth")]
    async fn fetch_custom_user(
        &self,
        http: &reqwest::Client,
        code: &str,
        code_verifier: Option<&str>,
        token_url: &str,
        userinfo_url: &str,
    ) -> Result<SocialUser> {
        let mut params = vec![
            ("code", code),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("redirect_uri", &self.redirect_uri),
            ("grant_type", "authorization_code"),
        ];
        if let Some(verifier) = code_verifier {
            params.push(("code_verifier", verifier));
        }

        let token_raw = http
            .post(token_url)
            .form(&params)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "OAuth2 token exchange network error: {}",
                    e.without_url()
                ))
            })?;
        let token_resp: Value =
            read_oauth_json_bounded(token_raw, "Failed to parse token response JSON").await?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile_raw = http
            .get(userinfo_url)
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("OAuth2 userinfo fetch error: {}", e.without_url()))
            })?;
        let profile: Value =
            read_oauth_json_bounded(profile_raw, "Failed to parse userinfo JSON").await?;

        let id = extract_profile_id(&profile)?;
        let name = profile["name"].as_str().map(|s| s.to_string());

        let email_verified = profile["email_verified"].as_bool() == Some(true)
            || profile["verified"].as_bool() == Some(true);
        let email = if email_verified {
            profile["email"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        } else {
            None
        };
        let avatar_url = profile["picture"]
            .as_str()
            .or_else(|| profile["avatar_url"].as_str())
            .map(|s| s.to_string());

        Ok(SocialUser {
            id,
            name,
            email,
            avatar_url,
            token: access_token,
            raw: profile,
        })
    }

    #[cfg(feature = "oauth")]
    async fn fetch_google_user(
        &self,
        http: &reqwest::Client,
        code: &str,
        code_verifier: Option<&str>,
    ) -> Result<SocialUser> {
        let mut params = vec![
            ("code", code),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("redirect_uri", &self.redirect_uri),
            ("grant_type", "authorization_code"),
        ];
        if let Some(verifier) = code_verifier {
            params.push(("code_verifier", verifier));
        }

        let token_raw = http
            .post("https://oauth2.googleapis.com/token")
            .form(&params)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Google token exchange network error: {}",
                    e.without_url()
                ))
            })?;
        let token_resp: Value =
            read_oauth_json_bounded(token_raw, "Failed to parse Google token JSON").await?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile_raw = http
            .get("https://www.googleapis.com/oauth2/v3/userinfo")
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Google profile fetch error: {}", e.without_url()))
            })?;
        let profile: Value =
            read_oauth_json_bounded(profile_raw, "Failed to parse Google profile JSON").await?;

        let id = extract_profile_id(&profile)?;
        let name = profile["name"].as_str().map(|s| s.to_string());

        let email_verified = profile["email_verified"].as_bool() == Some(true)
            || profile["verified"].as_bool() == Some(true);
        let email = if email_verified {
            profile["email"].as_str().map(|s| s.to_string())
        } else {
            None
        };
        let avatar_url = profile["picture"].as_str().map(|s| s.to_string());

        Ok(SocialUser {
            id,
            name,
            email,
            avatar_url,
            token: access_token,
            raw: profile,
        })
    }

    #[cfg(feature = "oauth")]
    async fn fetch_github_user(
        &self,
        http: &reqwest::Client,
        code: &str,
        code_verifier: Option<&str>,
    ) -> Result<SocialUser> {
        let mut params = vec![
            ("code", code),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("redirect_uri", &self.redirect_uri),
        ];
        if let Some(verifier) = code_verifier {
            params.push(("code_verifier", verifier));
        }

        let token_raw = http
            .post("https://github.com/login/oauth/access_token")
            .header("Accept", "application/json")
            .form(&params)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "GitHub token exchange network error: {}",
                    e.without_url()
                ))
            })?;
        let token_resp: Value =
            read_oauth_json_bounded(token_raw, "Failed to parse GitHub token JSON").await?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile_raw = http
            .get("https://api.github.com/user")
            .header("User-Agent", &self.user_agent)
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("GitHub profile fetch error: {}", e.without_url()))
            })?;
        let profile: Value =
            read_oauth_json_bounded(profile_raw, "Failed to parse GitHub profile JSON").await?;

        let id = extract_profile_id(&profile)?;
        let name = profile["name"].as_str().map(|s| s.to_string());

        let mut email = None;
        if let Ok(resp) = http
            .get("https://api.github.com/user/emails")
            .header("User-Agent", &self.user_agent)
            .header("Accept", "application/json")
            .bearer_auth(&access_token)
            .send()
            .await
        {
            if let Ok(emails) =
                read_oauth_json_bounded::<Vec<Value>>(resp, "Failed to parse GitHub emails JSON")
                    .await
            {
                email = emails
                    .iter()
                    .find(|e| {
                        e["primary"].as_bool().unwrap_or(false)
                            && e["verified"].as_bool().unwrap_or(false)
                    })
                    .or_else(|| {
                        emails
                            .iter()
                            .find(|e| e["verified"].as_bool().unwrap_or(false))
                    })
                    .and_then(|e| e["email"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
            }
        }

        let avatar_url = profile["avatar_url"].as_str().map(|s| s.to_string());

        Ok(SocialUser {
            id,
            name,
            email,
            avatar_url,
            token: access_token,
            raw: profile,
        })
    }
}

#[cfg(feature = "oauth")]
const MAX_OAUTH_RESPONSE_BYTES: usize = 1024 * 1024;

#[cfg(feature = "oauth")]
async fn read_oauth_json_bounded<T: serde::de::DeserializeOwned>(
    mut resp: reqwest::Response,
    context: &str,
) -> Result<T> {
    let status = resp.status();
    if !status.is_success() {
        return Err(SyathirError::Internal(format!(
            "{context}: upstream returned HTTP {}",
            status.as_u16()
        )));
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_OAUTH_RESPONSE_BYTES as u64 {
            return Err(SyathirError::Internal(format!(
                "{context}: response exceeds {MAX_OAUTH_RESPONSE_BYTES} bytes"
            )));
        }
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| SyathirError::Internal(format!("{context}: {}", e.without_url())))?
    {
        if buf.len().saturating_add(chunk.len()) > MAX_OAUTH_RESPONSE_BYTES {
            return Err(SyathirError::Internal(format!(
                "{context}: response exceeds {MAX_OAUTH_RESPONSE_BYTES} bytes"
            )));
        }
        buf.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&buf).map_err(|e| SyathirError::Internal(format!("{context}: {e}")))
}

pub fn extract_profile_id(profile: &Value) -> Result<String> {
    let raw_id = if let Some(s) = profile["sub"].as_str() {
        s.trim().to_string()
    } else if let Some(n) = profile["id"].as_i64() {
        n.to_string()
    } else if let Some(u) = profile["id"].as_u64() {
        u.to_string()
    } else if let Some(s) = profile["id"].as_str() {
        s.trim().to_string()
    } else {
        String::new()
    };

    if raw_id.is_empty() || raw_id.eq_ignore_ascii_case("null") {
        return Err(SyathirError::Validation(
            "OAuth provider profile missing user id".into(),
        ));
    }
    Ok(raw_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_google_redirect_url() {
        let social = OAuth::google(
            "client-123",
            "secret",
            "https://app.com/auth/google/callback",
        );
        let url = social.redirect_url("state-xyz");
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth"));
        assert!(url.contains("client_id=client-123"));
        assert!(url.contains("state=state-xyz"));
        assert!(url.contains("scope=openid%20email%20profile"));
    }

    #[test]
    fn test_github_redirect_url() {
        let social = OAuth::github(
            "gh-client",
            "gh-sec",
            "https://app.com/auth/github/callback",
        );
        let url = social.redirect_url("random-state-token");
        assert!(url.starts_with("https://github.com/login/oauth/authorize"));
        assert!(url.contains("client_id=gh-client"));
        assert!(url.contains("state=random-state-token"));
        assert!(url.contains("scope=read%3Auser%20user%3Aemail"));
    }

    #[test]
    fn test_custom_redirect_url() {
        let social = OAuth::custom(
            "keycloak-client",
            "keycloak-sec",
            "https://app.com/callback",
            "https://sso.corp.com/auth",
            "https://sso.corp.com/token",
            "https://sso.corp.com/userinfo",
        );
        let url = social.redirect_url("custom-state");
        assert!(url.starts_with("https://sso.corp.com/auth?"));
        assert!(url.contains("client_id=keycloak-client"));
        assert!(url.contains("state=custom-state"));
    }

    #[test]
    fn test_microsoft_gitlab_discord_and_oidc_discovery_doc() {
        let ms = OAuth::microsoft("common", "ms-id", "ms-sec", "https://app.test/cb");
        let ms_url = ms.redirect_url("st1");
        assert!(
            ms_url.starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/authorize")
        );
        assert!(ms_url.contains("client_id=ms-id"));

        let gl = OAuth::gitlab(
            "https://git.corp.local/",
            "gl-id",
            "gl-sec",
            "https://app.test/cb",
        );
        let gl_url = gl.redirect_url("st2");
        assert!(gl_url.starts_with("https://git.corp.local/oauth/authorize"));
        assert!(gl_url.contains("read_user"));

        let dc = OAuth::discord("dc-id", "dc-sec", "https://app.test/cb");
        let dc_url = dc.redirect_url("st3");
        assert!(dc_url.starts_with("https://discord.com/api/oauth2/authorize"));
        assert!(dc_url.contains("identify"));

        let doc = serde_json::json!({
            "authorization_endpoint": "https://auth.example.com/realms/main/protocol/openid-connect/auth",
            "token_endpoint": "https://auth.example.com/realms/main/protocol/openid-connect/token",
            "userinfo_endpoint": "https://auth.example.com/realms/main/protocol/openid-connect/userinfo"
        });
        let oidc = OAuth::from_oidc_discovery_doc(&doc, "kc-id", "kc-sec", "https://app.test/cb")
            .expect("valid oidc doc");
        assert!(oidc
            .redirect_url("st4")
            .starts_with("https://auth.example.com/realms/main/protocol/openid-connect/auth?"));

        let bad_doc =
            serde_json::json!({ "authorization_endpoint": "https://auth.example.com/auth" });
        assert!(
            OAuth::from_oidc_discovery_doc(&bad_doc, "kc-id", "kc-sec", "https://app.test/cb")
                .is_err()
        );
    }

    #[test]
    fn test_oauth_debug_redacts_secret_and_state_verification() {
        let social = OAuth::github("gh-id", "top-secret-client-secret", "https://app.com/cb");
        let debug_str = format!("{social:?}");
        assert!(debug_str.contains("[REDACTED]"));
        assert!(!debug_str.contains("top-secret-client-secret"));

        let state = OAuth::generate_state();
        assert_eq!(state.len(), 64);
        assert!(OAuth::verify_state(&state, &state).is_ok());
        assert!(OAuth::verify_state(&state, "wrong").is_err());
        assert!(OAuth::verify_state("", "").is_err());
    }

    #[test]
    fn test_extract_profile_id_rejects_missing_or_null() {
        assert!(extract_profile_id(&serde_json::json!({})).is_err());
        assert!(extract_profile_id(&serde_json::json!({"id": null})).is_err());
        assert!(extract_profile_id(&serde_json::json!({"id": "null"})).is_err());
        assert!(extract_profile_id(&serde_json::json!({"id": ""})).is_err());
        assert_eq!(
            extract_profile_id(&serde_json::json!({"id": 12345})).unwrap(),
            "12345"
        );
        assert_eq!(
            extract_profile_id(&serde_json::json!({"sub": "google-sub-1"})).unwrap(),
            "google-sub-1"
        );
    }

    #[test]
    fn test_oauth_try_new_and_try_custom() {
        let oauth = OAuth::try_new(
            SocialProvider::Google,
            "cid",
            "csec",
            "https://app.test/callback",
            vec!["openid".to_string()],
        )
        .unwrap();
        assert!(oauth.redirect_url("st").contains("client_id=cid"));

        let custom = OAuth::try_custom(
            "cid",
            "csec",
            "https://app.test/callback",
            "https://idp.test/auth",
            "https://idp.test/token",
            "https://idp.test/userinfo",
        )
        .unwrap();
        assert!(custom
            .redirect_url("st")
            .starts_with("https://idp.test/auth?"));
    }

    #[cfg(feature = "oauth")]
    #[tokio::test]
    async fn test_read_oauth_json_bounded_rejects_non_2xx_without_body_leak() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            let body = r#"{"access_token":"should-never-parse","secret":"upstream-secret-leak"}"#;
            let resp = format!(
                "HTTP/1.1 502 Bad Gateway\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .get(format!("http://{addr}/token"))
            .send()
            .await
            .unwrap();
        let err = read_oauth_json_bounded::<Value>(resp, "OAuth token")
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("HTTP 502"), "unexpected error: {msg}");
        assert!(
            !msg.contains("upstream-secret-leak"),
            "error must not leak upstream response body: {msg}"
        );
        server.await.unwrap();
    }
}
