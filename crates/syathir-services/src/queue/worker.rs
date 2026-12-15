use std::sync::atomic::Ordering;
use std::sync::Arc;

use syathir_core::{with_trace_context, Result, SyathirError, W3cBaggage, W3cTraceContext};
use tracing::Instrument;

use crate::alerts::{
    dispatch_alerts, AlertEvent, AlertEventParams, AlertKind, AlertSeverity, AlertSource,
    ScheduleAlertSink,
};
use crate::queue::job::calculate_backoff_ms;
use crate::queue::traits::Queue;
use crate::retry::{format_panic_payload, CatchUnwindFuture};

pub const DEFAULT_WORKER_SLEEP_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

pub const DEFAULT_WORKER_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

pub const DEFAULT_RESTART_SIGNAL_FILE: &str = "storage/framework/queue-restart";

pub const DEFAULT_PAUSE_SIGNAL_FILE: &str = "storage/framework/queue-pause";

const RESTART_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

fn now_unix_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub fn signal_queue_restart(marker_path: impl AsRef<std::path::Path>) -> std::io::Result<u128> {
    let path = marker_path.as_ref();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let ts = now_unix_millis();
    std::fs::write(path, ts.to_string())?;
    Ok(ts)
}

pub fn restart_requested_since(marker_path: &std::path::Path, started_at_ms: u128) -> bool {
    std::fs::read_to_string(marker_path)
        .ok()
        .and_then(|s| s.trim().parse::<u128>().ok())
        .map(|ts| ts > started_at_ms)
        .unwrap_or(false)
}

pub fn signal_queue_pause(marker_path: impl AsRef<std::path::Path>) -> std::io::Result<()> {
    let path = marker_path.as_ref();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let ts = now_unix_millis();
    std::fs::write(path, ts.to_string())?;
    Ok(())
}

pub fn signal_queue_resume(marker_path: impl AsRef<std::path::Path>) -> std::io::Result<bool> {
    let path = marker_path.as_ref();
    if path.exists() {
        std::fs::remove_file(path)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

pub fn is_queue_paused(marker_path: &std::path::Path) -> bool {
    marker_path.exists()
}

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

async fn wait_for_stop(
    restart_file: Option<std::path::PathBuf>,
    started_at_ms: u128,
    mut external_stop: Option<tokio::sync::watch::Receiver<bool>>,
) -> &'static str {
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

    let external = async {
        match external_stop.as_mut() {
            Some(rx) => {
                if *rx.borrow() {
                    return;
                }
                while rx.changed().await.is_ok() {
                    if *rx.borrow() {
                        return;
                    }
                }

            }
            None => std::future::pending::<()>().await,
        }
    };

    tokio::select! {
        _ = ctrl_c => "SIGINT",
        _ = term => "SIGTERM",
        _ = restart => "queue:restart",
        _ = external => "supervisor:shutdown",
    }
}

#[derive(Clone)]
pub struct Worker {
    queue: Arc<dyn Queue>,
    sleep_interval: std::time::Duration,
    job_timeout: Option<std::time::Duration>,
    drain_timeout: std::time::Duration,
    lease_heartbeat_interval: std::time::Duration,
    restart_file: Option<std::path::PathBuf>,
    pause_file: Option<std::path::PathBuf>,
    max_jobs: Option<usize>,
    max_time: Option<std::time::Duration>,
    max_memory_bytes: Option<usize>,
    alert_sinks: Vec<Arc<dyn ScheduleAlertSink>>,
}

struct WorkerLoopOptions<'a> {
    worker_id: Option<usize>,
    shutdown: &'a std::sync::atomic::AtomicBool,
    shutdown_notify: &'a tokio::sync::Notify,
    jobs_processed: &'a std::sync::atomic::AtomicUsize,
    started_instant: std::time::Instant,
    max_time: Option<std::time::Duration>,
    max_memory_bytes: Option<usize>,
    max_jobs: Option<usize>,
    cancel_poll_on_stop: bool,
}

impl Worker {
    pub fn new(queue: Arc<dyn Queue>) -> Self {
        Self {
            queue,
            sleep_interval: DEFAULT_WORKER_SLEEP_INTERVAL,
            job_timeout: None,
            drain_timeout: DEFAULT_WORKER_DRAIN_TIMEOUT,
            lease_heartbeat_interval: std::time::Duration::from_secs(20),
            restart_file: Some(std::path::PathBuf::from(DEFAULT_RESTART_SIGNAL_FILE)),
            pause_file: Some(std::path::PathBuf::from(DEFAULT_PAUSE_SIGNAL_FILE)),
            max_jobs: None,
            max_time: None,
            max_memory_bytes: None,
            alert_sinks: Vec::new(),
        }
    }

    pub fn with_lease_heartbeat_interval(mut self, interval: std::time::Duration) -> Self {
        self.lease_heartbeat_interval = interval;
        self
    }

    pub fn with_alert_sink(mut self, sink: Arc<dyn ScheduleAlertSink>) -> Self {
        self.alert_sinks.push(sink);
        self
    }

    pub fn with_restart_signal_file(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.restart_file = Some(path.into());
        self
    }

    pub fn without_restart_signal(mut self) -> Self {
        self.restart_file = None;
        self
    }

    pub fn with_pause_signal_file(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.pause_file = Some(path.into());
        self
    }

    pub fn without_pause_signal(mut self) -> Self {
        self.pause_file = None;
        self
    }

    pub fn with_max_jobs(mut self, limit: usize) -> Self {
        self.max_jobs = Some(limit.max(1));
        self
    }

    pub fn with_max_time(mut self, duration: std::time::Duration) -> Self {
        self.max_time = Some(duration);
        self
    }

    pub fn with_max_memory_bytes(mut self, bytes: usize) -> Self {
        self.max_memory_bytes = Some(bytes);
        self
    }

    pub fn with_max_memory_mb(mut self, mb: usize) -> Self {
        self.max_memory_bytes = Some(mb.saturating_mul(1024 * 1024));
        self
    }

    pub fn is_paused(&self) -> bool {
        self.pause_file
            .as_deref()
            .map(is_queue_paused)
            .unwrap_or(false)
    }

    pub fn with_sleep_interval(mut self, interval: std::time::Duration) -> Self {
        self.sleep_interval = interval;
        self
    }

    pub fn with_drain_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.drain_timeout = timeout;
        self
    }

    pub fn with_job_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.job_timeout = Some(timeout);
        self
    }

    pub async fn process_next(&self) -> Result<bool> {
        let maybe_job = self.queue.pop().await?;
        match maybe_job {
            Some(job) => {
                let name = job.job_name().to_string();
                let job_id = job.job_id().map(|s| s.to_string());
                let attempts = job.attempts();
                let max_attempts = job.max_retries().max(1);
                let backoff_ms = job.base_backoff_ms();
                let retry_policy = job.retry_policy();
                let effective_timeout = job
                    .timeout_secs()
                    .map(std::time::Duration::from_secs)
                    .or(self.job_timeout);

                let trace_ctx = job
                    .traceparent()
                    .and_then(|tp| W3cTraceContext::parse(tp, None))
                    .unwrap_or_else(W3cTraceContext::new_root);
                let mut baggage = job
                    .baggage()
                    .map(W3cBaggage::parse)
                    .unwrap_or_default();
                baggage.insert("queue.job", &name);
                if let Some(ref id) = job_id {
                    baggage.insert("queue.job_id", id);
                }
                let traceparent_str = trace_ctx.to_traceparent();
                let span = tracing::info_span!(
                    "queue.job",
                    job = %name,
                    job_id = ?job_id,
                    attempt = attempts,
                    max_attempts,
                    trace_id = %trace_ctx.trace_id(),
                    parent_span_id = ?trace_ctx.parent_id,
                    span_id = %trace_ctx.span_id(),
                );

                struct LeaseHeartbeatGuard(Option<tokio::task::JoinHandle<()>>);
                impl Drop for LeaseHeartbeatGuard {
                    fn drop(&mut self) {
                        if let Some(h) = self.0.take() {
                            h.abort();
                        }
                    }
                }
                let mut _hb_guard = if let Some(ref id) = job_id {
                    if !self.lease_heartbeat_interval.is_zero() {
                        let hb_q = self.queue.clone();
                        let hb_id = id.clone();
                        let hb_iv = self.lease_heartbeat_interval;
                        LeaseHeartbeatGuard(Some(tokio::spawn(async move {
                            loop {
                                tokio::time::sleep(hb_iv).await;
                                if let Err(err) = hb_q.extend_lease(&hb_id).await {
                                    tracing::warn!(job_id = %hb_id, error = %err, "Failed to extend queue job lease");
                                }
                            }
                        })))
                    } else {
                        LeaseHeartbeatGuard(None)
                    }
                } else {
                    LeaseHeartbeatGuard(None)
                };

                let handle_res = with_trace_context(trace_ctx, baggage, || async {
                    tracing::info!(job = %name, attempt = attempts, "queue worker processing job");
                    let job_fut = CatchUnwindFuture(job.handle());
                    if let Some(timeout_dur) = effective_timeout {
                        match tokio::time::timeout(timeout_dur, job_fut).await {
                            Ok(Ok(res)) => res,
                            Ok(Err(panic_payload)) => Err(SyathirError::Internal(
                                format_panic_payload(&*panic_payload, "Job"),
                            )),
                            Err(_) => Err(SyathirError::Timeout(format!(
                                "Job '{name}' execution timed out after {timeout_dur:?}"
                            ))),
                        }
                    } else {
                        match job_fut.await {
                            Ok(res) => res,
                            Err(panic_payload) => Err(SyathirError::Internal(
                                format_panic_payload(&*panic_payload, "Job"),
                            )),
                        }
                    }
                })
                .instrument(span)
                .await;

                if let Some(h) = _hb_guard.0.take() {
                    h.abort();
                }

                match handle_res {
                    Ok(()) => {
                        tracing::info!(job = %name, "queue worker job completed successfully");
                        if let Some(ref id) = job_id {
                            self.queue.ack(id).await?;
                        }
                        Ok(true)
                    }
                    Err(err) => {
                        let err_msg = err.to_string();
                        tracing::error!(job = %name, attempt = attempts, error = %err_msg, "queue worker job failed");
                        let (should_retry, delay_ms) = match retry_policy {
                            Some(ref policy) => (
                                policy.should_retry(&err, attempts),
                                policy.delay_for_attempt(attempts).as_millis() as u64,
                            ),
                            None => (
                                attempts < max_attempts,
                                calculate_backoff_ms(attempts, backoff_ms),
                            ),
                        };

                        if let Some(ref id) = job_id {
                            if should_retry {
                                if let Err(fail_err) =
                                    self.queue.fail(id, &err_msg, Some(delay_ms)).await
                                {
                                    tracing::error!(
                                        job_id = %id,
                                        job = %name,
                                        error = %fail_err,
                                        "failed to record job failure in queue backend"
                                    );
                                }
                            } else {
                                if let Err(dlq_err) = self.queue.dead_letter(id, &err_msg).await {
                                    tracing::error!(
                                        job_id = %id,
                                        job = %name,
                                        error = %dlq_err,
                                        "failed to dead-letter job in queue backend"
                                    );
                                }
                                let ev = AlertEvent::from_params(AlertEventParams {
                                    source: AlertSource::Worker,
                                    kind: AlertKind::WorkerJobDeadLettered,
                                    severity: AlertSeverity::Critical,
                                    task_or_job: name.clone(),
                                    attempt: attempts,
                                    max_attempts,
                                    message: err_msg,
                                    traceparent: Some(traceparent_str),
                                });
                                dispatch_alerts(&self.alert_sinks, &ev).await;
                            }
                        } else if !should_retry {
                            let ev = AlertEvent::from_params(AlertEventParams {
                                source: AlertSource::Worker,
                                kind: AlertKind::WorkerJobDeadLettered,
                                severity: AlertSeverity::Critical,
                                task_or_job: name.clone(),
                                attempt: attempts,
                                max_attempts,
                                message: err_msg,
                                traceparent: Some(traceparent_str),
                            });
                            dispatch_alerts(&self.alert_sinks, &ev).await;
                        }
                        Err(err)
                    }
                }
            }
            None => Ok(false),
        }
    }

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

    pub async fn run_until_shutdown(&self) -> Result<()> {
        self.run_pool(1).await
    }

    pub async fn run_pool(&self, concurrency: usize) -> Result<()> {
        self.run_pool_inner(concurrency, None).await
    }

    async fn run_worker_loop(&self, opts: WorkerLoopOptions<'_>) {
        let WorkerLoopOptions {
            worker_id,
            shutdown,
            shutdown_notify,
            jobs_processed,
            started_instant,
            max_time,
            max_memory_bytes,
            max_jobs,
            cancel_poll_on_stop,
        } = opts;
        while !shutdown.load(Ordering::Acquire) {
            if let Some(time_limit) = max_time {
                if started_instant.elapsed() >= time_limit {
                    tracing::info!(?worker_id, elapsed = ?started_instant.elapsed(), ?time_limit, "Worker reached max_time limit. Exiting...");
                    shutdown.store(true, Ordering::Release);
                    shutdown_notify.notify_waiters();
                    break;
                }
            }
            if let Some(mem_limit) = max_memory_bytes {
                if let Some(mem) = current_process_memory_bytes() {
                    if mem >= mem_limit {
                        tracing::warn!(?worker_id, current_mb = mem / 1024 / 1024, max_mb = mem_limit / 1024 / 1024, "Worker exceeded memory limit. Exiting...");
                        shutdown.store(true, Ordering::Release);
                        shutdown_notify.notify_waiters();
                        break;
                    }
                }
            }
            if self.is_paused() {
                tokio::select! {
                    _ = tokio::time::sleep(self.sleep_interval) => {}
                    _ = shutdown_notify.notified() => break,
                }
                continue;
            }
            let _ = cancel_poll_on_stop;
            let job_res = self.process_next().await;
            match job_res {
                Ok(true) => {
                    let count = jobs_processed.fetch_add(1, Ordering::SeqCst) + 1;
                    if let Some(limit) = max_jobs {
                        if count >= limit {
                            tracing::info!(?worker_id, jobs = count, limit, "Worker reached max_jobs limit. Exiting...");
                            shutdown.store(true, Ordering::Release);
                            shutdown_notify.notify_waiters();
                            break;
                        }
                    }
                    if cancel_poll_on_stop && shutdown.load(Ordering::Acquire) {
                        break;
                    }
                    continue;
                }
                Ok(false) => {
                    tokio::select! {
                        _ = tokio::time::sleep(self.sleep_interval) => {}
                        _ = shutdown_notify.notified() => break,
                    }
                }
                Err(err) => {
                    tracing::warn!(?worker_id, error = %err, "Worker encountered error, backing off");
                    let count = jobs_processed.fetch_add(1, Ordering::SeqCst) + 1;
                    if let Some(limit) = max_jobs {
                        if count >= limit {
                            tracing::info!(?worker_id, jobs = count, limit, "Worker reached max_jobs limit after error. Exiting...");
                            shutdown.store(true, Ordering::Release);
                            shutdown_notify.notify_waiters();
                            break;
                        }
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(self.sleep_interval) => {}
                        _ = shutdown_notify.notified() => break,
                    }
                }
            }
        }
    }

    async fn run_pool_inner(
        &self,
        concurrency: usize,
        external_stop: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Result<()> {
        let concurrency = concurrency.max(1);
        let started_at_ms = now_unix_millis();
        let restart_file = self.restart_file.clone();

        if concurrency == 1 {
            tracing::info!("Queue worker daemon running (Ctrl+C / SIGTERM / `syathir queue restart` to stop)...");
            let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let shutdown_notify = Arc::new(tokio::sync::Notify::new());
            let shutdown_clone = shutdown.clone();
            let notify_clone = shutdown_notify.clone();
            let stop_listener = tokio::spawn(async move {
                let reason = wait_for_stop(restart_file, started_at_ms, external_stop).await;
                tracing::info!(reason, "Stop signal received. Finishing current job, then shutting down...");
                shutdown_clone.store(true, Ordering::Release);
                notify_clone.notify_waiters();
            });

            let jobs_processed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let started_instant = std::time::Instant::now();

            self.run_worker_loop(WorkerLoopOptions {
                worker_id: None,
                shutdown: &shutdown,
                shutdown_notify: &shutdown_notify,
                jobs_processed: &jobs_processed,
                started_instant,
                max_time: self.max_time,
                max_memory_bytes: self.max_memory_bytes,
                max_jobs: self.max_jobs,
                cancel_poll_on_stop: true,
            })
            .await;

            stop_listener.abort();
            tracing::info!("Queue worker stopped gracefully.");
            return Ok(());
        }

        tracing::info!(concurrency, "Queue worker pool starting (Ctrl+C / SIGTERM / `syathir queue restart` to stop)...");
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
            let lease_hb = self.lease_heartbeat_interval;
            let pause_file = self.pause_file.clone();
            let alert_sinks = self.alert_sinks.clone();
            let drain_timeout = self.drain_timeout;
            let stop_flag = shutdown.clone();
            let notify = shutdown_notify.clone();
            let jobs_counter = jobs_processed.clone();
            set.spawn(async move {
                let mut worker = Worker::new(queue)
                    .with_sleep_interval(sleep_interval)
                    .with_lease_heartbeat_interval(lease_hb)
                    .with_drain_timeout(drain_timeout)
                    .without_restart_signal();
                for sink in alert_sinks {
                    worker = worker.with_alert_sink(sink);
                }
                if let Some(timeout) = job_timeout {
                    worker = worker.with_job_timeout(timeout);
                }
                if let Some(pause) = pause_file {
                    worker = worker.with_pause_signal_file(pause);
                } else {
                    worker = worker.without_pause_signal();
                }
                tracing::debug!(worker_id = id, "Worker pool task started");
                worker
                    .run_worker_loop(WorkerLoopOptions {
                        worker_id: Some(id),
                        shutdown: &stop_flag,
                        shutdown_notify: &notify,
                        jobs_processed: &jobs_counter,
                        started_instant,
                        max_time,
                        max_memory_bytes,
                        max_jobs,
                        cancel_poll_on_stop: false,
                    })
                    .await;
            });
        }

        let stop_reason: Option<&'static str> = tokio::select! {
            reason = wait_for_stop(restart_file, started_at_ms, external_stop) => Some(reason),
            _ = async {
                while set.join_next().await.is_some() {}
            } => None,
        };

        if let Some(reason) = stop_reason {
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
        }
        tracing::info!("Queue worker pool stopped gracefully.");
        Ok(())
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PoolSnapshot {
    pub name: String,
    pub concurrency: usize,
    pub state: String,
    pub restarts: usize,
}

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

pub struct WorkerSupervisor {
    pools: Vec<WorkerPoolConfig>,
    registry: SupervisorRegistry,
    alert_sinks: Vec<Arc<dyn ScheduleAlertSink>>,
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
            alert_sinks: Vec::new(),
        }
    }

    pub fn with_alert_sink(mut self, sink: Arc<dyn ScheduleAlertSink>) -> Self {
        self.alert_sinks.push(sink);
        self
    }

    pub fn add_pool(
        mut self,
        name: impl Into<String>,
        worker: Worker,
        concurrency: usize,
    ) -> Self {
        self.pools.push(WorkerPoolConfig::new(name, worker, concurrency));
        self
    }

    pub fn add_pool_config(mut self, config: WorkerPoolConfig) -> Self {
        self.pools.push(config);
        self
    }

    pub fn registry(&self) -> SupervisorRegistry {
        self.registry.clone()
    }

    pub async fn run_until<F>(self, shutdown: F) -> Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let stop_tx_shutdown = stop_tx.clone();
        tokio::spawn(async move {
            shutdown.await;
            let _ = stop_tx_shutdown.send(true);
        });

        let supervisor_sinks = self.alert_sinks.clone();
        let mut handles = Vec::with_capacity(self.pools.len());
        for pool in self.pools {
            let reg = self.registry.clone();
            let pool_sinks = supervisor_sinks.clone();
            let mut rx = stop_rx.clone();
            reg.upsert(PoolSnapshot {
                name: pool.name.clone(),
                concurrency: pool.concurrency,
                state: "running".to_string(),
                restarts: 0,
            });

            let handle = tokio::spawn(async move {
                let mut restarts = 0usize;
                loop {
                    if *rx.borrow() {
                        reg.upsert(PoolSnapshot {
                            name: pool.name.clone(),
                            concurrency: pool.concurrency,
                            state: "stopped".to_string(),
                            restarts,
                        });
                        break;
                    }
                    let worker_clone = pool.worker.clone();
                    let concurrency = pool.concurrency;
                    let drain_timeout = pool.worker.drain_timeout;
                    let child_stop_rx = rx.clone();
                    let mut child = tokio::spawn(async move {
                        worker_clone.run_pool_inner(concurrency, Some(child_stop_rx)).await
                    });

                    let stop_signal = async {
                        if *rx.borrow() {
                            return;
                        }
                        while rx.changed().await.is_ok() {
                            if *rx.borrow() {
                                return;
                            }
                        }
                    };

                    tokio::select! {
                        _ = stop_signal => {

                            if tokio::time::timeout(drain_timeout, &mut child).await.is_err() {
                                tracing::warn!(
                                    pool = %pool.name,
                                    ?drain_timeout,
                                    "Worker pool did not drain within timeout — aborting"
                                );
                                child.abort();
                            }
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
                                        let ev = AlertEvent::from_params(AlertEventParams {
                                            source: AlertSource::Worker,
                                            kind: AlertKind::WorkerPoolExited,
                                            severity: AlertSeverity::Critical,
                                            task_or_job: pool.name.clone(),
                                            attempt: restarts as u32,
                                            max_attempts: pool.max_restarts as u32,
                                            message: format!("Worker pool '{}' exceeded max_restarts after error: {e}", pool.name),
                                            traceparent: None,
                                        });
                                        dispatch_alerts(&pool_sinks, &ev).await;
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
                                        let ev = AlertEvent::from_params(AlertEventParams {
                                            source: AlertSource::Worker,
                                            kind: AlertKind::WorkerPoolExited,
                                            severity: AlertSeverity::Critical,
                                            task_or_job: pool.name.clone(),
                                            attempt: restarts as u32,
                                            max_attempts: pool.max_restarts as u32,
                                            message: format!("Worker pool '{}' panicked and exceeded max_restarts: {join_err}", pool.name),
                                            traceparent: None,
                                        });
                                        dispatch_alerts(&pool_sinks, &ev).await;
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

        assert!(!restart_requested_since(&marker, 0));

        let started = now_unix_millis();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let ts = signal_queue_restart(&marker).unwrap();
        assert!(ts > started);
        assert!(restart_requested_since(&marker, started));

        assert!(!restart_requested_since(&marker, ts));

        std::fs::write(&marker, "not-a-number").unwrap();
        assert!(!restart_requested_since(&marker, 0));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pause_and_resume_signal_lifecycle() {
        let dir = std::env::temp_dir().join(format!("syathir_qp_{}", now_unix_millis()));
        let marker = dir.join("framework/queue-pause");

        assert!(!is_queue_paused(&marker));

        signal_queue_pause(&marker).unwrap();
        assert!(is_queue_paused(&marker));

        let queue = Arc::new(crate::queue::drivers::memory::MemoryQueue::new());
        let worker = Worker::new(queue).with_pause_signal_file(&marker);
        assert!(worker.is_paused());

        let resumed = signal_queue_resume(&marker).unwrap();
        assert!(resumed);
        assert!(!is_queue_paused(&marker));
        assert!(!worker.is_paused());

        let resumed_again = signal_queue_resume(&marker).unwrap();
        assert!(!resumed_again);

        let _ = std::fs::remove_dir_all(&dir);
    }

    struct DummyJob(pub usize);
    #[async_trait::async_trait]
    impl crate::queue::traits::Job for DummyJob {
        async fn handle(&self) -> Result<()> {
            let _ = self.0;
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

        let worker = Worker::new(queue.clone())
            .with_sleep_interval(std::time::Duration::from_millis(10))
            .without_restart_signal()
            .with_drain_timeout(std::time::Duration::from_secs(5))
            .with_max_jobs(3);

        worker.run_pool(1).await.unwrap();

        assert_eq!(queue.len().await, 2);
    }

    struct PanickingJob;
    #[async_trait::async_trait]
    impl crate::queue::traits::Job for PanickingJob {
        async fn handle(&self) -> Result<()> {
            panic!("boom inside job");
        }
        fn job_name(&self) -> &str {
            "panicking_job"
        }
    }

    #[tokio::test]
    async fn panicking_job_is_caught_and_does_not_kill_worker() {
        let queue = Arc::new(crate::queue::drivers::memory::MemoryQueue::new());
        queue.push(Box::new(PanickingJob)).await.unwrap();
        queue.push(Box::new(DummyJob(1))).await.unwrap();

        let worker = Worker::new(queue.clone()).without_restart_signal();

        let err = worker.process_next().await.unwrap_err();
        assert!(
            matches!(&err, SyathirError::Internal(msg) if msg.contains("Job panicked")),
            "expected Internal panic error, got: {err:?}"
        );

        assert!(worker.process_next().await.unwrap());
        assert_eq!(queue.len().await, 0);
    }

    #[tokio::test]
    async fn worker_pool_concurrency_gt_1_exits_when_max_jobs_reached() {
        let queue = Arc::new(crate::queue::drivers::memory::MemoryQueue::new());
        for i in 0..6 {
            queue.push(Box::new(DummyJob(i))).await.unwrap();
        }

        let worker = Worker::new(queue.clone())
            .with_sleep_interval(std::time::Duration::from_millis(5))
            .without_restart_signal()
            .without_pause_signal()
            .with_drain_timeout(std::time::Duration::from_secs(2))
            .with_max_jobs(3);

        let res = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            worker.run_pool(2),
        )
        .await;
        assert!(res.is_ok(), "run_pool(2) hung instead of exiting on max_jobs");
        res.unwrap().unwrap();
        assert!(queue.len().await <= 3);
    }

    struct SlowCompletionJob {
        started: Arc<tokio::sync::Notify>,
        completed: Arc<std::sync::atomic::AtomicBool>,
    }
    #[async_trait::async_trait]
    impl crate::queue::traits::Job for SlowCompletionJob {
        async fn handle(&self) -> Result<()> {
            self.started.notify_one();
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            self.completed.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn supervisor_drains_in_flight_job_before_stopping() {
        let queue = Arc::new(crate::queue::drivers::memory::MemoryQueue::new());
        let started = Arc::new(tokio::sync::Notify::new());
        let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));

        queue
            .push(Box::new(SlowCompletionJob {
                started: started.clone(),
                completed: completed.clone(),
            }))
            .await
            .unwrap();

        let worker = Worker::new(queue.clone())
            .with_sleep_interval(std::time::Duration::from_millis(5))
            .without_restart_signal()
            .without_pause_signal()
            .with_drain_timeout(std::time::Duration::from_secs(2));

        let supervisor = WorkerSupervisor::new().add_pool("slow", worker, 2);
        let started_wait = started.clone();
        supervisor
            .run_until(async move {
                started_wait.notified().await;
            })
            .await
            .unwrap();

        assert!(
            completed.load(Ordering::SeqCst),
            "in-flight job should finish draining instead of being immediately aborted"
        );
    }
}
