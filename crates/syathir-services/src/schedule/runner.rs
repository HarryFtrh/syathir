use super::*;

pub fn job<F, Fut>(f: F) -> JobFn
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    Arc::new(move || Box::pin(f()))
}

pub const DEFAULT_EMPTY_SCHEDULE_INTERVAL: Duration = Duration::from_secs(10);
pub const DEFAULT_MAX_SCHEDULE_INTERVAL: Duration = Duration::from_secs(60);
pub const DEFAULT_SCHEDULE_DRAIN_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct Schedule {
    tasks: Vec<Task>,
    lock_driver: Option<Arc<dyn ScheduleLockDriver>>,
    store: Option<Arc<dyn ScheduleStore>>,
    alert_sinks: Vec<Arc<dyn ScheduleAlertSink>>,
    node_id: String,
    drain_timeout: Duration,
    empty_interval: Duration,
    max_interval: Duration,
}

impl Default for Schedule {
    fn default() -> Self {
        Self::new()
    }
}

impl Schedule {
    pub fn new() -> Self {
        Self {
            tasks: Vec::new(),
            lock_driver: None,
            store: None,
            alert_sinks: Vec::new(),
            node_id: default_node_id(),
            drain_timeout: DEFAULT_SCHEDULE_DRAIN_TIMEOUT,
            empty_interval: DEFAULT_EMPTY_SCHEDULE_INTERVAL,
            max_interval: DEFAULT_MAX_SCHEDULE_INTERVAL,
        }
    }

    pub fn with_lock_driver(mut self, driver: Arc<dyn ScheduleLockDriver>) -> Self {
        self.lock_driver = Some(driver.clone());
        for task in &mut self.tasks {
            if task.lock_driver.is_none() {
                task.lock_driver = Some(driver.clone());
            }
        }
        self
    }

    pub fn with_store(mut self, store: Arc<dyn ScheduleStore>) -> Self {
        self.store = Some(store.clone());
        for task in &mut self.tasks {
            if task.store.is_none() {
                task.store = Some(store.clone());
            }
        }
        self
    }

    pub fn with_alert_sink(mut self, sink: Arc<dyn ScheduleAlertSink>) -> Self {
        self.alert_sinks.push(sink.clone());
        for task in &mut self.tasks {
            task.alert_sinks.push(sink.clone());
        }
        self
    }

    pub fn with_node_id(mut self, node_id: impl Into<String>) -> Self {
        let node = node_id.into();
        self.node_id = node.clone();
        for task in &mut self.tasks {
            task.node_id = node.clone();
        }
        self
    }

    pub fn with_drain_timeout(mut self, timeout: Duration) -> Self {
        self.drain_timeout = timeout;
        self
    }

    pub fn with_empty_interval(mut self, interval: Duration) -> Self {
        self.empty_interval = interval.max(Duration::from_millis(50));
        self
    }

    pub fn with_max_interval(mut self, interval: Duration) -> Self {
        self.max_interval = interval.max(Duration::from_millis(50));
        self
    }

    pub fn store(&self) -> Option<&Arc<dyn ScheduleStore>> {
        self.store.as_ref()
    }

    pub fn alert_sinks(&self) -> &[Arc<dyn ScheduleAlertSink>] {
        &self.alert_sinks
    }

    pub fn task(mut self, mut task: Task) -> Self {
        if task.lock_driver.is_none() {
            if let Some(ref driver) = self.lock_driver {
                task.lock_driver = Some(driver.clone());
            }
        }
        if task.store.is_none() {
            if let Some(ref store) = self.store {
                task.store = Some(store.clone());
            }
        }
        for sink in &self.alert_sinks {
            task.alert_sinks.push(sink.clone());
        }
        task.node_id = self.node_id.clone();
        self.tasks.push(task);
        self
    }

    pub fn every_minute(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::every_minute(name, job))
    }

    pub fn hourly(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::hourly(name, job))
    }

    pub fn daily(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::daily(name, job))
    }

    pub fn daily_at(self, name: impl Into<String>, hour: u32, minute: u32, job: JobFn) -> Self {
        self.task(Task::daily_at(name, hour, minute, job))
    }

    pub fn weekly(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::weekly(name, job))
    }

    pub fn monthly(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::monthly(name, job))
    }

    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    pub fn describe(&self) -> Vec<(String, String)> {
        self.tasks
            .iter()
            .map(|t| (t.name.clone(), t.trigger.describe()))
            .collect()
    }

    /// Replays a dead-lettered scheduled task by entry ID using the registered `ScheduleStore`.
    pub async fn replay_dead_letter(&self, id: &str) -> Result<bool> {
        let Some(ref store) = self.store else {
            return Err(SyathirError::Config(
                "No ScheduleStore attached to Schedule for dead-letter replay".into(),
            ));
        };
        let Some(entry) = store.get_dead_letter(id).await? else {
            return Ok(false);
        };
        let Some(task) = self.tasks.iter().find(|t| t.name == entry.task_name) else {
            return Err(SyathirError::NotFound(format!(
                "Scheduled task '{}' is no longer registered",
                entry.task_name
            )));
        };

        let run_id = format!("replay-{}", uuid::Uuid::new_v4());
        let parent_ctx = entry
            .traceparent
            .as_deref()
            .and_then(|tp| W3cTraceContext::parse(tp, None))
            .unwrap_or_else(W3cTraceContext::new_root);
        let mut baggage = entry
            .baggage
            .as_deref()
            .map(W3cBaggage::parse)
            .unwrap_or_default();
        baggage.insert("schedule.task", &task.name);
        baggage.insert("schedule.replay_dlq_id", &entry.id);

        let current_minute = task.current_minute()?;
        let ran = if task.on_one_server {
            task.fire_distributed(
                current_minute,
                &run_id,
                parent_ctx,
                baggage,
                FireMode::Replay,
            )
            .await?
        } else {
            task.execute_job(
                current_minute,
                &run_id,
                parent_ctx,
                baggage,
                FireMode::Replay,
            )
            .await?
        };
        if ran {
            let _ = store
                .mark_dead_letter_replayed(id, current_timestamp_ms())
                .await?;
        }
        Ok(ran)
    }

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

    pub async fn spin_intervals(&self) -> Result<()> {
        self.run_until(std::future::pending::<()>()).await
    }

    /// Runs the scheduler loop until `shutdown` resolves, then drains active tasks up to `drain_timeout`.
    pub async fn run_until<F>(&self, shutdown: F) -> Result<()>
    where
        F: Future<Output = ()> + Send,
    {
        use chrono::Timelike;

        let mut in_flight: JoinSet<()> = JoinSet::new();
        tokio::pin!(shutdown);

        loop {
            while let Some(res) = in_flight.try_join_next() {
                if let Err(join_err) = res {
                    tracing::error!(error = %join_err, "Scheduled task runner panicked");
                }
            }

            if self.tasks.is_empty() {
                tokio::select! {
                    _ = &mut shutdown => break,
                    _ = sleep(self.empty_interval) => continue,
                }
            }

            let mut min_wait = self.max_interval;
            for task in &self.tasks {
                match task.is_due().await {
                    Ok(true) => {
                        if task
                            .dispatched
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                        {
                            if let Trigger::Every(_) = task.trigger {
                                *task.last_run_instant.write().await = Some(Instant::now());
                            }
                            let task_clone = task.clone();
                            in_flight.spawn(async move {
                                struct DispatchedGuard(Arc<std::sync::atomic::AtomicBool>);
                                impl Drop for DispatchedGuard {
                                    fn drop(&mut self) {
                                        self.0.store(false, Ordering::Release);
                                    }
                                }
                                let _guard = DispatchedGuard(task_clone.dispatched.clone());
                                let res = task_clone.fire().await;
                                if let Err(err) = res {
                                    tracing::error!(task = %task_clone.name, error = %err, "Scheduled task execution failed");
                                }
                            });
                        }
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

            tokio::select! {
                _ = &mut shutdown => break,
                _ = sleep(min_wait) => {}
            }
        }

        if !in_flight.is_empty() {
            let drain = self.drain_timeout;
            tracing::info!(?drain, "Scheduler shutting down; draining active tasks...");
            let _ = tokio::time::timeout(drain, async {
                while let Some(res) = in_flight.join_next().await {
                    if let Err(join_err) = res {
                        tracing::error!(error = %join_err, "Scheduled task panicked during drain");
                    }
                }
            })
            .await;
            in_flight.abort_all();
        }
        Ok(())
    }
}

pub(super) fn get_or_parse_cron_schedule(expr: &str) -> Result<CronSchedule> {
    use std::sync::RwLock as StdRwLock;
    static CACHE: std::sync::OnceLock<StdRwLock<std::collections::HashMap<String, CronSchedule>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| StdRwLock::new(std::collections::HashMap::new()));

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

pub(super) fn parse_timezone_offset(
    offset_secs: Option<i32>,
) -> Result<Option<chrono::FixedOffset>> {
    match offset_secs {
        Some(secs) => chrono::FixedOffset::east_opt(secs)
            .map(Some)
            .ok_or_else(|| {
                SyathirError::Config(format!("invalid timezone offset seconds: {secs}"))
            }),
        None => Ok(None),
    }
}

pub(super) fn cron_matches_current_minute(expr: &str, offset_secs: Option<i32>) -> Result<bool> {
    use chrono::{Duration as ChronoDuration, Timelike};

    let schedule = get_or_parse_cron_schedule(expr)?;

    if let Some(tz) = parse_timezone_offset(offset_secs)? {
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
    "0 0 * * SUN".into()
}

pub fn monthly() -> String {
    "0 0 1 * *".into()
}

pub fn weekdays() -> String {
    "0 0 * * MON-FRI".into()
}

pub fn weekends() -> String {
    "0 0 * * SAT,SUN".into()
}
