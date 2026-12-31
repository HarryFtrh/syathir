use std::time::Duration;

use syathir::auth::enterprise::{
    generate_email_verification_token, generate_magic_link_token, verify_email_verification_token,
    verify_magic_link_token,
};
use syathir::auth::passkey::{PasskeyAuthenticationChallenge, PasskeyRegistrationChallenge};
use syathir::auth::reset::{generate_reset_token_bound, verify_reset_token_bound};
use syathir::auth::totp::Totp;
use syathir::auth::{LoginThrottler, ThrottleConfig};
use syathir::http::export::csv::CsvBuilder;
use syathir::http::range::ByteRange;
use syathir::http::structured_fields::SfParser;
use syathir::orm::{
    blind_index, decrypt_field, encrypt_field, CursorQuery, DatabaseBackend, Db, GlobalScope,
    Schema, SqlExt,
};
use syathir::storage::{
    compute_hmac_signature, verify_temporary_upload_url, Driver, EncryptedDisk, LocalDisk,
    MemoryDisk,
};

#[tokio::test]
async fn orm_global_scope_must_not_be_bypassed_by_or_where() {
    let db = Db::memory().await.expect("in-memory sqlite");
    db.exec(
        "CREATE TABLE invoices (id INTEGER PRIMARY KEY, tenant_id INTEGER NOT NULL, status TEXT NOT NULL, secret TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();
    db.exec(
        "INSERT INTO invoices (id, tenant_id, status, secret) VALUES (1, 1, 'draft', 'tenant1-secret'), (2, 2, 'public', 'tenant2-TOP-SECRET')",
        (),
    )
    .await
    .unwrap();

    let rows = db
        .table("invoices")
        .with_global_scope(GlobalScope::eq("tenant_id", 1_i64))
        .where_eq("status", "paid")
        .or_where_eq("status", "public")
        .rows()
        .await
        .expect("query should execute");

    assert_eq!(
        rows.len(),
        0,
        "CRITICAL MULTI-TENANT BYPASS: GlobalScope(tenant_id=1) leaked {} row(s) from another tenant via OR precedence!",
        rows.len()
    );
}

#[tokio::test]
async fn orm_validate_ident_rejects_sqli_and_malformed_dots() {
    let db = Db::memory().await.expect("in-memory sqlite");
    db.exec("CREATE TABLE users (id INTEGER PRIMARY KEY)", ())
        .await
        .unwrap();

    let payloads = [
        "id; DROP TABLE users--",
        "id UNION SELECT 1",
        "..",
        ".id",
        "id.",
        "a..b",
        "id\0",
        "id' OR '1'='1",
    ];

    for payload in payloads {
        let res = db.table("users").order_asc(payload).rows().await;
        assert!(
            res.is_err(),
            "ORM accepted malicious/malformed identifier in order_by: `{payload}`"
        );
    }
}

#[tokio::test]
async fn orm_where_has_must_not_fail_open_on_invalid_ident() {
    let db = Db::memory().await.expect("in-memory sqlite");
    db.exec("CREATE TABLE orders (id INTEGER PRIMARY KEY)", ())
        .await
        .unwrap();
    db.exec(
        "CREATE TABLE payments (id INTEGER PRIMARY KEY, order_id INTEGER)",
        (),
    )
    .await
    .unwrap();
    db.exec("INSERT INTO orders (id) VALUES (1)", ())
        .await
        .unwrap();

    let res = db
        .table("orders AS o")
        .where_has("payments", "order_id", "id")
        .rows()
        .await;

    if let Ok(rows) = res {
        assert_eq!(
            rows.len(),
            0,
            "FAIL-OPEN BUG: where_has on aliased table silently dropped EXISTS predicate and returned {} unpaid order(s)!",
            rows.len()
        );
    }
}

#[test]
fn orm_crypto_blind_index_must_not_collide_across_contexts() {
    let secret = "super-secret-master-key-32-bytes!";
    let idx1 = blind_index("a:b", "c", secret).expect("blind_index 1");
    let idx2 = blind_index("a", "b:c", secret).expect("blind_index 2");

    assert_ne!(
        idx1, idx2,
        "BLIND INDEX COLLISION: ('a:b', 'c') and ('a', 'b:c') produced identical MAC `{idx1}`!"
    );
}

#[test]
fn orm_crypto_decrypt_rejects_tampered_and_wrong_key() {
    let secret = "super-secret-master-key-32-bytes!";
    let wrong_secret = "wrong-secret-master-key-32-bytes!!";
    let enc = encrypt_field("sensitive-nik-320101", secret).expect("encrypt");

    assert!(decrypt_field(&enc, wrong_secret).is_err());

    let mut tampered = enc.clone();
    let last = tampered.pop().unwrap();
    tampered.push(if last == 'A' { 'B' } else { 'A' });
    assert!(decrypt_field(&tampered, secret).is_err());

    assert!(decrypt_field("enc:v1:AAAA", secret).is_err());
    assert!(decrypt_field("enc:v1:", secret).is_err());
}

#[test]
fn orm_cursor_fetch_limit_must_not_overflow_i64_max() {
    let q = CursorQuery {
        cursor_id: None,
        cursor_date: None,
        limit: Some(i64::MAX),
        date_from: None,
        date_to: None,
    };
    let result = std::panic::catch_unwind(|| q.fetch_limit(20, i64::MAX));
    assert!(
        result.is_ok(),
        "INTEGER OVERFLOW PANIC: CursorQuery::fetch_limit panicked on i64::MAX!"
    );
    let val = result.unwrap();
    assert!(
        val > 0,
        "INTEGER OVERFLOW WRAP: CursorQuery::fetch_limit wrapped to non-positive `{val}`!"
    );
}

#[test]
fn orm_schema_default_str_escapes_backslash_for_mysql() {
    let stmt = Schema::create("users", |t| {
        t.string("bio").default_str("a\\' OR 1=1 -- ");
    });
    let sql = stmt
        .to_sql(DatabaseBackend::MySql)
        .expect("mysql ddl")
        .join(";\n");

    assert!(
        !sql.contains("'a\\''"),
        "MYSQL DDL SQLI: unescaped backslash before quote in MySQL DEFAULT literal: {sql}"
    );
}

#[test]
fn auth_passkey_challenge_must_use_csprng_not_predictable_time() {
    let c1 = PasskeyRegistrationChallenge::new("example.com", "Example", "u1", "alice").unwrap();
    let c2 = PasskeyRegistrationChallenge::new("example.com", "Example", "u1", "alice").unwrap();
    let a1 = PasskeyAuthenticationChallenge::new("example.com", &[]).unwrap();
    let a2 = PasskeyAuthenticationChallenge::new("example.com", &[]).unwrap();

    fn tail(s: &str) -> &str {
        &s[s.len().saturating_sub(10)..]
    }
    assert_ne!(
        tail(&c1.challenge),
        tail(&c2.challenge),
        "CRITICAL PASSKEY RNG BUG: PasskeyRegistrationChallenge trailing chars are IDENTICAL/deterministic (`{}`)!",
        tail(&c1.challenge)
    );
    assert_ne!(
        tail(&a1.challenge),
        tail(&a2.challenge),
        "CRITICAL PASSKEY RNG BUG: PasskeyAuthenticationChallenge trailing chars are IDENTICAL/deterministic (`{}`)!",
        tail(&a1.challenge)
    );
}

#[test]
fn auth_magic_link_rejects_cross_purpose_and_ttl_overflow() {
    let secret = "auth-signing-secret-at-least-32-bytes";
    let magic = generate_magic_link_token("alice@example.com", 300, secret).expect("magic token");

    assert!(verify_email_verification_token(&magic, secret).is_err());
    assert_eq!(
        verify_magic_link_token(&magic, secret).unwrap(),
        "alice@example.com"
    );

    let verify_tok =
        generate_email_verification_token("alice@example.com", 300, secret).expect("verify token");
    assert!(verify_magic_link_token(&verify_tok, secret).is_err());

    let tricky_email = "alice|9999999999@example.com";
    if let Ok(tok) = generate_magic_link_token(tricky_email, 300, secret) {
        let verified = verify_magic_link_token(&tok, secret);
        assert!(
            matches!(verified.as_deref(), Ok(s) if s == tricky_email),
            "DELIMITER INJECTION BUG: subject with `|` broke purpose token verification: {verified:?}"
        );
    }

    let overflow_tok = generate_magic_link_token("alice@example.com", u64::MAX, secret);
    if let Ok(tok) = overflow_tok {
        assert!(
            verify_magic_link_token(&tok, secret).is_ok(),
            "TTL OVERFLOW BUG: ttl_secs=u64::MAX wrapped to negative timestamp and immediately expired!"
        );
    }
}

#[test]
fn auth_reset_token_rejects_tampering_and_binding_change() {
    let secret = "reset-secret-key-32-bytes-minimum";
    let tok = generate_reset_token_bound("alice@example.com", "old-hash", secret, 600)
        .expect("generate reset token");

    assert_eq!(
        verify_reset_token_bound(&tok, "old-hash", secret).unwrap(),
        "alice@example.com"
    );

    assert!(verify_reset_token_bound(&tok, "new-hash", secret).is_err());

    assert!(verify_reset_token_bound(&tok, "old-hash", "wrong-secret").is_err());

    let overflow = std::panic::catch_unwind(|| {
        generate_reset_token_bound("alice@example.com", "h", secret, u64::MAX)
    });
    assert!(
        overflow.is_ok(),
        "OVERFLOW PANIC: generate_reset_token_bound panicked on expires_in_secs = u64::MAX!"
    );
}

#[test]
fn auth_totp_rejects_replay_and_invalid_codes() {
    let secret = Totp::generate_secret();
    let totp = Totp::new(&secret).expect("valid totp");
    let code = totp.generate_current_code().expect("current code");

    assert!(totp.verify(&code), "First valid TOTP code must succeed");
    assert!(
        !totp.verify(&code),
        "REPLAY BUG: Reused TOTP code within same step was accepted twice!"
    );
    assert!(!totp.verify("000000"));
    assert!(!totp.verify(""));
    assert!(!totp.verify("1234567890"));
}

#[test]
fn http_csv_builder_must_neutralize_all_formula_prefixes() {
    let mut builder = CsvBuilder::new();
    builder
        .headers(&["val"])
        .push_row(&["=CMD|' /C calc'!A0"])
        .push_row(&["+1+1"])
        .push_row(&["-2+3+cmd|' /C calc'!A0"])
        .push_row(&["@SUM(1+1)"])
        .push_row(&[" =1+1"]);
    let csv = builder.finish();

    let lines: Vec<&str> = csv.lines().collect();

    for (i, line) in lines.iter().skip(1).enumerate() {
        let unquoted = line.trim_matches('"');
        assert!(
            unquoted.starts_with('\''),
            "CSV FORMULA INJECTION BYPASS at row {}: `{}` was NOT neutralized!",
            i + 1,
            line
        );
    }
}

#[test]
fn http_byte_range_from_to_inverted_must_not_allow_underflow() {
    let r = ByteRange::FromTo(10, 5);
    let resolved = r.resolve(100);
    assert!(
        resolved.is_none(),
        "BYTE RANGE INVARIANT VIOLATION: ByteRange::FromTo(10, 5).resolve(100) returned {resolved:?} (causes slice panic!)"
    );
}

#[test]
fn http_structured_fields_rfc8941_duplicate_key_and_trailing_garbage() {
    let dict = SfParser::new("a=1, a=2")
        .parse_dictionary()
        .expect("parse duplicate dict keys");
    let serialized = dict
        .get("a")
        .map(syathir::SfValue::serialize)
        .unwrap_or_default();
    assert_eq!(
        serialized, "2",
        "RFC 8941 DIFFERENTIAL: duplicate dict key `a=1, a=2` returned `{serialized}` instead of last-wins `2`!"
    );

    let trailing = SfParser::new("a=1 $$$GARBAGE").parse_dictionary();
    assert!(
        trailing.is_err(),
        "RFC 8941 SMUGGLING: SfParser silently accepted trailing garbage `a=1 $$$GARBAGE` -> {:?}",
        trailing.ok()
    );
}

#[tokio::test]
async fn auth_login_throttler_is_checked_without_mutating_state_on_read() {
    let throttler = LoginThrottler::new(ThrottleConfig {
        max_attempts: 5,
        window: Duration::from_secs(60),
        lockout: Duration::from_secs(60),
    });

    for i in 0..500 {
        assert!(throttler
            .check(&format!("probe-{i}@evil.test"))
            .await
            .is_ok());
    }

    for _ in 0..5 {
        throttler.record_failure("victim@example.com").await;
    }
    assert!(throttler.check("victim@example.com").await.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn storage_local_disk_must_block_symlink_escape() {
    use std::os::unix::fs::symlink;

    let tmp_root = std::env::temp_dir().join(format!("syathir_sec_root_{}", std::process::id()));
    let tmp_outside =
        std::env::temp_dir().join(format!("syathir_sec_outside_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_root);
    let _ = std::fs::remove_dir_all(&tmp_outside);
    std::fs::create_dir_all(&tmp_root).unwrap();
    std::fs::create_dir_all(&tmp_outside).unwrap();

    let secret_file = tmp_outside.join("host_secret.txt");
    std::fs::write(&secret_file, b"TOP_SECRET_HOST_DATA").unwrap();

    let link_path = tmp_root.join("escape.txt");
    symlink(&secret_file, &link_path).unwrap();

    let disk = LocalDisk::new(&tmp_root);
    let read_res = disk.get("escape.txt").await;

    let _ = std::fs::remove_dir_all(&tmp_root);
    let _ = std::fs::remove_dir_all(&tmp_outside);

    assert!(
        read_res.is_err(),
        "HIGH SYMLINK ESCAPE: LocalDisk::get followed symlink outside storage root and read `{}`!",
        String::from_utf8_lossy(&read_res.unwrap_or_default())
    );
}

#[test]
fn storage_temporary_url_must_prevent_download_to_upload_hmac_forgery() {
    let secret = "storage-hmac-secret-32-bytes-long";
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;

    let download_sig = compute_hmac_signature("upload:avatars/admin.png", expires, secret);

    let forged_upload_valid =
        verify_temporary_upload_url("avatars/admin.png", expires, &download_sig, secret);

    assert!(
        !forged_upload_valid,
        "HIGH HMAC CONFUSION: Signed DOWNLOAD URL for `upload:avatars/admin.png` forged a valid UPLOAD signature for `avatars/admin.png`!"
    );
}

#[tokio::test]
async fn storage_encrypted_disk_must_reject_cross_path_ciphertext_swap() {
    let mem = std::sync::Arc::new(MemoryDisk::default());
    let enc = EncryptedDisk::from_secret(MemoryDisk::default(), "encryption-secret-key-32-bytes!!")
        .expect("encrypted disk");

    enc.put("users/attacker/file.txt", b"attacker-payload")
        .await
        .expect("put attacker file");

    let raw_blob = enc
        .inner()
        .get("users/attacker/file.txt")
        .await
        .expect("raw blob");
    enc.inner()
        .put("users/victim/kyc.pdf", &raw_blob)
        .await
        .expect("swap blob");
    let _ = mem;

    let victim_read = enc.get("users/victim/kyc.pdf").await;
    assert!(
        victim_read.is_err(),
        "HIGH MISSING-AAD BUG: EncryptedDisk decrypted ciphertext swapped from another path (`users/attacker/file.txt` -> `users/victim/kyc.pdf`)!"
    );
}

#[test]
fn storage_validate_relative_path_blocks_traversal_and_curdir() {
    let bad_paths = [
        "../etc/passwd",
        "a/../../etc/passwd",
        "/etc/passwd",
        "\\windows\\system32",
        "a\\..\\b",
        "foo\0bar.png",
        "~/secret",
        ".",
        "./.",
        "a/b?expires=9999999999",
        "a/b#fragment",
    ];

    for p in bad_paths {
        let res = LocalDisk::validate_relative_path(p);
        assert!(
            res.is_err(),
            "PATH VALIDATION GAP: LocalDisk::validate_relative_path accepted `{p}` -> {:?}",
            res.ok()
        );
    }
}

#[tokio::test]
async fn rate_limiter_must_not_be_bypassed_by_forged_bearer_tokens() {
    use syathir::auth::{Auth, Credentials};
    use syathir::limiter::Limiter;
    use syathir::prelude::*;
    use tower::ServiceExt;

    let auth = Auth::memory_user("alice@example.com", "Alice", "secret123");
    let (valid_token, _) = auth
        .attempt(&Credentials {
            email: "alice@example.com".into(),
            password: "secret123".into(),
        })
        .await
        .expect("login succeeds");

    // Outer `with_auth` runs before inner `with_limiter`
    let app = App::with_app_config(AppConfig::default())
        .route("/ping", get(|| async { "pong" }))
        .with_limiter(Limiter::new(2, Duration::from_secs(60)))
        .with_auth(auth);

    let router = app.into_router();

    // Forged Bearer tokens must all collapse into `"anonymous"` and trigger 429 on the 3rd attempt
    for (idx, expected) in [
        (1, StatusCode::OK),
        (2, StatusCode::OK),
        (3, StatusCode::TOO_MANY_REQUESTS),
    ] {
        let req = Request::builder()
            .uri("/ping")
            .method("GET")
            .header("authorization", format!("Bearer forged-token-{idx}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            expected,
            "forged token #{idx} should not bypass rate limit"
        );
    }

    // Verified legitimate user keeps their own isolated `user:<id>` bucket
    let req_valid = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("authorization", format!("Bearer {valid_token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.oneshot(req_valid).await.unwrap().status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn c1_broadcast_auth_rejects_delimiter_injection_and_public_channel() {
    use axum::http::StatusCode;
    use std::sync::Arc;
    use syathir::http::realtime::broadcast::{
        broadcasting_auth_handler, BroadcastAuthRequest, BroadcastHub,
    };

    let hub = Arc::new(BroadcastHub::new());
    let resp = broadcasting_auth_handler(
        axum::extract::State(hub.clone()),
        None,
        None,
        axum::http::HeaderMap::new(),
        axum::Json(BroadcastAuthRequest {
            channel_name: "{\"user_id\":\"1\"}".into(),
            socket_id: Some("123:presence-admin".into()),
            channel_data: None,
        }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "C-1: delimiter injection via socket_id or non-protected channel must be rejected"
    );

    let resp_colon = broadcasting_auth_handler(
        axum::extract::State(hub),
        None,
        None,
        axum::http::HeaderMap::new(),
        axum::Json(BroadcastAuthRequest {
            channel_name: "presence-admin".into(),
            socket_id: Some("123:forged".into()),
            channel_data: None,
        }),
    )
    .await;
    assert_eq!(
        resp_colon.status(),
        StatusCode::BAD_REQUEST,
        "C-1: colon in socket_id must be rejected"
    );
}

#[tokio::test]
async fn c2_scoped_db_table_blocks_or_precedence_and_cross_tenant_writes() {
    use syathir::IntoParam;

    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE orders (id INTEGER PRIMARY KEY AUTOINCREMENT, tenant_id INTEGER NOT NULL, status TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();
    db.table("orders")
        .insert_many(
            &["tenant_id", "status"],
            &[
                vec![1i64.into_param(), "open".into_param()],
                vec![2i64.into_param(), "pending".into_param()],
            ],
        )
        .await
        .unwrap();

    let t1 = db.for_tenant("1").unwrap();
    // OR-precedence attack must NOT leak tenant 2's row
    let rows = t1
        .table("orders")
        .where_eq("status", "open")
        .or_where_eq("status", "pending")
        .rows()
        .await
        .unwrap();
    assert_eq!(
        rows.len(),
        1,
        "C-2: OR clause must not leak other tenant rows"
    );
    assert_eq!(rows[0].try_get::<i64>("", "tenant_id").unwrap(), 1);

    // Cross-tenant insert via ScopedDb::table must be rejected
    let cross_insert = t1
        .table("orders")
        .insert(&[
            ("tenant_id", 2i64.into_param()),
            ("status", "hijacked".into_param()),
        ])
        .await;
    assert!(
        cross_insert.is_err(),
        "C-2: ScopedDb::table must reject cross-tenant insert"
    );
}

#[tokio::test]
async fn c5_select_window_rejects_sql_injection_payloads() {
    let db = Db::memory().await.unwrap();
    let bad = db
        .table("orders")
        .select_window("(SELECT password FROM users LIMIT 1)", &[], &[], "leak")
        .rows()
        .await;
    assert!(
        bad.is_err(),
        "C-5: select_window must reject arbitrary SQL/subqueries in func_expr"
    );

    let bad2 = db
        .table("orders")
        .select_window("ROW_NUMBER(); DROP TABLE orders--", &[], &[], "leak")
        .rows()
        .await;
    assert!(
        bad2.is_err(),
        "C-5: select_window must reject stacked SQL statements"
    );
}

#[tokio::test]
async fn orm_whitespace_padded_scope_col_and_union_rejected() {
    use syathir::orm::IntoParam;
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE orders (id INTEGER PRIMARY KEY, tenant_id INTEGER NOT NULL, status TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();
    db.exec(
        "INSERT INTO orders (id, tenant_id, status) VALUES (1, 1, 'open'), (2, 2, 'secret')",
        (),
    )
    .await
    .unwrap();

    let t1 = db.for_tenant("1").unwrap();

    // Whitespace-padded locked scope column must NOT bypass cross-tenant UPDATE guard
    let bad_update = t1
        .table("orders")
        .where_eq("id", 1_i64)
        .update(&[(" tenant_id ", 2_i64.into_param())])
        .await;
    assert!(
        bad_update.is_err(),
        "Whitespace-padded scope column must be rejected on UPDATE"
    );

    // Whitespace-padded locked scope column must NOT bypass cross-tenant INSERT guard
    let bad_insert = t1
        .table("orders")
        .insert(&[
            (" tenant_id ", 2_i64.into_param()),
            ("status", "hijacked".into_param()),
        ])
        .await;
    assert!(
        bad_insert.is_err(),
        "Whitespace-padded scope column must be rejected on INSERT"
    );

    // Whitespace-padded locked scope column must NOT bypass increment guard
    let bad_inc = t1
        .table("orders")
        .where_eq("id", 1_i64)
        .increment(" tenant_id ", 1)
        .await;
    assert!(
        bad_inc.is_err(),
        "Whitespace-padded scope column must be rejected on increment"
    );

    // UNION must NOT bypass mandatory locked global scopes
    let bad_union = t1
        .table("orders")
        .union_all("SELECT id, tenant_id, status FROM orders", vec![])
        .rows()
        .await;
    assert!(
        bad_union.is_err(),
        "UNION/UNION ALL must be rejected when locked tenant scopes are active"
    );
}

#[tokio::test]
async fn auth_default_role_ddl_injection_and_cookie_crlf_rejected() {
    let db = Db::memory().await.unwrap();
    let bad_provider = syathir::auth::DatabaseUserProvider::from_db(&db)
        .with_default_role("user\\'; DROP TABLE users; --");
    assert!(
        bad_provider.ensure_table().await.is_err(),
        "DatabaseUserProvider::ensure_table must reject invalid default_role characters"
    );

    let cfg = syathir::core::config::AuthConfig {
        cookie_path: "/; HttpOnly\r\nSet-Cookie: evil=1".to_string(),
        ..Default::default()
    };
    let header = syathir::auth::session::build_session_cookie_with_config(
        &cfg,
        "tok\r\nInjected: bad; Path=/evil",
        Some(3600),
        true,
    );
    assert!(!header.contains('\r') && !header.contains('\n'));
    assert!(
        !header.split("; ").any(|part| part == "Path=/evil"),
        "Injected semicolon attribute must not create a separate Path=/evil directive: {header}"
    );
    assert_eq!(
        header
            .split("; ")
            .filter(|part| part.starts_with("Path="))
            .count(),
        1,
        "Set-Cookie header must contain exactly one Path attribute: {header}"
    );
}

#[test]
fn auth_passkey_assertion_requires_user_presence_flag() {
    let mut auth_data = vec![0u8; 37];
    auth_data[32] = 0x00; // UP bit unset
    let res = syathir::auth::passkey::verify_webauthn_assertion(
        &[0u8; 32], -8, &auth_data, b"{}", &[0u8; 64],
    );
    assert!(
        res.is_err(),
        "verify_webauthn_assertion must reject authenticatorData with UP flag unset"
    );
}

#[tokio::test]
async fn storage_move_self_is_noop_and_mixed_mime_enforces_magic_bytes() {
    let disk = MemoryDisk::default();
    disk.put("docs/report.txt", b"hello-world").await.unwrap();
    disk.move_file("docs/report.txt", "docs/report.txt")
        .await
        .unwrap();
    assert_eq!(
        disk.get("docs/report.txt").await.unwrap(),
        b"hello-world",
        "Driver::move_file with from == to must be a safe no-op, not delete the file"
    );

    // Mixing text/plain with image/png must STILL enforce magic-byte verification when client claims image/png
    let uploaded = syathir::storage::UploadedFile::new(
        "file",
        "evil.png",
        Some("image/png".to_string()),
        b"<script>alert(1)</script>".to_vec(),
    );
    let res = uploaded.validate_mime_types(&["text/plain", "image/png"]);
    assert!(
        res.is_err(),
        "Spoofed HTML claiming image/png must be rejected even when text/plain is also allowed"
    );
}
