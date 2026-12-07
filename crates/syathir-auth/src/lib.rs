//! Auth — bearer and cookie sessions, extractors, Gate/Policy (familiar web-app conventions).

#![forbid(unsafe_code)]

pub mod extract;
pub mod hasher;
pub mod jwks;
pub mod passkey;
pub mod provider;
pub mod rbac;
pub mod reset;
pub mod routes;
pub mod session;
pub mod oauth;
pub mod throttle;
pub mod token;
pub mod totp;

pub use extract::{
    bearer_auth, require_active_user, require_auth, require_verified_email, AuthUser, CurrentUser,
    MaybeUser, PermissionSpec, RequirePermission, RequireRole, RoleSpec,
};
pub use syathir_core::IsolationScopes;
pub use hasher::{hash_password, verify_password, Argon2Hasher, Hasher};
pub use jwks::{JwksKey, JwksSet};
pub use passkey::{
    AllowedCredential, AuthenticatorSelection, CredParam, PasskeyAuthenticationChallenge,
    PasskeyRegistrationChallenge, PasskeyUser, RelyingParty, StoredPasskeyCredential,
};
pub use provider::{Credentials, MemoryUserProvider, UserProvider, UserRecord};
pub use rbac::RbacPolicy;
#[cfg(feature = "database")]
pub use provider::{DatabaseUserProvider, DEFAULT_USER_TABLE};
pub use reset::{
    extract_token_email, generate_reset_token, generate_reset_token_bound, verify_reset_token,
    verify_reset_token_bound,
};
pub use routes::{
    jwks_handler, oauth_metadata, router as auth_router, OAuthMetadata, ERR_CODE_ACCOUNT_SUSPENDED,
    ERR_CODE_HASHING_FAILED, ERR_CODE_INTERNAL_ERROR, ERR_CODE_INVALID_CREDENTIALS,
    ERR_CODE_INVALID_RESET_TOKEN, ERR_CODE_PASSWORD_UPDATE_FAILED,
    ERR_CODE_SESSION_REVOCATION_FAILED, ERR_CODE_TOO_MANY_REQUESTS,
};
pub use session::{
    build_clear_session_cookie, build_session_cookie, extract_session_token, SESSION_COOKIE_NAME,
};
pub use oauth::{SocialProvider, SocialUser, OAuth};
pub use throttle::{LoginThrottler, ThrottleConfig};
pub use token::{MemoryTokenStore, TokenStore};
#[cfg(feature = "database")]
pub use token::{DatabaseTokenStore, DEFAULT_TOKEN_TABLE};
pub use totp::{Totp, DEFAULT_TOTP_DIGITS, DEFAULT_TOTP_STEP_SECS, DEFAULT_TOTP_TOLERANCE_STEPS};

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

fn default_role() -> String {
    String::new()
}

fn default_true() -> bool {
    true
}

/// Authenticatable principal for Syathir applications.
///
/// Apps map this from their own database models; the token layer stores [`User::id`]
/// as a subject string via [`TokenStore`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct User {
    pub id: i64,
    pub email: String,
    pub name: String,
    #[serde(default = "default_role")]
    pub role: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default = "default_true")]
    pub is_active: bool,
    #[serde(default)]
    pub email_verified_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    pub scopes: HashMap<String, String>,
}

impl Default for User {
    fn default() -> Self {
        Self::new(0, "", "")
    }
}

impl User {
    /// Create a new user with empty default role (`role = ""`, `is_active = true`).
    pub fn new(id: i64, email: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id,
            email: email.into(),
            name: name.into(),
            role: default_role(),
            roles: Vec::new(),
            permissions: Vec::new(),
            is_active: true,
            email_verified_at: None,
            scopes: HashMap::new(),
        }
    }

    pub fn with_scope(
        mut self,
        scope_name: impl Into<String>,
        scope_id: impl Into<String>,
    ) -> Self {
        self.scopes.insert(scope_name.into(), scope_id.into());
        self
    }

    pub fn with_role(mut self, role: impl Into<String>) -> Self {
        let r = role.into();
        self.role = r.clone();
        if !self.roles.contains(&r) {
            self.roles.push(r);
        }
        self
    }

    pub fn with_roles(mut self, roles: Vec<String>) -> Self {
        for r in roles {
            if !self.roles.contains(&r) {
                self.roles.push(r);
            }
        }
        self
    }

    pub fn with_permission(mut self, permission: impl Into<String>) -> Self {
        let p = permission.into();
        if !self.permissions.contains(&p) {
            self.permissions.push(p);
        }
        self
    }

    pub fn with_permissions(mut self, permissions: Vec<String>) -> Self {
        for p in permissions {
            if !self.permissions.contains(&p) {
                self.permissions.push(p);
            }
        }
        self
    }

    pub fn with_active(mut self, is_active: bool) -> Self {
        self.is_active = is_active;
        self
    }

    pub fn with_verified(mut self, verified_at: Option<chrono::DateTime<chrono::Utc>>) -> Self {
        self.email_verified_at = verified_at;
        self
    }

    /// Stable token subject (`id` as decimal string).
    pub fn subject(&self) -> String {
        self.id.to_string()
    }
}

/// Trait providing role-based and ability-based authorization checks.
pub trait Authorizable {
    fn can(&self, gate: &Gate, ability: &str) -> bool;
    fn cannot(&self, gate: &Gate, ability: &str) -> bool {
        !self.can(gate, ability)
    }
    fn has_role(&self, role: &str) -> bool;
    fn has_any_role(&self, roles: &[&str]) -> bool;
    fn has_all_roles(&self, roles: &[&str]) -> bool;
    fn has_permission(&self, permission: &str) -> bool;
}

impl Authorizable for User {
    fn can(&self, gate: &Gate, ability: &str) -> bool {
        gate.allows(ability, Some(self))
    }

    fn has_role(&self, role: &str) -> bool {
        self.role == role || self.roles.iter().any(|r| r == role)
    }

    fn has_any_role(&self, roles: &[&str]) -> bool {
        roles.iter().any(|r| self.has_role(r))
    }

    fn has_all_roles(&self, roles: &[&str]) -> bool {
        roles.iter().all(|r| self.has_role(r))
    }

    fn has_permission(&self, permission: &str) -> bool {
        self.permissions.iter().any(|p| p == permission)
    }
}

#[async_trait]
pub trait Guard: Send + Sync {
    async fn user(&self) -> Result<Option<User>>;
    async fn check(&self) -> Result<bool> {
        Ok(self.user().await?.is_some())
    }
}

/// Null guard — always guest.
pub struct GuestGuard;

#[async_trait]
impl Guard for GuestGuard {
    async fn user(&self) -> Result<Option<User>> {
        Ok(None)
    }
}

/// Ability check — `define` / `allows`.
pub type Ability = Arc<dyn Fn(Option<&User>) -> bool + Send + Sync>;
/// Before check hook (e.g. Superadmin bypass).
pub type BeforeHook = Arc<dyn Fn(Option<&User>, &str) -> Option<bool> + Send + Sync>;

#[derive(Clone, Default)]
pub struct Gate {
    abilities: Arc<RwLock<HashMap<String, Ability>>>,
    before_hook: Arc<RwLock<Option<BeforeHook>>>,
}

/// Syathir-native alias for [`Gate`].
pub type Authorizer = Gate;

impl Gate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a global before-hook (e.g., granting full access to superadmins).
    pub fn before(&self, hook: BeforeHook) {
        *self.before_hook.write().unwrap_or_else(|e| e.into_inner()) = Some(hook);
    }

    pub fn define(&self, ability: impl Into<String>, check: Ability) {
        self.abilities
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(ability.into(), check);
    }

    pub fn allows(&self, ability: &str, user: Option<&User>) -> bool {
        if let Some(ref hook) = *self.before_hook.read().unwrap_or_else(|e| e.into_inner()) {
            if let Some(granted) = hook(user, ability) {
                return granted;
            }
        }

        self.abilities
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(ability)
            .map(|f| f(user))
            .unwrap_or(false)
    }

    pub fn denies(&self, ability: &str, user: Option<&User>) -> bool {
        !self.allows(ability, user)
    }

    pub fn authorize(&self, ability: &str, user: Option<&User>) -> Result<()> {
        if self.allows(ability, user) {
            Ok(())
        } else {
            Err(SyathirError::Unauthorized)
        }
    }
}

/// Resource policy — per-resource authorization.
#[async_trait]
pub trait Policy<T: Send + Sync>: Send + Sync {
    async fn view_any(&self, user: Option<&User>) -> bool {
        let _ = user;
        false
    }

    async fn view(&self, user: Option<&User>, resource: &T) -> bool {
        let _ = (user, resource);
        false
    }

    async fn create(&self, user: Option<&User>) -> bool {
        let _ = user;
        false
    }

    async fn update(&self, user: Option<&User>, resource: &T) -> bool {
        let _ = (user, resource);
        false
    }

    async fn delete(&self, user: Option<&User>, resource: &T) -> bool {
        let _ = (user, resource);
        false
    }
}

/// Syathir-native alias for [`Policy`].
pub use Policy as AccessPolicy;

/// Handler for dispatching password reset instructions (e.g. sending emails or notifications).
#[async_trait]
pub trait PasswordResetSender: Send + Sync {
    /// Send password reset instructions containing `token` to `email`.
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

/// Auth manager — `attempt` / `login` / `logout` / resolve token / session throttling.
///
/// Holds a [`UserProvider`] (who can log in), a [`TokenStore`] (where
/// hashed tokens live), and a [`LoginThrottler`] (brute force protection).
#[derive(Clone)]
pub struct Auth {
    users: Arc<dyn UserProvider>,
    tokens: Arc<dyn TokenStore>,
    throttler: Arc<LoginThrottler>,
    secret: String,
    cookie_name: String,
    config: syathir_core::config::AuthConfig,
    password_reset_sender: Option<Arc<dyn PasswordResetSender>>,
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Auth")
            .field("cookie_name", &self.cookie_name)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

/// Validate that APP_KEY meets length and entropy criteria.
/// Rejects known development placeholders in production.
pub fn validate_app_key(secret: &str, is_prod: bool) -> Result<()> {
    let trimmed = secret.trim();
    if is_prod {
        let lower = trimmed.to_ascii_lowercase();
        // Known insecure placeholder patterns — reject all in production
        let banned = [
            "dev_secret_key_change_in_production",
            "placeholder",
            "example",
            "changethis",
            "yoursecrethere",
            "base64:dev_",
        ];
        if banned.iter().any(|b| lower.contains(b))
            || matches!(lower.as_str(), "secret" | "changeme" | "password" | "test" | "default")
        {
            return Err(SyathirError::Config(
                "CRITICAL SECURITY MISCONFIGURATION: APP_KEY contains a development template placeholder in production! Run `openssl rand -base64 32` to generate a secure key.".into(),
            ));
        }
    }
    if trimmed.len() < 32 {
        let level = if is_prod { "production" } else { "development" };
        return Err(SyathirError::Config(format!(
            "APP_KEY must be at least 32 bytes for {level} (recommended: `openssl rand -base64 32`)"
        )));
    }
    Ok(())
}

/// 30-day remember-me TTL as a Duration (aligns with `syathir_core::config::DEFAULT_TOKEN_TTL_SECS`).
pub const DEFAULT_REMEMBER_ME_TTL: std::time::Duration =
    std::time::Duration::from_secs(syathir_core::config::DEFAULT_TOKEN_TTL_SECS);
/// Standard 24-hour session TTL as a Duration (aligns with `syathir_core::config::DEFAULT_SESSION_TTL_SECS`).
pub const DEFAULT_SESSION_TTL: std::time::Duration =
    std::time::Duration::from_secs(syathir_core::config::DEFAULT_SESSION_TTL_SECS);
/// 30-day remember-me max-age in seconds for cookie `Max-Age` header.
pub const DEFAULT_REMEMBER_ME_MAX_AGE_SECS: u64 = syathir_core::config::DEFAULT_TOKEN_TTL_SECS;
/// 24-hour session max-age in seconds for cookie `Max-Age` header.
pub const DEFAULT_SESSION_MAX_AGE_SECS: u64 = syathir_core::config::DEFAULT_SESSION_TTL_SECS;
/// 1-hour password reset token TTL in seconds (aligns with `syathir_core::config::DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS`).
pub const DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS: u64 =
    syathir_core::config::DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS;

impl Auth {
    /// Users + in-memory token store (single process).
    ///
    /// Returns `Err` if `APP_KEY` is not configured or fails validation.
    pub fn new(users: Arc<dyn UserProvider>) -> Result<Self> {
        Self::with_store(users, Arc::new(MemoryTokenStore::new()))
    }

    /// Try to construct Auth with in-memory token store (alias for [`Auth::new`]).
    pub fn try_new(users: Arc<dyn UserProvider>) -> Result<Self> {
        Self::new(users)
    }

    /// Full control — swap token driver without changing login flow.
    ///
    /// Returns `Err` if `APP_KEY` is not configured or fails validation.
    pub fn with_store(users: Arc<dyn UserProvider>, tokens: Arc<dyn TokenStore>) -> Result<Self> {
        Self::try_with_store(users, tokens)
    }

    /// Attempt to build Auth with explicit environment secret checks.
    /// Fails fast if APP_KEY is missing or insecure.
    pub fn try_with_store(
        users: Arc<dyn UserProvider>,
        tokens: Arc<dyn TokenStore>,
    ) -> Result<Self> {
        let secret = match std::env::var("APP_KEY") {
            Ok(k) if !k.trim().is_empty() => {
                validate_app_key(&k, syathir_core::is_production())?;
                k.trim().to_string()
            }
            _ => {
                return Err(SyathirError::Config(
                    "APP_KEY tidak dikonfigurasi. Pastikan APP_KEY diset minimal 32 byte di environment.".into(),
                ));
            }
        };
        let config = syathir_core::config::AuthConfig::default();
        let cookie_name = config.cookie_name.clone();
        Ok(Self {
            users,
            tokens,
            throttler: Arc::new(LoginThrottler::default()),
            secret,
            cookie_name,
            config,
            password_reset_sender: None,
        })
    }

    /// Create auth instance with custom throttler and HMAC secret.
    pub fn with_all(
        users: Arc<dyn UserProvider>,
        tokens: Arc<dyn TokenStore>,
        throttler: Arc<LoginThrottler>,
        secret: impl Into<String>,
    ) -> Self {
        let config = syathir_core::config::AuthConfig::default();
        let cookie_name = config.cookie_name.clone();
        Self {
            users,
            tokens,
            throttler,
            secret: secret.into(),
            cookie_name,
            config,
            password_reset_sender: None,
        }
    }

    /// Register a custom password reset dispatcher (e.g., mailer or notification sender).
    pub fn with_password_reset_sender(mut self, sender: Arc<dyn PasswordResetSender>) -> Self {
        self.password_reset_sender = Some(sender);
        self
    }

    /// Access the registered password reset dispatcher, if configured.
    pub fn password_reset_sender(&self) -> Option<&Arc<dyn PasswordResetSender>> {
        self.password_reset_sender.as_ref()
    }

    /// Access typed authentication configuration.
    pub fn config(&self) -> &syathir_core::config::AuthConfig {
        &self.config
    }

    /// Attach custom typed authentication configuration.
    pub fn with_config(mut self, config: syathir_core::config::AuthConfig) -> Self {
        self.cookie_name = config.cookie_name.clone();
        self.config = config;
        self
    }

    /// Set custom session cookie name (default: `_syathir_session`).
    pub fn with_cookie_name(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.config.cookie_name = name.clone();
        self.cookie_name = name;
        self
    }

    /// Name of the session cookie for this auth instance.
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

    /// One local user — handy for scaffolds and demos.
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
    /// Resolve the HMAC signing secret from `APP_KEY` when configured, falling back to an
    /// ephemeral CSPRNG secret so multi-instance / restart persistence works automatically when
    /// `APP_KEY` is set.
    fn resolve_database_secret() -> String {
        std::env::var("APP_KEY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(crate::token::generate_secure_token)
    }

    #[cfg(feature = "database")]
    /// Create an auth service backed by a relational database token store with a custom [`UserProvider`].
    pub fn database(
        db: Arc<syathir_orm::DatabaseConnection>,
        users: Arc<dyn UserProvider>,
    ) -> Self {
        Self::with_all(
            users,
            Arc::new(DatabaseTokenStore::new(db)),
            Arc::new(LoginThrottler::default()),
            Self::resolve_database_secret(),
        )
    }

    #[cfg(feature = "database")]
    /// Create a full database-backed auth service using both [`DatabaseUserProvider`] and
    /// [`DatabaseTokenStore`].
    ///
    /// Persists users and hashed opaque tokens across restarts and shares sessions across
    /// multiple horizontally-scaled instances. Call [`Auth::from_database_ready`] if you also
    /// want the `users` and `auth_tokens` tables ensured automatically at startup.
    pub fn from_database(db: Arc<syathir_orm::DatabaseConnection>) -> Self {
        let users = Arc::new(DatabaseUserProvider::new((*db).clone()));
        let tokens = Arc::new(DatabaseTokenStore::new(db));
        Self::with_all(
            users,
            tokens,
            Arc::new(LoginThrottler::default()),
            Self::resolve_database_secret(),
        )
    }

    #[cfg(feature = "database")]
    /// Create a full database-backed auth service and ensure the `users` and `auth_tokens`
    /// tables exist in the database.
    pub async fn from_database_ready(db: Arc<syathir_orm::DatabaseConnection>) -> Result<Self> {
        let users = DatabaseUserProvider::new((*db).clone());
        users.ensure_table().await?;

        let tokens = DatabaseTokenStore::new(db);
        tokens.ensure_table().await?;

        Ok(Self::with_all(
            Arc::new(users),
            Arc::new(tokens),
            Arc::new(LoginThrottler::default()),
            Self::resolve_database_secret(),
        ))
    }

    #[cfg(feature = "database")]
    /// Ergonomic shorthand for [`Auth::from_database`] taking `&syathir_orm::Db` directly.
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::from_database(Arc::new(db.conn.clone()))
    }

    #[cfg(feature = "database")]
    /// Ergonomic shorthand for [`Auth::from_database_ready`] taking `&syathir_orm::Db` directly.
    pub async fn from_db_ready(db: &syathir_orm::Db) -> Result<Self> {
        Self::from_database_ready(Arc::new(db.conn.clone())).await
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

    pub fn with_throttler(mut self, throttler: Arc<LoginThrottler>) -> Self {
        self.throttler = throttler;
        self
    }

    /// Validate credentials and issue an opaque token with standard 24h expiration.
    pub async fn attempt(&self, creds: &Credentials) -> Result<(String, User)> {
        self.attempt_with_remember(creds, false).await
    }

    /// Validate credentials and issue an opaque token with optional remember-me (30-day) TTL.
    /// Checks and updates brute-force throttling counters.
    pub async fn attempt_with_remember(
        &self,
        creds: &Credentials,
        remember_me: bool,
    ) -> Result<(String, User)> {
        let email_key = creds.email.trim().to_lowercase();

        // 1. Check brute-force lockout
        if let Err(retry_after) = self.throttler.check(&email_key).await {
            return Err(SyathirError::TooManyRequests(retry_after));
        }

        // 2. Find user (mitigate user enumeration timing side-channels when user does not exist)
        let Some(record) = self.users.find_by_email(&email_key).await? else {
            static DUMMY_HASH: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
                crate::hasher::hash_password("syathir_dummy_timing_equalization_password")
                    .unwrap_or_else(|_| "syathir_dummy_fallback".to_string())
            });
            let dummy_record = UserRecord::new(User::default(), DUMMY_HASH.as_str());
            let _ = self.users.verify_password(&dummy_record, &creds.password).await;
            self.throttler.record_failure(&email_key).await;
            return Err(SyathirError::Unauthorized);
        };

        // 3. Verify password
        if !self.users.verify_password(&record, &creds.password).await? {
            self.throttler.record_failure(&email_key).await;
            return Err(SyathirError::Unauthorized);
        }

        // 4. Verify account is active
        if !record.user.is_active {
            self.throttler.record_failure(&email_key).await;
            return Err(SyathirError::Forbidden);
        }

        // 5. Clear throttle on success
        self.throttler.clear(&email_key).await;

        // 6. Issue token
        let user = record.user;
        let ttl = if remember_me {
            Some(std::time::Duration::from_secs(
                self.config.remember_me_max_age_secs,
            ))
        } else {
            Some(std::time::Duration::from_secs(
                self.config.session_max_age_secs,
            ))
        };

        let token = self.tokens.issue_with_ttl(&user.subject(), ttl).await?;
        Ok((token, user))
    }

    pub async fn logout(&self, token: &str) -> Result<()> {
        self.tokens.revoke(token).await
    }

    /// Revoke all active sessions for the given user (multi-device logout).
    pub async fn logout_all(&self, user: &User) -> Result<usize> {
        self.tokens.revoke_all_for_subject(&user.subject()).await
    }

    /// Resolve token → subject → user via [`UserProvider`].
    /// Automatically revokes the token and returns `Ok(None)` if the user account has been deactivated.
    pub async fn user_from_token(&self, token: &str) -> Result<Option<User>> {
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
        // 1. Placeholder rejected in production
        let res_prod = validate_app_key(
            "base64:dev_secret_key_change_in_production_32bytes_minimum",
            true,
        );
        assert!(res_prod.is_err());
        assert!(res_prod.unwrap_err().to_string().contains("CRITICAL SECURITY MISCONFIGURATION"));

        // 2. Placeholder allowed in local development
        let res_local = validate_app_key(
            "base64:dev_secret_key_change_in_production_32bytes_minimum",
            false,
        );
        assert!(res_local.is_ok());

        // 3. Short secret rejected anywhere
        let res_short = validate_app_key("short_secret", false);
        assert!(res_short.is_err());
        assert!(res_short.unwrap_err().to_string().contains("at least 32 bytes"));

        // 4. Strong key accepted in production
        let res_valid = validate_app_key(
            "super_secure_randomly_generated_production_secret_key_2026",
            true,
        );
        assert!(res_valid.is_ok());
    }

    #[test]
    fn test_gate_and_authorizable_rbac() {
        let gate = Gate::new();

        // 1. Superadmin before-hook bypass
        gate.before(Arc::new(|user, _ability| {
            if let Some(u) = user {
                if u.has_role("superadmin") {
                    return Some(true);
                }
            }
            None
        }));

        gate.define("posts.edit", Arc::new(|user| {
            user.map(|u| u.has_permission("posts.edit")).unwrap_or(false)
        }));

        let normal_user = User::new(1, "normal@app.com", "Normal")
            .with_role("editor")
            .with_permission("posts.edit");

        let guest_user = User::new(2, "guest@app.com", "Guest");

        let super_admin = User::new(999, "root@app.com", "Root")
            .with_role("superadmin");

        assert!(normal_user.can(&gate, "posts.edit"));
        assert!(!guest_user.can(&gate, "posts.edit"));
        assert!(super_admin.can(&gate, "posts.edit"));
        assert!(super_admin.can(&gate, "billing.nuclear_wipe")); // Bypassed by before hook!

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

        // Deactivate user after token was issued
        provider
            .insert(active_user.with_active(false), "password123")
            .await;

        assert!(auth.user_from_token(&token).await.unwrap().is_none());
        // Token must also be revoked in the underlying store
        assert!(store.subject(&token).await.unwrap().is_none());
    }
}


