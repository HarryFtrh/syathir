use super::*;

#[test]
fn test_generic_hmac_verification() {
    let secret = b"my-super-secret";
    let payload = b"{\"event\":\"charge.success\",\"amount\":5000}";

    let mut mac = HmacSha256::new_from_slice(secret).unwrap();
    mac.update(payload);
    let valid_hex = hex::encode(mac.finalize().into_bytes());

    assert!(WebhookVerifier::verify_hmac_sha256(
        secret, payload, &valid_hex
    ));
    assert!(!WebhookVerifier::verify_hmac_sha256(
        secret,
        payload,
        "invalid_hex"
    ));
    assert!(!WebhookVerifier::verify_hmac_sha256(
        secret,
        b"altered payload",
        &valid_hex
    ));
}

#[test]
fn test_github_webhook_verification() {
    let secret = "github_secret_key";
    let payload = b"{\"action\":\"push\",\"ref\":\"refs/heads/main\"}";

    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(payload);
    let sig_hex = hex::encode(mac.finalize().into_bytes());
    let header = format!("sha256={sig_hex}");

    assert!(WebhookVerifier::verify_github(secret, payload, &header));
    assert!(!WebhookVerifier::verify_github(
        secret,
        payload,
        "sha256=wrong"
    ));

    assert!(!WebhookVerifier::verify_github(secret, payload, &sig_hex));
}

#[test]
fn test_stripe_webhook_verification() {
    let secret = "whsec_test_stripe";
    let payload = b"{\"id\":\"evt_12345\"}";
    let now = now_secs();

    let mut signed_data = Vec::new();
    signed_data.extend_from_slice(now.to_string().as_bytes());
    signed_data.push(b'.');
    signed_data.extend_from_slice(payload);

    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(&signed_data);
    let sig_hex = hex::encode(mac.finalize().into_bytes());

    let header = format!("t={now},v1={sig_hex}");
    assert!(WebhookVerifier::verify_stripe(secret, payload, &header, 300).unwrap());

    let dup_header = format!("t=1,t={now},v1={sig_hex}");
    assert!(WebhookVerifier::verify_stripe(secret, payload, &dup_header, 300).is_err());

    let old_ts = now - 500;
    let old_header = format!("t={old_ts},v1={sig_hex}");
    assert!(WebhookVerifier::verify_stripe(secret, payload, &old_header, 300).is_err());
}

#[test]
fn test_sha512_parts_webhook_verification() {
    let secret = "wh-secret-xyz123";
    let order_id = "ORD-2026-0001";
    let status_code = "200";
    let gross_amount = "150000.00";

    let mut hasher = Sha512::new();
    hasher.update(format!("{order_id}{status_code}{gross_amount}{secret}").as_bytes());
    let valid_sig = hex::encode(hasher.finalize());

    assert!(WebhookVerifier::verify_sha512_parts(
        &[
            order_id.as_bytes(),
            status_code.as_bytes(),
            gross_amount.as_bytes(),
            secret.as_bytes(),
        ],
        &valid_sig,
    ));
    assert!(!WebhookVerifier::verify_sha512_parts(
        &[
            order_id.as_bytes(),
            status_code.as_bytes(),
            b"999999.00",
            secret.as_bytes(),
        ],
        &valid_sig,
    ));
}

#[test]
fn test_standard_webhook_verification() {
    let secret = format!("{}_{}", "whsec", "MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw");
    let msg_id = "msg_2DqU7A8y9b01";
    let payload = br#"{"event":"user.created","id":"usr_100"}"#;
    let now = now_secs();

    let sig = WebhookVerifier::sign_standard_webhook(&secret, msg_id, now, payload).unwrap();
    assert!(sig.starts_with("v1,"));

    let ok =
        WebhookVerifier::verify_standard_webhook(&secret, msg_id, now, payload, &sig, 300).unwrap();
    assert!(ok);

    let multi_sig = format!("v1,invalidSigBase64== {sig}");
    let ok_multi =
        WebhookVerifier::verify_standard_webhook(&secret, msg_id, now, payload, &multi_sig, 300)
            .unwrap();
    assert!(ok_multi);

    let altered =
        WebhookVerifier::verify_standard_webhook(&secret, msg_id, now, b"tampered", &sig, 300)
            .unwrap();
    assert!(!altered);

    let old_ts = now - 400;
    assert!(
        WebhookVerifier::verify_standard_webhook(&secret, msg_id, old_ts, payload, &sig, 300)
            .is_err()
    );
}

#[test]
fn test_xendit_slack_shopify_and_multi_secret_rotation() {
    assert!(WebhookVerifier::verify_xendit("xnd_tok_123", "xnd_tok_123"));
    assert!(!WebhookVerifier::verify_xendit(
        "xnd_tok_123",
        "xnd_tok_wrong"
    ));
    assert!(!WebhookVerifier::verify_xendit("", ""));

    let slack_sec = "slack_signing_secret_xyz";
    let ts = now_secs();
    let body = b"token=abc&event=app_mention";
    let mut mac = HmacSha256::new_from_slice(slack_sec.as_bytes()).unwrap();
    mac.update(format!("v0:{ts}:").as_bytes());
    mac.update(body);
    let slack_sig = format!("v0={}", hex::encode(mac.finalize().into_bytes()));
    assert!(WebhookVerifier::verify_slack(slack_sec, ts, body, &slack_sig, 300).unwrap());
    assert!(!WebhookVerifier::verify_slack(slack_sec, ts, b"tampered", &slack_sig, 300).unwrap());

    use base64::Engine;
    let shop_sec = b"shopify_secret";
    let mut smac = HmacSha256::new_from_slice(shop_sec).unwrap();
    smac.update(body);
    let shop_sig = base64::engine::general_purpose::STANDARD.encode(smac.finalize().into_bytes());
    assert!(WebhookVerifier::verify_shopify(shop_sec, body, &shop_sig));
    assert!(!WebhookVerifier::verify_shopify(
        shop_sec, b"other", &shop_sig
    ));

    let multi = WebhookVerifier::sign_standard_webhook_multi(
        &["whsec_bmV3a2V5", "whsec_b2xka2V5"],
        "msg_rot_1",
        ts,
        body,
    )
    .unwrap();
    assert!(WebhookVerifier::verify_standard_webhook(
        "whsec_bmV3a2V5",
        "msg_rot_1",
        ts,
        body,
        &multi,
        300
    )
    .unwrap());
    assert!(WebhookVerifier::verify_standard_webhook(
        "whsec_b2xka2V5",
        "msg_rot_1",
        ts,
        body,
        &multi,
        300
    )
    .unwrap());
}

#[test]
fn test_whsec_invalid_base64_secret_is_rejected() {
    let ts = now_secs();
    assert!(WebhookVerifier::sign_standard_webhook(
        "whsec_not!valid!base64",
        "msg_bad_1",
        ts,
        b"{}"
    )
    .is_err());
    assert!(WebhookVerifier::verify_standard_webhook(
        "whsec_not!valid!base64",
        "msg_bad_1",
        ts,
        b"{}",
        "v1,AAAA",
        300
    )
    .is_err());
    assert!(WebhookVerifier::sign_standard_webhook("whsec_", "msg_bad_2", ts, b"{}").is_err());
}

#[tokio::test]
async fn test_standard_webhook_axum_middleware_and_replay_guard() {
    use axum::routing::post;
    use axum::{Json, Router};
    use tower::ServiceExt;

    let cfg = StandardWebhookConfig::new("whsec_bmV3X3NlY3JldA==")
        .with_previous_secret("whsec_b2xkX3NlY3JldA==");

    let app = Router::new()
        .route(
            "/webhooks/incoming",
            post(|Json(body): Json<serde_json::Value>| async move { Json(body) }),
        )
        .layer(axum::middleware::from_fn_with_state(
            cfg,
            verify_standard_webhook_middleware,
        ));

    let now = now_secs();
    let payload = br#"{"event":"order.paid","id":42}"#;
    let sig =
        WebhookVerifier::sign_standard_webhook("whsec_b2xkX3NlY3JldA==", "msg_mw_1", now, payload)
            .unwrap();

    let make_req = |sig_val: &str| {
        axum::http::Request::builder()
            .method("POST")
            .uri("/webhooks/incoming")
            .header("content-type", "application/json")
            .header(HEADER_WEBHOOK_ID, "msg_mw_1")
            .header(HEADER_WEBHOOK_TIMESTAMP, now.to_string())
            .header(HEADER_WEBHOOK_SIGNATURE, sig_val)
            .body(axum::body::Body::from(payload.to_vec()))
            .unwrap()
    };

    let bad = app.clone().oneshot(make_req("v1,invalid")).await.unwrap();
    assert_eq!(bad.status(), axum::http::StatusCode::UNAUTHORIZED);

    let ok = app.clone().oneshot(make_req(&sig)).await.unwrap();
    assert_eq!(ok.status(), axum::http::StatusCode::OK);
    let ok_body = axum::body::to_bytes(ok.into_body(), 1024).await.unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&ok_body).unwrap();
    assert_eq!(parsed["id"], 42);

    let replay = app.oneshot(make_req(&sig)).await.unwrap();
    assert_eq!(replay.status(), axum::http::StatusCode::CONFLICT);
}

#[test]
fn test_empty_webhook_secrets_fail_closed() {
    let now = now_secs();
    let payload = b"{\"event\":\"test\"}";

    assert!(!WebhookVerifier::verify_hmac_sha256(b"", payload, ""));
    assert!(WebhookVerifier::verify_timestamped_hmac(b"", payload, now, "", 300).is_err());

    let mut mac = HmacSha256::new_from_slice(b"").unwrap();
    mac.update(format!("{now}.").as_bytes());
    mac.update(payload);
    let empty_ts_sig = hex::encode(mac.finalize().into_bytes());
    assert!(!WebhookVerifier::verify_hmac_sha256(
        b"",
        payload,
        &empty_ts_sig
    ));
    assert!(WebhookVerifier::verify_stripe(
        "",
        payload,
        &format!("t={now},v1={empty_ts_sig}"),
        300
    )
    .is_err());
    assert!(WebhookVerifier::verify_stripe(
        "   ",
        payload,
        &format!("t={now},v1={empty_ts_sig}"),
        300
    )
    .is_err());

    let mut gmac = HmacSha256::new_from_slice(b"").unwrap();
    gmac.update(payload);
    let empty_gh_sig = format!("sha256={}", hex::encode(gmac.finalize().into_bytes()));
    assert!(!WebhookVerifier::verify_github("", payload, &empty_gh_sig));
    assert!(!WebhookVerifier::verify_github(
        "   ",
        payload,
        &empty_gh_sig
    ));

    let mut smac = HmacSha256::new_from_slice(b"").unwrap();
    smac.update(format!("v0:{now}:").as_bytes());
    smac.update(payload);
    let empty_slack_sig = format!("v0={}", hex::encode(smac.finalize().into_bytes()));
    assert!(WebhookVerifier::verify_slack("", now, payload, &empty_slack_sig, 300).is_err());
    assert!(WebhookVerifier::verify_slack("   ", now, payload, &empty_slack_sig, 300).is_err());

    use base64::Engine;
    let mut shmac = HmacSha256::new_from_slice(b"").unwrap();
    shmac.update(payload);
    let empty_shop_sig =
        base64::engine::general_purpose::STANDARD.encode(shmac.finalize().into_bytes());
    assert!(!WebhookVerifier::verify_shopify(
        b"",
        payload,
        &empty_shop_sig
    ));

    assert!(WebhookVerifier::sign_standard_webhook("", "msg_1", now, payload).is_err());
    assert!(WebhookVerifier::sign_standard_webhook("   ", "msg_1", now, payload).is_err());
    assert!(
        WebhookVerifier::verify_standard_webhook("", "msg_1", now, payload, "v1,AAAA", 300)
            .is_err()
    );
    assert!(
        WebhookVerifier::verify_standard_webhook("   ", "msg_1", now, payload, "v1,AAAA", 300)
            .is_err()
    );
    assert!(StandardWebhookConfig::try_new("").is_err());
    assert!(StandardWebhookConfig::try_new("   ").is_err());
    assert!(StandardWebhookConfig::try_new("whsec_").is_err());
}

#[test]
#[should_panic]
fn test_standard_webhook_config_new_rejects_empty_secret() {
    let _ = StandardWebhookConfig::new("");
}

#[tokio::test]
async fn test_standard_webhook_middleware_rejects_empty_config_secrets() {
    use axum::routing::post;
    use axum::Router;
    use tower::ServiceExt;

    let now = now_secs();
    let payload = br#"{"event":"x"}"#;
    let make_req = || {
        axum::http::Request::builder()
            .method("POST")
            .uri("/webhooks")
            .header(HEADER_WEBHOOK_ID, "msg_empty_cfg")
            .header(HEADER_WEBHOOK_TIMESTAMP, now.to_string())
            .header(HEADER_WEBHOOK_SIGNATURE, "v1,AAAA")
            .body(axum::body::Body::from(payload.to_vec()))
            .unwrap()
    };

    for secrets in [vec![], vec![String::new()]] {
        let cfg = StandardWebhookConfig {
            secrets,
            tolerance_secs: 300,
            max_body_bytes: DEFAULT_WEBHOOK_MAX_BODY_BYTES,
            replay_guard: Some(WebhookReplayGuard::default()),
        };
        let app = Router::new()
            .route("/webhooks", post(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(
                cfg,
                verify_standard_webhook_middleware,
            ));
        let res = app.oneshot(make_req()).await.unwrap();
        assert_eq!(res.status(), axum::http::StatusCode::UNAUTHORIZED);
    }
}

#[test]
fn test_replay_guard_ttl_scales_with_tolerance() {
    assert!(WebhookReplayGuard::default().ttl_secs() >= 2 * DEFAULT_WEBHOOK_TOLERANCE_SECS);
    let cfg = StandardWebhookConfig::new("whsec_bmV3X3NlY3JldA==");
    assert!(cfg.replay_guard.as_ref().unwrap().ttl_secs() >= 2 * DEFAULT_WEBHOOK_TOLERANCE_SECS);

    let longer = cfg.with_tolerance_secs(600);
    assert!(longer.replay_guard.as_ref().unwrap().ttl_secs() >= 1200);

    let shorter = longer.with_tolerance_secs(10);
    assert_eq!(shorter.replay_guard.as_ref().unwrap().ttl_secs(), 21);

    let clamped = shorter.with_replay_guard(Some(WebhookReplayGuard::new(5)));
    assert!(clamped.replay_guard.as_ref().unwrap().ttl_secs() >= 20);
}

#[tokio::test]
async fn test_standard_webhook_replay_rejected_after_tolerance_within_window() {
    use axum::routing::post;
    use axum::Router;
    use tower::ServiceExt;

    let secret = "whsec_bmV3X3NlY3JldA==";
    let tolerance = 2u64;
    let cfg = StandardWebhookConfig::new(secret).with_tolerance_secs(tolerance);
    assert!(cfg.replay_guard.as_ref().unwrap().ttl_secs() >= 2 * tolerance);

    let app = Router::new()
        .route("/webhooks/replay", post(|| async { "ok" }))
        .layer(axum::middleware::from_fn_with_state(
            cfg,
            verify_standard_webhook_middleware,
        ));

    // Sign at the forward edge of the tolerance window (now + tolerance).
    let ts = now_secs() + tolerance;
    let payload = br#"{"event":"invoice.paid","id":99}"#;
    let sig =
        WebhookVerifier::sign_standard_webhook(secret, "msg_replay_window", ts, payload).unwrap();

    let make_req = || {
        axum::http::Request::builder()
            .method("POST")
            .uri("/webhooks/replay")
            .header(HEADER_WEBHOOK_ID, "msg_replay_window")
            .header(HEADER_WEBHOOK_TIMESTAMP, ts.to_string())
            .header(HEADER_WEBHOOK_SIGNATURE, &sig)
            .body(axum::body::Body::from(payload.to_vec()))
            .unwrap()
    };

    let first = app.clone().oneshot(make_req()).await.unwrap();
    assert_eq!(first.status(), axum::http::StatusCode::OK);

    // Wait past `tolerance` seconds while remaining inside the signed timestamp window.
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;

    let replay = app.oneshot(make_req()).await.unwrap();
    assert_eq!(replay.status(), axum::http::StatusCode::CONFLICT);
}
