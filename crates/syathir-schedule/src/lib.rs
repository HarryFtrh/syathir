//! Task scheduler — cron + fluent helpers + CLI-friendly registry.

#![forbid(unsafe_code)]

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Local;
use cron::Schedule as CronSchedule;
use syathir_core::{Result, SyathirError};
use tokio::sync::{Mutex, RwLock};
use tokio::time::sleep;

pub type BoxFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

pub type JobFn = Arc<dyn Fn() -> BoxFuture + Send + Sync>;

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
    running: Arc<Mutex<()>>,
    last_run_instant: Arc<RwLock<Option<Instant>>>,
    last_run_minute: Arc<RwLock<Option<i64>>>,
}

impl Task {
    pub fn cron(name: impl Into<String>, expr: impl Into<String>, job: JobFn) -> Self {
        Self {
            name: name.into(),
            trigger: Trigger::Cron(expr.into()),
            job,
            without_overlapping: false,
            running: Arc::new(Mutex::new(())),
            last_run_instant: Arc::new(RwLock::new(None)),
            last_run_minute: Arc::new(RwLock::new(None)),
        }
    }

    pub fn every(name: impl Into<String>, every: Duration, job: JobFn) -> Self {
        Self {
            name: name.into(),
            trigger: Trigger::Every(every),
            job,
            without_overlapping: false,
            running: Arc::new(Mutex::new(())),
            last_run_instant: Arc::new(RwLock::new(None)),
            last_run_minute: Arc::new(RwLock::new(None)),
        }
    }

    pub fn without_overlapping(mut self) -> Self {
        self.without_overlapping = true;
        self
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
                let current_minute = Local::now().timestamp() / 60;
                let last = *self.last_run_minute.read().await;
                if last == Some(current_minute) {
                    return Ok(false);
                }
                cron_matches_current_minute(expr)
            }
        }
    }

    pub async fn fire(&self) -> Result<()> {
        let current_minute = Local::now().timestamp() / 60;
        {
            let mut last_min = self.last_run_minute.write().await;
            if let Trigger::Cron(_) = self.trigger {
                if *last_min == Some(current_minute) {
                    return Ok(());
                }
            }
            *last_min = Some(current_minute);
        }
        *self.last_run_instant.write().await = Some(Instant::now());

        if self.without_overlapping {
            let Ok(_guard) = self.running.try_lock() else {
                tracing::warn!(task = %self.name, "task execution skipped: previous run still active");
                return Ok(());
            };
            (self.job)().await
        } else {
            (self.job)().await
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
}

impl Schedule {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn task(mut self, task: Task) -> Self {
        self.tasks.push(task);
        self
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
                    Ok(()) => ran.push(task.name.clone()),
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
                Ok(()) => ran.push(task.name.clone()),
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
                match &task.trigger {
                    Trigger::Every(d) => {
                        min_wait = min_wait.min(*d);
                    }
                    Trigger::Cron(_) => {
                        let now = chrono::Utc::now();
                        let secs_left = 60u64.saturating_sub(now.second() as u64).max(1);
                        min_wait = min_wait.min(Duration::from_secs(secs_left));
                    }
                }
                match task.is_due().await {
                    Ok(true) => {
                        if let Err(err) = task.fire().await {
                            tracing::error!(task = %task.name, error = %err, "Scheduled task execution failed");
                        }
                    }
                    Ok(false) => {}
                    Err(err) => {
                        tracing::error!(task = %task.name, error = %err, "Failed to evaluate schedule due state");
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

    if let Ok(mut write_guard) = cache.write() {
        write_guard.insert(expr.to_string(), schedule.clone());
    }

    Ok(schedule)
}

fn cron_matches_current_minute(expr: &str) -> Result<bool> {
    use chrono::{Duration as ChronoDuration, Timelike};

    let schedule = get_or_parse_cron_schedule(expr)?;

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

pub fn daily_at(hour: u32, minute: u32) -> String {
    format!("{minute} {hour} * * *")
}

pub fn hourly() -> String {
    "0 * * * *".into()
}

pub fn every_minute() -> String {
    "* * * * *".into()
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
            task_clone.fire().await.unwrap();
        });

        // Wait a tiny bit to ensure the first task has acquired the lock
        tokio::time::sleep(Duration::from_millis(10)).await;

        // Try to fire while first run is still in progress
        task.fire().await.unwrap();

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
}
