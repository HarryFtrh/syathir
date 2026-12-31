use super::*;
use clap::Parser;

#[test]
fn parse_top_level_utility_commands() {
    let about = Cli::try_parse_from(["syathir", "about"]).unwrap();
    assert!(matches!(about.command, Commands::About));

    let lsp = Cli::try_parse_from(["syathir", "lsp"]).unwrap();
    assert!(matches!(lsp.command, Commands::Lsp));

    let docs = Cli::try_parse_from([
        "syathir", "docs", "-p", "4000", "--host", "0.0.0.0", "--path", "app",
    ])
    .unwrap();
    match docs.command {
        Commands::Docs { port, host, path } => {
            assert_eq!(port, 4000);
            assert_eq!(host, "0.0.0.0");
            assert_eq!(path, PathBuf::from("app"));
        }
        _ => panic!("expected Docs"),
    }

    let doctor = Cli::try_parse_from(["syathir", "doctor", "--json", "--path", "svc"]).unwrap();
    match doctor.command {
        Commands::Doctor { path, json } => {
            assert_eq!(path, PathBuf::from("svc"));
            assert!(json);
        }
        _ => panic!("expected Doctor"),
    }

    let check = Cli::try_parse_from([
        "syathir",
        "check",
        "--path",
        "app",
        "--schema",
        "db/schema.syathir",
    ])
    .unwrap();
    match check.command {
        Commands::Check { path, schema } => {
            assert_eq!(path, PathBuf::from("app"));
            assert_eq!(schema, PathBuf::from("db/schema.syathir"));
        }
        _ => panic!("expected Check"),
    }

    let routes = Cli::try_parse_from(["syathir", "routes"]).unwrap();
    assert!(matches!(routes.command, Commands::Routes { .. }));

    let e2e = Cli::try_parse_from(["syathir", "e2e", "--force", "-o", "e2e/out.ts"]).unwrap();
    match e2e.command {
        Commands::E2e { output, force, .. } => {
            assert_eq!(output, PathBuf::from("e2e/out.ts"));
            assert!(force);
        }
        _ => panic!("expected E2e"),
    }
}

#[test]
fn parse_new_dev_serve_and_maintenance_commands() {
    let new_cmd = Cli::try_parse_from([
        "syathir",
        "new",
        "my-app",
        "--frontend",
        "react",
        "--vexa-ui",
        "--api",
        "-i",
        "--path",
        "/tmp/ws",
    ])
    .unwrap();
    match new_cmd.command {
        Commands::New {
            name,
            path,
            frontend,
            vexa_ui,
            api,
            interactive,
        } => {
            assert_eq!(name.as_deref(), Some("my-app"));
            assert_eq!(path, PathBuf::from("/tmp/ws"));
            assert_eq!(frontend, "react");
            assert!(vexa_ui);
            assert!(api);
            assert!(interactive);
        }
        _ => panic!("expected New"),
    }

    let dev = Cli::try_parse_from([
        "syathir",
        "dev",
        "--with-worker",
        "--no-frontend",
        "--args",
        "run",
    ])
    .unwrap();
    match dev.command {
        Commands::Dev {
            args,
            with_worker,
            no_frontend,
            ..
        } => {
            assert_eq!(args, "run");
            assert!(with_worker);
            assert!(no_frontend);
        }
        _ => panic!("expected Dev"),
    }

    // Alias `watch` -> Dev
    let watch = Cli::try_parse_from(["syathir", "watch"]).unwrap();
    assert!(matches!(watch.command, Commands::Dev { .. }));

    let serve = Cli::try_parse_from(["syathir", "serve"]).unwrap();
    assert!(matches!(serve.command, Commands::Serve { .. }));

    let down = Cli::try_parse_from([
        "syathir",
        "down",
        "--secret",
        "bypass",
        "--retry",
        "120",
        "--message",
        "Upgrading",
    ])
    .unwrap();
    match down.command {
        Commands::Down {
            secret,
            retry,
            message,
            ..
        } => {
            assert_eq!(secret.as_deref(), Some("bypass"));
            assert_eq!(retry, 120);
            assert_eq!(message.as_deref(), Some("Upgrading"));
        }
        _ => panic!("expected Down"),
    }

    let up = Cli::try_parse_from(["syathir", "up"]).unwrap();
    assert!(matches!(up.command, Commands::Up { .. }));
}

#[test]
fn parse_new_with_vexa_frontends() {
    for fe in ["vexa-vue", "vexa-svelte"] {
        let cmd = Cli::try_parse_from(["syathir", "new", "my_app", "--frontend", fe]).unwrap();
        match cmd.command {
            Commands::New { name, frontend, .. } => {
                assert_eq!(name.as_deref(), Some("my_app"));
                assert_eq!(frontend, fe);
            }
            _ => panic!("expected New for --frontend {fe}"),
        }
    }
}

#[test]
fn parse_add_generate_split_and_stub_publish_commands() {
    let add = Cli::try_parse_from([
        "syathir",
        "add",
        "controller",
        "Invoice",
        "-m",
        "billing",
        "--dialect",
        "postgres",
    ])
    .unwrap();
    match add.command {
        Commands::Add {
            kind,
            name,
            module,
            dialect,
            ..
        } => {
            assert!(matches!(kind, AddKind::Controller));
            assert_eq!(name, "Invoice");
            assert_eq!(module.as_deref(), Some("billing"));
            assert_eq!(dialect.as_deref(), Some("postgres"));
        }
        _ => panic!("expected Add"),
    }

    // Visible alias `gen` -> Add
    let gen_cmd =
        Cli::try_parse_from(["syathir", "gen", "migration", "create_orders", "--sql"]).unwrap();
    match gen_cmd.command {
        Commands::Add {
            kind, name, sql, ..
        } => {
            assert!(matches!(kind, AddKind::Migration));
            assert_eq!(name, "create_orders");
            assert!(sql);
        }
        _ => panic!("expected Add via alias gen"),
    }

    let generate = Cli::try_parse_from([
        "syathir",
        "generate",
        "--dialect",
        "sqlite",
        "--api",
        "--modular",
        "--flutter",
        "--sql",
    ])
    .unwrap();
    match generate.command {
        Commands::Generate {
            dialect,
            api,
            modular,
            flat,
            flutter,
            sql,
            ..
        } => {
            assert_eq!(dialect, "sqlite");
            assert!(api);
            assert!(modular);
            assert!(!flat);
            assert!(flutter);
            assert!(sql);
        }
        _ => panic!("expected Generate"),
    }

    let split = Cli::try_parse_from(["syathir", "split", "module", "payments", "--grpc"]).unwrap();
    match split.command {
        Commands::Split {
            kind, name, grpc, ..
        } => {
            assert!(matches!(kind, SplitKind::Module));
            assert_eq!(name, "payments");
            assert!(grpc);
        }
        _ => panic!("expected Split"),
    }

    let stubs = Cli::try_parse_from(["syathir", "stubs", "--force"]).unwrap();
    match stubs.command {
        Commands::StubPublish { force, .. } => assert!(force),
        _ => panic!("expected StubPublish"),
    }
}

#[test]
fn parse_db_subcommands() {
    let migrate = Cli::try_parse_from(["syathir", "db", "migrate"]).unwrap();
    assert!(matches!(
        migrate.command,
        Commands::Db { action } if matches!(*action, DbCmd::Migrate { .. })
    ));

    let fresh = Cli::try_parse_from(["syathir", "db", "fresh", "--seed", "--force"]).unwrap();
    match fresh.command {
        Commands::Db { action } => match *action {
            DbCmd::Fresh { seed, force, .. } => {
                assert!(seed);
                assert!(force);
            }
            _ => panic!("expected DbCmd::Fresh"),
        },
        _ => panic!("expected Db"),
    }

    let rollback = Cli::try_parse_from(["syathir", "db", "rollback", "--steps", "3"]).unwrap();
    match rollback.command {
        Commands::Db { action } => match *action {
            DbCmd::Rollback { steps, .. } => assert_eq!(steps, 3),
            _ => panic!("expected DbCmd::Rollback"),
        },
        _ => panic!("expected Db"),
    }

    for args in [
        vec!["syathir", "db", "status"],
        vec![
            "syathir",
            "db",
            "diff",
            "-n",
            "add_users",
            "--dialect",
            "mysql",
        ],
        vec!["syathir", "db", "seed", "--force"],
        vec!["syathir", "db", "wipe", "-f"],
        vec!["syathir", "db", "init-system"],
        vec!["syathir", "db", "setup"],
    ] {
        let parsed = Cli::try_parse_from(args).unwrap();
        assert!(matches!(parsed.command, Commands::Db { .. }));
    }
}

#[test]
fn parse_schema_subcommands() {
    type SchemaCase<'a> = (&'a [&'a str], fn(&SchemaCmd) -> bool);
    let cases: &[SchemaCase<'_>] = &[
        (&["syathir", "schema", "check"], |c| {
            matches!(c, SchemaCmd::Check { .. })
        }),
        (
            &[
                "syathir",
                "schema",
                "generate",
                "--inertia",
                "--flat",
                "--sql",
            ],
            |c| {
                matches!(
                    c,
                    SchemaCmd::Generate {
                        inertia: true,
                        flat: true,
                        sql: true,
                        ..
                    }
                )
            },
        ),
        (&["syathir", "schema", "openapi", "-o", "api.json"], |c| {
            matches!(c, SchemaCmd::ExportOpenApi { .. })
        }),
        (&["syathir", "schema", "diff", "-n", "v2"], |c| {
            matches!(c, SchemaCmd::Diff { .. })
        }),
        (
            &[
                "syathir",
                "schema",
                "drift",
                "--database-url",
                "sqlite::memory:",
            ],
            |c| {
                matches!(
                    c,
                    SchemaCmd::Drift {
                        database_url: Some(_),
                        ..
                    }
                )
            },
        ),
        (&["syathir", "schema", "ts", "-o", "client.ts"], |c| {
            matches!(c, SchemaCmd::Ts { .. })
        }),
        (&["syathir", "schema", "admin"], |c| {
            matches!(c, SchemaCmd::Admin { .. })
        }),
    ];

    for (argv, pred) in cases {
        let cli = Cli::try_parse_from(*argv).unwrap();
        match cli.command {
            Commands::Schema { action } => assert!(pred(&action), "failed for {argv:?}"),
            _ => panic!("expected Schema for {argv:?}"),
        }
    }
}

#[test]
fn parse_backup_queue_schedule_and_ops_subcommands() {
    let backup_run = Cli::try_parse_from([
        "syathir",
        "backup",
        "run",
        "--keep",
        "14",
        "--output-dir",
        "/var/backups",
    ])
    .unwrap();
    match backup_run.command {
        Commands::Backup { action } => match *action {
            BackupCmd::Run {
                keep, output_dir, ..
            } => {
                assert_eq!(keep, 14);
                assert_eq!(output_dir, PathBuf::from("/var/backups"));
            }
            _ => panic!("expected BackupCmd::Run"),
        },
        _ => panic!("expected Backup"),
    }

    let backup_restore = Cli::try_parse_from([
        "syathir",
        "backup",
        "restore",
        "dump.sql.enc",
        "-o",
        "restored.sql",
    ])
    .unwrap();
    match backup_restore.command {
        Commands::Backup { action } => match *action {
            BackupCmd::Restore { file, output, .. } => {
                assert_eq!(file, PathBuf::from("dump.sql.enc"));
                assert_eq!(output, PathBuf::from("restored.sql"));
            }
            _ => panic!("expected BackupCmd::Restore"),
        },
        _ => panic!("expected Backup"),
    }

    let auth = Cli::try_parse_from([
        "syathir",
        "auth",
        "create-admin",
        "--email",
        "admin@example.com",
        "--password",
        "s3cret",
    ])
    .unwrap();
    assert!(matches!(
        auth.command,
        Commands::Auth { action } if matches!(*action, AuthCmd::CreateAdmin { .. })
    ));

    for args in [
        vec!["syathir", "work", "--queue", "emails", "-c", "4"],
        vec!["syathir", "schedule", "list"],
        vec!["syathir", "schedule", "run", "--force"],
        vec!["syathir", "schedule", "retry", "job-42"],
        vec!["syathir", "queue", "stats", "--queue", "default"],
        vec!["syathir", "queue", "retry", "99"],
        vec!["syathir", "queue", "monitor", "--max", "200"],
        vec!["syathir", "env", "keygen"],
        vec!["syathir", "env", "encrypt"],
        vec!["syathir", "cache", "clear-all"],
        vec!["syathir", "storage", "link"],
        vec!["syathir", "search", "index", "products"],
        vec![
            "syathir", "deploy", "init", "--app", "shop", "--port", "9000",
        ],
        vec!["syathir", "repl", "-e", "SELECT 1", "--allow-write"],
        vec!["syathir", "clickhouse", "--database", "events"],
    ] {
        assert!(
            Cli::try_parse_from(&args).is_ok(),
            "expected valid CLI args: {args:?}"
        );
    }
}

#[test]
fn reject_invalid_subcommands_missing_required_args_and_conflicts() {
    // Unknown subcommand
    assert!(Cli::try_parse_from(["syathir", "nonexistent"]).is_err());
    // Missing subcommand entirely
    assert!(Cli::try_parse_from(["syathir"]).is_err());
    // Missing required positional args
    assert!(Cli::try_parse_from(["syathir", "add"]).is_err());
    assert!(Cli::try_parse_from(["syathir", "add", "controller"]).is_err());
    assert!(Cli::try_parse_from(["syathir", "add", "bogus_kind", "Foo"]).is_err());
    assert!(Cli::try_parse_from(["syathir", "split", "module"]).is_err());
    assert!(Cli::try_parse_from(["syathir", "search", "index"]).is_err());
    assert!(Cli::try_parse_from(["syathir", "queue", "retry"]).is_err());
    // Missing required --output flag on backup restore
    assert!(Cli::try_parse_from(["syathir", "backup", "restore", "dump.sql"]).is_err());
    // Conflicting flags: --modular and --flat
    assert!(Cli::try_parse_from(["syathir", "generate", "--modular", "--flat"]).is_err());
    assert!(Cli::try_parse_from(["syathir", "schema", "generate", "--modular", "--flat"]).is_err());
    // Invalid numeric flag value
    assert!(Cli::try_parse_from(["syathir", "db", "rollback", "--steps", "abc"]).is_err());
    assert!(Cli::try_parse_from(["syathir", "docs", "--port", "not-a-port"]).is_err());
}
