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
            .unwrap_or_else(|e| e.into_inner());
        let _g_env = crate::test_env::EnvGuard::set("APP_ENV", "local");
        let _g_url = crate::test_env::EnvGuard::remove("APP_URL");
        let _g_host = crate::test_env::EnvGuard::set("APP_HOST", "10.0.0.5");
        let _g_port = crate::test_env::EnvGuard::set("APP_PORT", "8443");

        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let Json(meta) = rt.block_on(oauth_metadata(None, HeaderMap::new()));
        assert_eq!(meta.issuer, "http://10.0.0.5:8443");
    }
}
