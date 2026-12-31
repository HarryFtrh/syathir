//! Real Live End-to-End Integration Suite.
//!
//! Exercises actual wire protocols, SQL dialects, Lua scripts, S3 API, SMTP,
//! TCP HTTP/SSE/Range servers, and multi-node Redis Pub/Sub against live
//! external services when configured via environment variables:
//! - `TEST_POSTGRES_URL` (PostgreSQL 18)
//! - `TEST_REDIS_URL` (Redis 8)
//! - `TEST_MYSQL_URL` (MySQL / MariaDB 11)
//! - `TEST_S3_ENDPOINT` + `TEST_S3_BUCKET` + `TEST_S3_ACCESS_KEY` + `TEST_S3_SECRET_KEY` (MinIO / RustFS)
//! - `TEST_SMTP_HOST` + `TEST_SMTP_PORT` + `TEST_MAILPIT_API` (Mailpit)

#[cfg(all(
    feature = "orm",
    feature = "postgres",
    feature = "auth",
    feature = "auth",
    feature = "redis",
    feature = "http-client"
))]
#[tokio::test]
async fn live_e2e_real_tcp_http_server_auth_rbac_idempotency_webhook_sse_range() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };
    let Ok(redis_url) = std::env::var("TEST_REDIS_URL") else {
        return;
    };

    use axum::{
        http::HeaderMap,
        middleware,
        routing::{get, post},
        Extension, Json, Router,
    };
    use serde_json::{json, Value};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::time::Duration;
    use syathir::auth::{
        hash_password, rbac::DatabaseRbacStore, Auth, DatabaseTotpStore, DatabaseUserProvider,
        RedisTokenStore, Totp, TotpStore, UserTotpState,
    };
    use syathir::http::{
        idempotency::{idempotency_middleware, IdempotencyStore},
        realtime::broadcast::{sse_channel_handler, BroadcastHub},
        serve_file_with_range,
        sign::{
            verify_standard_webhook_middleware, StandardWebhookConfig, WebhookReplayGuard,
            WebhookVerifier,
        },
        HttpClient,
    };
    use syathir::orm::{ConnectionTrait, Db, Statement};

    let db = Db::connect(&pg_url).await.expect("connect real postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );

    // 1. Setup real users table + RBAC + TOTP on PostgreSQL 18
    let users_table = format!("e2e_users_{suffix}");
    let totp_table = format!("e2e_totp_{suffix}");
    let provider = DatabaseUserProvider::new(db.conn.clone()).with_table(&users_table);
    provider
        .ensure_table()
        .await
        .expect("ensure users table on postgres");

    let pwd_hash = hash_password("Sup3rS3cret!2026").expect("hash password");
    db.conn
        .execute(Statement::from_sql_and_values(
            backend,
            format!(
                "INSERT INTO {users_table} (email, password, name, role, is_active)
                 VALUES ($1, $2, $3, $4, TRUE)"
            ),
            vec![
                "alice@syathir.test".into(),
                pwd_hash.into(),
                "Alice".into(),
                "manager".into(),
            ],
        ))
        .await
        .expect("seed alice on postgres");

    let token_store = RedisTokenStore::new(&redis_url)
        .expect("redis token store")
        .with_prefix(format!("e2e:tok:{suffix}"));
    let totp_store = DatabaseTotpStore::from_db(&db).with_table(&totp_table);
    totp_store
        .ensure_table()
        .await
        .expect("ensure totp table on postgres");

    let rbac = DatabaseRbacStore::from_db(&db);
    rbac.ensure_tables()
        .await
        .expect("ensure rbac tables on postgres");
    db.conn
        .execute(Statement::from_string(
            backend,
            "INSERT INTO permissions (code, module) VALUES ('orders:write', 'orders') ON CONFLICT (code) DO NOTHING",
        ))
        .await
        .expect("seed orders:write permission");
    let role_id = rbac
        .upsert_role("manager", "Manager", None, false)
        .await
        .expect("upsert manager role");
    rbac.set_role_permissions(role_id, &["orders:write".to_string()])
        .await
        .expect("grant orders:write to manager");
    rbac.assign_role(1, "manager")
        .await
        .expect("assign manager role to user 1");
    let effective = rbac
        .effective_user_permissions(1, None)
        .await
        .expect("effective permissions on postgres");
    assert!(
        effective.permissions.iter().any(|p| p == "orders:write"),
        "expected orders:write in {effective:?}"
    );

    let auth = Auth::with_all(
        Arc::new(provider),
        Arc::new(token_store),
        Arc::new(syathir::auth::LoginThrottler::default()),
        "test-jwt-secret-key-at-least-32-bytes-long-1234",
    );

    // 2. Prepare temp file for Range 206 streaming test
    let tmp_path = std::env::temp_dir().join(format!("syathir_range_{suffix}.txt"));
    std::fs::write(&tmp_path, b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ").expect("write range file");

    // 3. Shared state: idempotency hit counter + BroadcastHub + webhook secret
    let create_hits = Arc::new(AtomicUsize::new(0));
    let hub = Arc::new(BroadcastHub::new());
    let webhook_secret = format!("{}_{}", "whsec", "dGVzdC1zZWNyZXQta2V5LTMxLTMyLWJ5dGVz");
    let wh_cfg = StandardWebhookConfig::new(webhook_secret.clone())
        .with_replay_guard(Some(WebhookReplayGuard::new(300)));

    let idem_store = Arc::new(IdempotencyStore::new());

    let protected_orders = Router::new()
        .route(
            "/orders",
            post({
                let hits = create_hits.clone();
                move |user: syathir::auth::AuthUser, Json(payload): Json<Value>| {
                    let hits = hits.clone();
                    async move {
                        let count = hits.fetch_add(1, Ordering::SeqCst) + 1;
                        Json(json!({
                            "ok": true,
                            "user": user.email,
                            "call_count": count,
                            "item": payload["item"]
                        }))
                    }
                }
            }),
        )
        .layer(middleware::from_fn(idempotency_middleware))
        .layer(Extension(idem_store))
        .layer(middleware::from_fn(syathir::auth::require_permission(
            "orders:write",
        )))
        .layer(Extension(rbac));

    let webhook_router = Router::new()
        .route(
            "/webhooks/incoming",
            post(|body: axum::body::Bytes| async move { Json(json!({ "received": body.len() })) }),
        )
        .layer(middleware::from_fn_with_state(
            wh_cfg,
            verify_standard_webhook_middleware,
        ));

    let tmp_for_route = tmp_path.clone();
    let hub_for_sse = hub.clone();
    let app = Router::new()
        .nest("/auth", syathir::auth::routes::router())
        .merge(protected_orders)
        .merge(webhook_router)
        .route(
            "/download",
            get(move |headers: HeaderMap| {
                let p = tmp_for_route.clone();
                async move {
                    serve_file_with_range(&headers, &p, "text/plain", None)
                        .await
                        .expect("serve_file_with_range")
                }
            }),
        )
        .route(
            "/events/{channel}",
            get(sse_channel_handler).with_state(hub_for_sse),
        )
        .layer(middleware::from_fn(syathir::auth::bearer_auth))
        .layer(Extension(syathir::auth::RefreshTokenStore::new(
            Duration::from_secs(900),
            Duration::from_secs(86_400),
        )))
        .layer(Extension(auth));

    // 4. Bind REAL TCP listener
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind real tcp port");
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = HttpClient::new().allow_private_ips(true);

    // A. Real HTTP POST /auth/login -> access_token + auto-issued refresh_token
    let login_res = client
        .post(format!("{base}/auth/login"))
        .json(&json!({
            "email": "alice@syathir.test",
            "password": "Sup3rS3cret!2026"
        }))
        .send()
        .await
        .expect("POST /auth/login");
    assert_eq!(
        login_res.status(),
        200,
        "login body: {:?}",
        login_res.text_body()
    );
    let login_json: Value = login_res.json_body().expect("login json");
    let access_token = login_json["token"]
        .as_str()
        .expect("access token")
        .to_string();
    let refresh_token = login_json["refresh_token"]
        .as_str()
        .expect("auto-issued refresh_token")
        .to_string();

    // B. Real HTTP GET /auth/me with Bearer token
    let me_res = client
        .get(format!("{base}/auth/me"))
        .with_token(&access_token)
        .send()
        .await
        .expect("GET /auth/me");
    assert_eq!(me_res.status(), 200);
    let me_json: Value = me_res.json_body().expect("me json");
    assert_eq!(me_json["email"], "alice@syathir.test");

    // C. Real HTTP POST /auth/refresh (token rotation)
    let refresh_res = client
        .post(format!("{base}/auth/refresh"))
        .json(&json!({ "refresh_token": refresh_token }))
        .send()
        .await
        .expect("POST /auth/refresh");
    assert_eq!(
        refresh_res.status(),
        200,
        "refresh body: {:?}",
        refresh_res.text_body()
    );
    let refresh_json: Value = refresh_res.json_body().expect("refresh json");
    let rotated_token = refresh_json["access_token"]
        .as_str()
        .expect("rotated access token")
        .to_string();
    assert_ne!(rotated_token, access_token);

    // D. Real HTTP POST /orders: Auth + Idempotency (first call, replay, 422 payload mismatch)
    let idem_key = format!("idem-order-{suffix}");
    let ord1 = client
        .post(format!("{base}/orders"))
        .with_token(&rotated_token)
        .with_idempotency_key(&idem_key)
        .json(&json!({ "item": "lakban-bening" }))
        .send()
        .await
        .expect("POST /orders #1");
    assert_eq!(ord1.status(), 200, "orders #1 body: {:?}", ord1.text_body());
    let ord1_json: Value = ord1.json_body().unwrap();
    assert_eq!(ord1_json["call_count"], 1);

    let ord2 = client
        .post(format!("{base}/orders"))
        .with_token(&rotated_token)
        .with_idempotency_key(&idem_key)
        .json(&json!({ "item": "lakban-bening" }))
        .send()
        .await
        .expect("POST /orders #2 replay");
    assert_eq!(ord2.status(), 200);
    assert_eq!(ord2.header("idempotency-status"), Some("cached"));
    assert_eq!(create_hits.load(Ordering::SeqCst), 1);

    let ord3 = client
        .post(format!("{base}/orders"))
        .with_token(&rotated_token)
        .with_idempotency_key(&idem_key)
        .json(&json!({ "item": "DIFFERENT-PAYLOAD" }))
        .send()
        .await
        .expect("POST /orders #3 mismatch");
    assert_eq!(
        ord3.status(),
        422,
        "idempotency payload mismatch must return 422"
    );

    // E. Real HTTP Standard Webhooks: valid (200), replay (409), invalid sig (401)
    let wh_body = br#"{"event":"invoice.paid","amount":150000}"#;
    let wh_id = format!("msg_{suffix}");
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let sig = WebhookVerifier::sign_standard_webhook(&webhook_secret, &wh_id, now_secs, wh_body)
        .expect("sign standard webhook");

    let wh_ok = client
        .post(format!("{base}/webhooks/incoming"))
        .with_header("webhook-id", &wh_id)
        .with_header("webhook-timestamp", now_secs.to_string())
        .with_header("webhook-signature", &sig)
        .body(wh_body.to_vec())
        .send()
        .await
        .expect("webhook valid");
    assert_eq!(wh_ok.status(), 200, "wh_ok body: {:?}", wh_ok.text_body());

    let wh_replay = client
        .post(format!("{base}/webhooks/incoming"))
        .with_header("webhook-id", &wh_id)
        .with_header("webhook-timestamp", now_secs.to_string())
        .with_header("webhook-signature", &sig)
        .body(wh_body.to_vec())
        .send()
        .await
        .expect("webhook replay");
    assert_eq!(
        wh_replay.status(),
        409,
        "replayed webhook-id must return 409"
    );

    let wh_bad = client
        .post(format!("{base}/webhooks/incoming"))
        .with_header("webhook-id", format!("msg_bad_{suffix}"))
        .with_header("webhook-timestamp", now_secs.to_string())
        .with_header("webhook-signature", "v1,AAAAAAAAAAAAAAAA")
        .body(wh_body.to_vec())
        .send()
        .await
        .expect("webhook bad sig");
    assert_eq!(wh_bad.status(), 401);

    // F. Real HTTP Range: bytes=0-9 -> 206 Partial Content
    let range_res = client
        .get(format!("{base}/download"))
        .with_header("range", "bytes=0-9")
        .send()
        .await
        .expect("GET /download range");
    assert_eq!(range_res.status(), 206);
    assert_eq!(range_res.text_body(), "0123456789");

    // G. Real TCP SSE stream receiving live broadcasted event
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(addr)
            .await
            .expect("connect raw tcp for SSE");
        let req = format!(
            "GET /events/live-orders HTTP/1.1\r\nHost: {addr}\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.unwrap();

        let hub_pub = hub.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            hub_pub
                .publish(
                    "live-orders",
                    "order.created",
                    json!({ "order_no": "SO-9001" }),
                )
                .await;
        });

        let mut acc = String::new();
        let mut buf = [0u8; 1024];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(n)) =
                tokio::time::timeout(Duration::from_millis(400), stream.read(&mut buf)).await
            {
                if n == 0 {
                    break;
                }
                acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                if acc.contains("SO-9001") {
                    break;
                }
            }
        }
        assert!(
            acc.contains("text/event-stream") && acc.contains("SO-9001"),
            "expected live SSE event over TCP, got: {acc}"
        );
    }

    // H. Real PostgreSQL DatabaseTotpStore roundtrip
    let secret_b32 = Totp::generate_secret();
    let totp = Totp::new(&secret_b32).expect("init totp");
    let code = totp
        .generate_code_at_step(now_secs / 30)
        .expect("totp code");
    totp_store
        .save(
            1,
            UserTotpState {
                secret_base32: secret_b32,
                enabled: true,
                recovery_codes: vec!["sha256$salt$hash".into()],
            },
        )
        .await
        .expect("save totp to postgres");
    let loaded_totp = totp_store
        .load(1)
        .await
        .expect("load totp from postgres")
        .expect("totp present");
    assert!(loaded_totp.enabled);
    assert!(Totp::new(&loaded_totp.secret_base32)
        .expect("valid secret")
        .verify(&code));

    // Cleanup
    server_handle.abort();
    let _ = std::fs::remove_file(&tmp_path);
    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {users_table}, {totp_table}"),
        ))
        .await;
}

#[cfg(all(feature = "orm", feature = "postgres", feature = "services"))]
#[tokio::test]
async fn live_e2e_postgres_db_backed_services() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use std::time::Duration;
    use syathir::cache::Cache;
    use syathir::orm::{ConnectionTrait, Db, ReplicatedDb, Statement};
    use syathir::queue::DatabaseQueue;
    use syathir::schedule::{
        DatabaseScheduleStore, ScheduleDeadLetter, ScheduleRunRecord, ScheduleRunStatus,
        ScheduleStore,
    };
    use syathir::workflow::{DatabaseWorkflowStore, WorkflowState, WorkflowStore};
    use syathir::DatabaseCacheDriver;

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );

    // 1. DatabaseQueue on real PostgreSQL 18 (SKIP LOCKED, ack, fail, retry_failed)
    let q_table = format!("e2e_jobs_{suffix}");
    let dq = DatabaseQueue::new(db.conn.clone())
        .with_table(&q_table)
        .with_queue("e2e_pg");
    dq.ensure_table().await.expect("ensure pg queue table");
    let job_id = dq
        .push_payload("invoice.send", r#"{"id":42}"#, 1)
        .await
        .expect("push pg queue");
    let reserved = dq
        .pop_payload()
        .await
        .expect("pop pg queue")
        .expect("job popped");
    assert_eq!(reserved.id, job_id);
    dq.fail(&job_id, "simulated downstream 503", None)
        .await
        .expect("fail pg job to DLQ");
    let failed = dq.failed_jobs(10).await.expect("failed_jobs pg");
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].job_name, "invoice.send");
    assert!(dq.retry_failed(&job_id).await.expect("retry_failed pg"));
    let re_reserved = dq
        .pop_payload()
        .await
        .expect("re-pop pg")
        .expect("retried job popped");
    dq.ack(&re_reserved.id).await.expect("ack pg job");

    // 2. DatabaseCacheDriver on real PostgreSQL 18
    let c_table = format!("e2e_cache_{suffix}");
    let cache_driver = DatabaseCacheDriver::new(db.conn.clone()).with_table(&c_table);
    cache_driver
        .ensure_table()
        .await
        .expect("ensure pg cache table");
    let cache = Cache::new(std::sync::Arc::new(cache_driver));
    cache
        .set("k1", &"hello-pg", Duration::from_secs(60))
        .await
        .expect("pg cache set");
    assert_eq!(
        cache
            .get::<String>("k1")
            .await
            .expect("pg cache get")
            .as_deref(),
        Some("hello-pg")
    );
    assert_eq!(
        cache
            .increment("counter", 5, Duration::from_secs(60))
            .await
            .expect("pg cache incr 1"),
        5
    );
    assert_eq!(
        cache
            .increment("counter", 7, Duration::from_secs(60))
            .await
            .expect("pg cache incr 2"),
        12
    );

    // 3. DatabaseWorkflowStore on real PostgreSQL 18
    let wf_table = format!("e2e_wf_{suffix}");
    let wf_store = DatabaseWorkflowStore::from_db(&db)
        .with_table(&wf_table)
        .expect("valid wf table");
    wf_store
        .ensure_table()
        .await
        .expect("ensure pg workflow table");
    let wf_id = format!("wf-{suffix}");
    let mut wf_state = WorkflowState::new(&wf_id, "order_fulfillment");
    wf_state
        .completed_steps
        .insert("reserve_stock".into(), serde_json::json!({ "ok": true }));
    wf_store
        .save(&wf_state)
        .await
        .expect("save workflow on postgres");
    let loaded_wf = wf_store
        .load(&wf_id)
        .await
        .expect("load workflow on postgres")
        .expect("workflow exists");
    assert_eq!(loaded_wf.name, "order_fulfillment");

    // 4. DatabaseScheduleStore on real PostgreSQL 18 (runs + dead-letter replay)
    let runs_tbl = format!("e2e_sched_runs_{suffix}");
    let dlq_tbl = format!("e2e_sched_dlq_{suffix}");
    let sched_store = DatabaseScheduleStore::from_db(&db).with_tables(&runs_tbl, &dlq_tbl);
    sched_store
        .ensure_tables()
        .await
        .expect("ensure pg schedule tables");
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    sched_store
        .record_run(&ScheduleRunRecord {
            run_id: format!("run-{suffix}"),
            task_name: "nightly:sync".into(),
            attempt: 1,
            max_attempts: 3,
            status: ScheduleRunStatus::Succeeded,
            started_at_ms: now_ms,
            finished_at_ms: Some(now_ms + 12),
            duration_ms: Some(12),
            error: None,
            node_id: "node-1".into(),
            traceparent: None,
            baggage: None,
        })
        .await
        .expect("record schedule run on postgres");
    let runs = sched_store
        .list_runs(Some("nightly:sync"), 10)
        .await
        .expect("list runs on postgres");
    assert_eq!(runs.len(), 1);

    let dlq_id = format!("dlq-{suffix}");
    sched_store
        .record_dead_letter(&ScheduleDeadLetter {
            id: dlq_id.clone(),
            task_name: "nightly:sync".into(),
            trigger_desc: "0 0 * * *".into(),
            attempts: 3,
            max_attempts: 3,
            last_error: "upstream 502".into(),
            failed_at_ms: now_ms,
            traceparent: None,
            baggage: None,
            replayed_at_ms: None,
        })
        .await
        .expect("record schedule DLQ on postgres");
    assert!(sched_store
        .mark_dead_letter_replayed(&dlq_id, now_ms + 50)
        .await
        .expect("mark schedule DLQ replayed on postgres"));

    // 5. ReplicatedDb + QueryBuilder::count() with GROUP BY on real Postgres
    let rep = ReplicatedDb::with_replicas(db.clone(), vec![db.clone()]);
    let agg_table = format!("e2e_agg_{suffix}");
    db.conn
        .execute(Statement::from_string(
            backend,
            format!("CREATE TABLE {agg_table} (id BIGSERIAL PRIMARY KEY, category TEXT NOT NULL)"),
        ))
        .await
        .expect("create agg table");
    for cat in ["tape", "tape", "box", "box", "stretch"] {
        rep.write()
            .table(&agg_table)
            .insert(&[("category", cat.into())])
            .await
            .expect("insert via ReplicatedDb write");
    }
    let grouped_count = rep
        .read()
        .table(&agg_table)
        .select(&["category"])
        .group_by(&["category"])
        .count()
        .await
        .expect("GROUP BY count on real postgres");
    assert_eq!(
        grouped_count, 3,
        "3 distinct categories via GROUP BY subquery count"
    );

    // Cleanup
    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {q_table}, {c_table}, {wf_table}, {agg_table}, {runs_tbl}, {dlq_tbl}"),
        ))
        .await;
}

#[cfg(all(feature = "redis", feature = "services"))]
#[tokio::test]
async fn live_e2e_redis_queue_dlq_lua_and_pubsub_cluster() {
    let Ok(redis_url) = std::env::var("TEST_REDIS_URL") else {
        return;
    };

    use serde_json::json;
    use std::time::Duration;
    use syathir::http::realtime::BroadcastHub;
    use syathir::queue::RedisQueue;

    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );

    // 1. Real RedisQueue: push, reserve, ack, move_to_failed (Lua script!), failed_jobs, retry_failed
    let rq = RedisQueue::connect(&redis_url)
        .expect("connect RedisQueue")
        .with_prefix(format!("e2e:rq:{suffix}"))
        .with_queue("orders");

    let j1 = rq
        .push_payload("email.welcome", r#"{"user":1}"#, 1)
        .await
        .expect("redis queue push j1");
    let res1 = rq
        .pop_payload()
        .await
        .expect("redis queue pop j1")
        .expect("j1 popped");
    assert_eq!(res1.id, j1);
    rq.ack(&j1).await.expect("redis queue ack j1");

    let j2 = rq
        .push_payload("invoice.pdf", r#"{"inv":99}"#, 1)
        .await
        .expect("redis queue push j2");
    let res2 = rq
        .pop_payload()
        .await
        .expect("redis queue pop j2")
        .expect("j2 popped");
    assert_eq!(res2.id, j2);
    rq.dead_letter(&j2, "chrome headless timeout")
        .await
        .expect("redis dead_letter Lua script");

    let failed = rq.failed_jobs().await.expect("redis failed_jobs");
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].metadata.job_id, j2);
    assert_eq!(failed[0].job_name, "invoice.pdf");
    assert!(failed[0].error.contains("chrome headless timeout"));

    assert!(rq.retry_failed(&j2).await.expect("redis retry_failed"));
    let retried = rq
        .pop_payload()
        .await
        .expect("pop retried j2")
        .expect("j2 back in queue");
    assert_eq!(retried.id, j2);
    rq.ack(&j2).await.expect("ack retried j2");

    // 2. Real RedisBroadcastClusterDriver: multi-node Pub/Sub across 2 BroadcastHub instances
    let prefix = format!("e2e:bcast:{suffix}");
    let node_a = BroadcastHub::new().with_cluster(
        syathir::http::realtime::RedisBroadcastClusterDriver::new_with_node_id(
            &redis_url, "node-a",
        )
        .expect("redis cluster driver A")
        .with_prefix(&prefix),
    );
    let node_b = BroadcastHub::new().with_cluster(
        syathir::http::realtime::RedisBroadcastClusterDriver::new_with_node_id(
            &redis_url, "node-b",
        )
        .expect("redis cluster driver B")
        .with_prefix(&prefix),
    );

    let sub_handle = node_b.spawn_redis_subscriber_with_prefix(&redis_url, &prefix);
    let mut rx_b = node_b.subscribe("inventory").await;
    tokio::time::sleep(Duration::from_millis(250)).await;

    node_a
        .publish(
            "inventory",
            "stock.adjusted",
            json!({ "sku": "LKB-48", "qty": 120 }),
        )
        .await;

    let msg = tokio::time::timeout(Duration::from_secs(3), rx_b.recv())
        .await
        .expect("timeout waiting for cross-node Redis Pub/Sub message")
        .expect("channel recv");
    assert_eq!(msg.channel, "inventory");
    assert_eq!(msg.event, "stock.adjusted");
    assert_eq!(msg.data["sku"], "LKB-48");

    sub_handle.abort();
}

#[cfg(all(feature = "orm", feature = "mysql", feature = "services"))]
#[tokio::test]
async fn live_e2e_mariadb_custom_pk_cache_and_query_builder() {
    let Ok(mysql_url) = std::env::var("TEST_MYSQL_URL") else {
        return;
    };

    use std::time::Duration;
    use syathir::cache::Cache;
    use syathir::orm::{ConnectionTrait, Db, RowExt, Statement};
    use syathir::DatabaseCacheDriver;

    let db = Db::connect(&mysql_url)
        .await
        .expect("connect MariaDB/MySQL");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );

    // 1. Custom PK (`sku_id`, NOT `id`) insert_returning_row_with_pk on real MariaDB!
    let skus_table = format!("e2e_skus_{suffix}");
    db.conn
        .execute(Statement::from_string(
            backend,
            format!(
                "CREATE TABLE {skus_table} (
                    sku_id BIGINT AUTO_INCREMENT PRIMARY KEY,
                    code VARCHAR(64) NOT NULL UNIQUE,
                    category VARCHAR(64) NOT NULL,
                    stock BIGINT NOT NULL DEFAULT 0
                )"
            ),
        ))
        .await
        .expect("create custom-PK table on MariaDB");

    let row = db
        .table(&skus_table)
        .insert_returning_row_with_pk(
            &[
                ("code", "SKU-CUSTOM-01".into()),
                ("category", "packing".into()),
                ("stock", 50_i64.into()),
            ],
            "sku_id",
        )
        .await
        .expect("MySQL insert_returning_row_with_pk with custom PK sku_id");
    assert!(row.i64("sku_id").unwrap_or(0) > 0);
    assert_eq!(row.str("code").as_deref(), Some("SKU-CUSTOM-01"));

    // 2. Upsert + GROUP BY count on real MariaDB
    db.table(&skus_table)
        .upsert(
            &[
                ("code", "SKU-CUSTOM-01".into()),
                ("category", "packing".into()),
                ("stock", 75_i64.into()),
            ],
            &["code"],
            &["stock"],
        )
        .await
        .expect("MariaDB upsert");
    db.table(&skus_table)
        .insert(&[
            ("code", "SKU-CUSTOM-02".into()),
            ("category", "boxes".into()),
            ("stock", 10_i64.into()),
        ])
        .await
        .expect("MariaDB second insert");

    let grouped = db
        .table(&skus_table)
        .select(&["category"])
        .group_by(&["category"])
        .count()
        .await
        .expect("MariaDB GROUP BY count");
    assert_eq!(grouped, 2);

    // 3. DatabaseCacheDriver on real MariaDB (tests backtick-quoted `key` + transactional increment!)
    let cache_table = format!("e2e_mycache_{suffix}");
    let driver = DatabaseCacheDriver::new(db.conn.clone()).with_table(&cache_table);
    driver
        .ensure_table()
        .await
        .expect("ensure MariaDB cache table");
    let cache = Cache::new(std::sync::Arc::new(driver));
    cache
        .set("greeting", &"halo-mariadb", Duration::from_secs(60))
        .await
        .expect("MariaDB cache set");
    assert_eq!(
        cache
            .get::<String>("greeting")
            .await
            .expect("MariaDB cache get")
            .as_deref(),
        Some("halo-mariadb")
    );
    assert_eq!(
        cache
            .increment("hits", 3, Duration::from_secs(60))
            .await
            .expect("MariaDB cache increment 1"),
        3
    );
    assert_eq!(
        cache
            .increment("hits", 4, Duration::from_secs(60))
            .await
            .expect("MariaDB cache increment 2"),
        7
    );

    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {skus_table}, {cache_table}"),
        ))
        .await;
}

#[cfg(all(feature = "s3", feature = "http-client"))]
#[tokio::test]
async fn live_e2e_s3_rustfs_storage_full_lifecycle() {
    let Ok(endpoint) = std::env::var("TEST_S3_ENDPOINT") else {
        return;
    };
    let bucket = std::env::var("TEST_S3_BUCKET").unwrap_or_else(|_| "syathir-e2e".into());
    let access_key = std::env::var("TEST_S3_ACCESS_KEY").unwrap_or_else(|_| "syathiradmin".into());
    let secret_key = std::env::var("TEST_S3_SECRET_KEY").unwrap_or_else(|_| "syathirsecret".into());

    use std::time::Duration;
    use syathir::http::HttpClient;
    use syathir::storage::{Driver, S3Config, S3Driver};

    let cfg = S3Config::new(&bucket, "us-east-1", &access_key, &secret_key)
        .endpoint(&endpoint)
        .path_style(true);
    let s3 = S3Driver::new(cfg).expect("init S3Driver");

    let key = format!(
        "e2e/doc-{}.txt",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let payload = b"hello real S3 object storage!";

    // 1. put + exists + size + get
    s3.put(&key, payload).await.expect("S3 put");
    assert!(s3.exists(&key).await.expect("S3 exists"));
    assert_eq!(s3.size(&key).await.expect("S3 size"), payload.len() as u64);
    assert_eq!(s3.get(&key).await.expect("S3 get"), payload);

    // 2. put_stream + get_stream
    let stream_key = format!("{key}.stream");
    let stream_data = b"streamed-payload-chunk-0123456789".to_vec();
    s3.put_stream(
        &stream_key,
        Box::new(std::io::Cursor::new(stream_data.clone())),
    )
    .await
    .expect("S3 put_stream");
    assert_eq!(
        s3.get(&stream_key).await.expect("S3 get stream"),
        stream_data
    );

    // 3. list
    let listed = s3.list("e2e/").await.expect("S3 list");
    assert!(listed.iter().any(|k| k == &key), "listed keys: {listed:?}");

    // 4. presign_get -> real HTTP GET via HttpClient
    let client = HttpClient::new().allow_private_ips(true);
    let presigned_get = s3
        .temporary_url(&key, Duration::from_secs(120))
        .await
        .expect("S3 presign_get");
    let fetched = client
        .get(&presigned_get)
        .send()
        .await
        .expect("HTTP GET presigned URL");
    assert_eq!(fetched.status(), 200);
    assert_eq!(fetched.text_body(), "hello real S3 object storage!");

    // 5. presign_put -> real HTTP PUT via HttpClient -> verify via s3.get
    let upload_key = format!("{key}.presigned");
    let presigned_put = s3
        .temporary_upload_url(&upload_key, Duration::from_secs(120))
        .await
        .expect("S3 presign_put");
    let uploaded = client
        .put(&presigned_put)
        .body(b"uploaded-via-presigned-put".to_vec())
        .send()
        .await
        .expect("HTTP PUT presigned URL");
    assert!(
        (200..300).contains(&uploaded.status()),
        "presigned PUT status: {}",
        uploaded.status()
    );
    assert_eq!(
        s3.get(&upload_key).await.expect("get presigned upload"),
        b"uploaded-via-presigned-put"
    );

    // 6. delete + verify gone
    s3.delete(&key).await.expect("S3 delete");
    s3.delete(&stream_key).await.expect("S3 delete stream");
    s3.delete(&upload_key).await.expect("S3 delete presigned");
    assert!(!s3.exists(&key).await.expect("S3 exists after delete"));
}

#[cfg(all(feature = "smtp", feature = "http-client"))]
#[tokio::test]
async fn live_e2e_smtp_mailpit_real_delivery() {
    let Ok(host) = std::env::var("TEST_SMTP_HOST") else {
        return;
    };
    let port: u16 = std::env::var("TEST_SMTP_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(11025);
    let mailpit_api =
        std::env::var("TEST_MAILPIT_API").unwrap_or_else(|_| "http://127.0.0.1:18025".into());

    use serde_json::Value;
    use syathir::http::HttpClient;
    use syathir::mail::{Mail, SmtpConfig};

    let mailer = Mail::smtp(
        SmtpConfig::new(&host, port)
            .starttls(false)
            .from_address("billing@syathir.test")
            .from_name("Syathir Billing"),
    );

    let subject = format!(
        "Invoice #INV-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );

    mailer
        .to("customer@syathir.test")
        .subject(&subject)
        .text("Terima kasih, pembayaran sudah diterima.")
        .html("<h1>Pembayaran Diterima</h1><p>Terima kasih!</p>")
        .attach(
            "invoice.pdf",
            "application/pdf",
            b"%PDF-1.4 fake-pdf-bytes".to_vec(),
        )
        .send()
        .await
        .expect("real SMTP delivery to Mailpit");

    // Verify via Mailpit real HTTP API that the email & attachment actually landed!
    let client = HttpClient::new().allow_private_ips(true);
    let res = client
        .get(format!("{mailpit_api}/api/v1/messages"))
        .send()
        .await
        .expect("GET Mailpit messages API");
    assert_eq!(res.status(), 200);
    let body: Value = res.json_body().expect("Mailpit JSON");
    let messages = body["messages"].as_array().expect("messages array");
    let found = messages
        .iter()
        .find(|m| m["Subject"].as_str() == Some(subject.as_str()))
        .expect("sent email must appear in Mailpit inbox");
    assert_eq!(found["Attachments"].as_u64().unwrap_or(0), 1);
}

#[cfg(feature = "redis")]
#[tokio::test]
async fn live_e2e_real_websocket_rfc6455_and_redis_cluster() {
    let Ok(redis_url) = std::env::var("TEST_REDIS_URL") else {
        return;
    };

    use std::sync::Arc;
    use std::time::Duration;
    use syathir::http::realtime::ws::{
        compute_accept_key, decode_frame, read_frame, validate_handshake, write_frame,
        Message as WsMsg, WebSocketHub,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let prefix = format!("e2e:ws:{suffix}");

    // 1. Two independent WebSocketHub nodes wired via real Redis 8 Pub/Sub
    let hub_a = Arc::new(
        WebSocketHub::new().with_cluster(
            syathir::http::realtime::RedisBroadcastClusterDriver::new_with_node_id(
                &redis_url,
                "ws-node-a",
            )
            .expect("ws cluster A")
            .with_prefix(&prefix),
        ),
    );
    let hub_b = Arc::new(
        WebSocketHub::new().with_cluster(
            syathir::http::realtime::RedisBroadcastClusterDriver::new_with_node_id(
                &redis_url,
                "ws-node-b",
            )
            .expect("ws cluster B")
            .with_prefix(&prefix),
        ),
    );
    let sub_b = hub_b.spawn_redis_subscriber_with_prefix(&redis_url, &prefix);
    let (tx_b, mut rx_b) = tokio::sync::mpsc::channel::<WsMsg>(8);
    hub_b.connect("client-b", tx_b).await;
    hub_b.join("room-chat", "client-b").await;
    tokio::time::sleep(Duration::from_millis(250)).await;

    // 2. Real TCP server using Syathir's own RFC 6455 validate_handshake + read_frame + write_frame + WebSocketHub
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind WS TCP port");
    let addr = listener.local_addr().unwrap();
    let hub_a_srv = hub_a.clone();
    let srv = tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut req_buf = vec![0u8; 2048];
            let n = stream.read(&mut req_buf).await.unwrap_or(0);
            let req_str = String::from_utf8_lossy(&req_buf[..n]);
            let mut headers = axum::http::HeaderMap::new();
            for line in req_str.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':') {
                    if let (Ok(hn), Ok(hv)) = (
                        axum::http::header::HeaderName::from_bytes(k.trim().as_bytes()),
                        axum::http::header::HeaderValue::from_str(v.trim()),
                    ) {
                        headers.insert(hn, hv);
                    }
                }
            }
            let accept = validate_handshake(&headers).expect("validate_handshake");
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\n\
                 Upgrade: websocket\r\n\
                 Connection: Upgrade\r\n\
                 Sec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            stream.write_all(resp.as_bytes()).await.unwrap();
            if let Ok(Some(WsMsg::Text(txt))) = read_frame(&mut stream).await {
                let reply = format!("echo:{txt}");
                let _ = hub_a_srv
                    .broadcast("room-chat", WsMsg::Text(reply.clone()))
                    .await;
                let _ = write_frame(&mut stream, &WsMsg::Text(reply)).await;
            }
        }
    });

    // 3. Raw TCP RFC 6455 WebSocket client handshake + masked text frame
    let mut tcp = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect WS TCP");
    let ws_key = "dGhlIHNhbXBsZSBub25jZQ==";
    let handshake = format!(
        "GET /ws HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {ws_key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    tcp.write_all(handshake.as_bytes()).await.unwrap();

    let mut hdr_buf = vec![0u8; 1024];
    let n = tcp.read(&mut hdr_buf).await.unwrap();
    let hdr_str = String::from_utf8_lossy(&hdr_buf[..n]);
    let expected_accept = compute_accept_key(ws_key);
    assert!(
        hdr_str.contains("101 Switching Protocols") && hdr_str.contains(&expected_accept),
        "expected valid RFC 6455 101 handshake, got: {hdr_str}"
    );

    // Send a masked RFC 6455 client text frame ("hello-ws")
    let payload = b"hello-ws";
    let mask = [0x12u8, 0x34, 0x56, 0x78];
    let mut frame = vec![0x81u8, 0x80 | (payload.len() as u8)];
    frame.extend_from_slice(&mask);
    for (i, b) in payload.iter().enumerate() {
        frame.push(b ^ mask[i % 4]);
    }
    tcp.write_all(&frame).await.unwrap();

    // Read unmasked server frame back over TCP
    let mut resp_buf = vec![0u8; 256];
    let rn = tokio::time::timeout(Duration::from_secs(3), tcp.read(&mut resp_buf))
        .await
        .expect("timeout reading WS echo frame")
        .unwrap();
    let (decoded, _) = decode_frame(&resp_buf[..rn])
        .expect("valid server WS frame")
        .expect("complete server WS frame");
    assert_eq!(decoded, WsMsg::Text("echo:hello-ws".into()));

    // Verify Node B received the cross-node Redis Pub/Sub WS broadcast!
    let cross_node = tokio::time::timeout(Duration::from_secs(3), rx_b.recv())
        .await
        .expect("timeout waiting for Redis WS cluster broadcast")
        .expect("ws message on node B");
    assert_eq!(cross_node, WsMsg::Text("echo:hello-ws".into()));

    hub_b.disconnect("client-b").await;
    sub_b.abort();
    srv.abort();
}

#[cfg(all(feature = "redis", feature = "services", feature = "auth"))]
#[tokio::test]
async fn live_e2e_redis_client_kill_auto_reconnect_chaos() {
    let Ok(redis_url) = std::env::var("TEST_REDIS_URL") else {
        return;
    };

    use std::time::Duration;
    use syathir::auth::{RedisTokenStore, TokenStore};
    use syathir::cache::{CacheDriver, RedisDriver};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );

    // Warm up pooled connections on both RedisDriver and RedisTokenStore
    let cache = RedisDriver::connect(&redis_url)
        .expect("connect RedisDriver")
        .with_prefix(format!("e2e:chaos:{suffix}"));
    cache
        .set("alive", "yes", Duration::from_secs(60))
        .await
        .expect("initial set");
    assert_eq!(cache.get("alive").await.unwrap().as_deref(), Some("yes"));

    let tokens = RedisTokenStore::new(&redis_url)
        .expect("connect RedisTokenStore")
        .with_prefix(format!("e2e:chaostok:{suffix}"));
    let tok = tokens.issue("user:77").await.expect("issue token");
    assert_eq!(
        tokens.subject(&tok).await.unwrap().as_deref(),
        Some("user:77")
    );

    // Chaos: connect raw TCP RESP client and forcefully kill ALL normal client connections!
    let host_port = redis_url
        .trim_start_matches("redis://")
        .split('/')
        .next()
        .unwrap_or("127.0.0.1:16379");
    let mut killer = tokio::net::TcpStream::connect(host_port)
        .await
        .expect("connect killer socket to Redis");
    killer
        .write_all(b"*4\r\n$6\r\nCLIENT\r\n$4\r\nKILL\r\n$4\r\nTYPE\r\n$6\r\nnormal\r\n")
        .await
        .unwrap();
    let mut reply = [0u8; 64];
    let n = killer.read(&mut reply).await.unwrap();
    let reply_str = String::from_utf8_lossy(&reply[..n]);
    assert!(
        reply_str.starts_with(':'),
        "unexpected CLIENT KILL reply: {reply_str}"
    );
    drop(killer);
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Both drivers MUST transparently reset_conn() + retry and succeed with zero error!
    assert_eq!(
        cache
            .get("alive")
            .await
            .expect("RedisDriver::get after CLIENT KILL")
            .as_deref(),
        Some("yes")
    );
    assert_eq!(
        cache
            .increment("chaos_cnt", 10, Duration::from_secs(60))
            .await
            .expect("RedisDriver::increment after CLIENT KILL"),
        10
    );
    assert!(cache
        .delete("alive")
        .await
        .expect("RedisDriver::delete after CLIENT KILL"));
    assert_eq!(
        tokens
            .subject(&tok)
            .await
            .expect("RedisTokenStore::subject after CLIENT KILL")
            .as_deref(),
        Some("user:77")
    );
}

#[cfg(all(feature = "orm", feature = "postgres"))]
#[tokio::test]
async fn live_e2e_postgres_listen_notify_copy_and_advisory_lock_race() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use std::time::Duration;
    use syathir::orm::{
        pg_copy_csv_in, pg_copy_csv_out, pg_notify, ConnectionTrait, Db, Migration,
        PgEventListener, RustMigrator, Statement,
    };

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );

    // 1. Real LISTEN / NOTIFY over PostgreSQL 18
    let channel = format!("e2e_ch_{suffix}");
    let mut listener = PgEventListener::connect(&db)
        .await
        .expect("PgEventListener::connect");
    listener.listen(&channel).await.expect("LISTEN");
    pg_notify(&db, &channel, r#"{"event":"order.shipped","id":501}"#)
        .await
        .expect("pg_notify");
    let notif = tokio::time::timeout(Duration::from_secs(3), listener.recv())
        .await
        .expect("timeout waiting for pg_notify")
        .expect("recv pg_notify");
    assert_eq!(notif.channel, channel);
    assert!(notif.payload.contains("order.shipped"));

    // 2. Real COPY FROM STDIN & COPY TO STDOUT
    let copy_table = format!("e2e_copy_{suffix}");
    db.conn
        .execute(Statement::from_string(
            backend,
            format!("CREATE TABLE {copy_table} (sku TEXT NOT NULL, qty BIGINT NOT NULL)"),
        ))
        .await
        .expect("create copy table");
    let csv_in = b"sku,qty\nLKB-48,100\nLKB-72,250\n";
    let copied = pg_copy_csv_in(&db, &copy_table, &["sku", "qty"], csv_in, true)
        .await
        .expect("pg_copy_csv_in");
    assert_eq!(copied, 2);
    let csv_out = pg_copy_csv_out(&db, &copy_table, &["sku", "qty"], true)
        .await
        .expect("pg_copy_csv_out");
    let out_str = String::from_utf8_lossy(&csv_out);
    assert!(out_str.contains("LKB-48,100") && out_str.contains("LKB-72,250"));

    // 3. Concurrent Migrator::up race test (verifies pg_advisory_lock prevents race failure!)
    let mig_table = format!("e2e_adv_mig_{suffix}");
    let target_table = format!("e2e_adv_target_{suffix}");
    struct RaceMig(String);
    #[async_trait::async_trait]
    impl Migration for RaceMig {
        fn name(&self) -> &'static str {
            "20261215_e2e_advisory_race"
        }
        async fn up(&self, db: &Db) -> syathir::Result<()> {
            let b = db.conn.get_database_backend();
            db.conn
                .execute(Statement::from_string(
                    b,
                    format!("CREATE TABLE {} (id BIGSERIAL PRIMARY KEY)", self.0),
                ))
                .await
                .map_err(|e| syathir::SyathirError::Database(e.to_string()))?;
            Ok(())
        }
        async fn down(&self, db: &Db) -> syathir::Result<()> {
            let b = db.conn.get_database_backend();
            db.conn
                .execute(Statement::from_string(
                    b,
                    format!("DROP TABLE IF EXISTS {}", self.0),
                ))
                .await
                .map_err(|e| syathir::SyathirError::Database(e.to_string()))?;
            Ok(())
        }
    }

    let db1 = Db::connect(&pg_url).await.unwrap();
    let db2 = Db::connect(&pg_url).await.unwrap();
    let m1 = RustMigrator::new()
        .with_table(&mig_table)
        .add(RaceMig(target_table.clone()));
    let m2 = RustMigrator::new()
        .with_table(&mig_table)
        .add(RaceMig(target_table.clone()));

    let (r1, r2) = tokio::join!(m1.up(&db1), m2.up(&db2));
    let a1 = r1.expect("concurrent migrator 1 must not fail");
    let a2 = r2.expect("concurrent migrator 2 must not fail");
    assert_eq!(
        a1.len() + a2.len(),
        1,
        "exactly one container should apply the migration while the other waits on pg_advisory_lock"
    );

    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {copy_table}, {mig_table}, {target_table}"),
        ))
        .await;
}

#[cfg(feature = "meilisearch")]
#[tokio::test]
async fn live_e2e_meilisearch_live_container_full_lifecycle() {
    let Ok(host) = std::env::var("TEST_MEILISEARCH_URL") else {
        return;
    };
    let key = std::env::var("TEST_MEILISEARCH_KEY").ok();

    use serde_json::json;
    use std::time::Duration;
    use syathir::search::{MeilisearchEngine, SearchDocument, SearchEngine, SearchQuery};

    let engine = MeilisearchEngine::new(&host, key);
    let idx = format!(
        "e2e_products_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );

    // 1. Configure filterable & sortable attributes (waits for task internally)
    engine
        .configure_filterable_and_sortable(&idx, &["category", "price"], &["price"])
        .await
        .expect("meilisearch configure_filterable_and_sortable");

    // 2. Index real documents
    engine
        .index_documents(
            &idx,
            &[
                SearchDocument::new(
                    "1",
                    json!({ "id": "1", "title": "Lakban Bening 48mm", "category": "tape", "price": 12000 })
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
                SearchDocument::new(
                    "2",
                    json!({ "id": "2", "title": "Lakban Coklat 48mm", "category": "tape", "price": 10000 })
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
                SearchDocument::new(
                    "3",
                    json!({ "id": "3", "title": "Kardus Packing Besar", "category": "box", "price": 25000 })
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
            ],
        )
        .await
        .expect("meilisearch index_documents");

    // Poll briefly until Meilisearch finishes async indexing
    let mut hit_ids = Vec::new();
    for _ in 0..20 {
        let q = SearchQuery::new(&idx, "Lakban")
            .filter("category", "tape")
            .sort_asc("price");
        let res = engine.search(&q).await.expect("meilisearch search");
        if res.ids.len() == 2 {
            hit_ids = res.ids;
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert_eq!(hit_ids.len(), 2, "expected 2 filtered+sorted tape hits");
    assert_eq!(hit_ids[0], "2", "cheaper item (10000) must sort first");
    assert_eq!(hit_ids[1], "1");

    // 3. Delete document & verify cleanup
    engine
        .delete_documents(&idx, &["1".into(), "2".into(), "3".into()])
        .await
        .expect("meilisearch delete_documents");
}

#[cfg(all(feature = "services", feature = "http-client", feature = "oauth"))]
#[tokio::test]
async fn live_e2e_outgoing_webhook_retry_dual_secret_and_oidc_ssrf() {
    use axum::{
        body::Bytes,
        http::{HeaderMap, StatusCode},
        routing::post,
        Router,
    };
    use serde_json::json;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use syathir::auth::OAuth;
    use syathir::http::sign::WebhookVerifier;
    use syathir::notify::HttpWebhookChannel;

    // 1. Real TCP webhook receiver: returns 503 on attempt 1, verifies dual-secret Standard Webhooks sig on attempt 2!
    let new_secret = format!("{}_{}", "whsec", "bmV3LXNlY3JldC1rZXktMzItYnl0ZXMtbG9uZy0x");
    let old_secret = format!("{}_{}", "whsec", "b2xkLXNlY3JldC1rZXktMzItYnl0ZXMtbG9uZy0x");
    let new_secret_srv = new_secret.clone();
    let old_secret_srv = old_secret.clone();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_srv = attempts.clone();

    let app = Router::new().route(
        "/hook",
        post(move |headers: HeaderMap, body: Bytes| {
            let attempts = attempts_srv.clone();
            let new_secret = new_secret_srv.clone();
            let old_secret = old_secret_srv.clone();
            async move {
                let n = attempts.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    return StatusCode::SERVICE_UNAVAILABLE;
                }
                let id = headers
                    .get("webhook-id")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                let ts = headers
                    .get("webhook-timestamp")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                let sig = headers
                    .get("webhook-signature")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");

                let ts_num: u64 = ts.parse().unwrap_or(0);
                // Must verify under BOTH active secret AND rotated previous secret!
                let ok_new = WebhookVerifier::verify_standard_webhook(
                    &new_secret,
                    id,
                    ts_num,
                    &body,
                    sig,
                    300,
                )
                .unwrap_or(false);
                let ok_old = WebhookVerifier::verify_standard_webhook(
                    &old_secret,
                    id,
                    ts_num,
                    &body,
                    sig,
                    300,
                )
                .unwrap_or(false);
                if ok_new && ok_old {
                    StatusCode::OK
                } else {
                    StatusCode::UNAUTHORIZED
                }
            }
        }),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind webhook receiver");
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let ch = HttpWebhookChannel::new()
        .allow_private_ips(true)
        .with_signing_secrets(vec![new_secret, old_secret])
        .with_max_retries(2);

    let result = ch
        .deliver(
            &format!("http://{addr}/hook"),
            &json!({ "event": "shipment.delivered", "awb": "JNE-999" }),
            Some("shipment.delivered"),
        )
        .await
        .expect("outgoing webhook delivery must succeed after 503 retry");
    assert_eq!(result.status, 200);
    assert_eq!(result.attempts, 2);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    srv.abort();

    // 2. OAuth::discover_oidc SSRF guard must reject private/loopback issuers!
    let ssrf_err = OAuth::discover_oidc(
        "http://127.0.0.1:8080",
        "cid",
        "csec",
        "https://app.example.com/cb",
    )
    .await;
    assert!(
        ssrf_err.is_err(),
        "OAuth::discover_oidc must reject loopback/private IP issuer (SSRF protection)"
    );
}

#[cfg(all(feature = "orm", feature = "postgres", feature = "services"))]
#[tokio::test]
async fn live_e2e_worker_graceful_drain_on_real_postgres() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use std::time::Duration;
    use syathir::orm::{ConnectionTrait, Db, Statement};
    use syathir::queue::{signal_queue_restart, DatabaseQueue, JobRegistry, Queue, Worker};

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let q_table = format!("e2e_drain_jobs_{suffix}");
    let marker = std::env::temp_dir().join(format!("syathir_drain_marker_{suffix}"));

    let started = Arc::new(AtomicBool::new(false));
    let completed = Arc::new(AtomicBool::new(false));
    let started_job = started.clone();
    let completed_job = completed.clone();

    let reg = JobRegistry::new();
    reg.register("e2e.slow_drain", move |_payload| {
        let s = started_job.clone();
        let c = completed_job.clone();
        Box::pin(async move {
            s.store(true, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(350)).await;
            c.store(true, Ordering::SeqCst);
            Ok(())
        })
    });

    let dq = Arc::new(
        DatabaseQueue::new(db.conn.clone())
            .with_table(&q_table)
            .with_queue("drain_q")
            .with_registry(Arc::new(reg)),
    );
    dq.ensure_table().await.expect("ensure drain queue table");

    // Enqueue 2 jobs on real PostgreSQL 18
    dq.push_payload("e2e.slow_drain", r#"{"tag":"first"}"#, 1)
        .await
        .expect("push job 1");
    dq.push_payload("e2e.slow_drain", r#"{"tag":"second"}"#, 1)
        .await
        .expect("push job 2");

    let worker = Worker::new(dq.clone())
        .with_sleep_interval(Duration::from_millis(30))
        .with_restart_signal_file(&marker)
        .with_drain_timeout(Duration::from_secs(5));

    let worker_handle = tokio::spawn(async move { worker.run_until_shutdown().await });

    // Wait until job 1 is mid-flight, then trigger graceful restart/drain signal
    for _ in 0..40 {
        if started.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        started.load(Ordering::SeqCst),
        "worker should have started job 1"
    );
    signal_queue_restart(&marker).expect("signal graceful drain");

    // Worker must finish in-flight job 1 cleanly and exit without dropping it
    let res = tokio::time::timeout(Duration::from_secs(5), worker_handle)
        .await
        .expect("worker drain timed out")
        .expect("worker join");
    assert!(res.is_ok(), "worker exited cleanly: {res:?}");
    assert!(
        completed.load(Ordering::SeqCst),
        "in-flight job must have completed before exit"
    );

    // Job 2 must still be safely pending in PostgreSQL (zero job loss!)
    let stats = dq.stats().await.expect("queue stats after drain");
    assert_eq!(stats.in_flight, 0, "no stuck in-flight jobs after drain");
    assert_eq!(stats.failed, 0, "zero failed jobs");
    assert!(
        stats.pending <= 1,
        "remaining job safely pending: {stats:?}"
    );

    let _ = std::fs::remove_file(&marker);
    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {q_table}"),
        ))
        .await;
}
