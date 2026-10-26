//! Syathir CLI — scaffolding and project tooling.
//!
//!   syathir new <name>          create an app
//!   syathir add <kind> <name>   scaffold a piece (controller, model, …)
//!   syathir serve               run the HTTP server (hint)
//!   syathir migrate             run migrations
//!   syathir work                start a queue worker
//!   syathir about               framework info

#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};

mod check;
mod routes;
mod schema;
mod tinker;

#[derive(Parser)]
#[command(name = "syathir")]
#[command(version, about = "Syathir — precision in motion", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Show framework identity and CLI map
    About,

    /// Run static pre-flight diagnostics on application schema, RLS, and module boundaries
    Check {
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Path to schema file (default: schema.syathir)
        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,
    },

    /// List registered application routes, handlers, and security scopes
    #[command(name = "route:list", alias = "routes")]
    RouteList {
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Create a new Syathir application
    New {
        /// Application crate / folder name
        name: String,
        /// Parent directory (default: current dir)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Frontend framework: svelte (default), vue, or react
        #[arg(long, default_value = "svelte")]
        frontend: String,
        /// Reverse proxy profile: pingora (default), caddy, traefik, haproxy, or nginx
        #[arg(long, default_value = "pingora")]
        proxy: String,
    },

    /// Scaffold a project piece (Syathir verb — not `make:`)
    Add {
        /// What to scaffold
        kind: AddKind,
        /// Name, e.g. User or users_controller
        name: String,
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Scaffold a project piece (Laravel-style `make` syntax)
    Make {
        /// What to scaffold (controller, model, migration, job, event, mail, middleware, request, policy, resource, seeder)
        kind: AddKind,
        /// Name, e.g. User or users_controller
        name: String,
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "make:controller")]
    MakeController { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:model")]
    MakeModel { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:migration")]
    MakeMigration { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:job")]
    MakeJob { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:event")]
    MakeEvent { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:listener")]
    MakeListener { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:mail")]
    MakeMail { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:middleware")]
    MakeMiddleware { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:request")]
    MakeRequest { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:policy")]
    MakePolicy { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:resource")]
    MakeResource { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:factory")]
    MakeFactory { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:seeder")]
    MakeSeeder { name: String, #[arg(long, default_value = ".")] path: PathBuf },

    /// Generate a secure 32-byte cryptographic application key and set it in .env
    #[command(name = "key:generate")]
    KeyGenerate {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Drop all tables and re-run all migrations from scratch
    #[command(name = "migrate:fresh")]
    MigrateFresh {
        /// Run database seeders after migrating
        #[arg(long)]
        seed: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Drop all tables, views, and database objects completely
    #[command(name = "db:wipe", alias = "migrate:wipe")]
    DbWipe {
        /// Force wipe in production or without confirmation
        #[arg(long, short)]
        force: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Create a link from public/storage to storage/app/public
    #[command(name = "storage:link")]
    StorageLink {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Flush the application cache
    #[command(name = "cache:clear")]
    CacheClear {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Clear all cached bootstrap and temporary files
    #[command(name = "optimize:clear")]
    OptimizeClear {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Hint: how to run the HTTP server for this app
    Serve {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Generate migrations, models, requests, resources, and Inertia frontend pages from schema.syathir
    #[command(alias = "codegen")]
    Generate {
        /// Path to schema file (default: schema.syathir)
        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,
        /// Project app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Database dialect (sqlite or postgres)
        #[arg(long, default_value = "postgres")]
        dialect: String,
        /// Generate Inertia.js frontend pages (Svelte, Vue, or React) and TypeScript types
        #[arg(long)]
        inertia: bool,
        /// Generate backend only (Headless mode: skips frontend pages & TypeScript types)
        #[arg(long)]
        api: bool,
        /// Generate domain-driven modular layout (src/modules/<domain>/)
        #[arg(long)]
        modular: bool,
        /// Custom stubs directory (default: <project_root>/stubs)
        #[arg(long)]
        stubs: Option<PathBuf>,
    },

    /// Publish customizable stub templates to the local project
    #[command(name = "stub:publish", alias = "stub-publish")]
    StubPublish {
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Force overwrite existing published stubs
        #[arg(long, short)]
        force: bool,
    },

    /// Export OpenAPI v3.1 JSON specification from schema.syathir
    #[command(name = "openapi:export", alias = "openapi-export")]
    OpenApiExport {
        /// Path to schema file (default: schema.syathir)
        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,
        /// Output path for OpenAPI JSON specification (default: openapi.json)
        #[arg(short, long, default_value = "openapi.json")]
        output: PathBuf,
        /// API Title
        #[arg(long, default_value = "Syathir Enterprise Application API")]
        title: String,
        /// API Version
        #[arg(long, default_value = "1.0.0")]
        version: String,
        /// App root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Manage and compile `.syathir` Schema DSL (check, generate)
    Schema {
        #[command(subcommand)]
        action: SchemaCmd,
    },

    /// Run database migrations
    Migrate {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Generate incremental SQL migration by diffing schema against .syathir.lock
    #[command(name = "migrate:diff", alias = "migrate-diff")]
    MigrateDiff {
        /// Optional name for the migration
        #[arg(short, long)]
        name: Option<String>,
        /// Path to schema file (default: schema.syathir)
        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,
        /// Project app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Database dialect (sqlite or postgres)
        #[arg(long, default_value = "postgres")]
        dialect: String,
    },

    /// View migration status (applied vs pending)
    #[command(name = "migration:status", alias = "migration-status", alias = "migrate:status")]
    MigrationStatus {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Roll back the last migration batch
    #[command(name = "rollback", alias = "migrate:rollback")]
    Rollback {
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Number of batches to roll back
        #[arg(long, default_value_t = 1)]
        steps: u32,
    },

    /// Start a queue worker
    Work {
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
        #[arg(short, long, default_value = "1")]
        concurrency: usize,
    },

    /// List permanently failed jobs in the dead-letter queue
    #[command(name = "queue:failed")]
    QueueFailed {
        /// Queue name (default: "default")
        #[arg(long, default_value = "default")]
        queue: String,
        /// Maximum number of failed jobs to display (default: 50)
        #[arg(long, default_value_t = 50)]
        limit: u64,
        /// App root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Retry a permanently failed job from the dead-letter queue
    #[command(name = "queue:retry")]
    QueueRetry {
        /// ID of the failed job to retry, or "all" to retry all failed jobs
        id: String,
        /// Queue name (default: "default")
        #[arg(long, default_value = "default")]
        queue: String,
        /// App root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Flush / clear all permanently failed jobs from the dead-letter queue
    #[command(name = "queue:flush")]
    QueueFlush {
        /// Queue name (default: "default")
        #[arg(long, default_value = "default")]
        queue: String,
        /// App root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Inspect current queue statistics (pending, in-flight, failed)
    #[command(name = "queue:stats", alias = "queue:status")]
    QueueStats {
        /// Queue name (default: "default")
        #[arg(long, default_value = "default")]
        queue: String,
        /// App root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Task scheduler (list / run due jobs)
    Schedule {
        #[command(subcommand)]
        action: ScheduleCmd,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Run database seeders
    #[command(name = "db:seed", alias = "seed")]
    Seed {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Generate ClickHouse DDL (MaterializedPostgreSQL & Federated tables)
    #[command(name = "clickhouse:ddl", alias = "clickhouse")]
    ClickHouse {
        /// Target database name in ClickHouse
        #[arg(long, default_value = "analytics", env = "CLICKHOUSE_DB")]
        database: String,
        /// PostgreSQL host
        #[arg(long, default_value = "127.0.0.1", env = "PGHOST")]
        pg_host: String,
        /// PostgreSQL port
        #[arg(long, default_value_t = 5432, env = "PGPORT")]
        pg_port: u16,
        /// PostgreSQL database name
        #[arg(long, default_value = "syathir", env = "PGDATABASE")]
        pg_db: String,
        /// PostgreSQL username
        #[arg(long, default_value = "postgres", env = "PGUSER")]
        pg_user: String,
        /// PostgreSQL password
        #[arg(long, default_value = "postgres", env = "PGPASSWORD")]
        pg_password: String,
    },

    /// Extract a module into a standalone service scaffold (modular monolith → service)
    Split {
        /// What to split (currently: module)
        kind: SplitKind,
        /// Module name, e.g. payments
        name: String,
        /// App root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Flush all documents from a Scout search index
    #[command(name = "scout:flush")]
    ScoutFlush {
        /// The index name to flush
        index: String,
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Trigger re-indexing of documents into Scout
    #[command(name = "scout:index")]
    ScoutIndex {
        /// The model or index name to index
        index: String,
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Interactive CLI REPL / inspection console (database, routes, schema, health)
    #[command(name = "tinker")]
    Tinker {
        /// Project app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Optional command to execute non-interactively and exit
        #[arg(short, long)]
        execute: Option<String>,
        /// Allow write SQL statements when APP_ENV=production without confirmation
        #[arg(long)]
        allow_write: bool,
    },
}

#[derive(Subcommand)]
enum ScheduleCmd {
    /// List registered schedule entries (demo registry)
    List,
    /// Run due tasks once
    Run {
        /// Run all tasks ignoring cron window
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum SchemaCmd {
    /// Check syntax and semantic validity of schema.syathir
    Check {
        /// Path to schema file (default: schema.syathir)
        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Compile schema.syathir into SQL migrations and Rust artifacts
    Generate {
        /// Path to schema file (default: schema.syathir)
        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,
        /// Project app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Database dialect (sqlite or postgres)
        #[arg(long, default_value = "postgres")]
        dialect: String,
        /// Generate Inertia.js frontend pages (Svelte, Vue, or React) and TypeScript types
        #[arg(long)]
        inertia: bool,
        /// Generate backend only (Headless mode: skips frontend pages & TypeScript types)
        #[arg(long)]
        api: bool,
        /// Generate domain-driven modular layout (src/modules/<domain>/)
        #[arg(long)]
        modular: bool,
        /// Custom stubs directory (default: <project_root>/stubs)
        #[arg(long)]
        stubs: Option<PathBuf>,
    },
    /// Export OpenAPI v3.1 JSON specification from schema.syathir
    #[command(name = "export-openapi", alias = "openapi")]
    ExportOpenApi {
        /// Path to schema file (default: schema.syathir)
        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,
        /// Output path for OpenAPI JSON specification (default: openapi.json)
        #[arg(short, long, default_value = "openapi.json")]
        output: PathBuf,
        /// API Title
        #[arg(long, default_value = "Syathir Enterprise Application API")]
        title: String,
        /// API Version
        #[arg(long, default_value = "1.0.0")]
        version: String,
        /// App root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Generate incremental SQL migration by diffing schema against .syathir.lock
    Diff {
        /// Optional name for the migration
        #[arg(short, long)]
        name: Option<String>,
        /// Path to schema file (default: schema.syathir)
        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,
        /// Project app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Database dialect (sqlite or postgres)
        #[arg(long, default_value = "postgres")]
        dialect: String,
    },
}

#[derive(Clone, ValueEnum)]
enum SplitKind {
    /// Bounded context module → services/<name>
    Module,
}

#[derive(Clone, ValueEnum)]
enum AddKind {
    Controller,
    Model,
    Migration,
    Job,
    Event,
    Listener,
    Mail,
    Middleware,
    /// ergonomic authorized + validated request
    Request,
    /// Resource policy
    Policy,
    /// API Resource transformer
    Resource,
    /// Model factory
    Factory,
    /// Database seeder
    Seeder,
    /// Bounded context module (modular monolith)
    Module,
}

pub fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().collect();
    // If invoked as a cargo subcommand (`cargo syathir ...`),
    // Cargo passes ["cargo-syathir", "syathir", ...]. Strip the redundant "syathir".
    if args.len() > 1 && args[1] == "syathir" {
        args.remove(1);
    }
    let cli = Cli::parse_from(args);
    match cli.command {
        Commands::About => about(),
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
            proxy,
        } => new_app(&name, &path, &frontend, &proxy)?,
        Commands::Add { kind, name, path } => add(kind, &name, &path)?,
        Commands::Make { kind, name, path } => add(kind, &name, &path)?,
        Commands::MakeController { name, path } => add(AddKind::Controller, &name, &path)?,
        Commands::MakeModel { name, path } => add(AddKind::Model, &name, &path)?,
        Commands::MakeMigration { name, path } => add(AddKind::Migration, &name, &path)?,
        Commands::MakeJob { name, path } => add(AddKind::Job, &name, &path)?,
        Commands::MakeEvent { name, path } => add(AddKind::Event, &name, &path)?,
        Commands::MakeListener { name, path } => add(AddKind::Listener, &name, &path)?,
        Commands::MakeMail { name, path } => add(AddKind::Mail, &name, &path)?,
        Commands::MakeMiddleware { name, path } => add(AddKind::Middleware, &name, &path)?,
        Commands::MakeRequest { name, path } => add(AddKind::Request, &name, &path)?,
        Commands::MakePolicy { name, path } => add(AddKind::Policy, &name, &path)?,
        Commands::MakeResource { name, path } => add(AddKind::Resource, &name, &path)?,
        Commands::MakeFactory { name, path } => add(AddKind::Factory, &name, &path)?,
        Commands::MakeSeeder { name, path } => add(AddKind::Seeder, &name, &path)?,
        Commands::KeyGenerate { path } => key_generate_cmd(&path)?,
        Commands::MigrateFresh { seed, path } => pollster_run(migrate_fresh_cmd(path, seed))?,
        Commands::DbWipe { force, path } => pollster_run(db_wipe_cmd(path, force))?,
        Commands::StorageLink { path } => storage_link_cmd(&path)?,
        Commands::CacheClear { path } => cache_clear_cmd(&path)?,
        Commands::OptimizeClear { path } => optimize_clear_cmd(&path)?,
        Commands::Serve { path } => serve_cmd(&path)?,
        Commands::Generate {
            schema,
            path,
            dialect,
            inertia,
            api,
            modular,
            stubs,
        } => generate_cmd(&schema, &path, &dialect, inertia, api, modular, stubs)?,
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
                modular,
                stubs,
            } => generate_cmd(&schema, &path, &dialect, inertia, api, modular, stubs)?,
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
        } => work_cmd(&queue, &path, concurrency)?,
        Commands::QueueFailed { queue, limit, path } => {
            pollster_run(queue_failed_cmd(path, queue, limit))?
        }
        Commands::QueueRetry { id, queue, path } => {
            pollster_run(queue_retry_cmd(path, queue, id))?
        }
        Commands::QueueFlush { queue, path } => {
            pollster_run(queue_flush_cmd(path, queue))?
        }
        Commands::QueueStats { queue, path } => {
            pollster_run(queue_stats_cmd(path, queue))?
        }
        Commands::Schedule { action, path } => schedule_cmd(action, &path)?,
        Commands::Split { kind, name, path } => match kind {
            SplitKind::Module => split_module(&name, &path)?,
        },
        Commands::Seed { path } => seed_cmd(&path)?,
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
        Commands::ScoutFlush { index, path } => pollster_run(scout_flush_cmd(path, index))?,
        Commands::ScoutIndex { index, path } => scout_index_cmd(&path, &index)?,
        Commands::Tinker {
            path,
            execute,
            allow_write,
        } => pollster_run(tinker::run_tinker(&path, execute, allow_write))?,
    }
    Ok(())
}

fn work_cmd(queue: &str, path: &Path, concurrency: usize) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let has_worker_bin =
        root.join("src/bin/worker.rs").exists() || root.join("src/bin/work.rs").exists();
    if has_worker_bin {
        let bin_name = if root.join("src/bin/worker.rs").exists() {
            "worker"
        } else {
            "work"
        };
        let concurrency_str = concurrency.max(1).to_string();
        println!("syathir work — spawning cargo run --bin {bin_name} -- --queue {queue} --concurrency {concurrency_str}");
        let status = std::process::Command::new("cargo")
            .args(["run", "--bin", bin_name, "--", "--queue", queue, "--concurrency", &concurrency_str])
            .current_dir(&root)
            .status()
            .context("spawn worker binary")?;
        if !status.success() {
            bail!("worker exited with status {status}");
        }
        return Ok(());
    }

    println!("syathir work — queue `{queue}`, concurrency {concurrency}");
    println!(
        "No src/bin/worker.rs or src/bin/work.rs found in {}.",
        root.display()
    );
    println!("To process queued jobs with your application's registered jobs, create `src/bin/worker.rs`");
    println!("or start your queue worker from your application entrypoint.");
    println!("Hint: see `syathir::queue::Queue` and `syathir_queue::MemoryQueue`.");
    Ok(())
}

async fn queue_failed_cmd(path: PathBuf, queue: String, limit: u64) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let url = syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = syathir_orm::Db::connect(&url).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let db_queue = syathir_queue::DatabaseQueue::new(db.conn).with_queue(queue.clone());

    let failed = db_queue.failed_jobs(limit).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    if failed.is_empty() {
        println!("No failed jobs found in dead-letter queue '{queue}'.");
        return Ok(());
    }

    println!("\x1b[1;37mFailed Jobs in DLQ (Queue: {queue}, Total: {})\x1b[0m", failed.len());
    println!("{:-<100}", "");
    println!("{:<24} {:<24} {:<10} {:<38}", "ID", "JOB NAME", "ATTEMPTS", "ERROR");
    println!("{:-<100}", "");
    for f in failed {
        let err_preview = if f.error.len() > 36 {
            format!("{}...", &f.error[..33])
        } else {
            f.error.clone()
        };
        println!("{:<24} {:<24} {:<10} {:<38}", f.metadata.job_id, f.job_name, f.attempts, err_preview);
    }
    println!("{:-<100}", "");
    Ok(())
}

async fn queue_retry_cmd(path: PathBuf, queue: String, id: String) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let url = syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = syathir_orm::Db::connect(&url).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let db_queue = syathir_queue::DatabaseQueue::new(db.conn).with_queue(queue.clone());

    if id.eq_ignore_ascii_case("all") {
        let failed = db_queue.failed_jobs(1000).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        if failed.is_empty() {
            println!("No failed jobs found to retry in queue '{queue}'.");
            return Ok(());
        }
        let total = failed.len();
        let mut retried = 0;
        for f in failed {
            if db_queue.retry_failed(&f.metadata.job_id).await.unwrap_or(false) {
                retried += 1;
            }
        }
        println!("\x1b[1;32m✓\x1b[0m Successfully retried {retried}/{total} failed jobs in queue '{queue}'.");
    } else {
        let ok = db_queue.retry_failed(&id).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        if ok {
            println!("\x1b[1;32m✓\x1b[0m Successfully requeued failed job '{id}' for execution.");
        } else {
            println!("\x1b[1;31m✗\x1b[0m Failed job '{id}' was not found in queue '{queue}' dead-letter table.");
        }
    }
    Ok(())
}

async fn queue_flush_cmd(path: PathBuf, queue: String) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let url = syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = syathir_orm::Db::connect(&url).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let db_queue = syathir_queue::DatabaseQueue::new(db.conn).with_queue(queue.clone());

    let removed = db_queue.flush_failed().await.map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("\x1b[1;32m✓\x1b[0m Flushed {removed} failed jobs from dead-letter table in queue '{queue}'.");
    Ok(())
}

async fn queue_stats_cmd(path: PathBuf, queue: String) -> Result<()> {
    use syathir_queue::Queue;
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let url = syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = syathir_orm::Db::connect(&url).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let db_queue = syathir_queue::DatabaseQueue::new(db.conn).with_queue(queue.clone());

    let stats = db_queue.stats().await.map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("\x1b[1;37mQueue Statistics\x1b[0m");
    println!("  Queue:     {queue}");
    println!("  Driver:    database");
    println!("  Pending:   \x1b[1;36m{}\x1b[0m", stats.pending);
    println!("  In-Flight: \x1b[1;33m{}\x1b[0m", stats.in_flight);
    println!("  Failed:    \x1b[1;31m{}\x1b[0m", stats.failed);
    Ok(())
}

fn schedule_cmd(action: ScheduleCmd, path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if root.join("src/bin/schedule.rs").exists() {
        println!("syathir schedule — spawning cargo run --bin schedule");
        let extra_args: &[&str] = match &action {
            ScheduleCmd::List => &["list"],
            ScheduleCmd::Run { force: true } => &["run", "--force"],
            ScheduleCmd::Run { force: false } => &["run"],
        };
        let status = std::process::Command::new("cargo")
            .args(["run", "--bin", "schedule", "--"])
            .args(extra_args)
            .current_dir(&root)
            .status()
            .context("spawn schedule binary")?;
        if !status.success() {
            bail!("schedule exited with status {status}");
        }
        return Ok(());
    }

    println!("syathir schedule — @ {}", root.display());
    println!("No src/bin/schedule.rs found.");
    println!("To execute scheduled tasks with your application's schedule, create `src/bin/schedule.rs`");
    println!("or run `syathir new` to scaffold it automatically.");
    println!("Hint: see `syathir::schedule::Schedule` and `syathir::schedule::Task`.");
    Ok(())
}


/// `scout:flush <index>` — really remove every document from the configured search engine.
async fn scout_flush_cmd(path: PathBuf, index: String) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let driver = std::env::var("SCOUT_DRIVER")
        .unwrap_or_else(|_| "database".to_string())
        .to_ascii_lowercase();

    let scout = match driver.as_str() {
        "meilisearch" => {
            let host = std::env::var("MEILISEARCH_HOST")
                .or_else(|_| std::env::var("MEILISEARCH_URL"))
                .unwrap_or_else(|_| "http://127.0.0.1:7700".to_string());
            let api_key = std::env::var("MEILISEARCH_KEY")
                .or_else(|_| std::env::var("MEILISEARCH_API_KEY"))
                .ok()
                .filter(|s| !s.trim().is_empty());
            syathir_scout::Scout::meilisearch(host, api_key)
        }
        "database" => {
            let url = syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
            let db = syathir_orm::Db::connect(&url)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            syathir_scout::Scout::database(db.conn)
        }
        "memory" => bail!(
            "SCOUT_DRIVER=memory keeps the index inside the running app process; there is nothing to flush from the CLI"
        ),
        other => bail!("unsupported SCOUT_DRIVER '{other}' (expected meilisearch, database or memory)"),
    };

    println!("syathir scout:flush — clearing index '{index}' on driver '{driver}'");
    scout
        .flush_index(&index)
        .await
        .map_err(|e| anyhow::anyhow!("failed to flush index '{index}': {e}"))?;
    println!("✓ Index '{index}' flushed.");
    Ok(())
}

/// `scout:index <index>` — re-indexing needs the app's `Searchable` models, so it is delegated
/// to an app-provided `scout_index` binary instead of pretending to succeed.
fn scout_index_cmd(path: &Path, index: &str) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let bin = ["scout_index", "scout-index"]
        .into_iter()
        .find(|b| root.join(format!("src/bin/{b}.rs")).exists());
    let Some(bin) = bin else {
        bail!(
            "re-indexing '{index}' requires application models. Add `src/bin/scout_index.rs` that calls \
             `scout.index(&models)` (or dispatches `IndexDocumentsJob`), then re-run this command."
        );
    };
    println!("syathir scout:index — spawning cargo run --bin {bin} -- {index}");
    let status = std::process::Command::new("cargo")
        .args(["run", "--bin", bin, "--", index])
        .current_dir(&root)
        .status()
        .context("spawn scout index binary")?;
    if !status.success() {
        bail!("{bin} exited with status {status}");
    }
    Ok(())
}

fn pollster_run<F, T, E>(fut: F) -> Result<T>
where
    F: std::future::Future<Output = std::result::Result<T, E>>,
    E: std::fmt::Display,
{
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("tokio runtime")?
        .block_on(fut)
        .map_err(|e| anyhow::anyhow!("{e}"))
}

fn clickhouse_ddl_cmd(db: &str, host: &str, port: u16, pg_db: &str, user: &str, pass: &str) {
    use syathir_orm::ClickHouseDdl;

    println!("-- ==========================================================================");
    println!("-- ClickHouse Zero-Kafka PostgreSQL Logical Replication & Federated Setup");
    println!("-- ==========================================================================\n");

    println!("-- 1. Real-time PostgreSQL WAL Logical Replication Database Engine");
    println!("-- Replicates operational PostgreSQL tables in real time into ClickHouse:");
    let mat_ddl = ClickHouseDdl::create_materialized_postgres_db(db, host, port, pg_db, user, pass);
    println!("{mat_ddl}\n");

    println!("-- 2. Federated PostgreSQL Engine Table (direct real-time query without sync):");
    let fed_ddl = ClickHouseDdl::create_federated_postgres_table(
        "pg_orders",
        host,
        port,
        pg_db,
        "orders",
        user,
        pass,
    );
    println!("{fed_ddl}\n");

    println!("-- 3. High-Throughput Analytics Table (for async application batch ingestion):");
    let cols = [
        ("id", "UInt64"),
        ("tenant_id", "UInt64"),
        ("location_id", "UInt64"),
        ("event", "String"),
        ("payload", "String"),
    ];
    let mt_ddl = ClickHouseDdl::create_analytics_mergetree_table(
        &format!("{db}.audit_logs"),
        &cols,
        &["tenant_id", "location_id", "id"],
        Some("toYYYYMM(created_at)"),
    );
    println!("{mt_ddl}\n");
}

fn about() {
    println!(
        r#"
  Syathir  v0.1.0
  Precision in motion.

  Opinionated app kit on Axum.
  Start: docs/GUIDE.md

  Essential
    syathir new <app>              app + auth stub
    syathir add module <name>      bounded context
    syathir check                  pre-flight RLS & schema diagnostics
    syathir route:list             list registered routes & scopes
    syathir clickhouse:ddl         zero-Kafka ClickHouse replication DDL
    syathir migrate / rollback     SQL migrations
    syathir serve                  cargo run this app
    syathir seed                   cargo run --bin seed
    syathir about                  this screen

  Also
    syathir add controller|model|migration|job|middleware
    syathir add request|policy|resource|factory|seeder
    syathir split module <name>    extract → services/
    syathir schedule list|run
    syathir work                   queue worker
"#
    );
}
fn new_app(name: &str, parent: &Path, frontend: &str, proxy: &str) -> Result<()> {
    let slug = to_snake(name);
    let root = parent.join(&slug);
    if root.exists() {
        bail!("path already exists: {}", root.display());
    }

    let src = root.join("src");
    fs::create_dir_all(&src).with_context(|| format!("create {}", src.display()))?;

    let syathir_dep = {
        let mut cur = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut found = None;
        for _ in 0..5 {
            let candidate = cur.join("crates/syathir");
            if candidate.join("Cargo.toml").exists() {
                found = Some(candidate);
                break;
            }
            if !cur.pop() {
                break;
            }
        }
        if let Some(path) = found {
            let abs = path.canonicalize().unwrap_or(path);
            let s = abs.to_string_lossy();
            let clean = s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\', "/");
            format!(
                r#"syathir = {{ path = "{clean}" }}
# Opt-in external cloud drivers (S3, SMTP, Redis, Meilisearch, Socialite) when needed:
# syathir = {{ path = "{clean}", features = ["full"] }}"#
            )
        } else {
            r#"syathir = "0.1"
# Opt-in external cloud drivers (S3, SMTP, Redis, Meilisearch, Socialite) when needed:
# syathir = { version = "0.1", features = ["full"] }"#
                .to_string()
        }
    };

    let crate_name = slug.replace('-', "_");
    fs::write(
        root.join("Cargo.toml"),
        format!(
            r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2021"
default-run = "{crate_name}"

[dependencies]
{syathir_dep}
async-trait = "0.1"
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"
tokio = {{ version = "1", features = ["full"] }}
validator = {{ version = "0.19", features = ["derive"] }}

# Keep target/ directory small and link times fast
[profile.dev]
debug = "line-tables-only"

[profile.dev.package."*"]
debug = false

[profile.test]
debug = "line-tables-only"

[profile.test.package."*"]
debug = false

[profile.release]
strip = "symbols"
lto = "thin"
codegen-units = 1
"#
        ),
    )?;

    let env_content = format!(
        r#"# Application & Runtime
APP_NAME={slug}
APP_ENV=local
APP_DEBUG=true
# REQUIRED: Generate with `openssl rand -base64 32` and set before deploying.
APP_KEY=
APP_HOST=127.0.0.1
APP_PORT=8000
LOG_LEVEL=info,syathir=debug

# Security & CORS
# TODO: Replace with your actual frontend origins before deploying to production.
CORS_ALLOWED_ORIGINS=http://localhost:3000,http://localhost:5173
CSRF_COOKIE_NAME=_csrf_token
CSRF_HEADER_NAME=X-CSRF-Token
TRUST_PROXY_HEADERS=false
RATE_LIMIT_MAX=60
RATE_LIMIT_WINDOW_SECS=60

# Database
DATABASE_URL=postgres://postgres:postgres@localhost:5432/{crate_name}
# DATABASE_READ_URL=
DB_MAX_CONNECTIONS=10
DB_MIN_CONNECTIONS=1
DB_CONNECT_TIMEOUT=8
DB_LOGGING=false

# ClickHouse Analytics (optional — only needed if using syathir-orm ClickHouse driver)
# TODO: Replace with your actual ClickHouse URL before enabling.
# CLICKHOUSE_URL=http://localhost:8123
# CLICKHOUSE_DB=default
# CLICKHOUSE_USER=default
# CLICKHOUSE_PASSWORD=

# Authentication & Throttle
AUTH_TOKEN_TTL_SECS=2592000
AUTH_THROTTLE_MAX_ATTEMPTS=5
AUTH_THROTTLE_WINDOW_SECS=60
AUTH_THROTTLE_LOCKOUT_SECS=900

# Queue & Cache
QUEUE_NAME=default
QUEUE_MAX_RETRIES=3
QUEUE_BACKOFF_MS=100
CACHE_DRIVER=memory
CACHE_PREFIX={slug}_cache
# REDIS_URL=redis://127.0.0.1:6379

# Storage
STORAGE_DISK=local
STORAGE_ROOT=storage/app
# AWS_ACCESS_KEY_ID=
# AWS_SECRET_ACCESS_KEY=
# AWS_REGION=us-east-1
# AWS_BUCKET=

# Mail
MAIL_DRIVER=log
# TODO: Set to a real address from your domain before enabling SMTP.
MAIL_FROM_ADDRESS=no-reply@example.localhost
MAIL_FROM_NAME="{slug}"
"#
    );

    fs::write(root.join(".env"), &env_content)?;
    fs::write(root.join(".env.example"), &env_content)?;

    fs::write(
        src.join("config.rs"),
        r#"//! Schema-validated application configuration.
//!
//! Strongly typed, fail-fast at boot, fully extensible with custom app-specific fields.

use serde::{Deserialize, Serialize};
use syathir::prelude::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(flatten)]
    pub app: AppConfig,

    // Define project-specific configuration variables below:
    // pub external_api_key: Option<String>,
}

impl Config {
    pub fn load() -> Result<Self> {
        // Automatically reads and validates standard environment variables (.env)
        let app = AppConfig::from_env()?;

        Ok(Self {
            app,
            // external_api_key: env_or("EXTERNAL_API_KEY", None),
        })
    }
}
"#,
    )?;

    fs::write(
        src.join("main.rs"),
        r#"mod config;
mod modules;

use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    // 1-liner framework boot: auto-wires .env, database, cache, queue, events, views & health checks
    let app = syathir::boot().await?;

    // Mount additional custom routes or bounded contexts:
    // let app = app.module(&modules::orders::OrdersModule);

    app.serve().await
}
"#,
    )?;

    // Views Directory & Welcome Landing Page
    let views_dir = root.join("views");
    fs::create_dir_all(&views_dir)?;
    fs::write(
        views_dir.join("welcome.html"),
        include_str!("../../syathir-view/src/templates/welcome.html"),
    )?;

    // Public Assets Directory (auto-served at /public and root assets fallback)
    let public_dir = root.join("public");
    fs::create_dir_all(public_dir.join("css"))?;
    fs::create_dir_all(public_dir.join("js"))?;
    fs::write(
        public_dir.join("favicon.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" width="32" height="32">
  <defs>
    <linearGradient id="syathir-grad" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#38bdf8" />
      <stop offset="100%" stop-color="#818cf8" />
    </linearGradient>
  </defs>
  <rect width="32" height="32" rx="8" fill="#090d16"/>
  <path d="M8 22L16 6L24 22L16 18L8 22Z" fill="url(#syathir-grad)"/>
  <circle cx="16" cy="14" r="2.5" fill="#ffffff" />
</svg>
"##,
    )?;
    fs::write(
        public_dir.join("robots.txt"),
        "User-agent: *\nAllow: /\n",
    )?;
    fs::write(
        public_dir.join("css/app.css"),
        r#"/* Syathir Framework Global App Styles */
:root {
  --bg: #090d16;
  --card-bg: rgba(17, 24, 39, 0.7);
  --card-border: rgba(255, 255, 255, 0.08);
  --accent-primary: #38bdf8;
  --accent-glow: rgba(56, 189, 248, 0.25);
  --accent-secondary: #818cf8;
  --success: #34d399;
  --warning: #fbbf24;
  --danger: #f87171;
  --text: #f1f5f9;
  --text-muted: #94a3b8;
  --font-sans: 'Plus Jakarta Sans', system-ui, -apple-system, sans-serif;
  --font-mono: 'JetBrains Mono', monospace;
}

body {
  margin: 0;
  padding: 0;
  font-family: var(--font-sans);
  background-color: var(--bg);
  color: var(--text);
  -webkit-font-smoothing: antialiased;
}
"#,
    )?;
    fs::write(
        public_dir.join("js/app.js"),
        "// Syathir Framework Frontend Runtime Helper\nconsole.log(\"[Syathir] Assets loaded.\");\n",
    )?;

    let is_svelte = frontend.eq_ignore_ascii_case("svelte");
    let is_react = frontend.eq_ignore_ascii_case("react");

    if is_svelte {
        fs::write(
            root.join("package.json"),
            format!(
                r#"{{
  "name": "{name}",
  "private": true,
  "type": "module",
  "scripts": {{
    "dev": "vite",
    "build": "vite build"
  }},
  "devDependencies": {{
    "@inertiajs/svelte": "^2.0.0",
    "@sveltejs/vite-plugin-svelte": "^4.0.0",
    "autoprefixer": "^10.4.19",
    "svelte": "^5.0.0",
    "tailwindcss": "^3.4.4",
    "vite": "^5.3.0"
  }}
}}
"#
            ),
        )?;

        fs::write(
            root.join("vite.config.js"),
            r#"import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import path from 'path';

export default defineConfig({
  plugins: [svelte()],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './resources/js'),
    },
  },
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: 'resources/js/app.js',
    },
  },
});
"#,
        )?;

        fs::write(
            root.join("tailwind.config.js"),
            r#"/** @type {import('tailwindcss').Config} */
export default {
  content: [
    './views/**/*.html',
    './resources/**/*.{svelte,js,ts}',
  ],
  theme: {
    extend: {},
  },
  plugins: [],
};
"#,
        )?;
    } else if is_react {
        fs::write(
            root.join("package.json"),
            format!(
                r#"{{
  "name": "{name}",
  "private": true,
  "type": "module",
  "scripts": {{
    "dev": "vite",
    "build": "vite build"
  }},
  "devDependencies": {{
    "@inertiajs/react": "^2.0.0",
    "@types/react": "^18.3.3",
    "@types/react-dom": "^18.3.0",
    "@vitejs/plugin-react": "^4.3.1",
    "autoprefixer": "^10.4.19",
    "react": "^18.3.1",
    "react-dom": "^18.3.1",
    "tailwindcss": "^3.4.4",
    "typescript": "^5.5.0",
    "vite": "^5.3.0"
  }}
}}
"#
            ),
        )?;

        fs::write(
            root.join("vite.config.js"),
            r#"import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import path from 'path';

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './resources/js'),
    },
  },
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: 'resources/js/app.tsx',
    },
  },
});
"#,
        )?;

        fs::write(
            root.join("tailwind.config.js"),
            r#"/** @type {import('tailwindcss').Config} */
export default {
  content: [
    './views/**/*.html',
    './resources/**/*.{js,ts,jsx,tsx}',
  ],
  theme: {
    extend: {},
  },
  plugins: [],
};
"#,
        )?;
    } else {
        fs::write(
            root.join("package.json"),
            format!(
                r#"{{
  "name": "{name}",
  "private": true,
  "type": "module",
  "scripts": {{
    "dev": "vite",
    "build": "vite build"
  }},
  "devDependencies": {{
    "@inertiajs/vue3": "^2.0.0",
    "@vitejs/plugin-vue": "^5.0.0",
    "autoprefixer": "^10.4.19",
    "tailwindcss": "^3.4.4",
    "vite": "^5.3.0",
    "vue": "^3.4.30"
  }}
}}
"#
            ),
        )?;

        fs::write(
            root.join("vite.config.js"),
            r#"import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';
import path from 'path';

export default defineConfig({
  plugins: [vue()],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './resources/js'),
    },
  },
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: 'resources/js/app.js',
    },
  },
});
"#,
        )?;

        fs::write(
            root.join("tailwind.config.js"),
            r#"/** @type {import('tailwindcss').Config} */
export default {
  content: [
    './views/**/*.html',
    './resources/**/*.{vue,js,ts,jsx,tsx}',
  ],
  theme: {
    extend: {},
  },
  plugins: [],
};
"#,
        )?;
    }

    fs::write(
        root.join("postcss.config.js"),
        r#"export default {
  plugins: {
    tailwindcss: {},
    autoprefixer: {},
  },
};
"#,
    )?;

    let res_js = root.join("resources/js");
    let res_pages = res_js.join("Pages");
    let res_css = root.join("resources/css");
    fs::create_dir_all(&res_js)?;
    fs::create_dir_all(&res_pages)?;
    fs::create_dir_all(&res_css)?;

    fs::write(
        res_css.join("app.css"),
        "@tailwind base;\n@tailwind components;\n@tailwind utilities;\n",
    )?;

    if is_svelte {
        fs::write(
            res_js.join("app.js"),
            r#"import { createInertiaApp } from '@inertiajs/svelte';
import { mount } from 'svelte';
import '../css/app.css';

createInertiaApp({
  resolve: name => {
    const pages = import.meta.glob('./Pages/**/*.svelte', { eager: true });
    return pages[`./Pages/${name}.svelte`];
  },
  setup({ el, App, props }) {
    mount(App, { target: el, props });
  },
});
"#,
        )?;

        fs::write(
            res_pages.join("Welcome.svelte"),
            r#"<script>
  let { title = "Syathir Enterprise Monolith", message = "Precision in Motion" } = $props();
  let count = $state(0);
</script>

<svelte:head>
  <title>{title}</title>
</svelte:head>

<div class="min-h-screen bg-slate-950 text-slate-100 flex flex-col items-center justify-center p-6 selection:bg-rose-500 selection:text-white">
  <div class="max-w-2xl w-full bg-slate-900 border border-slate-800 rounded-2xl p-8 shadow-2xl space-y-6">
    <div class="flex items-center space-x-3">
      <div class="h-10 w-10 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-xl text-white shadow-lg shadow-rose-500/20">
        S
      </div>
      <div>
        <h1 class="text-2xl font-bold tracking-tight text-white">{title}</h1>
        <p class="text-xs uppercase tracking-widest text-slate-400 font-semibold">Svelte 5 Runes + Inertia 2.0</p>
      </div>
    </div>

    <p class="text-slate-300 leading-relaxed">
      {message}. High-performance compiled Rust core with zero-cost Svelte client-side reactivity.
    </p>

    <div class="pt-4 border-t border-slate-800 flex items-center justify-between">
      <button
        onclick={() => count++}
        class="px-5 py-2.5 rounded-lg bg-rose-600 hover:bg-rose-500 active:bg-rose-700 text-white font-medium text-sm transition-all duration-150 shadow-lg shadow-rose-600/30"
      >
        Reactive State: Count is {count}
      </button>

      <span class="text-xs text-slate-500 font-mono">
        Zero Virtual DOM Overhead
      </span>
    </div>
  </div>
</div>
"#,
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.svelte"),
            r#"<script>
  let { user = { name: "Developer", email: "admin@example.com" } } = $props();

  async function logout() {
    await fetch('/auth/logout', { method: 'POST' });
    window.location.href = '/login';
  }
</script>

<svelte:head>
  <title>Dashboard — Syathir Application</title>
</svelte:head>

<div class="min-h-screen bg-slate-950 text-slate-100">
  <header class="bg-slate-900 border-b border-slate-800">
    <div class="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
      <div class="flex justify-between h-16">
        <div class="flex items-center space-x-3">
          <div class="h-9 w-9 rounded-lg bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-lg text-white shadow-md shadow-rose-500/20">
            S
          </div>
          <span class="font-bold text-lg text-white">Syathir</span>
          <span class="text-xs px-2 py-0.5 rounded bg-rose-500/10 text-rose-400 border border-rose-500/20 font-mono">
            Svelte 5 Runes
          </span>
        </div>
        <div class="flex items-center space-x-4">
          <div class="text-right hidden sm:block">
            <p class="text-sm font-medium text-slate-200">{user.name}</p>
            <p class="text-xs text-slate-500">{user.email}</p>
          </div>
          <button
            onclick={logout}
            class="px-3 py-1.5 rounded-lg border border-slate-700 bg-slate-800 hover:bg-slate-700 text-xs text-slate-300 font-medium transition-colors"
          >
            Log out
          </button>
        </div>
      </div>
    </div>
  </header>

  <main class="max-w-7xl mx-auto py-8 px-4 sm:px-6 lg:px-8 space-y-6">
    <div class="bg-slate-900 border border-slate-800 rounded-2xl p-6 shadow-xl">
      <h1 class="text-xl font-bold text-white mb-2">Welcome back, {user.name}!</h1>
      <p class="text-sm text-slate-400">
        You are authenticated inside your Syathir full-stack enterprise monolithic application.
      </p>
    </div>

    <div class="grid grid-cols-1 md:grid-cols-3 gap-6">
      <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
        <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">HTTP Engine</p>
        <p class="text-2xl font-bold text-white mt-2">Axum 0.7 + Tokio</p>
        <p class="text-xs text-emerald-400 mt-1">Multi-threaded async runtime</p>
      </div>
      <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
        <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Frontend Engine</p>
        <p class="text-2xl font-bold text-white mt-2">Svelte 5 Runes</p>
        <p class="text-xs text-rose-400 mt-1">Fine-grained reactivity, 0 VDOM</p>
      </div>
      <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
        <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Reverse Proxy & TLS</p>
        <p class="text-2xl font-bold text-white mt-2">Cloudflare Pingora</p>
        <p class="text-xs text-amber-400 mt-1">Shared Webroot ACME zero-downtime</p>
      </div>
    </div>
  </main>
</div>
"#,
        )?;

        fs::write(
            res_auth.join("Login.svelte"),
            r#"<script>
  let { errors = {}, canResetPassword = true, status = null } = $props();

  let email = $state('');
  let password = $state('');
  let remember = $state(false);
  let submitting = $state(false);

  async function submit(e) {
    e.preventDefault();
    submitting = true;
    try {
      const response = await fetch('/auth/login', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ email, password, remember_me: remember }),
      });
      if (response.ok) {
        window.location.href = '/dashboard';
      } else {
        const data = await response.json().catch(() => ({}));
        alert(data.message || 'Login failed.');
      }
    } finally {
      submitting = false;
    }
  }
</script>

<svelte:head>
  <title>Login — Syathir Auth</title>
</svelte:head>

<div class="min-h-screen bg-slate-950 flex flex-col justify-center py-12 sm:px-6 lg:px-8 text-slate-100">
  <div class="sm:mx-auto sm:w-full sm:max-w-md">
    <div class="mx-auto h-12 w-12 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-2xl text-white shadow-xl shadow-rose-500/20">
      S
    </div>
    <h2 class="mt-6 text-center text-3xl font-extrabold text-white tracking-tight">
      Sign in to your account
    </h2>
  </div>

  <div class="mt-8 sm:mx-auto sm:w-full sm:max-w-md">
    <div class="bg-slate-900 py-8 px-4 shadow-2xl sm:rounded-2xl sm:px-10 border border-slate-800">
      {#if status}
        <div class="mb-4 text-sm font-medium text-emerald-400 bg-emerald-950/50 p-3 rounded-lg border border-emerald-800">
          {status}
        </div>
      {/if}

      <form class="space-y-6" onsubmit={submit}>
        <div>
          <label for="email" class="block text-sm font-medium text-slate-300">Email address</label>
          <div class="mt-1">
            <input id="email" type="email" required bind:value={email} class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
          </div>
        </div>

        <div>
          <label for="password" class="block text-sm font-medium text-slate-300">Password</label>
          <div class="mt-1">
            <input id="password" type="password" required bind:value={password} class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
          </div>
        </div>

        <div>
          <button type="submit" disabled={submitting} class="w-full flex justify-center py-2.5 px-4 border border-transparent rounded-lg shadow-sm text-sm font-medium text-white bg-rose-600 hover:bg-rose-500 focus:outline-none focus:ring-2 focus:ring-rose-500 transition-colors disabled:opacity-50">
            {submitting ? 'Signing in...' : 'Sign in'}
          </button>
        </div>
      </form>
    </div>
  </div>
</div>
"#,
        )?;
    } else if is_react {
        let react_app_entry = r#"import React from 'react';
import { createRoot } from 'react-dom/client';
import { createInertiaApp } from '@inertiajs/react';
import '../css/app.css';

createInertiaApp({
  resolve: (name) => {
    const pages = import.meta.glob('./Pages/**/*.tsx', { eager: true });
    return pages[`./Pages/${name}.tsx`];
  },
  setup({ el, App, props }) {
    createRoot(el).render(<App {...props} />);
  },
});
"#;
        fs::write(res_js.join("app.tsx"), react_app_entry)?;
        fs::write(res_js.join("app.js"), react_app_entry)?;

        fs::write(
            res_pages.join("Welcome.tsx"),
            r#"import React, { useState } from 'react';
import { Head } from '@inertiajs/react';

interface WelcomeProps {
  title?: string;
  message?: string;
}

export default function Welcome({
  title = 'Syathir Enterprise Monolith',
  message = 'Precision in Motion',
}: WelcomeProps) {
  const [count, setCount] = useState(0);

  return (
    <>
      <Head title={title} />
      <div className="min-h-screen bg-slate-950 text-slate-100 flex flex-col items-center justify-center p-6">
        <div className="max-w-2xl w-full bg-slate-900 border border-slate-800 rounded-2xl p-8 shadow-2xl space-y-6">
          <h1 className="text-2xl font-bold tracking-tight text-white">{title}</h1>
          <p className="text-slate-300 leading-relaxed">{message}</p>
          <button
            type="button"
            onClick={() => setCount((c) => c + 1)}
            className="px-5 py-2.5 rounded-lg bg-rose-600 hover:bg-rose-500 text-white font-medium text-sm"
          >
            Reactive State: Count is {count}
          </button>
        </div>
      </div>
    </>
  );
}
"#,
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.tsx"),
            r#"import React from 'react';
import { Head } from '@inertiajs/react';

interface DashboardProps {
  user?: { name: string; email: string };
}

export default function Dashboard({
  user = { name: 'Developer', email: 'admin@example.com' },
}: DashboardProps) {
  return (
    <>
      <Head title="Dashboard — Syathir Application" />
      <div className="min-h-screen bg-slate-950 text-slate-100 p-8">
        <h1 className="text-xl font-bold text-white">Welcome back, {user.name}!</h1>
      </div>
    </>
  );
}
"#,
        )?;

        fs::write(
            res_auth.join("Login.tsx"),
            r#"import React, { useState } from 'react';
import { Head } from '@inertiajs/react';

export default function Login() {
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');

  return (
    <>
      <Head title="Login — Syathir Auth" />
      <div className="min-h-screen bg-slate-950 flex flex-col justify-center py-12 sm:px-6 lg:px-8 text-slate-100">
        <form className="max-w-md mx-auto space-y-6 bg-slate-900 p-8 rounded-2xl border border-slate-800">
          <input
            type="email"
            value={email}
            onChange={(e) => setEmail(e.target.value)}
            placeholder="Email address"
          />
          <input
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            placeholder="Password"
          />
          <button type="submit">Sign in</button>
        </form>
      </div>
    </>
  );
}
"#,
        )?;
    } else {
        fs::write(
            res_js.join("app.js"),
            r#"import { createApp, h } from 'vue';
import { createInertiaApp } from '@inertiajs/vue3';
import '../css/app.css';

createInertiaApp({
  resolve: name => {
    const pages = import.meta.glob('./Pages/**/*.vue', { eager: true });
    return pages[`./Pages/${name}.vue`];
  },
  setup({ el, App, props, plugin }) {
    createApp({ render: () => h(App, props) })
      .use(plugin)
      .mount(el);
  },
});
"#,
        )?;

        fs::write(
            res_pages.join("Welcome.vue"),
            r#"<script setup>
import { ref } from 'vue';
import { Head } from '@inertiajs/vue3';

defineProps({
  title: {
    type: String,
    default: 'Syathir Enterprise Monolith',
  },
  message: {
    type: String,
    default: 'Precision in Motion',
  },
});

const count = ref(0);
</script>

<template>
  <Head :title="title" />

  <div class="min-h-screen bg-slate-950 text-slate-100 flex flex-col items-center justify-center p-6 selection:bg-rose-500 selection:text-white">
    <div class="max-w-2xl w-full bg-slate-900 border border-slate-800 rounded-2xl p-8 shadow-2xl space-y-6">
      <div class="flex items-center space-x-3">
        <div class="h-10 w-10 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-xl text-white shadow-lg shadow-rose-500/20">
          S
        </div>
        <div>
          <h1 class="text-2xl font-bold tracking-tight text-white">{{ title }}</h1>
          <p class="text-xs uppercase tracking-widest text-slate-400 font-semibold">Vue 3 SFC + Inertia 2.0</p>
        </div>
      </div>

      <p class="text-slate-300 leading-relaxed">
        {{ message }}. Running on high-performance Tokio + Axum + SeaORM with Inertia 2.0 protocol.
      </p>

      <div class="pt-4 border-t border-slate-800 flex items-center justify-between">
        <button
          @click="count++"
          class="px-5 py-2.5 rounded-lg bg-rose-600 hover:bg-rose-500 active:bg-rose-700 text-white font-medium text-sm transition-all duration-150 shadow-lg shadow-rose-600/30"
        >
          Reactive State: Count is {{ count }}
        </button>

        <span class="text-xs text-slate-500 font-mono">
          Single-File Component
        </span>
      </div>
    </div>
  </div>
</template>
"#,
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.vue"),
            r#"<script setup>
defineProps({
  user: {
    type: Object,
    default: () => ({ name: "Developer", email: "admin@example.com" })
  }
});

async function logout() {
  await fetch('/auth/logout', { method: 'POST' });
  window.location.href = '/login';
}
</script>

<template>
  <div class="min-h-screen bg-slate-950 text-slate-100">
    <header class="bg-slate-900 border-b border-slate-800">
      <div class="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
        <div class="flex justify-between h-16">
          <div class="flex items-center space-x-3">
            <div class="h-9 w-9 rounded-lg bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-lg text-white shadow-md shadow-rose-500/20">
              S
            </div>
            <span class="font-bold text-lg text-white">Syathir</span>
            <span class="text-xs px-2 py-0.5 rounded bg-emerald-500/10 text-emerald-400 border border-emerald-500/20 font-mono">
              Vue 3 SFC
            </span>
          </div>
          <div class="flex items-center space-x-4">
            <div class="text-right hidden sm:block">
              <p class="text-sm font-medium text-slate-200">{{ user.name }}</p>
              <p class="text-xs text-slate-500">{{ user.email }}</p>
            </div>
            <button
              class="px-3 py-1.5 rounded-lg border border-slate-700 bg-slate-800 hover:bg-slate-700 text-xs text-slate-300 font-medium transition-colors"
              @click="logout"
            >
              Log out
            </button>
          </div>
        </div>
      </div>
    </header>

    <main class="max-w-7xl mx-auto py-8 px-4 sm:px-6 lg:px-8 space-y-6">
      <div class="bg-slate-900 border border-slate-800 rounded-2xl p-6 shadow-xl">
        <h1 class="text-xl font-bold text-white mb-2">Welcome back, {{ user.name }}!</h1>
        <p class="text-sm text-slate-400">
          You are authenticated inside your Syathir full-stack enterprise monolithic application.
        </p>
      </div>

      <div class="grid grid-cols-1 md:grid-cols-3 gap-6">
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">HTTP Engine</p>
          <p class="text-2xl font-bold text-white mt-2">Axum 0.7 + Tokio</p>
          <p class="text-xs text-emerald-400 mt-1">Multi-threaded async runtime</p>
        </div>
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Frontend Engine</p>
          <p class="text-2xl font-bold text-white mt-2">Vue 3 SFC</p>
          <p class="text-xs text-emerald-400 mt-1">Composition API + Script Setup</p>
        </div>
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Reverse Proxy & TLS</p>
          <p class="text-2xl font-bold text-white mt-2">Cloudflare Pingora</p>
          <p class="text-xs text-amber-400 mt-1">Shared Webroot ACME zero-downtime</p>
        </div>
      </div>
    </main>
  </div>
</template>
"#,
        )?;

        fs::write(
            res_auth.join("Login.vue"),
            r#"<script setup>
import { ref } from 'vue';

defineProps({
  errors: { type: Object, default: () => ({}) },
  canResetPassword: { type: Boolean, default: true },
  status: { type: String, default: null }
});

const email = ref('');
const password = ref('');
const remember = ref(false);
const submitting = ref(false);

async function submit() {
  submitting.value = true;
  try {
    const response = await fetch('/auth/login', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email: email.value, password: password.value, remember_me: remember.value }),
    });
    if (response.ok) {
      window.location.href = '/dashboard';
    } else {
      const data = await response.json().catch(() => ({}));
      alert(data.message || 'Login failed.');
    }
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <div class="min-h-screen bg-slate-950 flex flex-col justify-center py-12 sm:px-6 lg:px-8 text-slate-100">
    <div class="sm:mx-auto sm:w-full sm:max-w-md">
      <div class="mx-auto h-12 w-12 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-2xl text-white shadow-xl shadow-rose-500/20">
        S
      </div>
      <h2 class="mt-6 text-center text-3xl font-extrabold text-white tracking-tight">
        Sign in to your account
      </h2>
    </div>

    <div class="mt-8 sm:mx-auto sm:w-full sm:max-w-md">
      <div class="bg-slate-900 py-8 px-4 shadow-2xl sm:rounded-2xl sm:px-10 border border-slate-800">
        <div v-if="status" class="mb-4 text-sm font-medium text-emerald-400 bg-emerald-950/50 p-3 rounded-lg border border-emerald-800">
          {{ status }}
        </div>

        <form class="space-y-6" @submit.prevent="submit">
          <div>
            <label for="email" class="block text-sm font-medium text-slate-300">Email address</label>
            <div class="mt-1">
              <input id="email" v-model="email" type="email" required class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
            </div>
          </div>

          <div>
            <label for="password" class="block text-sm font-medium text-slate-300">Password</label>
            <div class="mt-1">
              <input id="password" v-model="password" type="password" required class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
            </div>
          </div>

          <div>
            <button type="submit" :disabled="submitting" class="w-full flex justify-center py-2.5 px-4 border border-transparent rounded-lg shadow-sm text-sm font-medium text-white bg-rose-600 hover:bg-rose-500 focus:outline-none focus:ring-2 focus:ring-rose-500 transition-colors disabled:opacity-50">
              {{ submitting ? 'Signing in...' : 'Sign in' }}
            </button>
          </div>
        </form>
      </div>
    </div>
  </div>
</template>
"#,
        )?;
    }

    let bin = src.join("bin");
    fs::create_dir_all(&bin)?;

    fs::write(
        bin.join("worker.rs"),
        r#"use std::env;
use std::sync::Arc;
use syathir::prelude::*;
use syathir::queue::{MemoryQueue, Worker};

#[tokio::main]
async fn main() -> Result<()> {
    let _ = AppConfig::from_env()?;

    let args: Vec<String> = env::args().collect();
    let concurrency = args
        .windows(2)
        .find(|w| w[0] == "--concurrency" || w[0] == "-c")
        .and_then(|w| w[1].parse::<usize>().ok())
        .unwrap_or(1);

    println!("Starting Syathir Queue Worker daemon (concurrency: {concurrency})...");
    let queue = Arc::new(MemoryQueue::new());
    let worker = Worker::new(queue).with_sleep_interval(std::time::Duration::from_millis(250));

    worker.run_pool(concurrency).await
}
"#,
    )?;

    fs::write(
        bin.join("schedule.rs"),
        r#"use std::env;
use syathir::prelude::*;
use syathir::schedule::{every_minute, job, Schedule, Task};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = env::args().collect();
    let action = args.get(1).map(|s| s.as_str()).unwrap_or("run");

    let schedule = Schedule::new().task(Task::cron(
        "heartbeat",
        every_minute(),
        job(|| async {
            println!("Scheduled heartbeat executed.");
            Ok(())
        }),
    ));

    match action {
        "list" => {
            println!("Registered Scheduled Tasks:");
            for (name, trigger) in schedule.describe() {
                println!("  - {name}: {trigger}");
            }
        }
        "run" => {
            let force = args.iter().any(|a| a == "--force");
            let executed = if force {
                schedule.run_all().await?
            } else {
                schedule.run_due().await?
            };
            if executed.is_empty() {
                println!("No tasks were due.");
            } else {
                for task in executed {
                    println!("Executed: {task}");
                }
            }
        }
        "daemon" | "work" => {
            println!("Starting schedule daemon...");
            schedule.spin_intervals().await?;
        }
        other => {
            eprintln!("Unknown action '{other}'. Use 'list', 'run', or 'daemon'.");
        }
    }
    Ok(())
}
"#,
    )?;

    fs::write(
        bin.join("seed.rs"),
        r#"use syathir::orm::Db;
use syathir::prelude::*;
use syathir::seeder::DatabaseSeeder;

#[tokio::main]
async fn main() -> Result<()> {
    let config = AppConfig::from_env()?;
    if let Some(ref url) = config.database.url {
        let db = Db::connect(url).await?;
        let seeder = DatabaseSeeder::new();
        // Register application seeders:
        // seeder.call::<UsersTableSeeder>();
        seeder.run(&db.conn).await?;
        println!("Database seeding completed successfully.");
    } else {
        println!("No DATABASE_URL configured in environment. Skipping database seeding.");
    }
    Ok(())
}
"#,
    )?;

    fs::create_dir_all(src.join("modules"))?;
    fs::write(
        src.join("modules/mod.rs"),
        "// Bounded contexts — `syathir add module <name>`\n// Cross-module imports: only `crate::modules::<name>::api`.\n",
    )?;


    for dir in [
        "migrations",
        "services",
        "storage/app",
        "database",
        "public",
        "deploy/k8s",
    ] {
        fs::create_dir_all(root.join(dir))?;
        fs::write(root.join(dir).join(".gitkeep"), "")?;
    }

    // Starter schema.syathir showcasing ergonomic DSL features
    fs::write(
        root.join("schema.syathir"),
        r#"// Syathir Schema DSL — Single Source of Truth
// Run `syathir schema generate` or `syathir migrate:diff` to compile.

enum Role {
    Admin,
    User,
    Auditor
}

model User {
    id
    @tenant
    email string @unique @email
    name  string(100)
    role  Role   @default("User")

    @timestamps
    @soft_deletes
}
"#,
    )?;

    // Production Deployment & Anti-Downtime Scaffolding
    fs::write(
        root.join(".dockerignore"),
        r#"target/
**/target/
.git/
.env
*.sqlite
*.sqlite-shm
*.sqlite-wal
"#,
    )?;

    fs::write(
        root.join("Dockerfile"),
        format!(
            r#"# Multi-stage minimal Dockerfile for Syathir (~30MB runtime)
# Stage 1: Build binary
FROM rust:1.85-bookworm AS builder
WORKDIR /app
COPY . .
RUN cargo build --release

# Stage 2: Minimal runtime image
FROM debian:bookworm-slim AS runner
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 wget && rm -rf /var/lib/apt/lists/*
RUN useradd -m -u 1001 -s /bin/sh syathir
WORKDIR /app

COPY --from=builder --chown=syathir:syathir /app/target/release/{crate_name} /app/server
COPY --chown=syathir:syathir .env /app/.env
COPY --chown=syathir:syathir migrations /app/migrations

USER syathir
# APP_PORT defaults to 8000 — override in docker-compose.yml or .env
ARG APP_PORT=8000
ENV APP_PORT=${{APP_PORT}}
EXPOSE ${{APP_PORT}}
HEALTHCHECK --interval=5s --timeout=3s --retries=3 CMD wget -qO- http://127.0.0.1:${{APP_PORT}}/readyz || exit 1

CMD ["/app/server"]
"#
        ),
    )?;

    // Scaffold all proxy configurations under deploy/proxies/
    let proxy_dir = root.join("deploy/proxies");
    fs::create_dir_all(proxy_dir.join("caddy"))?;
    fs::create_dir_all(proxy_dir.join("traefik"))?;
    fs::create_dir_all(proxy_dir.join("haproxy"))?;
    fs::create_dir_all(proxy_dir.join("nginx"))?;
    fs::create_dir_all(proxy_dir.join("pingora/src"))?;

    // Pingora (Cloudflare 100% Rust Proxy Gateway)
    fs::write(
        proxy_dir.join("pingora/Cargo.toml"),
        r#"[package]
name = "syathir-pingora-gateway"
version = "0.1.0"
edition = "2021"

[dependencies]
async-trait = "0.1"
pingora-core = "0.4"
pingora-proxy = "0.4"
pingora-load-balancing = "0.4"
http = "1.0"
log = "0.4"
env_logger = "0.11"
"#,
    )?;

    fs::write(
        proxy_dir.join("pingora/pingora.toml"),
        r#"# Syathir Pingora Declarative Edge Gateway Configuration
# Semudah Caddyfile, Secepat Rust Pingora!

[gateway]
name = "syathir-gateway"
listen = "0.0.0.0:80"

[upstream]
target = "app:8000"
health_check_path = "/readyz"
health_check_interval_secs = 3

[tls]
enabled = false
cert_path = "/etc/pingora/certs/fullchain.pem"
key_path = "/etc/pingora/certs/privkey.pem"
"#,
    )?;

    fs::write(
        proxy_dir.join("pingora/src/main.rs"),
        r#"use async_trait::async_trait;
use pingora_core::server::Server;
use pingora_core::upstreams::peer::HttpPeer;
use pingora_core::Result;
use pingora_load_balancing::{health_check, selection::RoundRobin, LoadBalancer};
use pingora_proxy::{ProxyHttp, Session};
use std::env;
use std::sync::Arc;

pub struct SyathirLoadBalancer {
    pub lb: Arc<LoadBalancer<RoundRobin>>,
    pub upstream_addr: String,
}

#[async_trait]
impl ProxyHttp for SyathirLoadBalancer {
    type CTX = ();
    fn new_ctx(&self) -> Self::CTX {}

    async fn request_filter(&self, session: &mut Session, _ctx: &mut Self::CTX) -> Result<bool> {
        let path = session.req_header().uri.path();
        if let Some(token) = path.strip_prefix("/.well-known/acme-challenge/") {
            // Validate ACME token format to prevent path traversal (must be non-empty base64url characters)
            if !token.is_empty() && token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                let challenge_file = format!("/var/www/acme-challenges/.well-known/acme-challenge/{token}");
                if let Ok(content) = std::fs::read(&challenge_file) {
                    if let Ok(mut header) = pingora_core::http::ResponseHeader::build(200, None) {
                        let _ = header.insert_header("Content-Type", "text/plain");
                        let _ = header.insert_header("Content-Length", content.len().to_string());
                        session.write_response_header(Box::new(header)).await?;
                        session.write_response_body(Some(content.into()), true).await?;
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    async fn upstream_peer(
        &self,
        _session: &mut Session,
        _ctx: &mut Self::CTX,
    ) -> Result<Box<HttpPeer>> {
        let upstream = self
            .lb
            .select(b"", 256)
            .ok_or_else(|| pingora_core::Error::new(pingora_core::ErrorType::HTTPStatus(503)))?;
        Ok(Box::new(HttpPeer::new(upstream, false, String::new())))
    }

    async fn response_filter(
        &self,
        _session: &mut Session,
        upstream_response: &mut pingora_core::http::ResponseHeader,
        _ctx: &mut Self::CTX,
    ) -> Result<()> {
        upstream_response.insert_header("Server", "Syathir-Pingora-Gateway")?;
        Ok(())
    }
}

fn main() {
    env_logger::init();
    let upstream_addr = env::var("PINGORA_UPSTREAM").unwrap_or_else(|_| "app:8000".to_string());
    let listen_addr = env::var("PINGORA_LISTEN").unwrap_or_else(|_| "0.0.0.0:80".to_string());
    let health_path = env::var("PINGORA_HEALTH_PATH").unwrap_or_else(|_| "/readyz".to_string());
    let health_interval_secs: u64 = env::var("PINGORA_HEALTH_INTERVAL")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);

    let mut server = Server::new(None).expect("Failed to initialize Pingora server");
    server.bootstrap();

    let mut upstreams = LoadBalancer::try_from_iter([upstream_addr.as_str()])
        .expect("Failed to initialize upstream cluster");
    let mut hc = health_check::HttpHealthCheck::new("app", false);
    if let Ok(uri) = health_path.parse::<http::Uri>() {
        hc.req.set_uri(uri);
    }
    upstreams.set_health_check(hc);
    upstreams.health_check_frequency = Some(std::time::Duration::from_secs(health_interval_secs));

    let background = health_check::health_check_service(upstreams);
    let lb = background.task();

    let mut proxy_service = pingora_proxy::http_proxy_service(
        &server.configuration,
        SyathirLoadBalancer {
            lb,
            upstream_addr,
        },
    );
    proxy_service.add_tcp(&listen_addr);

    server.add_service(proxy_service);
    server.add_service(background);
    server.run_forever();
}
"#,
    )?;

    fs::write(
        proxy_dir.join("pingora/Dockerfile"),
        r#"FROM rust:1.85-alpine AS builder
RUN apk add --no-cache musl-dev perl make cmake clang llvm-dev gcc g++
WORKDIR /build
COPY Cargo.toml ./
COPY src/ ./src/
RUN cargo build --release

FROM alpine:3.21
RUN apk add --no-cache ca-certificates libgcc
WORKDIR /app
COPY --from=builder /build/target/release/syathir-pingora-gateway /app/gateway
EXPOSE 80 443
CMD ["/app/gateway"]
"#,
    )?;

    let caddyfile_content = r#":80, :443 {
    # Modern Zstandard & Gzip compression
    encode zstd gzip

    # Offload static assets directly from disk
    root * /var/www/public
    file_server

    # Anti-downtime reverse proxy with active health check
    try_files {path} @backend
    @backend {
        reverse_proxy app:8000 {
            # Active probe checking Syathir /readyz
            health_uri /readyz
            health_interval 3s
            health_timeout 2s
            health_status 200
            fail_duration 5s
        }
    }
}
"#;
    fs::write(root.join("Caddyfile"), caddyfile_content)?;
    fs::write(proxy_dir.join("caddy/Caddyfile"), caddyfile_content)?;

    // Traefik configs
    fs::write(
        proxy_dir.join("traefik/traefik.yml"),
        r#"entryPoints:
  web:
    address: ":80"
  websecure:
    address: ":443"

providers:
  docker:
    exposedByDefault: false
    endpoint: "unix:///var/run/docker.sock"
"#,
    )?;

    // HAProxy configs
    fs::write(
        proxy_dir.join("haproxy/haproxy.cfg"),
        r#"global
    log stdout format raw local0
    maxconn 50000

defaults
    log     global
    mode    http
    timeout connect 5s
    timeout client  50s
    timeout server  50s

frontend http_front
    bind *:80
    default_backend syathir_backend

backend syathir_backend
    balance roundrobin
    option httpchk GET /readyz
    http-check expect status 200
    default-server check inter 3s fall 2 rise 2
    server app1 app:8000 check
"#,
    )?;

    // Nginx configs
    fs::write(
        proxy_dir.join("nginx/nginx.conf"),
        r#"events {
    worker_connections 10240;
}

http {
    include       /etc/nginx/mime.types;
    default_type  application/octet-stream;
    sendfile        on;
    gzip            on;

    upstream backend_app {
        server app:8000 max_fails=2 fail_timeout=3s;
    }

    server {
        listen 80;
        server_name localhost;

        location / {
            proxy_pass http://backend_app;
            proxy_http_version 1.1;
            proxy_set_header Upgrade $http_upgrade;
            proxy_set_header Connection "upgrade";
            proxy_set_header Host $host;
            proxy_set_header X-Real-IP $remote_addr;
            proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
            proxy_set_header X-Forwarded-Proto $scheme;
        }

        location /public/ {
            alias /var/www/public/;
            expires 30d;
        }
    }
}
"#,
    )?;

    let compose_traefik = format!(
        r#"# Production Stack — Traefik Zero-Downtime Deployment
services:
  app:
    build:
      context: .
      dockerfile: Dockerfile
    restart: unless-stopped
    environment:
      - APP_ENV=production
      - DATABASE_URL=postgres://syathir:secret@db:5432/{crate_name}
    depends_on:
      db:
        condition: service_healthy
    deploy:
      replicas: 2
      update_config:
        order: start-first
        failure_action: rollback
        delay: 5s
    labels:
      - "traefik.enable=true"
      - "traefik.http.routers.app.rule=PathPrefix(`/`)"
      - "traefik.http.routers.app.entrypoints=web"
      - "traefik.http.services.app.loadbalancer.server.port=8000"
      - "traefik.http.services.app.loadbalancer.healthcheck.path=/readyz"
      - "traefik.http.services.app.loadbalancer.healthcheck.interval=3s"

  traefik:
    image: traefik:v3.1
    restart: unless-stopped
    ports:
      - "80:80"
      - "443:443"
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock:ro
      - ./deploy/proxies/traefik/traefik.yml:/etc/traefik/traefik.yml:ro
    depends_on:
      - app

  db:
    image: postgres:17-alpine
    restart: unless-stopped
    environment:
      POSTGRES_DB: {crate_name}
      POSTGRES_USER: syathir
      POSTGRES_PASSWORD: secret
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U syathir -d {crate_name}"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  pgdata:
"#
    );

    let compose_haproxy = format!(
        r#"# Production Stack — HAProxy High-Performance Deployment
services:
  app:
    build:
      context: .
      dockerfile: Dockerfile
    restart: unless-stopped
    environment:
      - APP_ENV=production
      - DATABASE_URL=postgres://syathir:secret@db:5432/{crate_name}
    depends_on:
      db:
        condition: service_healthy
    deploy:
      replicas: 2

  haproxy:
    image: haproxy:2.9-alpine
    restart: unless-stopped
    ports:
      - "80:80"
    volumes:
      - ./deploy/proxies/haproxy/haproxy.cfg:/usr/local/etc/haproxy/haproxy.cfg:ro
    depends_on:
      - app

  db:
    image: postgres:17-alpine
    restart: unless-stopped
    environment:
      POSTGRES_DB: {crate_name}
      POSTGRES_USER: syathir
      POSTGRES_PASSWORD: secret
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U syathir -d {crate_name}"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  pgdata:
"#
    );

    let compose_nginx = format!(
        r#"# Production Stack — Nginx Battle-Tested Deployment
services:
  app:
    build:
      context: .
      dockerfile: Dockerfile
    restart: unless-stopped
    environment:
      - APP_ENV=production
      - DATABASE_URL=postgres://syathir:secret@db:5432/{crate_name}
    depends_on:
      db:
        condition: service_healthy
    deploy:
      replicas: 2

  nginx:
    image: nginx:alpine
    restart: unless-stopped
    ports:
      - "80:80"
    volumes:
      - ./deploy/proxies/nginx/nginx.conf:/etc/nginx/nginx.conf:ro
      - ./public:/var/www/public:ro
    depends_on:
      - app

  db:
    image: postgres:17-alpine
    restart: unless-stopped
    environment:
      POSTGRES_DB: {crate_name}
      POSTGRES_USER: syathir
      POSTGRES_PASSWORD: secret
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U syathir -d {crate_name}"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  pgdata:
"#
    );

    let compose_caddy = format!(
        r#"# Production Stack — Caddy Zero-Downtime Deployment
services:
  app:
    build:
      context: .
      dockerfile: Dockerfile
    restart: unless-stopped
    environment:
      - APP_ENV=production
      - DATABASE_URL=postgres://syathir:secret@db:5432/{crate_name}
    depends_on:
      db:
        condition: service_healthy
    deploy:
      replicas: 2
      update_config:
        order: start-first
        failure_action: rollback
        delay: 5s

  caddy:
    image: caddy:2-alpine
    restart: unless-stopped
    ports:
      - "80:80"
      - "443:443"
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - ./public:/var/www/public:ro
      - caddy_data:/data
      - caddy_config:/config
    depends_on:
      - app

  db:
    image: postgres:17-alpine
    restart: unless-stopped
    environment:
      POSTGRES_DB: {crate_name}
      POSTGRES_USER: syathir
      POSTGRES_PASSWORD: secret
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U syathir -d {crate_name}"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  pgdata:
  caddy_data:
  caddy_config:
"#
    );

    let compose_pingora = format!(
        r#"# Production Stack — Cloudflare Pingora (100% Rust) Deployment
services:
  app:
    build:
      context: .
      dockerfile: Dockerfile
    restart: unless-stopped
    environment:
      - APP_ENV=production
      - DATABASE_URL=postgres://syathir:secret@db:5432/{crate_name}
    depends_on:
      db:
        condition: service_healthy
    deploy:
      replicas: 2
      update_config:
        order: start-first
        failure_action: rollback
        delay: 5s

  pingora:
    build:
      context: ./deploy/proxies/pingora
      dockerfile: Dockerfile
    restart: unless-stopped
    ports:
      - "80:80"
      - "443:443"
    environment:
      - PINGORA_UPSTREAM=app:8000
      - APP_DOMAIN=${{APP_DOMAIN:-localhost}}
      - PINGORA_HEALTH_PATH=/readyz
    volumes:
      - certs_data:/etc/pingora/certs:ro
      - acme_challenges:/var/www/acme-challenges:ro
    depends_on:
      - app

  # ACME Zero-Touch Webroot Companion: Otomatis meminta & memperbarui sertifikat Let's Encrypt
  acme:
    image: go-acme/lego:v4.19
    restart: unless-stopped
    entrypoint: /bin/sh
    command: >
      -c 'if [ -z "$$APP_DOMAIN" ] || [ "$$APP_DOMAIN" = "localhost" ]; then
            echo "[ACME] Mode lokal/HTTP aktif. Let'\''s Encrypt tidak dijalankan.";
            sleep infinity;
          else
            echo "[ACME] Mengambil sertifikat SSL via webroot untuk $$APP_DOMAIN...";
            lego --email="$$ACME_EMAIL" --domains="$$APP_DOMAIN" --http.webroot="/var/www/acme-challenges" --accept-tos run;
            while true; do
              sleep 86400;
              lego --email="$$ACME_EMAIL" --domains="$$APP_DOMAIN" --http.webroot="/var/www/acme-challenges" --accept-tos renew;
            done
          fi'
    environment:
      - APP_DOMAIN=${{APP_DOMAIN:-localhost}}
      - ACME_EMAIL=${{ACME_EMAIL:-admin@localhost}}
    volumes:
      - certs_data:/.lego/certificates
      - acme_challenges:/var/www/acme-challenges

  db:
    image: postgres:17-alpine
    restart: unless-stopped
    environment:
      POSTGRES_DB: {crate_name}
      POSTGRES_USER: syathir
      POSTGRES_PASSWORD: secret
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U syathir -d {crate_name}"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  pgdata:
  certs_data:
  acme_challenges:
"#
    );

    // Save standalone compose profiles in deploy/proxies/
    fs::write(proxy_dir.join("traefik/docker-compose.traefik.yml"), &compose_traefik)?;
    fs::write(proxy_dir.join("haproxy/docker-compose.haproxy.yml"), &compose_haproxy)?;
    fs::write(proxy_dir.join("nginx/docker-compose.nginx.yml"), &compose_nginx)?;
    fs::write(proxy_dir.join("caddy/docker-compose.caddy.yml"), &compose_caddy)?;
    fs::write(proxy_dir.join("pingora/docker-compose.pingora.yml"), &compose_pingora)?;

    let docker_compose_content = if proxy.eq_ignore_ascii_case("traefik") {
        compose_traefik
    } else if proxy.eq_ignore_ascii_case("haproxy") {
        compose_haproxy
    } else if proxy.eq_ignore_ascii_case("nginx") {
        compose_nginx
    } else if proxy.eq_ignore_ascii_case("pingora") {
        compose_pingora
    } else {
        compose_caddy
    };

    fs::write(root.join("docker-compose.yml"), docker_compose_content)?;

    fs::write(
        root.join("deploy/k8s/app.yaml"),
        format!(
            r#"# Kubernetes Zero-Downtime Rolling Update Architecture
apiVersion: apps/v1
kind: Deployment
metadata:
  name: {slug}-app
  labels:
    app: {slug}
spec:
  replicas: 2
  strategy:
    type: RollingUpdate
    rollingUpdate:
      maxSurge: 1
      maxUnavailable: 0
  selector:
    matchLabels:
      app: {slug}
  template:
    metadata:
      labels:
        app: {slug}
    spec:
      containers:
        - name: app
          image: {crate_name}:latest
          imagePullPolicy: IfNotPresent
          ports:
            - containerPort: 8000
          lifecycle:
            preStop:
              exec:
                command: ["/bin/sh", "-c", "sleep 5"]
          livenessProbe:
            httpGet:
              path: /healthz
              port: 8000
            initialDelaySeconds: 5
            periodSeconds: 10
          readinessProbe:
            httpGet:
              path: /readyz
              port: 8000
            initialDelaySeconds: 2
            periodSeconds: 3
          resources:
            requests:
              cpu: 50m
              memory: 32Mi
            limits:
              cpu: 500m
              memory: 128Mi
---
apiVersion: v1
kind: Service
metadata:
  name: {slug}-service
spec:
  selector:
    app: {slug}
  ports:
    - protocol: TCP
      port: 80
      targetPort: 8000
---
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: {slug}-ingress
spec:
  rules:
    - http:
        paths:
          - path: /
            pathType: Prefix
            backend:
              service:
                name: {slug}-service
                port:
                  number: 80
"#
        ),
    )?;

    println!(
        r#"
  ███████╗██╗   ██╗ █████╗ ████████╗██╗  ██╗██╗██████╗ 
  ██╔════╝╚██╗ ██╔╝██╔══██╗╚══██╔══╝██║  ██║██║██╔══██╗
  ███████╗ ╚████╔╝ ███████║   ██║   ███████║██║██████╔╝
  ╚════██║  ╚██╔╝  ██╔══██║   ██║   ██╔══██║██║██╔══██╗
  ███████║   ██║   ██║  ██║   ██║   ██║  ██║██║██║  ██║
  ╚══════╝   ╚═╝   ╚═╝  ╚═╝   ╚═╝   ╚═╝  ╚═╝╚═╝╚═╝  ╚═╝
  Precision in Motion — Enterprise Modular Monolith
"#
    );
    println!(
        " [✓] Created Syathir application `{}` at {}",
        slug,
        root.display()
    );
    println!(" [✓] Initialized `src/config.rs` with fail-fast typed configuration");
    println!(" [✓] Initialized `schema.syathir` with `@tenant` Fail-Closed RLS & `@timestamps`");
    println!(" [✓] Initialized Cloudflare Pingora Edge Gateway (100% Rust), Dockerfile, docker-compose.yml & Kubernetes manifests");
    println!(" [✓] Scaffolded modular architecture skeleton\n");
    println!("Next steps:");
    println!("  1. cd {}", slug);
    println!("  2. syathir schema generate   # Compile schema into models, DTOs & migrations");
    println!("  3. cargo run                 # Launch HTTP server");
    println!(
        "  4. docker compose up -d      # Launch anti-downtime stack (App + Pingora + PostgreSQL)\n"
    );
    Ok(())
}

fn add(kind: AddKind, name: &str, root: &Path) -> Result<()> {
    match kind {
        AddKind::Controller => add_controller(name, root)?,
        AddKind::Model => add_model(name, root)?,
        AddKind::Migration => add_migration(name, root)?,
        AddKind::Job => add_job(name, root)?,
        AddKind::Event => add_event(name, root)?,
        AddKind::Listener => add_listener(name, root)?,
        AddKind::Mail => add_mail(name, root)?,
        AddKind::Middleware => add_middleware(name, root)?,
        AddKind::Request => add_request(name, root)?,
        AddKind::Policy => add_policy(name, root)?,
        AddKind::Resource => add_resource(name, root)?,
        AddKind::Factory => add_factory(name, root)?,
        AddKind::Seeder => add_seeder(name, root)?,
        AddKind::Module => add_module(name, root)?,
    }
    Ok(())
}

fn resolve_target_dir(name: &str, default_subpath: &str, root: &Path) -> (PathBuf, String) {
    if let Some((module, item_name)) = name.split_once(['/', ':', '\\']) {
        let mod_slug = to_snake(module.trim());
        let item_slug = item_name.trim();
        (root.join("src/modules").join(mod_slug), item_slug.to_string())
    } else {
        (root.join(default_subpath), name.to_string())
    }
}

fn add_controller(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/http/controllers", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} controller

use syathir::prelude::*;

pub async fn index() -> Json<serde_json::Value> {{
    Json(serde_json::json!({{ "controller": "{type_name}", "action": "index" }}))
}}
"#
        ),
    )?;
    println!("Added controller {}", path.display());
    Ok(())
}

fn add_model(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/models", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    let table_name = if file_stem.ends_with('s') {
        file_stem.clone()
    } else {
        format!("{file_stem}s")
    };
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} model (SeaORM ActiveModel)

use syathir::orm::sea_orm::entity::prelude::*;
use serde::{{Deserialize, Serialize}};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq, Serialize, Deserialize)]
#[sea_orm(table_name = "{table_name}")]
pub struct Model {{
    #[sea_orm(primary_key)]
    pub id: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {{}}

impl ActiveModelBehavior for ActiveModel {{}}
"#
        ),
    )?;
    println!("Added model {}", path.display());
    Ok(())
}

fn add_migration(name: &str, root: &Path) -> Result<()> {
    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");
    let slug = to_snake(name);
    let dir = root.join("migrations");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{stamp}_{slug}.sql"));

    let table_name = slug
        .strip_prefix("create_")
        .and_then(|s| s.strip_suffix("_table"))
        .unwrap_or(&slug);

    let template = if slug.starts_with("create_") && slug.ends_with("_table") {
        format!(
            r#"-- migration: {slug}
-- migrate:up
CREATE TABLE IF NOT EXISTS {table_name} (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at TEXT NOT NULL
);

-- migrate:down
DROP TABLE IF EXISTS {table_name};
"#
        )
    } else {
        format!(
            r#"-- migration: {slug}
-- migrate:up
-- Write DDL statements here (e.g. ALTER TABLE ... ADD COLUMN ...)

-- migrate:down
-- Write rollback DDL statements here
"#
        )
    };

    fs::write(&path, template)?;
    println!("Added migration {}", path.display());
    Ok(())
}

fn build_migrator(root: &Path) -> syathir_orm::Migrator {
    let mut migrator = syathir_orm::Migrator::new(root.join("migrations"));
    let modules_dir = root.join("src/modules");
    if modules_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&modules_dir) {
            for entry in entries.flatten() {
                let mod_mig = entry.path().join("migrations");
                if mod_mig.is_dir() {
                    migrator.add_dir(mod_mig);
                }
            }
        }
    }
    migrator
}

async fn migrate_cmd(path: PathBuf) -> Result<()> {
    use syathir_orm::{resolve_database_url, Db};
    let root = path.canonicalize().unwrap_or(path);
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Database: {url}");
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let migrator = build_migrator(&root);
    let ran = migrator.up(&db).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    if ran.is_empty() {
        println!("Nothing to migrate.");
    } else {
        for name in &ran {
            println!("Migrated: {name}");
        }
        println!("Done. {} migration(s).", ran.len());
    }
    Ok(())
}

async fn rollback_cmd(path: PathBuf, steps: u32) -> Result<()> {
    use syathir_orm::{resolve_database_url, Db};
    let root = path.canonicalize().unwrap_or(path);
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Database: {url}");
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let migrator = build_migrator(&root);
    let rolled = migrator
        .down(&db, steps)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if rolled.is_empty() {
        println!("Nothing to roll back.");
    } else {
        for name in &rolled {
            println!("Rolled back: {name}");
        }
        println!("Done. {} migration(s).", rolled.len());
    }
    Ok(())
}

async fn migration_status_cmd(path: PathBuf) -> Result<()> {
    use syathir_orm::{resolve_database_url, Db};
    let root = path.canonicalize().unwrap_or(path);
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let migrator = build_migrator(&root);
    let statuses = migrator
        .status(&db)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if statuses.is_empty() {
        println!("No migrations found.");
        return Ok(());
    }

    println!("{:<45} {:<10} {:<8}", "Migration", "Status", "Batch");
    println!("{:-<45} {:-<10} {:-<8}", "", "", "");
    for s in &statuses {
        let status_str = if s.applied { "APPLIED" } else { "PENDING" };
        let batch_str = s
            .batch
            .map(|b| b.to_string())
            .unwrap_or_else(|| "-".to_string());
        println!("{:<45} {:<10} {:<8}", s.name, status_str, batch_str);
    }
    Ok(())
}

fn schema_check_cmd(schema_path: &Path, project_root: &Path) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let schema_file = if schema_path.exists() {
        schema_path.to_path_buf()
    } else if schema_path.is_relative() {
        root.join(schema_path)
    } else {
        schema_path.to_path_buf()
    };

    println!("Checking schema: {}", schema_file.display());
    let schema = schema::check_schema(&schema_file)?;
    println!("✓ Syntax OK");
    println!("✓ Semantic validation passed");
    println!("Found {} valid model(s):", schema.models.len());
    for m in &schema.models {
        println!("  - Model `{}` ({} fields)", m.name, m.fields.len());
    }
    Ok(())
}

fn generate_cmd(
    schema_path: &Path,
    project_root: &Path,
    dialect: &str,
    inertia: bool,
    api_only: bool,
    modular: bool,
    stubs: Option<PathBuf>,
) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let schema_file = if schema_path.exists() {
        schema_path.to_path_buf()
    } else if schema_path.is_relative() {
        root.join(schema_path)
    } else {
        schema_path.to_path_buf()
    };

    println!(
        "Compiling schema: {} [dialect: {dialect}]",
        schema_file.display()
    );
    let opts = schema::GeneratorOptions {
        dialect: dialect.to_string(),
        inertia: inertia && !api_only,
        factories: true,
        api_only,
        modular,
        stubs_dir: stubs,
    };
    let files = schema::generate_from_schema(&schema_file, &root, &opts)?;
    println!("Generated {} artifact(s):", files.len());
    for f in &files {
        let display = f.strip_prefix(&root).unwrap_or(f);
        println!("  + {}", display.display());
    }
    println!("\nDone! Your models, validation DTOs, resources, factories, and SQL migrations are in sync.");
    if modular {
        println!(
            "  ✓ Domain-driven modular mode: generated bounded contexts in src/modules/<domain>/"
        );
    }
    if opts.inertia {
        println!("  ✓ Generated Inertia frontend pages in resources/js/Pages/ and TypeScript types in resources/js/types/");
    } else if api_only {
        println!("  ✓ Headless API mode: generated backend models, migrations, DTOs, resources, and controllers.");
    }
    Ok(())
}

fn stub_publish_cmd(project_root: &Path, force: bool) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let target_stubs_dir = root.join("stubs");
    let mgr = schema::stubs::StubManager::new(&root, None);
    let published = mgr.publish_to(&target_stubs_dir, force)?;
    if published.is_empty() {
        println!(
            "No stubs were published (stubs already exist in {}). Use --force to overwrite.",
            target_stubs_dir.display()
        );
    } else {
        println!(
            "Published {} stub template(s) to {}:",
            published.len(),
            target_stubs_dir.display()
        );
        for p in &published {
            let rel = p.strip_prefix(&root).unwrap_or(p);
            println!("  + {}", rel.display());
        }
        println!("\nYou can now customize these templates for your UI library (Tailwind, Shadcn-Vue, PrimeVue, etc.)!");
    }
    Ok(())
}

fn openapi_export_cmd(
    schema_path: &Path,
    output_path: &Path,
    title: &str,
    version: &str,
    project_root: &Path,
) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let schema_file = if schema_path.exists() {
        schema_path.to_path_buf()
    } else if schema_path.is_relative() {
        root.join(schema_path)
    } else {
        schema_path.to_path_buf()
    };

    let target_out = if output_path.is_relative() {
        root.join(output_path)
    } else {
        output_path.to_path_buf()
    };

    println!(
        "Exporting OpenAPI 3.1 specification for {}",
        schema_file.display()
    );
    let spec = schema::export_openapi_spec(&schema_file, title, version)?;
    let json_pretty = serde_json::to_string_pretty(&spec)?;
    fs::write(&target_out, json_pretty)?;

    let display = target_out.strip_prefix(&root).unwrap_or(&target_out);
    println!(
        "✓ Successfully exported OpenAPI 3.1 specification to {}",
        display.display()
    );
    Ok(())
}

fn migrate_diff_cmd(
    name: Option<&str>,
    schema_path: &Path,
    project_root: &Path,
    dialect: &str,
) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let schema_file = if schema_path.exists() {
        schema_path.to_path_buf()
    } else if schema_path.is_relative() {
        root.join(schema_path)
    } else {
        schema_path.to_path_buf()
    };

    println!(
        "Diffing schema: {} against .syathir.lock [dialect: {dialect}]",
        schema_file.display()
    );
    let (mig_path, diff) = schema::generate_migration_diff(&schema_file, &root, name, dialect)?;

    println!("✓ Computed schema delta:");
    if !diff.created_models.is_empty() {
        println!("  + Created {} model(s):", diff.created_models.len());
        for m in &diff.created_models {
            println!("    - `{}`", m.name);
        }
    }
    if !diff.dropped_models.is_empty() {
        println!("  - Dropped {} model(s):", diff.dropped_models.len());
        for m in &diff.dropped_models {
            println!("    - `{}`", m.name);
        }
    }
    if !diff.altered_models.is_empty() {
        println!("  ~ Altered {} model(s):", diff.altered_models.len());
        for m in &diff.altered_models {
            println!(
                "    - `{}` (added {} cols, dropped {} cols, altered {} cols, added {} idx, dropped {} idx)",
                m.model_name,
                m.added_fields.len(),
                m.dropped_fields.len(),
                m.altered_fields.len(),
                m.added_indexes.len(),
                m.dropped_indexes.len()
            );
        }
    }

    let display = mig_path.strip_prefix(&root).unwrap_or(&mig_path);
    println!("\nGenerated migration: {}", display.display());
    println!("Updated lockfile: .syathir.lock");
    Ok(())
}

fn add_job(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/jobs", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"use async_trait::async_trait;
use syathir::core::Result;
use syathir::queue::Job;

pub struct {type_name};

#[async_trait]
impl Job for {type_name} {{
    async fn handle(&self) -> Result<()> {{
        tracing::info!("{type_name} handled");
        Ok(())
    }}
}}
"#
        ),
    )?;
    println!("Added job {}", path.display());
    Ok(())
}

fn add_event(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/events", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    let event_topic = file_stem.replace('_', ".");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} domain event

use serde::{{Deserialize, Serialize}};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct {type_name} {{
    pub id: String,
}}

impl syathir::event::Event for {type_name} {{
    fn event_name() -> &'static str {{
        "{event_topic}"
    }}
}}
"#
        ),
    )?;
    println!("Added event {}", path.display());
    Ok(())
}

fn add_listener(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/listeners", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} event listener

use async_trait::async_trait;
use syathir::prelude::*;

pub struct {type_name};

#[async_trait]
impl<E: syathir::event::Event> syathir::event::Listener<E> for {type_name} {{
    async fn handle(&self, _event: &E) -> Result<()> {{
        tracing::info!("Handled event in {{}}", stringify!({type_name}));
        Ok(())
    }}
}}
"#
        ),
    )?;
    println!("Added listener {}", path.display());
    Ok(())
}

fn add_mail(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/mail", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} mailable

use async_trait::async_trait;
use syathir::mail::{{Mailable, Message}};
use syathir::prelude::*;

pub struct {type_name} {{
    pub to: String,
    pub subject: String,
}}

impl {type_name} {{
    pub fn new(to: impl Into<String>, subject: impl Into<String>) -> Self {{
        Self {{
            to: to.into(),
            subject: subject.into(),
        }}
    }}
}}

#[async_trait]
impl Mailable for {type_name} {{
    async fn envelope(&self) -> Result<Message> {{
        Ok(Message::to(&self.to)
            .subject(&self.subject)
            .html(format!("<h1>Hello</h1><p>Mailable message from {{}}.</p>", stringify!({type_name}))))
    }}
}}
"#
        ),
    )?;
    println!("Added mail {}", path.display());
    Ok(())
}

fn add_middleware(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/http/middleware", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"use syathir::http::extract::Request;
use syathir::http::middleware::Next;
use syathir::http::response::Response;

pub async fn {file_stem}(req: Request, next: Next) -> Response {{
    // {type_name}
    next.run(req).await
}}
"#
        ),
    )?;
    println!("Added middleware {}", path.display());
    Ok(())
}

fn add_request(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/http/requests", root);
    let type_name = to_pascal(&clean_name);
    let type_name = if type_name.ends_with("Request") {
        type_name
    } else {
        format!("{type_name}Request")
    };
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"use async_trait::async_trait;
use serde::Deserialize;
use syathir::prelude::*;

#[derive(Debug, Deserialize, Validate)]
pub struct {type_name} {{
    #[validate(length(min = 1))]
    pub name: String,
}}

#[async_trait]
impl FormRequest for {type_name} {{
    async fn authorize(&self) -> bool {{
        true
    }}
}}
"#
        ),
    )?;
    println!("Added request {}", path.display());
    Ok(())
}

fn add_policy(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/policies", root);
    let type_name = to_pascal(&clean_name);
    let type_name = if type_name.ends_with("Policy") {
        type_name
    } else {
        format!("{type_name}Policy")
    };
    let resource = type_name.trim_end_matches("Policy").to_string();
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! Authorization policy for `{resource}` resources.

use syathir::auth::User;

pub struct {type_name};

impl {type_name} {{
    pub fn view_any(user: Option<&User>) -> bool {{
        user.is_some()
    }}

    pub fn create(user: Option<&User>) -> bool {{
        user.is_some()
    }}

    pub fn update(user: Option<&User>) -> bool {{
        user.map(|u| u.role == "admin").unwrap_or(false)
    }}

    pub fn delete(user: Option<&User>) -> bool {{
        user.map(|u| u.role == "admin").unwrap_or(false)
    }}
}}
"#
        ),
    )?;
    println!("Added policy {}", path.display());
    Ok(())
}

fn add_resource(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/http/resources", root);
    let type_name = to_pascal(&clean_name);
    let type_name = if type_name.ends_with("Resource") {
        type_name
    } else {
        format!("{type_name}Resource")
    };
    let model = type_name.trim_end_matches("Resource").to_string();
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"use syathir::prelude::*;
use syathir::resource::ResourceObject;
// use crate::models::{model};

pub struct {type_name};

impl Resource for {type_name} {{
    type Model = (); // replace with {model}

    fn to_object(_model: &Self::Model) -> ResourceObject {{
        ResourceObject::new()
            .put("id", 0)
            // .when(cond, "extra", value)
    }}
}}
"#
        ),
    )?;
    println!("Added resource {}", path.display());
    Ok(())
}

fn add_factory(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/factories", root);
    let type_name = to_pascal(&clean_name);
    let type_name = if type_name.ends_with("Factory") {
        type_name
    } else {
        format!("{type_name}Factory")
    };
    let model_name = type_name.trim_end_matches("Factory").to_string();
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }

    let schema_file = root.join("schema.syathir");
    let content = if schema_file.exists() {
        if let Ok(schema) = schema::check_schema(&schema_file) {
            if let Some(m) = schema
                .models
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(&model_name))
            {
                schema::codegen::factory::generate_factory_rs(m, &schema.enums)
            } else {
                schema_fallback_factory(&type_name)
            }
        } else {
            schema_fallback_factory(&type_name)
        }
    } else {
        schema_fallback_factory(&type_name)
    };

    fs::write(&path, content)?;
    println!("Added factory {}", path.display());
    Ok(())
}

fn schema_fallback_factory(type_name: &str) -> String {
    format!(
        r#"//! `{type_name}` generated by Syathir.

use std::collections::HashMap;
use serde_json::{{json, Value}};

#[derive(Debug, Clone)]
pub struct {type_name} {{
    pub attributes: HashMap<String, Value>,
}}

impl Default for {type_name} {{
    fn default() -> Self {{
        Self::new()
    }}
}}

impl {type_name} {{
    pub fn new() -> Self {{
        let mut attributes = HashMap::new();
        attributes.insert("id".to_string(), json!(1));
        Self {{ attributes }}
    }}

    pub fn set(mut self, key: &str, value: impl Into<Value>) -> Self {{
        self.attributes.insert(key.to_string(), value.into());
        self
    }}

    pub fn make(&self) -> Value {{
        Value::Object(self.attributes.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
    }}
}}
"#
    )
}

fn add_seeder(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/database/seeders", root);
    let type_name = to_pascal(&clean_name);
    let type_name = if type_name.ends_with("Seeder") {
        type_name
    } else {
        format!("{type_name}Seeder")
    };
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"use async_trait::async_trait;
use syathir::orm::sea_orm::DatabaseConnection;
use syathir::prelude::*;
use syathir::seeder::Seeder;

#[derive(Default)]
pub struct {type_name};

#[async_trait]
impl Seeder for {type_name} {{
    fn seeder_name(&self) -> &'static str {{
        "{type_name}"
    }}

    async fn run(&self, _db: &DatabaseConnection) -> Result<()> {{
        // Insert seed records using active models or factories here
        Ok(())
    }}
}}
"#
        ),
    )?;
    println!("Added seeder {}", path.display());
    Ok(())
}

fn add_module(name: &str, root: &Path) -> Result<()> {
    let slug = to_snake(name);
    let type_name = format!("{}Module", to_pascal(&slug));
    let mod_dir = root.join("src/modules").join(&slug);
    if mod_dir.exists() {
        bail!("already exists: {}", mod_dir.display());
    }
    fs::create_dir_all(&mod_dir)?;

    fs::write(
        mod_dir.join("mod.rs"),
        format!(
            r#"//! `{slug}` bounded context — modular monolith boundary.
//!
//! Other modules may only import `crate::modules::{slug}::api`.
//! Internals stay `pub(crate)` so nothing "nyelonong" across domains.
//! Later: `syathir split module {slug}` → standalone service.

mod domain;
mod routes;

/// Public in-process API (the only cross-module surface).
pub mod api;

use syathir::prelude::*;

pub struct {type_name};

impl Module for {type_name} {{
    fn name(&self) -> &'static str {{
        "{slug}"
    }}

    fn prefix(&self) -> &'static str {{
        "/{slug}"
    }}

    fn routes(&self) -> Router {{
        routes::router()
    }}

    // fn register(&self, app: &mut App) {{ /* provide services */ }}
    // fn boot(&self, app: &App) {{ /* after routes mounted */ }}
}}
"#
        ),
    )?;

    fs::write(
        mod_dir.join("api.rs"),
        format!(
            r#"//! Public API of `{slug}`.
//!
//! Keep this thin — when you split to a microservice, these signatures become
//! the HTTP/gRPC contract (or a client facade with the same names).

use super::domain;
use syathir::core::Result;

/// Example in-process call other modules may use.
pub async fn ping() -> Result<&'static str> {{
    Ok(domain::ping_message())
}}
"#
        ),
    )?;

    fs::write(
        mod_dir.join("domain.rs"),
        format!(
            r#"//! `{slug}` domain — `pub(crate)` only. Do not import from other modules.

pub(crate) fn ping_message() -> &'static str {{
    "{slug} ok"
}}
"#
        ),
    )?;

    fs::write(
        mod_dir.join("routes.rs"),
        format!(
            r#"//! HTTP routes owned by `{slug}`.

use syathir::prelude::*;

pub(crate) fn router() -> Router {{
    Router::new().route("/", get(index))
}}

async fn index() -> Json<serde_json::Value> {{
    Json(serde_json::json!({{
        "module": "{slug}",
        "message": "mounted in modular monolith"
    }}))
}}
"#
        ),
    )?;

    let modules_mod = root.join("src/modules/mod.rs");
    if !modules_mod.exists() {
        fs::create_dir_all(root.join("src/modules"))?;
        fs::write(
            &modules_mod,
            "// Bounded contexts — cross-module imports only via `::api`.\n",
        )?;
    }
    let mut mods = fs::read_to_string(&modules_mod)?;
    let decl = format!("pub mod {slug};");
    if !mods.contains(&decl) {
        if !mods.ends_with('\n') {
            mods.push('\n');
        }
        mods.push_str(&format!("{decl}\n"));
        fs::write(&modules_mod, mods)?;
    }

    let wired = wire_module_into_main(root, &slug, &type_name)?;
    println!("Added module {}", mod_dir.display());
    if wired {
        println!("  Wired into src/main.rs (.module(&{type_name}))");
    } else {
        println!("  Mount manually: .module(&modules::{slug}::{type_name})");
    }
    println!("  Import: use crate::modules::{slug}::api;");
    println!("  Split:  syathir split module {slug}");
    Ok(())
}

/// Insert `.module(&modules::{slug}::{Type})` before `.with_auth` / `.serve` when possible.
fn wire_module_into_main(root: &Path, slug: &str, type_name: &str) -> Result<bool> {
    let main_path = root.join("src/main.rs");
    if !main_path.exists() {
        return Ok(false);
    }
    let mut src = fs::read_to_string(&main_path)?;
    let mount = format!(".module(&modules::{slug}::{type_name})");
    if src.contains(&mount) {
        return Ok(true);
    }

    // Prefer uncommenting scaffold before inserting a new line.
    let commented = format!("// .module(&modules::{slug}::{type_name})");
    let generic_comment = "// .module(&modules::orders::OrdersModule)";
    let live = format!(".module(&modules::{slug}::{type_name})");
    if src.contains(&commented) {
        src = src.replace(&commented, &live);
        fs::write(&main_path, src)?;
        return Ok(true);
    }
    if src.contains(generic_comment) {
        src = src.replace(generic_comment, &live);
        fs::write(&main_path, src)?;
        return Ok(true);
    }

    let insert = format!("        .module(&modules::{slug}::{type_name})\n");
    if let Some(pos) = src.find(".with_auth(") {
        src.insert_str(pos, &insert);
        fs::write(&main_path, src)?;
        return Ok(true);
    }
    if let Some(pos) = src.find(".serve()") {
        src.insert_str(pos, &insert);
        fs::write(&main_path, src)?;
        return Ok(true);
    }

    Ok(false)
}

fn split_module(name: &str, root: &Path) -> Result<()> {
    let slug = to_snake(name);
    let type_name = format!("{}Module", to_pascal(&slug));
    let mod_src = root.join("src/modules").join(&slug);
    if !mod_src.exists() {
        bail!(
            "module not found: {} — run `syathir add module {slug}` first",
            mod_src.display()
        );
    }

    let svc = root.join("services").join(&slug);
    if svc.exists() {
        bail!("already exists: {}", svc.display());
    }
    fs::create_dir_all(svc.join("src"))?;

    let crate_name = format!("{slug}_service");
    fs::write(
        svc.join("Cargo.toml"),
        format!(
            r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2021"
publish = false

# Standalone binary for the `{slug}` module.
# Point syathir path at your workspace / published crate as needed.
[dependencies]
syathir = {{ path = "../../crates/syathir" }}
async-trait = "0.1"
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"
tokio = {{ version = "1", features = ["full"] }}
"#
        ),
    )?;

    fs::write(
        svc.join("src/main.rs"),
        format!(
            r#"//! `{slug}` as a standalone service (extracted from the modular monolith).
//!
//! Next steps:
//! 1. Copy or path-share `src/modules/{slug}` into this crate (or a shared lib).
//! 2. Replace in-process `api::*` calls in the monolith with an HTTP/gRPC client
//!    that keeps the same function names (facade).
//! 3. Deploy this binary on its own port/host.
//!
//! See docs/MODULAR_MONOLITH.md

use syathir::prelude::*;

// Once module sources are copied, declare the module: mod {slug};

#[tokio::main]
async fn main() -> Result<()> {{
    std::env::set_var("APP_NAME", "{slug}-service");
    // std::env::set_var("APP_PORT", "8100");

    App::new()
        .route("/health", get(|| async {{ Json(serde_json::json!({{ "service": "{slug}", "ok": true }})) }}))
        // .module(&{type_name})
        .serve()
        .await
}}
"#
        ),
    )?;

    fs::write(
        svc.join("SPLIT.md"),
        format!(
            r#"# Split: `{slug}`

Extracted from the Syathir modular monolith.

## Cut-over

1. Copy `src/modules/{slug}/` into this service (or publish a shared crate).
2. Uncomment `.module(&{type_name})` in `src/main.rs`.
3. In the monolith, keep `modules::{slug}::api` but implement it as an HTTP/gRPC
   client with the **same** function signatures (facade) so callers barely change.
4. Run on its own port (`APP_PORT=8100`).
5. Add auth / mTLS between monolith and this service when you go beyond localhost.

Other modules stay in the monolith — only `{slug}` moves.
"#
        ),
    )?;

    println!("Scaffolded service {}", svc.display());
    println!("  Read {}", svc.join("SPLIT.md").display());
    println!("  Remaining modules stay in the monolith.");
    Ok(())
}

fn serve_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !root.join("Cargo.toml").exists() {
        bail!("no Cargo.toml in {}", root.display());
    }
    let _ = dotenvy::from_path(root.join(".env"));
    println!("syathir serve — cargo run @ {}", root.display());
    let status = std::process::Command::new("cargo")
        .arg("run")
        .current_dir(&root)
        .status()
        .context("spawn cargo run")?;
    if !status.success() {
        bail!("cargo run failed with {status}");
    }
    Ok(())
}

fn seed_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !root.join("Cargo.toml").exists() {
        bail!("no Cargo.toml in {}", root.display());
    }
    // Prefer `cargo run --bin seed` when the app defines it.
    let has_seed_bin = root.join("src/bin/seed.rs").exists();
    println!("syathir seed — @ {}", root.display());
    let mut cmd = std::process::Command::new("cargo");
    cmd.current_dir(&root);
    if has_seed_bin {
        cmd.args(["run", "--bin", "seed"]);
    } else {
        println!("No src/bin/seed.rs — run your Seeder from main or add that bin.");
        println!("Hint: define src/bin/seed.rs to run seeder via 'syathir db seed' or 'cargo run --bin seed'");
        return Ok(());
    }
    let status = cmd.status().context("spawn cargo run --bin seed")?;
    if !status.success() {
        bail!("seed failed with {status}");
    }
    Ok(())
}

fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(ALPHABET[((triple >> 18) & 0x3F) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn key_generate_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let env_path = root.join(".env");
    if !env_path.exists() {
        bail!(".env file not found in {}", root.display());
    }

    let mut raw_bytes = [0u8; 32];
    raw_bytes[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    raw_bytes[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    let encoded = base64_encode(&raw_bytes);
    let key_val = format!("base64:{encoded}");

    let content = fs::read_to_string(&env_path)?;
    let mut replaced = false;
    let new_lines: Vec<String> = content
        .lines()
        .map(|line| {
            if line.starts_with("APP_KEY=") {
                replaced = true;
                format!("APP_KEY={key_val}")
            } else {
                line.to_string()
            }
        })
        .collect();

    let new_content = if replaced {
        new_lines.join("\n") + "\n"
    } else {
        format!("{content}\nAPP_KEY={key_val}\n")
    };

    fs::write(&env_path, new_content)?;
    println!("Application key [{key_val}] set successfully.");
    Ok(())
}

async fn db_wipe_cmd(path: PathBuf, _force: bool) -> Result<()> {
    use syathir_orm::{ConnectionTrait, DatabaseBackend, Db, Statement, resolve_database_url};

    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Database: {url}");
    let db = Db::connect(&url).await.map_err(|e| anyhow::anyhow!("{e}"))?;

    let backend = db.conn.get_database_backend();
    match backend {
        DatabaseBackend::Sqlite => {
            let rows = db
                .conn
                .query_all(Statement::from_string(
                    backend,
                    "SELECT name, type FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%';",
                ))
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;

            let _ = db.conn.execute_unprepared("PRAGMA foreign_keys = OFF;").await;
            for row in rows {
                let name: String = row.try_get("", "name").map_err(|e| anyhow::anyhow!("{e}"))?;
                let kind: String = row.try_get("", "type").map_err(|e| anyhow::anyhow!("{e}"))?;
                if kind == "view" {
                    db.conn
                        .execute_unprepared(&format!("DROP VIEW IF EXISTS \"{name}\";"))
                        .await
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                } else {
                    db.conn
                        .execute_unprepared(&format!("DROP TABLE IF EXISTS \"{name}\";"))
                        .await
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                }
                println!("Dropped {kind}: {name}");
            }
            let _ = db.conn.execute_unprepared("PRAGMA foreign_keys = ON;").await;
        }
        DatabaseBackend::Postgres => {
            db.conn
                .execute_unprepared("DROP SCHEMA public CASCADE; CREATE SCHEMA public;")
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("Dropped and recreated PostgreSQL public schema.");
        }
        DatabaseBackend::MySql => {
            let _ = db.conn.execute_unprepared("SET FOREIGN_KEY_CHECKS = 0;").await;
            let rows = db
                .conn
                .query_all(Statement::from_string(
                    backend,
                    "SELECT table_name FROM information_schema.tables WHERE table_schema = DATABASE();",
                ))
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;

            for row in rows {
                let name: String = row.try_get("", "table_name").map_err(|e| anyhow::anyhow!("{e}"))?;
                db.conn
                    .execute_unprepared(&format!("DROP TABLE IF EXISTS `{name}`;"))
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                println!("Dropped table: {name}");
            }
            let _ = db.conn.execute_unprepared("SET FOREIGN_KEY_CHECKS = 1;").await;
        }
    }

    println!("Database wiped successfully.");
    Ok(())
}

async fn migrate_fresh_cmd(path: PathBuf, seed: bool) -> Result<()> {
    use syathir_orm::{resolve_database_url, Db};
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Database: {url}");
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let migrator = build_migrator(&root);
    let rolled_back = migrator
        .down(&db, 999)
        .await
        .map_err(|e| anyhow::anyhow!("failed to roll back existing migrations: {e}"))?;
    println!(
        "Rolled back {} existing migration(s) successfully.",
        rolled_back.len()
    );

    let ran = migrator.up(&db).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    for name in &ran {
        println!("Migrated: {name}");
    }
    println!("Done. {} migration(s) applied fresh.", ran.len());

    if seed {
        println!("Running database seeders...");
        seed_cmd(&root)?;
    }
    Ok(())
}

fn storage_link_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let target = root.join("storage/app/public");
    let link = root.join("public/storage");

    fs::create_dir_all(&target)?;
    fs::create_dir_all(root.join("public"))?;

    if link.exists() {
        println!("The [public/storage] link already exists.");
        return Ok(());
    }

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target, &link)?;
    }
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_dir(&target, &link).is_err() {
            let status = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J", &link.to_string_lossy(), &target.to_string_lossy()])
                .status();
            let success = status.map(|s| s.success()).unwrap_or(false);
            if !success {
                fs::create_dir_all(&link)?;
            }
        }
    }
    println!("The [public/storage] link has been connected to [storage/app/public].");
    Ok(())
}

fn cache_clear_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let _ = dotenvy::from_path(root.join(".env"));
    let cache_dir = root.join("storage/framework/cache");
    if cache_dir.exists() {
        fs::remove_dir_all(&cache_dir)
            .with_context(|| format!("failed to remove {}", cache_dir.display()))?;
        fs::create_dir_all(&cache_dir)
            .with_context(|| format!("failed to recreate {}", cache_dir.display()))?;
        println!("Cleared filesystem cache directory ({}).", cache_dir.display());
    } else {
        println!("No filesystem cache directory at {}.", cache_dir.display());
    }
    let driver = std::env::var("CACHE_DRIVER").unwrap_or_else(|_| "memory".to_string());
    if driver.eq_ignore_ascii_case("redis") {
        println!(
            "Note: CACHE_DRIVER=redis — in-Redis keys are not flushed by this CLI command; \
             call `cache.flush().await` in your application or `redis-cli FLUSHDB`."
        );
    } else if driver.eq_ignore_ascii_case("memory") {
        println!("Note: in-memory cache lives inside the running server process; restart the server to clear it.");
    }
    Ok(())
}

fn optimize_clear_cmd(path: &Path) -> Result<()> {
    cache_clear_cmd(path)?;
    println!("Caches, routes, and views cleared successfully.");
    Ok(())
}

fn to_snake(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch == '-' || ch == ' ' {
            out.push('_');
            continue;
        }
        if ch.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out.trim_matches('_').to_ascii_lowercase()
}

fn to_pascal(s: &str) -> String {
    s.split(|c: char| c == '_' || c == '-' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_app_creates_all_bins() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("syathir_test_{nanos}"));
        let res = new_app("sample-app", &temp_dir, "svelte", "pingora");

        assert!(res.is_ok(), "new_app failed: {:?}", res.err());

        let app_dir = temp_dir.join("sample_app");
        assert!(app_dir.join("Cargo.toml").exists());
        assert!(app_dir.join("src/main.rs").exists());
        assert!(app_dir.join("src/config.rs").exists());
        assert!(app_dir.join("src/bin/worker.rs").exists());
        assert!(app_dir.join("src/bin/schedule.rs").exists());
        assert!(app_dir.join("src/bin/seed.rs").exists());
        assert!(app_dir.join("package.json").exists());
        assert!(app_dir.join("vite.config.js").exists());
        assert!(app_dir.join("tailwind.config.js").exists());
        assert!(app_dir.join("postcss.config.js").exists());
        assert!(app_dir.join("resources/js/app.js").exists());
        assert!(app_dir.join("resources/js/Pages/Welcome.svelte").exists());
        assert!(app_dir.join("resources/js/Pages/Dashboard.svelte").exists());
        assert!(app_dir.join("resources/js/Pages/Auth/Login.svelte").exists());
        assert!(app_dir.join("resources/css/app.css").exists());
        assert!(app_dir.join("deploy/proxies/traefik/docker-compose.traefik.yml").exists());
        assert!(app_dir.join("deploy/proxies/haproxy/docker-compose.haproxy.yml").exists());
        assert!(app_dir.join("deploy/proxies/nginx/docker-compose.nginx.yml").exists());
        assert!(app_dir.join("deploy/proxies/pingora/docker-compose.pingora.yml").exists());
        assert!(app_dir.join("deploy/proxies/pingora/pingora.toml").exists());
        assert!(app_dir.join("deploy/proxies/pingora/src/main.rs").exists());

        // Also test Vue scaffolding
        let vue_res = new_app("vue-app", &temp_dir, "vue", "caddy");
        assert!(vue_res.is_ok(), "new_app vue failed: {:?}", vue_res.err());
        let vue_dir = temp_dir.join("vue_app");
        assert!(vue_dir.join("resources/js/Pages/Welcome.vue").exists());
        assert!(vue_dir.join("resources/js/Pages/Dashboard.vue").exists());
        assert!(vue_dir.join("resources/js/Pages/Auth/Login.vue").exists());

        // Also test React scaffolding
        let react_res = new_app("react-app", &temp_dir, "react", "pingora");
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

        // Test key:generate produces 44-char standard Base64 (32 bytes)
        key_generate_cmd(&react_dir).unwrap();
        let env_after = fs::read_to_string(react_dir.join(".env")).unwrap();
        let key_line = env_after
            .lines()
            .find(|l| l.starts_with("APP_KEY=base64:"))
            .expect("APP_KEY should have base64: prefix");
        let b64_part = key_line.trim_start_matches("APP_KEY=base64:");
        assert_eq!(b64_part.len(), 44);
        assert!(b64_part.ends_with('='));

        // Test module-scoped add commands (Module/ItemName)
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

        let cli = Cli::try_parse_from(["syathir", "queue:stats", "--queue", "emails"]).unwrap();
        match cli.command {
            Commands::QueueStats { queue, .. } => assert_eq!(queue, "emails"),
            _ => panic!("Expected QueueStats command"),
        }

        let cli = Cli::try_parse_from(["syathir", "queue:failed", "--limit", "25"]).unwrap();
        match cli.command {
            Commands::QueueFailed { limit, queue, .. } => {
                assert_eq!(limit, 25);
                assert_eq!(queue, "default");
            }
            _ => panic!("Expected QueueFailed command"),
        }

        let cli = Cli::try_parse_from(["syathir", "queue:retry", "job-999"]).unwrap();
        match cli.command {
            Commands::QueueRetry { id, queue, .. } => {
                assert_eq!(id, "job-999");
                assert_eq!(queue, "default");
            }
            _ => panic!("Expected QueueRetry command"),
        }

        let cli = Cli::try_parse_from(["syathir", "queue:retry", "all", "--queue", "orders"]).unwrap();
        match cli.command {
            Commands::QueueRetry { id, queue, .. } => {
                assert_eq!(id, "all");
                assert_eq!(queue, "orders");
            }
            _ => panic!("Expected QueueRetry command"),
        }

        let cli = Cli::try_parse_from(["syathir", "queue:flush", "--queue", "notifications"]).unwrap();
        match cli.command {
            Commands::QueueFlush { queue, .. } => assert_eq!(queue, "notifications"),
            _ => panic!("Expected QueueFlush command"),
        }

        let cli = Cli::try_parse_from(["syathir", "db:wipe", "--force"]).unwrap();
        match cli.command {
            Commands::DbWipe { force, .. } => assert!(force),
            _ => panic!("Expected DbWipe command"),
        }
    }
}

