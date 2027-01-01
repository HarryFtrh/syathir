use super::*;

#[cfg(test)]
mod route_lifecycle_tests {
    use super::*;
    use crate::provider::{MemoryUserProvider, UserProvider};
    use crate::totp::{MemoryTotpStore, Totp};

    #[tokio::test]
    async fn test_register_change_password_and_2fa_lifecycle() {
        let users = Arc::new(MemoryUserProvider::new());
        let auth = Auth::with_all(
            users.clone(),
            Arc::new(crate::MemoryTokenStore::new()),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        );
        let totp_store: Arc<dyn crate::TotpStore> = Arc::new(MemoryTotpStore::new());

        // 1. Register new user
        let reg_resp = register(
            Extension(auth.clone()),
            None,
            None,
            HeaderMap::new(),
            Json(RegisterRequest {
                email: "newuser@example.com".into(),
                password: "StrongPassword123!".into(),
                name: "New User".into(),
            }),
        )
        .await;
        assert_eq!(reg_resp.status(), StatusCode::CREATED);

        let dup_resp = register(
            Extension(auth.clone()),
            None,
            None,
            HeaderMap::new(),
            Json(RegisterRequest {
                email: "newuser@example.com".into(),
                password: "StrongPassword123!".into(),
                name: "Dup User".into(),
            }),
        )
        .await;
        assert_eq!(dup_resp.status(), StatusCode::CONFLICT);

        let user = users
            .find_by_email("newuser@example.com")
            .await
            .unwrap()
            .unwrap()
            .user;

        // 2. Change password with valid current password
        let chg_resp = change_password(
            AuthUser(user.clone()),
            Extension(auth.clone()),
            None,
            Json(ChangePasswordRequest {
                current_password: "StrongPassword123!".into(),
                new_password: "EvenStrongerPassword456!".into(),
            }),
        )
        .await;
        assert_eq!(chg_resp.status(), StatusCode::OK);
        let clear_cookie = chg_resp
            .headers()
            .get(axum::http::header::SET_COOKIE)
            .expect("change_password must emit Set-Cookie clear header")
            .to_str()
            .unwrap();
        assert!(clear_cookie.contains("Max-Age=0"));
        let updated = users
            .find_by_email("newuser@example.com")
            .await
            .unwrap()
            .unwrap();
        assert!(users
            .verify_password(&updated, "EvenStrongerPassword456!")
            .await
            .unwrap());

        // 3. 2FA setup -> verify -> disable
        let setup_resp =
            totp_setup(AuthUser(user.clone()), Some(Extension(totp_store.clone()))).await;
        assert_eq!(setup_resp.status(), StatusCode::OK);
        let state = totp_store.load(user.id).await.unwrap().unwrap();
        assert!(!state.enabled);

        let code = Totp::new(&state.secret_base32)
            .unwrap()
            .generate_current_code()
            .unwrap();
        let verify_resp = totp_verify(
            AuthUser(user.clone()),
            Some(Extension(auth.clone())),
            Some(Extension(totp_store.clone())),
            Json(TotpVerifyRequest { code }),
        )
        .await;
        assert_eq!(verify_resp.status(), StatusCode::OK);
        assert!(totp_store.load(user.id).await.unwrap().unwrap().enabled);

        let re_setup_resp =
            totp_setup(AuthUser(user.clone()), Some(Extension(totp_store.clone()))).await;
        assert_eq!(re_setup_resp.status(), StatusCode::CONFLICT);

        let unauth_disable = totp_disable(
            AuthUser(user.clone()),
            Extension(auth.clone()),
            Some(Extension(totp_store.clone())),
            None,
        )
        .await;
        assert_eq!(unauth_disable.status(), StatusCode::UNAUTHORIZED);

        let disable_resp = totp_disable(
            AuthUser(user.clone()),
            Extension(auth.clone()),
            Some(Extension(totp_store.clone())),
            Some(Json(TotpDisableRequest {
                password: Some("EvenStrongerPassword456!".into()),
                code: None,
            })),
        )
        .await;
        assert_eq!(disable_resp.status(), StatusCode::OK);
        assert!(totp_store.load(user.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn test_oauth_state_store_one_time_consume() {
        let store = crate::OAuthStateStore::new();
        store.store("st-123", "verifier-abc", 300).await;
        assert_eq!(store.peek("st-123").await.as_deref(), Some("verifier-abc"));
        assert_eq!(
            store.consume("st-123").await.as_deref(),
            Some("verifier-abc")
        );
        assert_eq!(store.consume("st-123").await, None);
    }

    #[tokio::test]
    async fn test_oauth_totp_pending_challenge_two_step_flow() {
        let user = User::new(11, "oauth2fa@example.com", "OAuth 2FA");
        let users = Arc::new(MemoryUserProvider::from_users([(
            user.clone(),
            crate::hasher::hash_password("StrongPassword123!").unwrap(),
        )]));
        let auth = Auth::with_all(
            users,
            Arc::new(crate::MemoryTokenStore::new()),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        );
        let state_store = crate::OAuthStateStore::new();
        let totp_store: Arc<dyn crate::TotpStore> = Arc::new(MemoryTotpStore::new());
        let secret = Totp::generate_secret();
        totp_store
            .save(
                user.id,
                crate::totp::UserTotpState {
                    secret_base32: secret.clone(),
                    enabled: true,
                    recovery_codes: Vec::new(),
                },
            )
            .await
            .unwrap();

        // Step 1: OAuth user verified, no TOTP code supplied -> 403 TOTP_REQUIRED + mfa_pending_token
        let step1 =
            finish_oauth_user_login(&auth, &state_store, Some(&totp_store), user.clone(), None)
                .await;
        assert_eq!(step1.status(), StatusCode::FORBIDDEN);
        let body1_bytes = axum::body::to_bytes(step1.into_body(), usize::MAX)
            .await
            .unwrap();
        let body1: serde_json::Value = serde_json::from_slice(&body1_bytes).unwrap();
        assert_eq!(body1["code"], "TOTP_REQUIRED");
        let pending = body1["mfa_pending_token"]
            .as_str()
            .expect("mfa_pending_token must be returned")
            .to_string();
        assert!(pending.starts_with("mfa_pending:"));

        // Invalid TOTP code does NOT consume the pending token
        let bad_step2 = oauth_callback(
            HeaderMap::new(),
            None,
            Some(Extension(state_store.clone())),
            Some(Extension(auth.clone())),
            Some(Extension(totp_store.clone())),
            Json(OAuthCallbackRequest {
                code: String::new(),
                state: String::new(),
                expected_state: None,
                code_verifier: None,
                totp_code: Some("000000".into()),
                mfa_pending_token: Some(pending.clone()),
            }),
        )
        .await;
        assert_eq!(bad_step2.status(), StatusCode::UNAUTHORIZED);
        assert!(state_store.peek(&pending).await.is_some());

        // Step 2: valid TOTP completes login and consumes the pending token
        let valid_code = Totp::new(&secret).unwrap().generate_current_code().unwrap();
        let ok_step2 = oauth_callback(
            HeaderMap::new(),
            None,
            Some(Extension(state_store.clone())),
            Some(Extension(auth.clone())),
            Some(Extension(totp_store.clone())),
            Json(OAuthCallbackRequest {
                code: String::new(),
                state: String::new(),
                expected_state: None,
                code_verifier: None,
                totp_code: Some(valid_code.clone()),
                mfa_pending_token: Some(pending.clone()),
            }),
        )
        .await;
        assert_eq!(ok_step2.status(), StatusCode::OK);
        let ok_bytes = axum::body::to_bytes(ok_step2.into_body(), usize::MAX)
            .await
            .unwrap();
        let ok_body: serde_json::Value = serde_json::from_slice(&ok_bytes).unwrap();
        assert!(ok_body["token"].as_str().is_some());

        // Pending token is single-use and cannot be replayed
        let replay = oauth_callback(
            HeaderMap::new(),
            None,
            Some(Extension(state_store)),
            Some(Extension(auth)),
            Some(Extension(totp_store)),
            Json(OAuthCallbackRequest {
                code: String::new(),
                state: String::new(),
                expected_state: None,
                code_verifier: None,
                totp_code: Some(valid_code),
                mfa_pending_token: Some(pending),
            }),
        )
        .await;
        assert_eq!(replay.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_revoke_session_revokes_refresh_token_family() {
        let user = User::new(22, "sess@example.com", "Sess User");
        let pw_hash = crate::hasher::hash_password("StrongPassword123!").unwrap();
        let users = Arc::new(MemoryUserProvider::from_users([(user.clone(), pw_hash)]));
        let reg = crate::SessionRegistry::new();
        let auth = Auth::with_all(
            users,
            Arc::new(crate::MemoryTokenStore::new()),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        )
        .with_session_registry(reg.clone());
        let rstore = crate::token::RefreshTokenStore::default();

        let login_res = login(
            Extension(auth.clone()),
            None,
            Some(Extension(rstore.clone())),
            None,
            None,
            HeaderMap::new(),
            Json(LoginRequest {
                email: "sess@example.com".into(),
                password: "StrongPassword123!".into(),
                remember_me: false,
                totp_code: None,
            }),
        )
        .await;
        assert_eq!(login_res.status(), StatusCode::OK);
        let login_bytes = axum::body::to_bytes(login_res.into_body(), usize::MAX)
            .await
            .unwrap();
        let login_body: serde_json::Value = serde_json::from_slice(&login_bytes).unwrap();
        let access_tok = login_body["token"].as_str().unwrap().to_string();
        let refresh_tok = login_body["refresh_token"].as_str().unwrap().to_string();
        let sid = crate::SessionRegistry::derive_session_id(&access_tok);

        // Rotate once to verify family_id is preserved across rotations
        let rot_res = refresh_token(
            Extension(auth.clone()),
            Some(Extension(rstore.clone())),
            None,
            None,
            HeaderMap::new(),
            Json(RefreshRequest {
                refresh_token: refresh_tok,
            }),
        )
        .await;
        assert_eq!(rot_res.status(), StatusCode::OK);
        let rot_bytes = axum::body::to_bytes(rot_res.into_body(), usize::MAX)
            .await
            .unwrap();
        let rot_body: serde_json::Value = serde_json::from_slice(&rot_bytes).unwrap();
        let rotated_access = rot_body["access_token"].as_str().unwrap().to_string();
        let rotated_refresh = rot_body["refresh_token"].as_str().unwrap().to_string();
        let rotated_sid = crate::SessionRegistry::derive_session_id(&rotated_access);
        assert!(reg
            .get_async(&sid)
            .await
            .unwrap()
            .unwrap()
            .refresh_family_id
            .is_some());
        assert_eq!(
            reg.get_async(&sid)
                .await
                .unwrap()
                .unwrap()
                .refresh_family_id,
            reg.get_async(&rotated_sid)
                .await
                .unwrap()
                .unwrap()
                .refresh_family_id
        );

        // Revoking the rotated session must revoke the entire refresh token family
        let rev_res = revoke_session(
            AuthUser(user),
            Extension(auth.clone()),
            Some(Extension(rstore.clone())),
            Path(rotated_sid),
        )
        .await;
        assert_eq!(rev_res.status(), StatusCode::OK);

        let after_rev = refresh_token(
            Extension(auth),
            Some(Extension(rstore)),
            None,
            None,
            HeaderMap::new(),
            Json(RefreshRequest {
                refresh_token: rotated_refresh,
            }),
        )
        .await;
        assert_eq!(after_rev.status(), StatusCode::UNAUTHORIZED);
    }

    #[cfg(feature = "passkey")]
    #[tokio::test]
    async fn test_passkey_login_finish_fails_closed_when_user_deleted() {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine;
        use ring::rand::SystemRandom;
        use ring::signature::{Ed25519KeyPair, KeyPair};
        use sha2::{Digest, Sha256};

        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();

        let store: Arc<dyn crate::passkey::PasskeyStore> =
            Arc::new(crate::passkey::MemoryPasskeyStore::new());
        store
            .store_challenge("chal-del", "login:example.test", 300)
            .await
            .unwrap();
        store
            .save_credential(crate::passkey::PasskeyRecord {
                credential: crate::passkey::StoredPasskeyCredential {
                    credential_id: "cred-deleted-user".into(),
                    public_key_spki: URL_SAFE_NO_PAD.encode(kp.public_key().as_ref()),
                    counter: 0,
                    user_id: "9999".into(), // Does not exist in auth provider
                    created_at_ms: 0,
                },
                alg: -8,
            })
            .await
            .unwrap();

        let mut auth_data = Sha256::digest(b"example.test").to_vec();
        auth_data.push(0x01); // UP flag
        auth_data.extend_from_slice(&1u32.to_be_bytes());
        let client_data =
            br#"{"type":"webauthn.get","challenge":"chal-del","origin":"https://example.test"}"#;
        let mut signed = auth_data.clone();
        signed.extend_from_slice(&Sha256::digest(client_data));
        let sig = kp.sign(&signed);

        let auth = Auth::memory(MemoryUserProvider::new());
        let resp = passkey_login_finish(
            Some(Extension(store)),
            Some(Extension(auth)),
            None,
            None,
            HeaderMap::new(),
            Json(PasskeyLoginFinishRequest {
                credential_id: Some("cred-deleted-user".into()),
                authenticator_data_b64: URL_SAFE_NO_PAD.encode(&auth_data),
                client_data_json_b64: URL_SAFE_NO_PAD.encode(client_data),
                signature_b64: URL_SAFE_NO_PAD.encode(sig.as_ref()),
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn test_oauth_metadata_uses_server_config_from_env() {
        let _lock = crate::test_env::LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _g_env = crate::test_env::EnvGuard::set("APP_ENV", "local");
        let _g_url = crate::test_env::EnvGuard::remove("APP_URL");
        let _g_host = crate::test_env::EnvGuard::set("APP_HOST", "192.0.2.5");
        let _g_port = crate::test_env::EnvGuard::set("APP_PORT", "8443");

        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let Json(meta) = rt.block_on(oauth_metadata(None, HeaderMap::new()));
        assert_eq!(meta.issuer, "http://192.0.2.5:8443");
    }

    #[tokio::test]
    async fn test_introspect_enforces_explicit_and_wildcard_deny_on_caller_claims() {
        let target_user = crate::User {
            id: 200,
            email: "target@example.com".into(),
            ..Default::default()
        };
        use crate::token::TokenStore;
        let users = Arc::new(MemoryUserProvider::from_users([(
            target_user.clone(),
            "StrongPassword123!",
        )]));
        let tokens = Arc::new(crate::MemoryTokenStore::new());
        let auth = Auth::with_all(
            users,
            tokens.clone(),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        );
        let target_token = tokens.issue("200").await.unwrap();

        let perm = auth
            .config()
            .introspect_permissions
            .first()
            .cloned()
            .unwrap_or_else(|| "auth:introspect".to_string());

        // Caller has both allow and explicit !deny for the introspect permission
        let denied_caller = crate::User {
            id: 100,
            role: "user".into(),
            permissions: vec![perm.clone(), format!("!{perm}")],
            ..Default::default()
        };

        let resp = introspect(
            AuthUser(denied_caller),
            Extension(auth.clone()),
            #[cfg(feature = "database")]
            None,
            None,
            Json(IntrospectRequest {
                token: target_token.clone(),
                token_type_hint: None,
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), 65_536)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body["active"], serde_json::json!(false));

        // Caller has wildcard !* deny even with a privileged role
        let wildcard_denied = crate::User {
            id: 101,
            role: auth
                .config()
                .introspect_roles
                .first()
                .cloned()
                .unwrap_or_else(|| "admin".to_string()),
            permissions: vec!["!*".into(), perm],
            ..Default::default()
        };

        let resp2 = introspect(
            AuthUser(wildcard_denied),
            Extension(auth),
            #[cfg(feature = "database")]
            None,
            None,
            Json(IntrospectRequest {
                token: target_token,
                token_type_hint: None,
            }),
        )
        .await;
        assert_eq!(resp2.status(), StatusCode::OK);
        let body2: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp2.into_body(), 65_536)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body2["active"], serde_json::json!(false));
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn test_introspect_fails_closed_503_when_rbac_store_errors() {
        let target_user = crate::User {
            id: 200,
            email: "target@example.com".into(),
            ..Default::default()
        };
        use crate::token::TokenStore;
        let users = Arc::new(MemoryUserProvider::from_users([(
            target_user,
            "StrongPassword123!",
        )]));
        let tokens = Arc::new(crate::MemoryTokenStore::new());
        let auth = Auth::with_all(
            users,
            tokens.clone(),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        );
        let target_token = tokens.issue("200").await.unwrap();

        // DB without ensure_tables() -> RBAC query fails with DB error
        let db = syathir_orm::Db::memory().await.unwrap();
        let broken_rbac = crate::rbac::DatabaseRbacStore::from_db(&db);

        let admin_caller = crate::User {
            id: 1,
            role: auth
                .config()
                .introspect_roles
                .first()
                .cloned()
                .unwrap_or_else(|| "admin".to_string()),
            permissions: auth.config().introspect_permissions.clone(),
            ..Default::default()
        };

        let resp = introspect(
            AuthUser(admin_caller),
            Extension(auth),
            Some(Extension(broken_rbac)),
            None,
            Json(IntrospectRequest {
                token: target_token,
                token_type_hint: None,
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn test_ip_throttle_keys_are_namespaced_per_auth_endpoint() {
        let existing = crate::User {
            id: 1,
            email: "alice@example.com".into(),
            is_active: true,
            ..Default::default()
        };
        let users = Arc::new(MemoryUserProvider::from_users([(
            existing,
            crate::hasher::hash_password("StrongPassword123!").unwrap(),
        )]));
        let throttler = Arc::new(crate::LoginThrottler::new(crate::ThrottleConfig {
            max_attempts: 5,
            window: std::time::Duration::from_secs(60),
            lockout: std::time::Duration::from_secs(300),
        }));
        let auth = Auth::with_all(
            users,
            Arc::new(crate::MemoryTokenStore::new()),
            throttler,
            "0123456789abcdef0123456789abcdef",
        );

        let ip = "203.0.113.42";
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", HeaderValue::from_static(ip));
        let peer = Some(Extension(axum::extract::ConnectInfo(
            "127.0.0.1:12345".parse::<std::net::SocketAddr>().unwrap(),
        )));

        // Exhaust 5 failed registrations from this IP
        for i in 0..5 {
            let resp = register(
                Extension(auth.clone()),
                peer,
                None,
                headers.clone(),
                Json(RegisterRequest {
                    name: "Bad".into(),
                    email: format!("bad{i}@example.com"),
                    password: "short".into(),
                }),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        }

        // 6th registration from the same IP is throttled (429)
        let locked_reg = register(
            Extension(auth.clone()),
            peer,
            None,
            headers,
            Json(RegisterRequest {
                name: "Locked".into(),
                email: "locked@example.com".into(),
                password: "StrongPassword123!".into(),
            }),
        )
        .await;
        assert_eq!(locked_reg.status(), StatusCode::TOO_MANY_REQUESTS);

        // Login from the exact same IP MUST NOT be locked out
        let login_res = auth
            .attempt_with_session(
                &crate::Credentials {
                    email: "alice@example.com".into(),
                    password: "StrongPassword123!".into(),
                },
                false,
                Some(ip.to_string()),
                None,
            )
            .await;
        assert!(
            login_res.is_ok(),
            "5 failed registrations from an IP must not lock out /login from that IP"
        );
    }

    #[tokio::test]
    async fn test_introspect_explicit_specific_deny_overrides_admin_role() {
        use crate::token::TokenStore;
        let target_user = crate::User {
            id: 201,
            email: "target201@example.com".into(),
            ..Default::default()
        };
        let users = Arc::new(MemoryUserProvider::from_users([(
            target_user,
            "StrongPassword123!",
        )]));
        let tokens = Arc::new(crate::MemoryTokenStore::new());
        let auth = Auth::with_all(
            users,
            tokens.clone(),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        );
        let target_token = tokens.issue("201").await.unwrap();

        // Non-DB branch: admin role with explicit `!auth.introspect` must be denied privileged
        // introspection even when default introspect_permissions includes `"*"`.
        let admin_denied = crate::User {
            id: 102,
            role: "admin".to_string(),
            permissions: vec!["!auth.introspect".to_string()],
            ..Default::default()
        };
        let resp = introspect(
            AuthUser(admin_denied),
            Extension(auth.clone()),
            #[cfg(feature = "database")]
            None,
            None,
            Json(IntrospectRequest {
                token: target_token.clone(),
                token_type_hint: None,
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), 65_536)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            body["active"],
            serde_json::json!(false),
            "admin with explicit !auth.introspect must not introspect another user's token"
        );

        #[cfg(feature = "database")]
        {
            let db = syathir_orm::Db::memory().await.unwrap();
            let rbac = crate::rbac::DatabaseRbacStore::from_db(&db);
            rbac.ensure_tables().await.unwrap();
            rbac.upsert_role("admin", "Admin", None, true)
                .await
                .unwrap();
            rbac.upsert_permission("auth.introspect", "auth", None)
                .await
                .unwrap();
            rbac.assign_role(103, "admin").await.unwrap();
            rbac.deny_permission_for_user(103, "auth.introspect", "", "")
                .await
                .unwrap();

            let db_admin_denied = crate::User {
                id: 103,
                role: "admin".to_string(),
                permissions: Vec::new(),
                ..Default::default()
            };
            let db_resp = introspect(
                AuthUser(db_admin_denied),
                Extension(auth),
                Some(Extension(rbac)),
                None,
                Json(IntrospectRequest {
                    token: target_token,
                    token_type_hint: None,
                }),
            )
            .await;
            assert_eq!(db_resp.status(), StatusCode::OK);
            let db_body: serde_json::Value = serde_json::from_slice(
                &axum::body::to_bytes(db_resp.into_body(), 65_536)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(
                db_body["active"],
                serde_json::json!(false),
                "DB RBAC admin with explicit !auth.introspect deny must not introspect another user's token"
            );
        }
    }

    #[tokio::test]
    async fn test_revoke_other_sessions_preserves_rotated_active_refresh_family() {
        let user = crate::User {
            id: 42,
            email: "rotate@example.com".into(),
            is_active: true,
            ..Default::default()
        };
        let users = Arc::new(MemoryUserProvider::from_users([(
            user.clone(),
            "StrongPassword123!",
        )]));
        let tokens = Arc::new(crate::MemoryTokenStore::new());
        let reg = crate::enterprise::SessionRegistry::new();
        let auth = Auth::with_all(
            users,
            tokens.clone(),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        )
        .with_session_registry(reg.clone());
        let rstore = crate::token::RefreshTokenStore::default();

        // Device A initial login
        let pair_a1 = rstore.issue_pair(tokens.as_ref(), "42").await.unwrap();
        let fam_a = rstore.family_of(&pair_a1.refresh_token).await.unwrap();
        let sid_a1 = crate::enterprise::SessionRegistry::derive_session_id(&pair_a1.access_token);
        reg.register_async(&sid_a1, 42, None, None, Vec::new(), None)
            .await
            .unwrap();
        reg.attach_refresh_family_async(&sid_a1, &fam_a)
            .await
            .unwrap();

        // Device A refresh rotation (new session_id, same refresh family)
        let pair_a2 = rstore
            .rotate(tokens.as_ref(), &pair_a1.refresh_token)
            .await
            .unwrap();
        let sid_a2 = crate::enterprise::SessionRegistry::derive_session_id(&pair_a2.access_token);
        reg.register_async(&sid_a2, 42, None, None, Vec::new(), None)
            .await
            .unwrap();
        reg.attach_refresh_family_async(&sid_a2, &fam_a)
            .await
            .unwrap();

        // Device B separate login (different refresh family)
        let pair_b1 = rstore.issue_pair(tokens.as_ref(), "42").await.unwrap();
        let fam_b = rstore.family_of(&pair_b1.refresh_token).await.unwrap();
        let sid_b1 = crate::enterprise::SessionRegistry::derive_session_id(&pair_b1.access_token);
        reg.register_async(&sid_b1, 42, None, None, Vec::new(), None)
            .await
            .unwrap();
        reg.attach_refresh_family_async(&sid_b1, &fam_b)
            .await
            .unwrap();

        // Caller on Device A (rotated token) revokes all other sessions
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", pair_a2.access_token)).unwrap(),
        );
        let resp = revoke_other_sessions(
            AuthUser(user),
            Extension(auth),
            Some(Extension(rstore.clone())),
            headers,
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), 65_536)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body["revoked_count"], serde_json::json!(2));

        // Device B's refresh family must be revoked
        assert!(
            rstore.family_of(&pair_b1.refresh_token).await.is_none(),
            "other device's refresh family must be revoked"
        );
        // Device A's active rotated refresh family must remain valid
        assert_eq!(
            rstore.family_of(&pair_a2.refresh_token).await.as_deref(),
            Some(fam_a.as_str()),
            "caller's active refresh family must remain valid after revoke_other_sessions"
        );
        assert!(
            rstore
                .rotate(tokens.as_ref(), &pair_a2.refresh_token)
                .await
                .is_ok(),
            "caller's active refresh token must still rotate cleanly"
        );
    }

    #[tokio::test]
    async fn test_register_and_change_password_reject_whitespace_only_passwords() {
        let user = crate::User {
            id: 77,
            email: "ws@example.com".into(),
            is_active: true,
            ..Default::default()
        };
        let users = Arc::new(MemoryUserProvider::from_users([(
            user.clone(),
            "StrongPassword123!",
        )]));
        let auth = Auth::with_all(
            users,
            Arc::new(crate::MemoryTokenStore::new()),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        );

        let reg_resp = register(
            Extension(auth.clone()),
            None,
            None,
            HeaderMap::new(),
            Json(RegisterRequest {
                name: "Test User".to_string(),
                email: "newuser@example.com".to_string(),
                password: "            ".to_string(),
            }),
        )
        .await;
        assert_eq!(reg_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let cp_resp = change_password(
            AuthUser(user),
            Extension(auth),
            None,
            Json(ChangePasswordRequest {
                current_password: "StrongPassword123!".to_string(),
                new_password: "            ".to_string(),
            }),
        )
        .await;
        assert_eq!(cp_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn test_introspect_db_rbac_ignores_stale_caller_claims() {
        use crate::token::TokenStore;
        let target_user = crate::User {
            id: 301,
            email: "target301@example.com".into(),
            ..Default::default()
        };
        let users = Arc::new(MemoryUserProvider::from_users([(
            target_user,
            "StrongPassword123!",
        )]));
        let tokens = Arc::new(crate::MemoryTokenStore::new());
        let auth = Auth::with_all(
            users,
            tokens.clone(),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        );
        let target_token = tokens.issue("301").await.unwrap();

        let db = syathir_orm::Db::memory().await.unwrap();
        let rbac = crate::rbac::DatabaseRbacStore::from_db(&db);
        rbac.ensure_tables().await.unwrap();

        // Caller carries stale admin role + introspect permission in JWT/session claims,
        // but has NO roles or permissions in the authoritative DB RBAC store.
        let stale_admin = crate::User {
            id: 302,
            role: "admin".to_string(),
            roles: vec!["admin".to_string()],
            permissions: auth.config().introspect_permissions.clone(),
            ..Default::default()
        };
        let resp = introspect(
            AuthUser(stale_admin),
            Extension(auth),
            Some(Extension(rbac)),
            None,
            Json(IntrospectRequest {
                token: target_token,
                token_type_hint: None,
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), 65_536)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            body["active"],
            serde_json::json!(false),
            "stale caller role/permissions must not grant privileged introspect when DB RBAC store is active"
        );
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn test_oauth_state_try_store_returns_err_on_db_failure() {
        let db = syathir_orm::Db::memory().await.unwrap();
        // Do NOT ensure table so INSERT fails with a DB error.
        let store = crate::OAuthStateStore::database_with_options(Arc::new(db.conn), false)
            .await
            .unwrap();
        let res = store.try_store("st-fail", "verifier-fail", 300).await;
        assert!(
            matches!(res, Err(syathir_core::SyathirError::Database(_))),
            "try_store must surface database persistence failures"
        );
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn test_oauth_authorize_returns_503_on_state_store_persistence_error() {
        let db = syathir_orm::Db::memory().await.unwrap();
        // Table intentionally not created -> try_store fails with Database error.
        let store = crate::OAuthStateStore::database_with_options(Arc::new(db.conn), false)
            .await
            .unwrap();
        let oauth = crate::OAuth::new(
            crate::SocialProvider::GitHub,
            "client-id",
            "client-secret",
            "https://app.example.com/auth/callback",
            vec!["read:user".to_string()],
        );
        let resp = oauth_authorize(Some(Extension(oauth)), Some(Extension(store))).await;
        assert_eq!(
            resp.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "oauth_authorize must return 503 when OAuthStateStore persistence fails"
        );
        assert!(
            resp.headers().get(axum::http::header::SET_COOKIE).is_none(),
            "oauth_authorize must not set state cookie when state persistence failed"
        );
    }

    #[cfg(feature = "passkey")]
    #[tokio::test]
    async fn test_passkey_login_finish_returns_503_on_store_errors_and_401_on_missing() {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine;
        use sha2::{Digest, Sha256};

        #[derive(Clone, Copy)]
        enum FailMode {
            ConsumeErr,
            ConsumeMissing,
            FindErr,
            FindMissing,
        }

        struct MockPasskeyStore(FailMode);

        #[async_trait::async_trait]
        impl crate::passkey::PasskeyStore for MockPasskeyStore {
            async fn store_challenge(
                &self,
                _challenge: &str,
                _rp_id: &str,
                _ttl_secs: u64,
            ) -> syathir_core::Result<()> {
                Ok(())
            }
            async fn consume_challenge(
                &self,
                _challenge: &str,
            ) -> syathir_core::Result<Option<String>> {
                match self.0 {
                    FailMode::ConsumeErr => {
                        Err(syathir_core::SyathirError::Database("redis down".into()))
                    }
                    FailMode::ConsumeMissing => Ok(None),
                    FailMode::FindErr | FailMode::FindMissing => {
                        Ok(Some("login:app.example.com".to_string()))
                    }
                }
            }
            async fn save_credential(
                &self,
                _record: crate::passkey::PasskeyRecord,
            ) -> syathir_core::Result<()> {
                Ok(())
            }
            async fn find_credential(
                &self,
                _credential_id: &str,
            ) -> syathir_core::Result<Option<crate::passkey::PasskeyRecord>> {
                match self.0 {
                    FailMode::FindErr => {
                        Err(syathir_core::SyathirError::Database("db timeout".into()))
                    }
                    FailMode::FindMissing | FailMode::ConsumeErr | FailMode::ConsumeMissing => {
                        Ok(None)
                    }
                }
            }
            async fn update_counter(
                &self,
                _credential_id: &str,
                _new_counter: u32,
            ) -> syathir_core::Result<()> {
                Ok(())
            }
        }

        let make_req = || {
            let mut auth_data = vec![0u8; 37];
            let rp_hash = Sha256::digest(b"app.example.com");
            auth_data[..32].copy_from_slice(&rp_hash);
            auth_data[32] = 0x01; // UP flag set
            let client_json = serde_json::json!({
                "type": "webauthn.get",
                "challenge": "test-challenge-123",
                "origin": "https://app.example.com"
            })
            .to_string();
            PasskeyLoginFinishRequest {
                credential_id: Some("cred-abc".to_string()),
                authenticator_data_b64: URL_SAFE_NO_PAD.encode(&auth_data),
                client_data_json_b64: URL_SAFE_NO_PAD.encode(client_json.as_bytes()),
                signature_b64: URL_SAFE_NO_PAD.encode(b"sig-placeholder"),
            }
        };

        let cases = [
            (
                FailMode::ConsumeErr,
                StatusCode::SERVICE_UNAVAILABLE,
                "consume_challenge error -> 503",
            ),
            (
                FailMode::ConsumeMissing,
                StatusCode::UNAUTHORIZED,
                "consume_challenge None -> 401",
            ),
            (
                FailMode::FindErr,
                StatusCode::SERVICE_UNAVAILABLE,
                "find_credential error -> 503",
            ),
            (
                FailMode::FindMissing,
                StatusCode::UNAUTHORIZED,
                "find_credential None -> 401",
            ),
        ];

        for (mode, expected, msg) in cases {
            let store: Arc<dyn crate::passkey::PasskeyStore> = Arc::new(MockPasskeyStore(mode));
            let resp = passkey_login_finish(
                Some(Extension(store)),
                None,
                None,
                None,
                HeaderMap::new(),
                Json(make_req()),
            )
            .await;
            assert_eq!(resp.status(), expected, "{msg}");
        }
    }

    #[tokio::test]
    async fn test_refresh_token_enforces_session_ownership_and_clears_revoked_scopes() {
        let users = Arc::new(MemoryUserProvider::new());
        let reg = crate::SessionRegistry::new();
        let auth = Auth::with_all(
            users.clone(),
            Arc::new(crate::MemoryTokenStore::new()),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        )
        .with_session_registry(reg.clone());
        let rstore = crate::token::RefreshTokenStore::default();

        let _ = register(
            Extension(auth.clone()),
            None,
            None,
            HeaderMap::new(),
            Json(RegisterRequest {
                name: "User A".into(),
                email: "usera@example.com".into(),
                password: "StrongPassword123!".into(),
            }),
        )
        .await;
        let _ = register(
            Extension(auth.clone()),
            None,
            None,
            HeaderMap::new(),
            Json(RegisterRequest {
                name: "User B".into(),
                email: "userb@example.com".into(),
                password: "StrongPassword123!".into(),
            }),
        )
        .await;

        let login_a = login(
            Extension(auth.clone()),
            None,
            Some(Extension(rstore.clone())),
            None,
            None,
            HeaderMap::new(),
            Json(LoginRequest {
                email: "usera@example.com".into(),
                password: "StrongPassword123!".into(),
                remember_me: false,
                totp_code: None,
            }),
        )
        .await;
        let body_a: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(login_a.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let access_a = body_a["token"].as_str().unwrap().to_string();
        let refresh_a = body_a["refresh_token"].as_str().unwrap().to_string();

        let login_b = login(
            Extension(auth.clone()),
            None,
            Some(Extension(rstore.clone())),
            None,
            None,
            HeaderMap::new(),
            Json(LoginRequest {
                email: "userb@example.com".into(),
                password: "StrongPassword123!".into(),
                remember_me: false,
                totp_code: None,
            }),
        )
        .await;
        let body_b: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(login_b.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let access_b = body_b["token"].as_str().unwrap().to_string();

        // Seed stale non-empty scopes on User A's prior session while User A has empty scopes in provider.
        let sid_a = crate::SessionRegistry::derive_session_id(&access_a);
        let user_a_rec = users
            .find_by_email("usera@example.com")
            .await
            .unwrap()
            .unwrap();
        reg.register_async(
            sid_a,
            user_a_rec.user.id,
            Some("10.0.0.1".into()),
            Some("AgentA".into()),
            vec!["tenant:stale".into()],
            None,
        )
        .await
        .unwrap();

        // 1. Rotate User A's refresh token while passing User B's bearer token in Authorization:
        //    must NOT revoke User B's token or inherit User B's session.
        let mut cross_headers = HeaderMap::new();
        cross_headers.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {access_b}").parse().unwrap(),
        );
        let rot1 = refresh_token(
            Extension(auth.clone()),
            Some(Extension(rstore.clone())),
            None,
            None,
            cross_headers,
            Json(RefreshRequest {
                refresh_token: refresh_a,
            }),
        )
        .await;
        assert_eq!(rot1.status(), StatusCode::OK);
        assert!(
            auth.tokens().subject(&access_b).await.unwrap().is_some(),
            "User B's access token must not be revoked when User A refreshes"
        );
        let rot1_body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(rot1.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let refresh_a2 = rot1_body["refresh_token"].as_str().unwrap().to_string();

        // 2. Rotate User A's refresh token with User A's own stale-scoped bearer token:
        //    fresh empty user.scopes must clear stale prev_session.scopes.
        let mut own_headers = HeaderMap::new();
        own_headers.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {access_a}").parse().unwrap(),
        );
        let rot2 = refresh_token(
            Extension(auth.clone()),
            Some(Extension(rstore.clone())),
            None,
            None,
            own_headers,
            Json(RefreshRequest {
                refresh_token: refresh_a2,
            }),
        )
        .await;
        assert_eq!(rot2.status(), StatusCode::OK);
        let rot2_body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(rot2.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let new_access_a = rot2_body["access_token"].as_str().unwrap();
        let new_sid_a = crate::SessionRegistry::derive_session_id(new_access_a);
        let new_sess = reg.get_async(&new_sid_a).await.unwrap().unwrap();
        assert!(
            new_sess.scopes.is_empty(),
            "revoked empty user scopes must not fall back to stale prev_session.scopes"
        );
    }

    #[tokio::test]
    async fn test_oauth_refuses_implicit_email_account_takeover_by_default() {
        let local_user = User::new(501, "victim@example.com", "Victim");
        let pw_hash = crate::hasher::hash_password("LocalPassword123!").unwrap();
        let oauth_only_user = User::new(502, "oauthonly@example.com", "OAuth Only");
        let linked_user = User::new(503, "linked@example.com", "Linked")
            .with_scope("oauth_sub", "sub-linked-503");

        let users = Arc::new(MemoryUserProvider::from_users([
            (local_user, pw_hash.clone()),
            (oauth_only_user, String::new()),
            (linked_user, pw_hash),
        ]));
        let auth_default = Auth::with_all(
            users.clone(),
            Arc::new(crate::MemoryTokenStore::new()),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        );
        let state_store = crate::OAuthStateStore::new();

        let attacker_social = crate::SocialUser {
            id: "attacker-sub-999".into(),
            name: Some("Attacker".into()),
            email: Some("victim@example.com".into()),
            avatar_url: None,
            token: "tok".into(),
            raw: serde_json::json!({}),
        };

        // 1. Default (oauth_auto_link_by_email = false) rejects implicit email-only login for password account
        let rejected =
            resolve_oauth_user_login(&auth_default, &state_store, None, &attacker_social, None)
                .await;
        assert_eq!(rejected.status(), StatusCode::CONFLICT);
        let rej_body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(rejected.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(rej_body["code"], "OAUTH_ACCOUNT_LINK_REQUIRED");

        // 2. Explicit opt-in with_oauth_auto_link_by_email(true) allows it
        let auth_auto_link = auth_default.clone().with_oauth_auto_link_by_email(true);
        let allowed =
            resolve_oauth_user_login(&auth_auto_link, &state_store, None, &attacker_social, None)
                .await;
        assert_eq!(allowed.status(), StatusCode::OK);

        // 3. Passwordless/magic-link account (empty password hash, no OAuth link) is also
        //    protected from implicit email-only takeover by default.
        let oauth_only_social = crate::SocialUser {
            id: "oauth-only-sub".into(),
            name: Some("OAuth Only".into()),
            email: Some("oauthonly@example.com".into()),
            avatar_url: None,
            token: "tok".into(),
            raw: serde_json::json!({}),
        };
        let res_oauth_only =
            resolve_oauth_user_login(&auth_default, &state_store, None, &oauth_only_social, None)
                .await;
        assert_eq!(res_oauth_only.status(), StatusCode::CONFLICT);

        // 4. Account already linked to matching oauth_sub is allowed by default
        let linked_social = crate::SocialUser {
            id: "sub-linked-503".into(),
            name: Some("Linked".into()),
            email: Some("linked@example.com".into()),
            avatar_url: None,
            token: "tok".into(),
            raw: serde_json::json!({}),
        };
        let res_linked =
            resolve_oauth_user_login(&auth_default, &state_store, None, &linked_social, None).await;
        assert_eq!(res_linked.status(), StatusCode::OK);

        // 5. Newly provisioned OAuth user can sign in again with the same subject,
        //    but a different subject with the same email is rejected with 409.
        let brand_new = crate::SocialUser {
            id: "provider-sub-new-1".into(),
            name: Some("Fresh OAuth".into()),
            email: Some("fresh@example.com".into()),
            avatar_url: None,
            token: "tok".into(),
            raw: serde_json::json!({}),
        };
        let created_res =
            resolve_oauth_user_login(&auth_default, &state_store, None, &brand_new, None).await;
        assert_eq!(created_res.status(), StatusCode::CREATED);

        let repeat_res =
            resolve_oauth_user_login(&auth_default, &state_store, None, &brand_new, None).await;
        assert_eq!(repeat_res.status(), StatusCode::OK);

        let different_sub = crate::SocialUser {
            id: "provider-sub-different-2".into(),
            ..brand_new
        };
        let hijacked_res =
            resolve_oauth_user_login(&auth_default, &state_store, None, &different_sub, None).await;
        assert_eq!(hijacked_res.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn test_verify_email_fails_closed_in_production_without_purpose_store() {
        let user = User::new(601, "verify-prod@example.com", "Verify Prod");
        let users = Arc::new(MemoryUserProvider::from_users([(
            user,
            crate::hasher::hash_password("StrongPassword123!").unwrap(),
        )]));
        let secret = "0123456789abcdef0123456789abcdef";
        let auth = Auth::with_all(
            users,
            Arc::new(crate::MemoryTokenStore::new()),
            Arc::new(crate::LoginThrottler::default()),
            secret,
        );
        let tok = crate::enterprise::generate_email_verification_token(
            "verify-prod@example.com",
            300,
            secret,
        )
        .unwrap();

        let resp_no_store = {
            let _lock = crate::test_env::LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _g_env = crate::test_env::EnvGuard::set("APP_ENV", "production");
            verify_email(
                Extension(auth.clone()),
                None,
                None,
                None,
                HeaderMap::new(),
                Json(VerifyEmailRequest { token: tok.clone() }),
            )
            .await
        };
        assert_eq!(resp_no_store.status(), StatusCode::SERVICE_UNAVAILABLE);

        // With PurposeTokenStore configured, production verification succeeds
        let store: Arc<dyn crate::enterprise::PurposeTokenStore> =
            Arc::new(crate::enterprise::MemoryPurposeTokenStore::new());
        let resp_with_store = {
            let _lock = crate::test_env::LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _g_env = crate::test_env::EnvGuard::set("APP_ENV", "production");
            verify_email(
                Extension(auth),
                Some(Extension(store)),
                None,
                None,
                HeaderMap::new(),
                Json(VerifyEmailRequest { token: tok }),
            )
            .await
        };
        assert_eq!(resp_with_store.status(), StatusCode::OK);
    }
}
