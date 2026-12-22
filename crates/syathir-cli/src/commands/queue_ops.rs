use crate::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkOptions {
    pub(crate) queue: String,
    pub(crate) concurrency: usize,
    pub(crate) max_jobs: Option<usize>,
    pub(crate) max_time: Option<u64>,
    pub(crate) memory: Option<usize>,
    pub(crate) timeout: Option<u64>,
    pub(crate) drain_timeout: Option<u64>,
    pub(crate) sleep: Option<u64>,
}

impl WorkOptions {
    pub(crate) fn to_worker_args(&self) -> Vec<String> {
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

pub(crate) fn work_cmd(path: &Path, opts: &WorkOptions) -> Result<()> {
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

async fn open_cli_database_queue(
    root: &Path,
    queue: &str,
) -> Result<syathir_services::queue::DatabaseQueue> {
    let driver = std::env::var("QUEUE_DRIVER")
        .or_else(|_| std::env::var("QUEUE_CONNECTION"))
        .unwrap_or_else(|_| "database".to_string())
        .trim()
        .to_ascii_lowercase();
    if !matches!(driver.as_str(), "" | "database" | "db") {
        bail!(
            "CLI dead-letter/stats inspection currently supports QUEUE_DRIVER=database (configured: '{driver}')"
        );
    }
    let url = syathir_orm::resolve_database_url(root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = syathir_orm::Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut db_queue = syathir_services::queue::DatabaseQueue::try_from_env(db.conn)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if !queue.trim().is_empty() {
        db_queue = db_queue.with_queue(queue.to_string());
    }
    db_queue
        .ensure_table()
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(db_queue)
}

pub(crate) async fn queue_failed_cmd(path: PathBuf, queue: String, limit: u64) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let db_queue = open_cli_database_queue(&root, &queue).await?;

    let failed = db_queue
        .failed_jobs(limit)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if failed.is_empty() {
        println!("No failed jobs found in dead-letter queue '{queue}'.");
        return Ok(());
    }

    println!(
        "\x1b[1;37mFailed Jobs in DLQ (Queue: {queue}, Total: {})\x1b[0m",
        failed.len()
    );
    println!("{:-<100}", "");
    println!(
        "{:<24} {:<24} {:<10} {:<38}",
        "ID", "JOB NAME", "ATTEMPTS", "ERROR"
    );
    println!("{:-<100}", "");
    for f in failed {
        let err_preview = if f.error.len() > 36 {
            format!("{}...", f.error.chars().take(33).collect::<String>())
        } else {
            f.error.clone()
        };
        println!(
            "{:<24} {:<24} {:<10} {:<38}",
            f.metadata.job_id, f.job_name, f.attempts, err_preview
        );
    }
    println!("{:-<100}", "");
    Ok(())
}

pub(crate) async fn queue_retry_cmd(path: PathBuf, queue: String, id: String) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let db_queue = open_cli_database_queue(&root, &queue).await?;

    if id.eq_ignore_ascii_case("all") {
        let failed = db_queue
            .failed_jobs(1000)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        if failed.is_empty() {
            println!("No failed jobs found to retry in queue '{queue}'.");
            return Ok(());
        }
        let total = failed.len();
        let mut retried = 0;
        for f in failed {
            if db_queue
                .retry_failed(&f.metadata.job_id)
                .await
                .unwrap_or(false)
            {
                retried += 1;
            }
        }
        println!("\x1b[1;32m✓\x1b[0m Successfully retried {retried}/{total} failed jobs in queue '{queue}'.");
    } else {
        let ok = db_queue
            .retry_failed(&id)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        if ok {
            println!("\x1b[1;32m✓\x1b[0m Successfully requeued failed job '{id}' for execution.");
        } else {
            println!("\x1b[1;31m✗\x1b[0m Failed job '{id}' was not found in queue '{queue}' dead-letter table.");
        }
    }
    Ok(())
}

pub(crate) async fn queue_flush_cmd(path: PathBuf, queue: String) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let db_queue = open_cli_database_queue(&root, &queue).await?;

    let removed = db_queue
        .flush_failed()
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("\x1b[1;32m✓\x1b[0m Flushed {removed} failed jobs from dead-letter table in queue '{queue}'.");
    Ok(())
}

pub(crate) async fn queue_stats_cmd(path: PathBuf, queue: String) -> Result<()> {
    use syathir_services::queue::Queue;
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let db_queue = open_cli_database_queue(&root, &queue).await?;

    let stats = db_queue.stats().await.map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("\x1b[1;37mQueue Statistics\x1b[0m");
    println!("  Queue:     {queue}");
    println!("  Table:     {}", db_queue.table_name());
    println!("  Driver:    database");
    println!("  Pending:   \x1b[1;36m{}\x1b[0m", stats.pending);
    println!("  In-Flight: \x1b[1;33m{}\x1b[0m", stats.in_flight);
    println!("  Failed:    \x1b[1;31m{}\x1b[0m", stats.failed);
    Ok(())
}

pub(crate) async fn queue_monitor_cmd(
    path: PathBuf,
    queues: Vec<String>,
    max_pending: u64,
    max_failed: u64,
) -> Result<()> {
    use syathir_services::queue::Queue;
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let template_q = open_cli_database_queue(
        &root,
        queues.first().map(String::as_str).unwrap_or("default"),
    )
    .await?;

    println!("\x1b[1;37mSyathir Queue Backlog Monitor\x1b[0m (threshold: pending <= {max_pending}, failed <= {max_failed})");
    let mut has_alert = false;
    for queue_name in &queues {
        let db_queue = template_q.clone().with_queue(queue_name.clone());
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
        anyhow::bail!("One or more queues have backlogs exceeding operational thresholds!");
    }
    println!("✓ All monitored queues are operating within safe backlog limits.");
    Ok(())
}

pub(crate) async fn queue_prune_cmd(path: PathBuf, queue: String, days: u64) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let db_queue = open_cli_database_queue(&root, &queue).await?;

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let cutoff_ms = now_ms.saturating_sub(days.saturating_mul(86_400_000));

    let pruned = db_queue
        .prune_failed(cutoff_ms)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("✓ Successfully pruned {pruned} old failed jobs older than {days} days from queue '{queue}'.");
    Ok(())
}

pub(crate) async fn schedule_cmd(action: ScheduleCmd, path: &Path) -> Result<()> {
    use syathir_services::schedule::{DatabaseScheduleStore, ScheduleStore};

    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    match action {
        ScheduleCmd::History { task, limit } => {
            let _ = dotenvy::from_path(root.join(".env"));
            let url =
                syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
            let db = syathir_orm::Db::connect(&url)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let store = DatabaseScheduleStore::new(db.conn);
            store
                .ensure_tables()
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let runs = store
                .list_runs(task.as_deref(), limit)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if runs.is_empty() {
                println!("No schedule run history found.");
                return Ok(());
            }
            println!(
                "{:<22} {:<14} {:<8} {:<10} {:<34}",
                "TASK", "STATUS", "ATTEMPT", "DUR(ms)", "TRACE ID"
            );
            println!("{:-<96}", "");
            for r in runs {
                let trace_id = r
                    .traceparent
                    .as_deref()
                    .and_then(|tp| tp.split('-').nth(1))
                    .unwrap_or("-");
                println!(
                    "{:<22} {:<14} {:<8} {:<10} {:<34}",
                    r.task_name,
                    r.status.as_str(),
                    format!("{}/{}", r.attempt, r.max_attempts),
                    r.duration_ms.unwrap_or(0),
                    trace_id
                );
            }
            return Ok(());
        }
        ScheduleCmd::Failed { limit } => {
            let _ = dotenvy::from_path(root.join(".env"));
            let url =
                syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
            let db = syathir_orm::Db::connect(&url)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let store = DatabaseScheduleStore::new(db.conn);
            store
                .ensure_tables()
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let failed = store
                .list_dead_letters(limit)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if failed.is_empty() {
                println!("No failed scheduled tasks in dead-letter store.");
                return Ok(());
            }
            println!(
                "{:<26} {:<20} {:<8} {:<36}",
                "ID", "TASK", "ATTEMPTS", "LAST ERROR"
            );
            println!("{:-<96}", "");
            for d in failed {
                let err_preview = if d.last_error.len() > 34 {
                    format!("{}...", d.last_error.chars().take(31).collect::<String>())
                } else {
                    d.last_error
                };
                println!(
                    "{:<26} {:<20} {:<8} {:<36}",
                    d.id, d.task_name, d.attempts, err_preview
                );
            }
            return Ok(());
        }
        ScheduleCmd::Prune { days } => {
            let _ = dotenvy::from_path(root.join(".env"));
            let url =
                syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
            let db = syathir_orm::Db::connect(&url)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let store = DatabaseScheduleStore::new(db.conn);
            store
                .ensure_tables()
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let cutoff_ms = now_ms.saturating_sub(days.saturating_mul(86_400_000));
            let pruned_runs = store
                .prune_runs(cutoff_ms)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let pruned_dlq = store
                .purge_dead_letters(Some(cutoff_ms))
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("✓ Pruned {pruned_runs} schedule run(s) and {pruned_dlq} dead-letter entry(ies) older than {days} day(s).");
            return Ok(());
        }
        ScheduleCmd::List
        | ScheduleCmd::Run { .. }
        | ScheduleCmd::Work
        | ScheduleCmd::Retry { .. } => {}
    }

    let mut args = Vec::new();
    match &action {
        ScheduleCmd::List => args.push("list".to_string()),
        ScheduleCmd::Run { force: true } => {
            args.push("run".to_string());
            args.push("--force".to_string());
        }
        ScheduleCmd::Run { force: false } => args.push("run".to_string()),
        ScheduleCmd::Work => args.push("work".to_string()),
        ScheduleCmd::Retry { id } => {
            args.push("retry".to_string());
            args.push(id.clone());
        }
        _ => unreachable!(),
    }

    if root.join("src/bin/schedule.rs").exists() {
        println!(
            "syathir schedule — spawning cargo run --bin schedule -- {}",
            args.join(" ")
        );
        let status = std::process::Command::new("cargo")
            .args(["run", "--bin", "schedule", "--"])
            .args(&args)
            .current_dir(&root)
            .status()
            .context("spawn schedule binary")?;
        if !status.success() {
            bail!("schedule exited with status {status}");
        }
        return Ok(());
    }

    if root.join("Cargo.toml").exists() {
        println!(
            "syathir schedule — spawning cargo run -- schedule {}",
            args.join(" ")
        );
        let status = std::process::Command::new("cargo")
            .args(["run", "--", "schedule"])
            .args(&args)
            .current_dir(&root)
            .status()
            .context("spawn app schedule command")?;
        if !status.success() {
            bail!("schedule exited with status {status}");
        }
        return Ok(());
    }

    println!("syathir schedule — @ {}", root.display());
    println!("No Cargo.toml or src/bin/schedule.rs found.");
    Ok(())
}

pub(crate) async fn search_flush_cmd(path: PathBuf, index: String) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let driver = syathir_core::env_or("SEARCH_DRIVER", syathir_core::DEFAULT_SEARCH_DRIVER)
        .to_ascii_lowercase();

    let search = match driver.as_str() {
        "meilisearch" => {
            let host = std::env::var("MEILISEARCH_HOST")
                .or_else(|_| std::env::var("MEILISEARCH_URL"))
                .unwrap_or_else(|_| syathir_core::DEFAULT_MEILISEARCH_HOST.to_string());
            let api_key = std::env::var("MEILISEARCH_KEY")
                .or_else(|_| std::env::var("MEILISEARCH_API_KEY"))
                .ok()
                .filter(|s| !s.trim().is_empty());
            syathir_services::search::Search::meilisearch(host, api_key)
        }
        "opensearch" => {
            let cfg = syathir_core::config::SearchConfig {
                driver: "opensearch".to_string(),
                ..syathir_core::config::SearchConfig::default()
            };
            syathir_services::search::Search::from_config(&cfg)
        }
        "elasticsearch" => {
            let cfg = syathir_core::config::SearchConfig {
                driver: "elasticsearch".to_string(),
                ..syathir_core::config::SearchConfig::default()
            };
            syathir_services::search::Search::from_config(&cfg)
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
        other => bail!("unsupported SEARCH_DRIVER '{other}' (expected meilisearch, opensearch, elasticsearch, database or memory)"),
    };

    println!("syathir search:flush — clearing index '{index}' on driver '{driver}'");
    search
        .flush_index(&index)
        .await
        .map_err(|e| anyhow::anyhow!("failed to flush index '{index}': {e}"))?;
    println!("✓ Index '{index}' flushed.");
    Ok(())
}

pub(crate) fn search_index_cmd(path: &Path, index: &str) -> Result<()> {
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

pub(crate) fn pollster_run<F, T, E>(fut: F) -> Result<T>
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

pub(crate) fn clickhouse_ddl_cmd(
    db: &str,
    host: &str,
    port: u16,
    pg_db: &str,
    user: &str,
    pass: &str,
) {
    use syathir_orm::ClickHouseDdl;

    println!("-- ==========================================================================");
    println!("-- ClickHouse Zero-Kafka PostgreSQL Logical Replication & Federated Setup");
    println!("-- ==========================================================================\n");

    println!("-- 1. Real-time PostgreSQL WAL Logical Replication Database Engine");
    println!("-- Replicates operational PostgreSQL tables in real time into ClickHouse:");
    let mat_ddl = ClickHouseDdl::create_materialized_postgres_db(db, host, port, pg_db, user, pass);
    println!("{mat_ddl}\n");

    println!("-- 2. Federated PostgreSQL Engine Table (direct real-time query without sync):");
    let fed_alias = std::env::var("CH_FEDERATED_TABLE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "pg_records".to_string());
    let pg_source = std::env::var("PG_SOURCE_TABLE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "records".to_string());
    let fed_ddl = ClickHouseDdl::create_federated_postgres_table(
        &fed_alias, host, port, pg_db, &pg_source, user, pass,
    );
    println!("{fed_ddl}\n");

    println!("-- 3. High-Throughput Analytics Table (for async application batch ingestion):");
    let cols = [
        ("id", "UInt64"),
        ("event", "String"),
        ("payload", "String"),
        ("created_at", "DateTime"),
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

pub(crate) fn about() {
    let version = env!("CARGO_PKG_VERSION");
    println!(
        r#"
  Syathir  v{version}
  Precision in motion.

  Opinionated fullstack & modular-monolith app kit on Axum + sqlx 0.9.
  Start: docs/GETTING_STARTED.md

  Essential
    syathir new <app>              create a new Syathir application
    syathir dev                    run app + frontend dev server
    syathir add module <name>      scaffold a bounded context module
    syathir db setup|migrate|seed  database setup, migrations & seeders
    syathir auth create-admin      create an admin user with Argon2id
    syathir schema generate|drift  declarative schema codegen & drift check
    syathir check                  pre-flight RLS & module boundary diagnostics
    syathir routes                 list registered routes & scopes
    syathir doctor                 environment & security preflight checks
    syathir about                  this screen

  Also
    syathir add controller|model|migration|job|middleware|policy|resource|seeder
    syathir split module <name>    extract module → services/ [--grpc]
    syathir queue work|failed      queue worker & DLQ operations
    syathir schedule list|run      task scheduler
    syathir repl                   interactive database & app inspection console
"#
    );
}
