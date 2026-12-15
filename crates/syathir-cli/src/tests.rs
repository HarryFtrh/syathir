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
    assert!(app_dir.join("database/migrations/.gitkeep").exists());
    assert!(!app_dir.join("database/fixtures").exists());
    assert!(app_dir.join("database/seeders/.gitkeep").exists());
    assert!(app_dir.join("public/.gitkeep").exists());
    assert!(app_dir.join("schema.syathir").exists());
    assert!(app_dir.join("package.json").exists());
    assert!(app_dir.join("vite.config.js").exists());
    assert!(app_dir.join("tailwind.config.js").exists());
    assert!(app_dir.join("postcss.config.js").exists());
    assert!(app_dir.join("resources/js/app.js").exists());
    assert!(app_dir.join("resources/js/Pages/Welcome.svelte").exists());
    assert!(app_dir.join("resources/js/Pages/Dashboard.svelte").exists());
    assert!(app_dir.join("resources/js/Pages/Auth/Login.svelte").exists());
    assert!(app_dir.join("resources/css/app.css").exists());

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
    assert!(vue_dir.join("resources/js/Pages/Welcome.vue").exists());
    assert!(vue_dir.join("resources/js/Pages/Dashboard.vue").exists());
    assert!(vue_dir.join("resources/js/Pages/Auth/Login.vue").exists());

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
    assert!(react_dir.join("resources/js/app.tsx").exists());
    assert!(react_dir.join("resources/js/Pages/Welcome.tsx").exists());
    assert!(react_dir.join("resources/js/Pages/Dashboard.tsx").exists());
    assert!(react_dir.join("resources/js/Pages/Auth/Login.tsx").exists());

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
    assert!(react_dir.join("src/modules/billing/invoice_paid.rs").exists());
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

    let cli = Cli::try_parse_from(["syathir", "queue", "retry", "all", "--queue", "orders"]).unwrap();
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

    let cli = Cli::try_parse_from(["syathir", "queue", "flush", "--queue", "notifications"]).unwrap();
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

    let cli = Cli::try_parse_from(["syathir", "db", "fixtures", "--dir", "custom/fixtures"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Db { action } if matches!(*action, DbCmd::Fixtures { ref dir, .. } if dir == &PathBuf::from("custom/fixtures"))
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

    let cli = Cli::try_parse_from(["syathir", "queue", "monitor", "--max", "250", "--max-failed", "25"]).unwrap();
    match cli.command {
        Commands::Queue { action } => match *action {
            QueueCmd::Monitor { max, max_failed, .. } => {
                assert_eq!(max, 250);
                assert_eq!(max_failed, 25);
            }
            _ => panic!("Expected QueueCmd::Monitor"),
        },
        _ => panic!("Expected Queue command"),
    }

    let cli = Cli::try_parse_from(["syathir", "queue", "prune", "--days", "14", "--queue", "emails"]).unwrap();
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

    down_cmd(root, Some("bypass-token-123".into()), 45, Some("Server upgrade in progress".into())).unwrap();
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
    fs::write(&env_file, "DATABASE_URL=postgres://user:pass@localhost:5432/mydb\nSECRET_KEY=mysecret\n").unwrap();
    let encrypted_file = root.join(".env.encrypted");
    let restored_file = root.join(".env.restored");

    let key = "base64:7z8k9m0n1p2q3r4s5t6u7v8w9x0y1z2a3b4c5d6e7f8=";
    env_encrypt_cmd(root, &PathBuf::from(".env"), &PathBuf::from(".env.encrypted"), Some(key.to_string())).unwrap();
    assert!(encrypted_file.exists());
    let encrypted_content = fs::read_to_string(&encrypted_file).unwrap();
    assert!(!encrypted_content.contains("postgres://"));

    env_decrypt_cmd(root, &PathBuf::from(".env.encrypted"), &PathBuf::from(".env.restored"), Some(key.to_string()), true).unwrap();
    assert!(restored_file.exists());
    let restored_content = fs::read_to_string(&restored_file).unwrap();
    assert_eq!(restored_content, "DATABASE_URL=postgres://user:pass@localhost:5432/mydb\nSECRET_KEY=mysecret\n");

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
fn test_kiri_cli_commands_parsing() {
    let up_cli = Cli::try_parse_from(["syathir", "kiri", "up", "--build"]).unwrap();
    match up_cli.command {
        Commands::Kiri {
            action:
                Some(KiriAction::Up {
                    foreground: false,
                    build: true,
                    ..
                }),
            ..
        } => {}
        _ => panic!("expected KiriAction::Up"),
    }

    let share_cli =
        Cli::try_parse_from(["syathir", "kiri", "share", "8080", "--name", "demo"]).unwrap();
    match share_cli.command {
        Commands::Kiri {
            action: Some(KiriAction::Share { port: 8080, name }),
            ..
        } => assert_eq!(name.as_deref(), Some("demo")),
        _ => panic!("expected KiriAction::Share"),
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

    add_migration_with_opts("create_invoices_table", dir.path(), Some("sales"), None).unwrap();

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
    assert!(app_dir.join("database/migrations/.gitkeep").exists());
    assert!(!app_dir.join("database/fixtures").exists());
    assert!(app_dir.join("database/seeders/.gitkeep").exists());
    assert!(!app_dir.join("resources").exists(), "--api must not create resources/");
    assert!(!app_dir.join("postcss.config.js").exists(), "--api must not create postcss.config.js");
    assert!(!app_dir.join("package.json").exists(), "--api must not create package.json");
    assert!(!app_dir.join("vite.config.js").exists(), "--api must not create vite.config.js");
}

#[test]
fn test_space_separated_native_cli_subcommands() {
    let gen_cli = Cli::try_parse_from([
        "syathir", "gen", "model", "Product", "-m", "inventory",
    ])
    .unwrap();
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

    let deploy_cli =
        Cli::try_parse_from(["syathir", "deploy", "run", "--dry-run", "--skip-build"]).unwrap();
    assert!(matches!(
        deploy_cli.command,
        Commands::Deploy { action } if matches!(*action, DeployCmd::Run { dry_run: true, skip_build: true, .. })
    ));

    let backup_cli =
        Cli::try_parse_from(["syathir", "backup", "run", "--keep", "14"]).unwrap();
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
    assert!(api_root.join("src/modules/sales/api.rs").exists());
    assert!(api_root.join("src/modules/sales/models.rs").exists());
    assert!(api_root.join("src/modules/sales/repositories.rs").exists());
    assert!(api_root.join("src/modules/sales/controllers.rs").exists());
    assert!(api_root.join("src/modules/sales/requests.rs").exists());
    assert!(api_root.join("src/modules/sales/resources.rs").exists());
    assert!(!api_root.join("src/modules/sales/pages").exists());
    let api_mod_rs = fs::read_to_string(api_root.join("src/modules/sales/mod.rs")).unwrap();
    assert!(api_mod_rs.contains("define_module!"));
    assert!(api_mod_rs.contains("pub mod api;"));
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
    assert!(api_root.join("src/modules/sales/models/customer.rs").exists());
    assert!(api_root.join("src/modules/sales/repositories/customer_repository.rs").exists());
    assert!(api_root.join("src/modules/sales/controllers/customer.rs").exists());
    assert!(api_root.join("src/modules/sales/requests/store_customer_request.rs").exists());
    assert!(api_root.join("src/modules/sales/resources/customer_resource.rs").exists());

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
    assert!(vue_root.join("src/modules/billing/api.rs").exists());
    assert!(vue_root.join("src/modules/billing/models.rs").exists());
    assert!(vue_root.join("src/modules/billing/repositories.rs").exists());
    assert!(vue_root.join("src/modules/billing/controllers.rs").exists());
    assert!(vue_root.join("src/modules/billing/requests.rs").exists());
    assert!(vue_root.join("src/modules/billing/resources.rs").exists());
    assert!(vue_root.join("src/modules/billing/pages/Index.vue").exists());
    let vue_entry = fs::read_to_string(vue_root.join("resources/js/app.js")).unwrap();
    assert!(vue_entry.contains("../../src/modules/*/pages/**/*.vue"));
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
    assert!(cargo_toml.contains("\"macros\""));

    add_module("Billing", &root).unwrap();
    split_module("Billing", &root).unwrap();
    let svc_toml = fs::read_to_string(root.join("services/billing/Cargo.toml")).unwrap();
    assert!(svc_toml.contains("\"macros\""));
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
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS _syathir_cache"));
    assert!(sql.contains("expiration_ms BIGINT NOT NULL"));
    assert!(sql.contains("-- migrate:down"));

    let second = db_init_system_cmd(dir.path()).unwrap();
    assert_eq!(first, second, "db init-system should not duplicate existing system migration");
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
        ("vue_app", "vue", "resources/js/app.js", "resources/js/Pages/Auth/Login.vue"),
        ("svelte_app", "svelte", "resources/js/app.js", "resources/js/Pages/Auth/Login.svelte"),
        ("react_app", "react", "resources/js/app.tsx", "resources/js/Pages/Auth/Login.tsx"),
    ] {
        scaffold::new_app(name, dir.path(), fe).unwrap();
        let app_root = dir.path().join(name);
        let entry_js = fs::read_to_string(app_root.join(entry)).unwrap();
        assert!(entry_js.contains("router.on('before'"), "{fe} missing CSRF interceptor");
        assert!(entry_js.contains("'csrf-token': token"), "{fe} missing RFC 6648 csrf-token");
        let login_src = fs::read_to_string(app_root.join(login)).unwrap();
        assert!(!login_src.contains("X-CSRF-Token"), "{fe} Login still contains legacy X-CSRF-Token");
        assert!(login_src.contains("csrf-token"), "{fe} Login missing csrf-token");
    }
}

#[test]
fn test_add_seeder_generates_sql_and_default_dialect_is_postgres() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(detect_migration_dialect(dir.path(), None), "postgres");
    add_seeder("rbac_master", dir.path()).unwrap();
    let seeders_dir = dir.path().join("database/seeders");
    let files: Vec<_> = fs::read_dir(&seeders_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(files.len(), 1);
    assert!(files[0].ends_with("_rbac_master.sql"), "expected .sql seeder, got {:?}", files);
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
        let rec = users.find_by_email("admin@example.com").await.unwrap().unwrap();
        assert_eq!(rec.user.role, "super_admin");
        assert!(rec.password().starts_with("$argon2"), "password must be hashed with Argon2");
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
    assert!(root.join("resources/js/Pages/Admin/resources.js").exists());
    assert!(root.join("resources/js/Pages/Admin/AdminLayout.vue").exists());
    assert!(root.join("resources/js/Pages/Admin/Index.vue").exists());
    assert!(root.join("resources/js/Pages/Admin/Resource.vue").exists());
    let resource_vue = fs::read_to_string(root.join("resources/js/Pages/Admin/Resource.vue")).unwrap();
    assert!(resource_vue.contains("'csrf-token'"));
    assert!(resource_vue.contains("v-can"));

    add_module("Payments", &root).unwrap();
    split_module_with_opts("Payments", &root, true).unwrap();
    assert!(root.join("services/payments/proto/payments.proto").exists());
    assert!(root.join("services/payments/build.rs").exists());
    let cargo = fs::read_to_string(root.join("services/payments/Cargo.toml")).unwrap();
    assert!(cargo.contains("tonic = "));
    assert!(cargo.contains("tonic-build = "));
}
