#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::Parser;

mod backup;
mod check;
mod cli;
mod commands;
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
#[cfg(test)]
pub(crate) use scaffold::new_app;

fn run_new_cmd(
    name: Option<String>,
    path: &std::path::Path,
    frontend: &str,
    vexa_ui: bool,
    api: bool,
    interactive: bool,
) -> Result<()> {
    let effective_frontend = if api { "api" } else { frontend };
    match (interactive, name) {
        (false, Some(app_name)) => {
            scaffold::new_app_with_options(&app_name, path, effective_frontend, vexa_ui)?;
        }
        (_, maybe_name) => {
            let conf = wizard::prompt_wizard(maybe_name.as_deref(), path)?;
            scaffold::new_app_with_options(&conf.name, &conf.path, &conf.frontend, vexa_ui)?;
            if conf.flutter {
                println!(
                    "\x1b[1;32m✓ Scaffolding Flutter client for `{}`...\x1b[0m",
                    conf.name
                );
                let project_dir = conf.path.join(to_snake(&conf.name));
                let schema_file = project_dir.join("schema.syathir");
                if schema_file.exists() {
                    let opts = schema::GeneratorOptions {
                        dialect: "postgres".to_string(),
                        inertia: false,
                        factories: false,
                        api_only: true,
                        modular: true,
                        flutter: true,
                        sql_migrations: false,
                        stubs_dir: None,
                    };
                    schema::generate_from_schema(&schema_file, &project_dir, &opts)?;
                }
            }
        }
    }
    Ok(())
}

fn run_schema_cmd(action: SchemaCmd) -> Result<()> {
    match action {
        SchemaCmd::Check { schema, path } => schema_check_cmd(&schema, &path)?,
        SchemaCmd::Generate {
            schema,
            path,
            dialect,
            inertia,
            api,
            modular,
            flat,
            flutter,
            sql,
            stubs,
        } => {
            let modular = modular || !flat;
            let opts = schema::GeneratorOptions {
                dialect,
                inertia: inertia && !api,
                factories: true,
                api_only: api,
                modular,
                flutter,
                sql_migrations: sql,
                stubs_dir: stubs,
            };
            generate_cmd(&schema, &path, &opts)?;
        }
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
        SchemaCmd::Admin { schema, path } => schema_admin_cmd(&schema, &path)?,
    }
    Ok(())
}

fn run_db_cmd(action: DbCmd) -> Result<()> {
    match action {
        DbCmd::Migrate { path } => pollster_run(migrate_cmd(path))?,
        DbCmd::Fresh { seed, force, path } => {
            pollster_run(migrate_fresh_cmd(path, seed, force))?;
        }
        DbCmd::Rollback { path, steps } => pollster_run(rollback_cmd(path, steps))?,
        DbCmd::Status { path } => pollster_run(migration_status_cmd(path))?,
        DbCmd::Diff {
            name,
            schema,
            path,
            dialect,
        } => migrate_diff_cmd(name.as_deref(), &schema, &path, &dialect)?,
        DbCmd::Seed { force, path } => pollster_run(seed_cmd(path, force))?,
        DbCmd::Wipe { force, path } => pollster_run(db_wipe_cmd(path, force))?,
        DbCmd::InitSystem { path } => {
            db_init_system_cmd(&path)?;
        }
        DbCmd::Setup { path } => pollster_run(db_setup_cmd(path))?,
    }
    Ok(())
}

fn run_queue_cmd(action: QueueCmd) -> Result<()> {
    match action {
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
            pollster_run(queue_failed_cmd(path, queue, limit))?;
        }
        QueueCmd::Retry { id, queue, path } => pollster_run(queue_retry_cmd(path, queue, id))?,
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
            pollster_run(queue_prune_cmd(path, queue, days))?;
        }
    }
    Ok(())
}

fn resolve_cli_target_path(args: &[String]) -> Option<PathBuf> {
    let mut i = 1;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            break;
        }
        if let Some(val) = arg.strip_prefix("--path=") {
            if !val.is_empty() {
                return Some(PathBuf::from(val));
            }
        } else if arg == "--path" && i + 1 < args.len() {
            return Some(PathBuf::from(&args[i + 1]));
        }
        i += 1;
    }
    std::env::current_dir().ok()
}

pub fn run() -> Result<()> {
    let mut args: Vec<String> = std::env::args().collect();

    if args.len() > 1 && args[1] == "syathir" {
        args.remove(1);
    }
    let target_root = resolve_cli_target_path(&args);
    let cli = Cli::parse_from(args);
    if !matches!(
        cli.command,
        Commands::About | Commands::Lsp | Commands::Doctor { .. } | Commands::New { .. }
    ) {
        if let Some(root) = target_root {
            commands::doctor::warn_if_cli_version_mismatched(&root);
        }
    }
    match cli.command {
        Commands::About => about(),
        Commands::Lsp => lsp::run_lsp_server()?,
        Commands::Docs { port, host, path } => {
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(docs_server::start_docs_server(&host, port, &path))?;
        }
        Commands::Doctor { path, json } => {
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(commands::doctor::run_doctor(&path, json))?;
        }
        Commands::Check { path, schema } => {
            let schema_path = if schema.is_absolute() {
                schema
            } else {
                path.join(schema)
            };
            check::run_preflight_check(&path, &schema_path)?;
        }
        Commands::Routes { path } => {
            let routes = routes::scan_routes(&path)?;
            routes::print_route_table(&routes);
        }
        Commands::E2e {
            output,
            force,
            path,
        } => commands::e2e::make_e2e_cmd(&path, &output, force)?,
        Commands::New {
            name,
            path,
            frontend,
            vexa_ui,
            api,
            interactive,
        } => run_new_cmd(name, &path, &frontend, vexa_ui, api, interactive)?,
        Commands::Add {
            kind,
            name,
            module,
            dialect,
            sql,
            path,
        } => match kind {
            AddKind::Migration => {
                add_migration_with_opts(&name, &path, module.as_deref(), dialect.as_deref(), sql)?;
            }
            other => {
                let scoped = module.map(|m| format!("{m}/{name}")).unwrap_or(name);
                add(other, &scoped, &path)?;
            }
        },
        Commands::Down {
            secret,
            retry,
            message,
            path,
        } => down_cmd(&path, secret, retry, message)?,
        Commands::Up { path } => up_cmd(&path)?,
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
            modular,
            flat,
            flutter,
            sql,
            stubs,
        } => {
            let modular = modular || !flat;
            let opts = schema::GeneratorOptions {
                dialect,
                inertia: inertia && !api,
                factories: true,
                api_only: api,
                modular,
                flutter,
                sql_migrations: sql,
                stubs_dir: stubs,
            };
            generate_cmd(&schema, &path, &opts)?;
        }
        Commands::StubPublish { path, force } => stub_publish_cmd(&path, force)?,
        Commands::Schema { action } => run_schema_cmd(action)?,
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
        Commands::Schedule { action, path } => pollster_run(schedule_cmd(action, &path))?,
        Commands::Split {
            kind,
            name,
            grpc,
            path,
        } => match kind {
            SplitKind::Module => split_module_with_opts(&name, &path, grpc)?,
        },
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
        Commands::Repl {
            path,
            execute,
            allow_write,
        } => pollster_run(repl::run_repl(&path, execute, allow_write))?,
        Commands::Db { action } => run_db_cmd(*action)?,
        Commands::Auth { action } => match *action {
            AuthCmd::CreateAdmin {
                email,
                name,
                password,
                role,
                path,
            } => pollster_run(auth_create_admin_cmd(email, name, password, role, path))?,
        },
        Commands::Queue { action } => run_queue_cmd(*action)?,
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
        Commands::Backup { action } => match *action {
            BackupCmd::Run {
                output_dir,
                keep,
                key,
                database_url,
                path,
            } => {
                backup::run_backup(
                    &path,
                    &output_dir,
                    keep,
                    key.as_deref(),
                    database_url.as_deref(),
                )?;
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
        Commands::Deploy { action } => match *action {
            DeployCmd::Init {
                app,
                host,
                domain,
                port,
                remote_dir,
                force,
                path,
            } => {
                commands::deploy::deploy_init_cmd(
                    &path,
                    &commands::deploy::DeployInitOptions {
                        app,
                        host,
                        domain,
                        port,
                        remote_dir,
                        force,
                    },
                )?;
            }
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests;
