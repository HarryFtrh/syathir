use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use syathir::auth::totp::{MemoryTotpStore, Totp, TotpStore};
use syathir::auth::{
    auth_router, bearer_auth, Auth, LoginThrottler, MemoryTokenStore, MemoryUserProvider,
    RefreshTokenStore, ThrottleConfig, TokenStore,
};
use syathir::cache::{CacheDriver, DatabaseDriver as DatabaseCacheDriver};
use syathir::event::DatabaseOutbox;
use syathir::http::axum::body::Body;
use syathir::http::axum::http::{Request, StatusCode};
use syathir::http::csrf_middleware;
use syathir::limiter::{DatabaseLimiter, LimiterDriver};
use syathir::orm::{Db, Record as RecordTrait, SqlExt};
use syathir::workflow::{
    DatabaseWorkflowStore, WorkflowOutcome, WorkflowRunner, WorkflowState, WorkflowStore,
};
use syathir::{App, AppBootExt, Record};
use tower::ServiceExt;

#[derive(Debug, Clone, Record)]
#[table("tenant_orders")]
struct TenantOrder {
    #[pk]
    id: i64,
    #[scope("tenant")]
    tenant_id: i64,
    code: String,
    amount: i64,
}

#[tokio::test]
async fn multi_tenant_concurrent_crud_isolation() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE tenant_orders (id INTEGER PRIMARY KEY, tenant_id INTEGER NOT NULL, code TEXT NOT NULL, amount INTEGER NOT NULL)",
        (),
    )
    .await
    .unwrap();

    let t1 = db.scoped(&[("tenant", "1")]).unwrap();
    let t2 = db.scoped(&[("tenant", "2")]).unwrap();

    for i in 1..=5 {
        let mut o = TenantOrder {
            id: i,
            tenant_id: 1,
            code: format!("T1-{i}"),
            amount: i * 100,
        };
        o.save(&t1).await.unwrap();
    }

    let mut tasks = Vec::new();
    for i in 1..=5 {
        let t2_c = t2.clone();
        tasks.push(tokio::spawn(async move {
            let mut hijack = TenantOrder {
                id: i,
                tenant_id: 2,
                code: format!("HIJACK-{i}"),
                amount: 9999,
            };
            let res = hijack.save(&t2_c).await;
            assert!(res.is_err(), "tenant 2 must not hijack tenant 1 PK {i}");
        }));

        let t2_ok = t2.clone();
        tasks.push(tokio::spawn(async move {
            let mut own = TenantOrder {
                id: 100 + i,
                tenant_id: 2,
                code: format!("T2-{i}"),
                amount: i * 50,
            };
            own.save(&t2_ok).await.unwrap();
        }));
    }

    for task in tasks {
        task.await.unwrap();
    }

    let t1_rows = TenantOrder::all(&t1).await.unwrap();
    let t2_rows = TenantOrder::all(&t2).await.unwrap();
    assert_eq!(t1_rows.len(), 5);
    assert_eq!(t2_rows.len(), 5);
    assert!(t1_rows
        .iter()
        .all(|r| r.tenant_id == 1 && r.code.starts_with("T1-")));
    assert!(t2_rows
        .iter()
        .all(|r| r.tenant_id == 2 && r.code.starts_with("T2-")));
}

#[tokio::test]
async fn full_auth_2fa_change_password_and_refresh_reuse_attack_lifecycle() {
    let users = Arc::new(MemoryUserProvider::new());
    let tokens = Arc::new(MemoryTokenStore::new());
    let throttler = Arc::new(LoginThrottler::new(ThrottleConfig {
        max_attempts: 3,
        window: Duration::from_secs(60),
        lockout: Duration::from_secs(60),
    }));
    let auth = Auth::with_all(
        users,
        tokens.clone(),
        throttler,
        "complex-test-secret-key-at-least-32-chars",
    );
    let totp_store: Arc<dyn TotpStore> = Arc::new(MemoryTotpStore::new());
    let router = auth_router()
        .layer(syathir::http::axum::middleware::from_fn(bearer_auth))
        .layer(syathir::http::axum::Extension(auth))
        .layer(syathir::http::axum::Extension(totp_store.clone()));

    let reg = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/register")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "name": "Alice",
                        "email": "alice@complex.test",
                        "password": "Password123!"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg.status(), StatusCode::CREATED);
    let reg_json: serde_json::Value = serde_json::from_slice(
        &syathir::http::axum::body::to_bytes(reg.into_body(), 65536)
            .await
            .unwrap(),
    )
    .unwrap();
    let token1 = reg_json["token"].as_str().unwrap().to_string();

    let setup = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/2fa/setup")
                .header("authorization", format!("Bearer {token1}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(setup.status(), StatusCode::OK);
    let setup_json: serde_json::Value = serde_json::from_slice(
        &syathir::http::axum::body::to_bytes(setup.into_body(), 65536)
            .await
            .unwrap(),
    )
    .unwrap();
    let secret = setup_json["secret"].as_str().unwrap().to_string();
    let recovery_code = setup_json["recovery_codes"][0]
        .as_str()
        .unwrap()
        .to_string();
    let code = Totp::new(&secret).unwrap().generate_current_code().unwrap();

    let verify = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/2fa/verify")
                .header("authorization", format!("Bearer {token1}"))
                .header("content-type", "application/json")
                .body(Body::from(json!({ "code": code }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(verify.status(), StatusCode::OK);

    let login_no_2fa = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "email": "alice@complex.test", "password": "Password123!" })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_no_2fa.status(), StatusCode::FORBIDDEN);

    let login_replayed_totp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "email": "alice@complex.test",
                        "password": "Password123!",
                        "totp_code": code
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_replayed_totp.status(), StatusCode::UNAUTHORIZED);

    let login_with_recovery = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "email": "alice@complex.test",
                        "password": "Password123!",
                        "totp_code": recovery_code
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_with_recovery.status(), StatusCode::OK);

    let login_replayed_recovery = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "email": "alice@complex.test",
                        "password": "Password123!",
                        "totp_code": recovery_code
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_replayed_recovery.status(), StatusCode::UNAUTHORIZED);

    let chg = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/change-password")
                .header("authorization", format!("Bearer {token1}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "current_password": "Password123!",
                        "new_password": "NewPassword456!"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(chg.status(), StatusCode::OK);

    let old_me = router
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/me")
                .header("authorization", format!("Bearer {token1}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(old_me.status(), StatusCode::UNAUTHORIZED);

    let refresh_store = RefreshTokenStore::from_env();
    let pair1 = refresh_store
        .issue_pair(tokens.as_ref(), "1")
        .await
        .unwrap();
    let pair2 = refresh_store
        .rotate(tokens.as_ref(), &pair1.refresh_token)
        .await
        .unwrap();
    assert!(tokens.subject(&pair2.access_token).await.unwrap().is_some());

    let reuse = refresh_store
        .rotate(tokens.as_ref(), &pair1.refresh_token)
        .await;
    assert!(reuse.is_err(), "reused refresh token must fail");
    assert!(
        tokens.subject(&pair2.access_token).await.unwrap().is_none(),
        "refresh token reuse must revoke entire subject family"
    );
}

#[tokio::test]
async fn outbox_tx_atomicity_and_saga_compensation_with_concurrent_signal() {
    let db = Db::memory().await.unwrap();
    let outbox = DatabaseOutbox::from_db(&db).with_lease_ms(5_000);
    outbox.ensure_table().await.unwrap();

    let aborted_tx = db.begin().await.unwrap();
    outbox
        .record_in_tx(&aborted_tx, "order.aborted", &json!({ "id": 1 }))
        .await
        .unwrap();
    aborted_tx.rollback().await.unwrap();

    let committed_tx = db.begin().await.unwrap();
    outbox
        .record_in_tx(&committed_tx, "order.committed", &json!({ "id": 2 }))
        .await
        .unwrap();
    committed_tx.commit().await.unwrap();

    let seen_topics = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let topics_c = seen_topics.clone();
    let report = outbox
        .poll_and_dispatch(10, move |msg| {
            let topics = topics_c.clone();
            async move {
                topics.lock().await.push(msg.topic);
                Ok(())
            }
        })
        .await
        .unwrap();
    assert_eq!(report.dispatched, 1);
    assert_eq!(*seen_topics.lock().await, vec!["order.committed"]);

    let wf_store = DatabaseWorkflowStore::from_db(&db);
    wf_store.ensure_table().await.unwrap();
    let initial = WorkflowState::new("wf-concurrent-sig", "payout");
    wf_store.save(&initial).await.unwrap();

    let s1 = wf_store.clone();
    let s2 = wf_store.clone();
    let (sig_res, save_res) = tokio::join!(
        s1.deliver_signal("wf-concurrent-sig", "approved", json!({ "by": "cfo" })),
        s2.save(&initial),
    );
    assert!(sig_res.unwrap());
    save_res.unwrap();
    let after = wf_store.load("wf-concurrent-sig").await.unwrap().unwrap();
    assert_eq!(after.signals.get("approved"), Some(&json!({ "by": "cfo" })));

    let runner = WorkflowRunner::database(&db);
    let comp_order = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let c1 = comp_order.clone();
    let c2 = comp_order.clone();
    let res: syathir::Result<WorkflowOutcome<String>> = runner
        .run("wf-saga-lifo", "checkout", move |ctx| async move {
            ctx.step_with_compensation(
                "reserve_stock",
                || async { Ok("reserved".to_string()) },
                move || async move {
                    c1.lock().await.push("release_stock");
                    Ok(())
                },
            )
            .await?;
            ctx.step_with_compensation(
                "charge_card",
                || async { Ok("charged".to_string()) },
                move || async move {
                    c2.lock().await.push("refund_card");
                    Ok(())
                },
            )
            .await?;
            Err(syathir::SyathirError::Internal("carrier offline".into()))
        })
        .await;
    assert!(res.is_err());
    assert_eq!(
        *comp_order.lock().await,
        vec!["refund_card", "release_stock"]
    );
}

#[tokio::test]
async fn database_cache_increment_and_limiter_atomic_concurrency() {
    let db = Db::memory().await.unwrap();
    let cache = DatabaseCacheDriver::new(db.conn.clone());
    cache.ensure_table().await.unwrap();

    for _ in 0..5 {
        cache
            .increment("counter:seq", 2, Duration::from_secs(60))
            .await
            .unwrap();
    }
    assert_eq!(
        cache.get("counter:seq").await.unwrap().as_deref(),
        Some("10")
    );

    let limiter = Arc::new(DatabaseLimiter::new(db.conn.clone()));
    limiter.ensure_table().await.unwrap();
    let allowed_count = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::new();
    for _ in 0..16 {
        let lim = limiter.clone();
        let cnt = allowed_count.clone();
        handles.push(tokio::spawn(async move {
            if lim
                .hit("burst-key", 5, Duration::from_secs(60))
                .await
                .unwrap()
                .allowed
            {
                cnt.fetch_add(1, Ordering::SeqCst);
            }
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
    assert_eq!(
        allowed_count.load(Ordering::SeqCst),
        5,
        "transactional DatabaseLimiter must allow exactly 5 of 16 concurrent burst hits"
    );
}

#[tokio::test]
async fn full_http_security_pipeline_no_html_leak_and_boot_search_fail_fast() {
    let mut bad_cfg = syathir::core::config::AppConfig::default();
    bad_cfg.database.url = None;
    bad_cfg.search.driver = "invalid_search_driver".into();
    assert!(
        App::boot_with_config(bad_cfg).await.is_err(),
        "boot must fail fast on unsupported SEARCH_DRIVER"
    );

    let router = App::new()
        .post("/api/orders", || async { "created" })
        .layer(syathir::http::axum::middleware::from_fn(csrf_middleware))
        .with_public_dir()
        .with_defaults()
        .into_router();

    let not_found = router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/missing")
                .header("accept", "text/html")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(not_found.status(), StatusCode::NOT_FOUND);
    let nf_body = String::from_utf8_lossy(
        &syathir::http::axum::body::to_bytes(not_found.into_body(), 65536)
            .await
            .unwrap(),
    )
    .to_string();
    assert!(!nf_body.contains("<html"));

    let bad_origin = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/orders")
                .header("host", "erp.local")
                .header("origin", "https://phish.local")
                .header("cookie", "_syathir_csrf=abc")
                .header("x-csrf-token", "abc")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);
}
