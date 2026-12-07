//! Adversarial Security Test Suite for Syathir Framework.
//!
//! Each test intentionally attacks a security boundary across ORM, Auth, HTTP,
//! and Storage. A **FAIL** here means a real vulnerability is currently present
//! in the framework and reproduced live; a **PASS** confirms the defense holds.

use std::time::Duration;

use syathir::auth::enterprise::{
    generate_email_verification_token, generate_magic_link_token,
    verify_email_verification_token, verify_magic_link_token,
};
use syathir::auth::passkey::{PasskeyAuthenticationChallenge, PasskeyRegistrationChallenge};
use syathir::auth::reset::{generate_reset_token_bound, verify_reset_token_bound};
use syathir::auth::totp::Totp;
use syathir::http::export::csv::CsvBuilder;
use syathir::http::range::ByteRange;
use syathir::http::security::LoginThrottle;
use syathir::http::structured_fields::SfParser;
use syathir::orm::{
    blind_index, decrypt_field, encrypt_field, CursorQuery, DatabaseBackend, Db, GlobalScope,
    Schema, SqlExt,
};
use syathir::storage::{
    compute_hmac_signature, verify_temporary_upload_url, Driver, EncryptedDisk, LocalDisk,
    MemoryDisk,
};

// ============================================================================
// 1. ORM ADVERSARIAL TESTS
// ============================================================================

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

    // Multi-tenant isolation via GlobalScope + user filter using or_where_eq
    let rows = db
        .table("invoices")
        .with_global_scope(GlobalScope::eq("tenant_id", 1_i64))
        .where_eq("status", "paid")
        .or_where_eq("status", "public")
        .rows()
        .await
        .expect("query should execute");

    // Tenant 1 has NO paid or public invoices; Tenant 2's row MUST NOT leak!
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
    db.exec("CREATE TABLE payments (id INTEGER PRIMARY KEY, order_id INTEGER)", ())
        .await
        .unwrap();
    db.exec("INSERT INTO orders (id) VALUES (1)", ())
        .await
        .unwrap();

    // Order 1 has NO payments. If `where_has` is called on aliased table `"orders AS o"`,
    // it MUST either filter (0 rows) or fail closed with Err — NEVER fail open and return row 1!
    let res = db
        .table("orders AS o")
        .where_has("payments", "order_id", "id")
        .rows()
        .await;

    match res {
        Ok(rows) => {
            assert_eq!(
                rows.len(),
                0,
                "FAIL-OPEN BUG: where_has on aliased table silently dropped EXISTS predicate and returned {} unpaid order(s)!",
                rows.len()
            );
        }
        Err(_) => {
            // Failing closed with Err is acceptable and safe.
        }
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

    // Wrong key must fail
    assert!(decrypt_field(&enc, wrong_secret).is_err());

    // Tampered last character must fail
    let mut tampered = enc.clone();
    let last = tampered.pop().unwrap();
    tampered.push(if last == 'A' { 'B' } else { 'A' });
    assert!(decrypt_field(&tampered, secret).is_err());

    // Truncated ciphertext must fail without panic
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
    // In MySQL default mode, `\'` inside `'...'` escapes the quote unless `\` is escaped as `\\`.
    assert!(
        !sql.contains("'a\\''"),
        "MYSQL DDL SQLI: unescaped backslash before quote in MySQL DEFAULT literal: {sql}"
    );
}

// ============================================================================
// 2. AUTH ADVERSARIAL TESTS
// ============================================================================

#[test]
fn auth_passkey_challenge_must_use_csprng_not_predictable_time() {
    let c1 = PasskeyRegistrationChallenge::new("example.com", "Example", "u1", "alice");
    let c2 = PasskeyRegistrationChallenge::new("example.com", "Example", "u1", "alice");
    let a1 = PasskeyAuthenticationChallenge::new("example.com", &[]);
    let a2 = PasskeyAuthenticationChallenge::new("example.com", &[]);

    // Base64URL encodes 32 bytes into 43 characters; the trailing 10 chars
    // encode the final 7.5 bytes. With CSPRNG, two independent challenges
    // have a ~1 in 2^60 chance of sharing the exact same trailing 10 chars.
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

    // Cross-purpose substitution must fail
    assert!(verify_email_verification_token(&magic, secret).is_err());
    assert_eq!(
        verify_magic_link_token(&magic, secret).unwrap(),
        "alice@example.com"
    );

    // Email verification token must not validate as magic link
    let verify_tok =
        generate_email_verification_token("alice@example.com", 300, secret).expect("verify token");
    assert!(verify_magic_link_token(&verify_tok, secret).is_err());

    // Delimiter injection in subject (`|`) should not break round-trip or allow forging expiry
    let tricky_email = "alice|9999999999@example.com";
    if let Ok(tok) = generate_magic_link_token(tricky_email, 300, secret) {
        let verified = verify_magic_link_token(&tok, secret);
        assert!(
            matches!(verified.as_deref(), Ok(s) if s == tricky_email),
            "DELIMITER INJECTION BUG: subject with `|` broke purpose token verification: {verified:?}"
        );
    }

    // Overflow TTL (u64::MAX) should not wrap negative to expired silently or panic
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

    // Valid with matching binding
    assert_eq!(
        verify_reset_token_bound(&tok, "old-hash", secret).unwrap(),
        "alice@example.com"
    );
    // Must fail once password hash changes (prevents replay)
    assert!(verify_reset_token_bound(&tok, "new-hash", secret).is_err());
    // Must fail with wrong secret
    assert!(verify_reset_token_bound(&tok, "old-hash", "wrong-secret").is_err());
    // Must not panic on u64::MAX expiry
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

// ============================================================================
// 3. HTTP ADVERSARIAL TESTS
// ============================================================================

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
    // Skip header line 0; every data line must be neutralized with leading `'`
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
    // ByteRange::FromTo is a pub enum variant; inverted bounds (end < start)
    // must return None from resolve(), never Some((10, 5)) which panics on slice!
    let r = ByteRange::FromTo(10, 5);
    let resolved = r.resolve(100);
    assert!(
        resolved.is_none(),
        "BYTE RANGE INVARIANT VIOLATION: ByteRange::FromTo(10, 5).resolve(100) returned {:?} (causes slice panic!)",
        resolved
    );
}

#[test]
fn http_structured_fields_rfc8941_duplicate_key_and_trailing_garbage() {
    // 1. RFC 8941 §4.2.2: Duplicate dictionary keys MUST use last-key-wins
    let dict = SfParser::new("a=1, a=2")
        .parse_dictionary()
        .expect("parse duplicate dict keys");
    let serialized = dict.get("a").map(|v| v.serialize()).unwrap_or_default();
    assert_eq!(
        serialized, "2",
        "RFC 8941 DIFFERENTIAL: duplicate dict key `a=1, a=2` returned `{serialized}` instead of last-wins `2`!"
    );

    // 2. Trailing garbage MUST be rejected, not silently ignored
    let trailing = SfParser::new("a=1 $$$GARBAGE").parse_dictionary();
    assert!(
        trailing.is_err(),
        "RFC 8941 SMUGGLING: SfParser silently accepted trailing garbage `a=1 $$$GARBAGE` -> {:?}",
        trailing.ok()
    );
}

#[test]
fn http_login_throttle_is_throttled_must_not_insert_on_read() {
    let throttle = LoginThrottle::new(5, Duration::from_secs(60));
    // Simulate attacker probing 500 unique non-existent emails without any recorded failure
    for i in 0..500 {
        assert!(!throttle.is_throttled(&format!("probe-{i}@evil.test")));
    }
    // Verify recording a real failure still works
    for _ in 0..5 {
        throttle.record_failure("victim@example.com");
    }
    assert!(throttle.is_throttled("victim@example.com"));
}

// ============================================================================
// 4. STORAGE ADVERSARIAL TESTS
// ============================================================================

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

    // Plant symlink inside storage root pointing outside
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

    // Attacker requests a signed DOWNLOAD URL for path `upload:avatars/admin.png`
    let download_sig = compute_hmac_signature("upload:avatars/admin.png", expires, secret);

    // Then uses that download signature to forge a signed UPLOAD URL for `avatars/admin.png`!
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
    let enc = EncryptedDisk::from_secret(
        MemoryDisk::default(),
        "encryption-secret-key-32-bytes!!",
    )
    .expect("encrypted disk");

    enc.put("users/attacker/file.txt", b"attacker-payload")
        .await
        .expect("put attacker file");

    // Attacker with backing-store write access copies raw ciphertext blob to victim's path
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
