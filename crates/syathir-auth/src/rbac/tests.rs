use super::*;

#[cfg(test)]
mod rbac_tests {
    use super::*;

    #[test]
    fn test_casl_rules_export_and_rbac_registry() {
        let policy = RbacPolicy::new(["DIRECTOR"]);
        let admin_rules = policy.export_casl_rules("DIRECTOR", &[] as &[&str]);
        assert_eq!(
            admin_rules,
            vec![CaslRule {
                action: "manage".into(),
                subject: "all".into(),
                inverted: false,
            }]
        );

        let sales_rules =
            policy.export_casl_rules("SALES", &["menu:sales", "sales:write", "!sales:delete"]);
        assert!(sales_rules.contains(&CaslRule {
            action: "read".into(),
            subject: "sales".into(),
            inverted: false,
        }));
        assert!(sales_rules.contains(&CaslRule {
            action: "create".into(),
            subject: "sales".into(),
            inverted: false,
        }));
        assert!(sales_rules.contains(&CaslRule {
            action: "delete".into(),
            subject: "sales".into(),
            inverted: true,
        }));

        let registry = RbacRegistry::new()
            .route(
                "/api/v1/sales/orders/approve",
                &["menu:sales"],
                &["roles:write"],
            )
            .route("/api/v1/sales/", &["menu:sales"], &["sales:write"]);
        assert!(registry.is_allowed(
            &policy,
            true,
            "/api/v1/sales/orders",
            "SALES",
            &["menu:sales"]
        ));
        assert!(registry.is_allowed(
            &policy,
            false,
            "/api/v1/sales/orders",
            "SALES",
            &["sales:write"]
        ));
        assert!(!registry.is_allowed(
            &policy,
            false,
            "/api/v1/sales/orders/approve",
            "SALES",
            &["sales:write"]
        ));
        assert!(registry.is_allowed(
            &policy,
            false,
            "/api/v1/sales/orders/approve",
            "DIRECTOR",
            &[] as &[&str]
        ));
    }

    #[test]
    fn test_default_policy_has_no_hardcoded_roles() {
        let policy = RbacPolicy::default();
        assert!(!policy.is_super_role("ADMIN"));
        assert!(!policy.allows("ADMIN", &[] as &[&str], "orders:write"));
        assert!(policy.allows("ADMIN", &["*"], "orders:write"));
    }

    #[test]
    fn test_configured_super_role_and_wildcards() {
        let policy = RbacPolicy::default().with_super_role("ROOT_ADMIN");
        assert!(policy.allows("root_admin", &[] as &[&str], "billing:write"));

        let perms = vec!["menu:orders", "orders:*", "items:read"];
        assert!(policy.allows("STAFF", &perms, "menu:orders"));
        assert!(policy.allows("STAFF", &perms, "orders:write"));
        assert!(policy.allows("STAFF", &perms, "orders:cancel"));
        assert!(!policy.allows("STAFF", &perms, "items:write"));
    }

    #[test]
    fn test_privilege_escalation_blocked() {
        let policy = RbacPolicy::new(["ROOT_ADMIN"]);
        assert!(policy
            .check_role_assignment("MANAGER", "ROOT_ADMIN")
            .is_err());
        assert!(policy.check_role_assignment("MANAGER", "STAFF").is_ok());
        assert!(policy
            .check_role_assignment("ROOT_ADMIN", "ROOT_ADMIN")
            .is_ok());
    }

    #[test]
    fn test_permission_grant_anti_escalation() {
        let policy = RbacPolicy::new(["DIRECTOR"]);
        let hr_perms = [
            "menu:users",
            "users:write",
            "menu:customers",
            "customers:write",
        ];

        assert!(policy
            .check_permission_grant("DIRECTOR", &[] as &[&str], "SALES", &["accounting:write"])
            .is_ok());

        assert!(policy
            .check_permission_grant("HR_GA", &hr_perms, "DIRECTOR", &["menu:customers"])
            .is_err());

        assert!(policy
            .check_permission_grant("HR_GA", &hr_perms, "HR_GA", &["menu:customers"])
            .is_err());

        assert!(policy
            .check_permission_grant("HR_GA", &hr_perms, "SALES", &["accounting:write"])
            .is_err());

        assert!(policy
            .check_permission_grant(
                "HR_GA",
                &hr_perms,
                "SALES",
                &["menu:customers", "customers:write"]
            )
            .is_ok());
    }

    #[test]
    fn test_explicit_deny_and_abac_rules() {
        let policy = RbacPolicy::new(["DIRECTOR"]);
        let perms = vec!["sales:*", "!sales:delete"];
        assert!(policy.allows_multi(&["SALES", "CASHIER"], &perms, "sales:write"));
        assert!(!policy.allows_multi(&["SALES", "CASHIER"], &perms, "sales:delete"));
        assert!(!policy.allows("DIRECTOR", &perms, "sales:delete"));

        let rule = AbacRule::for_permission("orders:approve")
            .with_max_numeric("threshold", 50_000_000.0)
            .with_allowed_values("group", ["ops", "finance"]);
        let ok_ctx = AbacContext::new()
            .with_user_id(7)
            .with_owner_id(9)
            .with_str_attr("group", "ops")
            .with_num_attr("threshold", 10_000_000.0);
        let too_high_ctx = ok_ctx.clone().with_num_attr("threshold", 90_000_000.0);
        assert!(policy.allows_abac(
            &["MANAGER"],
            &["orders:approve"],
            "orders:approve",
            std::slice::from_ref(&rule),
            &ok_ctx
        ));
        assert!(!policy.allows_abac(
            &["MANAGER"],
            &["orders:approve"],
            "orders:approve",
            &[rule],
            &too_high_ctx
        ));
    }

    #[test]
    fn test_custom_casl_mapping_config() {
        let policy = RbacPolicy::default();
        let cfg = CaslMappingConfig {
            read_prefixes: vec!["nav:".to_string()],
            read_action: "view".to_string(),
            write_suffix: "manage".to_string(),
            write_actions: vec!["add".to_string(), "modify".to_string()],
            super_action: "admin".to_string(),
            super_subject: "everything".to_string(),
        };
        let rules = policy.export_casl_rules_with("USER", &["nav:reports", "reports:manage"], &cfg);
        assert!(rules.contains(&CaslRule {
            action: "view".into(),
            subject: "reports".into(),
            inverted: false
        }));
        assert!(rules.contains(&CaslRule {
            action: "add".into(),
            subject: "reports".into(),
            inverted: false
        }));
        assert!(rules.contains(&CaslRule {
            action: "modify".into(),
            subject: "reports".into(),
            inverted: false
        }));
    }

    #[test]
    fn test_abac_forbid_owner_enforces_maker_checker() {
        let policy = RbacPolicy::default();
        let rule = AbacRule::for_permission("po.approve").forbid_owner();
        let perms = vec!["po.approve"];

        let same_user = AbacContext::new().with_user_id(10).with_owner_id(10);
        assert!(!policy.allows_abac(
            &["manager"],
            &perms,
            "po.approve",
            std::slice::from_ref(&rule),
            &same_user
        ));

        let missing_owner = AbacContext::new().with_user_id(10);
        assert!(!policy.allows_abac(
            &["manager"],
            &perms,
            "po.approve",
            std::slice::from_ref(&rule),
            &missing_owner
        ));

        let different_approver = AbacContext::new().with_user_id(20).with_owner_id(10);
        assert!(policy.allows_abac(
            &["manager"],
            &perms,
            "po.approve",
            std::slice::from_ref(&rule),
            &different_approver
        ));
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn test_database_rbac_multi_role_scoped_cache_and_deny() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let store = DatabaseRbacStore::from_db(&db);
        store.ensure_tables().await.unwrap();

        db.exec("INSERT INTO roles (id, code, name) VALUES (1, 'SALES', 'Sales'), (2, 'AUDITOR', 'Auditor')", syathir_orm::params![])
            .await
            .unwrap();
        store
            .seed_permissions(&[
                ("sales:read", "sales", "Read sales"),
                ("sales:write", "sales", "Write sales"),
                ("audit:read", "audit", "Read audit"),
            ])
            .await
            .unwrap();
        store
            .set_role_permissions(1, &["sales:read".into(), "sales:write".into()])
            .await
            .unwrap();
        store
            .set_role_permissions(2, &["audit:read".into()])
            .await
            .unwrap();

        store.assign_role(42, "SALES").await.unwrap();
        store
            .assign_scoped_role(42, "AUDITOR", "branch", "JKT")
            .await
            .unwrap();
        store
            .deny_permission_for_user(42, "sales:write", "branch", "JKT")
            .await
            .unwrap();

        let global = store.effective_user_permissions(42, None).await.unwrap();
        assert_eq!(global.roles, vec!["SALES".to_string()]);
        assert!(global.permissions.contains(&"sales:write".to_string()));
        assert!(!global.permissions.contains(&"audit:read".to_string()));

        let jkt = store
            .effective_user_permissions(42, Some(("branch", "JKT")))
            .await
            .unwrap();
        assert!(jkt.roles.contains(&"AUDITOR".to_string()));
        assert!(jkt.permissions.contains(&"audit:read".to_string()));
        assert!(jkt.permissions.contains(&"!sales:write".to_string()));

        let policy = RbacPolicy::default();
        assert!(!policy.allows_multi(&jkt.roles, &jkt.permissions, "sales:write"));
        assert!(policy.allows_multi(&jkt.roles, &jkt.permissions, "audit:read"));
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn test_database_rbac_custom_table_names() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let tables = RbacTables {
            roles: "acl_roles".to_string(),
            permissions: "acl_perms".to_string(),
            role_permissions: "acl_role_perms".to_string(),
            user_roles: "acl_user_roles".to_string(),
            user_permissions: "acl_user_perms".to_string(),
            users: "accounts".to_string(),
            users_id_col: "id".to_string(),
            users_role_id_col: "primary_role_id".to_string(),
        };
        let store = DatabaseRbacStore::from_db(&db).with_tables(tables);
        store.ensure_tables().await.unwrap();
        let rid = store
            .upsert_role("EDITOR", "Editor", None, false)
            .await
            .unwrap();
        store
            .seed_permissions(&[("posts:read", "posts", "Read posts")])
            .await
            .unwrap();
        store
            .set_role_permissions(rid, &["posts:read".into()])
            .await
            .unwrap();
        store.assign_role(7, "EDITOR").await.unwrap();
        let eff = store.effective_user_permissions(7, None).await.unwrap();
        assert!(eff.roles.contains(&"EDITOR".to_string()));
        assert!(eff.permissions.contains(&"posts:read".to_string()));
    }

    #[test]
    fn test_rbac_registry_normalizes_encoded_and_traversal_paths() {
        let policy = RbacPolicy::default();
        let registry = RbacRegistry::new()
            .route("/api/v1/admin/users", &["admin:read"], &["admin:write"])
            .route("/api/v1/public/", &["public:read"], &["public:write"]);

        assert!(!registry.is_allowed(
            &policy,
            true,
            "/api/v1/public/../admin/users",
            "USER",
            &["public:read"]
        ));
        assert!(!registry.is_allowed(
            &policy,
            true,
            "/api/v1/public/%2e%2e/admin/users",
            "USER",
            &["public:read"]
        ));
        assert!(!registry.is_allowed(
            &policy,
            true,
            "/api/v1//admin%2fusers",
            "USER",
            &["public:read"]
        ));
        assert!(registry.is_allowed(
            &policy,
            true,
            "/api/v1/public/%2e%2e/admin/users",
            "USER",
            &["admin:read"]
        ));
    }

    #[test]
    fn test_rbac_registry_denies_invalid_utf8_percent_escape() {
        let policy = RbacPolicy::new(["SUPER_ADMIN"]);
        let registry = RbacRegistry::new()
            .route("/public/", &["public:read"], &["public:write"])
            .route("/admin/", &["admin:read"], &["admin:write"]);

        assert!(!registry.is_allowed(
            &policy,
            true,
            "/public/%2e%2e/admin/%ff",
            "USER",
            &["public:read"]
        ));
        assert!(!registry.is_allowed(
            &policy,
            true,
            "/public/%2e%2e/admin/%ff",
            "SUPER_ADMIN",
            &["*"]
        ));
    }

    #[test]
    fn test_abac_trims_required_and_fails_closed_on_empty_allowlist() {
        let policy = RbacPolicy::default();
        let rule =
            AbacRule::for_permission("orders:approve").with_max_numeric("threshold", 50_000.0);
        let too_high = AbacContext::new().with_num_attr("threshold", 99_000.0);
        assert!(!policy.allows_abac(
            &["MANAGER"],
            &["orders:approve"],
            " orders:approve ",
            &[rule],
            &too_high
        ));

        let empty_allowlist = AbacRule::for_permission("orders:approve")
            .with_allowed_values::<[&str; 0], &str>("group", []);
        let ctx = AbacContext::new().with_str_attr("group", "ops");
        assert!(!empty_allowlist.matches(&ctx));
        assert!(!policy.allows_abac(
            &["MANAGER"],
            &["orders:approve"],
            "orders:approve",
            &[empty_allowlist],
            &ctx
        ));
    }

    #[test]
    fn test_casl_export_unifies_super_denials_and_wildcards() {
        let policy = RbacPolicy::new(["DIRECTOR"]);
        let super_rules =
            policy.export_casl_rules("DIRECTOR", &["!menu:billing", "!orders:write", "!audit:*"]);
        assert!(super_rules.contains(&CaslRule {
            action: "read".into(),
            subject: "billing".into(),
            inverted: true,
        }));
        assert!(super_rules.contains(&CaslRule {
            action: "create".into(),
            subject: "orders".into(),
            inverted: true,
        }));
        assert!(super_rules.contains(&CaslRule {
            action: "manage".into(),
            subject: "audit".into(),
            inverted: true,
        }));

        let staff_rules = policy.export_casl_rules("STAFF", &["orders:*", "*:read"]);
        assert!(staff_rules.contains(&CaslRule {
            action: "manage".into(),
            subject: "orders".into(),
            inverted: false,
        }));
        assert!(staff_rules.contains(&CaslRule {
            action: "read".into(),
            subject: "all".into(),
            inverted: false,
        }));
    }

    #[cfg(all(feature = "database", feature = "redis"))]
    #[tokio::test]
    async fn test_database_rbac_bypasses_local_cache_on_redis_outage() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let store = DatabaseRbacStore::from_db(&db)
            .with_cache_ttl(std::time::Duration::from_secs(300))
            .with_redis_url("redis://127.0.0.1:1")
            .unwrap();
        store.ensure_tables().await.unwrap();
        let rid = store
            .upsert_role("EDITOR", "Editor", None, false)
            .await
            .unwrap();
        store
            .seed_permissions(&[("posts:read", "posts", "Read posts")])
            .await
            .unwrap();
        store
            .set_role_permissions(rid, &["posts:read".into()])
            .await
            .unwrap();
        store.assign_role(7, "EDITOR").await.unwrap();

        let eff1 = store.effective_user_permissions(7, None).await.unwrap();
        assert!(eff1.permissions.contains(&"posts:read".to_string()));

        // Mutate RBAC in DB via a separate store instance (simulating another pod)
        let other_pod = DatabaseRbacStore::from_db(&db);
        other_pod.set_role_permissions(rid, &[]).await.unwrap();

        // With Redis unreachable, local cache must NOT serve stale permissions
        let eff2 = store.effective_user_permissions(7, None).await.unwrap();
        assert!(
            !eff2.permissions.contains(&"posts:read".to_string()),
            "Stale local cache must be bypassed during Redis outage"
        );
    }
}
