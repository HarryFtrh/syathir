//! Auth — bearer login, extractors, Gate/Policy (familiar web-app conventions).

#![forbid(unsafe_code)]

mod extract;
pub mod hasher;
pub mod routes;
mod provider;
mod token;

pub use extract::{bearer_auth, AuthUser, CurrentUser, MaybeUser};
pub use hasher::{hash_password, verify_password, Argon2Hasher, Hasher};
pub use routes::router as auth_router;
pub use provider::{Credentials, MemoryUserProvider, UserProvider, UserRecord};
pub use token::{MemoryTokenStore, TokenStore};

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

/// Default authenticatable principal for API apps.
///
/// Apps map this from their own models; the token layer only stores [`User::id`]
/// as a subject string via [`TokenStore`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct User {
    pub id: i64,
    pub email: String,
    pub name: String,
}

impl User {
    /// Stable token subject (`id` as decimal string).
    pub fn subject(&self) -> String {
        self.id.to_string()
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

#[derive(Clone, Default)]
pub struct Gate {
    abilities: Arc<RwLock<HashMap<String, Ability>>>,
}

impl Gate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn define(&self, ability: impl Into<String>, check: Ability) {
        self.abilities
            .write()
            .expect("gate lock")
            .insert(ability.into(), check);
    }

    pub fn allows(&self, ability: &str, user: Option<&User>) -> bool {
        self.abilities
            .read()
            .expect("gate lock")
            .get(ability)
            .map(|f| f(user))
            .unwrap_or(false)
    }

    pub fn denies(&self, ability: &str, user: Option<&User>) -> bool {
        !self.allows(ability, user)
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

/// Auth manager — `attempt` / `login` / `logout` / resolve bearer token.
///
/// Holds a [`UserProvider`] (who can log in) and a [`TokenStore`] (where
/// opaque tokens live). Default store is in-memory; pass Redis/DB via
/// [`Auth::with_store`] for multi-instance deploys.
#[derive(Clone)]
pub struct Auth {
    users: Arc<dyn UserProvider>,
    tokens: Arc<dyn TokenStore>,
}

impl Auth {
    /// Users + in-memory token store (single process).
    pub fn new(users: Arc<dyn UserProvider>) -> Self {
        Self::with_store(users, Arc::new(MemoryTokenStore::new()))
    }

    /// Full control — swap token driver without changing login flow.
    pub fn with_store(users: Arc<dyn UserProvider>, tokens: Arc<dyn TokenStore>) -> Self {
        Self { users, tokens }
    }

    pub fn memory(users: MemoryUserProvider) -> Self {
        Self::new(Arc::new(users))
    }

    /// One local user — handy for scaffolds and demos.
    pub fn memory_user(
        email: impl Into<String>,
        name: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self::memory(MemoryUserProvider::from_users([(
            User {
                id: 1,
                email: email.into(),
                name: name.into(),
            },
            password,
        )]))
    }

    pub fn tokens(&self) -> &dyn TokenStore {
        self.tokens.as_ref()
    }

    pub fn users(&self) -> &dyn UserProvider {
        self.users.as_ref()
    }

    /// Validate credentials and issue an opaque bearer token.
    pub async fn attempt(&self, creds: &Credentials) -> Result<(String, User)> {
        let Some(record) = self.users.find_by_email(&creds.email).await? else {
            return Err(SyathirError::Unauthorized);
        };
        if !self.users.verify_password(&record, &creds.password).await? {
            return Err(SyathirError::Unauthorized);
        }
        let user = record.user;
        let token = self.tokens.issue(&user.subject()).await?;
        Ok((token, user))
    }

    pub async fn logout(&self, token: &str) -> Result<()> {
        self.tokens.revoke(token).await
    }

    /// Resolve token → subject → user via [`UserProvider`].
    pub async fn user_from_token(&self, token: &str) -> Result<Option<User>> {
        let Some(subject) = self.tokens.subject(token).await? else {
            return Ok(None);
        };
        let id: i64 = subject
            .parse()
            .map_err(|_| SyathirError::Unauthorized)?;
        self.users.find_by_id(id).await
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
            User {
                id: 1,
                email: "a@b.c".into(),
                name: "Ada".into(),
            },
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
            User {
                id: 42,
                email: "x@y.z".into(),
                name: "X".into(),
            },
            "pw",
        )])) as Arc<dyn UserProvider>;
        let store = Arc::new(MemoryTokenStore::new()) as Arc<dyn TokenStore>;
        let auth = Auth::with_store(users, store.clone());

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
            User {
                id: 7,
                email: "t@t.t".into(),
                name: "T".into(),
            },
            "pw",
        )])) as Arc<dyn UserProvider>;
        let store = Arc::new(MemoryTokenStore::with_ttl(std::time::Duration::from_millis(30)))
            as Arc<dyn TokenStore>;
        let auth = Auth::with_store(users, store);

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
}
