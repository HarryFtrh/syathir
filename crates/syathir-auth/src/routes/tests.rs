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
        let setup_resp = totp_setup(
            AuthUser(user.clone()),
            Some(Extension(totp_store.clone())),
        )
        .await;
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

        let re_setup_resp = totp_setup(
            AuthUser(user.clone()),
            Some(Extension(totp_store.clone())),
        )
        .await;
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
        assert_eq!(store.consume("st-123").await.as_deref(), Some("verifier-abc"));
        assert_eq!(store.consume("st-123").await, None);
    }
}
