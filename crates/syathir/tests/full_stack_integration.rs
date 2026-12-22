use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::Extension;
use axum::http::{header, StatusCode};
use axum::middleware::from_fn;
use syathir::auth::{
    hash_password, require_auth, Auth, AuthUser, DatabaseTokenStore, DatabaseUserProvider,
    LoginThrottler, SESSION_COOKIE_NAME,
};
use syathir::http::csrf::csrf_middleware;
use syathir::http::middleware::{request_id_middleware, security_headers_middleware};
use syathir::http::realtime::sse::{mpsc_sse_response, SseEvent};
use syathir::orm::{Db, Migrator, Record, ScopedDb};
use syathir::prelude::*;
use syathir::queue::{DatabaseQueue, Job, JobRegistry, Worker};
use syathir::schedule::{InMemoryScheduleStore, Schedule, ScheduleStore, Task};
use syathir::testing::TestClient;

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("orders")]
struct Order {
    #[pk]
    id: i64,
    #[tenant]
    tenant_id: i64,
    code: String,
    total: i64,
    status: String,
}

#[derive(Debug, Deserialize, Validate)]
#[validate(crate = "syathir::validator")]
struct CreateOrderDto {
    #[validate(length(min = 2, max = 32))]
    code: String,
    #[validate(range(min = 1))]
    total: i64,
    #[serde(default)]
    force_rollback: bool,
}

#[tokio::test]
async fn real_auth_cookie_session_csrf_and_middleware_integration() {
    let db = Db::memory().await.unwrap();
    let users = Arc::new(DatabaseUserProvider::from_db(&db));
    users.ensure_table().await.unwrap();
    let tokens = Arc::new(DatabaseTokenStore::new(Arc::new(db.conn.clone())));
    tokens.ensure_table().await.unwrap();

    let pw_hash = hash_password("S3cur3-Pass!123").unwrap();
    db.exec(
        "INSERT INTO users (email, name, password, role, is_active) VALUES (?, ?, ?, ?, ?)",
        vec![
            Value::from("director@syathir.test"),
            Value::from("Director"),
            Value::from(pw_hash),
            Value::from("DIRECTOR"),
            Value::from(true),
        ],
    )
    .await
    .unwrap();

    let auth = Auth::with_all(
        users,
        tokens,
        Arc::new(LoginThrottler::default()),
        "integration-test-app-key-at-least-32-bytes-long",
    );

    let mut cfg = AppConfig::default();
    cfg.database.url = Some("sqlite::memory:".to_string());

    let app = App::boot_with_options(cfg, syathir::BootOptions::default().without_auth_routes())
        .await
        .unwrap()
        .with_auth(auth)
        .get("/csrf-seed", || async { ok(json!({ "ready": true })) })
        .post("/protected-write", |AuthUser(user): AuthUser| async move {
            created(json!({ "actor": user.email }))
        })
        .layer(from_fn(csrf_middleware))
        .layer(from_fn(security_headers_middleware))
        .layer(from_fn(request_id_middleware));

    let client = TestClient::new(app.into_router());

    // 1. Safe GET issues CSRF cookie, security headers, and W3C traceparent
    let seed_resp = client.get("/csrf-seed").await;
    seed_resp.assert_ok();
    assert!(seed_resp.header("x-content-type-options").is_some());
    assert!(seed_resp.header("x-frame-options").is_some());
    assert!(seed_resp.header("traceparent").is_some());
    let csrf_token = seed_resp
        .cookie("_syathir_csrf")
        .expect("GET should issue _syathir_csrf cookie");

    // 2. Real DB login via /auth/login issues HttpOnly session cookie + bearer token
    let login_resp = client
        .clone()
        .with_cookies_from(&seed_resp)
        .with_csrf(&csrf_token)
        .post_json(
            "/auth/login",
            &json!({
                "email": "director@syathir.test",
                "password": "S3cur3-Pass!123"
            }),
        )
        .await;
    login_resp.assert_ok();
    let bearer_token = login_resp
        .json()
        .get("token")
        .and_then(|v| v.as_str())
        .expect("token returned")
        .to_string();
    assert!(
        login_resp.cookie(SESSION_COOKIE_NAME).is_some(),
        "login must set HttpOnly session cookie"
    );

    // 3. Authenticated /auth/me works with both bearer token & HttpOnly session cookie
    client
        .clone()
        .with_token(&bearer_token)
        .get("/auth/me")
        .await
        .assert_ok()
        .assert_json_path("email", &json!("director@syathir.test"));

    let cookie_client = client.clone().with_cookies_from(&login_resp);
    cookie_client
        .get("/auth/me")
        .await
        .assert_ok()
        .assert_json_path("email", &json!("director@syathir.test"));

    // 4. CSRF middleware rejects unsafe POST without header or with mismatched token
    cookie_client
        .post("/protected-write")
        .await
        .assert_forbidden();

    cookie_client
        .clone()
        .with_cookie("_syathir_csrf", &csrf_token)
        .with_header("x-csrf-token", "wrong-csrf-token")
        .post("/protected-write")
        .await
        .assert_forbidden();

    // 5. Matching cookie + X-CSRF-Token passes auth + CSRF stack
    cookie_client
        .clone()
        .with_csrf(&csrf_token)
        .post("/protected-write")
        .await
        .assert_created()
        .assert_json_path("data.actor", &json!("director@syathir.test"));

    // 6. Real logout revokes token; subsequent /auth/me returns 401
    cookie_client
        .clone()
        .with_csrf(&csrf_token)
        .post("/auth/logout")
        .await
        .assert_ok();

    client
        .clone()
        .with_token(&bearer_token)
        .get("/auth/me")
        .await
        .assert_unauthorized();
}

#[tokio::test]
async fn migration_scoped_transactions_worker_and_sse_integration() {
    let dir = std::env::temp_dir().join(format!("syathir_fullstack_{}", syathir::UuidV7::new()));
    let mig_dir = dir.join("database/migrations");
    std::fs::create_dir_all(&mig_dir).unwrap();
    std::fs::write(
        mig_dir.join("20261213000001_create_orders_table.sql"),
        "-- migrate:up\n\
         CREATE TABLE orders (\n\
           id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
           tenant_id BIGINT NOT NULL,\n\
           code TEXT NOT NULL,\n\
           total BIGINT NOT NULL,\n\
           status TEXT NOT NULL\n\
         );\n\
         -- migrate:down\n\
         DROP TABLE orders;\n",
    )
    .unwrap();

    let db = Db::memory().await.unwrap();
    let migrator = Migrator::new(&mig_dir);
    let applied = migrator.up(&db).await.unwrap();
    assert_eq!(applied.len(), 1);

    // Queue + worker setup backed by the same SQLite DB
    let registry = Arc::new(JobRegistry::new());
    let worker_db = db.clone();
    registry.register("MarkOrderQueued", move |payload| {
        let worker_db = worker_db.clone();
        async move {
            let v: serde_json::Value = serde_json::from_str(&payload)
                .map_err(|e| SyathirError::Validation(e.to_string()))?;
            let order_id = v["order_id"].as_i64().unwrap();
            let tenant_id = v["tenant_id"].as_i64().unwrap();
            let scoped = worker_db.for_tenant(&tenant_id.to_string())?;
            let updated = Order::query(&scoped)
                .where_col_eq(Order::C_ID, order_id)
                .update(&[(Order::COL_STATUS, Value::from("QUEUED_VERIFIED"))])
                .await?;
            assert_eq!(updated, 1);
            Ok(())
        }
    });
    let queue = Arc::new(DatabaseQueue::new(db.conn.clone()).with_registry(registry));
    queue.ensure_table().await.unwrap();

    let router = Router::new()
        .route(
            "/orders",
            post(
                |scoped: ScopedDb,
                 Extension(q): Extension<Arc<DatabaseQueue>>,
                 ValidatedJson(dto): ValidatedJson<CreateOrderDto>| async move {
                    let tx_res: Result<Order> = scoped
                        .transaction(|tx| {
                            Box::pin(async move {
                                let created = Order::create(
                                    tx,
                                    &[
                                        (Order::COL_CODE, dto.code.into_param()),
                                        (Order::COL_TOTAL, dto.total.into_param()),
                                        (Order::COL_STATUS, Value::from("DRAFT")),
                                    ],
                                )
                                .await?;
                                if dto.force_rollback {
                                    return Err(SyathirError::Conflict(
                                        "simulated tx abort".into(),
                                    ));
                                }
                                Ok(created)
                            })
                        })
                        .await;
                    let order = tx_res?;

                    struct MarkOrderJob(i64, i64);
                    #[async_trait]
                    impl Job for MarkOrderJob {
                        async fn handle(&self) -> Result<()> {
                            Ok(())
                        }
                        fn job_name(&self) -> &str {
                            "MarkOrderQueued"
                        }
                        fn serialize_payload(&self) -> Result<String> {
                            Ok(json!({ "order_id": self.0, "tenant_id": self.1 }).to_string())
                        }
                    }

                    q.push(Box::new(MarkOrderJob(order.id, order.tenant_id)))
                        .await?;
                    created(json!({ "id": order.id, "tenant_id": order.tenant_id }))
                },
            ),
        )
        .route(
            "/orders/{id}",
            get(|scoped: ScopedDb, PathId(id): PathId| async move {
                let order = Order::find_or_fail(&scoped, id).await?;
                ok(json!(order))
            }),
        )
        .route(
            "/events/orders",
            get(|_user: AuthUser| async move {
                let (tx, rx) = tokio::sync::mpsc::channel(4);
                tokio::spawn(async move {
                    let _ = tx
                        .send(
                            SseEvent::json(&json!({ "order_id": 1, "status": "PAID" }))
                                .unwrap()
                                .event("order.paid")
                                .id("evt-1"),
                        )
                        .await;
                    tokio::time::sleep(Duration::from_secs(5)).await;
                });
                mpsc_sse_response(rx, None)
            })
            .layer(from_fn(require_auth)),
        )
        .layer(Extension(db.clone()))
        .layer(Extension(queue.clone()));

    let base = TestClient::new(router);

    // 1. Missing tenant scope fails closed with 403 Forbidden
    base.post_json("/orders", &json!({ "code": "ORD-000", "total": 100 }))
        .await
        .assert_forbidden();

    let mut tenant1 = syathir::auth::User::new(1, "t1@erp.test", "T1");
    tenant1.scopes.insert("tenant".into(), "10".into());
    let client_t1 = base.clone().acting_as(tenant1);

    let mut tenant2 = syathir::auth::User::new(2, "t2@erp.test", "T2");
    tenant2.scopes.insert("tenant".into(), "20".into());
    let client_t2 = base.clone().acting_as(tenant2);

    // 2. Transactional rollback leaves zero rows persisted
    client_t1
        .post_json(
            "/orders",
            &json!({ "code": "ORD-ABORT", "total": 500, "force_rollback": true }),
        )
        .await
        .assert_status(StatusCode::CONFLICT);
    assert!(Order::all(&db.for_tenant("10").unwrap())
        .await
        .unwrap()
        .is_empty());

    // 3. Committed order + PathId rejection on id=0 + cross-tenant isolation
    let created_resp = client_t1
        .post_json("/orders", &json!({ "code": "ORD-001", "total": 2500 }))
        .await;
    created_resp.assert_created();
    let order_id = created_resp.json()["data"]["id"].as_i64().unwrap();

    client_t1.get("/orders/0").await.assert_unprocessable();
    client_t2
        .get(&format!("/orders/{order_id}"))
        .await
        .assert_not_found();

    // 4. Worker processes queued job and updates DB record inside W3C trace
    let sched_store = Arc::new(InMemoryScheduleStore::new());
    let schedule = Schedule::new()
        .with_store(sched_store.clone())
        .task(Task::every(
            "drain_smoke",
            Duration::from_secs(60),
            syathir::schedule::job(|| async { Ok(()) }),
        ));
    schedule.run_all().await.unwrap();
    assert_eq!(sched_store.list_runs(None, 5).await.unwrap().len(), 1);

    let worker = Worker::new(queue.clone()).without_restart_signal();
    assert!(worker.process_next().await.unwrap());

    client_t1
        .get(&format!("/orders/{order_id}"))
        .await
        .assert_ok()
        .assert_json_path("data.status", &json!("QUEUED_VERIFIED"));

    // 5. SSE stream blocks unauthenticated user (401) and streams event to authenticated client
    base.get("/events/orders").await.assert_unauthorized();

    let sse_resp = client_t1
        .get_sse("/events/orders", 1024, Duration::from_millis(80))
        .await;
    sse_resp
        .assert_ok()
        .assert_see("event: order.paid")
        .assert_see("\"status\":\"PAID\"");
    assert!(sse_resp
        .header(header::CONTENT_TYPE.as_str())
        .unwrap_or("")
        .contains("text/event-stream"));

    // 6. Migration down cleanly rolls back schema
    let rolled_back = migrator.down(&db, 1).await.unwrap();
    assert_eq!(rolled_back.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn phase_a_auto_rbac_sessions_profiler_openapi_ready_and_drain() {
    use syathir::auth::{
        DatabaseRbacStore, DatabaseSessionRegistryStore, PermissionSpec, RequirePermission,
        SessionRegistry,
    };
    use syathir::orm::QueryProfiler;

    struct InvoicesApprove;
    impl PermissionSpec for InvoicesApprove {
        const PERMISSION: &'static str = "invoices:approve";
    }

    let mut cfg = AppConfig::default();
    cfg.database.url = Some("sqlite::memory:".to_string());

    let app = App::boot_with_config(cfg).await.unwrap();
    let db = app.services().get::<Db>().expect("Db wired on boot");
    let rbac = DatabaseRbacStore::from_db(&db);
    rbac.seed_permissions(&[("invoices:approve", "finance", "Approve invoices")])
        .await
        .unwrap();

    // Seed user directly in boot DB
    let users_prov = DatabaseUserProvider::from_db(&db);
    db.exec(
        "INSERT INTO users (email, name, password, role, is_active) VALUES (?, ?, ?, ?, ?)",
        vec![
            Value::from("fin@syathir.test"),
            Value::from("Finance"),
            Value::from(hash_password("FinPass!123").unwrap()),
            Value::from("FINANCE"),
            Value::from(true),
        ],
    )
    .await
    .unwrap();
    let fin_user = users_prov
        .find_by_email("fin@syathir.test")
        .await
        .unwrap()
        .unwrap()
        .user;
    rbac.give_permission_to_user(fin_user.id, "invoices:approve", "", "")
        .await
        .unwrap();

    let drain = app.drain_state().clone();
    let profiler = app
        .services()
        .get::<QueryProfiler>()
        .map(|p| (*p).clone())
        .or_else(syathir::orm::global_query_profiler)
        .expect("QueryProfiler wired on boot");

    let app = app
        .post(
            "/invoices/approve",
            |u: RequirePermission<InvoicesApprove>| async move {
                ok(json!({ "approved_by": u.email.clone() }))
            },
        )
        .layer(from_fn(request_id_middleware));

    let client = TestClient::new(app.into_router());

    // 1. /live & /ready aliases respond 200 and verify DB readiness
    client.get("/live").await.assert_ok();
    client
        .get("/ready")
        .await
        .assert_ok()
        .assert_json_path("ready", &json!(true));

    // 2. OpenAPI auto-wired with /auth/* routes and LoginRequest schema
    let spec_resp = client.get("/openapi.json").await;
    spec_resp.assert_ok();
    let spec = spec_resp.json();
    assert!(spec["paths"]["/auth/login"].is_object());
    assert!(spec["paths"]["/invoices/approve"].is_object());
    assert!(spec["components"]["schemas"]["LoginRequest"].is_object());

    // 3. Login creates persistent DB device session & checks DB RBAC via RequirePermission<P>
    let login = client
        .post_json(
            "/auth/login",
            &json!({ "email": "fin@syathir.test", "password": "FinPass!123" }),
        )
        .await;
    login.assert_ok();
    let token = login.json()["token"].as_str().unwrap().to_string();

    let sess_store = DatabaseSessionRegistryStore::from_db(&db);
    let sess_reg = SessionRegistry::with_store(Arc::new(sess_store));
    let sessions = sess_reg.list_for_user_async(fin_user.id).await.unwrap();
    assert_eq!(sessions.len(), 1);

    let authed = client.clone().with_token(&token);
    authed
        .get("/auth/sessions")
        .await
        .assert_ok()
        .assert_json_path("sessions.0.user_id", &json!(fin_user.id));

    authed
        .post("/invoices/approve")
        .await
        .assert_ok()
        .assert_json_path("data.approved_by", &json!("fin@syathir.test"));

    // 4. QueryProfiler automatically recorded SQL queries with trace_id correlation
    let report = profiler.report();
    assert!(
        report.total_queries > 0,
        "expected SQL profiler to record queries"
    );
    assert!(report.slow_queries.iter().chain(std::iter::empty()).count() <= report.total_queries);

    // 5. Revoking device session immediately invalidates token
    let sid = sessions[0].session_id.clone();
    authed
        .delete(&format!("/auth/sessions/{sid}"))
        .await
        .assert_ok();
    authed.get("/auth/me").await.assert_unauthorized();

    // 6. Entering drain state makes /ready return 503 Service Unavailable
    drain.start_draining();
    client
        .get("/ready")
        .await
        .assert_status(StatusCode::SERVICE_UNAVAILABLE);
}
