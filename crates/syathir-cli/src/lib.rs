#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::Parser;

mod backup;
mod check;
mod cli;
mod commands;
mod deploy;
mod docker;
mod docs_server;
mod env_crypto;
mod lsp;
mod repl;
mod routes;
mod scaffold;
mod schema;
mod wizard;

use cli::*;
use commands::generators::*;
use commands::queue_ops::*;
use commands::runtime::*;
use commands::schema_ops::*;
pub(crate) use scaffold::new_app;

pub fn run() -> Result<()> {
    let mut args: Vec<String> = std::env::args().collect();

    if args.len() > 1 && args[1] == "syathir" {
        args.remove(1);
    }
    let cli = Cli::parse_from(args);
    match cli.command {
        Commands::About => about(),
        Commands::Lsp => lsp::run_lsp_server()?,
        Commands::Docs { port, host, path } => {
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(docs_server::start_docs_server(&host, port, &path))?;
        }
        Commands::Docker {
            name,
            path,
            force,
            replica,
            clickhouse,
            elasticsearch,
        } => {
            let app_name = name.unwrap_or_else(|| {
                path.canonicalize()
                    .ok()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
                    .unwrap_or_else(|| "app".to_string())
            });
            docker::init_docker(&path, &app_name, force, replica, clickhouse, elasticsearch)?;
        }
        Commands::Kiri { action, path } => match action.unwrap_or(KiriAction::Status) {
            KiriAction::Init {
                name,
                force,
                replica,
                clickhouse,
                elasticsearch,
            } => {
                let app_name = name.unwrap_or_else(|| {
                    path.canonicalize()
                        .ok()
                        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
                        .unwrap_or_else(|| "app".to_string())
                });
                docker::init_docker(&path, &app_name, force, replica, clickhouse, elasticsearch)?;
            }
            KiriAction::Up {
                foreground,
                build,
                file,
            } => {
                let mut sub = vec!["up"];
                if !foreground {
                    sub.push("-d");
                }
                if build {
                    sub.push("--build");
                }
                docker::run_compose_command(&path, file.as_deref(), &sub)?;
            }
            KiriAction::Down { volumes, file } => {
                let mut sub = vec!["down"];
                if volumes {
                    sub.push("-v");
                }
                docker::run_compose_command(&path, file.as_deref(), &sub)?;
            }
            KiriAction::Logs { follow, file } => {
                let mut sub = vec!["logs"];
                if follow {
                    sub.push("-f");
                }
                docker::run_compose_command(&path, file.as_deref(), &sub)?;
            }
            KiriAction::Status => {
                docker::print_kiri_status(&path)?;
            }
            KiriAction::Share { port, name } => {
                docker::run_kiri_share(&path, port, name.as_deref())?;
            }
            KiriAction::K8s { cmd } => {
                docker::run_kiri_k8s(&path, &cmd)?;
            }
        },
        Commands::DeploySystemd { name, user, path } => {
            let app_name = name.unwrap_or_else(|| {
                path.canonicalize()
                    .ok()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
                    .unwrap_or_else(|| "app".to_string())
            });
            docker::init_systemd(&path, &app_name, &user)?;
        }
        Commands::Check { path, schema } => {
            let schema_path = if schema.is_absolute() {
                schema
            } else {
                path.join(schema)
            };
            check::run_preflight_check(&path, &schema_path)?;
        }
        Commands::RouteList { path } => {
            let routes = routes::scan_routes(&path)?;
            routes::print_route_table(&routes);
        }
        Commands::New {
            name,
            path,
            frontend,
            api,
            proxy,
            interactive,
        } => {
            let effective_frontend = if api { "api" } else { frontend.as_str() };
            match (interactive, name) {
                (false, Some(app_name)) => {
                    new_app(&app_name, &path, effective_frontend, &proxy)?;
                }
                (_, maybe_name) => {
                    let conf = wizard::prompt_wizard(maybe_name.as_deref(), &path)?;
                    new_app(&conf.name, &conf.path, &conf.frontend, &conf.proxy)?;
                    if conf.flutter {
                        println!("\x1b[1;32m✓ Scaffolding Flutter client for `{}`...\x1b[0m", conf.name);
                        let project_dir = conf.path.join(to_snake(&conf.name));
                        let schema_file = project_dir.join("schema.syathir");
                        if schema_file.exists() {
                            let opts = schema::GeneratorOptions {
                                dialect: "postgres".to_string(),
                                inertia: false,
                                factories: false,
                                api_only: true,
                                modular: false,
                                flutter: true,
                                stubs_dir: None,
                            };
                            let _ = schema::generate_from_schema(&schema_file, &project_dir, &opts);
                        }
                    }
                }
            }
        }
        Commands::Add {
            kind,
            name,
            module,
            dialect,
            path,
        } => match kind {
            AddKind::Migration if module.is_some() || dialect.is_some() => {
                add_migration_with_opts(&name, &path, module.as_deref(), dialect.as_deref())?
            }
            other => {
                let scoped = module.map(|m| format!("{m}/{name}")).unwrap_or(name);
                add(other, &scoped, &path)?
            }
        },
        Commands::Make { kind, name, path } => add(kind, &name, &path)?,
        Commands::MakeLegacy(cmd) => match *cmd {
            MakeLegacyCommands::MakeController { name, module, path } => {
                let scoped = module.map(|m| format!("{m}/{name}")).unwrap_or(name);
                add(AddKind::Controller, &scoped, &path)?
            }
            MakeLegacyCommands::MakeModel { name, module, path } => {
                let scoped = module.map(|m| format!("{m}/{name}")).unwrap_or(name);
                add(AddKind::Model, &scoped, &path)?
            }
            MakeLegacyCommands::MakeMigration {
                name,
                module,
                dialect,
                path,
            } => add_migration_with_opts(&name, &path, module.as_deref(), dialect.as_deref())?,
            MakeLegacyCommands::MakeJob { name, path } => add(AddKind::Job, &name, &path)?,
            MakeLegacyCommands::MakeEvent { name, path } => add(AddKind::Event, &name, &path)?,
            MakeLegacyCommands::MakeListener { name, path } => add(AddKind::Listener, &name, &path)?,
            MakeLegacyCommands::MakeMail { name, path } => add(AddKind::Mail, &name, &path)?,
            MakeLegacyCommands::MakeNotification { name, path } => add(AddKind::Notification, &name, &path)?,
            MakeLegacyCommands::MakeMiddleware { name, path } => add(AddKind::Middleware, &name, &path)?,
            MakeLegacyCommands::MakeRequest { name, module, path } => {
                let scoped = module.map(|m| format!("{m}/{name}")).unwrap_or(name);
                add(AddKind::Request, &scoped, &path)?
            }
            MakeLegacyCommands::MakePolicy { name, path } => add(AddKind::Policy, &name, &path)?,
            MakeLegacyCommands::MakeResource { name, module, path } => {
                let scoped = module.map(|m| format!("{m}/{name}")).unwrap_or(name);
                add(AddKind::Resource, &scoped, &path)?
            }
            MakeLegacyCommands::MakeFactory { name, path } => add(AddKind::Factory, &name, &path)?,
            MakeLegacyCommands::MakeSeeder { name, path } => add(AddKind::Seeder, &name, &path)?,
            MakeLegacyCommands::MakeCommand { name, path } => add(AddKind::Command, &name, &path)?,
            MakeLegacyCommands::MakeContract { name, path } => add(AddKind::Contract, &name, &path)?,
            MakeLegacyCommands::MakeChannel { name, path } => add(AddKind::Channel, &name, &path)?,
            MakeLegacyCommands::MakeE2e { output, force, path } => {
                commands::e2e::make_e2e_cmd(&path, &output, force)?
            }
            MakeLegacyCommands::MakeTs { input, output, path } => schema_ts_cmd(
                &input,
                &output,
                "Syathir Application API",
                "1.0.0",
                &path,
            )?,
        },
        Commands::KeyGenerate { path } => key_generate_cmd(&path)?,
        Commands::EnvEncrypt {
            key,
            env_file,
            output,
            path,
        } => env_encrypt_cmd(&path, &env_file, &output, key)?,
        Commands::EnvDecrypt {
            key,
            env_file,
            output,
            force,
            path,
        } => env_decrypt_cmd(&path, &env_file, &output, key, force)?,
        Commands::Down {
            secret,
            retry,
            message,
            path,
        } => down_cmd(&path, secret, retry, message)?,
        Commands::Up { path } => up_cmd(&path)?,
        Commands::MigrateFresh { seed, path } => pollster_run(migrate_fresh_cmd(path, seed))?,
        Commands::DbWipe { force, path } => pollster_run(db_wipe_cmd(path, force))?,
        Commands::StorageLink { path } => storage_link_cmd(&path)?,
        Commands::CacheClear { path } => cache_clear_cmd(&path)?,
        Commands::OptimizeClear { path } => optimize_clear_cmd(&path)?,
        Commands::Serve { path } => serve_cmd(&path)?,
        Commands::Dev {
            path,
            args,
            with_worker,
            no_frontend,
        } => dev_watch_cmd(&path, &args, with_worker, !no_frontend)?,
        Commands::Generate {
            schema,
            path,
            dialect,
            inertia,
            api,
            modular: _modular,
            flat,
            flutter,
            stubs,
        } => generate_cmd(&schema, &path, &dialect, inertia, api, !flat, flutter, stubs)?,
        Commands::StubPublish { path, force } => stub_publish_cmd(&path, force)?,
        Commands::OpenApiExport {
            schema,
            output,
            title,
            version,
            path,
        } => openapi_export_cmd(&schema, &output, &title, &version, &path)?,
        Commands::Schema { action } => match action {
            SchemaCmd::Check { schema, path } => schema_check_cmd(&schema, &path)?,
            SchemaCmd::Generate {
                schema,
                path,
                dialect,
                inertia,
                api,
                modular: _modular,
                flat,
                flutter,
                stubs,
            } => generate_cmd(&schema, &path, &dialect, inertia, api, !flat, flutter, stubs)?,
            SchemaCmd::ExportOpenApi {
                schema,
                output,
                title,
                version,
                path,
            } => openapi_export_cmd(&schema, &output, &title, &version, &path)?,
            SchemaCmd::Diff {
                name,
                schema,
                path,
                dialect,
            } => migrate_diff_cmd(name.as_deref(), &schema, &path, &dialect)?,
            SchemaCmd::Drift {
                schema,
                path,
                database_url,
            } => pollster_run(schema_drift_cmd(schema, path, database_url))?,
            SchemaCmd::Ts {
                input,
                output,
                title,
                version,
                path,
            } => schema_ts_cmd(&input, &output, &title, &version, &path)?,
        },
        Commands::Migrate { path } => pollster_run(migrate_cmd(path))?,
        Commands::MigrateDiff {
            name,
            schema,
            path,
            dialect,
        } => migrate_diff_cmd(name.as_deref(), &schema, &path, &dialect)?,
        Commands::MigrationStatus { path } => pollster_run(migration_status_cmd(path))?,
        Commands::Rollback { path, steps } => pollster_run(rollback_cmd(path, steps))?,
        Commands::Work {
            queue,
            path,
            concurrency,
            max_jobs,
            max_time,
            memory,
            timeout,
            drain_timeout,
            sleep,
        } => work_cmd(
            &path,
            &WorkOptions {
                queue,
                concurrency,
                max_jobs,
                max_time,
                memory,
                timeout,
                drain_timeout,
                sleep,
            },
        )?,
        Commands::QueueLegacy(cmd) => match *cmd {
            QueueLegacyCommands::QueueFailed { queue, limit, path } => {
                pollster_run(queue_failed_cmd(path, queue, limit))?
            }
            QueueLegacyCommands::QueueRetry { id, queue, path } => {
                pollster_run(queue_retry_cmd(path, queue, id))?
            }
            QueueLegacyCommands::QueueFlush { queue, path } => {
                pollster_run(queue_flush_cmd(path, queue))?
            }
            QueueLegacyCommands::QueueStats { queue, path } => {
                pollster_run(queue_stats_cmd(path, queue))?
            }
            QueueLegacyCommands::QueueRestart { path } => queue_restart_cmd(&path)?,
            QueueLegacyCommands::QueuePause { path } => queue_pause_cmd(&path)?,
            QueueLegacyCommands::QueueResume { path } => queue_resume_cmd(&path)?,
            QueueLegacyCommands::QueueMonitor {
                queues,
                max,
                max_failed,
                path,
            } => pollster_run(queue_monitor_cmd(path, queues, max, max_failed))?,
            QueueLegacyCommands::QueuePrune { days, queue, path } => {
                pollster_run(queue_prune_cmd(path, queue, days))?
            }
        },
        Commands::Schedule { action, path } => schedule_cmd(action, &path)?,
        Commands::Split { kind, name, path } => match kind {
            SplitKind::Module => split_module(&name, &path)?,
        },
        Commands::Seed { path } => seed_cmd(&path)?,
        Commands::DbFixtures { dir, path } => pollster_run(fixtures_cmd(path, dir))?,
        Commands::ClickHouse {
            database,
            pg_host,
            pg_port,
            pg_db,
            pg_user,
            pg_password,
        } => {
            clickhouse_ddl_cmd(&database, &pg_host, pg_port, &pg_db, &pg_user, &pg_password);
        }
        Commands::SearchFlush { index, path } => pollster_run(search_flush_cmd(path, index))?,
        Commands::SearchIndex { index, path } => search_index_cmd(&path, &index)?,
        Commands::Repl {
            path,
            execute,
            allow_write,
        } => pollster_run(repl::run_repl(&path, execute, allow_write))?,
        Commands::Db { action } => match *action {
            DbCmd::Migrate { path } => pollster_run(migrate_cmd(path))?,
            DbCmd::Fresh { seed, path } => pollster_run(migrate_fresh_cmd(path, seed))?,
            DbCmd::Rollback { path, steps } => pollster_run(rollback_cmd(path, steps))?,
            DbCmd::Status { path } => pollster_run(migration_status_cmd(path))?,
            DbCmd::Diff {
                name,
                schema,
                path,
                dialect,
            } => migrate_diff_cmd(name.as_deref(), &schema, &path, &dialect)?,
            DbCmd::Seed { path } => seed_cmd(&path)?,
            DbCmd::Fixtures { dir, path } => pollster_run(fixtures_cmd(path, dir))?,
            DbCmd::Wipe { force, path } => pollster_run(db_wipe_cmd(path, force))?,
        },
        Commands::Queue { action } => match *action {
            QueueCmd::Work {
                queue,
                path,
                concurrency,
                max_jobs,
                max_time,
                memory,
                timeout,
                drain_timeout,
                sleep,
            } => work_cmd(
                &path,
                &WorkOptions {
                    queue,
                    concurrency,
                    max_jobs,
                    max_time,
                    memory,
                    timeout,
                    drain_timeout,
                    sleep,
                },
            )?,
            QueueCmd::Stats { queue, path } => pollster_run(queue_stats_cmd(path, queue))?,
            QueueCmd::Failed { queue, limit, path } => {
                pollster_run(queue_failed_cmd(path, queue, limit))?
            }
            QueueCmd::Retry { id, queue, path } => {
                pollster_run(queue_retry_cmd(path, queue, id))?
            }
            QueueCmd::Flush { queue, path } => pollster_run(queue_flush_cmd(path, queue))?,
            QueueCmd::Restart { path } => queue_restart_cmd(&path)?,
            QueueCmd::Pause { path } => queue_pause_cmd(&path)?,
            QueueCmd::Resume { path } => queue_resume_cmd(&path)?,
            QueueCmd::Monitor {
                queues,
                max,
                max_failed,
                path,
            } => pollster_run(queue_monitor_cmd(path, queues, max, max_failed))?,
            QueueCmd::Prune { days, queue, path } => {
                pollster_run(queue_prune_cmd(path, queue, days))?
            }
        },
        Commands::Env { action } => match *action {
            EnvCmd::Key { path } => key_generate_cmd(&path)?,
            EnvCmd::Encrypt {
                key,
                env_file,
                output,
                path,
            } => env_encrypt_cmd(&path, &env_file, &output, key)?,
            EnvCmd::Decrypt {
                key,
                env_file,
                output,
                force,
                path,
            } => env_decrypt_cmd(&path, &env_file, &output, key, force)?,
        },
        Commands::Cache { action } => match *action {
            CacheCmd::Clear { path } => cache_clear_cmd(&path)?,
            CacheCmd::ClearAll { path } => optimize_clear_cmd(&path)?,
        },
        Commands::Storage { action } => match *action {
            StorageCmd::Link { path } => storage_link_cmd(&path)?,
        },
        Commands::Search { action } => match *action {
            SearchCmd::Index { index, path } => search_index_cmd(&path, &index)?,
            SearchCmd::Flush { index, path } => pollster_run(search_flush_cmd(path, index))?,
        },
        Commands::Deploy { action } => match *action {
            DeployCmd::Init { name, force, path } => {
                let app_name = name.unwrap_or_else(|| {
                    path.canonicalize()
                        .ok()
                        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
                        .unwrap_or_else(|| "app".to_string())
                });
                deploy::init_deploy_config(&path, &app_name, force)?;
            }
            DeployCmd::Run {
                config,
                skip_build,
                dry_run,
                path,
            } => deploy::run_deploy(&path, &config, skip_build, dry_run)?,
            DeployCmd::Rollback {
                config,
                dry_run,
                path,
            } => deploy::run_rollback(&path, &config, dry_run)?,
        },
        Commands::Backup { action } => match *action {
            BackupCmd::Run {
                output_dir,
                keep,
                key,
                database_url,
                path,
            } => {
                backup::run_backup(&path, &output_dir, keep, key.as_deref(), database_url.as_deref())?;
            }
            BackupCmd::Restore {
                file,
                output,
                key,
                path,
            } => {
                backup::run_restore(&path, &file, &output, key.as_deref())?;
            }
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests;
