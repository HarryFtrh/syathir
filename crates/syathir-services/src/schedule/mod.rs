//! Task scheduler — cron + fluent helpers + CLI-friendly registry.


use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::Local;
use cron::Schedule as CronSchedule;
use syathir_core::{Result, SyathirError};
use tokio::sync::{Mutex, RwLock};
use tokio::time::sleep;

pub type BoxFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

pub type JobFn = Arc<dyn Fn() -> BoxFuture + Send + Sync>;

pub type HookFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
pub type HookFn = Arc<dyn Fn() -> HookFuture + Send + Sync>;
pub type ErrorHookFn = Arc<dyn Fn(String) -> HookFuture + Send + Sync>;

/// Pluggable driver for distributed scheduler mutual exclusion (e.g. multi-server / multi-container).
#[async_trait]
pub trait ScheduleLockDriver: Send + Sync {
    /// Try acquiring the lock for key with a TTL. Returns `true` if acquired, `false` otherwise.
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool>;
    /// Release the lock for key.
    async fn release(&self, key: &str) -> Result<()>;
}

/// In-memory schedule lock driver suitable for single instances, testing, and fallback.
#[derive(Default, Clone)]
pub struct InMemoryScheduleLockDriver {
    locks: Arc<Mutex<HashMap<String, Instant>>>,
}

impl InMemoryScheduleLockDriver {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl ScheduleLockDriver for InMemoryScheduleLockDriver {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool> {
        let mut map = self.locks.lock().await;
        let now = Instant::now();
        map.retain(|_, exp| *exp > now);
        if let Some(exp) = map.get(key) {
            if now < *exp {
                return Ok(false);
            }
        }
        map.insert(key.to_string(), now + ttl);
        Ok(true)
    }

    async fn release(&self, key: &str) -> Result<()> {
        let mut map = self.locks.lock().await;
        map.remove(key);
        Ok(())
    }
}

#[cfg(feature = "redis-schedule")]
/// Redis distributed schedule lock driver using atomic `SET NX PX`.
#[derive(Clone)]
pub struct RedisScheduleLockDriver {
    client: redis::Client,
    prefix: String,
    owner_id: String,
}

#[cfg(feature = "redis-schedule")]
impl RedisScheduleLockDriver {
    pub fn new(client: redis::Client) -> Self {
        Self {
            client,
            prefix: "syathir:schedule:lock:".to_string(),
            owner_id: uuid::Uuid::new_v4().to_string(),
        }
    }

    /// Connect a Redis distributed schedule lock driver directly from a Redis URL.
    pub fn from_url(url: &str) -> Result<Self> {
        let client = redis::Client::open(url)
            .map_err(|e| SyathirError::Config(format!("Invalid Redis schedule lock URL: {e}")))?;
        Ok(Self::new(client))
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    pub fn with_owner_id(mut self, owner_id: impl Into<String>) -> Self {
        self.owner_id = owner_id.into();
        self
    }
}

#[cfg(feature = "redis-schedule")]
#[async_trait]
impl ScheduleLockDriver for RedisScheduleLockDriver {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis schedule lock connection error: {e}")))?;

        let redis_key = format!("{}{key}", self.prefix);
        let ttl_ms = ttl.as_millis().max(1) as u64;

        let res: Option<String> = redis::cmd("SET")
            .arg(&redis_key)
            .arg(&self.owner_id)
            .arg("NX")
            .arg("PX")
            .arg(ttl_ms)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis schedule lock acquire error: {e}")))?;

        Ok(res.as_deref() == Some("OK"))
    }

    async fn release(&self, key: &str) -> Result<()> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis schedule lock connection error: {e}")))?;

        let redis_key = format!("{}{key}", self.prefix);
        // Atomic compare-and-delete: only delete if this instance still owns the lock.
        let script = redis::Script::new(
            r#"
            if redis.call("GET", KEYS[1]) == ARGV[1] then
                return redis.call("DEL", KEYS[1])
            else
                return 0
            end
            "#,
        );
        let _: i64 = script
            .key(&redis_key)
            .arg(&self.owner_id)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis schedule lock release error: {e}")))?;

        Ok(())
    }
}

#[cfg(feature = "database-schedule")]
pub const DEFAULT_SCHEDULE_LOCKS_TABLE: &str = "schedule_locks";

#[cfg(feature = "database-schedule")]
/// Database distributed schedule lock driver via Syathir ORM.
#[derive(Clone)]
pub struct DatabaseScheduleLockDriver {
    db: syathir_orm::DatabaseConnection,
    table_name: String,
    owner_id: String,
}

#[cfg(feature = "database-schedule")]
impl DatabaseScheduleLockDriver {
    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db,
            table_name: DEFAULT_SCHEDULE_LOCKS_TABLE.to_string(),
            owner_id: syathir_core::UuidV7::new().to_string(),
        }
    }

    /// Construct directly from a [`syathir_orm::Db`] handle.
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table_name = table.into();
        self
    }

    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                lock_key VARCHAR(255) PRIMARY KEY,
                owner VARCHAR(255) NOT NULL,
                expires_at_ms BIGINT NOT NULL
            )"
        );
        self.db
            .execute(Statement::from_string(backend, sql))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to create {table} table: {e}")))?;
        Ok(())
    }
}

#[cfg(feature = "database-schedule")]
#[async_trait]
impl ScheduleLockDriver for DatabaseScheduleLockDriver {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;
        let now_ms = syathir_core::current_timestamp_ms();
        let expires_at_ms = now_ms + ttl.as_millis() as i64;

        // Clean expired lock for this key
        let del_sql = if pg {
            format!("DELETE FROM {table} WHERE lock_key = $1 AND expires_at_ms <= $2")
        } else {
            format!("DELETE FROM {table} WHERE lock_key = ? AND expires_at_ms <= ?")
        };
        let _ = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &del_sql,
                [key.to_string().into(), now_ms.into()],
            ))
            .await;

        // Atomic conflict-safe lock insert (real DB errors propagate cleanly)
        let ins_sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "INSERT INTO {table} (lock_key, owner, expires_at_ms) VALUES ($1, $2, $3) ON CONFLICT (lock_key) DO NOTHING"
            ),
            syathir_orm::DatabaseBackend::Sqlite => format!(
                "INSERT INTO {table} (lock_key, owner, expires_at_ms) VALUES (?, ?, ?) ON CONFLICT (lock_key) DO NOTHING"
            ),
            syathir_orm::DatabaseBackend::MySql => format!(
                "INSERT IGNORE INTO {table} (lock_key, owner, expires_at_ms) VALUES (?, ?, ?)"
            ),
        };

        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &ins_sql,
                [
                    key.to_string().into(),
                    self.owner_id.clone().into(),
                    expires_at_ms.into(),
                ],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to acquire schedule lock: {e}")))?;

        Ok(res.rows_affected() > 0)
    }

    async fn release(&self, key: &str) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let del_sql = if pg {
            format!("DELETE FROM {table} WHERE lock_key = $1 AND owner = $2")
        } else {
            format!("DELETE FROM {table} WHERE lock_key = ? AND owner = ?")
        };

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                &del_sql,
                [key.to_string().into(), self.owner_id.clone().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to release schedule lock: {e}")))?;

        Ok(())
    }
}

#[derive(Clone)]
pub enum Trigger {
    /// 5-field cron: `min hour day month weekday` (seconds auto-prefixed)
    Cron(String),
    Every(Duration),
}

#[derive(Clone)]
pub struct Task {
    pub name: String,
    pub trigger: Trigger,
    job: JobFn,
    pub without_overlapping: bool,
    pub on_one_server: bool,
    pub lock_ttl: Duration,
    pub timezone_offset_secs: Option<i32>,
    lock_driver: Option<Arc<dyn ScheduleLockDriver>>,
    running: Arc<Mutex<()>>,
    last_run_instant: Arc<RwLock<Option<Instant>>>,
    last_run_minute: Arc<RwLock<Option<i64>>>,
    on_success: Option<HookFn>,
    on_failure: Option<ErrorHookFn>,
}

static DEFAULT_PROCESS_LOCK_DRIVER: std::sync::OnceLock<Arc<dyn ScheduleLockDriver>> =
    std::sync::OnceLock::new();

fn default_process_lock_driver() -> Arc<dyn ScheduleLockDriver> {
    DEFAULT_PROCESS_LOCK_DRIVER
        .get_or_init(|| Arc::new(InMemoryScheduleLockDriver::new()))
        .clone()
}

impl Task {
    pub fn cron(name: impl Into<String>, expr: impl Into<String>, job: JobFn) -> Self {
        Self {
            name: name.into(),
            trigger: Trigger::Cron(expr.into()),
            job,
            without_overlapping: false,
            on_one_server: false,
            lock_ttl: Duration::from_secs(300),
            timezone_offset_secs: None,
            lock_driver: None,
            running: Arc::new(Mutex::new(())),
            last_run_instant: Arc::new(RwLock::new(None)),
            last_run_minute: Arc::new(RwLock::new(None)),
            on_success: None,
            on_failure: None,
        }
    }

    pub fn every(name: impl Into<String>, every: Duration, job: JobFn) -> Self {
        Self {
            name: name.into(),
            trigger: Trigger::Every(every),
            job,
            without_overlapping: false,
            on_one_server: false,
            lock_ttl: Duration::from_secs(300),
            timezone_offset_secs: None,
            lock_driver: None,
            running: Arc::new(Mutex::new(())),
            last_run_instant: Arc::new(RwLock::new(None)),
            last_run_minute: Arc::new(RwLock::new(None)),
            on_success: None,
            on_failure: None,
        }
    }

    /// Create a task scheduled to run every minute (`* * * * *`).
    pub fn every_minute(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, every_minute(), job)
    }

    /// Create a task scheduled to run once every hour at minute 0 (`0 * * * *`).
    pub fn hourly(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, hourly(), job)
    }

    /// Create a task scheduled to run once every day at midnight (`0 0 * * *`).
    pub fn daily(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, daily(), job)
    }

    /// Create a task scheduled to run once every day at a specific hour and minute.
    pub fn daily_at(name: impl Into<String>, hour: u32, minute: u32, job: JobFn) -> Self {
        Self::cron(name, daily_at(hour, minute), job)
    }

    /// Create a task scheduled to run once every week on Sunday at midnight (`0 0 * * 0`).
    pub fn weekly(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, weekly(), job)
    }

    /// Create a task scheduled to run once every month on the 1st at midnight (`0 0 1 * *`).
    pub fn monthly(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, monthly(), job)
    }

    /// Create a task scheduled to run on weekdays (Monday-Friday) at midnight (`0 0 * * 1-5`).
    pub fn weekdays(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, weekdays(), job)
    }

    /// Create a task scheduled to run on weekends (Saturday-Sunday) at midnight (`0 0 * * 6,0`).
    pub fn weekends(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, weekends(), job)
    }

    pub fn without_overlapping(mut self) -> Self {
        self.without_overlapping = true;
        self
    }

    /// Guarantee that this task only executes on a single cluster node at any scheduled run time.
    pub fn on_one_server(mut self) -> Self {
        self.on_one_server = true;
        self
    }

    /// Set a custom distributed lock driver for this specific task.
    pub fn with_lock_driver(mut self, driver: Arc<dyn ScheduleLockDriver>) -> Self {
        self.lock_driver = Some(driver);
        self
    }

    /// Set the lease/lock expiration TTL when running `on_one_server` (default: 300s).
    pub fn with_lock_ttl(mut self, ttl: Duration) -> Self {
        self.lock_ttl = ttl;
        self
    }

    /// Register an async callback executed when the scheduled task finishes successfully.
    pub fn on_success<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_success = Some(Arc::new(move || Box::pin(f())));
        self
    }

    /// Register an async callback executed when the scheduled task fails, receiving the error message.
    pub fn on_failure<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_failure = Some(Arc::new(move |err: String| Box::pin(f(err))));
        self
    }

    /// Set a custom timezone offset in seconds (e.g. +7 hours for Asia/Jakarta = 7 * 3600 = 25200).
    pub fn with_timezone_offset(mut self, offset_secs: i32) -> Self {
        self.timezone_offset_secs = Some(offset_secs);
        self
    }

    /// Force this scheduled task to evaluate against UTC (offset 0).
    pub fn utc(mut self) -> Self {
        self.timezone_offset_secs = Some(0);
        self
    }

    fn current_minute(&self) -> i64 {
        match self.timezone_offset_secs {
            Some(offset) => (chrono::Utc::now().timestamp() + offset as i64) / 60,
            None => {
                use chrono::Offset;
                let now = Local::now();
                (now.timestamp() + now.offset().fix().local_minus_utc() as i64) / 60
            }
        }
    }

    /// Check if this task is due to run right now.
    pub async fn is_due(&self) -> Result<bool> {
        match &self.trigger {
            Trigger::Every(duration) => {
                let last = *self.last_run_instant.read().await;
                match last {
                    None => Ok(true),
                    Some(inst) => Ok(inst.elapsed() >= *duration),
                }
            }
            Trigger::Cron(expr) => {
                let current_minute = self.current_minute();
                let last = *self.last_run_minute.read().await;
                if last == Some(current_minute) {
                    return Ok(false);
                }
                cron_matches_current_minute(expr, self.timezone_offset_secs)
            }
        }
    }

    pub async fn fire(&self) -> Result<bool> {
        let current_minute = self.current_minute();
        if let Trigger::Cron(_) = self.trigger {
            if *self.last_run_minute.read().await == Some(current_minute) {
                return Ok(false);
            }
        }

        if self.on_one_server {
            let driver: Arc<dyn ScheduleLockDriver> = match &self.lock_driver {
                Some(d) => d.clone(),
                None => {
                    tracing::warn!(
                        task = %self.name,
                        "Task is configured with on_one_server() without an explicit distributed ScheduleLockDriver; using process-local lock driver"
                    );
                    default_process_lock_driver()
                }
            };

            // 1. Acquire time-slot lock (prevents a second node that polls slightly later in the
            //    same cron minute or interval window from re-running a task that already finished).
            let (slot_key, slot_ttl) = match &self.trigger {
                Trigger::Cron(_) => (
                    format!("schedule:slot:{}:min:{current_minute}", self.name),
                    Duration::from_secs(65).max(self.lock_ttl),
                ),
                Trigger::Every(interval) => {
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as u64;
                    let interval_ms = (interval.as_millis() as u64).max(1);
                    let bucket = now_ms / interval_ms;
                    (
                        format!("schedule:slot:{}:iv:{bucket}", self.name),
                        *interval,
                    )
                }
            };

            if !driver.acquire(&slot_key, slot_ttl).await? {
                if let Trigger::Cron(_) = self.trigger {
                    *self.last_run_minute.write().await = Some(current_minute);
                }
                *self.last_run_instant.write().await = Some(Instant::now());
                tracing::info!(
                    task = %self.name,
                    "task execution skipped: time slot already claimed by another cluster node"
                );
                return Ok(false);
            }

            // 2. Acquire active-execution lock (prevents overlapping runs across cluster nodes if
            //    a previous run is still executing with `lock_ttl`).
            let exec_key = format!("schedule:exec:{}", self.name);
            if !driver.acquire(&exec_key, self.lock_ttl).await? {
                let _ = driver.release(&slot_key).await;
                tracing::info!(
                    task = %self.name,
                    "task execution skipped: previous execution still active on another cluster node"
                );
                return Ok(false);
            }

            let res = self.execute_job(current_minute).await;
            let _ = driver.release(&exec_key).await;
            // Retain the time-slot lock (`slot_key`) for the remainder of the scheduled window
            // regardless of whether the job succeeded or failed. This prevents duplicate execution
            // storms across cluster nodes in the same scheduled minute when a task encounters an error.
            return res;
        }

        self.execute_job(current_minute).await
    }

    async fn execute_job(&self, current_minute: i64) -> Result<bool> {
        let (success_hook, failure_hook) = (self.on_success.clone(), self.on_failure.clone());
        if self.without_overlapping {
            let Ok(_guard) = self.running.try_lock() else {
                tracing::warn!(task = %self.name, "task execution skipped: previous run still active");
                return Ok(false);
            };
            if let Trigger::Cron(_) = self.trigger {
                *self.last_run_minute.write().await = Some(current_minute);
            }
            *self.last_run_instant.write().await = Some(Instant::now());
            match (self.job)().await {
                Ok(()) => {
                    if let Some(hook) = success_hook {
                        hook().await;
                    }
                    Ok(true)
                }
                Err(e) => {
                    if let Some(hook) = failure_hook {
                        hook(e.to_string()).await;
                    }
                    Err(e)
                }
            }
        } else {
            if let Trigger::Cron(_) = self.trigger {
                *self.last_run_minute.write().await = Some(current_minute);
            }
            *self.last_run_instant.write().await = Some(Instant::now());
            match (self.job)().await {
                Ok(()) => {
                    if let Some(hook) = success_hook {
                        hook().await;
                    }
                    Ok(true)
                }
                Err(e) => {
                    if let Some(hook) = failure_hook {
                        hook(e.to_string()).await;
                    }
                    Err(e)
                }
            }
        }
    }
}

pub fn job<F, Fut>(f: F) -> JobFn
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    Arc::new(move || Box::pin(f()))
}

/// Default sleep duration when scheduler has no tasks registered (10s).
pub const DEFAULT_EMPTY_SCHEDULE_INTERVAL: Duration = Duration::from_secs(10);
/// Maximum sleep interval ceiling before scheduler wakes up to re-evaluate cron triggers (60s).
pub const DEFAULT_MAX_SCHEDULE_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Default, Clone)]
pub struct Schedule {
    tasks: Vec<Task>,
    lock_driver: Option<Arc<dyn ScheduleLockDriver>>,
}

impl Schedule {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a distributed lock driver for the entire scheduler (auto-inherited by on_one_server tasks).
    pub fn with_lock_driver(mut self, driver: Arc<dyn ScheduleLockDriver>) -> Self {
        self.lock_driver = Some(driver.clone());
        for task in &mut self.tasks {
            if task.lock_driver.is_none() {
                task.lock_driver = Some(driver.clone());
            }
        }
        self
    }

    pub fn task(mut self, mut task: Task) -> Self {
        if task.lock_driver.is_none() && self.lock_driver.is_some() {
            task.lock_driver = self.lock_driver.clone();
        }
        self.tasks.push(task);
        self
    }

    /// Register a task scheduled to run every minute.
    pub fn every_minute(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::every_minute(name, job))
    }

    /// Register a task scheduled to run hourly.
    pub fn hourly(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::hourly(name, job))
    }

    /// Register a task scheduled to run daily at midnight.
    pub fn daily(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::daily(name, job))
    }

    /// Register a task scheduled to run daily at a specific time.
    pub fn daily_at(self, name: impl Into<String>, hour: u32, minute: u32, job: JobFn) -> Self {
        self.task(Task::daily_at(name, hour, minute, job))
    }

    /// Register a task scheduled to run weekly.
    pub fn weekly(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::weekly(name, job))
    }

    /// Register a task scheduled to run monthly.
    pub fn monthly(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::monthly(name, job))
    }

    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    pub fn describe(&self) -> Vec<(String, String)> {
        self.tasks
            .iter()
            .map(|t| {
                let trig = match &t.trigger {
                    Trigger::Cron(c) => format!("cron:{c}"),
                    Trigger::Every(d) => format!("every:{}s", d.as_secs()),
                };
                (t.name.clone(), trig)
            })
            .collect()
    }

    /// Run tasks that are due right now (cron minute match / interval elapsed).
    pub async fn run_due(&self) -> Result<Vec<String>> {
        let mut ran = Vec::new();
        for task in &self.tasks {
            match task.is_due().await {
                Ok(true) => match task.fire().await {
                    Ok(true) => ran.push(task.name.clone()),
                    Ok(false) => {}
                    Err(err) => {
                        tracing::error!(task = %task.name, error = %err, "Scheduled task execution failed during run_due");
                    }
                },
                Ok(false) => {}
                Err(err) => {
                    tracing::error!(task = %task.name, error = %err, "Failed to evaluate schedule due state");
                }
            }
        }
        Ok(ran)
    }

    pub async fn run_all(&self) -> Result<Vec<String>> {
        let mut ran = Vec::new();
        for task in &self.tasks {
            match task.fire().await {
                Ok(true) => ran.push(task.name.clone()),
                Ok(false) => {}
                Err(err) => {
                    tracing::error!(task = %task.name, error = %err, "Scheduled task execution failed during run_all");
                }
            }
        }
        Ok(ran)
    }

    /// Sleep-loop for scheduled tasks (evaluates interval and cron tasks, calculating optimal sleep wait).
    pub async fn spin_intervals(&self) -> Result<()> {
        use chrono::Timelike;

        loop {
            if self.tasks.is_empty() {
                sleep(DEFAULT_EMPTY_SCHEDULE_INTERVAL).await;
                continue;
            }

            let mut min_wait = DEFAULT_MAX_SCHEDULE_INTERVAL;
            for task in &self.tasks {
                match task.is_due().await {
                    Ok(true) => {
                        let task_clone = task.clone();
                        tokio::spawn(async move {
                            if let Err(err) = task_clone.fire().await {
                                tracing::error!(task = %task_clone.name, error = %err, "Scheduled task execution failed");
                            }
                        });
                    }
                    Ok(false) => {}
                    Err(err) => {
                        tracing::error!(task = %task.name, error = %err, "Failed to evaluate schedule due state");
                    }
                }
                match &task.trigger {
                    Trigger::Every(d) => {
                        let remaining = match *task.last_run_instant.read().await {
                            Some(last) => d.saturating_sub(last.elapsed()),
                            None => Duration::ZERO,
                        };
                        min_wait = min_wait.min(remaining.max(Duration::from_millis(50)));
                    }
                    Trigger::Cron(_) => {
                        let now = chrono::Utc::now();
                        let secs_left = 60u64.saturating_sub(now.second() as u64).max(1);
                        min_wait = min_wait.min(Duration::from_secs(secs_left));
                    }
                }
            }
            sleep(min_wait).await;
        }
    }
}

fn get_or_parse_cron_schedule(expr: &str) -> Result<CronSchedule> {
    use std::sync::RwLock;
    static CACHE: std::sync::OnceLock<RwLock<std::collections::HashMap<String, CronSchedule>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(std::collections::HashMap::new()));

    if let Ok(read_guard) = cache.read() {
        if let Some(sched) = read_guard.get(expr) {
            return Ok(sched.clone());
        }
    }

    let with_secs = if expr.split_whitespace().count() == 5 {
        format!("0 {expr}")
    } else {
        expr.to_string()
    };
    let schedule: CronSchedule = with_secs
        .parse()
        .map_err(|e| SyathirError::Config(format!("invalid cron `{expr}`: {e}")))?;

    const MAX_CRON_CACHE_ENTRIES: usize = 1_024;
    if let Ok(mut write_guard) = cache.write() {
        if write_guard.len() >= MAX_CRON_CACHE_ENTRIES && !write_guard.contains_key(expr) {
            write_guard.clear();
        }
        write_guard.insert(expr.to_string(), schedule.clone());
    }

    Ok(schedule)
}

fn cron_matches_current_minute(expr: &str, offset_secs: Option<i32>) -> Result<bool> {
    use chrono::{Duration as ChronoDuration, Timelike};

    let schedule = get_or_parse_cron_schedule(expr)?;

    if let Some(offset) = offset_secs {
        let tz = chrono::FixedOffset::east_opt(offset)
            .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
        let now = chrono::Utc::now().with_timezone(&tz);
        let start_of_minute = now
            .with_second(0)
            .and_then(|t| t.with_nanosecond(0))
            .unwrap_or(now);
        let from = start_of_minute - ChronoDuration::seconds(1);
        let end_of_minute = start_of_minute + ChronoDuration::seconds(59);

        Ok(schedule
            .after(&from)
            .next()
            .is_some_and(|t| t <= end_of_minute))
    } else {
        let now = Local::now();
        let start_of_minute = now
            .with_second(0)
            .and_then(|t| t.with_nanosecond(0))
            .unwrap_or(now);
        let from = start_of_minute - ChronoDuration::seconds(1);
        let end_of_minute = start_of_minute + ChronoDuration::seconds(59);

        Ok(schedule
            .after(&from)
            .next()
            .is_some_and(|t| t <= end_of_minute))
    }
}

pub fn daily() -> String {
    "0 0 * * *".into()
}

pub fn daily_at(hour: u32, minute: u32) -> String {
    format!("{minute} {hour} * * *")
}

pub fn hourly() -> String {
    "0 * * * *".into()
}

pub fn every_minute() -> String {
    "* * * * *".into()
}

pub fn weekly() -> String {
    "0 0 * * 0".into()
}

pub fn monthly() -> String {
    "0 0 1 * *".into()
}

pub fn weekdays() -> String {
    "0 0 * * 1-5".into()
}

pub fn weekends() -> String {
    "0 0 * * 6,0".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn run_all_fires_jobs() {
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let schedule = Schedule::new().task(Task::every(
            "tick",
            Duration::from_secs(1),
            job(move || {
                let h = h.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            }),
        ));
        assert_eq!(schedule.run_all().await.unwrap(), vec!["tick"]);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_run_due_respects_interval() {
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let schedule = Schedule::new().task(Task::every(
            "hourly_job",
            Duration::from_secs(3600),
            job(move || {
                let h = h.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            }),
        ));

        // First run is due
        let ran1 = schedule.run_due().await.unwrap();
        assert_eq!(ran1, vec!["hourly_job"]);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Immediate subsequent check is NOT due
        let ran2 = schedule.run_due().await.unwrap();
        assert!(ran2.is_empty());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_without_overlapping_skips_concurrent_run() {
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let task = Task::every(
            "slow_job",
            Duration::from_secs(1),
            job(move || {
                let h = h.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    Ok(())
                }
            }),
        )
        .without_overlapping();

        // Spawn first task which sleeps 100ms
        let task_clone = task.clone();
        let handle = tokio::spawn(async move {
            let res = task_clone.fire().await.unwrap();
            assert!(res);
        });

        // Wait a tiny bit to ensure the first task has acquired the lock
        tokio::time::sleep(Duration::from_millis(10)).await;

        // Try to fire while first run is still in progress
        let res2 = task.fire().await.unwrap();
        assert!(!res2);

        handle.await.unwrap();

        // Hits should only be 1 because the second run was skipped
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn describe_lists_triggers() {
        let s = Schedule::new().task(Task::cron(
            "clean",
            daily_at(2, 0),
            job(|| async { Ok(()) }),
        ));
        let d = s.describe();
        assert_eq!(d[0].0, "clean");
        assert!(d[0].1.contains("cron:"));
    }

    #[tokio::test]
    async fn test_run_due_resilience_to_individual_failure() {
        let task1 = Task::every(
            "failing_task",
            Duration::from_secs(1),
            job(|| async { Err(SyathirError::Config("failure".into())) }),
        );
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let task2 = Task::every(
            "succeeding_task",
            Duration::from_secs(1),
            job(move || {
                let h = h.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            }),
        );

        let schedule = Schedule::new().task(task1).task(task2);
        let ran = schedule.run_due().await.unwrap();

        // task2 still ran even though task1 failed
        assert_eq!(ran, vec!["succeeding_task".to_string()]);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_on_one_server_cluster_coordination() {
        let lock_driver = Arc::new(InMemoryScheduleLockDriver::new());
        let hits = Arc::new(AtomicUsize::new(0));

        let h1 = hits.clone();
        let node1_task = Task::every(
            "nightly_reports",
            Duration::from_millis(10),
            job(move || {
                let h = h1.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    Ok(())
                }
            }),
        )
        .on_one_server();

        let h2 = hits.clone();
        let node2_task = Task::every(
            "nightly_reports",
            Duration::from_millis(10),
            job(move || {
                let h = h2.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    Ok(())
                }
            }),
        )
        .on_one_server();

        let schedule_node1 = Schedule::new()
            .with_lock_driver(lock_driver.clone())
            .task(node1_task);
        let schedule_node2 = Schedule::new()
            .with_lock_driver(lock_driver.clone())
            .task(node2_task);

        // Run both node schedules concurrently simulating 2 servers triggering cron at same minute
        let handle1 = tokio::spawn(async move {
            schedule_node1.run_due().await.unwrap()
        });
        let handle2 = tokio::spawn(async move {
            schedule_node2.run_due().await.unwrap()
        });

        let (res1, res2) = tokio::join!(handle1, handle2);
        let ran1 = res1.unwrap();
        let ran2 = res2.unwrap();

        // Exactly one node should have executed the task!
        assert_eq!(ran1.len() + ran2.len(), 1);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Even if a third node polls AFTER node 1 has already finished within the same cron minute,
        // the slot lock prevents duplicate execution in that minute window!
        let h3 = hits.clone();
        let node3_cron = Task::cron(
            "minute_sync",
            every_minute(),
            job(move || {
                let h = h3.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            }),
        )
        .on_one_server();

        let h4 = hits.clone();
        let node4_cron = Task::cron(
            "minute_sync",
            every_minute(),
            job(move || {
                let h = h4.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            }),
        )
        .on_one_server();

        let sched_a = Schedule::new()
            .with_lock_driver(lock_driver.clone())
            .task(node3_cron);
        let sched_b = Schedule::new()
            .with_lock_driver(lock_driver.clone())
            .task(node4_cron);

        // Node A runs and finishes immediately
        assert_eq!(sched_a.run_due().await.unwrap().len(), 1);
        // Node B polls later in the exact same minute -> MUST be skipped!
        assert_eq!(sched_b.run_due().await.unwrap().len(), 0);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn test_task_on_success_and_on_failure() {
        use std::sync::atomic::AtomicBool;

        let success_called = Arc::new(AtomicBool::new(false));
        let sc = success_called.clone();
        let ok_task = Task::every("ok_task", Duration::from_millis(10), job(|| async { Ok(()) }))
            .on_success(move || {
                let sc = sc.clone();
                async move {
                    sc.store(true, Ordering::SeqCst);
                }
            });

        assert!(ok_task.fire().await.unwrap());
        assert!(success_called.load(Ordering::SeqCst));

        let failure_msg = Arc::new(std::sync::Mutex::new(String::new()));
        let fm = failure_msg.clone();
        let fail_task = Task::every(
            "fail_task",
            Duration::from_millis(10),
            job(|| async { Err(SyathirError::Validation("bad input".into())) }),
        )
        .on_failure(move |err| {
            let fm = fm.clone();
            async move {
                *fm.lock().unwrap() = err;
            }
        });

        assert!(fail_task.fire().await.is_err());
        assert!(failure_msg.lock().unwrap().contains("bad input"));
    }

    #[tokio::test]
    async fn test_task_timezone_offset_evaluation() {
        let task_utc = Task::cron("utc_task", "* * * * *", job(|| async { Ok(()) }))
            .utc();
        assert_eq!(task_utc.timezone_offset_secs, Some(0));
        assert!(task_utc.is_due().await.unwrap());

        let task_jkt = Task::cron("jkt_task", "* * * * *", job(|| async { Ok(()) }))
            .with_timezone_offset(7 * 3600);
        assert_eq!(task_jkt.timezone_offset_secs, Some(25200));
        assert!(task_jkt.is_due().await.unwrap());
    }

    #[cfg(feature = "database-schedule")]
    #[tokio::test]
    async fn test_database_schedule_lock_driver_lifecycle() {
        let db = syathir_orm::Db::memory().await.unwrap().conn;
        let driver = DatabaseScheduleLockDriver::new(db);
        driver.ensure_table().await.unwrap();

        // 1. Acquire initial lock
        let acquired = driver.acquire("cron:sync_orders", Duration::from_secs(5)).await.unwrap();
        assert!(acquired);

        // 2. Second attempt while locked must fail
        let second = driver.acquire("cron:sync_orders", Duration::from_secs(5)).await.unwrap();
        assert!(!second);

        // 3. Release lock
        driver.release("cron:sync_orders").await.unwrap();

        // 4. Can acquire again
        let third = driver.acquire("cron:sync_orders", Duration::from_secs(5)).await.unwrap();
        assert!(third);
    }

    #[tokio::test]
    async fn test_fluent_task_and_schedule_constructors() {
        let schedule = Schedule::new()
            .every_minute("min", job(|| async { Ok(()) }))
            .hourly("hour", job(|| async { Ok(()) }))
            .daily("day", job(|| async { Ok(()) }))
            .daily_at("day_time", 14, 30, job(|| async { Ok(()) }))
            .weekly("week", job(|| async { Ok(()) }))
            .monthly("month", job(|| async { Ok(()) }));

        assert_eq!(schedule.tasks().len(), 6);
        let desc = schedule.describe();
        assert_eq!(desc[0], ("min".to_string(), "cron:* * * * *".to_string()));
        assert_eq!(desc[1], ("hour".to_string(), "cron:0 * * * *".to_string()));
        assert_eq!(desc[2], ("day".to_string(), "cron:0 0 * * *".to_string()));
        assert_eq!(desc[3], ("day_time".to_string(), "cron:30 14 * * *".to_string()));
        assert_eq!(desc[4], ("week".to_string(), "cron:0 0 * * 0".to_string()));
        assert_eq!(desc[5], ("month".to_string(), "cron:0 0 1 * *".to_string()));
    }
}
