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

mod backup;
mod check;
mod deploy;
mod docker;
mod docs_server;
mod env_crypto;
mod lsp;
mod routes;
mod schema;
mod repl;
mod wizard;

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

    /// Start Language Server Protocol (LSP) stdio daemon for .syathir editor integration
    Lsp,

    /// Start local documentation server for offline browsing
    #[command(name = "docs", alias = "docs:serve")]
    Docs {
        /// Port to bind the documentation server (default: 3333)
        #[arg(short, long, default_value_t = 3333)]
        port: u16,
        /// Host address to bind (default: 127.0.0.1)
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Project app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Scaffold production Dockerfile (cargo-chef multi-stage), compose.yml, and .dockerignore
    #[command(name = "docker", alias = "docker:init", visible_alias = "kiri:init")]
    Docker {
        /// Application name (defaults to current directory name)
        #[arg(long)]
        name: Option<String>,
        /// Target project root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Overwrite existing files
        #[arg(long, short)]
        force: bool,
    },

    /// Manage containers via Kiri (`libracoder/kiri` Rust container runtime, with Docker/Podman fallback)
    #[command(name = "kiri", visible_alias = "container")]
    Kiri {
        #[command(subcommand)]
        action: Option<KiriAction>,
        /// Target project root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Scaffold Linux systemd service unit files for web and background worker
    #[command(name = "deploy:systemd", alias = "systemd")]
    DeploySystemd {
        /// Application name (defaults to current directory name)
        #[arg(long)]
        name: Option<String>,
        /// Linux service user (default: www-data)
        #[arg(long, default_value = "www-data")]
        user: String,
        /// Target project root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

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
        /// Application crate / folder name (omit to launch interactive wizard)
        name: Option<String>,
        /// Parent directory (default: current dir)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Frontend framework: svelte (default), vue, react, or api (lean REST API without frontend)
        #[arg(long, default_value = "svelte")]
        frontend: String,
        /// Scaffold a lean JSON REST API without Vite/Inertia/View frontend files
        #[arg(long)]
        api: bool,
        /// Reverse proxy profile: pingora (default), caddy, traefik, haproxy, or nginx
        #[arg(long, default_value = "pingora")]
        proxy: String,
        /// Launch interactive CLI setup wizard
        #[arg(short, long)]
        interactive: bool,
    },

    /// Scaffold a project piece (`syathir add <kind> <name>` / `syathir gen <kind> <name>`)
    #[command(visible_alias = "gen")]
    Add {
        /// What to scaffold
        kind: AddKind,
        /// Name, e.g. User or users_controller
        name: String,
        /// Target module under src/modules/<module>/ (modular monolith)
        #[arg(long, short = 'm')]
        module: Option<String>,
        /// SQL dialect for migrations (postgres | sqlite). Auto-detected from .env if omitted.
        #[arg(long)]
        dialect: Option<String>,
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Scaffold a project piece (`make:<kind>` syntax)
    Make {
        /// What to scaffold (controller, model, migration, job, event, mail, middleware, request, policy, resource, seeder)
        kind: AddKind,
        /// Name, e.g. User or users_controller
        name: String,
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Legacy `make:<kind>` scaffolding commands (prefer `syathir gen <kind> <name>`)
    #[command(flatten)]
    MakeLegacy(Box<MakeLegacyCommands>),

    /// Generate a secure 32-byte cryptographic application key and set it in .env
    #[command(name = "key:generate")]
    KeyGenerate {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Encrypt an environment file using AES-256-GCM
    #[command(name = "env:encrypt")]
    EnvEncrypt {
        /// Cryptographic encryption key (uses APP_KEY or auto-generates if not specified)
        #[arg(long)]
        key: Option<String>,
        /// Input environment file (default: .env)
        #[arg(long, default_value = ".env")]
        env_file: PathBuf,
        /// Output encrypted file (default: .env.encrypted)
        #[arg(long, default_value = ".env.encrypted")]
        output: PathBuf,
        /// Project root directory (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Decrypt an encrypted environment file using AES-256-GCM
    #[command(name = "env:decrypt")]
    EnvDecrypt {
        /// Cryptographic encryption key (uses APP_KEY env variable if not specified)
        #[arg(long)]
        key: Option<String>,
        /// Input encrypted environment file (default: .env.encrypted)
        #[arg(long, default_value = ".env.encrypted")]
        env_file: PathBuf,
        /// Output decrypted file (default: .env)
        #[arg(long, default_value = ".env")]
        output: PathBuf,
        /// Overwrite existing destination file without asking
        #[arg(long, short)]
        force: bool,
        /// Project root directory (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Put the application into maintenance mode (HTTP 503)
    Down {
        /// Secret bypass token (bypasses 503 when visited at /<secret> or via X-Syathir-Bypass header)
        #[arg(long)]
        secret: Option<String>,
        /// Retry-After duration in seconds sent to clients (default: 60)
        #[arg(long, default_value_t = 60)]
        retry: u64,
        /// Custom maintenance message displayed to visitors
        #[arg(long)]
        message: Option<String>,
        /// Project root directory (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Bring the application out of maintenance mode
    Up {
        /// Project root directory (default: .)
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

    /// Watch `src/` and `Cargo.toml`, auto-rebuilding backend + Vite frontend + optional queue worker
    #[command(alias = "watch")]
    Dev {
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Extra arguments passed to the app binary (default: serve)
        #[arg(long, default_value = "serve")]
        args: String,
        /// Also spawn the background queue worker (`cargo run -- work`) alongside the server
        #[arg(long, default_value_t = false)]
        with_worker: bool,
        /// Disable automatic Vite frontend (`npm run dev`) startup
        #[arg(long, default_value_t = false)]
        no_frontend: bool,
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
        /// Generate domain-driven modular layout (src/modules/<domain>/, default)
        #[arg(long)]
        modular: bool,
        /// Generate legacy flat MVC layout (src/models/, src/http/, src/resources/) instead of modular
        #[arg(long)]
        flat: bool,
        /// Generate Flutter / Dart models, services, and screens
        #[arg(long)]
        flutter: bool,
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
        #[arg(long, default_value = "Syathir Application API")]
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
        /// Queue name to consume from (default: "default")
        #[arg(long, default_value = "default")]
        queue: String,
        /// Application root directory (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Number of concurrent worker tasks in the pool
        #[arg(short, long, default_value_t = 1)]
        concurrency: usize,
        /// Exit gracefully after processing N jobs
        #[arg(long)]
        max_jobs: Option<usize>,
        /// Exit gracefully after running for N seconds
        #[arg(long)]
        max_time: Option<u64>,
        /// Exit gracefully if RSS memory exceeds N megabytes
        #[arg(long)]
        memory: Option<usize>,
        /// Per-job execution timeout in seconds
        #[arg(long)]
        timeout: Option<u64>,
        /// Graceful shutdown drain timeout for in-flight jobs in seconds
        #[arg(long)]
        drain_timeout: Option<u64>,
        /// Idle poll interval in milliseconds when queue is empty
        #[arg(long)]
        sleep: Option<u64>,
    },

    /// Legacy `queue:<action>` commands (prefer `syathir queue <action>`)
    #[command(flatten)]
    QueueLegacy(Box<QueueLegacyCommands>),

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

    /// Load static database fixtures from JSON and CSV files (e.g. database/fixtures)
    #[command(name = "db:fixtures", alias = "fixtures")]
    DbFixtures {
        /// Fixtures directory relative to project root (default: database/fixtures)
        #[arg(long, default_value = "database/fixtures")]
        dir: PathBuf,
        /// Project app root (default: .)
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

    /// Flush all documents from a Search search index
    #[command(name = "search:flush")]
    SearchFlush {
        /// The index name to flush
        index: String,
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Trigger re-indexing of documents into Search
    #[command(name = "search:index")]
    SearchIndex {
        /// The model or index name to index
        index: String,
        /// Target app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Interactive CLI REPL / inspection console (database, routes, schema, health)
    #[command(name = "repl")]
    Repl {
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

    /// Database operations (`syathir db migrate | fresh | rollback | status | diff | seed | fixtures | wipe`)
    Db {
        #[command(subcommand)]
        action: Box<DbCmd>,
    },

    /// Queue operations (`syathir queue work | stats | failed | retry | flush | restart | pause | resume | monitor | prune`)
    Queue {
        #[command(subcommand)]
        action: Box<QueueCmd>,
    },

    /// Environment & secret key operations (`syathir env key | encrypt | decrypt`)
    Env {
        #[command(subcommand)]
        action: Box<EnvCmd>,
    },

    /// Cache & bootstrap cleanup (`syathir cache clear | clear-all`)
    Cache {
        #[command(subcommand)]
        action: Box<CacheCmd>,
    },

    /// Storage operations (`syathir storage link`)
    Storage {
        #[command(subcommand)]
        action: Box<StorageCmd>,
    },

    /// Search index operations (`syathir search index | flush`)
    Search {
        #[command(subcommand)]
        action: Box<SearchCmd>,
    },

    /// Zero-downtime VPS deployment (`syathir deploy init | run | rollback`)
    Deploy {
        #[command(subcommand)]
        action: Box<DeployCmd>,
    },

    /// Encrypted database backup & restore with retention (`syathir backup run | restore`)
    Backup {
        #[command(subcommand)]
        action: Box<BackupCmd>,
    },
}

#[derive(Subcommand, Debug)]
enum BackupCmd {
    /// Dump database, encrypt with AES-256-GCM, and prune old backups
    Run {
        /// Output directory for encrypted backups (default: storage/backups)
        #[arg(long, default_value = "storage/backups")]
        output_dir: PathBuf,
        /// Number of newest encrypted backups to retain (default: 7)
        #[arg(long, default_value_t = 7)]
        keep: usize,
        /// Encryption secret key (defaults to APP_KEY from env or .env)
        #[arg(long)]
        key: Option<String>,
        /// Database URL override (defaults to DATABASE_URL from env or .env)
        #[arg(long)]
        database_url: Option<String>,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Decrypt a `.enc` backup file back to a SQL or SQLite file
    Restore {
        /// Path to the encrypted `.enc` backup file
        file: PathBuf,
        /// Output destination path for the decrypted file
        #[arg(short, long)]
        output: PathBuf,
        /// Decryption secret key (defaults to APP_KEY from env or .env)
        #[arg(long)]
        key: Option<String>,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
enum DeployCmd {
    /// Generate starter `deploy.toml` configuration
    Init {
        /// Application name (defaults to current directory name)
        #[arg(long)]
        name: Option<String>,
        /// Overwrite existing deploy.toml
        #[arg(long, short)]
        force: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Build, upload, atomically swap binary, and verify `/readyz` (auto-rollback on failure)
    Run {
        /// Path to deploy.toml (default: deploy.toml)
        #[arg(long, default_value = "deploy.toml")]
        config: PathBuf,
        /// Skip local `cargo build --release`
        #[arg(long)]
        skip_build: bool,
        /// Print deployment plan without executing build or SSH commands
        #[arg(long)]
        dry_run: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Roll back remote VPS binary to `<binary>.prev`
    Rollback {
        /// Path to deploy.toml (default: deploy.toml)
        #[arg(long, default_value = "deploy.toml")]
        config: PathBuf,
        /// Print rollback command without executing SSH
        #[arg(long)]
        dry_run: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
#[allow(clippy::enum_variant_names)]
enum MakeLegacyCommands {
    #[command(name = "make:controller")]
    MakeController {
        name: String,
        #[arg(long, short = 'm')]
        module: Option<String>,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "make:model")]
    MakeModel {
        name: String,
        #[arg(long, short = 'm')]
        module: Option<String>,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "make:migration")]
    MakeMigration {
        name: String,
        #[arg(long, short = 'm')]
        module: Option<String>,
        #[arg(long)]
        dialect: Option<String>,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "make:job")]
    MakeJob { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:event")]
    MakeEvent { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:listener")]
    MakeListener { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:mail")]
    MakeMail { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:notification")]
    MakeNotification { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:middleware")]
    MakeMiddleware { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:request")]
    MakeRequest {
        name: String,
        #[arg(long, short = 'm')]
        module: Option<String>,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "make:policy")]
    MakePolicy { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:resource")]
    MakeResource {
        name: String,
        #[arg(long, short = 'm')]
        module: Option<String>,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "make:factory")]
    MakeFactory { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:seeder")]
    MakeSeeder { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:command")]
    MakeCommand { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:contract")]
    MakeContract { name: String, #[arg(long, default_value = ".")] path: PathBuf },
    #[command(name = "make:channel")]
    MakeChannel { name: String, #[arg(long, default_value = ".")] path: PathBuf },
}

#[derive(Subcommand, Debug)]
#[allow(clippy::enum_variant_names)]
enum QueueLegacyCommands {
    #[command(name = "queue:failed")]
    QueueFailed {
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value_t = 50)]
        limit: u64,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "queue:retry")]
    QueueRetry {
        id: String,
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "queue:flush")]
    QueueFlush {
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "queue:stats", alias = "queue:status")]
    QueueStats {
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "queue:restart")]
    QueueRestart {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "queue:pause")]
    QueuePause {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "queue:resume")]
    QueueResume {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "queue:monitor")]
    QueueMonitor {
        #[arg(long, default_values_t = vec!["default".to_string()])]
        queues: Vec<String>,
        #[arg(long, default_value_t = 100)]
        max: u64,
        #[arg(long, default_value_t = 50)]
        max_failed: u64,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(name = "queue:prune")]
    QueuePrune {
        #[arg(long, default_value_t = 7)]
        days: u64,
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
enum DbCmd {
    /// Run pending database migrations
    Migrate {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Drop all tables and re-run all migrations from scratch
    Fresh {
        /// Run database seeders after migrating
        #[arg(long)]
        seed: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Roll back the last migration batch
    Rollback {
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Number of batches to roll back
        #[arg(long, default_value_t = 1)]
        steps: u32,
    },
    /// View migration status (applied vs pending)
    Status {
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
    /// Run database seeders
    Seed {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Load static database fixtures from JSON and CSV files
    Fixtures {
        /// Fixtures directory relative to project root (default: database/fixtures)
        #[arg(long, default_value = "database/fixtures")]
        dir: PathBuf,
        /// Project app root (default: .)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Drop all tables, views, and database objects completely
    Wipe {
        /// Force wipe in production or without confirmation
        #[arg(long, short)]
        force: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
enum QueueCmd {
    /// Start a queue worker
    Work {
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
        #[arg(short, long, default_value_t = 1)]
        concurrency: usize,
        #[arg(long)]
        max_jobs: Option<usize>,
        #[arg(long)]
        max_time: Option<u64>,
        #[arg(long)]
        memory: Option<usize>,
        #[arg(long)]
        timeout: Option<u64>,
        #[arg(long)]
        drain_timeout: Option<u64>,
        #[arg(long)]
        sleep: Option<u64>,
    },
    /// Inspect current queue statistics (pending, in-flight, failed)
    #[command(alias = "status")]
    Stats {
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// List permanently failed jobs in the dead-letter queue
    Failed {
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value_t = 50)]
        limit: u64,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Retry a permanently failed job (or "all")
    Retry {
        id: String,
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Flush / clear all permanently failed jobs
    Flush {
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Gracefully restart all queue workers after their current job
    Restart {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Pause all queue workers
    Pause {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Resume all paused queue workers
    Resume {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Monitor queue backlogs against alert thresholds
    Monitor {
        #[arg(long, default_values_t = vec!["default".to_string()])]
        queues: Vec<String>,
        #[arg(long, default_value_t = 100)]
        max: u64,
        #[arg(long, default_value_t = 50)]
        max_failed: u64,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Prune old failed jobs and completed batches
    Prune {
        #[arg(long, default_value_t = 7)]
        days: u64,
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
enum EnvCmd {
    /// Generate a secure 32-byte APP_KEY and write it to .env
    #[command(alias = "keygen")]
    Key {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Encrypt an environment file using AES-256-GCM
    Encrypt {
        #[arg(long)]
        key: Option<String>,
        #[arg(long, default_value = ".env")]
        env_file: PathBuf,
        #[arg(long, default_value = ".env.encrypted")]
        output: PathBuf,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Decrypt an encrypted environment file using AES-256-GCM
    Decrypt {
        #[arg(long)]
        key: Option<String>,
        #[arg(long, default_value = ".env.encrypted")]
        env_file: PathBuf,
        #[arg(long, default_value = ".env")]
        output: PathBuf,
        #[arg(long, short)]
        force: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
enum CacheCmd {
    /// Flush the application cache
    Clear {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Clear all cached bootstrap and temporary files
    #[command(name = "clear-all", alias = "optimize-clear")]
    ClearAll {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
enum StorageCmd {
    /// Create a link from public/storage to storage/app/public
    Link {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
enum SearchCmd {
    /// Trigger re-indexing of documents into Search
    Index {
        index: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Flush all documents from a Search index
    Flush {
        index: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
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
        /// Generate domain-driven modular layout (src/modules/<domain>/, default)
        #[arg(long)]
        modular: bool,
        /// Generate legacy flat MVC layout (src/models/, src/http/, src/resources/) instead of modular
        #[arg(long)]
        flat: bool,
        /// Generate Flutter / Dart models, services, and screens
        #[arg(long)]
        flutter: bool,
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
        #[arg(long, default_value = "Syathir Application API")]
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
    Notification,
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
    /// CLI Console Command
    Command,
    /// Cross-module Decoupled Contract
    Contract,
    /// Custom Notification Channel
    Channel,
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
enum KiriAction {
    /// Scaffold Kiri & OCI compatible Dockerfile, compose.yml (*.kiri.local), and .dockerignore
    Init {
        /// Application name (defaults to current directory name)
        #[arg(long)]
        name: Option<String>,
        /// Overwrite existing files
        #[arg(long, short)]
        force: bool,
    },
    /// Start services using Kiri Compose (`kiri compose up -d`)
    Up {
        /// Run in foreground instead of detached mode
        #[arg(long)]
        foreground: bool,
        /// Rebuild images before starting
        #[arg(long)]
        build: bool,
        /// Optional compose file path
        #[arg(short, long)]
        file: Option<String>,
    },
    /// Stop and remove Compose services (`kiri compose down`)
    Down {
        /// Also remove named volumes
        #[arg(short, long)]
        volumes: bool,
        /// Optional compose file path
        #[arg(short, long)]
        file: Option<String>,
    },
    /// Stream container logs (`kiri compose logs`)
    Logs {
        /// Follow log output
        #[arg(short, long)]
        follow: bool,
        /// Optional compose file path
        #[arg(short, long)]
        file: Option<String>,
    },
    /// Inspect Kiri daemon socket (`/run/kiri/docker.sock`) and running containers
    Status,
    /// Expose local application port over Kiri's public HTTPS tunnel (`kiri share <port>`)
    Share {
        /// Local HTTP port to share (default: 8000)
        #[arg(default_value_t = 8000)]
        port: u16,
        /// Optional custom subdomain name
        #[arg(long)]
        name: Option<String>,
    },
    /// Manage Kiri's integrated single-node Kubernetes cluster (`start`, `stop`, `status`, `delete`)
    K8s {
        /// Cluster action: start, stop, status, or delete
        #[arg(default_value = "status")]
        cmd: String,
    },
}

pub fn run() -> Result<()> {
    let mut args: Vec<String> = std::env::args().collect();
    // If invoked as a cargo subcommand (`cargo syathir ...`),
    // Cargo passes ["cargo-syathir", "syathir", ...]. Strip the redundant "syathir".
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
        Commands::Docker { name, path, force } => {
            let app_name = name.unwrap_or_else(|| {
                path.canonicalize()
                    .ok()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
                    .unwrap_or_else(|| "app".to_string())
            });
            docker::init_docker(&path, &app_name, force)?;
        }
        Commands::Kiri { action, path } => match action.unwrap_or(KiriAction::Status) {
            KiriAction::Init { name, force } => {
                let app_name = name.unwrap_or_else(|| {
                    path.canonicalize()
                        .ok()
                        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
                        .unwrap_or_else(|| "app".to_string())
                });
                docker::init_docker(&path, &app_name, force)?;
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkOptions {
    queue: String,
    concurrency: usize,
    max_jobs: Option<usize>,
    max_time: Option<u64>,
    memory: Option<usize>,
    timeout: Option<u64>,
    drain_timeout: Option<u64>,
    sleep: Option<u64>,
}

impl WorkOptions {
    fn to_worker_args(&self) -> Vec<String> {
        let mut args = vec![
            "--queue".to_string(),
            self.queue.clone(),
            "--concurrency".to_string(),
            self.concurrency.max(1).to_string(),
        ];
        if let Some(v) = self.max_jobs {
            args.push("--max-jobs".to_string());
            args.push(v.to_string());
        }
        if let Some(v) = self.max_time {
            args.push("--max-time".to_string());
            args.push(v.to_string());
        }
        if let Some(v) = self.memory {
            args.push("--memory".to_string());
            args.push(v.to_string());
        }
        if let Some(v) = self.timeout {
            args.push("--timeout".to_string());
            args.push(v.to_string());
        }
        if let Some(v) = self.drain_timeout {
            args.push("--drain-timeout".to_string());
            args.push(v.to_string());
        }
        if let Some(v) = self.sleep {
            args.push("--sleep".to_string());
            args.push(v.to_string());
        }
        args
    }
}

fn work_cmd(path: &Path, opts: &WorkOptions) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let has_worker_bin =
        root.join("src/bin/worker.rs").exists() || root.join("src/bin/work.rs").exists();
    if has_worker_bin {
        let bin_name = if root.join("src/bin/worker.rs").exists() {
            "worker"
        } else {
            "work"
        };
        let worker_args = opts.to_worker_args();
        println!(
            "syathir work — spawning cargo run --bin {bin_name} -- {}",
            worker_args.join(" ")
        );
        let status = std::process::Command::new("cargo")
            .args(["run", "--bin", bin_name, "--"])
            .args(&worker_args)
            .current_dir(&root)
            .status()
            .context("spawn worker binary")?;
        if !status.success() {
            bail!("worker exited with status {status}");
        }
        return Ok(());
    }

    println!(
        "syathir work — queue `{}`, concurrency {}",
        opts.queue, opts.concurrency
    );
    println!(
        "No src/bin/worker.rs or src/bin/work.rs found in {}.",
        root.display()
    );
    println!("To process queued jobs with your application's registered jobs, create `src/bin/worker.rs`");
    println!("or start your queue worker from your application entrypoint.");
    println!("Hint: see `syathir::queue::Queue` and `syathir_services::queue::MemoryQueue`.");
    Ok(())
}

async fn queue_failed_cmd(path: PathBuf, queue: String, limit: u64) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let url = syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = syathir_orm::Db::connect(&url).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let db_queue = syathir_services::queue::DatabaseQueue::new(db.conn).with_queue(queue.clone());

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
    let db_queue = syathir_services::queue::DatabaseQueue::new(db.conn).with_queue(queue.clone());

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
    let db_queue = syathir_services::queue::DatabaseQueue::new(db.conn).with_queue(queue.clone());

    let removed = db_queue.flush_failed().await.map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("\x1b[1;32m✓\x1b[0m Flushed {removed} failed jobs from dead-letter table in queue '{queue}'.");
    Ok(())
}

async fn queue_stats_cmd(path: PathBuf, queue: String) -> Result<()> {
    use syathir_services::queue::Queue;
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let url = syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = syathir_orm::Db::connect(&url).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let db_queue = syathir_services::queue::DatabaseQueue::new(db.conn).with_queue(queue.clone());

    let stats = db_queue.stats().await.map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("\x1b[1;37mQueue Statistics\x1b[0m");
    println!("  Queue:     {queue}");
    println!("  Driver:    database");
    println!("  Pending:   \x1b[1;36m{}\x1b[0m", stats.pending);
    println!("  In-Flight: \x1b[1;33m{}\x1b[0m", stats.in_flight);
    println!("  Failed:    \x1b[1;31m{}\x1b[0m", stats.failed);
    Ok(())
}

async fn queue_monitor_cmd(
    path: PathBuf,
    queues: Vec<String>,
    max_pending: u64,
    max_failed: u64,
) -> Result<()> {
    use syathir_services::queue::Queue;
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let url = syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = syathir_orm::Db::connect(&url).await.map_err(|e| anyhow::anyhow!("{e}"))?;

    println!("\x1b[1;37mSyathir Queue Backlog Monitor\x1b[0m (threshold: pending <= {max_pending}, failed <= {max_failed})");
    let mut has_alert = false;
    for queue_name in &queues {
        let db_queue = syathir_services::queue::DatabaseQueue::new(db.conn.clone()).with_queue(queue_name.clone());
        let stats = db_queue.stats().await.map_err(|e| anyhow::anyhow!("{e}"))?;
        let pending_alert = stats.pending > max_pending;
        let failed_alert = stats.failed > max_failed;

        if pending_alert || failed_alert {
            has_alert = true;
            println!(
                "  \x1b[1;31m[ALERT]\x1b[0m Queue '{queue_name}': pending={}, in_flight={}, failed={}",
                stats.pending, stats.in_flight, stats.failed
            );
        } else {
            println!(
                "  \x1b[1;32m[OK]\x1b[0m    Queue '{queue_name}': pending={}, in_flight={}, failed={}",
                stats.pending, stats.in_flight, stats.failed
            );
        }
    }

    if has_alert {
        eprintln!("\x1b[1;31mWarning: One or more queues have backlogs exceeding operational thresholds!\x1b[0m");
    } else {
        println!("✓ All monitored queues are operating within safe backlog limits.");
    }
    Ok(())
}

async fn queue_prune_cmd(path: PathBuf, queue: String, days: u64) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let url = syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = syathir_orm::Db::connect(&url).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let db_queue = syathir_services::queue::DatabaseQueue::new(db.conn).with_queue(queue.clone());

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let cutoff_ms = now_ms.saturating_sub(days * 24 * 60 * 60 * 1000);

    let pruned = db_queue.prune_failed(cutoff_ms).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("✓ Successfully pruned {pruned} old failed jobs older than {days} days from queue '{queue}'.");
    Ok(())
}

fn schedule_cmd(action: ScheduleCmd, path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if root.join("src/bin/schedule.rs").exists() {
        println!("syathir schedule — spawning cargo run --bin schedule");
        let mut cmd = std::process::Command::new("cargo");
        cmd.args(["run", "--bin", "schedule", "--"]);
        match &action {
            ScheduleCmd::List => {
                cmd.arg("list");
            }
            ScheduleCmd::Run { force: true } => {
                cmd.args(["run", "--force"]);
            }
            ScheduleCmd::Run { force: false } => {
                cmd.arg("run");
            }
        }
        let status = cmd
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


/// `search:flush <index>` — really remove every document from the configured search engine.
async fn search_flush_cmd(path: PathBuf, index: String) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let driver = std::env::var("SEARCH_DRIVER")
        .unwrap_or_else(|_| "database".to_string())
        .to_ascii_lowercase();

    let search = match driver.as_str() {
        "meilisearch" => {
            let host = std::env::var("MEILISEARCH_HOST")
                .or_else(|_| std::env::var("MEILISEARCH_URL"))
                .unwrap_or_else(|_| "http://127.0.0.1:7700".to_string());
            let api_key = std::env::var("MEILISEARCH_KEY")
                .or_else(|_| std::env::var("MEILISEARCH_API_KEY"))
                .ok()
                .filter(|s| !s.trim().is_empty());
            syathir_services::search::Search::meilisearch(host, api_key)
        }
        "database" => {
            let url = syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
            let db = syathir_orm::Db::connect(&url)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            syathir_services::search::Search::database(db.conn)
        }
        "memory" => bail!(
            "SEARCH_DRIVER=memory keeps the index inside the running app process; there is nothing to flush from the CLI"
        ),
        other => bail!("unsupported SEARCH_DRIVER '{other}' (expected meilisearch, database or memory)"),
    };

    println!("syathir search:flush — clearing index '{index}' on driver '{driver}'");
    search
        .flush_index(&index)
        .await
        .map_err(|e| anyhow::anyhow!("failed to flush index '{index}': {e}"))?;
    println!("✓ Index '{index}' flushed.");
    Ok(())
}

/// `search:index <index>` — re-indexing needs the app's `Searchable` models, so it is delegated
/// to an app-provided `search_index` binary instead of pretending to succeed.
fn search_index_cmd(path: &Path, index: &str) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let bin = ["search_index", "search-index"]
        .into_iter()
        .find(|b| root.join(format!("src/bin/{b}.rs")).exists());
    let Some(bin) = bin else {
        bail!(
            "re-indexing '{index}' requires application models. Add `src/bin/search_index.rs` that calls \
             `search.index(&models)` (or dispatches `IndexDocumentsJob`), then re-run this command."
        );
    };
    println!("syathir search:index — spawning cargo run --bin {bin} -- {index}");
    let status = std::process::Command::new("cargo")
        .args(["run", "--bin", bin, "--", index])
        .current_dir(&root)
        .status()
        .context("spawn search index binary")?;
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
        ("event", "String"),
        ("payload", "String"),
    ];
    let order_by = ["id"];
    let mt_ddl = ClickHouseDdl::create_analytics_mergetree_table(
        &format!("{db}.audit_logs"),
        cols.as_slice(),
        order_by.as_slice(),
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
mod scaffold;
use scaffold::new_app;

fn add(kind: AddKind, name: &str, root: &Path) -> Result<()> {
    match kind {
        AddKind::Controller => add_controller(name, root)?,
        AddKind::Model => add_model(name, root)?,
        AddKind::Migration => add_migration(name, root)?,
        AddKind::Job => add_job(name, root)?,
        AddKind::Event => add_event(name, root)?,
        AddKind::Listener => add_listener(name, root)?,
        AddKind::Mail => add_mail(name, root)?,
        AddKind::Notification => add_notification(name, root)?,
        AddKind::Middleware => add_middleware(name, root)?,
        AddKind::Request => add_request(name, root)?,
        AddKind::Policy => add_policy(name, root)?,
        AddKind::Resource => add_resource(name, root)?,
        AddKind::Factory => add_factory(name, root)?,
        AddKind::Seeder => add_seeder(name, root)?,
        AddKind::Module => add_module(name, root)?,
        AddKind::Command => add_command(name, root)?,
        AddKind::Contract => add_contract(name, root)?,
        AddKind::Channel => add_channel(name, root)?,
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
            r#"//! {type_name} model (Syathir Native Record)

use syathir::prelude::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Record)]
#[table("{table_name}")]
pub struct {type_name} {{
    #[pk]
    pub id: i64,
    #[skip_insert]
    #[skip_update]
    pub created_at: String,
    #[skip_insert]
    pub updated_at: String,
}}
"#
        ),
    )?;
    println!("Added model {}", path.display());
    Ok(())
}

fn detect_migration_dialect(root: &Path, explicit: Option<&str>) -> &'static str {
    if let Some(d) = explicit {
        let lower = d.trim().to_ascii_lowercase();
        if lower == "postgres" || lower == "postgresql" || lower == "pg" {
            return "postgres";
        }
        return "sqlite";
    }
    if let Ok(env_text) = fs::read_to_string(root.join(".env")) {
        for line in env_text.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("DATABASE_URL=") {
                let v = val.trim().trim_matches('"').trim_matches('\'');
                if v.starts_with("postgres://") || v.starts_with("postgresql://") {
                    return "postgres";
                }
            }
        }
    }
    "sqlite"
}

fn add_migration(name: &str, root: &Path) -> Result<()> {
    add_migration_with_opts(name, root, None, None)
}

fn add_migration_with_opts(
    name: &str,
    root: &Path,
    module: Option<&str>,
    dialect: Option<&str>,
) -> Result<()> {
    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");
    let slug = to_snake(name);
    let dir = match module {
        Some(m) if !m.trim().is_empty() => root
            .join("src")
            .join("modules")
            .join(to_snake(m))
            .join("migrations"),
        _ => root.join("database").join("migrations"),
    };
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{stamp}_{slug}.sql"));
    let sql_dialect = detect_migration_dialect(root, dialect);

    let table_name = slug
        .strip_prefix("create_")
        .and_then(|s| s.strip_suffix("_tables").or_else(|| s.strip_suffix("_table")))
        .unwrap_or(&slug);

    let is_create = slug.starts_with("create_")
        && (slug.ends_with("_table") || slug.ends_with("_tables"));

    let template = if is_create && sql_dialect == "postgres" {
        format!(
            r#"-- migration: {slug}
-- dialect: postgres
-- migrate:up
CREATE TABLE IF NOT EXISTS {table_name} (
    id BIGSERIAL PRIMARY KEY,
    uuid UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- migrate:down
DROP TABLE IF EXISTS {table_name};
"#
        )
    } else if is_create {
        format!(
            r#"-- migration: {slug}
-- dialect: sqlite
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
-- dialect: {sql_dialect}
-- migrate:up
-- Write DDL statements here

-- migrate:down
-- Write rollback DDL statements here
"#
        )
    };

    fs::write(&path, template)?;
    println!("Added migration {} ({})", path.display(), sql_dialect);
    Ok(())
}

fn build_migrator(root: &Path) -> syathir_orm::Migrator {
    syathir_orm::default_migrator(root)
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

#[allow(clippy::too_many_arguments)]
fn generate_cmd(
    schema_path: &Path,
    project_root: &Path,
    dialect: &str,
    inertia: bool,
    api_only: bool,
    modular: bool,
    flutter: bool,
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
        flutter,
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
        if let Ok(ir) = schema::check_schema(&schema_file) {
            for model in &ir.models {
                let slug = to_snake(&model.name);
                let type_name = format!("{}Module", model.name);
                if wire_module_into_main(&root, &slug, &type_name)? {
                    println!("  ✓ Wired module into src/main.rs (.module(&modules::{slug}::{type_name}))");
                }
            }
        }
        println!(
            "  ✓ Modular monolith mode: generated bounded contexts in src/modules/<domain>/"
        );
    }
    if opts.inertia {
        println!("  ✓ Generated Inertia frontend pages in resources/js/Pages/ and TypeScript types in resources/js/types/");
    } else if api_only {
        println!("  ✓ Headless API mode: generated backend models, migrations, DTOs, resources, and controllers.");
    }
    if opts.flutter || schema::is_flutter_project(&root) {
        println!("  ✓ Generated Flutter / Dart models, services, and screens in lib/ or mobile/lib/");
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

fn add_notification(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/notifications", root);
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
            r#"//! {type_name} notification

use async_trait::async_trait;
use syathir::notify::{{Channel, Notifiable, Notification}};
use syathir::mail::Message;
use syathir::prelude::*;

pub struct {type_name} {{
    pub title: String,
}}

impl {type_name} {{
    pub fn new(title: impl Into<String>) -> Self {{
        Self {{
            title: title.into(),
        }}
    }}
}}

#[async_trait]
impl Notification for {type_name} {{
    fn via(&self) -> Vec<Channel> {{
        vec![Channel::Mail, Channel::Database]
    }}

    async fn to_mail(&self, notifiable: &dyn Notifiable) -> Result<Option<Message>> {{
        if let Some(to) = notifiable.route_notification_for_mail() {{
            Ok(Some(
                Message::to(to)
                    .subject(&self.title)
                    .body(format!("Notification: {{}}", self.title)),
            ))
        }} else {{
            Ok(None)
        }}
    }}

    async fn to_database(&self, _notifiable: &dyn Notifiable) -> Result<Option<serde_json::Value>> {{
        Ok(Some(serde_json::json!({{
            "title": self.title,
        }})))
    }}
}}
"#
        ),
    )?;
    println!("Added notification {}", path.display());
    Ok(())
}

fn add_command(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/commands", root);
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
            r#"//! {type_name} console command

use clap::Args;
use syathir_core::Result;

#[derive(Args, Debug, Clone)]
pub struct {type_name} {{
    /// Optional command argument
    #[arg(short, long)]
    pub name: Option<String>,
}}

impl {type_name} {{
    pub async fn handle(&self) -> Result<()> {{
        println!("Executing command {type_name} with argument: {{:?}}", self.name);
        Ok(())
    }}
}}
"#
        ),
    )?;
    println!("Added command {}", path.display());
    Ok(())
}

fn add_contract(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/contracts", root);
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
            r#"//! {type_name} contract for decoupled bounded contexts

use async_trait::async_trait;
use serde::{{Deserialize, Serialize}};
use syathir::contracts::ServiceContract;
use syathir_core::Result;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct {type_name}Dto {{
    pub id: String,
    pub payload: serde_json::Value,
}}

#[async_trait]
pub trait {type_name}: ServiceContract {{
    async fn execute(&self, dto: {type_name}Dto) -> Result<serde_json::Value>;
}}
"#
        ),
    )?;
    println!("Added contract {}", path.display());
    Ok(())
}

fn add_channel(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/channels", root);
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
            r#"//! {type_name} custom notification channel

use async_trait::async_trait;
use serde_json::Value;
use syathir::notify::{{CustomChannel, Notifiable}};
use syathir_core::Result;

#[derive(Clone, Default)]
pub struct {type_name};

impl {type_name} {{
    pub fn new() -> Self {{
        Self
    }}
}}

#[async_trait]
impl CustomChannel for {type_name} {{
    async fn send(&self, notifiable: &dyn Notifiable, payload: Value) -> Result<()> {{
        let recipient_key = notifiable.key();
        tracing::info!(
            recipient = %recipient_key,
            payload = %payload,
            "Delivered notification via {type_name}"
        );
        Ok(())
    }}
}}
"#
        ),
    )?;
    println!("Added channel {}", path.display());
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
    let mut type_name: String = to_pascal(&clean_name);
    if !type_name.ends_with("Request") {
        type_name.push_str("Request");
    }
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
    let mut type_name: String = to_pascal(&clean_name);
    if !type_name.ends_with("Policy") {
        type_name.push_str("Policy");
    }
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
        user.map(|u| u.has_permission("{resource}:update")).unwrap_or(false)
    }}

    pub fn delete(user: Option<&User>) -> bool {{
        user.map(|u| u.has_permission("{resource}:delete")).unwrap_or(false)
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
    let mut type_name: String = to_pascal(&clean_name);
    if !type_name.ends_with("Resource") {
        type_name.push_str("Resource");
    }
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
    let mut type_name: String = to_pascal(&clean_name);
    if !type_name.ends_with("Factory") {
        type_name.push_str("Factory");
    }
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
    let (dir, clean_name) = resolve_target_dir(name, "database/seeders", root);
    let mut type_name: String = to_pascal(&clean_name);
    if !type_name.ends_with("Seeder") {
        type_name.push_str("Seeder");
    }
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
use syathir::orm::DatabaseConnection;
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
    // Only treat the module as already wired if it appears on a non-comment line.
    if src.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.starts_with("//") && trimmed.contains(&mount)
    }) {
        return Ok(true);
    }

    // Prefer uncommenting the `syathir new` scaffold placeholder cleanly.
    let scaffold_let_comment = format!("// let app = app.module(&modules::{slug}::{type_name});");
    let generic_let_comment = "// let app = app.module(&modules::orders::OrdersModule);";
    let live_let = format!("let app = app.module(&modules::{slug}::{type_name});");
    if src.contains(&scaffold_let_comment) {
        src = src.replace(&scaffold_let_comment, &live_let);
        fs::write(&main_path, src)?;
        return Ok(true);
    }
    if src.contains(generic_let_comment) {
        src = src.replace(generic_let_comment, &live_let);
        fs::write(&main_path, src)?;
        return Ok(true);
    }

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

    if let Some(pos) = src
        .find("    app.run_cli()")
        .or_else(|| src.find("    app.serve()"))
    {
        let insert = format!("    let app = app.module(&modules::{slug}::{type_name});\n");
        src.insert_str(pos, &insert);
        fs::write(&main_path, src)?;
        return Ok(true);
    }

    let insert = format!("        .module(&modules::{slug}::{type_name})\n");
    if let Some(pos) = src.find(".with_auth(") {
        src.insert_str(pos, &insert);
        fs::write(&main_path, src)?;
        return Ok(true);
    }
    if let Some(pos) = src.find(".run_cli()").or_else(|| src.find(".serve()")) {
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

    let syathir_dep_line = fs::read_to_string(root.join("Cargo.toml"))
        .ok()
        .and_then(|toml| {
            toml.lines()
                .map(str::trim)
                .find(|l| l.starts_with("syathir =") || l.starts_with("syathir="))
                .map(str::to_string)
        })
        .unwrap_or_else(|| r#"syathir = "0.1""#.to_string());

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
[dependencies]
{syathir_dep_line}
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
//! See docs/ARCHITECTURE.md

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

fn dir_fingerprint(dir: &Path) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    fn walk(p: &Path, h: &mut DefaultHasher) {
        let Ok(entries) = std::fs::read_dir(p) else { return };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                walk(&path, h);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| matches!(e, "rs" | "toml" | "sql" | "env"))
                .unwrap_or(false)
            {
                path.hash(h);
                if let Ok(meta) = std::fs::metadata(&path) {
                    meta.len().hash(h);
                    if let Ok(mod_t) = meta.modified() {
                        if let Ok(dur) = mod_t.duration_since(std::time::UNIX_EPOCH) {
                            dur.as_nanos().hash(h);
                        }
                    }
                }
            }
        }
    }

    let mut hasher = DefaultHasher::new();
    walk(&dir.join("src"), &mut hasher);
    if let Ok(meta) = std::fs::metadata(dir.join("Cargo.toml")) {
        meta.len().hash(&mut hasher);
        if let Ok(mod_t) = meta.modified() {
            if let Ok(dur) = mod_t.duration_since(std::time::UNIX_EPOCH) {
                dur.as_nanos().hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

fn dev_watch_cmd(
    path: &Path,
    args: &str,
    with_worker: bool,
    with_frontend: bool,
) -> Result<()> {
    let base = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    // Support both single-root apps (`Cargo.toml`) and monorepo apps (`backend/Cargo.toml` + `frontend/package.json`)
    let root = if base.join("Cargo.toml").exists() {
        base.clone()
    } else if base.join("backend/Cargo.toml").exists() {
        base.join("backend")
    } else {
        bail!("no Cargo.toml in {} or {}/backend", base.display(), base.display());
    };
    let _ = dotenvy::from_path(root.join(".env"));
    let extra_args: Vec<&str> = args.split_whitespace().collect();
    println!(
        "syathir dev — watching src/ & Cargo.toml @ {} (worker={}, frontend={})",
        root.display(),
        with_worker,
        with_frontend
    );

    // Optionally spawn Vite frontend dev server if package.json is present
    let _frontend_child: Option<std::process::Child> = if with_frontend {
        let fe_dir = if base.join("frontend/package.json").exists() {
            Some(base.join("frontend"))
        } else if base.join("package.json").exists() {
            Some(base.clone())
        } else {
            None
        };
        if let Some(dir) = fe_dir {
            println!("[syathir dev] starting Vite frontend @ {}...", dir.display());
            std::process::Command::new("npm")
                .args(["run", "dev"])
                .current_dir(&dir)
                .spawn()
                .map_err(|e| eprintln!("[syathir dev] failed to start frontend (`npm run dev`): {e}"))
                .ok()
        } else {
            None
        }
    } else {
        None
    };

    let mut child: Option<std::process::Child> = None;
    let mut worker_child: Option<std::process::Child> = None;
    let mut last_fp: u64 = 0;

    loop {
        let fp = dir_fingerprint(&root);
        if fp != last_fp {
            if let Some(mut w) = worker_child.take() {
                let _ = w.kill();
                let _ = w.wait();
            }
            if let Some(mut c) = child.take() {
                println!("\n[syathir dev] change detected — restarting server...");
                let _ = c.kill();
                let _ = c.wait();
            } else {
                println!("[syathir dev] building & starting server...");
            }
            last_fp = fp;

            let build = std::process::Command::new("cargo")
                .arg("build")
                .current_dir(&root)
                .status()
                .context("spawn cargo build")?;

            if build.success() {
                let mut cmd = std::process::Command::new("cargo");
                cmd.arg("run").arg("--");
                for a in &extra_args {
                    cmd.arg(a);
                }
                cmd.current_dir(&root);
                match cmd.spawn() {
                    Ok(c) => child = Some(c),
                    Err(e) => eprintln!("[syathir dev] failed to spawn server: {e}"),
                }

                if with_worker {
                    println!("[syathir dev] starting queue worker...");
                    match std::process::Command::new("cargo")
                        .args(["run", "--", "work"])
                        .current_dir(&root)
                        .spawn()
                    {
                        Ok(w) => worker_child = Some(w),
                        Err(e) => eprintln!("[syathir dev] failed to spawn worker: {e}"),
                    }
                }
            } else {
                eprintln!("[syathir dev] build failed — waiting for next file change...");
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(600));
    }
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

async fn fixtures_cmd(path: PathBuf, dir: PathBuf) -> Result<()> {
    use syathir_orm::{boot_database_url, resolve_database_url, FixtureLoader};

    let root = path.canonicalize().unwrap_or(path);
    let fixtures_dir = if dir.is_absolute() {
        dir
    } else {
        root.join(dir)
    };

    if !fixtures_dir.exists() {
        println!("Fixtures directory [{}] does not exist.", fixtures_dir.display());
        println!("Hint: Create '{}' and place your .json or .csv fixture files there.", fixtures_dir.display());
        return Ok(());
    }

    let db_url = resolve_database_url(&root)?;
    println!("Connecting to database for fixture loading...");
    let db = boot_database_url(&root, &db_url)
        .await
        .with_context(|| format!("Failed to connect to database at {db_url}"))?;

    println!("Loading fixtures from [{}]...", fixtures_dir.display());
    let report = FixtureLoader::load_directory(&db.conn, &fixtures_dir)
        .await
        .context("Fixture loading failed")?;

    if report.tables_count == 0 {
        println!("No .json or .csv files found in {}", fixtures_dir.display());
    } else {
        println!("✓ Loaded {} table(s) with {} total row(s):", report.tables_count, report.total_rows);
        for (tbl, rows) in &report.details {
            println!("  • {tbl}: {rows} rows inserted");
        }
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
    raw_bytes.as_mut_slice()[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    raw_bytes.as_mut_slice()[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    let encoded = base64_encode(raw_bytes.as_slice());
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

fn env_encrypt_cmd(path: &Path, env_file: &Path, output: &Path, key: Option<String>) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let in_path = if env_file.is_absolute() {
        env_file.to_path_buf()
    } else {
        root.join(env_file)
    };
    let out_path = if output.is_absolute() {
        output.to_path_buf()
    } else {
        root.join(output)
    };

    if !in_path.exists() {
        bail!("Environment file not found: {}", in_path.display());
    }

    let resolved_key = match key {
        Some(k) if !k.trim().is_empty() => k,
        _ => match std::env::var("APP_KEY") {
            Ok(k) if !k.trim().is_empty() => k,
            _ => {
                let mut raw_bytes = [0u8; 32];
                raw_bytes.as_mut_slice()[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
                raw_bytes.as_mut_slice()[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
                let encoded = base64_encode(raw_bytes.as_slice());
                format!("base64:{encoded}")
            }
        },
    };

    env_crypto::encrypt_env_file(&in_path, &out_path, &resolved_key)?;
    println!("✓ Encrypted [{}] -> [{}]", in_path.display(), out_path.display());
    println!("  Encryption Key: {}", resolved_key);
    println!("  IMPORTANT: Save this key securely or set APP_KEY in your deployment environment!");
    Ok(())
}

fn env_decrypt_cmd(
    path: &Path,
    env_file: &Path,
    output: &Path,
    key: Option<String>,
    force: bool,
) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let in_path = if env_file.is_absolute() {
        env_file.to_path_buf()
    } else {
        root.join(env_file)
    };
    let out_path = if output.is_absolute() {
        output.to_path_buf()
    } else {
        root.join(output)
    };

    if !in_path.exists() {
        bail!("Encrypted environment file not found: {}", in_path.display());
    }

    if out_path.exists() && !force {
        bail!(
            "Target environment file [{}] already exists. Use --force to overwrite.",
            out_path.display()
        );
    }

    let resolved_key = match key {
        Some(k) if !k.trim().is_empty() => k,
        _ => std::env::var("APP_KEY")
            .context("APP_KEY environment variable is not set. Provide --key <KEY>.")?,
    };

    env_crypto::decrypt_env_file(&in_path, &out_path, &resolved_key)?;
    println!(
        "✓ Decrypted [{}] -> [{}] successfully.",
        in_path.display(),
        out_path.display()
    );
    Ok(())
}

fn down_cmd(
    path: &Path,
    secret: Option<String>,
    retry: u64,
    message: Option<String>,
) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let storage_dir = root.join("storage");
    if !storage_dir.exists() {
        fs::create_dir_all(&storage_dir)?;
    }
    let down_path = storage_dir.join("down.json");

    let payload = serde_json::json!({
        "time": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        "message": message.unwrap_or_else(|| "Application is under maintenance. Please check back shortly.".to_string()),
        "retry": retry,
        "secret": secret,
    });

    fs::write(&down_path, serde_json::to_string_pretty(&payload)?)?;
    println!("✓ Application is now in maintenance mode.");
    if let Some(sec) = payload["secret"].as_str() {
        println!("  Secret bypass URL: /{}", sec);
        println!("  Secret bypass header: X-Syathir-Bypass: {}", sec);
    }
    println!("  Retry-After: {} seconds", retry);
    Ok(())
}

fn queue_restart_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let marker = root.join(syathir_services::queue::DEFAULT_RESTART_SIGNAL_FILE);
    syathir_services::queue::signal_queue_restart(&marker)
        .with_context(|| format!("Failed to write restart marker {}", marker.display()))?;
    println!("✓ Broadcasting queue restart signal.");
    println!("  Workers will finish their current job, exit gracefully, and be restarted by your supervisor.");
    println!("  Marker: {}", marker.display());
    Ok(())
}

fn queue_pause_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let marker = root.join(syathir_services::queue::DEFAULT_PAUSE_SIGNAL_FILE);
    syathir_services::queue::signal_queue_pause(&marker)
        .with_context(|| format!("Failed to write pause marker {}", marker.display()))?;
    println!("⏸ Queue processing paused.");
    println!("  Workers will finish their in-flight jobs and idle without popping new jobs.");
    println!("  Run `syathir queue:resume` to resume processing.");
    println!("  Marker: {}", marker.display());
    Ok(())
}

fn queue_resume_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let marker = root.join(syathir_services::queue::DEFAULT_PAUSE_SIGNAL_FILE);
    let resumed = syathir_services::queue::signal_queue_resume(&marker)
        .with_context(|| format!("Failed to remove pause marker {}", marker.display()))?;
    if resumed {
        println!("▶ Queue processing resumed.");
        println!("  Workers will immediately resume popping and executing queued jobs.");
    } else {
        println!("Queue was not paused.");
    }
    Ok(())
}

fn up_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let down_path = root.join("storage").join("down.json");
    let framework_down_path = root.join("storage").join("framework").join("down");

    let mut removed = false;
    if down_path.exists() {
        fs::remove_file(&down_path)?;
        removed = true;
    }
    if framework_down_path.exists() {
        fs::remove_file(&framework_down_path)?;
        removed = true;
    }

    if removed {
        println!("✓ Application is now live.");
    } else {
        println!("Application was not in maintenance mode.");
    }
    Ok(())
}

async fn db_wipe_cmd(path: PathBuf, force: bool) -> Result<()> {
    use syathir_orm::{ConnectionTrait, DatabaseBackend, Db, Statement, resolve_database_url};

    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    // Load project .env BEFORE checking APP_ENV so production guard cannot be bypassed.
    let _ = dotenvy::from_path(root.join(".env"));

    let env_is_prod = std::env::var("APP_ENV")
        .map(|v| v.eq_ignore_ascii_case("production") || v.eq_ignore_ascii_case("prod"))
        .unwrap_or(false);

    if env_is_prod && !force {
        anyhow::bail!("Refusing to wipe database in production without the `--force` flag!");
    }

    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let redacted_url = if let Some(at_idx) = url.rfind('@') {
        if let Some(scheme_idx) = url.find("://") {
            format!("{}://***@{}", &url[..scheme_idx], &url[at_idx + 1..])
        } else {
            "***".to_string()
        }
    } else {
        url.clone()
    };
    println!("Database: {redacted_url}");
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
            if let Some(f) = c.next() {
                f.to_uppercase().collect::<String>() + c.as_str()
            } else {
                String::new()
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
        assert!(app_dir.join("src/modules/mod.rs").exists());
        assert!(app_dir.join("database/migrations/.gitkeep").exists());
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
        // Clean modular monolith: no bloat bins or proxy dumps by default
        assert!(!app_dir.join("src/bin").exists());
        assert!(!app_dir.join("deploy").exists());
        assert!(!app_dir.join("Dockerfile").exists());

        // Also test API-only preset
        let api_res = new_app("api-app", &temp_dir, "api", "pingora");
        assert!(api_res.is_ok(), "new_app api failed: {:?}", api_res.err());
        let api_dir = temp_dir.join("api_app");
        assert!(api_dir.join("src/main.rs").exists());
        assert!(api_dir.join("src/modules/mod.rs").exists());
        assert!(!api_dir.join("package.json").exists());
        assert!(!api_dir.join("public").exists());

        // Also test Vue scaffolding + default modular schema generate
        let vue_res = new_app("vue-app", &temp_dir, "vue", "caddy");
        assert!(vue_res.is_ok(), "new_app vue failed: {:?}", vue_res.err());
        let vue_dir = temp_dir.join("vue_app");
        assert!(vue_dir.join("resources/js/Pages/Welcome.vue").exists());
        assert!(vue_dir.join("resources/js/Pages/Dashboard.vue").exists());
        assert!(vue_dir.join("resources/js/Pages/Auth/Login.vue").exists());

        generate_cmd(
            &vue_dir.join("schema.syathir"),
            &vue_dir,
            "sqlite",
            false,
            false,
            true,
            false,
            None,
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
            Commands::QueueLegacy(cmd) => match *cmd {
                QueueLegacyCommands::QueueStats { queue, .. } => assert_eq!(queue, "emails"),
                _ => panic!("Expected QueueStats command"),
            },
            _ => panic!("Expected QueueStats command"),
        }

        let cli = Cli::try_parse_from(["syathir", "queue:failed", "--limit", "25"]).unwrap();
        match cli.command {
            Commands::QueueLegacy(cmd) => match *cmd {
                QueueLegacyCommands::QueueFailed { limit, queue, .. } => {
                    assert_eq!(limit, 25);
                    assert_eq!(queue, "default");
                }
                _ => panic!("Expected QueueFailed command"),
            },
            _ => panic!("Expected QueueFailed command"),
        }

        let cli = Cli::try_parse_from(["syathir", "queue:retry", "job-999"]).unwrap();
        match cli.command {
            Commands::QueueLegacy(cmd) => match *cmd {
                QueueLegacyCommands::QueueRetry { id, queue, .. } => {
                    assert_eq!(id, "job-999");
                    assert_eq!(queue, "default");
                }
                _ => panic!("Expected QueueRetry command"),
            },
            _ => panic!("Expected QueueRetry command"),
        }

        let cli = Cli::try_parse_from(["syathir", "queue:retry", "all", "--queue", "orders"]).unwrap();
        match cli.command {
            Commands::QueueLegacy(cmd) => match *cmd {
                QueueLegacyCommands::QueueRetry { id, queue, .. } => {
                    assert_eq!(id, "all");
                    assert_eq!(queue, "orders");
                }
                _ => panic!("Expected QueueRetry command"),
            },
            _ => panic!("Expected QueueRetry command"),
        }

        let cli = Cli::try_parse_from(["syathir", "queue:flush", "--queue", "notifications"]).unwrap();
        match cli.command {
            Commands::QueueLegacy(cmd) => match *cmd {
                QueueLegacyCommands::QueueFlush { queue, .. } => assert_eq!(queue, "notifications"),
                _ => panic!("Expected QueueFlush command"),
            },
            _ => panic!("Expected QueueFlush command"),
        }

        let cli = Cli::try_parse_from(["syathir", "db:wipe", "--force"]).unwrap();
        match cli.command {
            Commands::DbWipe { force, .. } => assert!(force),
            _ => panic!("Expected DbWipe command"),
        }

        let cli = Cli::try_parse_from(["syathir", "db:fixtures", "--dir", "custom/fixtures"]).unwrap();
        match cli.command {
            Commands::DbFixtures { dir, .. } => assert_eq!(dir, PathBuf::from("custom/fixtures")),
            _ => panic!("Expected DbFixtures command"),
        }

        let cli = Cli::try_parse_from(["syathir", "queue:pause"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::QueueLegacy(cmd) if matches!(*cmd, QueueLegacyCommands::QueuePause { .. })
        ));

        let cli = Cli::try_parse_from(["syathir", "queue:resume"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::QueueLegacy(cmd) if matches!(*cmd, QueueLegacyCommands::QueueResume { .. })
        ));

        let cli = Cli::try_parse_from(["syathir", "queue:monitor", "--max", "250", "--max-failed", "25"]).unwrap();
        match cli.command {
            Commands::QueueLegacy(cmd) => match *cmd {
                QueueLegacyCommands::QueueMonitor { max, max_failed, .. } => {
                    assert_eq!(max, 250);
                    assert_eq!(max_failed, 25);
                }
                _ => panic!("Expected QueueMonitor command"),
            },
            _ => panic!("Expected QueueMonitor command"),
        }

        let cli = Cli::try_parse_from(["syathir", "queue:prune", "--days", "14", "--queue", "emails"]).unwrap();
        match cli.command {
            Commands::QueueLegacy(cmd) => match *cmd {
                QueueLegacyCommands::QueuePrune { days, queue, .. } => {
                    assert_eq!(days, 14);
                    assert_eq!(queue, "emails");
                }
                _ => panic!("Expected QueuePrune command"),
            },
            _ => panic!("Expected QueuePrune command"),
        }
    }

    #[test]
    fn test_maintenance_and_env_crypto_cli() {
        let temp_dir = tempfile::tempdir().unwrap();
        let root = temp_dir.path();

        // 1. Test down command creates storage/down.json
        down_cmd(root, Some("bypass-token-123".into()), 45, Some("Server upgrade in progress".into())).unwrap();
        let down_file = root.join("storage/down.json");
        assert!(down_file.exists());
        let content = fs::read_to_string(&down_file).unwrap();
        assert!(content.contains("bypass-token-123"));
        assert!(content.contains("Server upgrade in progress"));
        assert!(content.contains("45"));

        // 2. Test up command removes storage/down.json
        up_cmd(root).unwrap();
        assert!(!down_file.exists());

        // 2b. queue:restart writes a timestamp marker workers can detect
        queue_restart_cmd(root).unwrap();
        let marker = root.join(syathir_services::queue::DEFAULT_RESTART_SIGNAL_FILE);
        assert!(marker.exists());
        assert!(syathir_services::queue::restart_requested_since(&marker, 0));

        // 2c. queue:pause and queue:resume lifecycle
        queue_pause_cmd(root).unwrap();
        let pause_marker = root.join(syathir_services::queue::DEFAULT_PAUSE_SIGNAL_FILE);
        assert!(pause_marker.exists());
        assert!(syathir_services::queue::is_queue_paused(&pause_marker));

        queue_resume_cmd(root).unwrap();
        assert!(!pause_marker.exists());
        assert!(!syathir_services::queue::is_queue_paused(&pause_marker));

        // 3. Test env:encrypt and env:decrypt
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

        // 4. Test make:notification scaffold
        add(AddKind::Notification, "InvoicePaid", root).unwrap();
        let notif_file = root.join("src/notifications/invoice_paid.rs");
        assert!(notif_file.exists());
        let notif_content = fs::read_to_string(&notif_file).unwrap();
        assert!(notif_content.contains("pub struct InvoicePaid"));
        assert!(notif_content.contains("impl Notification for InvoicePaid"));

        // 5. Test make:command scaffold
        add(AddKind::Command, "PruneOldAudits", root).unwrap();
        let cmd_file = root.join("src/commands/prune_old_audits.rs");
        assert!(cmd_file.exists());
        let cmd_content = fs::read_to_string(&cmd_file).unwrap();
        assert!(cmd_content.contains("pub struct PruneOldAudits"));
        assert!(cmd_content.contains("pub async fn handle(&self) -> Result<()>"));

        // 6. Test make:contract scaffold
        add(AddKind::Contract, "PaymentGateway", root).unwrap();
        let contract_file = root.join("src/contracts/payment_gateway.rs");
        assert!(contract_file.exists());
        let contract_content = fs::read_to_string(&contract_file).unwrap();
        assert!(contract_content.contains("pub trait PaymentGateway: ServiceContract"));

        // 7. Test make:channel scaffold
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
    fn test_make_migration_modular_postgres_autodetect() {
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
        scaffold::new_app("clean_api_app", dir.path(), "api", "none").unwrap();
        let app_dir = dir.path().join("clean_api_app");

        assert!(app_dir.join("Cargo.toml").exists());
        assert!(app_dir.join("src/main.rs").exists());
        assert!(app_dir.join("src/config.rs").exists());
        assert!(app_dir.join("src/modules/mod.rs").exists());
        assert!(app_dir.join("database/migrations/.gitkeep").exists());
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
}

