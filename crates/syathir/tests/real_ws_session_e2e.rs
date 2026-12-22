//! Suite B: Real Protocol & Security E2E Tests.
//!
//! Covers:
//! - CORS real `OPTIONS` preflight (no `*` wildcard with credentials) & Security Headers
//! - Stateful Cookie Session regeneration & CSRF middleware (`403` without token, `200` with token)
//! - PostgreSQL 18 multi-tenant RLS (`SET LOCAL`) across 20 concurrent tasks sharing a small pool
//! - SQL Injection & Mass Assignment protection
//! - WebSocket 16-client room broadcast + slow-consumer bounded backpressure
//! - Streaming 16 MB upload/download on real RustFS S3 + `413 Payload Too Large`
//! - HTTP Compression (`gzip`), `ETag` / `If-None-Match` (`304`), & HTTP/1.1 Keep-Alive reuse

#[cfg(all(
    feature = "orm",
    feature = "postgres",
    feature = "auth",
    feature = "database-auth",
    feature = "http-client"
))]
#[tokio::test]
async fn suite_b_cors_preflight_security_headers_and_csrf_cookie_session() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use axum::{
        middleware,
        routing::{get, post},
        Extension, Json,
    };
    use serde_json::{json, Value};
    use std::sync::Arc;
    use syathir::auth::{
        hash_password, Auth, DatabaseTokenStore, DatabaseUserProvider, LoginThrottler,
    };
    use syathir::http::{csrf::csrf_middleware, App, HttpClient};
    use syathir::orm::{ConnectionTrait, Db, Statement};

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let users_table = format!("suite_b_users_{suffix}");
    let tokens_table = format!("suite_b_tokens_{suffix}");

    let provider = DatabaseUserProvider::new(db.conn.clone()).with_table(&users_table);
    provider.ensure_table().await.expect("ensure users table");
    let pwd_hash = hash_password("SecurePass!2026").unwrap();
    db.conn
        .execute(Statement::from_sql_and_values(
            backend,
            format!(
                "INSERT INTO {users_table} (email, password, name, role, is_active) \
                 VALUES ($1, $2, $3, $4, TRUE)"
            ),
            vec![
                "bob@syathir.test".into(),
                pwd_hash.into(),
                "Bob".into(),
                "user".into(),
            ],
        ))
        .await
        .expect("seed bob");

    let token_store = DatabaseTokenStore::new(Arc::new(db.conn.clone())).with_table(&tokens_table);
    token_store
        .ensure_table()
        .await
        .expect("ensure tokens table");
    let auth = Auth::with_all(
        Arc::new(provider),
        Arc::new(token_store),
        Arc::new(LoginThrottler::default()),
        "suite-b-jwt-secret-key-at-least-32-bytes-long-999",
    );

    let csrf_routes = axum::Router::new()
        .route("/csrf-init", get(|| async { Json(json!({ "ok": true })) }))
        .route(
            "/csrf-submit",
            post(|| async { Json(json!({ "submitted": true })) }),
        )
        .layer(middleware::from_fn(csrf_middleware));

    let app = App::new()
        .with_cors_origins(&["https://app.syathir.test"])
        .with_security_headers()
        .nest("/auth", syathir::auth::routes::router())
        .merge(csrf_routes)
        .layer(Extension(auth))
        .into_router();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1. Real OPTIONS preflight over raw TCP for allowed Origin
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "OPTIONS /csrf-submit HTTP/1.1\r\n\
             Host: {addr}\r\n\
             Origin: https://app.syathir.test\r\n\
             Access-Control-Request-Method: POST\r\n\
             Access-Control-Request-Headers: content-type, csrf-token\r\n\
             Connection: close\r\n\r\n"
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let resp = String::from_utf8_lossy(&buf).to_ascii_lowercase();
        assert!(
            resp.contains("access-control-allow-origin: https://app.syathir.test"),
            "allowed origin must be reflected explicitly, got:\n{resp}"
        );
        assert!(
            !resp.contains("access-control-allow-origin: *"),
            "must NEVER leak wildcard * when credentials are enabled"
        );
    }

    // 2. Real OPTIONS preflight for untrusted Origin -> must NOT reflect evil origin
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "OPTIONS /csrf-submit HTTP/1.1\r\n\
             Host: {addr}\r\n\
             Origin: https://evil.attacker.test\r\n\
             Access-Control-Request-Method: POST\r\n\
             Connection: close\r\n\r\n"
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let resp = String::from_utf8_lossy(&buf).to_ascii_lowercase();
        assert!(
            !resp.contains("https://evil.attacker.test"),
            "untrusted origin must not be reflected in CORS headers"
        );
    }

    let client = HttpClient::new().allow_private_ips(true);

    // 3. CSRF + Security headers: GET issues CSRF cookie, POST without token -> 403, POST with matching token -> 200
    let init_res = client
        .get(format!("{base}/csrf-init"))
        .send()
        .await
        .unwrap();
    assert_eq!(init_res.status(), 200);
    assert_eq!(init_res.header("x-content-type-options"), Some("nosniff"));
    let csrf_cookie = init_res
        .header("set-cookie")
        .expect("GET must issue CSRF cookie");
    let csrf_token = csrf_cookie
        .split(';')
        .next()
        .unwrap()
        .split_once('=')
        .unwrap()
        .1
        .to_string();

    let blocked = client
        .post(format!("{base}/csrf-submit"))
        .json(&json!({ "x": 1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        blocked.status(),
        403,
        "POST without CSRF token must be rejected 403"
    );

    let allowed = client
        .post(format!("{base}/csrf-submit"))
        .with_header("cookie", format!("_syathir_csrf={csrf_token}"))
        .with_header("csrf-token", &csrf_token)
        .json(&json!({ "x": 1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        allowed.status(),
        200,
        "POST with valid CSRF token must succeed 200"
    );

    // 4. Stateful Cookie Session attributes + Session Regeneration (no session fixation)
    let login1 = client
        .post(format!("{base}/auth/login"))
        .json(&json!({ "email": "bob@syathir.test", "password": "SecurePass!2026" }))
        .send()
        .await
        .unwrap();
    assert_eq!(login1.status(), 200);
    let sc1 = login1
        .header("set-cookie")
        .expect("login must set session cookie")
        .to_string();
    assert!(
        sc1.contains("HttpOnly"),
        "session cookie must be HttpOnly: {sc1}"
    );
    assert!(
        sc1.contains("SameSite="),
        "session cookie must set SameSite: {sc1}"
    );
    let tok1 = login1.json_body::<Value>().unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let login2 = client
        .post(format!("{base}/auth/login"))
        .json(&json!({ "email": "bob@syathir.test", "password": "SecurePass!2026" }))
        .send()
        .await
        .unwrap();
    assert_eq!(login2.status(), 200);
    let tok2 = login2.json_body::<Value>().unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(
        tok1, tok2,
        "re-login must regenerate a brand new session token"
    );

    srv.abort();
    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {users_table}, {tokens_table}"),
        ))
        .await;
}

#[cfg(all(feature = "orm", feature = "postgres"))]
#[tokio::test]
async fn suite_b_postgres_rls_multi_tenant_pool_isolation_20x_parallel() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use syathir::orm::{ConnectionTrait, Db, DbOptions, Statement};

    let admin_db = Db::connect(&pg_url).await.expect("connect admin postgres");
    let backend = admin_db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let tbl = format!("suite_b_rls_{suffix}");
    let role = format!("rls_app_{suffix}");

    // Create non-superuser role + RLS-enforced table (superusers bypass RLS in Postgres!)
    admin_db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("CREATE ROLE {role} LOGIN PASSWORD 'rls_pass' NOSUPERUSER NOBYPASSRLS"),
        ))
        .await
        .expect("create non-superuser role");
    admin_db
        .conn
        .execute(Statement::from_string(
            backend,
            format!(
                "CREATE TABLE {tbl} (id BIGSERIAL PRIMARY KEY, tenant_id TEXT NOT NULL, secret TEXT NOT NULL)"
            ),
        ))
        .await
        .expect("create rls table");
    admin_db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("GRANT SELECT, INSERT ON {tbl} TO {role}"),
        ))
        .await
        .unwrap();
    admin_db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("ALTER TABLE {tbl} ENABLE ROW LEVEL SECURITY"),
        ))
        .await
        .unwrap();
    admin_db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("ALTER TABLE {tbl} FORCE ROW LEVEL SECURITY"),
        ))
        .await
        .unwrap();
    admin_db
        .conn
        .execute(Statement::from_string(
            backend,
            format!(
                "CREATE POLICY tenant_iso ON {tbl} \
                 USING (tenant_id = current_setting('app.tenant_id', true))"
            ),
        ))
        .await
        .unwrap();

    admin_db
        .conn
        .execute(Statement::from_string(
            backend,
            format!(
                "INSERT INTO {tbl} (tenant_id, secret) VALUES \
                 ('tenant-alpha', 'ALPHA-ONLY-SECRET'), \
                 ('tenant-beta', 'BETA-ONLY-SECRET')"
            ),
        ))
        .await
        .unwrap();

    // Connect as non-superuser with tiny pool (max_connections = 3) to force aggressive connection reuse!
    let rls_url = pg_url.replace("syathir:syathir_test@", &format!("{role}:rls_pass@"));
    let pool_cfg = DbOptions {
        max_connections: 3,
        ..DbOptions::default()
    };
    let app_db = Db::connect_with(&rls_url, pool_cfg)
        .await
        .expect("connect as non-superuser RLS role");

    let mut handles = Vec::new();
    for i in 0..20usize {
        let db = app_db.clone();
        let tbl = tbl.clone();
        let tenant = if i % 2 == 0 {
            "tenant-alpha"
        } else {
            "tenant-beta"
        };
        let expected_secret = if i % 2 == 0 {
            "ALPHA-ONLY-SECRET"
        } else {
            "BETA-ONLY-SECRET"
        };
        handles.push(tokio::spawn(async move {
            let tx = db.begin().await.expect("begin RLS tx");
            let tb = tx.get_database_backend();
            tx.execute(Statement::from_sql_and_values(
                tb,
                "SELECT set_config('app.tenant_id', $1, true)",
                vec![tenant.into()],
            ))
            .await
            .expect("SET LOCAL app.tenant_id");
            let rows = tx
                .query_all(Statement::from_string(
                    tb,
                    format!("SELECT secret FROM {tbl}"),
                ))
                .await
                .expect("query RLS rows");
            assert_eq!(rows.len(), 1, "tenant {tenant} must see strictly 1 row");
            let val: String = rows[0].try_get("", "secret").unwrap();
            assert_eq!(val, expected_secret, "ZERO cross-tenant leakage allowed!");
            tx.commit().await.unwrap();
        }));
    }
    for h in handles {
        h.await.unwrap();
    }

    drop(app_db);
    let _ = admin_db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {tbl}"),
        ))
        .await;
    let _ = admin_db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP ROLE IF EXISTS {role}"),
        ))
        .await;
}

#[cfg(all(feature = "orm", feature = "postgres"))]
#[tokio::test]
async fn suite_b_sql_injection_and_mass_assignment_protection() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use syathir::orm::{ConnectionTrait, Db, Statement};

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let tbl = format!("suite_b_sqli_{suffix}");
    db.conn
        .execute(Statement::from_string(
            backend,
            format!("CREATE TABLE {tbl} (id BIGSERIAL PRIMARY KEY, name TEXT NOT NULL)"),
        ))
        .await
        .unwrap();
    db.table(&tbl)
        .insert(&[("name", "alice".into())])
        .await
        .unwrap();

    // 1. Parameterized SQLi value must be treated strictly as literal string (returns 0 rows, does not drop table)
    let sqli_val = "' OR '1'='1'; DROP TABLE users; --";
    let cnt = db
        .table(&tbl)
        .where_eq("name", sqli_val)
        .count()
        .await
        .expect("parameterized where_eq");
    assert_eq!(cnt, 0);

    // 2. Malicious column / order_by / table identifiers must be rejected by validator
    assert!(
        db.table(&tbl)
            .order_asc("name; DROP TABLE users;--")
            .rows()
            .await
            .is_err(),
        "malicious order_by identifier must be rejected"
    );
    assert!(
        db.table("users; DROP TABLE users;--")
            .count()
            .await
            .is_err(),
        "malicious table identifier must be rejected"
    );

    // 3. Mass-assignment protection via #[serde(deny_unknown_fields)]
    #[derive(Debug, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct UpdateProfileDto {
        #[allow(dead_code)]
        display_name: String,
    }
    let hostile_json = r#"{"display_name":"Bob","is_admin":true,"role_id":1}"#;
    assert!(
        serde_json::from_str::<UpdateProfileDto>(hostile_json).is_err(),
        "mass-assignment of is_admin/role_id must be rejected"
    );

    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {tbl}"),
        ))
        .await;
}

#[tokio::test]
async fn suite_b_websocket_16_clients_broadcast_and_slow_consumer_backpressure() {
    use std::time::{Duration, Instant};
    use syathir::http::realtime::ws::{Message as WsMsg, WebSocketHub};

    let hub = WebSocketHub::new();

    // 15 fast consumers (capacity 32)
    let mut fast_rxs = Vec::new();
    for i in 0..15usize {
        let (tx, rx) = tokio::sync::mpsc::channel::<WsMsg>(32);
        let id = format!("fast-{i}");
        hub.connect(&id, tx).await;
        hub.join("ticker", &id).await;
        fast_rxs.push(rx);
    }

    // 1 deliberately STUCK slow consumer (capacity 2, NEVER drains!)
    let (slow_tx, _slow_rx) = tokio::sync::mpsc::channel::<WsMsg>(2);
    hub.connect("slow-stuck", slow_tx).await;
    hub.join("ticker", "slow-stuck").await;

    // Broadcast 20 messages -> must complete almost instantaneously without blocking on slow-stuck!
    let t0 = Instant::now();
    for seq in 0..20usize {
        let _ = hub
            .broadcast("ticker", WsMsg::Text(format!("tick-{seq}")))
            .await;
    }
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "slow consumer must NOT block hub broadcast (took {:?})",
        t0.elapsed()
    );

    // Every single one of the 15 fast consumers must receive all 20 messages intact
    for (idx, mut rx) in fast_rxs.into_iter().enumerate() {
        let mut received = 0usize;
        while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(50), rx.recv()).await {
            received += 1;
        }
        assert_eq!(received, 20, "fast client {idx} missed messages");
    }
}

#[cfg(all(feature = "storage", feature = "s3", feature = "http-client"))]
#[tokio::test]
async fn suite_b_large_16mb_stream_upload_to_s3_and_413_payload_limit() {
    let Ok(endpoint) = std::env::var("TEST_S3_ENDPOINT") else {
        return;
    };
    let bucket = std::env::var("TEST_S3_BUCKET").unwrap_or_else(|_| "syathir-prod-e2e".into());
    let access_key = std::env::var("TEST_S3_ACCESS_KEY").unwrap_or_else(|_| "syathiradmin".into());
    let secret_key = std::env::var("TEST_S3_SECRET_KEY").unwrap_or_else(|_| "syathirsecret".into());

    use axum::{body::Bytes, extract::DefaultBodyLimit, routing::post, Router};
    use syathir::http::HttpClient;
    use syathir::storage::{Driver, S3Config, S3Driver};
    use tokio::io::AsyncReadExt;

    // 1. Real TCP server enforcing 64 KiB body limit -> 128 KiB POST must return 413 Payload Too Large!
    let app = Router::new()
        .route(
            "/upload",
            post(|body: Bytes| async move { format!("{}", body.len()) }),
        )
        .layer(DefaultBodyLimit::max(64 * 1024));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = HttpClient::new().allow_private_ips(true);
    let oversized = vec![b'X'; 128 * 1024];
    let res_413 = client
        .post(format!("http://{addr}/upload"))
        .body(oversized)
        .send()
        .await
        .expect("POST oversized payload");
    assert_eq!(
        res_413.status(),
        413,
        "oversized body must return 413 Payload Too Large"
    );
    srv.abort();

    // 2. Real 16 MB streaming upload & streaming download on RustFS S3
    let cfg = S3Config::new(&bucket, "us-east-1", &access_key, &secret_key)
        .endpoint(&endpoint)
        .path_style(true);
    let s3 = S3Driver::new(cfg).expect("S3Driver");
    let key = format!(
        "suite_b/large16m-{}.bin",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );

    const SIZE_16MB: usize = 16 * 1024 * 1024;
    let payload: Vec<u8> = (0..SIZE_16MB).map(|i| (i % 251) as u8).collect();
    s3.put_stream(&key, Box::new(std::io::Cursor::new(payload.clone())))
        .await
        .expect("S3 16MB put_stream");

    let mut reader = s3.get_stream(&key).await.expect("S3 16MB get_stream");
    let mut downloaded = Vec::with_capacity(SIZE_16MB);
    reader
        .read_to_end(&mut downloaded)
        .await
        .expect("read 16MB stream");
    assert_eq!(downloaded.len(), SIZE_16MB);
    assert_eq!(
        downloaded, payload,
        "16MB streamed bytes must match bit-for-bit"
    );

    s3.delete(&key).await.expect("cleanup 16MB object");
}

#[tokio::test]
async fn suite_b_http_compression_etag_304_and_keep_alive() {
    use axum::middleware;
    use syathir::http::{etag::etag_middleware, App};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let payload = "syathir-compression-test-payload-".repeat(64);
    let p_clone = payload.clone();
    let app = App::new()
        .with_compression()
        .get("/asset", move || {
            let body = p_clone.clone();
            async move { body }
        })
        .layer(middleware::from_fn(etag_middleware))
        .into_router();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1. Real TCP request with Accept-Encoding: gzip -> verify gzip + ETag header
    let etag = {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET /asset HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let head_end = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP header separator");
        let head = String::from_utf8_lossy(&buf[..head_end]);
        let head_lower = head.to_ascii_lowercase();
        assert!(head_lower.contains("200 ok"), "expected 200 OK:\n{head}");
        assert!(
            head_lower.contains("content-encoding: gzip"),
            "expected gzip compression:\n{head}"
        );
        head.lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("etag") {
                    Some(v.trim().to_string())
                } else {
                    None
                }
            })
            .expect("ETag header must be present")
    };

    // 2. Conditional GET with Accept-Encoding: gzip + If-None-Match -> 304 Not Modified!
    {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET /asset HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nIf-None-Match: {etag}\r\nConnection: close\r\n\r\n"
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let resp = String::from_utf8_lossy(&buf);
        assert!(
            resp.starts_with("HTTP/1.1 304"),
            "expected 304 Not Modified, got:\n{resp}"
        );
    }

    // 3. Single TCP socket HTTP/1.1 Keep-Alive reuse for 3 sequential requests
    {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        for i in 0..3 {
            let conn = if i == 2 { "close" } else { "keep-alive" };
            let req = format!("GET /asset HTTP/1.1\r\nHost: {addr}\r\nConnection: {conn}\r\n\r\n");
            s.write_all(req.as_bytes()).await.unwrap();
            let mut chunk = vec![0u8; 4096];
            let n = s.read(&mut chunk).await.unwrap();
            let resp = String::from_utf8_lossy(&chunk[..n]);
            assert!(
                resp.starts_with("HTTP/1.1 200 OK"),
                "keep-alive request #{i} failed:\n{resp}"
            );
        }
    }

    srv.abort();
}

#[cfg(all(
    feature = "orm",
    feature = "postgres",
    feature = "auth",
    feature = "database-auth",
    feature = "http-client"
))]
#[tokio::test]
async fn suite_b_cookie_only_session_auth_csrf_and_logout_revocation() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use axum::{
        middleware,
        routing::{get, post},
        Extension, Json,
    };
    use serde_json::json;
    use std::sync::Arc;
    use syathir::auth::{
        bearer_auth, hash_password, Auth, AuthUser, DatabaseTokenStore, DatabaseUserProvider,
        LoginThrottler,
    };
    use syathir::http::{csrf::csrf_middleware, App, HttpClient};
    use syathir::orm::{ConnectionTrait, Db, Statement};

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let users_table = format!("suite_b_ck_users_{suffix}");
    let tokens_table = format!("suite_b_ck_tokens_{suffix}");

    let provider = DatabaseUserProvider::new(db.conn.clone()).with_table(&users_table);
    provider.ensure_table().await.expect("ensure users table");
    let pwd_hash = hash_password("CookiePass!2026").unwrap();
    db.conn
        .execute(Statement::from_sql_and_values(
            backend,
            format!(
                "INSERT INTO {users_table} (email, password, name, role, is_active) \
                 VALUES ($1, $2, $3, $4, TRUE)"
            ),
            vec![
                "cookie@syathir.test".into(),
                pwd_hash.into(),
                "Cookie User".into(),
                "user".into(),
            ],
        ))
        .await
        .expect("seed cookie user");

    let token_store = DatabaseTokenStore::new(Arc::new(db.conn.clone())).with_table(&tokens_table);
    token_store
        .ensure_table()
        .await
        .expect("ensure tokens table");
    let auth = Auth::with_all(
        Arc::new(provider),
        Arc::new(token_store),
        Arc::new(LoginThrottler::default()),
        "suite-b-cookie-secret-key-at-least-32-bytes-long-777",
    );

    let csrf_protected = axum::Router::new()
        .route("/csrf-seed", get(|| async { Json(json!({ "ok": true })) }))
        .route(
            "/csrf-action",
            post(|AuthUser(user): AuthUser| async move {
                Json(json!({ "actor": user.email, "ok": true }))
            }),
        )
        .layer(middleware::from_fn(csrf_middleware));

    let app = App::new()
        .nest("/auth", syathir::auth::routes::router())
        .merge(csrf_protected)
        .layer(middleware::from_fn(bearer_auth))
        .layer(Extension(auth))
        .into_router();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = HttpClient::new().allow_private_ips(true);

    // 1. Login -> capture ONLY the Set-Cookie session pair (no Authorization Bearer header!)
    let login = client
        .post(format!("{base}/auth/login"))
        .json(&json!({ "email": "cookie@syathir.test", "password": "CookiePass!2026" }))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 200);
    let session_cookie_kv = login
        .header("set-cookie")
        .expect("login must set session cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // 2. GET /auth/me using ONLY Cookie header -> 200 OK
    let me = client
        .get(format!("{base}/auth/me"))
        .with_header("cookie", &session_cookie_kv)
        .send()
        .await
        .unwrap();
    assert_eq!(
        me.status(),
        200,
        "Cookie-only auth on /auth/me must succeed"
    );
    assert_eq!(
        me.json_body::<serde_json::Value>().unwrap()["email"],
        "cookie@syathir.test"
    );

    // 3. Obtain CSRF cookie, verify POST /csrf-action fails 403 without header & succeeds 200 with both cookies + header
    let seed = client
        .get(format!("{base}/csrf-seed"))
        .send()
        .await
        .unwrap();
    let csrf_kv = seed
        .header("set-cookie")
        .expect("CSRF cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let csrf_val = csrf_kv.split_once('=').unwrap().1.to_string();
    let combined_cookies = format!("{session_cookie_kv}; {csrf_kv}");

    let no_csrf = client
        .post(format!("{base}/csrf-action"))
        .with_header("cookie", &combined_cookies)
        .send()
        .await
        .unwrap();
    assert_eq!(no_csrf.status(), 403, "missing CSRF header must return 403");

    let with_csrf = client
        .post(format!("{base}/csrf-action"))
        .with_header("cookie", &combined_cookies)
        .with_header("csrf-token", &csrf_val)
        .send()
        .await
        .unwrap();
    assert_eq!(
        with_csrf.status(),
        200,
        "Cookie-only auth + valid CSRF must return 200"
    );
    assert_eq!(
        with_csrf.json_body::<serde_json::Value>().unwrap()["actor"],
        "cookie@syathir.test"
    );

    // 4. Logout using Cookie -> subsequent GET /auth/me with old cookie MUST return 401 Unauthorized!
    let logout = client
        .post(format!("{base}/auth/logout"))
        .with_header("cookie", &session_cookie_kv)
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), 200);

    let after_logout = client
        .get(format!("{base}/auth/me"))
        .with_header("cookie", &session_cookie_kv)
        .send()
        .await
        .unwrap();
    assert_eq!(
        after_logout.status(),
        401,
        "revoked session cookie must be rejected 401 after logout"
    );

    srv.abort();
    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {users_table}, {tokens_table}"),
        ))
        .await;
}

#[cfg(all(unix, feature = "http-client"))]
#[tokio::test]
async fn suite_b_sustained_load_2000_requests_rss_and_fd_leak_check() {
    use axum::{routing::get, Json};
    use serde_json::json;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::time::{Duration, Instant};
    use syathir::http::{App, HttpClient};

    fn open_fd_count() -> usize {
        std::fs::read_dir("/proc/self/fd")
            .map(|rd| rd.count())
            .unwrap_or(0)
    }

    fn rss_kib() -> usize {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines().find_map(|l| {
                    l.strip_prefix("VmRSS:")
                        .and_then(|v| v.split_whitespace().next())
                        .and_then(|n| n.parse::<usize>().ok())
                })
            })
            .unwrap_or(0)
    }

    let app = App::new()
        .with_security_headers()
        .with_compression()
        .merge(axum::Router::new().route(
            "/ping",
            get(|| async { Json(json!({ "ok": true, "service": "syathir" })) }),
        ))
        .into_router();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/ping");
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Warm up connection pool & allocator
    let client = HttpClient::new().allow_private_ips(true);
    for _ in 0..20 {
        assert_eq!(client.get(&url).send().await.unwrap().status(), 200);
    }

    let fd_before = open_fd_count();
    let rss_before = rss_kib();
    let t0 = Instant::now();

    // 2,000 real TCP HTTP requests across 32 concurrent workers (64 * 32 = 2,048 requests)
    const WORKERS: usize = 32;
    const PER_WORKER: usize = 64;
    let ok_count = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::with_capacity(WORKERS);
    for _ in 0..WORKERS {
        let c = client.clone();
        let u = url.clone();
        let ok = ok_count.clone();
        handles.push(tokio::spawn(async move {
            for _ in 0..PER_WORKER {
                let res = c.get(&u).send().await.expect("soak HTTP request");
                if res.status() == 200 {
                    ok.fetch_add(1, Ordering::Relaxed);
                }
            }
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
    let elapsed = t0.elapsed();
    let total = WORKERS * PER_WORKER;
    assert_eq!(
        ok_count.load(Ordering::SeqCst),
        total,
        "100% of {total} concurrent HTTP requests must succeed"
    );

    // Drop client pool so keep-alive sockets close, then verify zero FD & RSS leaks
    drop(client);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let fd_after = open_fd_count();
    let rss_after = rss_kib();
    let rps = (total as f64) / elapsed.as_secs_f64().max(0.001);
    let fd_delta = fd_after.saturating_sub(fd_before);
    let rss_delta_mb = rss_after.saturating_sub(rss_before) / 1024;

    println!(
        "SOAK RESULT: {total} reqs in {:.2}s ({:.0} req/s) | FD: {fd_before} -> {fd_after} (+{fd_delta}) | RSS: {}MB -> {}MB (+{rss_delta_mb}MB)",
        elapsed.as_secs_f64(),
        rps,
        rss_before / 1024,
        rss_after / 1024
    );
    assert!(
        fd_delta < 64,
        "possible FD leak detected: {fd_before} -> {fd_after} (+{fd_delta})"
    );
    assert!(
        rss_delta_mb < 64,
        "possible RSS memory leak detected: +{rss_delta_mb} MB over {total} requests"
    );

    srv.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn suite_b_real_tls_http2_alpn_via_caddy() {
    if std::env::var("TEST_CADDY_HTTP2").ok().as_deref() != Some("1") {
        return;
    }

    use axum::{routing::get, Json};
    use serde_json::json;
    use std::time::Duration;
    use syathir::http::App;

    let app = App::new()
        .with_security_headers()
        .with_compression()
        .merge(axum::Router::new().route(
            "/h2-check",
            get(|| async { Json(json!({ "protocol": "http2-tls", "ok": true })) }),
        ))
        .into_router();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:18995")
        .await
        .expect("bind backend port 18995 for Caddy");
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Wait briefly for Caddy to accept TLS connections on 18443
    let mut output_str = String::new();
    for _ in 0..25 {
        let out = tokio::process::Command::new("curl")
            .args([
                "-sS",
                "-i",
                "-k",
                "--http2",
                "-H",
                "Accept-Encoding: br, gzip",
                "https://localhost:18443/h2-check",
            ])
            .output()
            .await
            .expect("run curl --http2");
        if out.status.success() {
            output_str = String::from_utf8_lossy(&out.stdout).to_string();
            if output_str.contains("HTTP/2 200") {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    assert!(
        output_str.contains("HTTP/2 200"),
        "expected real TLS HTTP/2 200 via Caddy, got:\n{output_str}"
    );
    assert!(
        output_str
            .to_ascii_lowercase()
            .contains("x-content-type-options: nosniff"),
        "security headers must survive HTTP/2 reverse proxy"
    );

    srv.abort();
}
