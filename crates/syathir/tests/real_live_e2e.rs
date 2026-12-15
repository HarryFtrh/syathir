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
    feature = "database-auth",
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
        hash_password,
        rbac::DatabaseRbacStore,
        Auth, DatabaseTotpStore, DatabaseUserProvider, RedisTokenStore, Totp, TotpStore,
        UserTotpState,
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
    let webhook_secret = "whsec_dGVzdC1zZWNyZXQta2V5LTMxLTMyLWJ5dGVz".to_string();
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
        .layer(middleware::from_fn(syathir::auth::require_permission("orders:write")))
        .layer(Extension(rbac));

    let webhook_router = Router::new()
        .route(
            "/webhooks/incoming",
            post(|body: axum::body::Bytes| async move {
                Json(json!({ "received": body.len() }))
            }),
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
        .route("/events/{channel}", get(sse_channel_handler).with_state(hub_for_sse))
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
    assert_eq!(login_res.status(), 200, "login body: {:?}", login_res.text_body());
    let login_json: Value = login_res.json_body().expect("login json");
    let access_token = login_json["token"].as_str().expect("access token").to_string();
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
    assert_eq!(refresh_res.status(), 200, "refresh body: {:?}", refresh_res.text_body());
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
    assert_eq!(ord3.status(), 422, "idempotency payload mismatch must return 422");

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
    assert_eq!(wh_replay.status(), 409, "replayed webhook-id must return 409");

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
                .publish("live-orders", "order.created", json!({ "order_no": "SO-9001" }))
                .await;
        });

        let mut acc = String::new();
        let mut buf = [0u8; 1024];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(400), stream.read(&mut buf)).await {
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
    let code = totp.generate_code_at_step(now_secs / 30).expect("totp code");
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

#[cfg(all(
    feature = "orm",
    feature = "postgres",
    feature = "database-queue",
    feature = "database-cache",
    feature = "database-schedule"
))]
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
    dq.ack(&re_reserved.id)
        .await
        .expect("ack pg job");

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
        cache.get::<String>("k1").await.expect("pg cache get").as_deref(),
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
    assert_eq!(grouped_count, 3, "3 distinct categories via GROUP BY subquery count");

    // Cleanup
    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {q_table}, {c_table}, {wf_table}, {agg_table}, {runs_tbl}, {dlq_tbl}"),
        ))
        .await;
}

#[cfg(all(feature = "redis", feature = "redis-queue"))]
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
        syathir::http::realtime::RedisBroadcastClusterDriver::new_with_node_id(&redis_url, "node-a")
            .expect("redis cluster driver A")
            .with_prefix(&prefix),
    );
    let node_b = BroadcastHub::new().with_cluster(
        syathir::http::realtime::RedisBroadcastClusterDriver::new_with_node_id(&redis_url, "node-b")
            .expect("redis cluster driver B")
            .with_prefix(&prefix),
    );

    let sub_handle = node_b.spawn_redis_subscriber_with_prefix(&redis_url, &prefix);
    let mut rx_b = node_b.subscribe("inventory").await;
    tokio::time::sleep(Duration::from_millis(250)).await;

    node_a
        .publish("inventory", "stock.adjusted", json!({ "sku": "LKB-48", "qty": 120 }))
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

#[cfg(all(feature = "orm", feature = "mysql", feature = "database-cache"))]
#[tokio::test]
async fn live_e2e_mariadb_custom_pk_cache_and_query_builder() {
    let Ok(mysql_url) = std::env::var("TEST_MYSQL_URL") else {
        return;
    };

    use std::time::Duration;
    use syathir::cache::Cache;
    use syathir::orm::{ConnectionTrait, Db, RowExt, Statement};
    use syathir::DatabaseCacheDriver;

    let db = Db::connect(&mysql_url).await.expect("connect MariaDB/MySQL");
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

#[cfg(all(feature = "storage", feature = "s3", feature = "http-client"))]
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
    s3.put_stream(&stream_key, Box::new(std::io::Cursor::new(stream_data.clone())))
        .await
        .expect("S3 put_stream");
    assert_eq!(s3.get(&stream_key).await.expect("S3 get stream"), stream_data);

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

#[cfg(all(feature = "mail", feature = "smtp", feature = "http-client"))]
#[tokio::test]
async fn live_e2e_smtp_mailpit_real_delivery() {
    let Ok(host) = std::env::var("TEST_SMTP_HOST") else {
        return;
    };
    let port: u16 = std::env::var("TEST_SMTP_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(11025);
    let mailpit_api = std::env::var("TEST_MAILPIT_API")
        .unwrap_or_else(|_| "http://127.0.0.1:18025".into());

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
        .attach("invoice.pdf", "application/pdf", b"%PDF-1.4 fake-pdf-bytes".to_vec())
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
