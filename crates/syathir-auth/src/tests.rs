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
        hash_password("secret").unwrap(),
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
        hash_password("pw").unwrap(),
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
        hash_password("pw").unwrap(),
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

    let auth = Auth::memory(MemoryUserProvider::from_users([(
        user,
        hash_password("secret").unwrap(),
    )]));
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
    let auth = Auth::memory(MemoryUserProvider::from_users([(
        user.clone(),
        hash_password("pass").unwrap(),
    )]));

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
        Arc::new(|user| user.is_some_and(|u| u.has_permission("posts.edit"))),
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
    let pw_hash = hash_password("password123").unwrap();
    provider.insert(active_user.clone(), pw_hash.clone()).await;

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
        .insert(active_user.with_active(false), pw_hash)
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
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
