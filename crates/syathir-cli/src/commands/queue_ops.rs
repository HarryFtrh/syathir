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

pub(crate) async fn queue_failed_cmd(path: PathBuf, queue: String, limit: u64) -> Result<()> {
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

pub(crate) async fn queue_retry_cmd(path: PathBuf, queue: String, id: String) -> Result<()> {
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

pub(crate) async fn queue_flush_cmd(path: PathBuf, queue: String) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    let url = syathir_orm::resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = syathir_orm::Db::connect(&url).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let db_queue = syathir_services::queue::DatabaseQueue::new(db.conn).with_queue(queue.clone());

    let removed = db_queue.flush_failed().await.map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("\x1b[1;32m✓\x1b[0m Flushed {removed} failed jobs from dead-letter table in queue '{queue}'.");
    Ok(())
}

pub(crate) async fn queue_stats_cmd(path: PathBuf, queue: String) -> Result<()> {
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

pub(crate) async fn queue_monitor_cmd(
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

pub(crate) async fn queue_prune_cmd(path: PathBuf, queue: String, days: u64) -> Result<()> {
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

pub(crate) fn schedule_cmd(action: ScheduleCmd, path: &Path) -> Result<()> {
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

pub(crate) async fn search_flush_cmd(path: PathBuf, index: String) -> Result<()> {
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

pub(crate) fn clickhouse_ddl_cmd(db: &str, host: &str, port: u16, pg_db: &str, user: &str, pass: &str) {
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

pub(crate) fn about() {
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
