use super::*;

#[test]
fn test_google_redirect_url() {
    let social = OAuth::google(
        "client-123",
        "secret",
        "https://app.com/auth/google/callback",
    );
    let url = social.redirect_url("state-xyz");
    assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth"));
    assert!(url.contains("client_id=client-123"));
    assert!(url.contains("state=state-xyz"));
    assert!(url.contains("scope=openid%20email%20profile"));
}

#[test]
fn test_github_redirect_url() {
    let social = OAuth::github(
        "gh-client",
        "gh-sec",
        "https://app.com/auth/github/callback",
    );
    let url = social.redirect_url("random-state-token");
    assert!(url.starts_with("https://github.com/login/oauth/authorize"));
    assert!(url.contains("client_id=gh-client"));
    assert!(url.contains("state=random-state-token"));
    assert!(url.contains("scope=read%3Auser%20user%3Aemail"));
}

#[test]
fn test_custom_redirect_url() {
    let social = OAuth::custom(
        "keycloak-client",
        "keycloak-sec",
        "https://app.com/callback",
        "https://sso.corp.com/auth",
        "https://sso.corp.com/token",
        "https://sso.corp.com/userinfo",
    );
    let url = social.redirect_url("custom-state");
    assert!(url.starts_with("https://sso.corp.com/auth?"));
    assert!(url.contains("client_id=keycloak-client"));
    assert!(url.contains("state=custom-state"));
}

#[test]
fn test_microsoft_gitlab_discord_and_oidc_discovery_doc() {
    let ms = OAuth::microsoft("common", "ms-id", "ms-sec", "https://app.test/cb");
    let ms_url = ms.redirect_url("st1");
    assert!(ms_url.starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/authorize"));
    assert!(ms_url.contains("client_id=ms-id"));

    let gl = OAuth::gitlab(
        "https://git.corp.local/",
        "gl-id",
        "gl-sec",
        "https://app.test/cb",
    );
    let gl_url = gl.redirect_url("st2");
    assert!(gl_url.starts_with("https://git.corp.local/oauth/authorize"));
    assert!(gl_url.contains("read_user"));

    let dc = OAuth::discord("dc-id", "dc-sec", "https://app.test/cb");
    let dc_url = dc.redirect_url("st3");
    assert!(dc_url.starts_with("https://discord.com/api/oauth2/authorize"));
    assert!(dc_url.contains("identify"));

    let doc = serde_json::json!({
        "authorization_endpoint": "https://auth.example.com/realms/main/protocol/openid-connect/auth",
        "token_endpoint": "https://auth.example.com/realms/main/protocol/openid-connect/token",
        "userinfo_endpoint": "https://auth.example.com/realms/main/protocol/openid-connect/userinfo"
    });
    let oidc = OAuth::from_oidc_discovery_doc(&doc, "kc-id", "kc-sec", "https://app.test/cb")
        .expect("valid oidc doc");
    assert!(oidc
        .redirect_url("st4")
        .starts_with("https://auth.example.com/realms/main/protocol/openid-connect/auth?"));

    let bad_doc = serde_json::json!({ "authorization_endpoint": "https://auth.example.com/auth" });
    assert!(
        OAuth::from_oidc_discovery_doc(&bad_doc, "kc-id", "kc-sec", "https://app.test/cb").is_err()
    );
}

#[test]
fn test_oauth_debug_redacts_secret_and_state_verification() {
    let social = OAuth::github("gh-id", "top-secret-client-secret", "https://app.com/cb");
    let debug_str = format!("{social:?}");
    assert!(debug_str.contains("[REDACTED]"));
    assert!(!debug_str.contains("top-secret-client-secret"));

    let state = OAuth::generate_state();
    assert_eq!(state.len(), crate::token::SECURE_TOKEN_BYTES * 2);
    assert!(OAuth::verify_state(&state, &state).is_ok());
    assert!(OAuth::verify_state(&state, "wrong").is_err());
    assert!(OAuth::verify_state("", "").is_err());
}

#[test]
fn test_extract_profile_id_rejects_missing_or_null() {
    assert!(extract_profile_id(&serde_json::json!({})).is_err());
    assert!(extract_profile_id(&serde_json::json!({"id": null})).is_err());
    assert!(extract_profile_id(&serde_json::json!({"id": "null"})).is_err());
    assert!(extract_profile_id(&serde_json::json!({"id": ""})).is_err());
    assert_eq!(
        extract_profile_id(&serde_json::json!({"id": 12345})).unwrap(),
        "12345"
    );
    assert_eq!(
        extract_profile_id(&serde_json::json!({"sub": "google-sub-1"})).unwrap(),
        "google-sub-1"
    );
}

#[test]
fn test_oauth_try_new_and_try_custom() {
    let oauth = OAuth::try_new(
        SocialProvider::Google,
        "cid",
        "csec",
        "https://app.test/callback",
        vec!["openid".to_string()],
    )
    .unwrap();
    assert!(oauth.redirect_url("st").contains("client_id=cid"));

    let custom = OAuth::try_custom(
        "cid",
        "csec",
        "https://app.test/callback",
        "https://idp.test/auth",
        "https://idp.test/token",
        "https://idp.test/userinfo",
    )
    .unwrap();
    assert!(custom
        .redirect_url("st")
        .starts_with("https://idp.test/auth?"));
}

#[cfg(feature = "oauth")]
#[tokio::test]
async fn test_read_oauth_json_bounded_rejects_non_2xx_without_body_leak() {
    use super::providers::read_oauth_json_bounded;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf).await;
        let body = r#"{"access_token":"should-never-parse","secret":"upstream-secret-leak"}"#;
        let resp = format!(
            "HTTP/1.1 502 Bad Gateway\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = sock.write_all(resp.as_bytes()).await;
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let resp = client
        .get(format!("http://{addr}/token"))
        .send()
        .await
        .unwrap();
    let err = read_oauth_json_bounded::<Value>(resp, "OAuth token")
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("HTTP 502"), "unexpected error: {msg}");
    assert!(
        !msg.contains("upstream-secret-leak"),
        "error must not leak upstream response body: {msg}"
    );
    server.await.unwrap();
}
