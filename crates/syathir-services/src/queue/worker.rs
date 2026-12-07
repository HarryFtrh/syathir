//! Background worker daemon executing queued jobs.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use syathir_core::{Result, SyathirError};

use crate::queue::job::calculate_backoff_ms;
use crate::queue::traits::Queue;

/// Default sleep interval when worker is waiting for jobs (250ms).
pub const DEFAULT_WORKER_SLEEP_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

/// Default graceful shutdown drain timeout for in-flight jobs in worker pool (15s).
pub const DEFAULT_WORKER_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Default restart marker written by `syathir queue:restart` (relative to the app root / CWD).
pub const DEFAULT_RESTART_SIGNAL_FILE: &str = "storage/framework/queue-restart";

/// Default pause marker written by `syathir queue:pause` (relative to the app root / CWD).
pub const DEFAULT_PAUSE_SIGNAL_FILE: &str = "storage/framework/queue-pause";

/// How often workers poll the restart marker file.
const RESTART_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

fn now_unix_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Write a restart marker instructing all running workers to exit gracefully after
/// finishing their current job (used by `syathir queue:restart`).
pub fn signal_queue_restart(marker_path: impl AsRef<std::path::Path>) -> std::io::Result<u128> {
    let path = marker_path.as_ref();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let ts = now_unix_millis();
    std::fs::write(path, ts.to_string())?;
    Ok(ts)
}

/// Returns `true` if the restart marker holds a timestamp newer than `started_at_ms`.
pub fn restart_requested_since(marker_path: &std::path::Path, started_at_ms: u128) -> bool {
    std::fs::read_to_string(marker_path)
        .ok()
        .and_then(|s| s.trim().parse::<u128>().ok())
        .map(|ts| ts > started_at_ms)
        .unwrap_or(false)
}

/// Write a pause marker instructing all running workers to idle without popping new jobs
/// after finishing any currently in-flight job (used by `syathir queue:pause`).
pub fn signal_queue_pause(marker_path: impl AsRef<std::path::Path>) -> std::io::Result<()> {
    let path = marker_path.as_ref();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let ts = now_unix_millis();
    std::fs::write(path, ts.to_string())?;
    Ok(())
}

/// Remove the pause marker instructing workers to resume processing queued jobs (used by `syathir queue:resume`).
/// Returns `Ok(true)` if the pause marker existed and was removed, or `Ok(false)` if the queue was not paused.
pub fn signal_queue_resume(marker_path: impl AsRef<std::path::Path>) -> std::io::Result<bool> {
    let path = marker_path.as_ref();
    if path.exists() {
        std::fs::remove_file(path)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Returns `true` if the pause marker exists on disk.
pub fn is_queue_paused(marker_path: &std::path::Path) -> bool {
    marker_path.exists()
}

/// Returns the current process resident set size (RSS) in bytes, without unsafe code.
/// On Linux, reads `/proc/self/statm`. On other platforms returns `None`.
pub fn current_process_memory_bytes() -> Option<usize> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(content) = std::fs::read_to_string("/proc/self/statm") {
            let mut parts = content.split_whitespace();
            let _total = parts.next();
            if let Some(rss_pages) = parts.next().and_then(|s| s.parse::<usize>().ok()) {
                return Some(rss_pages.saturating_mul(4096));
            }
        }
    }
    None
}

/// Resolves when the process receives Ctrl+C / SIGINT, SIGTERM (unix), or a queue restart marker.
async fn wait_for_stop(restart_file: Option<std::path::PathBuf>, started_at_ms: u128) -> &'static str {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();

    let restart = async {
        match restart_file {
            Some(path) => loop {
                tokio::time::sleep(RESTART_POLL_INTERVAL).await;
                if restart_requested_since(&path, started_at_ms) {
                    break;
                }
            },
            None => std::future::pending::<()>().await,
        }
    };

    tokio::select! {
        _ = ctrl_c => "SIGINT",
        _ = term => "SIGTERM",
        _ = restart => "queue:restart",
    }
}

/// Background worker daemon executing queued jobs with exponential backoff and graceful shutdown.
#[derive(Clone)]
pub struct Worker {
    queue: Arc<dyn Queue>,
    sleep_interval: std::time::Duration,
    job_timeout: Option<std::time::Duration>,
    drain_timeout: std::time::Duration,
    restart_file: Option<std::path::PathBuf>,
    pause_file: Option<std::path::PathBuf>,
    max_jobs: Option<usize>,
    max_time: Option<std::time::Duration>,
    max_memory_bytes: Option<usize>,
}

impl Worker {
    /// Create a new worker consuming from the specified queue.
    pub fn new(queue: Arc<dyn Queue>) -> Self {
        Self {
            queue,
            sleep_interval: DEFAULT_WORKER_SLEEP_INTERVAL,
            job_timeout: None,
            drain_timeout: DEFAULT_WORKER_DRAIN_TIMEOUT,
            restart_file: Some(std::path::PathBuf::from(DEFAULT_RESTART_SIGNAL_FILE)),
            pause_file: Some(std::path::PathBuf::from(DEFAULT_PAUSE_SIGNAL_FILE)),
            max_jobs: None,
            max_time: None,
            max_memory_bytes: None,
        }
    }

    /// Watch a custom restart marker path (default: `storage/framework/queue-restart`).
    pub fn with_restart_signal_file(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.restart_file = Some(path.into());
        self
    }

    /// Disable restart-marker watching (only OS signals stop the worker).
    pub fn without_restart_signal(mut self) -> Self {
        self.restart_file = None;
        self
    }

    /// Watch a custom pause marker path (default: `storage/framework/queue-pause`).
    pub fn with_pause_signal_file(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.pause_file = Some(path.into());
        self
    }

    /// Disable pause-marker watching.
    pub fn without_pause_signal(mut self) -> Self {
        self.pause_file = None;
        self
    }

    /// Exit gracefully after processing `limit` jobs, allowing your supervisor to reboot with a fresh process.
    pub fn with_max_jobs(mut self, limit: usize) -> Self {
        self.max_jobs = Some(limit.max(1));
        self
    }

    /// Exit gracefully after running for `duration`, allowing your supervisor to reboot with a fresh process.
    pub fn with_max_time(mut self, duration: std::time::Duration) -> Self {
        self.max_time = Some(duration);
        self
    }

    /// Exit gracefully if process resident memory (RSS) exceeds `bytes`.
    pub fn with_max_memory_bytes(mut self, bytes: usize) -> Self {
        self.max_memory_bytes = Some(bytes);
        self
    }

    /// Exit gracefully if process resident memory (RSS) exceeds `mb` megabytes.
    pub fn with_max_memory_mb(mut self, mb: usize) -> Self {
        self.max_memory_bytes = Some(mb.saturating_mul(1024 * 1024));
        self
    }

    /// Returns `true` if this worker is currently paused via the pause marker file.
    pub fn is_paused(&self) -> bool {
        self.pause_file
            .as_deref()
            .map(is_queue_paused)
            .unwrap_or(false)
    }

    /// Set idle poll duration when no jobs are available in queue (default: 250ms).
    pub fn with_sleep_interval(mut self, interval: std::time::Duration) -> Self {
        self.sleep_interval = interval;
        self
    }

    /// Set graceful shutdown drain timeout for in-flight jobs in worker pool (default: 15s).
    pub fn with_drain_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.drain_timeout = timeout;
        self
    }

    /// Set an execution timeout for individual jobs processed by this worker.
    pub fn with_job_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.job_timeout = Some(timeout);
        self
    }

    /// Fetch and process a single queued job.
    /// Returns `Ok(true)` if a job was processed, `Ok(false)` if queue was empty, or `Err` if job execution failed.
    pub async fn process_next(&self) -> Result<bool> {
        let maybe_job = self.queue.pop().await?;
        match maybe_job {
            Some(job) => {
                let name = job.job_name().to_string();
                let job_id = job.job_id().map(|s| s.to_string());
                let attempts = job.attempts();
                let backoff_ms = job.base_backoff_ms();
                let effective_timeout = job
                    .timeout_secs()
                    .map(std::time::Duration::from_secs)
                    .or(self.job_timeout);

                tracing::info!(job = %name, attempt = attempts, "queue worker processing job");
                let handle_res = if let Some(timeout_dur) = effective_timeout {
                    match tokio::time::timeout(timeout_dur, job.handle()).await {
                        Ok(res) => res,
                        Err(_) => Err(SyathirError::Timeout(format!(
                            "Job '{name}' execution timed out after {timeout_dur:?}"
                        ))),
                    }
                } else {
                    job.handle().await
                };

                match handle_res {
                    Ok(()) => {
                        tracing::info!(job = %name, "queue worker job completed successfully");
                        if let Some(ref id) = job_id {
                            self.queue.ack(id).await?;
                        }
                        Ok(true)
                    }
                    Err(err) => {
                        tracing::error!(job = %name, attempt = attempts, error = %err, "queue worker job failed");
                        if let Some(ref id) = job_id {
                            let delay = calculate_backoff_ms(attempts, backoff_ms);
                            if let Err(fail_err) =
                                self.queue.fail(id, &err.to_string(), Some(delay)).await
                            {
                                tracing::error!(
                                    job_id = %id,
                                    job = %name,
                                    error = %fail_err,
                                    "failed to record job failure in queue backend"
                                );
                            }
                        }
                        Err(err)
                    }
                }
            }
            None => Ok(false),
        }
    }

    /// Run the worker loop continuously.
    pub async fn run(&self) -> Result<()> {
        tracing::info!("Queue worker daemon started");
        loop {
            if self.is_paused() {
                tokio::time::sleep(self.sleep_interval).await;
                continue;
            }
            match self.process_next().await {
                Ok(true) => {
                    continue;
                }
                Ok(false) => {
                    tokio::time::sleep(self.sleep_interval).await;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "error processing job, backing off");
                    tokio::time::sleep(self.sleep_interval).await;
                }
            }
        }
    }

    /// Run the worker loop until a termination signal (SIGINT / SIGTERM / `queue:restart`) is received.
    pub async fn run_until_shutdown(&self) -> Result<()> {
        self.run_pool(1).await
    }

    /// Run a concurrent worker pool executing jobs with `concurrency` parallel tasks
    /// until a termination signal (SIGINT / SIGTERM / `queue:restart`) is received.
    ///
    /// In-flight jobs always finish before the worker exits; a process supervisor
    /// (systemd, Docker, Kubernetes) then restarts it with the newly deployed binary.
    pub async fn run_pool(&self, concurrency: usize) -> Result<()> {
        let concurrency = concurrency.max(1);
        let started_at_ms = now_unix_millis();
        let restart_file = self.restart_file.clone();

        if concurrency == 1 {
            tracing::info!("Queue worker daemon running (Ctrl+C / SIGTERM / `syathir queue:restart` to stop)...");
            let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let shutdown_clone = shutdown.clone();
            tokio::spawn(async move {
                let reason = wait_for_stop(restart_file, started_at_ms).await;
                tracing::info!(reason, "Stop signal received. Finishing current job, then shutting down...");
                shutdown_clone.store(true, Ordering::Release);
            });

            let jobs_processed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let started_instant = std::time::Instant::now();

            while !shutdown.load(Ordering::Acquire) {
                if let Some(max_time) = self.max_time {
                    if started_instant.elapsed() >= max_time {
                        tracing::info!(elapsed = ?started_instant.elapsed(), ?max_time, "Worker reached max_time limit. Exiting gracefully...");
                        break;
                    }
                }
                if let Some(max_mem) = self.max_memory_bytes {
                    if let Some(mem) = current_process_memory_bytes() {
                        if mem >= max_mem {
                            tracing::warn!(current_mb = mem / 1024 / 1024, max_mb = max_mem / 1024 / 1024, "Worker exceeded memory limit. Exiting gracefully...");
                            break;
                        }
                    }
                }
                if self.is_paused() {
                    tokio::time::sleep(self.sleep_interval).await;
                    continue;
                }
                match self.process_next().await {
                    Ok(true) => {
                        let count = jobs_processed.fetch_add(1, Ordering::SeqCst) + 1;
                        if let Some(limit) = self.max_jobs {
                            if count >= limit {
                                tracing::info!(jobs = count, limit, "Worker reached max_jobs limit. Exiting gracefully...");
                                break;
                            }
                        }
                        continue;
                    }
                    Ok(false) => tokio::time::sleep(self.sleep_interval).await,
                    Err(err) => {
                        tracing::warn!(error = %err, "Worker encountered error, backing off");
                        tokio::time::sleep(self.sleep_interval).await;
                    }
                }
            }
            tracing::info!("Queue worker stopped gracefully.");
            return Ok(());
        }

        tracing::info!(concurrency, "Queue worker pool starting (Ctrl+C / SIGTERM / `syathir queue:restart` to stop)...");
        let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let shutdown_notify = Arc::new(tokio::sync::Notify::new());
        let jobs_processed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let started_instant = std::time::Instant::now();
        let max_jobs = self.max_jobs;
        let max_time = self.max_time;
        let max_memory_bytes = self.max_memory_bytes;
        let mut set = tokio::task::JoinSet::new();
        for id in 0..concurrency {
            let queue = self.queue.clone();
            let sleep_interval = self.sleep_interval;
            let job_timeout = self.job_timeout;
            let pause_file = self.pause_file.clone();
            let stop_flag = shutdown.clone();
            let notify = shutdown_notify.clone();
            let jobs_counter = jobs_processed.clone();
            set.spawn(async move {
                let mut worker = Worker::new(queue)
                    .with_sleep_interval(sleep_interval)
                    .without_restart_signal();
                if let Some(timeout) = job_timeout {
                    worker = worker.with_job_timeout(timeout);
                }
                if let Some(pause) = pause_file {
                    worker = worker.with_pause_signal_file(pause);
                } else {
                    worker = worker.without_pause_signal();
                }
                tracing::debug!(worker_id = id, "Worker pool task started");
                while !stop_flag.load(Ordering::Acquire) {
                    if let Some(time_limit) = max_time {
                        if started_instant.elapsed() >= time_limit {
                            tracing::info!(worker_id = id, "Worker pool reached max_time limit. Exiting...");
                            stop_flag.store(true, Ordering::Release);
                            notify.notify_waiters();
                            break;
                        }
                    }
                    if let Some(mem_limit) = max_memory_bytes {
                        if let Some(mem) = current_process_memory_bytes() {
                            if mem >= mem_limit {
                                tracing::warn!(worker_id = id, current_mb = mem / 1024 / 1024, "Worker pool exceeded memory limit. Exiting...");
                                stop_flag.store(true, Ordering::Release);
                                notify.notify_waiters();
                                break;
                            }
                        }
                    }
                    if worker.is_paused() {
                        tokio::select! {
                            _ = tokio::time::sleep(sleep_interval) => {}
                            _ = notify.notified() => break,
                        }
                        continue;
                    }
                    match worker.process_next().await {
                        Ok(true) => {
                            let count = jobs_counter.fetch_add(1, Ordering::SeqCst) + 1;
                            if let Some(limit) = max_jobs {
                                if count >= limit {
                                    tracing::info!(worker_id = id, jobs = count, limit, "Worker pool reached max_jobs limit. Exiting...");
                                    stop_flag.store(true, Ordering::Release);
                                    notify.notify_waiters();
                                    break;
                                }
                            }
                            continue;
                        }
                        Ok(false) => {
                            tokio::select! {
                                _ = tokio::time::sleep(sleep_interval) => {}
                                _ = notify.notified() => break,
                            }
                        }
                        Err(err) => {
                            tracing::warn!(worker_id = id, error = %err, "Worker error, backing off");
                            tokio::select! {
                                _ = tokio::time::sleep(sleep_interval) => {}
                                _ = notify.notified() => break,
                            }
                        }
                    }
                }
            });
        }

        let reason = wait_for_stop(restart_file, started_at_ms).await;
        let drain_timeout = self.drain_timeout;
        tracing::info!(reason, ?drain_timeout, "Stop signal received. Draining in-flight jobs in worker pool...");
        shutdown.store(true, Ordering::Release);
        shutdown_notify.notify_waiters();
        let _ = tokio::time::timeout(
            drain_timeout,
            async {
                while set.join_next().await.is_some() {}
            },
        )
        .await;
        set.abort_all();
        tracing::info!("Queue worker pool stopped gracefully.");
        Ok(())
    }
}


/// Configuration for a single named worker pool managed by [`WorkerSupervisor`].
#[derive(Clone)]
pub struct WorkerPoolConfig {
    pub name: String,
    pub worker: Worker,
    pub concurrency: usize,
    pub max_restarts: usize,
    pub restart_backoff: std::time::Duration,
}

impl WorkerPoolConfig {
    pub fn new(name: impl Into<String>, worker: Worker, concurrency: usize) -> Self {
        Self {
            name: name.into(),
            worker,
            concurrency: concurrency.max(1),
            max_restarts: 5,
            restart_backoff: std::time::Duration::from_millis(100),
        }
    }

    pub fn with_max_restarts(mut self, max_restarts: usize) -> Self {
        self.max_restarts = max_restarts;
        self
    }

    pub fn with_restart_backoff(mut self, backoff: std::time::Duration) -> Self {
        self.restart_backoff = backoff;
        self
    }
}

/// Live status snapshot of a supervised worker pool (exposed to Queue Monitor UI/API).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PoolSnapshot {
    pub name: String,
    pub concurrency: usize,
    pub state: String,
    pub restarts: usize,
}

/// Thread-safe registry of supervised worker pool statuses.
#[derive(Clone, Default)]
pub struct SupervisorRegistry {
    pools: Arc<std::sync::RwLock<Vec<PoolSnapshot>>>,
}

impl SupervisorRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> Vec<PoolSnapshot> {
        self.pools
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn upsert(&self, snap: PoolSnapshot) {
        let mut pools = self.pools.write().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = pools.iter_mut().find(|p| p.name == snap.name) {
            *existing = snap;
        } else {
            pools.push(snap);
        }
    }
}

/// Multi-pool background worker supervisor.
///
/// Runs multiple named queue pools (e.g. `high`, `default`, `exports`) in a single process,
/// tracks live pool status in [`SupervisorRegistry`], and automatically respawns pools on panic.
pub struct WorkerSupervisor {
    pools: Vec<WorkerPoolConfig>,
    registry: SupervisorRegistry,
}

impl Default for WorkerSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkerSupervisor {
    pub fn new() -> Self {
        Self {
            pools: Vec::new(),
            registry: SupervisorRegistry::new(),
        }
    }

    /// Add a named worker pool with default restart policy (`max_restarts = 5`).
    pub fn add_pool(
        mut self,
        name: impl Into<String>,
        worker: Worker,
        concurrency: usize,
    ) -> Self {
        self.pools.push(WorkerPoolConfig::new(name, worker, concurrency));
        self
    }

    /// Add a fully customized [`WorkerPoolConfig`].
    pub fn add_pool_config(mut self, config: WorkerPoolConfig) -> Self {
        self.pools.push(config);
        self
    }

    /// Returns a cloneable [`SupervisorRegistry`] for attaching to Queue Monitor UI.
    pub fn registry(&self) -> SupervisorRegistry {
        self.registry.clone()
    }

    /// Run all configured pools concurrently until `shutdown` resolves or all pools exit.
    /// If any pool task panics, it is automatically respawned up to `max_restarts`.
    pub async fn run_until<F>(self, shutdown: F) -> Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let (stop_tx, _) = tokio::sync::broadcast::channel::<()>(1);
        let stop_tx_shutdown = stop_tx.clone();
        tokio::spawn(async move {
            shutdown.await;
            let _ = stop_tx_shutdown.send(());
        });

        let mut handles = Vec::with_capacity(self.pools.len());
        for pool in self.pools {
            let reg = self.registry.clone();
            let mut rx = stop_tx.subscribe();
            reg.upsert(PoolSnapshot {
                name: pool.name.clone(),
                concurrency: pool.concurrency,
                state: "running".to_string(),
                restarts: 0,
            });

            let handle = tokio::spawn(async move {
                let mut restarts = 0usize;
                loop {
                    let worker_clone = pool.worker.clone();
                    let concurrency = pool.concurrency;
                    let mut child = tokio::spawn(async move {
                        worker_clone.run_pool(concurrency).await
                    });

                    tokio::select! {
                        _ = rx.recv() => {
                            child.abort();
                            reg.upsert(PoolSnapshot {
                                name: pool.name.clone(),
                                concurrency: pool.concurrency,
                                state: "stopped".to_string(),
                                restarts,
                            });
                            break;
                        }
                        res = &mut child => {
                            match res {
                                Ok(Ok(())) => {
                                    reg.upsert(PoolSnapshot {
                                        name: pool.name.clone(),
                                        concurrency: pool.concurrency,
                                        state: "stopped".to_string(),
                                        restarts,
                                    });
                                    break;
                                }
                                Ok(Err(e)) => {
                                    tracing::error!(pool = %pool.name, error = %e, "Worker pool exited with error");
                                    if restarts >= pool.max_restarts {
                                        reg.upsert(PoolSnapshot {
                                            name: pool.name.clone(),
                                            concurrency: pool.concurrency,
                                            state: "failed".to_string(),
                                            restarts,
                                        });
                                        break;
                                    }
                                    restarts += 1;
                                    reg.upsert(PoolSnapshot {
                                        name: pool.name.clone(),
                                        concurrency: pool.concurrency,
                                        state: "restarting".to_string(),
                                        restarts,
                                    });
                                    tokio::time::sleep(pool.restart_backoff).await;
                                }
                                Err(join_err) => {
                                    tracing::error!(pool = %pool.name, error = %join_err, "Worker pool panicked — respawning");
                                    if restarts >= pool.max_restarts {
                                        reg.upsert(PoolSnapshot {
                                            name: pool.name.clone(),
                                            concurrency: pool.concurrency,
                                            state: "failed".to_string(),
                                            restarts,
                                        });
                                        break;
                                    }
                                    restarts += 1;
                                    reg.upsert(PoolSnapshot {
                                        name: pool.name.clone(),
                                        concurrency: pool.concurrency,
                                        state: "restarting".to_string(),
                                        restarts,
                                    });
                                    tokio::time::sleep(pool.restart_backoff).await;
                                    reg.upsert(PoolSnapshot {
                                        name: pool.name.clone(),
                                        concurrency: pool.concurrency,
                                        state: "running".to_string(),
                                        restarts,
                                    });
                                }
                            }
                        }
                    }
                }
            });
            handles.push(handle);
        }

        for h in handles {
            let _ = h.await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod restart_tests {
    use super::*;

    #[tokio::test]
    async fn supervisor_runs_multiple_pools_and_tracks_status() {
        let high_q = Arc::new(crate::queue::drivers::memory::MemoryQueue::new());
        let default_q = Arc::new(crate::queue::drivers::memory::MemoryQueue::new());

        high_q.push(Box::new(DummyJob(1))).await.unwrap();
        default_q.push(Box::new(DummyJob(2))).await.unwrap();

        let high_worker = Worker::new(high_q.clone())
            .with_sleep_interval(std::time::Duration::from_millis(5))
            .without_restart_signal()
            .with_max_jobs(1);
        let default_worker = Worker::new(default_q.clone())
            .with_sleep_interval(std::time::Duration::from_millis(5))
            .without_restart_signal()
            .with_max_jobs(1);

        let supervisor = WorkerSupervisor::new()
            .add_pool("high", high_worker, 1)
            .add_pool("default", default_worker, 1);
        let registry = supervisor.registry();

        let high_q_check = high_q.clone();
        let default_q_check = default_q.clone();
        supervisor
            .run_until(async move {
                loop {
                    if high_q_check.len().await == 0 && default_q_check.len().await == 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();

        assert_eq!(high_q.len().await, 0);
        assert_eq!(default_q.len().await, 0);

        let snaps = registry.snapshot();
        assert_eq!(snaps.len(), 2);
        assert!(snaps.iter().any(|s| s.name == "high" && s.state == "stopped" && s.restarts == 0));
        assert!(snaps.iter().any(|s| s.name == "default" && s.state == "stopped" && s.restarts == 0));
    }

    #[test]
    fn restart_marker_only_triggers_for_newer_timestamps() {
        let dir = std::env::temp_dir().join(format!("syathir_qr_{}", now_unix_millis()));
        let marker = dir.join("framework/queue-restart");

        // Missing marker never triggers.
        assert!(!restart_requested_since(&marker, 0));

        let started = now_unix_millis();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let ts = signal_queue_restart(&marker).unwrap();
        assert!(ts > started);
        assert!(restart_requested_since(&marker, started));

        // A worker started after the signal must not be stopped by it.
        assert!(!restart_requested_since(&marker, ts));

        // Garbage contents are ignored.
        std::fs::write(&marker, "not-a-number").unwrap();
        assert!(!restart_requested_since(&marker, 0));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pause_and_resume_signal_lifecycle() {
        let dir = std::env::temp_dir().join(format!("syathir_qp_{}", now_unix_millis()));
        let marker = dir.join("framework/queue-pause");

        // Initially not paused.
        assert!(!is_queue_paused(&marker));

        // Signal pause.
        signal_queue_pause(&marker).unwrap();
        assert!(is_queue_paused(&marker));

        // Worker reflects pause state.
        let queue = Arc::new(crate::queue::drivers::memory::MemoryQueue::new());
        let worker = Worker::new(queue).with_pause_signal_file(&marker);
        assert!(worker.is_paused());

        // Resume clears pause marker.
        let resumed = signal_queue_resume(&marker).unwrap();
        assert!(resumed);
        assert!(!is_queue_paused(&marker));
        assert!(!worker.is_paused());

        // Resuming when already unpaused returns false.
        let resumed_again = signal_queue_resume(&marker).unwrap();
        assert!(!resumed_again);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[allow(dead_code)]
    struct DummyJob(pub usize);
    #[async_trait::async_trait]
    impl crate::queue::traits::Job for DummyJob {
        async fn handle(&self) -> Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn worker_exits_gracefully_when_max_jobs_reached() {
        let queue = Arc::new(crate::queue::drivers::memory::MemoryQueue::new());
        for i in 0..5 {
            queue.push(Box::new(DummyJob(i))).await.unwrap();
        }
        assert_eq!(queue.len().await, 5);

        // Worker configured with max_jobs(3)
        let worker = Worker::new(queue.clone())
            .with_sleep_interval(std::time::Duration::from_millis(10))
            .without_restart_signal()
            .with_drain_timeout(std::time::Duration::from_secs(5))
            .with_max_jobs(3);

        // Run should exit automatically after 3 jobs
        worker.run_pool(1).await.unwrap();

        // 2 jobs remaining in queue
        assert_eq!(queue.len().await, 2);
    }
}
