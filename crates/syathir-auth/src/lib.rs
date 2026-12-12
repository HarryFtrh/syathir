#![forbid(unsafe_code)]

pub mod enterprise;
pub mod extract;
pub mod gate;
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
pub mod user;

pub use enterprise::{
    generate_email_verification_token, generate_magic_link_token, verify_email_verification_token,
    verify_magic_link_token, DeviceSession, ImpersonationAuditEvent, ImpersonationContext,
    SessionRegistry,
};
pub use gate::{Ability, AccessPolicy, Authorizer, BeforeHook, Gate, Guard, GuestGuard, Policy};
pub use user::{Authorizable, User};

pub use extract::{
    bearer_auth, require_active_user, require_auth, require_permission, require_verified_email,
    AuthUser, Authorized, CurrentUser, MaybeUser, PermissionSpec, PolicyRule, RequirePermission,
    RequireRole, RoleSpec,
};
pub use syathir_core::IsolationScopes;
pub use hasher::{hash_password, verify_password, Argon2Hasher, Hasher};
pub use jwks::{JwksKey, JwksSet};
pub use passkey::{
    verify_webauthn_assertion, AllowedCredential, AuthenticatorSelection, CredParam,
    PasskeyAuthenticationChallenge, PasskeyRegistrationChallenge, PasskeyUser, RelyingParty,
    StoredPasskeyCredential,
};
pub use provider::{Credentials, MemoryUserProvider, UserProvider, UserRecord};
pub use rbac::{AbacContext, AbacRule, CaslRule, RbacPolicy, RbacRegistry, RbacRouteRule};
#[cfg(feature = "database")]
pub use rbac::{DatabaseRbacStore, EffectivePermissions};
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
    build_clear_session_cookie, build_clear_session_hint_cookie, build_session_cookie,
    build_session_hint_cookie, extract_session_token, SESSION_COOKIE_NAME,
};
pub use oauth::{SocialProvider, SocialUser, OAuth};
pub use throttle::{LoginThrottler, ThrottleConfig};
pub use token::{MemoryTokenStore, RefreshTokenStore, TokenPair, TokenStore};
#[cfg(feature = "redis")]
pub use token::RedisTokenStore;
#[cfg(feature = "database")]
pub use token::{DatabaseTokenStore, DEFAULT_TOKEN_TABLE};
pub use totp::{
    RecoveryCodeSet, Totp, DEFAULT_TOTP_DIGITS, DEFAULT_TOTP_STEP_SECS,
    DEFAULT_TOTP_TOLERANCE_STEPS,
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

pub const DEFAULT_REMEMBER_ME_TTL: std::time::Duration =
    std::time::Duration::from_secs(syathir_core::config::DEFAULT_TOKEN_TTL_SECS);

pub const DEFAULT_SESSION_TTL: std::time::Duration =
    std::time::Duration::from_secs(syathir_core::config::DEFAULT_SESSION_TTL_SECS);

pub const DEFAULT_REMEMBER_ME_MAX_AGE_SECS: u64 = syathir_core::config::DEFAULT_TOKEN_TTL_SECS;

pub const DEFAULT_SESSION_MAX_AGE_SECS: u64 = syathir_core::config::DEFAULT_SESSION_TTL_SECS;

pub const DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS: u64 =
    syathir_core::config::DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS;

impl Auth {

    pub fn new(users: Arc<dyn UserProvider>) -> Result<Self> {
        Self::with_store(users, Arc::new(MemoryTokenStore::new()))
    }

    pub fn try_new(users: Arc<dyn UserProvider>) -> Result<Self> {
        Self::new(users)
    }

    pub fn with_store(users: Arc<dyn UserProvider>, tokens: Arc<dyn TokenStore>) -> Result<Self> {
        Self::try_with_store(users, tokens)
    }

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
    fn resolve_database_secret() -> String {
        let raw = std::env::var("APP_KEY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if syathir_core::is_production() {
            match raw {
                Some(ref key) => {
                    if let Err(e) = validate_app_key(key, true) {
                        panic!("Refusing to start Auth::database in production with weak APP_KEY: {e}");
                    }
                    key.clone()
                }
                None => {
                    panic!("Refusing to start Auth::database in production without APP_KEY configured");
                }
            }
        } else {
            raw.unwrap_or_else(crate::token::generate_secure_token)
        }
    }

    #[cfg(feature = "database")]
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
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::from_database(Arc::new(db.conn.clone()))
    }

    #[cfg(feature = "database")]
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

    pub async fn attempt(&self, creds: &Credentials) -> Result<(String, User)> {
        self.attempt_with_remember(creds, false).await
    }

    pub async fn attempt_with_remember(
        &self,
        creds: &Credentials,
        remember_me: bool,
    ) -> Result<(String, User)> {
        let email_key = creds.email.trim().to_lowercase();

        if let Err(retry_after) = self.throttler.check(&email_key).await {
            return Err(SyathirError::TooManyRequests(retry_after));
        }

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

        if !self.users.verify_password(&record, &creds.password).await? {
            self.throttler.record_failure(&email_key).await;
            return Err(SyathirError::Unauthorized);
        }

        if !record.user.is_active {
            self.throttler.record_failure(&email_key).await;
            return Err(SyathirError::Forbidden);
        }

        self.throttler.clear(&email_key).await;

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

    pub async fn logout_all(&self, user: &User) -> Result<usize> {
        self.tokens.revoke_all_for_subject(&user.subject()).await
    }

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

        let res_prod = validate_app_key(
            "base64:dev_secret_key_change_in_production_32bytes_minimum",
            true,
        );
        assert!(res_prod.is_err());
        assert!(res_prod.unwrap_err().to_string().contains("CRITICAL SECURITY MISCONFIGURATION"));

        let res_local = validate_app_key(
            "base64:dev_secret_key_change_in_production_32bytes_minimum",
            false,
        );
        assert!(res_local.is_ok());

        let res_short = validate_app_key("short_secret", false);
        assert!(res_short.is_err());
        assert!(res_short.unwrap_err().to_string().contains("at least 32 bytes"));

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
}
