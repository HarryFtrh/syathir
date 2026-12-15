use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(name = "syathir")]
#[command(version, about = "Syathir — precision in motion", long_about = None)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Commands,
}

#[derive(Subcommand)]
pub(crate) enum Commands {

    About,

    Lsp,

    #[command(name = "docs", alias = "docs:serve")]
    Docs {

        #[arg(short, long, default_value_t = 3333)]
        port: u16,

        #[arg(long, default_value = "127.0.0.1")]
        host: String,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "docker", alias = "docker:init")]
    Docker {

        #[arg(long)]
        name: Option<String>,

        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, short)]
        force: bool,

        #[arg(long)]
        replica: bool,

        #[arg(long)]
        clickhouse: bool,

        #[arg(long)]
        meilisearch: bool,

        #[arg(long)]
        opensearch: bool,

        #[arg(long)]
        elasticsearch: bool,
    },

    #[command(name = "container", visible_alias = "kiri")]
    Kiri {
        #[command(subcommand)]
        action: Option<KiriAction>,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "deploy:systemd", alias = "systemd")]
    DeploySystemd {

        #[arg(long)]
        name: Option<String>,

        #[arg(long, default_value = "www-data")]
        user: String,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Run environment, database, Redis, search, and container runtime preflight checks
    Doctor {
        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long)]
        json: bool,
    },

    Check {

        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,
    },

    #[command(name = "route:list", alias = "routes")]
    RouteList {

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Generate Playwright E2E smoke test and RBAC matrix skeleton from scanned routes
    E2e {
        #[arg(short, long, default_value = "tests/e2e/smoke.spec.ts")]
        output: PathBuf,
        #[arg(long)]
        force: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    New {

        name: Option<String>,

        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, default_value = "vue")]
        frontend: String,

        #[arg(long)]
        api: bool,

        #[arg(short, long)]
        interactive: bool,
    },

    #[command(visible_alias = "gen")]
    Add {

        kind: AddKind,

        name: String,

        #[arg(long, short = 'm')]
        module: Option<String>,

        #[arg(long)]
        dialect: Option<String>,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "key:generate")]
    KeyGenerate {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "env:encrypt")]
    EnvEncrypt {

        #[arg(long)]
        key: Option<String>,

        #[arg(long, default_value = ".env")]
        env_file: PathBuf,

        #[arg(long, default_value = ".env.encrypted")]
        output: PathBuf,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "env:decrypt")]
    EnvDecrypt {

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

    Down {

        #[arg(long)]
        secret: Option<String>,

        #[arg(long, default_value_t = 60)]
        retry: u64,

        #[arg(long)]
        message: Option<String>,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Up {

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "migrate:fresh", hide = true)]
    MigrateFresh {

        #[arg(long)]
        seed: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "db:wipe", alias = "migrate:wipe", hide = true)]
    DbWipe {

        #[arg(long, short)]
        force: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "storage:link")]
    StorageLink {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "cache:clear")]
    CacheClear {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "optimize:clear")]
    OptimizeClear {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Serve {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(alias = "watch")]
    Dev {
        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, default_value = "serve")]
        args: String,

        #[arg(long, default_value_t = false)]
        with_worker: bool,

        #[arg(long, default_value_t = false)]
        no_frontend: bool,
    },

    #[command(alias = "codegen")]
    Generate {

        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,

        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, default_value = "postgres")]
        dialect: String,

        #[arg(long)]
        inertia: bool,

        #[arg(long)]
        api: bool,

        #[arg(long, conflicts_with = "flat")]
        modular: bool,

        #[arg(long)]
        flat: bool,

        #[arg(long)]
        flutter: bool,

        #[arg(long)]
        stubs: Option<PathBuf>,
    },

    #[command(name = "stub:publish", alias = "stub-publish")]
    StubPublish {

        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, short)]
        force: bool,
    },

    #[command(name = "openapi:export", alias = "openapi-export")]
    OpenApiExport {

        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,

        #[arg(short, long, default_value = "openapi.json")]
        output: PathBuf,

        #[arg(long, default_value = "Syathir Application API")]
        title: String,

        #[arg(long, default_value = "1.0.0")]
        version: String,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Schema {
        #[command(subcommand)]
        action: SchemaCmd,
    },

    #[command(hide = true)]
    Migrate {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "migrate:diff", alias = "migrate-diff", hide = true)]
    MigrateDiff {

        #[arg(short, long)]
        name: Option<String>,

        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,

        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, default_value = "postgres")]
        dialect: String,
    },

    #[command(name = "migration:status", alias = "migration-status", alias = "migrate:status", hide = true)]
    MigrationStatus {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "rollback", alias = "migrate:rollback", hide = true)]
    Rollback {
        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, default_value_t = 1)]
        steps: u32,
    },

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

    Schedule {
        #[command(subcommand)]
        action: ScheduleCmd,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "db:seed", alias = "seed", hide = true)]
    Seed {
        #[arg(long)]
        force: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "db:fixtures", alias = "fixtures", hide = true)]
    DbFixtures {

        #[arg(long, default_value = "database/fixtures")]
        dir: PathBuf,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "clickhouse:ddl", alias = "clickhouse")]
    ClickHouse {

        #[arg(long, default_value = "analytics", env = "CLICKHOUSE_DB")]
        database: String,

        #[arg(long, default_value = "127.0.0.1", env = "PGHOST")]
        pg_host: String,

        #[arg(long, default_value_t = 5432, env = "PGPORT")]
        pg_port: u16,

        #[arg(long, default_value = "syathir", env = "PGDATABASE")]
        pg_db: String,

        #[arg(long, default_value = "postgres", env = "PGUSER")]
        pg_user: String,

        #[arg(long, default_value = "postgres", env = "PGPASSWORD")]
        pg_password: String,
    },

    Split {

        kind: SplitKind,

        name: String,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "search:flush")]
    SearchFlush {

        index: String,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "search:index")]
    SearchIndex {

        index: String,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "repl")]
    Repl {

        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(short, long)]
        execute: Option<String>,

        #[arg(long)]
        allow_write: bool,
    },

    Db {
        #[command(subcommand)]
        action: Box<DbCmd>,
    },

    /// Authentication and admin provisioning commands.
    Auth {
        #[command(subcommand)]
        action: Box<AuthCmd>,
    },

    Queue {
        #[command(subcommand)]
        action: Box<QueueCmd>,
    },

    Env {
        #[command(subcommand)]
        action: Box<EnvCmd>,
    },

    Cache {
        #[command(subcommand)]
        action: Box<CacheCmd>,
    },

    Storage {
        #[command(subcommand)]
        action: Box<StorageCmd>,
    },

    Search {
        #[command(subcommand)]
        action: Box<SearchCmd>,
    },

    Deploy {
        #[command(subcommand)]
        action: Box<DeployCmd>,
    },

    Backup {
        #[command(subcommand)]
        action: Box<BackupCmd>,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum BackupCmd {

    Run {

        #[arg(long, default_value = "storage/backups")]
        output_dir: PathBuf,

        #[arg(long, default_value_t = 7)]
        keep: usize,

        #[arg(long)]
        key: Option<String>,

        #[arg(long)]
        database_url: Option<String>,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Restore {

        file: PathBuf,

        #[arg(short, long)]
        output: PathBuf,

        #[arg(long)]
        key: Option<String>,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum DeployCmd {

    Init {

        #[arg(long)]
        name: Option<String>,

        #[arg(long, short)]
        force: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Run {

        #[arg(long, default_value = "deploy.toml")]
        config: PathBuf,

        #[arg(long)]
        skip_build: bool,

        #[arg(long)]
        dry_run: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Rollback {

        #[arg(long, default_value = "deploy.toml")]
        config: PathBuf,

        #[arg(long)]
        dry_run: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum DbCmd {

    Migrate {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Fresh {

        #[arg(long)]
        seed: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Rollback {
        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, default_value_t = 1)]
        steps: u32,
    },

    Status {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Diff {

        #[arg(short, long)]
        name: Option<String>,

        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,

        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, default_value = "postgres")]
        dialect: String,
    },

    Seed {
        /// Re-run all SQL seeders even if already recorded in `syathir_seeders`.
        #[arg(long)]
        force: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Fixtures {

        #[arg(long, default_value = "database/fixtures")]
        dir: PathBuf,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Wipe {

        #[arg(long, short)]
        force: bool,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Generate official PostgreSQL migration for Syathir system tables (Auth, RBAC, Queue, Outbox, Cache, Sessions).
    InitSystem {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    /// Run migrations and SQL seeders in one command.
    Setup {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum AuthCmd {
    /// Provision or update an admin user securely in the database (Argon2id hash, zero plaintext files).
    CreateAdmin {
        #[arg(long, env = "ADMIN_EMAIL")]
        email: String,
        #[arg(long, default_value = "Administrator")]
        name: String,
        #[arg(long, env = "ADMIN_PASSWORD")]
        password: String,
        #[arg(long, default_value = "super_admin")]
        role: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum QueueCmd {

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

    #[command(alias = "status")]
    Stats {
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Failed {
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value_t = 50)]
        limit: u64,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Retry {
        id: String,
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Flush {
        #[arg(long, default_value = "default")]
        queue: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Restart {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Pause {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Resume {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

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
pub(crate) enum EnvCmd {

    #[command(alias = "keygen")]
    Key {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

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
pub(crate) enum CacheCmd {

    Clear {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    #[command(name = "clear-all", alias = "optimize-clear")]
    ClearAll {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum StorageCmd {

    Link {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum SearchCmd {

    Index {
        index: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Flush {
        index: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand)]
pub(crate) enum ScheduleCmd {
    /// List registered scheduled tasks and triggers
    List,
    /// Run due scheduled tasks (or all tasks with --force)
    Run {
        #[arg(long)]
        force: bool,
    },
    /// Start the long-running scheduler loop with graceful shutdown
    Work,
    /// Inspect persisted scheduled task execution history (`schedule_runs`)
    History {
        #[arg(long)]
        task: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: u64,
    },
    /// List dead-lettered scheduled task failures (`schedule_dead_letters`)
    Failed {
        #[arg(long, default_value_t = 50)]
        limit: u64,
    },
    /// Replay a dead-lettered scheduled task by ID
    Retry { id: String },
    /// Prune old `schedule_runs` & `schedule_dead_letters` records
    Prune {
        #[arg(long, default_value_t = 30)]
        days: u64,
    },
}

#[derive(Subcommand)]
pub(crate) enum SchemaCmd {

    Check {

        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Generate {

        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,

        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, default_value = "postgres")]
        dialect: String,

        #[arg(long)]
        inertia: bool,

        #[arg(long)]
        api: bool,

        #[arg(long, conflicts_with = "flat")]
        modular: bool,

        #[arg(long)]
        flat: bool,

        #[arg(long)]
        flutter: bool,

        #[arg(long)]
        stubs: Option<PathBuf>,
    },

    #[command(name = "export-openapi", alias = "openapi")]
    ExportOpenApi {

        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,

        #[arg(short, long, default_value = "openapi.json")]
        output: PathBuf,

        #[arg(long, default_value = "Syathir Application API")]
        title: String,

        #[arg(long, default_value = "1.0.0")]
        version: String,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },

    Diff {

        #[arg(short, long)]
        name: Option<String>,

        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,

        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long, default_value = "postgres")]
        dialect: String,
    },

    Drift {
        #[arg(long, default_value = "schema.syathir")]
        schema: PathBuf,

        #[arg(long, default_value = ".")]
        path: PathBuf,

        #[arg(long)]
        database_url: Option<String>,
    },

    #[command(alias = "typescript")]
    Ts {
        #[arg(long, default_value = "schema.syathir")]
        input: PathBuf,

        #[arg(short, long, default_value = "resources/js/api/client.ts")]
        output: PathBuf,

        #[arg(long, default_value = "Syathir Application API")]
        title: String,

        #[arg(long, default_value = "1.0.0")]
        version: String,

        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Clone, ValueEnum)]
pub(crate) enum SplitKind {

    Module,
}

#[derive(Clone, ValueEnum)]
pub(crate) enum AddKind {
    Controller,
    Service,
    Repository,
    Model,
    Migration,
    Job,
    Event,
    Listener,
    Mail,
    Notification,
    Middleware,

    Request,

    Policy,

    Resource,

    Factory,

    Seeder,

    Module,

    Command,

    Contract,

    Channel,
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum KiriAction {

    Init {

        #[arg(long)]
        name: Option<String>,

        #[arg(long, short)]
        force: bool,

        #[arg(long)]
        replica: bool,

        #[arg(long)]
        clickhouse: bool,

        #[arg(long)]
        meilisearch: bool,

        #[arg(long)]
        opensearch: bool,

        #[arg(long)]
        elasticsearch: bool,
    },

    Up {

        #[arg(long)]
        foreground: bool,

        #[arg(long)]
        build: bool,

        #[arg(short, long)]
        file: Option<String>,
    },

    Down {

        #[arg(short, long)]
        volumes: bool,

        #[arg(short, long)]
        file: Option<String>,
    },

    Logs {

        #[arg(short, long)]
        follow: bool,

        #[arg(short, long)]
        file: Option<String>,
    },

    Status,

    Share {

        #[arg(default_value_t = 8000)]
        port: u16,

        #[arg(long)]
        name: Option<String>,
    },

    K8s {

        #[arg(default_value = "status")]
        cmd: String,
    },
}

