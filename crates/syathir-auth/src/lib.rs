#![forbid(unsafe_code)]

pub mod enterprise;
pub mod extract;
pub mod gate;
pub mod hasher;
pub mod jwks;
pub mod oauth;
#[cfg(feature = "passkey")]
pub mod passkey;
pub mod provider;
pub mod rbac;
pub mod reset;
pub mod routes;
pub mod session;
pub mod throttle;
pub mod token;
pub mod totp;
pub mod user;

pub use enterprise::{
    generate_email_verification_token, generate_magic_link_token,
    verify_and_consume_email_verification_token, verify_and_consume_email_verification_token_with,
    verify_and_consume_magic_link_token, verify_and_consume_magic_link_token_with,
    verify_email_verification_token, verify_magic_link_token, DeviceSession,
    ImpersonationAuditEvent, ImpersonationContext, MemoryPurposeTokenStore,
    MemorySessionRegistryStore, PurposeTokenStore, SessionRegistry, SessionRegistryStore,
};
#[cfg(feature = "database")]
pub use enterprise::{
    DatabasePurposeTokenStore, DatabaseSessionRegistryStore, DEFAULT_DEVICE_SESSIONS_TABLE,
    DEFAULT_PURPOSE_TOKENS_TABLE,
};
#[cfg(feature = "redis")]
pub use enterprise::{RedisPurposeTokenStore, RedisSessionRegistryStore};
pub use gate::{Ability, BeforeHook, Gate, Guard, GuestGuard, Policy};
pub use user::{Authorizable, User};

pub use extract::{
    bearer_auth, require_active_user, require_auth, require_permission, require_verified_email,
    AuthUser, Authorized, CurrentUser, MaybeUser, PermissionSpec, PolicyRule, RequirePermission,
    RequireRole, RoleSpec,
};
pub use hasher::{hash_password, verify_password, Argon2Hasher, Hasher};
pub use jwks::{JwksKey, JwksSet};
pub use oauth::{OAuth, OAuthStateStore, SocialProvider, SocialUser};
#[cfg(feature = "passkey")]
pub use passkey::{
    extract_and_verify_cose_public_key, verify_webauthn_assertion, AllowedCredential,
    AuthenticatorSelection, CredParam, MemoryPasskeyStore, PasskeyAuthenticationChallenge,
    PasskeyRecord, PasskeyRegistrationChallenge, PasskeyStore, PasskeyUser, RelyingParty,
    StoredPasskeyCredential,
};
pub use provider::{Credentials, MemoryUserProvider, UserProvider, UserRecord};
#[cfg(feature = "database")]
pub use provider::{DatabaseUserProvider, DEFAULT_USER_TABLE};
pub use rbac::{
    AbacContext, AbacRule, CaslMappingConfig, CaslRule, RbacPolicy, RbacRegistry, RbacRouteRule,
};
#[cfg(feature = "database")]
pub use rbac::{DatabaseRbacStore, EffectivePermissions, RbacSeedReport, RbacSeeder, RbacTables};
pub use reset::{
    extract_token_email, generate_reset_token, generate_reset_token_bound, verify_reset_token,
    verify_reset_token_bound,
};
pub use routes::{
    jwks_handler, oauth_metadata, router as auth_router, OAuthMetadata, ERR_CODE_ACCOUNT_SUSPENDED,
    ERR_CODE_HASHING_FAILED, ERR_CODE_INTERNAL_ERROR, ERR_CODE_INVALID_CREDENTIALS,
    ERR_CODE_INVALID_RESET_TOKEN, ERR_CODE_PASSWORD_TOO_LONG, ERR_CODE_PASSWORD_TOO_SHORT,
    ERR_CODE_PASSWORD_UPDATE_FAILED, ERR_CODE_SESSION_REVOCATION_FAILED,
    ERR_CODE_TOO_MANY_REQUESTS,
};
pub use session::{
    build_clear_session_cookie, build_clear_session_cookie_with_config,
    build_clear_session_hint_cookie, build_clear_session_hint_cookie_with_config,
    build_session_cookie, build_session_cookie_with_config, build_session_hint_cookie,
    build_session_hint_cookie_with_config, extract_session_token, SESSION_COOKIE_NAME,
};
pub use syathir_core::IsolationScopes;
#[cfg(feature = "redis")]
pub use throttle::RedisThrottleStore;
#[cfg(feature = "database")]
pub use throttle::{DatabaseThrottleStore, DEFAULT_THROTTLE_TABLE};
pub use throttle::{LoginThrottler, MemoryThrottleStore, ThrottleConfig, ThrottleStore};
#[cfg(feature = "redis")]
pub use token::RedisTokenStore;
pub use token::{
    try_generate_secure_token, MemoryTokenStore, RefreshTokenStore, TokenPair, TokenStore,
};
#[cfg(feature = "database")]
pub use token::{DatabaseTokenStore, DEFAULT_TOKEN_TABLE};
#[cfg(feature = "database")]
pub use totp::DatabaseTotpStore;
pub use totp::{
    MemoryTotpStore, RecoveryCodeSet, Totp, TotpStore, UserTotpState, DEFAULT_TOTP_DIGITS,
    DEFAULT_TOTP_STEP_SECS, DEFAULT_TOTP_TOLERANCE_STEPS,
};

use std::sync::Arc;

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};

#[async_trait]
pub trait PasswordResetSender: Send + Sync {
    async fn send_reset_instructions(&self, email: &str, token: &str) -> Result<()>;
}

#[async_trait]
impl<F, Fut> PasswordResetSender for F
where
    F: Fn(String, String) -> Fut + Send + Sync,
    Fut: std::future::Future<Output = Result<()>> + Send + 'static,
{
    async fn send_reset_instructions(&self, email: &str, token: &str) -> Result<()> {
        (self)(email.to_string(), token.to_string()).await
    }
}

#[derive(Clone)]
pub struct Auth {
    users: Arc<dyn UserProvider>,
    tokens: Arc<dyn TokenStore>,
    throttler: Arc<LoginThrottler>,
    secret: String,
    previous_secrets: Vec<String>,
    cookie_name: String,
    config: syathir_core::config::AuthConfig,
    identity_prefix: String,
    password_reset_sender: Option<Arc<dyn PasswordResetSender>>,
    session_registry: Option<SessionRegistry>,
}

/// Collects rotated HKDF subkeys plus legacy raw secrets (pre-HKDF) accepted for verification.
fn auth_previous_secrets(ring: &syathir_core::DomainKeyRing) -> Vec<String> {
    let mut out: Vec<String> = ring.all_hex_keys().into_iter().skip(1).collect();
    out.extend(ring.legacy_raw_secrets().map(str::to_string));
    out
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Auth")
            .field("cookie_name", &self.cookie_name)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

pub(crate) fn default_identity_prefix() -> String {
    std::env::var("AUTH_IDENTITY_PREFIX")
        .ok()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "user:".to_string())
}

pub fn validate_app_key(secret: &str, is_prod: bool) -> Result<()> {
    let trimmed = secret.trim();
    if is_prod {
        let lower = trimmed.to_ascii_lowercase();

        let banned = [
            "dev_secret_key_change_in_production",
            "placeholder",
            "example",
            "changethis",
            "yoursecrethere",
            "base64:dev_",
        ];
        if banned.iter().any(|b| lower.contains(b))
            || matches!(
                lower.as_str(),
                "secret" | "changeme" | "password" | "test" | "default"
            )
        {
            return Err(SyathirError::Config(
                "CRITICAL SECURITY MISCONFIGURATION: APP_KEY contains a development template placeholder in production! Run `openssl rand -base64 32` to generate a secure key.".into(),
            ));
        }
    }
    let key_len = if trimmed.starts_with("base64:") {
        syathir_core::decode_key_material(trimmed).len()
    } else {
        trimmed.len()
    };
    if key_len < 32 {
        let level = if is_prod { "production" } else { "development" };
        return Err(SyathirError::Config(format!(
            "APP_KEY must be at least 32 bytes for {level} (recommended: `openssl rand -base64 32`)"
        )));
    }
    Ok(())
}

impl Auth {
    pub fn new(users: Arc<dyn UserProvider>) -> Result<Self> {
        Self::try_with_store(users, Arc::new(MemoryTokenStore::new()))
    }

    pub fn try_with_store(
        users: Arc<dyn UserProvider>,
        tokens: Arc<dyn TokenStore>,
    ) -> Result<Self> {
        let ring = syathir_core::DomainKeyRing::resolve_required(syathir_core::KeyDomain::Auth)
            .map_err(|_| {
                SyathirError::Config(
                    "APP_KEY (or AUTH_SECRET) is not configured. Ensure it is set to at least 32 bytes in the environment.".into(),
                )
            })?;
        validate_app_key(ring.raw_primary(), syathir_core::is_production_like())?;
        let secret = ring.primary_hex();
        let previous_secrets = auth_previous_secrets(&ring);
        let config = syathir_core::config::AuthConfig::from_env();
        let cookie_name = config.cookie_name.clone();
        let identity_prefix = default_identity_prefix();
        Ok(Self {
            users,
            tokens,
            throttler: Arc::new(LoginThrottler::default()),
            secret,
            previous_secrets,
            cookie_name,
            config,
            identity_prefix,
            password_reset_sender: None,
            session_registry: None,
        })
    }

    pub fn with_all(
        users: Arc<dyn UserProvider>,
        tokens: Arc<dyn TokenStore>,
        throttler: Arc<LoginThrottler>,
        secret: impl Into<String>,
    ) -> Self {
        let config = syathir_core::config::AuthConfig::from_env();
        let cookie_name = config.cookie_name.clone();
        let identity_prefix = default_identity_prefix();
        Self {
            users,
            tokens,
            throttler,
            secret: secret.into(),
            previous_secrets: Vec::new(),
            cookie_name,
            config,
            identity_prefix,
            password_reset_sender: None,
            session_registry: None,
        }
    }

    pub fn with_identity_prefix(mut self, prefix: impl Into<String>) -> Self {
        let p = prefix.into();
        if !p.is_empty() {
            self.identity_prefix = p;
        }
        self
    }

    pub fn identity_prefix(&self) -> &str {
        &self.identity_prefix
    }

    pub fn with_session_registry(mut self, registry: SessionRegistry) -> Self {
        self.session_registry = Some(registry);
        self
    }

    pub fn session_registry(&self) -> Option<&SessionRegistry> {
        self.session_registry.as_ref()
    }

    pub fn with_password_reset_sender(mut self, sender: Arc<dyn PasswordResetSender>) -> Self {
        self.password_reset_sender = Some(sender);
        self
    }

    pub fn password_reset_sender(&self) -> Option<&Arc<dyn PasswordResetSender>> {
        self.password_reset_sender.as_ref()
    }

    pub fn config(&self) -> &syathir_core::config::AuthConfig {
        &self.config
    }

    pub fn with_config(mut self, config: syathir_core::config::AuthConfig) -> Self {
        self.cookie_name = config.cookie_name.clone();
        self.config = config;
        self
    }

    pub fn with_cookie_name(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.config.cookie_name = name.clone();
        self.cookie_name = name;
        self
    }

    pub fn cookie_name(&self) -> &str {
        &self.cookie_name
    }

    pub fn memory(users: MemoryUserProvider) -> Self {
        Self::with_all(
            Arc::new(users),
            Arc::new(MemoryTokenStore::new()),
            Arc::new(LoginThrottler::default()),
            crate::token::generate_secure_token(),
        )
    }

    pub fn memory_user(
        email: impl Into<String>,
        name: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self::memory(MemoryUserProvider::from_users([(
            User::new(1, email, name),
            password,
        )]))
    }

    #[cfg(feature = "database")]
    fn try_resolve_database_ring() -> Result<syathir_core::DomainKeyRing> {
        let ring = match syathir_core::DomainKeyRing::resolve_required(
            syathir_core::KeyDomain::Auth,
        ) {
            Ok(ring) => ring,
            Err(_) if syathir_core::is_production_like() => {
                return Err(SyathirError::Config(
                    "Refusing to start Auth::database in production/staging without APP_KEY or AUTH_SECRET configured".into(),
                ));
            }
            Err(_) => {
                let ephemeral = crate::token::try_generate_secure_token()?;
                syathir_core::DomainKeyRing::from_secrets(
                    ephemeral,
                    &[],
                    syathir_core::KeyDomain::Auth,
                )
            }
        };
        if syathir_core::is_production_like() {
            validate_app_key(ring.raw_primary(), true).map_err(|e| {
                SyathirError::Config(format!(
                    "Refusing to start Auth::database in production/staging with weak APP_KEY/AUTH_SECRET: {e}"
                ))
            })?;
        }
        Ok(ring)
    }

    #[cfg(feature = "database")]
    fn try_with_database_ring(
        users: Arc<dyn UserProvider>,
        tokens: Arc<dyn TokenStore>,
    ) -> Result<Self> {
        let ring = Self::try_resolve_database_ring()?;
        let mut auth = Self::with_all(
            users,
            tokens,
            Arc::new(LoginThrottler::default()),
            ring.primary_hex(),
        );
        auth.previous_secrets = auth_previous_secrets(&ring);
        Ok(auth)
    }

    #[cfg(feature = "database")]
    fn with_database_ring(users: Arc<dyn UserProvider>, tokens: Arc<dyn TokenStore>) -> Self {
        Self::try_with_database_ring(users, tokens).unwrap_or_else(|e| panic!("{e}"))
    }

    pub fn with_token_store(mut self, tokens: Arc<dyn TokenStore>) -> Self {
        self.tokens = tokens;
        self
    }

    #[cfg(feature = "database")]
    pub fn try_database(
        db: Arc<syathir_orm::DatabaseConnection>,
        users: Arc<dyn UserProvider>,
    ) -> Result<Self> {
        Self::try_with_database_ring(users, Arc::new(DatabaseTokenStore::new(db)))
    }

    /// Panicking convenience wrapper around [`Self::try_database`].
    /// Prefer [`Self::try_database`] in production code so missing or weak keys return `Err`.
    #[cfg(feature = "database")]
    pub fn database(
        db: Arc<syathir_orm::DatabaseConnection>,
        users: Arc<dyn UserProvider>,
    ) -> Self {
        Self::with_database_ring(users, Arc::new(DatabaseTokenStore::new(db)))
    }

    #[cfg(feature = "database")]
    pub fn try_from_database(db: Arc<syathir_orm::DatabaseConnection>) -> Result<Self> {
        let users = Arc::new(DatabaseUserProvider::new((*db).clone()));
        let tokens = Arc::new(DatabaseTokenStore::new(db));
        Self::try_with_database_ring(users, tokens)
    }

    /// Panicking convenience wrapper around [`Self::try_from_database`].
    /// Prefer [`Self::try_from_database`] in production code so missing or weak keys return `Err`.
    #[cfg(feature = "database")]
    pub fn from_database(db: Arc<syathir_orm::DatabaseConnection>) -> Self {
        let users = Arc::new(DatabaseUserProvider::new((*db).clone()));
        let tokens = Arc::new(DatabaseTokenStore::new(db));
        Self::with_database_ring(users, tokens)
    }

    #[cfg(feature = "database")]
    pub async fn from_database_with_options(
        db: Arc<syathir_orm::DatabaseConnection>,
        config: syathir_core::config::AuthConfig,
        ensure_tables: bool,
    ) -> Result<Self> {
        let users = DatabaseUserProvider::new((*db).clone());
        if ensure_tables {
            users.ensure_table().await?;
        }

        let tokens = DatabaseTokenStore::new(db.clone());
        if ensure_tables {
            tokens.ensure_table().await?;
        }

        let orm_db = syathir_orm::Db {
            conn: (*db).clone(),
        };
        let throttler = if ensure_tables {
            LoginThrottler::database_ready(&orm_db, ThrottleConfig::default()).await?
        } else {
            LoginThrottler::database(&orm_db, ThrottleConfig::default())
        };
        let sessions = if ensure_tables {
            SessionRegistry::database_ready(&orm_db).await?
        } else {
            SessionRegistry::database(orm_db)
        };

        let ring = Self::try_resolve_database_ring()?;
        let mut auth = Self::with_all(
            Arc::new(users),
            Arc::new(tokens),
            Arc::new(throttler),
            ring.primary_hex(),
        )
        .with_config(config)
        .with_session_registry(sessions);
        auth.previous_secrets = auth_previous_secrets(&ring);
        Ok(auth)
    }

    #[cfg(feature = "database")]
    pub async fn from_database_ready(db: Arc<syathir_orm::DatabaseConnection>) -> Result<Self> {
        Self::from_database_with_options(db, syathir_core::config::AuthConfig::from_env(), true)
            .await
    }

    pub fn tokens(&self) -> &dyn TokenStore {
        self.tokens.as_ref()
    }

    pub fn users(&self) -> &dyn UserProvider {
        self.users.as_ref()
    }

    pub fn throttler(&self) -> &LoginThrottler {
        self.throttler.as_ref()
    }

    pub fn secret(&self) -> &str {
        &self.secret
    }

    pub fn with_secret(mut self, secret: impl Into<String>) -> Self {
        self.secret = secret.into();
        self
    }

    /// Adds a rotated/previous secret accepted when verifying stateless tokens
    /// (password reset, email verification). New tokens always use [`Self::secret`].
    pub fn with_previous_secret(mut self, secret: impl Into<String>) -> Self {
        let s = secret.into();
        if !s.trim().is_empty() {
            self.previous_secrets.push(s);
        }
        self
    }

    /// Current secret first, followed by rotated and legacy secrets, for verification.
    pub fn verification_secrets(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.secret.as_str())
            .chain(self.previous_secrets.iter().map(String::as_str))
    }

    pub fn with_throttler(mut self, throttler: Arc<LoginThrottler>) -> Self {
        self.throttler = throttler;
        self
    }

    pub async fn attempt(&self, creds: &Credentials) -> Result<(String, User)> {
        self.attempt_with_remember(creds, false).await
    }

    pub async fn attempt_with_remember(
        &self,
        creds: &Credentials,
        remember_me: bool,
    ) -> Result<(String, User)> {
        self.attempt_with_session(creds, remember_me, None, None)
            .await
    }

    pub async fn attempt_with_session(
        &self,
        creds: &Credentials,
        remember_me: bool,
        ip_address: Option<String>,
        user_agent: Option<String>,
    ) -> Result<(String, User)> {
        let email_key = creds.email.trim().to_lowercase();
        let ip_key = ip_address
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|ip| format!("ip:login:{ip}"));

        if let Err(retry_after) = self.throttler.check(&email_key).await {
            return Err(SyathirError::TooManyRequests(retry_after));
        }
        if let Some(ref key) = ip_key {
            if let Err(retry_after) = self.throttler.check(key).await {
                return Err(SyathirError::TooManyRequests(retry_after));
            }
        }

        let Some(record) = self.users.find_by_email(&email_key).await? else {
            // Static precomputed Argon2id PHC hash so timing-equalization never blocks
            // a Tokio worker thread computing an initial hash on first invalid login.
            const DUMMY_ARGON2_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c3lhdGhpcl9kdW1teV9zYWx0$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
            let dummy_record = UserRecord::new(User::default(), DUMMY_ARGON2_HASH);
            let _ = self
                .users
                .verify_password(&dummy_record, &creds.password)
                .await;
            self.throttler.record_failure(&email_key).await;
            if let Some(ref key) = ip_key {
                self.throttler.record_failure(key).await;
            }
            return Err(SyathirError::Unauthorized);
        };

        if !self.users.verify_password(&record, &creds.password).await? {
            self.throttler.record_failure(&email_key).await;
            if let Some(ref key) = ip_key {
                self.throttler.record_failure(key).await;
            }
            return Err(SyathirError::Unauthorized);
        }

        if !record.user.is_active {
            self.throttler.record_failure(&email_key).await;
            if let Some(ref key) = ip_key {
                self.throttler.record_failure(key).await;
            }
            return Err(SyathirError::Forbidden);
        }

        self.throttler.clear(&email_key).await;

        let user = record.user;
        let ttl = if remember_me {
            std::time::Duration::from_secs(self.config.remember_me_max_age_secs)
        } else {
            std::time::Duration::from_secs(self.config.session_max_age_secs)
        };

        let token = self
            .tokens
            .issue_with_ttl(&user.subject(), Some(ttl))
            .await?;
        if let Some(ref reg) = self.session_registry {
            let sess_id = SessionRegistry::derive_session_id(&token);
            let mut scopes: Vec<String> = user
                .scopes
                .iter()
                .map(|(k, v)| format!("{k}:{v}"))
                .collect();
            scopes.sort();
            if let Err(err) = reg
                .register_async(sess_id, user.id, ip_address, user_agent, scopes, Some(ttl))
                .await
            {
                tracing::warn!(error = %err, user_id = user.id, "Failed to record device session");
            }
        }
        Ok((token, user))
    }

    pub async fn logout(&self, token: &str) -> Result<()> {
        self.tokens.revoke(token).await?;
        if let Some(ref reg) = self.session_registry {
            let sess_id = SessionRegistry::derive_session_id(token);
            let _ = reg.revoke_async(&sess_id).await;
        }
        Ok(())
    }

    pub async fn logout_all(&self, user: &User) -> Result<usize> {
        let count = self.tokens.revoke_all_for_subject(&user.subject()).await?;
        if let Some(ref reg) = self.session_registry {
            let _ = reg.revoke_all_for_user_async(user.id).await;
        }
        Ok(count)
    }

    pub async fn user_from_token(&self, token: &str) -> Result<Option<User>> {
        self.user_from_token_inner(token, true).await
    }

    pub(crate) async fn user_from_token_skip_revocation_check(
        &self,
        token: &str,
    ) -> Result<Option<User>> {
        self.user_from_token_inner(token, false).await
    }

    async fn user_from_token_inner(
        &self,
        token: &str,
        check_revocation: bool,
    ) -> Result<Option<User>> {
        if check_revocation {
            if let Some(ref reg) = self.session_registry {
                let sid = crate::enterprise::SessionRegistry::derive_session_id(token);
                if reg.is_revoked_async(&sid).await? {
                    let _ = self.tokens.revoke(token).await;
                    return Ok(None);
                }
            }
        }
        let Some(subject) = self.tokens.subject(token).await? else {
            return Ok(None);
        };
        let id: i64 = subject.parse().map_err(|_| SyathirError::Unauthorized)?;
        let user = self.users.find_by_id(id).await?;
        if let Some(ref u) = user {
            if !u.is_active {
                let _ = self.tokens.revoke(token).await;
                return Ok(None);
            }
        }
        Ok(user)
    }
}

#[cfg(test)]
pub(crate) mod test_env {
    pub(crate) static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(crate) struct EnvGuard {
        key: &'static str,
        prev: Option<String>,
    }

    impl EnvGuard {
        pub(crate) fn set(key: &'static str, val: &str) -> Self {
            let prev = std::env::var(key).ok();
            std::env::set_var(key, val);
            Self { key, prev }
        }

        pub(crate) fn remove(key: &'static str) -> Self {
            let prev = std::env::var(key).ok();
            std::env::remove_var(key);
            Self { key, prev }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.prev {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::json;
    use tower::ServiceExt;

    async fn login(
        axum::Extension(auth): axum::Extension<Auth>,
        Json(body): Json<Credentials>,
    ) -> std::result::Result<Json<serde_json::Value>, axum::http::StatusCode> {
        let (token, user) = auth
            .attempt(&body)
            .await
            .map_err(|_| axum::http::StatusCode::UNAUTHORIZED)?;
        Ok(Json(json!({ "token": token, "user": user })))
    }

    async fn me(AuthUser(user): AuthUser) -> Json<User> {
        Json(user)
    }

    #[tokio::test]
    async fn login_and_me_roundtrip() {
        let auth = Auth::memory(MemoryUserProvider::from_users([(
            User::new(1, "a@b.c", "Ada"),
            "secret",
        )]));

        let app = Router::new()
            .route("/login", post(login))
            .route("/me", get(me))
            .layer(axum::middleware::from_fn(bearer_auth))
            .layer(axum::Extension(auth));

        let login_res = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/login")
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from(
                        serde_json::to_vec(&json!({"email":"a@b.c","password":"secret"})).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login_res.status(), 200);
        let bytes = axum::body::to_bytes(login_res.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let token = body["token"].as_str().unwrap();

        let me_res = app
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/me")
                    .header("authorization", format!("Bearer {token}"))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(me_res.status(), 200);
    }

    #[tokio::test]
    async fn token_store_subject_resolved_via_provider() {
        let users = Arc::new(MemoryUserProvider::from_users([(
            User::new(42, "x@y.z", "X"),
            "pw",
        )])) as Arc<dyn UserProvider>;
        let store = Arc::new(MemoryTokenStore::new()) as Arc<dyn TokenStore>;
        let auth = Auth::with_all(
            users,
            store.clone(),
            Arc::new(LoginThrottler::default()),
            "test-secret-key-32bytes-long-for-testing-purposes",
        );

        let (token, user) = auth
            .attempt(&Credentials {
                email: "x@y.z".into(),
                password: "pw".into(),
            })
            .await
            .unwrap();
        assert_eq!(user.id, 42);
        assert_eq!(store.subject(&token).await.unwrap().as_deref(), Some("42"));

        let loaded = auth.user_from_token(&token).await.unwrap().unwrap();
        assert_eq!(loaded.email, "x@y.z");

        auth.logout(&token).await.unwrap();
        assert!(auth.user_from_token(&token).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn memory_token_ttl_expires() {
        let users = Arc::new(MemoryUserProvider::from_users([(
            User::new(7, "t@t.t", "T"),
            "pw",
        )])) as Arc<dyn UserProvider>;
        let store = Arc::new(MemoryTokenStore::with_ttl(
            std::time::Duration::from_millis(30),
        )) as Arc<dyn TokenStore>;
        let auth = Auth::with_all(
            users,
            store,
            Arc::new(LoginThrottler::default()),
            "test-secret-key-32bytes-long-for-testing-purposes",
        );

        let (token, _) = auth
            .attempt(&Credentials {
                email: "t@t.t".into(),
                password: "pw".into(),
            })
            .await
            .unwrap();
        assert!(auth.user_from_token(&token).await.unwrap().is_some());
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(auth.user_from_token(&token).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn inactive_account_login_rejected() {
        let mut user = User::new(10, "banned@example.com", "Banned");
        user.is_active = false;

        let auth = Auth::memory(MemoryUserProvider::from_users([(user, "secret")]));
        let res = auth
            .attempt(&Credentials {
                email: "banned@example.com".into(),
                password: "secret".into(),
            })
            .await;

        assert!(matches!(res, Err(SyathirError::Forbidden)));
    }

    #[tokio::test]
    async fn logout_all_sessions_revoked() {
        let user = User::new(99, "multi@example.com", "Multi");
        let auth = Auth::memory(MemoryUserProvider::from_users([(user.clone(), "pass")]));

        let (t1, _) = auth
            .attempt(&Credentials {
                email: "multi@example.com".into(),
                password: "pass".into(),
            })
            .await
            .unwrap();
        let (t2, _) = auth
            .attempt(&Credentials {
                email: "multi@example.com".into(),
                password: "pass".into(),
            })
            .await
            .unwrap();

        assert!(auth.user_from_token(&t1).await.unwrap().is_some());
        assert!(auth.user_from_token(&t2).await.unwrap().is_some());

        let count = auth.logout_all(&user).await.unwrap();
        assert_eq!(count, 2);

        assert!(auth.user_from_token(&t1).await.unwrap().is_none());
        assert!(auth.user_from_token(&t2).await.unwrap().is_none());
    }

    #[test]
    fn test_validate_app_key_scenarios() {
        let res_prod = validate_app_key(
            "base64:dev_secret_key_change_in_production_32bytes_minimum",
            true,
        );
        assert!(res_prod.is_err());
        assert!(res_prod
            .unwrap_err()
            .to_string()
            .contains("CRITICAL SECURITY MISCONFIGURATION"));

        let res_local = validate_app_key(
            "base64:dev_secret_key_change_in_production_32bytes_minimum",
            false,
        );
        assert!(res_local.is_ok());

        let res_short = validate_app_key("short_secret", false);
        assert!(res_short.is_err());
        assert!(res_short
            .unwrap_err()
            .to_string()
            .contains("at least 32 bytes"));

        let res_valid = validate_app_key(
            "super_secure_randomly_generated_production_secret_key_2026",
            true,
        );
        assert!(res_valid.is_ok());
    }

    #[test]
    fn test_gate_and_authorizable_rbac() {
        let gate = Gate::new();

        gate.before(Arc::new(|user, _ability| {
            if let Some(u) = user {
                if u.has_role("superadmin") {
                    return Some(true);
                }
            }
            None
        }));

        gate.define(
            "posts.edit",
            Arc::new(|user| {
                user.map(|u| u.has_permission("posts.edit"))
                    .unwrap_or(false)
            }),
        );

        let normal_user = User::new(1, "normal@app.com", "Normal")
            .with_role("editor")
            .with_permission("posts.edit");

        let guest_user = User::new(2, "guest@app.com", "Guest");

        let super_admin = User::new(999, "root@app.com", "Root").with_role("superadmin");

        assert!(normal_user.can(&gate, "posts.edit"));
        assert!(!guest_user.can(&gate, "posts.edit"));
        assert!(super_admin.can(&gate, "posts.edit"));
        assert!(super_admin.can(&gate, "billing.nuclear_wipe"));

        assert!(normal_user.has_role("editor"));
        assert!(normal_user.has_any_role(&["admin", "editor"]));
        assert!(!normal_user.has_all_roles(&["admin", "editor"]));
        assert!(normal_user.has_permission("posts.edit"));

        assert!(gate.authorize("posts.edit", Some(&normal_user)).is_ok());
        assert!(gate.authorize("posts.edit", Some(&guest_user)).is_err());
    }

    #[tokio::test]
    async fn deactivated_user_token_rejected_and_revoked() {
        let provider = MemoryUserProvider::new();
        let active_user = User::new(55, "user55@example.com", "User 55");
        provider.insert(active_user.clone(), "password123").await;

        let store = Arc::new(MemoryTokenStore::new());
        let auth = Auth::with_all(
            Arc::new(provider.clone()),
            store.clone(),
            Arc::new(LoginThrottler::default()),
            "test-secret-key-32bytes-long-for-testing-purposes",
        );

        let (token, _) = auth
            .attempt(&Credentials {
                email: "user55@example.com".into(),
                password: "password123".into(),
            })
            .await
            .unwrap();
        assert!(auth.user_from_token(&token).await.unwrap().is_some());

        provider
            .insert(active_user.with_active(false), "password123")
            .await;

        assert!(auth.user_from_token(&token).await.unwrap().is_none());

        assert!(store.subject(&token).await.unwrap().is_none());
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn try_database_and_try_from_database_fail_without_panicking_in_prod_like_env() {
        let db = Arc::new(syathir_orm::Db::memory().await.unwrap().conn);
        let users = Arc::new(MemoryUserProvider::new()) as Arc<dyn UserProvider>;

        let (res_db, res_from_db) = {
            let _lock = crate::test_env::LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _g_env = crate::test_env::EnvGuard::set("APP_ENV", "staging");
            let _g_app_key = crate::test_env::EnvGuard::remove("APP_KEY");
            let _g_auth_secret = crate::test_env::EnvGuard::remove("AUTH_SECRET");
            (
                Auth::try_database(db.clone(), users),
                Auth::try_from_database(db),
            )
        };

        assert!(res_db.is_err());
        assert!(res_from_db.is_err());
    }
}
