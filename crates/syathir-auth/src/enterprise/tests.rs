use super::*;

#[cfg(test)]
mod enterprise_tests {
    use super::*;

    #[test]
    fn device_session_registry_tracks_and_revokes_other_devices() {
        let reg = SessionRegistry::new();
        reg.register(
            "sess-1",
            42,
            Some("192.0.2.1".into()),
            Some("Chrome".into()),
            vec!["read".into()],
        );
        reg.register(
            "sess-2",
            42,
            Some("192.0.2.2".into()),
            Some("Safari".into()),
            vec!["read".into(), "write".into()],
        );
        reg.register("sess-3", 99, None, None, vec![]);

        assert_eq!(reg.list_for_user(42).len(), 2);
        assert!(reg.touch("sess-1"));
        assert_eq!(reg.revoke_others(42, "sess-1"), 1);
        assert_eq!(reg.list_for_user(42).len(), 1);
        assert_eq!(reg.list_for_user(99).len(), 1);
        assert!(reg.revoke("sess-1"));
        assert!(reg.list_for_user(42).is_empty());
    }

    #[test]
    fn impersonation_emits_start_and_stop_audit_events() {
        let (ctx, start_ev) = ImpersonationContext::start(1, 77, "Support ticket #1042");
        assert_eq!(start_ev.action, "impersonation.started");
        assert_eq!(start_ev.actor_user_id, 1);
        assert_eq!(start_ev.target_user_id, 77);

        let stop_ev = ctx.stop();
        assert_eq!(stop_ev.action, "impersonation.stopped");
        assert_eq!(stop_ev.reason, "Support ticket #1042");
    }

    #[test]
    fn magic_link_and_email_verification_tokens_are_purpose_isolated() {
        let secret = "super-secret-32-byte-signing-key-for-tests";
        let magic = generate_magic_link_token("alice@example.com", 300, secret).unwrap();
        assert_eq!(
            verify_magic_link_token(&magic, secret).unwrap(),
            "alice@example.com"
        );

        assert!(verify_email_verification_token(&magic, secret).is_err());

        let verify = generate_email_verification_token("bob@example.com", 300, secret).unwrap();
        assert_eq!(
            verify_email_verification_token(&verify, secret).unwrap(),
            "bob@example.com"
        );
        assert!(verify_magic_link_token(&verify, secret).is_err());
        assert!(verify_email_verification_token(&verify, "wrong-secret").is_err());
    }

    #[test]
    fn verify_and_consume_purpose_tokens_reject_replay() {
        let secret = "super-secret-32-byte-signing-key-for-tests";
        let magic = generate_magic_link_token("once@example.com", 300, secret).unwrap();
        assert_eq!(
            verify_and_consume_magic_link_token(&magic, secret).unwrap(),
            "once@example.com"
        );
        assert!(verify_and_consume_magic_link_token(&magic, secret).is_err());

        let email_tok =
            generate_email_verification_token("verify@example.com", 300, secret).unwrap();
        assert_eq!(
            verify_and_consume_email_verification_token(&email_tok, secret).unwrap(),
            "verify@example.com"
        );
        assert!(verify_and_consume_email_verification_token(&email_tok, secret).is_err());
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn database_device_session_registry_persists_across_instances() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let store1 = DatabaseSessionRegistryStore::from_db(&db);
        store1.ensure_table().await.unwrap();
        let reg1 = SessionRegistry::with_store(Arc::new(store1));
        reg1.register_async(
            "sess-a",
            10,
            Some("127.0.0.1".into()),
            Some("Firefox".into()),
            vec!["tenant:1".into()],
            Some(std::time::Duration::from_secs(3600)),
        )
        .await
        .unwrap();
        reg1.register_async(
            "sess-b",
            10,
            Some("192.0.2.5".into()),
            Some("Chrome".into()),
            vec![],
            Some(std::time::Duration::from_secs(3600)),
        )
        .await
        .unwrap();

        // New registry instance connected to the same DB must see both sessions.
        let reg2 = SessionRegistry::database(db);
        assert_eq!(reg2.list_for_user_async(10).await.unwrap().len(), 2);
        assert!(reg2.touch_async("sess-a").await.unwrap());
        assert_eq!(reg2.revoke_others_async(10, "sess-a").await.unwrap(), 1);
        assert_eq!(reg2.list_for_user_async(10).await.unwrap().len(), 1);
        assert!(reg2.revoke_async("sess-a").await.unwrap());
        assert!(reg2.list_for_user_async(10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn purpose_token_store_memory_enforces_single_use() {
        let secret = "super-secret-32-byte-signing-key-for-tests";
        let store = MemoryPurposeTokenStore::new();

        let magic = generate_magic_link_token("dist@example.com", 300, secret).unwrap();
        assert_eq!(
            verify_and_consume_magic_link_token_with(&magic, secret, &store)
                .await
                .unwrap(),
            "dist@example.com"
        );
        assert!(
            verify_and_consume_magic_link_token_with(&magic, secret, &store)
                .await
                .is_err()
        );

        let verify = generate_email_verification_token("dist-v@example.com", 300, secret).unwrap();
        assert_eq!(
            verify_and_consume_email_verification_token_with(&verify, secret, &store)
                .await
                .unwrap(),
            "dist-v@example.com"
        );
        assert!(
            verify_and_consume_email_verification_token_with(&verify, secret, &store)
                .await
                .is_err()
        );
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn purpose_token_store_database_enforces_single_use_across_instances() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let store1 = DatabasePurposeTokenStore::from_db(&db);
        store1.ensure_table().await.unwrap();
        let store2 = DatabasePurposeTokenStore::from_db(&db);

        let secret = "super-secret-32-byte-signing-key-for-tests";
        let magic = generate_magic_link_token("db-pod@example.com", 300, secret).unwrap();
        assert_eq!(
            verify_and_consume_magic_link_token_with(&magic, secret, &store1)
                .await
                .unwrap(),
            "db-pod@example.com"
        );
        // Second pod sharing the same DB must reject replay
        assert!(
            verify_and_consume_magic_link_token_with(&magic, secret, &store2)
                .await
                .is_err()
        );
    }

    #[test]
    fn purpose_tokens_reject_secrets_shorter_than_32_bytes() {
        let short_16 = "0123456789abcdef";
        assert_eq!(short_16.len(), 16);
        let short_31 = "0123456789abcdef0123456789abcde";
        assert_eq!(short_31.len(), 31);
        let valid_32 = "0123456789abcdef0123456789abcdef";
        assert_eq!(valid_32.len(), 32);

        assert!(generate_magic_link_token("a@b.com", 300, short_16).is_err());
        assert!(generate_magic_link_token("a@b.com", 300, short_31).is_err());
        assert!(generate_email_verification_token("a@b.com", 300, short_16).is_err());
        assert!(generate_email_verification_token("a@b.com", 300, short_31).is_err());

        let tok = generate_magic_link_token("a@b.com", 300, valid_32).unwrap();
        assert!(verify_magic_link_token(&tok, short_16).is_err());
        assert!(verify_magic_link_token(&tok, short_31).is_err());
        assert_eq!(verify_magic_link_token(&tok, valid_32).unwrap(), "a@b.com");
    }
}
