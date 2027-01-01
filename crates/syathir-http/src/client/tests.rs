use super::*;
use serde_json::Value;

#[tokio::test]
async fn test_http_client_with_fake_and_assertions() {
    let (client, fake) = HttpClient::fake();

    fake.stub(
        "api.example.com/orders*",
        HttpResponse::json(&serde_json::json!({ "id": 42, "status": "shipped" }), 200),
    );

    let res = client
        .post("https://api.example.com/orders")
        .with_token("secret-token-123")
        .json(&serde_json::json!({ "item": "laptop" }))
        .send()
        .await
        .unwrap();

    assert_eq!(res.status(), 200);
    let val: Value = res.json_body().unwrap();
    assert_eq!(val["id"], 42);

    fake.assert_sent(|r| r.url.contains("orders") && r.has_header("authorization"));
    fake.assert_sent_times("api.example.com/orders*", 1);
    fake.assert_not_sent("api.stripe.com/*");
}

#[tokio::test]
async fn test_http_fake_unmatched_returns_error() {
    let (client, _fake) = HttpClient::fake();
    let res = client.get("https://unregistered-endpoint.org").send().await;
    assert!(matches!(res, Err(HttpClientError::StubNotFound { .. })));
}

#[tokio::test]
async fn test_http_client_propagates_json_serialization_error() {
    struct FailingSerialize;
    impl Serialize for FailingSerialize {
        fn serialize<S: serde::Serializer>(&self, _s: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("cannot serialize"))
        }
    }

    let (client, fake) = HttpClient::fake();
    let err = client
        .post("https://api.example.com/fail")
        .json(&FailingSerialize)
        .send()
        .await
        .unwrap_err();
    assert!(matches!(err, HttpClientError::Serialization(_)));
    fake.assert_nothing_sent();
}

#[tokio::test]
async fn test_http_client_w3c_trace_and_baggage_propagation() {
    let (client, fake) = HttpClient::fake();
    fake.stub("api.service.internal/*", HttpResponse::empty(200));

    let root_trace = syathir_core::W3cTraceContext::new_root();
    let mut baggage = syathir_core::W3cBaggage::new();
    baggage.insert("tenantId", "tenant_99");

    let _ = client
        .get("https://api.service.internal/data")
        .with_w3c_trace(&root_trace)
        .with_baggage(&baggage)
        .with_idempotency_key("idem-key-abc")
        .with_priority(1, true)
        .send()
        .await
        .unwrap();

    fake.assert_sent(|r| {
        let tp = r.header("traceparent").unwrap_or("");
        let bg = r.header("baggage").unwrap_or("");
        let xreq = r.header("request-id").unwrap_or("");
        let idem = r.header("idempotency-key").unwrap_or("");
        let priority = r.header("priority").unwrap_or("");

        tp.starts_with(&format!("00-{}-", root_trace.trace_id))
            && bg.contains("tenantId=tenant_99")
            && xreq == root_trace.trace_id
            && idem == "idem-key-abc"
            && priority == "u=1, i"
    });
}

#[tokio::test]
async fn test_circuit_breaker_opens_and_recovers() {
    let cb = CircuitBreaker::new(2, Duration::from_millis(20));
    assert_eq!(cb.state(), CircuitState::Closed);

    assert!(cb.call(async { Err::<(), _>("timeout 1") }).await.is_err());
    assert_eq!(cb.state(), CircuitState::Closed);

    assert!(cb.call(async { Err::<(), _>("timeout 2") }).await.is_err());
    assert_eq!(cb.state(), CircuitState::Open);
    assert!(!cb.allow());

    let blocked = cb.call(async { Ok::<_, &str>(123) }).await.unwrap_err();
    assert!(blocked.contains("Circuit breaker is open"));

    tokio::time::sleep(Duration::from_millis(25)).await;
    assert_eq!(cb.state(), CircuitState::HalfOpen);
    let ok = cb.call(async { Ok::<_, &str>(42) }).await.unwrap();
    assert_eq!(ok, 42);
    assert_eq!(cb.state(), CircuitState::Closed);
}

#[test]
fn test_http_client_non_retryable_errors_and_sensitive_headers() {
    assert!(!HttpClientError::BlockedUrl("ssrf".into()).is_retryable());
    assert!(!HttpClientError::ResponseTooLarge("too big".into()).is_retryable());
    assert!(HttpClientError::Network("conn reset".into()).is_retryable());

    assert!(is_sensitive_header("Authorization"));
    assert!(is_sensitive_header("Cookie"));
    assert!(is_sensitive_header("Proxy-Authorization"));
    assert!(is_sensitive_header("X-Api-Key"));
    assert!(is_sensitive_header("Api-Key"));
    assert!(is_sensitive_header("Webhook-Signature"));
    assert!(is_sensitive_header("X-Webhook-Signature"));
    assert!(!is_sensitive_header("Accept"));

    let a = reqwest::Url::parse("https://api.example.com/v1").unwrap();
    let b = reqwest::Url::parse("https://api.example.com:443/v2").unwrap();
    let c = reqwest::Url::parse("https://evil.example.net/steal").unwrap();
    assert!(same_origin(&a, &b));
    assert!(!same_origin(&a, &c));
}

#[tokio::test]
async fn test_http_client_try_new_and_build_error_fails_closed() {
    assert!(HttpClient::try_new().is_ok());
    assert!(!HttpClientError::ClientBuild("bad tls".into()).is_retryable());

    let cb = Arc::new(CircuitBreaker::new(1, Duration::from_secs(60)));
    let broken = HttpClient {
        inner: Err("simulated build error".into()),
        inner_no_cross_origin_redirect: Err("simulated build error".into()),
        fake: None,
        allow_private_ips: false,
        circuit_breaker: Some(cb.clone()),
    };

    let err = broken.get("https://example.com").send().await.unwrap_err();
    assert!(matches!(err, HttpClientError::ClientBuild(_)));
    assert_eq!(cb.state(), CircuitState::Closed);
}

#[tokio::test]
async fn test_circuit_breaker_half_open_does_not_deadlock_on_blocked_url() {
    let cb = Arc::new(CircuitBreaker::new(1, Duration::from_millis(15)));
    cb.record_failure();
    assert_eq!(cb.state(), CircuitState::Open);

    tokio::time::sleep(Duration::from_millis(25)).await;
    assert_eq!(cb.state(), CircuitState::HalfOpen);

    let client = HttpClient::new().with_circuit_breaker(cb.clone());
    let err = client
        .get("http://127.0.0.1/internal")
        .send()
        .await
        .unwrap_err();
    assert!(matches!(err, HttpClientError::BlockedUrl(_)));
    assert_eq!(cb.state(), CircuitState::HalfOpen);
    assert!(
        cb.allow(),
        "HalfOpen probe slot must be released after BlockedUrl"
    );
    cb.record_success();
    assert_eq!(cb.state(), CircuitState::Closed);
}

#[test]
fn test_query_preserves_url_fragment() {
    let client = HttpClient::new();
    let req = client
        .get("https://example.com/docs#section")
        .query("lang", "en")
        .query("v", "2");
    assert_eq!(req.url, "https://example.com/docs?lang=en&v=2#section");
}

#[test]
fn test_cloud_metadata_ip_blocking() {
    use std::net::IpAddr;

    // Cloud metadata & link-local ranges must be blocked
    for blocked in [
        "169.254.169.254",
        "169.254.170.2",
        "::ffff:169.254.169.254",
        "fe80::1",
        "fd00:ec2::254",
        "64:ff9b::169.254.169.254",
    ] {
        let ip: IpAddr = blocked.parse().unwrap();
        assert!(
            is_cloud_metadata_ip(&ip),
            "expected {blocked} to be blocked"
        );
    }

    // Loopback and private sidecar IPs must remain allowed
    for allowed in [
        "127.0.0.1",
        "::1",
        "10.0.0.5",
        "172.17.0.2",
        "192.168.1.10",
        "fc00::1",
    ] {
        let ip: IpAddr = allowed.parse().unwrap();
        assert!(
            !is_cloud_metadata_ip(&ip),
            "expected {allowed} to be allowed for sidecars"
        );
    }
}
