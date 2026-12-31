use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use syathir::auth::{auth_router, Auth, AuthUser, RbacPolicy, User};
use syathir::http::axum::body::Body;
use syathir::http::axum::http::{Request, StatusCode};
use syathir::http::ws::{Message as WsMessage, WebSocketHub};
use syathir::http::{SseEvent, SseReplayBuffer};
use syathir::orm::chrono::{DateTime, NaiveDate, Utc};
use syathir::orm::{
    Db, Decimal, EncryptionKeyring, Record as RecordTrait, ReplicatedDb, SqlExt, Uuid,
};
use syathir::storage::{Driver, EncryptedDisk, MemoryDisk};
use syathir::workflow::{WorkflowOutcome, WorkflowRunner};
use syathir::{App, AppBootExt, OpenApiSchema, Record};
use tower::ServiceExt;

#[derive(Debug, Clone, Record)]
#[table("scoped_docs")]
struct ScopedDoc {
    #[pk]
    id: i64,
    #[scope("tenant")]
    tenant_id: i64,
    title: String,
}

#[tokio::test]
async fn orm_record_save_blocks_cross_tenant_pk_takeover() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE scoped_docs (id INTEGER PRIMARY KEY, tenant_id INTEGER NOT NULL, title TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();

    let t1 = db.scoped(&[("tenant", "1")]).unwrap();
    let t2 = db.scoped(&[("tenant", "2")]).unwrap();

    let mut doc1 = ScopedDoc {
        id: 1,
        tenant_id: 1,
        title: "Tenant 1 Secret".into(),
    };
    doc1.save(&t1).await.expect("tenant 1 save");

    let mut hijack = ScopedDoc {
        id: 1,
        tenant_id: 2,
        title: "Hijacked By Tenant 2".into(),
    };
    let err = hijack
        .save(&t2)
        .await
        .expect_err("cross-tenant PK save must fail");
    assert!(matches!(err, syathir::SyathirError::Forbidden));

    let still_t1 = ScopedDoc::find(&t1, 1)
        .await
        .unwrap()
        .expect("row must still belong to tenant 1");
    assert_eq!(still_t1.tenant_id, 1);
    assert_eq!(still_t1.title, "Tenant 1 Secret");
}

#[tokio::test]
async fn orm_record_update_blocks_cross_tenant_scope_mutation() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE scoped_docs (id INTEGER PRIMARY KEY, tenant_id INTEGER NOT NULL, title TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();

    let t1 = db.scoped(&[("tenant", "1")]).unwrap();
    let mut doc1 = ScopedDoc {
        id: 10,
        tenant_id: 1,
        title: "Original".into(),
    };
    doc1.save(&t1).await.unwrap();

    let mutated = ScopedDoc {
        id: 10,
        tenant_id: 2,
        title: "Moved".into(),
    };
    let res = mutated.update(&t1).await;
    assert!(
        res.is_err(),
        "updating scope column to another tenant must be rejected"
    );

    let after = ScopedDoc::find(&t1, 10)
        .await
        .unwrap()
        .expect("row stays in tenant 1");
    assert_eq!(after.tenant_id, 1);
    assert_eq!(after.title, "Original");
}

#[derive(Debug, Clone, Record)]
#[table("plain_docs")]
struct PlainDoc {
    #[pk]
    id: i64,
    title: String,
}

#[tokio::test]
async fn orm_replicated_db_supports_db_exec_for_record_and_query_builder() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE plain_docs (id INTEGER PRIMARY KEY, title TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();

    let replicated = ReplicatedDb::new(db, None);
    let mut doc = PlainDoc {
        id: 7,
        title: "Via ReplicatedDb".into(),
    };
    let saved = doc.save(&replicated).await.unwrap();
    assert_eq!(saved.id, 7);
    let found = PlainDoc::find(&replicated, 7)
        .await
        .unwrap()
        .expect("found via ReplicatedDb");
    assert_eq!(found.title, "Via ReplicatedDb");
}

#[test]
fn orm_encryption_keyring_detects_same_version_key_rotation() {
    let old_key = "old-enterprise-key-at-least-32-chars!!";
    let new_key = "new-enterprise-key-at-least-32-chars!!";

    let old_ring = EncryptionKeyring::new(old_key).unwrap();
    let ct_old = old_ring.encrypt("sensitive-pii").unwrap();
    assert!(ct_old.starts_with("enc:v2:"));

    let rotated_ring = EncryptionKeyring::new(new_key)
        .unwrap()
        .with_previous_key(old_key);

    assert!(
        rotated_ring.needs_reencryption(&ct_old),
        "ciphertext encrypted with previous key at same v2 version must report needs_reencryption=true"
    );
    assert_eq!(rotated_ring.decrypt(&ct_old).unwrap(), "sensitive-pii");

    let ct_new = rotated_ring.rotate(&ct_old).unwrap();
    assert!(!rotated_ring.needs_reencryption(&ct_new));
    assert_eq!(rotated_ring.decrypt(&ct_new).unwrap(), "sensitive-pii");
}

#[test]
fn auth_rbac_explicit_deny_overrides_direct_positive_permission() {
    let mut user = User::new(1, "staff@example.com", "Staff");
    user.permissions = vec!["sales:delete".to_string(), "!sales:delete".to_string()];

    let res = AuthUser(user).ensure_permission_with(&RbacPolicy::default(), "sales:delete");
    assert!(
        matches!(res, Err(syathir::SyathirError::Forbidden)),
        "explicit deny !sales:delete must override positive sales:delete"
    );
}

#[tokio::test]
async fn auth_oauth_callback_fails_closed_without_state_store() {
    let auth = Auth::memory_user("user@example.com", "User", "Password123!");
    let router = auth_router().layer(syathir::http::axum::Extension(auth));

    let req = Request::builder()
        .method("POST")
        .uri("/oauth/callback")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "code": "auth-code",
                "state": "attacker-state",
                "expected_state": "attacker-state"
            })
            .to_string(),
        ))
        .unwrap();

    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn ws_hub_concurrent_disconnect_and_broadcast_no_deadlock() {
    let hub = Arc::new(WebSocketHub::new());
    let mut handles = Vec::new();

    for worker in 0..8 {
        let h = hub.clone();
        handles.push(tokio::spawn(async move {
            for i in 0..200 {
                let cid = format!("c-{worker}-{i}");
                let (tx, _rx) = tokio::sync::mpsc::channel(4);
                h.connect(&cid, tx).await;
                h.join("room-1", &cid).await;
                h.disconnect(&cid).await;
            }
        }));
    }
    for _ in 0..8 {
        let h = hub.clone();
        handles.push(tokio::spawn(async move {
            for _ in 0..200 {
                let _ = h
                    .broadcast_local("room-1", WsMessage::Text("ping".into()))
                    .await;
            }
        }));
    }

    tokio::time::timeout(Duration::from_secs(5), async {
        for handle in handles {
            handle.await.unwrap();
        }
    })
    .await
    .expect("WebSocketHub deadlocked under concurrent disconnect + broadcast_local");
}

#[tokio::test]
async fn sse_replay_buffer_handles_high_cardinality_channels_bounded() {
    let buf = SseReplayBuffer::new(8);
    for i in 0..4_500 {
        buf.push(&format!("ch-{i}"), SseEvent::new("hi")).await;
    }
    let last = syathir::http::LastEventId(Some("0".into()));
    let replayed = buf.replay_since("ch-4499", &last).await;
    assert_eq!(replayed.len(), 1);
}

#[tokio::test]
async fn storage_encrypted_disk_rejects_presigned_urls() {
    let disk = EncryptedDisk::new(MemoryDisk::default(), [7u8; 32]);
    assert!(disk
        .temporary_url("secret.pdf", Duration::from_secs(60))
        .await
        .is_err());
    assert!(disk
        .temporary_upload_url("secret.pdf", Duration::from_secs(60))
        .await
        .is_err());
}

#[tokio::test]
async fn workflow_failed_status_short_circuits_without_replaying() {
    let runner = WorkflowRunner::memory();
    let runs = Arc::new(AtomicUsize::new(0));

    let r1 = runs.clone();
    let first: syathir::Result<WorkflowOutcome<String>> = runner
        .run("wf-fail-once", "order_flow", move |ctx| async move {
            r1.fetch_add(1, Ordering::SeqCst);
            ctx.step("charge", || async { Ok("charged".to_string()) })
                .await?;
            Err(syathir::SyathirError::Internal("downstream failed".into()))
        })
        .await;
    assert!(first.is_err());
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    let r2 = runs.clone();
    let second: syathir::Result<WorkflowOutcome<String>> = runner
        .run("wf-fail-once", "order_flow", move |_ctx| async move {
            r2.fetch_add(1, Ordering::SeqCst);
            Ok(WorkflowOutcome::Completed("should-not-run".into()))
        })
        .await;
    assert!(second.is_err());
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "failed workflow must short-circuit and not re-execute workflow body"
    );
}

#[tokio::test]
async fn boot_accepts_feature_driver_memory() {
    std::env::set_var("FEATURE_DRIVER", "memory");
    let mut cfg = syathir::core::config::AppConfig::default();
    cfg.database.url = None;
    let app = App::boot_with_config(cfg).await;
    std::env::remove_var("FEATURE_DRIVER");
    assert!(
        app.is_ok(),
        "FEATURE_DRIVER=memory must boot cleanly: {:?}",
        app.err()
    );
}

#[derive(OpenApiSchema)]
#[allow(dead_code)]
struct SampleDto {
    id: Uuid,
    note: Option<String>,
    created_at: DateTime<Utc>,
    due_date: NaiveDate,
    amount: Decimal,
}

#[test]
fn openapi_schema_emits_nullable_and_standard_formats() {
    let schema = SampleDto::json_schema();
    assert_eq!(schema["properties"]["id"]["format"], "uuid");
    assert_eq!(
        schema["properties"]["note"]["type"],
        serde_json::json!(["string", "null"])
    );
    assert_eq!(schema["properties"]["created_at"]["format"], "date-time");
    assert_eq!(schema["properties"]["due_date"]["format"], "date");
    assert_eq!(schema["properties"]["amount"]["type"], "string");
}

#[tokio::test]
async fn auth_login_enforces_2fa_totp_and_recovery_codes() {
    use syathir::auth::totp::{MemoryTotpStore, RecoveryCodeSet, Totp, TotpStore, UserTotpState};

    let auth = Auth::memory_user("2fa@example.com", "TwoFA", "Password123!");
    let store: Arc<dyn TotpStore> = Arc::new(MemoryTotpStore::new());
    let secret = Totp::try_generate_secret().unwrap();
    let (plain_codes, code_set) = RecoveryCodeSet::generate(4).unwrap();
    store
        .save(
            1,
            UserTotpState {
                secret_base32: secret.clone(),
                enabled: true,
                recovery_codes: code_set,
            },
        )
        .await
        .unwrap();

    let router = auth_router()
        .layer(syathir::http::axum::Extension(auth))
        .layer(syathir::http::axum::Extension(store));

    let missing_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "email": "2fa@example.com", "password": "Password123!" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_resp.status(), StatusCode::FORBIDDEN);

    let bad_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "email": "2fa@example.com",
                        "password": "Password123!",
                        "totp_code": "000000"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::UNAUTHORIZED);

    let valid_code = Totp::new(&secret).unwrap().generate_current_code().unwrap();
    let ok_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "email": "2fa@example.com",
                        "password": "Password123!",
                        "totp_code": valid_code
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);

    let recovery_resp = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "email": "2fa@example.com",
                        "password": "Password123!",
                        "totp_code": plain_codes[0]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(recovery_resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn http_default_fallback_returns_problem_json_without_html() {
    let router = App::new().with_public_dir().with_defaults().into_router();
    let resp = router
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/nonexistent-page")
                .header("accept", "text/html,application/xhtml+xml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        ct.contains("application/problem+json"),
        "unexpected content-type: {ct}"
    );
    let bytes = syathir::http::axum::body::to_bytes(resp.into_body(), 1024 * 64)
        .await
        .unwrap();
    let body = String::from_utf8_lossy(&bytes);
    assert!(!body.contains("<html") && !body.contains("<!DOCTYPE"));
}

#[tokio::test]
async fn boot_without_auth_routes_keeps_auth_service_without_mounting_login() {
    use syathir::AppAuthExt;
    let auth = Auth::memory_user("u@example.com", "U", "Password123!");
    let app = App::new().with_auth_without_routes(auth);
    assert!(
        app.services().get::<Auth>().is_some(),
        "Auth service must be wired when with_auth_without_routes() is used"
    );
    let resp = app
        .into_router()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn workflow_database_store_save_preserves_concurrently_delivered_signals() {
    use syathir::workflow::{DatabaseWorkflowStore, WorkflowState, WorkflowStore};

    let db = Db::memory().await.unwrap();
    let store = DatabaseWorkflowStore::from_db(&db);
    store.ensure_table().await.unwrap();

    let stale = WorkflowState::new("wf-sig-merge", "approval");
    store.save(&stale).await.unwrap();

    assert!(store
        .deliver_signal("wf-sig-merge", "mgr_ok", json!({ "approved": true }))
        .await
        .unwrap());

    store.save(&stale).await.unwrap();

    let loaded = store.load("wf-sig-merge").await.unwrap().unwrap();
    assert_eq!(
        loaded.signals.get("mgr_ok"),
        Some(&json!({ "approved": true }))
    );
}

#[tokio::test]
async fn auth_passkey_rejects_mismatched_rp_id_and_cross_user_overwrite() {
    use syathir::auth::passkey::{
        MemoryPasskeyStore, PasskeyRecord, PasskeyStore, StoredPasskeyCredential,
    };

    let store: Arc<dyn PasskeyStore> = Arc::new(MemoryPasskeyStore::new());
    let rec1 = PasskeyRecord {
        credential: StoredPasskeyCredential {
            credential_id: "cred-shared-1".into(),
            public_key_spki: "AAAA".into(),
            counter: 0,
            user_id: "1".into(),
            created_at_ms: 1,
        },
        alg: -7,
    };
    store.save_credential(rec1).await.unwrap();

    let rec2 = PasskeyRecord {
        credential: StoredPasskeyCredential {
            credential_id: "cred-shared-1".into(),
            public_key_spki: "BBBB".into(),
            counter: 0,
            user_id: "2".into(),
            created_at_ms: 2,
        },
        alg: -7,
    };
    let err = store.save_credential(rec2).await.unwrap_err();
    assert!(
        matches!(err, syathir::SyathirError::Conflict(_)),
        "overwriting another user's passkey credential_id must fail with Conflict"
    );

    std::env::set_var("PASSKEY_RP_ID", "erp.example.com");
    let router = auth_router().layer(syathir::http::axum::Extension(store));
    let bad_rp = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/passkeys/login/start")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "rp_id": "evil.attacker.com", "allowed_credential_ids": [] })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    std::env::remove_var("PASSKEY_RP_ID");
    assert_eq!(bad_rp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn auth_change_password_revokes_existing_bearer_sessions() {
    use syathir::auth::bearer_auth;

    let auth = Auth::memory_user("cpw@example.com", "CPW", "OldPass123!");
    let router = auth_router()
        .layer(syathir::http::axum::middleware::from_fn(bearer_auth))
        .layer(syathir::http::axum::Extension(auth));

    let login_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "email": "cpw@example.com", "password": "OldPass123!" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::OK);
    let bytes = syathir::http::axum::body::to_bytes(login_resp.into_body(), 1024 * 64)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let token = v["token"].as_str().unwrap().to_string();

    let chg_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/change-password")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "current_password": "OldPass123!",
                        "new_password": "NewStrongPass456!"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(chg_resp.status(), StatusCode::OK);

    let me_after = router
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/me")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        me_after.status(),
        StatusCode::UNAUTHORIZED,
        "old bearer token must be revoked after password change"
    );
}

#[tokio::test]
async fn http_csrf_rejects_cross_origin_even_with_matching_cookie_and_header() {
    use syathir::http::{csrf_middleware, CsrfProtection};

    let csrf = CsrfProtection::new();
    let signed_token = csrf.generate_token();

    let router = App::new()
        .post("/mutate", || async { "ok" })
        .layer(syathir::http::Extension(csrf))
        .layer(syathir::http::axum::middleware::from_fn(csrf_middleware))
        .into_router();

    let evil_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mutate")
                .header("host", "app.example.com")
                .header("origin", "https://evil.example.com")
                .header("cookie", format!("_syathir_csrf={signed_token}"))
                .header("x-csrf-token", &signed_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(evil_resp.status(), StatusCode::FORBIDDEN);

    let forged_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mutate")
                .header("host", "app.example.com")
                .header("origin", "https://app.example.com")
                .header("cookie", "_syathir_csrf=tok123")
                .header("x-csrf-token", "tok123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forged_resp.status(), StatusCode::FORBIDDEN);

    let same_origin_resp = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mutate")
                .header("host", "app.example.com")
                .header("origin", "https://app.example.com")
                .header("cookie", format!("_syathir_csrf={signed_token}"))
                .header("x-csrf-token", &signed_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(same_origin_resp.status(), StatusCode::OK);
}

#[test]
fn http_app_routes_preserves_route_group_openapi_schemas() {
    let group = syathir::http::RouteGroup::prefix("/v1")
        .get("/items", || async { "ok" })
        .with_response_schema::<SampleDto>();
    let app = App::new().routes(group);
    let doc = app.openapi_builder().build();
    assert!(
        doc["components"]["schemas"].get("SampleDto").is_some(),
        "App::routes() must preserve RouteGroup OpenAPI component schemas"
    );
}

#[tokio::test]
async fn services_database_limiter_and_search_fail_closed_and_outbox_lease() {
    use syathir::event::DatabaseOutbox;
    use syathir::limiter::{DatabaseLimiter, LimiterDriver};
    use syathir::search::Search;

    let db = Db::memory().await.unwrap();
    let limiter = DatabaseLimiter::new(db.conn.clone());
    limiter.ensure_table().await.unwrap();
    for _ in 0..3 {
        let st = limiter.hit("k1", 3, Duration::from_secs(60)).await.unwrap();
        assert!(st.allowed);
    }
    let blocked = limiter.hit("k1", 3, Duration::from_secs(60)).await.unwrap();
    assert!(!blocked.allowed);

    let bad_search = syathir::core::config::SearchConfig {
        driver: "nonexistent_engine".into(),
        ..Default::default()
    };
    assert!(Search::try_from_config(&bad_search).is_err());

    let outbox = DatabaseOutbox::from_db(&db);
    outbox.ensure_table().await.unwrap();
    let tx = db.begin().await.unwrap();
    outbox
        .record_in_tx(&tx, "invoice.paid", &json!({ "id": 99 }))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let first = outbox
        .poll_and_dispatch(10, |_m| async {
            Err(syathir::SyathirError::Internal("temp fail".into()))
        })
        .await
        .unwrap();
    assert_eq!(first.retried, 1);

    let immediate_second = outbox
        .poll_and_dispatch(10, |_m| async { Ok(()) })
        .await
        .unwrap();
    assert_eq!(
        immediate_second.dispatched, 0,
        "backoff/lease must prevent immediate duplicate dispatch"
    );
}

#[tokio::test]
async fn auth_user_from_token_enforces_session_registry_revocation_via_derive_session_id() {
    use syathir::auth::{Auth, Credentials, SessionRegistry};

    let registry = SessionRegistry::new();
    let auth = Auth::memory_user("alice@example.com", "Alice", "SecretPass123!")
        .with_session_registry(registry.clone());

    let creds = Credentials {
        email: "alice@example.com".into(),
        password: "SecretPass123!".into(),
    };
    let (token, _) = auth
        .attempt_with_session(&creds, false, Some("127.0.0.1".to_string()), None)
        .await
        .expect("login should succeed");

    // Before revocation, user_from_token succeeds.
    let found = auth.user_from_token(&token).await.unwrap();
    assert!(found.is_some());

    // Revoke by derived session ID (as done by /auth/sessions/:id DELETE).
    let sid = SessionRegistry::derive_session_id(&token);
    assert!(registry.revoke_async(&sid).await.unwrap());

    // After revocation, user_from_token MUST return None.
    let after = auth.user_from_token(&token).await.unwrap();
    assert!(
        after.is_none(),
        "user_from_token must reject tokens revoked via SessionRegistry::derive_session_id"
    );
}

#[tokio::test]
async fn orm_db_rule_scoped_enforces_tenant_isolation_and_fails_closed() {
    use syathir::orm::DbRule;

    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE items (id INTEGER PRIMARY KEY, tenant_id INTEGER NOT NULL, sku TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();
    db.exec(
        "INSERT INTO items (id, tenant_id, sku) VALUES (1, 10, 'SKU-A'), (2, 20, 'SKU-B')",
        (),
    )
    .await
    .unwrap();

    // Unscoped Db must fail closed with Forbidden when scope_cols are required.
    assert!(
        DbRule::exists_scoped(&db, "items", "sku", "SKU-A", &["tenant_id"])
            .await
            .is_err()
    );

    let t10 = db.scoped(&[("tenant_id", "10")]).unwrap();
    assert!(
        DbRule::exists_scoped(&t10, "items", "sku", "SKU-A", &["tenant_id"])
            .await
            .unwrap()
    );
    assert!(
        !DbRule::exists_scoped(&t10, "items", "sku", "SKU-B", &["tenant_id"])
            .await
            .unwrap()
    );
    assert!(
        DbRule::unique_scoped(&t10, "items", "sku", "SKU-B", &["tenant_id"])
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn workflow_signal_reload_and_duration_max_no_overflow() {
    use syathir::workflow::{
        MemoryWorkflowStore, SignalWaitResult, WorkflowContext, WorkflowOutcome, WorkflowRunner,
    };

    let store = Arc::new(MemoryWorkflowStore::new());
    let runner = WorkflowRunner::new(store.clone());

    // Duration::MAX must saturate to i64::MAX rather than wrap negative (which would immediately time out).
    let out: WorkflowOutcome<String> = runner
        .run(
            "wf-timeout-max",
            "approval_flow",
            |ctx: WorkflowContext| async move {
                match ctx
                    .wait_for_signal_with_timeout::<String>("approve", Duration::MAX)
                    .await?
                {
                    SignalWaitResult::Received(v) => Ok(WorkflowOutcome::Completed(v)),
                    SignalWaitResult::Pending => Ok(ctx.suspended("approve").await),
                    SignalWaitResult::TimedOut => {
                        panic!("Duration::MAX must not immediately time out")
                    }
                }
            },
        )
        .await
        .unwrap();
    assert!(matches!(out, WorkflowOutcome::Suspended { .. }));

    // Deliver signal and verify resume receives it.
    runner
        .signal("wf-timeout-max", "approve", json!("approved"))
        .await
        .unwrap();
    let resumed: WorkflowOutcome<String> = runner
        .run(
            "wf-timeout-max",
            "approval_flow",
            |ctx: WorkflowContext| async move {
                match ctx
                    .wait_for_signal_with_timeout::<String>("approve", Duration::MAX)
                    .await?
                {
                    SignalWaitResult::Received(v) => Ok(WorkflowOutcome::Completed(v)),
                    SignalWaitResult::Pending => Ok(ctx.suspended("approve").await),
                    SignalWaitResult::TimedOut => panic!("should receive signal, not time out"),
                }
            },
        )
        .await
        .unwrap();
    assert!(matches!(resumed, WorkflowOutcome::Completed(ref s) if s == "approved"));
}

#[test]
fn upload_webp_vp8_fail_closed_and_bmp_os2_dimensions_enforced() {
    use syathir::core::upload::{
        validate_bmp_structure, validate_webp_structure, UploadScanOptions,
    };

    let opts = UploadScanOptions {
        max_image_width: 100,
        max_image_height: 100,
        ..Default::default()
    };

    // WebP VP8 chunk without 0x9D 0x01 0x2A sync bytes must fail closed.
    let mut bad_vp8 = Vec::new();
    bad_vp8.extend_from_slice(b"RIFF");
    bad_vp8.extend_from_slice(&24u32.to_le_bytes());
    bad_vp8.extend_from_slice(b"WEBP");
    bad_vp8.extend_from_slice(b"VP8 ");
    bad_vp8.extend_from_slice(&12u32.to_le_bytes());
    bad_vp8.extend_from_slice(&[0u8; 12]);
    assert!(validate_webp_structure(&bad_vp8, opts).is_err());

    // BMP OS/2 (dib_size == 12) with oversized width=5000 must be rejected.
    let mut bad_bmp = vec![0u8; 26];
    bad_bmp[0..2].copy_from_slice(b"BM");
    bad_bmp[2..6].copy_from_slice(&26u32.to_le_bytes());
    bad_bmp[14..18].copy_from_slice(&12u32.to_le_bytes());
    bad_bmp[18..20].copy_from_slice(&5000u16.to_le_bytes());
    bad_bmp[20..22].copy_from_slice(&10u16.to_le_bytes());
    assert!(validate_bmp_structure(&bad_bmp, opts).is_err());
}

#[tokio::test]
async fn ws_read_client_message_enforces_mask_and_reassembles_fragments() {
    use syathir::http::realtime::ws::{read_client_message, Message, MessageAssembler};

    // Unmasked client frame must fail closed per RFC 6455 §5.1.
    let unmasked = vec![0x81u8, 0x02, b'h', b'i'];
    let mut cursor = std::io::Cursor::new(unmasked);
    let mut asm = MessageAssembler::new();
    assert!(read_client_message(&mut cursor, &mut asm).await.is_err());

    // Two masked fragments forming "hello world" (FIN=0 opcode=0x1, then FIN=1 opcode=0x0).
    let mask = [0x12u8, 0x34, 0x56, 0x78];
    let mut wire = Vec::new();
    let part1 = b"hello ";
    wire.push(0x01); // FIN=0, Text
    wire.push(0x80 | (part1.len() as u8));
    wire.extend_from_slice(&mask);
    for (i, &b) in part1.iter().enumerate() {
        wire.push(b ^ mask[i % 4]);
    }
    let part2 = b"world";
    wire.push(0x80); // FIN=1, Continuation
    wire.push(0x80 | (part2.len() as u8));
    wire.extend_from_slice(&mask);
    for (i, &b) in part2.iter().enumerate() {
        wire.push(b ^ mask[i % 4]);
    }

    let mut cursor2 = std::io::Cursor::new(wire);
    let mut asm2 = MessageAssembler::new();
    let msg = read_client_message(&mut cursor2, &mut asm2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(msg, Message::Text("hello world".into()));
}

#[tokio::test]
async fn auto_crud_enforces_updated_at_bump_mass_assignment_and_tenant_isolation() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use serde::{Deserialize, Serialize};
    use syathir::core::IsolationScopes;
    use syathir::http::RouteGroup;
    use syathir::orm::{Db, Record};
    use syathir::RouteGroupAutoCrudExt;
    use tower::ServiceExt;

    #[derive(Debug, Clone, Serialize, Deserialize, syathir::Record)]
    #[table("erp_items")]
    #[timestamps]
    #[soft_delete]
    struct ErpItem {
        #[pk]
        id: i64,
        #[tenant]
        tenant_id: i64,
        name: String,
        #[serde(default)]
        created_at: String,
        #[serde(default)]
        updated_at: String,
        #[serde(default)]
        deleted_at: Option<String>,
    }
    assert_eq!(ErpItem::SCOPE_COLS, &[("tenant", "tenant_id")]);

    #[derive(Deserialize)]
    struct UpdateItemDto {
        name: String,
        #[serde(default)]
        tenant_id: Option<i64>,
        #[serde(default)]
        created_at: Option<String>,
    }

    impl From<UpdateItemDto> for Vec<(&'static str, syathir::orm::Value)> {
        fn from(dto: UpdateItemDto) -> Self {
            let mut v = vec![("name", dto.name.into())];
            if let Some(tid) = dto.tenant_id {
                v.push(("tenant_id", tid.into()));
            }
            if let Some(ca) = dto.created_at {
                v.push(("created_at", ca.into()));
            }
            v
        }
    }

    #[derive(Deserialize)]
    struct CreateItemDto {
        name: String,
    }

    impl From<CreateItemDto> for ErpItem {
        fn from(dto: CreateItemDto) -> Self {
            Self {
                id: 0,
                tenant_id: 0,
                name: dto.name,
                created_at: String::new(),
                updated_at: String::new(),
                deleted_at: None,
            }
        }
    }

    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE erp_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            tenant_id INTEGER NOT NULL,
            name TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            deleted_at TEXT
        )",
        (),
    )
    .await
    .unwrap();
    db.exec(
        "INSERT INTO erp_items (id, tenant_id, name, created_at, updated_at, deleted_at)
         VALUES
           (1, 10, 'Original', '2020-01-01T00:00:00Z', '2020-01-01T00:00:00Z', NULL),
           (2, 20, 'Tenant20', '2020-01-01T00:00:00Z', '2020-01-01T00:00:00Z', NULL),
           (3, 10, 'Deleted',  '2020-01-01T00:00:00Z', '2020-01-01T00:00:00Z', '2021-01-01T00:00:00Z')",
        (),
    )
    .await
    .unwrap();

    let router = RouteGroup::new()
        .auto_crud_dto::<ErpItem, CreateItemDto, UpdateItemDto>("/api/items")
        .into_router()
        .layer(axum::Extension(db.clone()));

    let mut t10 = IsolationScopes::new();
    t10.0.push(("tenant".to_string(), "10".to_string()));

    // 1. Update via DTO attempting to mass-assign tenant_id=999 & created_at='1999-01-01':
    //    both must be stripped, name updated, and updated_at bumped beyond 2020-01-01.
    let mut req = Request::builder()
        .method("PUT")
        .uri("/api/items/1")
        .header("content-type", "application/json")
        .body(Body::from(
            r#"{"name":"Renamed","tenant_id":999,"created_at":"1999-01-01T00:00:00Z"}"#,
        ))
        .unwrap();
    req.extensions_mut().insert(t10.clone());
    let resp = router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let scoped_t10 = db.for_tenant("10").unwrap();
    let row = ErpItem::query(&scoped_t10)
        .where_eq("id", 1i64)
        .first()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.name, "Renamed");
    assert_eq!(
        row.tenant_id, 10,
        "tenant_id mass-assignment must be stripped"
    );
    assert_eq!(
        row.created_at, "2020-01-01T00:00:00Z",
        "created_at mass-assignment must be stripped"
    );
    assert_ne!(
        row.updated_at, "2020-01-01T00:00:00Z",
        "updated_at must be bumped automatically on auto_crud_dto update"
    );

    // 2. Cross-tenant update (tenant 10 trying to update tenant 20's row id=2) must return 404.
    let mut cross_req = Request::builder()
        .method("PUT")
        .uri("/api/items/2")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"name":"Hijacked"}"#))
        .unwrap();
    cross_req.extensions_mut().insert(t10.clone());
    let cross_resp = router.clone().oneshot(cross_req).await.unwrap();
    assert_eq!(cross_resp.status(), StatusCode::NOT_FOUND);

    // 3. Updating a soft-deleted row (id=3) must return 404.
    let mut del_req = Request::builder()
        .method("PUT")
        .uri("/api/items/3")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"name":"Resurrected"}"#))
        .unwrap();
    del_req.extensions_mut().insert(t10);
    let del_resp = router.oneshot(del_req).await.unwrap();
    assert_eq!(del_resp.status(), StatusCode::NOT_FOUND);
}

#[test]
fn v320_record_derive_exposes_compile_time_columns_const() {
    assert_eq!(ScopedDoc::COLUMNS, &["id", "tenant_id", "title"]);
    assert_eq!(ScopedDoc::COL_ID, "id");
    assert_eq!(ScopedDoc::COL_TENANT_ID, "tenant_id");
    assert_eq!(ScopedDoc::COL_TITLE, "title");
    assert_eq!(PlainDoc::COLUMNS, &["id", "title"]);
}

#[tokio::test]
async fn v320_background_tasks_cancel_and_drain_gracefully_and_respect_timeout() {
    let tasks = syathir::core::BackgroundTasks::new();
    let drained = Arc::new(AtomicUsize::new(0));
    let d1 = drained.clone();
    let token = tasks.token();

    tasks.spawn(async move {
        token.cancelled().await;
        tokio::time::sleep(Duration::from_millis(15)).await;
        d1.fetch_add(1, Ordering::SeqCst);
    });

    assert!(!tasks.token().is_cancelled());
    let clean = tasks.cancel_and_drain(Duration::from_secs(2)).await;
    assert!(clean, "cooperative task must drain cleanly");
    assert!(tasks.token().is_cancelled());
    assert_eq!(drained.load(Ordering::SeqCst), 1);

    // A non-cooperative task must hit the drain timeout and return false.
    let stuck_tasks = syathir::core::BackgroundTasks::new();
    stuck_tasks.spawn(async {
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let timed_out = stuck_tasks
        .cancel_and_drain(Duration::from_millis(40))
        .await;
    assert!(!timed_out, "stuck task should time out cancel_and_drain");
}

#[tokio::test]
async fn v320_app_state_exposes_background_tasks_handle() {
    let app = App::new();
    let tasks = app.state().tasks.clone();
    let ran = Arc::new(AtomicUsize::new(0));
    let r1 = ran.clone();
    tasks.spawn(async move {
        r1.fetch_add(1, Ordering::SeqCst);
    });
    assert!(tasks.cancel_and_drain(Duration::from_secs(1)).await);
    assert_eq!(ran.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn v320_record_verify_schema_and_typed_query_builder_columns() {
    let db = Db::memory().await.unwrap();
    // Missing table must fail verify_schema.
    assert!(PlainDoc::verify_schema(&db).await.is_err());

    // Table with missing column `title` must fail verify_schema.
    db.exec("CREATE TABLE plain_docs (id INTEGER PRIMARY KEY)", ())
        .await
        .unwrap();
    assert!(PlainDoc::verify_schema(&db).await.is_err());

    // Complete schema passes verify_schema.
    db.exec("ALTER TABLE plain_docs ADD COLUMN title TEXT NOT NULL", ())
        .await
        .unwrap();
    PlainDoc::verify_schema(&db).await.unwrap();

    db.exec(
        "INSERT INTO plain_docs (id, title) VALUES (1, 'alpha'), (2, 'beta')",
        (),
    )
    .await
    .unwrap();

    let rows = db
        .table(PlainDoc::TABLE)
        .where_col_eq(PlainDoc::C_TITLE, "beta")
        .order_col_desc(PlainDoc::C_ID)
        .rows()
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
}
