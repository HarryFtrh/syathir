use super::*;

#[test]
fn test_new_app_creates_all_bins() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let temp_dir = std::env::temp_dir().join(format!("syathir_test_{nanos}"));
    let res = new_app("sample-app", &temp_dir, "svelte");

    assert!(res.is_ok(), "new_app failed: {:?}", res.err());

    let app_dir = temp_dir.join("sample_app");
    assert!(app_dir.join("Cargo.toml").exists());
    assert!(app_dir.join("src/main.rs").exists());
    assert!(app_dir.join("src/config.rs").exists());
    assert!(app_dir.join("src/modules/mod.rs").exists());
    let lib_rs = fs::read_to_string(app_dir.join("src/lib.rs")).unwrap();
    assert!(lib_rs.contains("#[path = \"../db/migrations/mod.rs\"]"));
    assert!(lib_rs.contains("pub mod migrations;"));
    assert!(app_dir.join("db/migrations/mod.rs").exists());
    let has_users_mig = fs::read_dir(app_dir.join("db/migrations"))
        .unwrap()
        .flatten()
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .ends_with("_create_users_table.rs")
        });
    assert!(
        has_users_mig,
        "expected initial Rust Blueprint users migration in db/migrations/"
    );
    assert!(!app_dir.join("database/fixtures").exists());
    assert!(app_dir.join("db/seeders/database_seeder.rs").exists());
    assert!(app_dir.join("db/seeders/mod.rs").exists());
    assert!(app_dir.join("public/favicon.svg").exists());
    assert!(app_dir.join("schema.syathir").exists());
    assert!(app_dir.join("package.json").exists());
    assert!(app_dir.join("vite.config.js").exists());
    assert!(!app_dir.join("tailwind.config.js").exists());
    assert!(!app_dir.join("postcss.config.js").exists());
    let vite_cfg = fs::read_to_string(app_dir.join("vite.config.js")).unwrap();
    assert!(vite_cfg.contains("@tailwindcss/vite"));
    let app_css = fs::read_to_string(app_dir.join("web/app.css")).unwrap();
    assert!(app_css.contains(r#"@import "tailwindcss";"#));
    assert!(app_dir.join("web/app.js").exists());
    assert!(app_dir.join("web/pages/Welcome.svelte").exists());
    assert!(app_dir.join("web/pages/Dashboard.svelte").exists());
    assert!(app_dir.join("web/pages/Auth/Login.svelte").exists());
    assert!(app_dir.join("web/app.css").exists());

    assert!(!app_dir.join("src/bin").exists());
    let env_content = fs::read_to_string(app_dir.join(".env")).unwrap();
    assert!(env_content.contains("CSRF_HEADER_NAME=csrf-token"));
    assert!(!app_dir.join("deploy").exists());
    assert!(!app_dir.join("Dockerfile").exists());

    let api_res = new_app("api-app", &temp_dir, "api");
    assert!(api_res.is_ok(), "new_app api failed: {:?}", api_res.err());
    let api_dir = temp_dir.join("api_app");
    assert!(api_dir.join("src/main.rs").exists());
    assert!(api_dir.join("src/modules/mod.rs").exists());
    assert!(!api_dir.join("package.json").exists());
    assert!(!api_dir.join("public").exists());

    let vue_res = new_app("vue-app", &temp_dir, "vue");
    assert!(vue_res.is_ok(), "new_app vue failed: {:?}", vue_res.err());
    let vue_dir = temp_dir.join("vue_app");
    assert!(vue_dir.join("web/pages/Welcome.vue").exists());
    assert!(vue_dir.join("web/pages/Dashboard.vue").exists());
    assert!(vue_dir.join("web/pages/Auth/Login.vue").exists());

    generate_cmd(
        &vue_dir.join("schema.syathir"),
        &vue_dir,
        &schema::GeneratorOptions {
            dialect: "sqlite".to_string(),
            inertia: false,
            factories: true,
            api_only: false,
            modular: true,
            flutter: false,
            sql_migrations: false,
            stubs_dir: None,
        },
    )
    .expect("modular schema generate should succeed");
    assert!(vue_dir.join("src/modules/enums.rs").exists());
    assert!(vue_dir.join("src/modules/user/mod.rs").exists());
    assert!(vue_dir.join("src/modules/user/models.rs").exists());
    assert!(vue_dir.join("src/modules/user/controllers.rs").exists());
    assert!(!vue_dir.join("src/models").exists());
    assert!(!vue_dir.join("src/http").exists());
    assert!(!vue_dir.join("src/resources").exists());
    assert!(!vue_dir.join("src/factories").exists());

    let react_res = new_app("react-app", &temp_dir, "react");
    assert!(
        react_res.is_ok(),
        "new_app react failed: {:?}",
        react_res.err()
    );
    let react_dir = temp_dir.join("react_app");
    assert!(react_dir.join("web/app.tsx").exists());
    assert!(react_dir.join("web/pages/Welcome.tsx").exists());
    assert!(react_dir.join("web/pages/Dashboard.tsx").exists());
    assert!(react_dir.join("web/pages/Auth/Login.tsx").exists());

    key_generate_cmd(&react_dir).unwrap();
    let env_after = fs::read_to_string(react_dir.join(".env")).unwrap();
    let key_line = env_after
        .lines()
        .find(|l| l.starts_with("APP_KEY=base64:"))
        .expect("APP_KEY should have base64: prefix");
    let b64_part = key_line.trim_start_matches("APP_KEY=base64:");
    assert_eq!(b64_part.len(), 44);
    assert!(b64_part.ends_with('='));

    add_event("Billing/InvoicePaid", &react_dir).unwrap();
    assert!(react_dir
        .join("src/modules/billing/invoice_paid.rs")
        .exists());
    let event_code =
        fs::read_to_string(react_dir.join("src/modules/billing/invoice_paid.rs")).unwrap();
    assert!(event_code.contains("pub struct InvoicePaid"));

    add_policy("Billing/Invoice", &react_dir).unwrap();
    assert!(react_dir
        .join("src/modules/billing/invoice_policy.rs")
        .exists());

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_queue_cli_commands_parsing() {
    use clap::Parser;

    let cli = Cli::try_parse_from(["syathir", "queue", "stats", "--queue", "emails"]).unwrap();
    match cli.command {
        Commands::Queue { action } => match *action {
            QueueCmd::Stats { queue, .. } => assert_eq!(queue, "emails"),
            _ => panic!("Expected QueueCmd::Stats"),
        },
        _ => panic!("Expected Queue command"),
    }

    let cli = Cli::try_parse_from(["syathir", "queue", "failed", "--limit", "25"]).unwrap();
    match cli.command {
        Commands::Queue { action } => match *action {
            QueueCmd::Failed { limit, queue, .. } => {
                assert_eq!(limit, 25);
                assert_eq!(queue, "default");
            }
            _ => panic!("Expected QueueCmd::Failed"),
        },
        _ => panic!("Expected Queue command"),
    }

    let cli = Cli::try_parse_from(["syathir", "queue", "retry", "job-999"]).unwrap();
    match cli.command {
        Commands::Queue { action } => match *action {
            QueueCmd::Retry { id, queue, .. } => {
                assert_eq!(id, "job-999");
                assert_eq!(queue, "default");
            }
            _ => panic!("Expected QueueCmd::Retry"),
        },
        _ => panic!("Expected Queue command"),
    }

    let cli =
        Cli::try_parse_from(["syathir", "queue", "retry", "all", "--queue", "orders"]).unwrap();
    match cli.command {
        Commands::Queue { action } => match *action {
            QueueCmd::Retry { id, queue, .. } => {
                assert_eq!(id, "all");
                assert_eq!(queue, "orders");
            }
            _ => panic!("Expected QueueCmd::Retry"),
        },
        _ => panic!("Expected Queue command"),
    }

    let cli =
        Cli::try_parse_from(["syathir", "queue", "flush", "--queue", "notifications"]).unwrap();
    match cli.command {
        Commands::Queue { action } => match *action {
            QueueCmd::Flush { queue, .. } => assert_eq!(queue, "notifications"),
            _ => panic!("Expected QueueCmd::Flush"),
        },
        _ => panic!("Expected Queue command"),
    }

    let cli = Cli::try_parse_from([
        "syathir",
        "schedule",
        "history",
        "--task",
        "sync_orders",
        "--limit",
        "15",
    ])
    .unwrap();
    match cli.command {
        Commands::Schedule { action, .. } => match action {
            ScheduleCmd::History { task, limit } => {
                assert_eq!(task.as_deref(), Some("sync_orders"));
                assert_eq!(limit, 15);
            }
            _ => panic!("Expected Schedule History subcommand"),
        },
        _ => panic!("Expected Schedule command"),
    }

    let cli = Cli::try_parse_from(["syathir", "schedule", "failed", "--limit", "20"]).unwrap();
    match cli.command {
        Commands::Schedule { action, .. } => match action {
            ScheduleCmd::Failed { limit } => assert_eq!(limit, 20),
            _ => panic!("Expected Schedule Failed subcommand"),
        },
        _ => panic!("Expected Schedule command"),
    }

    let cli = Cli::try_parse_from(["syathir", "db", "wipe", "--force"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Db { action } if matches!(*action, DbCmd::Wipe { force: true, .. })
    ));

    // Legacy colon-style commands must be rejected
    assert!(Cli::try_parse_from(["syathir", "db:wipe", "--force"]).is_err());
    assert!(Cli::try_parse_from(["syathir", "key:generate"]).is_err());
    assert!(Cli::try_parse_from(["syathir", "migrate:fresh"]).is_err());
    assert!(Cli::try_parse_from(["syathir", "cache:clear"]).is_err());
    assert!(Cli::try_parse_from(["syathir", "route:list"]).is_err());

    let cli = Cli::try_parse_from(["syathir", "queue", "pause"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Queue { action } if matches!(*action, QueueCmd::Pause { .. })
    ));

    let cli = Cli::try_parse_from(["syathir", "queue", "resume"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Queue { action } if matches!(*action, QueueCmd::Resume { .. })
    ));

    let cli = Cli::try_parse_from([
        "syathir",
        "queue",
        "monitor",
        "--max",
        "250",
        "--max-failed",
        "25",
    ])
    .unwrap();
    match cli.command {
        Commands::Queue { action } => match *action {
            QueueCmd::Monitor {
                max, max_failed, ..
            } => {
                assert_eq!(max, 250);
                assert_eq!(max_failed, 25);
            }
            _ => panic!("Expected QueueCmd::Monitor"),
        },
        _ => panic!("Expected Queue command"),
    }

    let cli = Cli::try_parse_from([
        "syathir", "queue", "prune", "--days", "14", "--queue", "emails",
    ])
    .unwrap();
    match cli.command {
        Commands::Queue { action } => match *action {
            QueueCmd::Prune { days, queue, .. } => {
                assert_eq!(days, 14);
                assert_eq!(queue, "emails");
            }
            _ => panic!("Expected QueueCmd::Prune"),
        },
        _ => panic!("Expected Queue command"),
    }
}

#[test]
fn test_maintenance_and_env_crypto_cli() {
    let temp_dir = tempfile::tempdir().unwrap();
    let root = temp_dir.path();

    down_cmd(
        root,
        Some("bypass-token-123".into()),
        45,
        Some("Server upgrade in progress".into()),
    )
    .unwrap();
    let down_file = root.join("storage/down.json");
    assert!(down_file.exists());
    let content = fs::read_to_string(&down_file).unwrap();
    assert!(content.contains("bypass-token-123"));
    assert!(content.contains("Server upgrade in progress"));
    assert!(content.contains("45"));

    up_cmd(root).unwrap();
    assert!(!down_file.exists());

    queue_restart_cmd(root).unwrap();
    let marker = root.join(syathir_services::queue::DEFAULT_RESTART_SIGNAL_FILE);
    assert!(marker.exists());
    assert!(syathir_services::queue::restart_requested_since(&marker, 0));

    queue_pause_cmd(root).unwrap();
    let pause_marker = root.join(syathir_services::queue::DEFAULT_PAUSE_SIGNAL_FILE);
    assert!(pause_marker.exists());
    assert!(syathir_services::queue::is_queue_paused(&pause_marker));

    queue_resume_cmd(root).unwrap();
    assert!(!pause_marker.exists());
    assert!(!syathir_services::queue::is_queue_paused(&pause_marker));

    let env_file = root.join(".env");
    fs::write(
        &env_file,
        "DATABASE_URL=postgres://user:pass@localhost:5432/mydb\nSECRET_KEY=mysecret\n",
    )
    .unwrap();
    let encrypted_file = root.join(".env.encrypted");
    let restored_file = root.join(".env.restored");

    let key = "base64:7z8k9m0n1p2q3r4s5t6u7v8w9x0y1z2a3b4c5d6e7f8=";
    env_encrypt_cmd(
        root,
        &PathBuf::from(".env"),
        &PathBuf::from(".env.encrypted"),
        Some(key.to_string()),
    )
    .unwrap();
    assert!(encrypted_file.exists());
    let encrypted_content = fs::read_to_string(&encrypted_file).unwrap();
    assert!(!encrypted_content.contains("postgres://"));

    env_decrypt_cmd(
        root,
        &PathBuf::from(".env.encrypted"),
        &PathBuf::from(".env.restored"),
        Some(key.to_string()),
        true,
    )
    .unwrap();
    assert!(restored_file.exists());
    let restored_content = fs::read_to_string(&restored_file).unwrap();
    assert_eq!(
        restored_content,
        "DATABASE_URL=postgres://user:pass@localhost:5432/mydb\nSECRET_KEY=mysecret\n"
    );

    add(AddKind::Notification, "InvoicePaid", root).unwrap();
    let notif_file = root.join("src/notifications/invoice_paid.rs");
    assert!(notif_file.exists());
    let notif_content = fs::read_to_string(&notif_file).unwrap();
    assert!(notif_content.contains("pub struct InvoicePaid"));
    assert!(notif_content.contains("impl Notification for InvoicePaid"));

    add(AddKind::Command, "PruneOldAudits", root).unwrap();
    let cmd_file = root.join("src/commands/prune_old_audits.rs");
    assert!(cmd_file.exists());
    let cmd_content = fs::read_to_string(&cmd_file).unwrap();
    assert!(cmd_content.contains("pub struct PruneOldAudits"));
    assert!(cmd_content.contains("pub async fn handle(&self) -> Result<()>"));

    add(AddKind::Contract, "PaymentGateway", root).unwrap();
    let contract_file = root.join("src/contracts/payment_gateway.rs");
    assert!(contract_file.exists());
    let contract_content = fs::read_to_string(&contract_file).unwrap();
    assert!(contract_content.contains("pub trait PaymentGateway: ServiceContract"));

    add(AddKind::Channel, "PusherChannel", root).unwrap();
    let channel_file = root.join("src/channels/pusher_channel.rs");
    assert!(channel_file.exists());
    let channel_content = fs::read_to_string(&channel_file).unwrap();
    assert!(channel_content.contains("impl CustomChannel for PusherChannel"));
}

#[test]
fn test_work_command_parses_all_lifecycle_flags() {
    let cli = Cli::try_parse_from([
        "syathir",
        "work",
        "--queue",
        "emails",
        "--concurrency",
        "4",
        "--max-jobs",
        "500",
        "--max-time",
        "3600",
        "--memory",
        "256",
        "--timeout",
        "60",
        "--drain-timeout",
        "30",
        "--sleep",
        "100",
    ])
    .expect("syathir work lifecycle flags should parse");

    match cli.command {
        Commands::Work {
            queue,
            concurrency,
            max_jobs,
            max_time,
            memory,
            timeout,
            drain_timeout,
            sleep,
            ..
        } => {
            let opts = WorkOptions {
                queue,
                concurrency,
                max_jobs,
                max_time,
                memory,
                timeout,
                drain_timeout,
                sleep,
            };
            assert_eq!(
                opts.to_worker_args(),
                vec![
                    "--queue",
                    "emails",
                    "--concurrency",
                    "4",
                    "--max-jobs",
                    "500",
                    "--max-time",
                    "3600",
                    "--memory",
                    "256",
                    "--timeout",
                    "60",
                    "--drain-timeout",
                    "30",
                    "--sleep",
                    "100",
                ]
            );
        }
        _ => panic!("unexpected command variant"),
    }
}

#[test]
fn test_add_migration_modular_postgres_autodetect() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(".env"),
        "DATABASE_URL=postgres://postgres:pass@localhost:5432/erp\n",
    )
    .unwrap();

    add_migration_with_opts(
        "create_invoices_table",
        dir.path(),
        Some("sales"),
        None,
        true,
    )
    .unwrap();

    let mod_mig = dir.path().join("src/modules/sales/migrations");
    let entries: Vec<_> = fs::read_dir(&mod_mig).unwrap().flatten().collect();
    assert_eq!(entries.len(), 1);
    let content = fs::read_to_string(entries[0].path()).unwrap();
    assert!(content.contains("-- dialect: postgres"));
    assert!(content.contains("id BIGSERIAL PRIMARY KEY"));
    assert!(content.contains("uuid UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE"));
    assert!(content.contains("CREATE TABLE IF NOT EXISTS invoices"));
}

#[test]
fn test_new_api_app_has_no_inertia_or_postcss_junk() {
    let dir = tempfile::tempdir().unwrap();
    scaffold::new_app("clean_api_app", dir.path(), "api").unwrap();
    let app_dir = dir.path().join("clean_api_app");

    assert!(app_dir.join("Cargo.toml").exists());
    assert!(app_dir.join("src/main.rs").exists());
    assert!(app_dir.join("src/config.rs").exists());
    assert!(app_dir.join("src/modules/mod.rs").exists());
    assert!(app_dir.join("db/migrations/mod.rs").exists());
    assert!(!app_dir.join("database/fixtures").exists());
    assert!(app_dir.join("db/seeders/database_seeder.rs").exists());
    assert!(app_dir.join("db/seeders/mod.rs").exists());
    assert!(
        !app_dir.join("resources").exists(),
        "--api must not create resources/"
    );
    assert!(
        !app_dir.join("postcss.config.js").exists(),
        "--api must not create postcss.config.js"
    );
    assert!(
        !app_dir.join("package.json").exists(),
        "--api must not create package.json"
    );
    assert!(
        !app_dir.join("vite.config.js").exists(),
        "--api must not create vite.config.js"
    );
}

#[test]
fn test_space_separated_native_cli_subcommands() {
    let gen_cli =
        Cli::try_parse_from(["syathir", "gen", "model", "Product", "-m", "inventory"]).unwrap();
    match gen_cli.command {
        Commands::Add {
            kind: AddKind::Model,
            name,
            module,
            ..
        } => {
            assert_eq!(name, "Product");
            assert_eq!(module.as_deref(), Some("inventory"));
        }
        _ => panic!("expected Commands::Add via `gen` alias"),
    }

    let db_cli = Cli::try_parse_from(["syathir", "db", "fresh", "--seed"]).unwrap();
    assert!(matches!(
        db_cli.command,
        Commands::Db { action } if matches!(*action, DbCmd::Fresh { seed: true, .. })
    ));

    let q_cli = Cli::try_parse_from(["syathir", "queue", "stats", "--queue", "emails"]).unwrap();
    assert!(matches!(
        q_cli.command,
        Commands::Queue { action } if matches!(*action, QueueCmd::Stats { ref queue, .. } if queue == "emails")
    ));

    let env_cli = Cli::try_parse_from(["syathir", "env", "key"]).unwrap();
    assert!(matches!(
        env_cli.command,
        Commands::Env { action } if matches!(*action, EnvCmd::Key { .. })
    ));

    let cache_cli = Cli::try_parse_from(["syathir", "cache", "clear-all"]).unwrap();
    assert!(matches!(
        cache_cli.command,
        Commands::Cache { action } if matches!(*action, CacheCmd::ClearAll { .. })
    ));

    let storage_cli = Cli::try_parse_from(["syathir", "storage", "link"]).unwrap();
    assert!(matches!(
        storage_cli.command,
        Commands::Storage { action } if matches!(*action, StorageCmd::Link { .. })
    ));

    let search_cli = Cli::try_parse_from(["syathir", "search", "index", "products"]).unwrap();
    assert!(matches!(
        search_cli.command,
        Commands::Search { action } if matches!(*action, SearchCmd::Index { ref index, .. } if index == "products")
    ));

    let backup_cli = Cli::try_parse_from(["syathir", "backup", "run", "--keep", "14"]).unwrap();
    assert!(matches!(
        backup_cli.command,
        Commands::Backup { action } if matches!(*action, BackupCmd::Run { keep: 14, .. })
    ));
}

#[test]
fn test_add_module_vertical_slice_standard_api_and_inertia() {
    let dir = tempfile::tempdir().unwrap();

    scaffold::new_app("api_mod_app", dir.path(), "api").unwrap();
    let api_root = dir.path().join("api_mod_app");
    add_module("Sales", &api_root).unwrap();
    assert!(api_root.join("src/modules/sales/mod.rs").exists());
    assert!(api_root.join("src/modules/sales/contracts.rs").exists());
    assert!(api_root.join("src/modules/sales/models.rs").exists());
    assert!(api_root.join("src/modules/sales/repositories.rs").exists());
    assert!(api_root.join("src/modules/sales/controllers.rs").exists());
    assert!(api_root.join("src/modules/sales/requests.rs").exists());
    assert!(api_root.join("src/modules/sales/resources.rs").exists());
    assert!(!api_root.join("src/modules/sales/pages").exists());
    let api_mod_rs = fs::read_to_string(api_root.join("src/modules/sales/mod.rs")).unwrap();
    assert!(api_mod_rs.contains("define_module!"));
    assert!(api_mod_rs.contains("pub mod contracts;"));
    assert!(api_mod_rs.contains("mod models;"));
    assert!(api_mod_rs.contains("mod repositories;"));
    assert!(api_mod_rs.contains("mod controllers;"));
    assert!(!api_mod_rs.contains("pub mod models;"));
    assert!(!api_mod_rs.contains("pub mod repositories;"));
    assert!(!api_mod_rs.contains("pub mod controllers;"));

    // Adding domain items routes them into separate layer sub-folders and promotes `<layer>.rs` -> `<layer>/mod.rs`
    add_model("Sales/Customer", &api_root).unwrap();
    add_repository("Sales/Customer", &api_root).unwrap();
    add_controller("Sales/Customer", &api_root).unwrap();
    add_request("Sales/StoreCustomer", &api_root).unwrap();
    add_resource("Sales/Customer", &api_root).unwrap();

    assert!(!api_root.join("src/modules/sales/models.rs").exists());
    assert!(!api_root.join("src/modules/sales/repositories.rs").exists());
    assert!(!api_root.join("src/modules/sales/controllers.rs").exists());
    assert!(!api_root.join("src/modules/sales/requests.rs").exists());
    assert!(!api_root.join("src/modules/sales/resources.rs").exists());
    assert!(api_root
        .join("src/modules/sales/models/customer.rs")
        .exists());
    assert!(api_root
        .join("src/modules/sales/repositories/customer_repository.rs")
        .exists());
    assert!(api_root
        .join("src/modules/sales/controllers/customer.rs")
        .exists());
    assert!(api_root
        .join("src/modules/sales/requests/store_customer_request.rs")
        .exists());
    assert!(api_root
        .join("src/modules/sales/resources/customer_resource.rs")
        .exists());

    let sales_models_mod =
        fs::read_to_string(api_root.join("src/modules/sales/models/mod.rs")).unwrap();
    assert!(sales_models_mod.contains("pub struct SalesSummary"));
    assert!(sales_models_mod.contains("pub mod customer;"));

    // Non-modular flat mode stays under `src/models/`
    add_model("Standalone", &api_root).unwrap();
    assert!(api_root.join("src/models/standalone.rs").exists());

    scaffold::new_app("vue_mod_app", dir.path(), "vue").unwrap();
    let vue_root = dir.path().join("vue_mod_app");
    add_module("Billing", &vue_root).unwrap();
    assert!(vue_root.join("src/modules/billing/mod.rs").exists());
    assert!(vue_root.join("src/modules/billing/contracts.rs").exists());
    assert!(vue_root.join("src/modules/billing/models.rs").exists());
    assert!(vue_root
        .join("src/modules/billing/repositories.rs")
        .exists());
    assert!(vue_root.join("src/modules/billing/controllers.rs").exists());
    assert!(vue_root.join("src/modules/billing/requests.rs").exists());
    assert!(vue_root.join("src/modules/billing/resources.rs").exists());
    assert!(!vue_root.join("src/modules/billing/pages").exists());
    assert!(vue_root.join("web/pages/Billing/Index.vue").exists());
    let vue_entry = fs::read_to_string(vue_root.join("web/app.js")).unwrap();
    assert!(vue_entry.contains("./pages/**/*.vue"));
    assert!(!vue_entry.contains("../src/modules/*/pages"));

    // Vexa SPA layout (`web/package.json` without `@inertiajs/*`) must NOT get stray Inertia pages.
    let vexa_root = dir.path().join("vexa_mod_app");
    fs::create_dir_all(vexa_root.join("web")).unwrap();
    fs::write(
        vexa_root.join("web/package.json"),
        r#"{"name":"vexa-svelte-starter","dependencies":{"svelte":"^5.0.0"}}"#,
    )
    .unwrap();
    add_module("Inventory", &vexa_root).unwrap();
    assert!(!vexa_root.join("src/modules/inventory/pages").exists());
    assert!(!vexa_root.join("web/pages").exists());
}

#[test]
fn test_add_generators_emit_scaffold_compatible_imports() {
    let dir = tempfile::tempdir().unwrap();
    scaffold::new_app("gen_app", dir.path(), "api").unwrap();
    let root = dir.path().join("gen_app");

    add_command("SyncBilling", &root).unwrap();
    add_contract("BillingGateway", &root).unwrap();
    add_channel("PushNotify", &root).unwrap();
    add_middleware("AuditTrace", &root).unwrap();
    add_job("ProcessInvoice", &root).unwrap();
    add_policy("Invoice", &root).unwrap();

    let cmd = fs::read_to_string(root.join("src/commands/sync_billing.rs")).unwrap();
    assert!(cmd.contains("use syathir::core::Result;"));
    assert!(!cmd.contains("syathir_core::") && !cmd.contains("clap::"));

    let contract = fs::read_to_string(root.join("src/contracts/billing_gateway.rs")).unwrap();
    assert!(contract.contains("use syathir::ServiceContract;"));
    assert!(contract.contains("use syathir::core::Result;"));
    assert!(!contract.contains("syathir::contracts::") && !contract.contains("syathir_core::"));

    let channel = fs::read_to_string(root.join("src/channels/push_notify.rs")).unwrap();
    assert!(channel.contains("use syathir::tracing;"));
    assert!(channel.contains("use syathir::core::Result;"));
    assert!(!channel.contains("syathir_core::"));

    let mw = fs::read_to_string(root.join("src/http/middleware/audit_trace.rs")).unwrap();
    assert!(mw.contains("use syathir::http::{Next, Request, Response};"));

    let job = fs::read_to_string(root.join("src/jobs/process_invoice.rs")).unwrap();
    assert!(job.contains("use syathir::tracing;"));

    let policy = fs::read_to_string(root.join("src/policies/invoice_policy.rs")).unwrap();
    assert!(policy.contains("use syathir::auth::{Authorizable, User};"));
}

#[test]
fn test_api_scaffold_includes_macros_and_split_module_rewrites_path() {
    let dir = tempfile::tempdir().unwrap();
    scaffold::new_app("lean_api", dir.path(), "api").unwrap();
    let root = dir.path().join("lean_api");
    let cargo_toml = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(cargo_toml.contains("syathir ="));
    assert!(!cargo_toml.contains("default-features = false"));

    add_module("Billing", &root).unwrap();
    split_module("Billing", &root).unwrap();
    let svc_toml = fs::read_to_string(root.join("services/billing/Cargo.toml")).unwrap();
    assert!(svc_toml.contains("syathir ="));
    assert!(svc_toml.contains("\"http-client\""));
    let split_md = fs::read_to_string(root.join("services/billing/SPLIT.md")).unwrap();
    assert!(!split_md.contains("Uncomment `.module("));
}

#[test]
fn test_db_init_system_generates_postgres_ddl_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let first = db_init_system_cmd(dir.path()).unwrap();
    assert!(first.exists());
    let sql = fs::read_to_string(&first).unwrap();
    assert!(sql.contains("-- dialect: postgres"));
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS users"));
    assert!(sql.contains("password VARCHAR(255) NOT NULL"));
    assert!(sql.contains("token_hash VARCHAR(64) PRIMARY KEY"));
    assert!(sql.contains("session_id VARCHAR(128) PRIMARY KEY"));
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS _syathir_auth_throttles"));
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS roles"));
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS _syathir_jobs"));
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS _syathir_jobs_failed"));
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS _syathir_event_outbox"));
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS cache"));
    assert!(sql.contains("expiration_ms BIGINT NOT NULL"));
    assert!(sql.contains("-- migrate:down"));

    let second = db_init_system_cmd(dir.path()).unwrap();
    assert_eq!(
        first, second,
        "db init-system should not duplicate existing system migration"
    );

    // Timestamp format must be YYYY_MM_DD_HHMMSS_init_syathir_system_tables.sql
    let fname = first.file_name().unwrap().to_string_lossy();
    assert!(
        fname.len() > "2026_01_01_000000_".len()
            && fname.as_bytes()[4] == b'_'
            && fname.as_bytes()[7] == b'_'
            && fname.as_bytes()[10] == b'_'
            && fname.as_bytes()[17] == b'_',
        "unexpected timestamp format in {fname}"
    );
}

#[test]
fn test_db_init_system_skips_users_table_when_managed_by_schema_or_migration() {
    // Case 1: schema.syathir defines `model User`
    let dir1 = tempfile::tempdir().unwrap();
    fs::write(
        dir1.path().join("schema.syathir"),
        "model User {\n    id\n    @tenant\n    email string @unique\n}\n",
    )
    .unwrap();
    let mig1 = db_init_system_cmd(dir1.path()).unwrap();
    let sql1 = fs::read_to_string(&mig1).unwrap();
    assert!(
        !sql1.contains("CREATE TABLE IF NOT EXISTS users"),
        "must omit users table when schema.syathir defines model User"
    );
    assert!(sql1.contains("users table is managed by schema.syathir"));
    assert!(!sql1.contains("DROP TABLE IF EXISTS users;"));

    // Case 2: db/migrations already has *_create_users_table.rs
    let dir2 = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir2.path().join("db/migrations")).unwrap();
    fs::write(
        dir2.path()
            .join("db/migrations/2027_01_01_000000_create_users_table.rs"),
        "// blueprint migration\n",
    )
    .unwrap();
    let mig2 = db_init_system_cmd(dir2.path()).unwrap();
    let sql2 = fs::read_to_string(&mig2).unwrap();
    assert!(
        !sql2.contains("CREATE TABLE IF NOT EXISTS users"),
        "must omit users table when create_users_table.rs exists"
    );
    assert!(sql2.contains("users table is managed by schema.syathir"));
}

#[test]
fn test_cli_new_defaults_to_vue_and_all_frontends_use_rfc6648_csrf() {
    let cli = Cli::parse_from(["syathir", "new", "demo_app"]);
    match cli.command {
        Commands::New { frontend, .. } => assert_eq!(frontend, "vue"),
        _ => panic!("expected Commands::New"),
    }

    let dir = tempfile::tempdir().unwrap();
    for (name, fe, entry, login) in [
        ("vue_app", "vue", "web/app.js", "web/pages/Auth/Login.vue"),
        (
            "svelte_app",
            "svelte",
            "web/app.js",
            "web/pages/Auth/Login.svelte",
        ),
        (
            "react_app",
            "react",
            "web/app.tsx",
            "web/pages/Auth/Login.tsx",
        ),
    ] {
        scaffold::new_app(name, dir.path(), fe).unwrap();
        let app_root = dir.path().join(name);
        let entry_js = fs::read_to_string(app_root.join(entry)).unwrap();
        assert!(
            entry_js.contains("router.on('before'"),
            "{fe} missing CSRF interceptor"
        );
        assert!(
            entry_js.contains("'csrf-token': token"),
            "{fe} missing RFC 6648 csrf-token"
        );
        let login_src = fs::read_to_string(app_root.join(login)).unwrap();
        assert!(
            !login_src.contains("X-CSRF-Token"),
            "{fe} Login still contains legacy X-CSRF-Token"
        );
        assert!(
            login_src.contains("csrf-token"),
            "{fe} Login missing csrf-token"
        );
    }
}

#[test]
fn test_add_seeder_generates_rust_seeder_and_updates_mod_rs() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(detect_migration_dialect(dir.path(), None), "postgres");
    add_seeder("rbac_master", dir.path()).unwrap();
    let seeders_dir = dir.path().join("db/seeders");
    assert!(seeders_dir.join("rbac_master_seeder.rs").exists());
    assert!(seeders_dir.join("mod.rs").exists());
    let mod_src = fs::read_to_string(seeders_dir.join("mod.rs")).unwrap();
    assert!(mod_src.contains("pub mod rbac_master_seeder;"));
}

#[test]
fn test_auth_create_admin_hashes_password_with_argon2() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("admin_test.sqlite");
    fs::write(
        dir.path().join(".env"),
        format!("DATABASE_URL=sqlite://{}?mode=rwc\n", db_path.display()),
    )
    .unwrap();

    pollster_run(auth_create_admin_cmd(
        "admin@example.com".to_string(),
        "Super Admin".to_string(),
        "S3curePass!2026".to_string(),
        "super_admin".to_string(),
        dir.path().to_path_buf(),
    ))
    .unwrap();

    pollster_run(async move {
        use syathir_auth::{DatabaseUserProvider, UserProvider};
        let db = syathir_orm::Db::connect(&format!("sqlite://{}", db_path.display()))
            .await
            .unwrap();
        let users = DatabaseUserProvider::from_db(&db);
        let rec = users
            .find_by_email("admin@example.com")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rec.user.role, "super_admin");
        assert!(
            rec.password().starts_with("$argon2"),
            "password must be hashed with Argon2"
        );
        assert_ne!(rec.password(), "S3curePass!2026");
        Ok::<(), anyhow::Error>(())
    })
    .unwrap();
}

#[test]
fn test_schema_admin_panel_and_grpc_split_module() {
    let dir = tempfile::tempdir().unwrap();
    scaffold::new_app("admin_grpc_app", dir.path(), "vue").unwrap();
    let root = dir.path().join("admin_grpc_app");

    schema_admin_cmd(&root.join("schema.syathir"), &root).unwrap();
    assert!(root.join("web/pages/Admin/resources.js").exists());
    assert!(root.join("web/pages/Admin/AdminLayout.vue").exists());
    assert!(root.join("web/pages/Admin/Index.vue").exists());
    assert!(root.join("web/pages/Admin/Resource.vue").exists());
    let resource_vue = fs::read_to_string(root.join("web/pages/Admin/Resource.vue")).unwrap();
    assert!(resource_vue.contains("'csrf-token'"));
    assert!(resource_vue.contains("useAbility"));
    assert!(resource_vue.contains("v-if=\"can('create'"));
    let resources_js = fs::read_to_string(root.join("web/pages/Admin/resources.js")).unwrap();
    assert!(resources_js.contains("/admin/api/"));
    let admin_ctrl =
        fs::read_to_string(root.join("src/http/controllers/admin_controller.rs")).unwrap();
    assert!(admin_ctrl.contains("ensure_resource_permission"));
    assert!(admin_ctrl.contains("guard_resource_router"));
    assert!(admin_ctrl.contains("auth.has_role(\"super_admin\")"));

    add_module("Payments", &root).unwrap();
    split_module_with_opts("Payments", &root, true).unwrap();
    let dockerfile = fs::read_to_string(root.join("services/payments/Dockerfile")).unwrap();
    assert!(dockerfile.contains("RUN cargo build --release --locked"));
    assert!(!dockerfile.contains("|| cargo build --release"));
    assert!(root.join("services/payments/proto/payments.proto").exists());
    assert!(root.join("services/payments/build.rs").exists());
    let cargo = fs::read_to_string(root.join("services/payments/Cargo.toml")).unwrap();
    assert!(cargo.contains("tonic = "));
    assert!(cargo.contains("tonic-build = "));
    assert!(cargo.contains("\"http-client\""));
    let grpc_main = fs::read_to_string(root.join("services/payments/src/main.rs")).unwrap();
    assert!(grpc_main.contains("tonic::include_proto!(\"syathir.payments.v1\")"));
    assert!(grpc_main.contains("impl PaymentsService for PaymentsGrpcServer"));
    assert!(grpc_main.contains("tokio::try_join!(http_fut, grpc_fut)?"));
    assert!(grpc_main.contains("127.0.0.1"));
    assert!(grpc_main.contains("GRPC_HOST"));
    assert!(!grpc_main.contains("0.0.0.0:{grpc_port}"));
    assert!(grpc_main.contains("constant_time_eq_bytes"));
    assert!(grpc_main.contains("extract_bearer_token"));
    assert!(grpc_main.contains("PAYMENTS_GRPC_AUTH_TOKEN"));
    assert!(grpc_main.contains("ServerTlsConfig"));
    let client_rs = fs::read_to_string(root.join("src/modules/payments/client.rs")).unwrap();
    assert!(client_rs.contains("pub struct PaymentsClient"));
    assert!(client_rs.contains("PAYMENTS_SERVICE_URL"));
    assert!(client_rs.contains("client::RequestBuilder"));
}

#[test]
fn test_split_module_syn_ast_proto_extraction_and_code_copy() {
    let dir = tempfile::tempdir().unwrap();
    scaffold::new_app("erp_monolith", dir.path(), "api").unwrap();
    let root = dir.path().join("erp_monolith");

    add_module("Billing", &root).unwrap();

    // Rich contracts.rs with pub structs, pub trait methods, and pub async fn signatures
    fs::write(
        root.join("src/modules/billing/contracts.rs"),
        r"
use syathir::core::Result;

pub struct CreateInvoiceRequest {
    pub tenant_id: String,
    pub amount_cents: i64,
    pub tax_rate: f64,
    pub paid: bool,
    pub tags: Vec<String>,
    pub notes: Option<String>,
    pub external_id: Uuid,
}

pub struct InvoiceDto {
    pub id: i64,
    pub reference: String,
    pub total_cents: u64,
    pub created_at: DateTime,
}

pub trait BillingContract {
    async fn create_invoice(&self, req: CreateInvoiceRequest) -> Result<InvoiceDto>;
    fn list_invoices(&self, tenant_id: String, limit: u32) -> Result<Vec<InvoiceDto>>;
}

pub async fn void_invoice(invoice_id: i64, reason: Option<String>) -> Result<bool> {
    let _ = (invoice_id, reason);
    Ok(true)
}
",
    )
    .unwrap();

    // Also add an internal reference to `crate::modules::billing::` and verify it is rewritten
    // while `crate::modules::billing_extra::` is NOT corrupted.
    fs::write(
        root.join("src/modules/billing/services.rs"),
        r#"
use crate::modules::billing::models::BillingSummary;
// Unrelated sibling module name must remain intact:
// crate::modules::billing_extra::api::ping

pub fn helper() -> &'static str {
    let _ = std::any::type_name::<BillingSummary>();
    "ok"
}
"#,
    )
    .unwrap();

    split_module_with_opts("Billing", &root, true).unwrap();

    // 1. Verify syn AST extraction into typed .proto messages & RPCs
    let proto = fs::read_to_string(root.join("services/billing/proto/billing.proto")).unwrap();
    assert!(proto.contains("rpc HealthCheck (HealthRequest) returns (HealthReply);"));
    assert!(
        proto.contains("rpc CreateInvoice (CreateInvoiceRequest) returns (CreateInvoiceReply);")
    );
    assert!(proto.contains("rpc ListInvoices (ListInvoicesRequest) returns (ListInvoicesReply);"));
    assert!(proto.contains("rpc VoidInvoice (VoidInvoiceRequest) returns (VoidInvoiceReply);"));

    // Struct fields mapped accurately to protobuf types
    assert!(proto.contains("message CreateInvoiceRequest {"));
    assert!(proto.contains("string tenant_id = 1;"));
    assert!(proto.contains("int64 amount_cents = 2;"));
    assert!(proto.contains("double tax_rate = 3;"));
    assert!(proto.contains("bool paid = 4;"));
    assert!(proto.contains("repeated string tags = 5;"));
    assert!(proto.contains("optional string notes = 6;"));
    assert!(proto.contains("string external_id = 7;"));

    assert!(proto.contains("message InvoiceDto {"));
    assert!(proto.contains("uint64 total_cents = 3;"));
    assert!(proto.contains("string created_at = 4;"));

    assert!(proto.contains("message CreateInvoiceReply {\n  InvoiceDto data = 1;\n}"));
    assert!(proto.contains(
        "message ListInvoicesRequest {\n  string tenant_id = 1;\n  uint32 limit = 2;\n}"
    ));
    assert!(proto.contains("message ListInvoicesReply {\n  repeated InvoiceDto items = 1;\n}"));
    assert!(proto.contains(
        "message VoidInvoiceRequest {\n  int64 invoice_id = 1;\n  optional string reason = 2;\n}"
    ));
    assert!(proto.contains("message VoidInvoiceReply {\n  bool value = 1;\n}"));

    // 2. Verify module files copied into services/billing/src/module/ with crate::modules::billing rewritten
    let copied_services =
        fs::read_to_string(root.join("services/billing/src/module/services.rs")).unwrap();
    assert!(copied_services.contains("use crate::module::models::BillingSummary;"));
    assert!(!copied_services.contains("use crate::modules::billing::"));
    assert!(copied_services.contains("crate::modules::billing_extra::api::ping"));
    assert!(root.join("services/billing/src/module/mod.rs").exists());
    assert!(!root.join("services/billing/src/module/client.rs").exists());

    // 3. Verify main.rs boots App::boot(), mounts module, handles SIGTERM/ctrl_c, and propagates metadata
    let main_rs = fs::read_to_string(root.join("services/billing/src/main.rs")).unwrap();
    assert!(main_rs.contains("mod module;"));
    assert!(main_rs.contains("App::boot()"));
    assert!(main_rs.contains(".module(&module::BillingModule)"));
    assert!(main_rs.contains("tokio::signal::ctrl_c()"));
    assert!(main_rs.contains("SignalKind::terminate()"));
    assert!(main_rs.contains("authorization"));
    assert!(main_rs.contains("x-tenant-id"));
    assert!(main_rs.contains("x-request-id"));
    assert!(main_rs.contains("traceparent"));
    assert!(main_rs.contains("context_propagation_interceptor"));
    assert!(main_rs.contains("async fn create_invoice("));
    assert!(main_rs.contains("async fn list_invoices("));
    assert!(main_rs.contains("async fn void_invoice("));
    assert!(main_rs.contains("127.0.0.1"));
    assert!(main_rs.contains("GRPC_HOST"));
    assert!(main_rs.contains("constant_time_eq_bytes"));
    assert!(main_rs.contains("mTLS"));
    assert!(main_rs.contains(".post(\"/billing/rpc/create_invoice\", rpc_create_invoice)"));
    assert!(main_rs.contains(".post(\"/billing/rpc/list_invoices\", rpc_list_invoices)"));
    assert!(main_rs.contains(".post(\"/billing/rpc/void_invoice\", rpc_void_invoice)"));

    // 4. Verify client.rs has real gRPC/HTTP methods & metadata propagation
    let client_rs = fs::read_to_string(root.join("src/modules/billing/client.rs")).unwrap();
    assert!(client_rs.contains("pub struct CallContext"));
    assert!(client_rs.contains("pub fn build_grpc_metadata"));
    assert!(client_rs.contains("pub fn inject_grpc_metadata"));
    assert!(client_rs.contains("client::RequestBuilder"));
    assert!(client_rs.contains("pub async fn healthz(&self) -> Result<bool>"));
    assert!(client_rs.contains("pub async fn create_invoice("));
    assert!(client_rs.contains("pub async fn list_invoices("));
    assert!(client_rs.contains("pub async fn void_invoice("));
    assert!(client_rs.contains("Authorization"));
    assert!(client_rs.contains("X-Tenant-Id"));
    assert!(client_rs.contains("X-Request-Id"));
    assert!(client_rs.contains("traceparent"));

    // 5. Verify Dockerfile exists and exposes HTTP + gRPC ports
    let dockerfile = fs::read_to_string(root.join("services/billing/Dockerfile")).unwrap();
    assert!(dockerfile.contains("FROM rust:"));
    assert!(dockerfile.contains("FROM debian:bookworm-slim AS runtime"));
    assert!(dockerfile.contains("EXPOSE 8080 50051"));
    assert!(dockerfile.contains("billing_service"));
}

#[test]
fn test_split_module_http_client_and_custom_modules_dir() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    fs::write(
        root.join("syathir.toml"),
        "[check]\nmodules_dir = \"src/domains\"\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("src/domains/shipping")).unwrap();
    fs::write(root.join("src/domains/shipping/mod.rs"), "pub mod api;\n").unwrap();
    fs::write(
        root.join("src/domains/shipping/contract.rs"),
        r#"
use crate::domains::shipping::api;
use syathir::core::Result;

pub async fn track_shipment(tracking_code: String) -> Result<String> {
    let _ = tracking_code;
    Ok("in_transit".to_string())
}
"#,
    )
    .unwrap();

    split_module("Shipping", root).unwrap();

    // Copied from custom modules_dir with custom crate prefix rewritten
    let copied_contract =
        fs::read_to_string(root.join("services/shipping/src/module/contract.rs")).unwrap();
    assert!(copied_contract.contains("use crate::module::api;"));

    // HTTP main.rs boots App::boot() and mounts ShippingModule and HTTP RPC route
    let main_rs = fs::read_to_string(root.join("services/shipping/src/main.rs")).unwrap();
    assert!(main_rs.contains("App::boot()"));
    assert!(main_rs.contains(".module(&module::ShippingModule)"));
    assert!(main_rs.contains(".post(\"/shipping/rpc/track_shipment\", rpc_track_shipment)"));
    assert!(main_rs.contains("verify_http_rpc_bearer"));
    assert!(main_rs.contains("constant_time_eq_bytes"));
    assert!(main_rs.contains("SignalKind::terminate()"));
    assert!(main_rs.contains("tokio::signal::ctrl_c()"));

    let cargo_toml = fs::read_to_string(root.join("services/shipping/Cargo.toml")).unwrap();
    assert!(cargo_toml.contains("\"http-client\""));

    // HTTP client.rs uses HttpClient, propagates headers, and has real healthz + RPC method
    let client_rs = fs::read_to_string(root.join("src/domains/shipping/client.rs")).unwrap();
    assert!(client_rs.contains("HttpClient"));
    assert!(client_rs.contains("client::RequestBuilder"));
    assert!(client_rs.contains("/shipping/rpc/track_shipment"));
    assert!(client_rs.contains("pub async fn healthz(&self) -> Result<bool>"));
    assert!(client_rs.contains("pub async fn track_shipment("));
    assert!(client_rs.contains("Authorization"));
    assert!(client_rs.contains("X-Tenant-Id"));
    assert!(client_rs.contains("X-Request-Id"));
    assert!(client_rs.contains("traceparent"));

    // Dockerfile exists for HTTP-only mode
    let dockerfile = fs::read_to_string(root.join("services/shipping/Dockerfile")).unwrap();
    assert!(dockerfile.contains("EXPOSE 8080\n"));
    assert!(!dockerfile.contains("50051"));
}

#[test]
fn test_split_module_disambiguates_colliding_proto_message_names() {
    let dir = tempfile::tempdir().unwrap();
    scaffold::new_app("billing_app", dir.path(), "api").unwrap();
    let root = dir.path().join("billing_app");

    add_module("Payments", &root).unwrap();
    fs::write(
        root.join("src/modules/payments/contracts.rs"),
        r"
use syathir::core::Result;

pub struct ChargeRequest {
    pub legacy_note: String,
}

pub struct ChargeReply {
    pub legacy_code: i32,
}

pub async fn charge(amount_cents: i64) -> Result<bool> {
    let _ = amount_cents;
    Ok(true)
}
",
    )
    .unwrap();

    split_module_with_opts("Payments", &root, true).unwrap();

    let proto = fs::read_to_string(root.join("services/payments/proto/payments.proto")).unwrap();
    assert_eq!(proto.matches("message ChargeRequest {").count(), 1);
    assert_eq!(proto.matches("message ChargeReply {").count(), 1);
    assert_eq!(proto.matches("message ChargeRpcRequest {").count(), 1);
    assert_eq!(proto.matches("message ChargeRpcReply {").count(), 1);
    assert!(proto.contains("rpc Charge (ChargeRpcRequest) returns (ChargeRpcReply);"));

    let main_rs = fs::read_to_string(root.join("services/payments/src/main.rs")).unwrap();
    assert!(main_rs.contains("GrpcRequest<pb::ChargeRpcRequest>"));
    assert!(main_rs.contains("GrpcResponse<pb::ChargeRpcReply>"));
}
