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

/// `Schedule` type for runner.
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
        let prev = std::mem::replace(&mut self.node_id, node.clone());
        for task in &mut self.tasks {
            if task.node_id.is_none() || task.node_id.as_deref() == Some(prev.as_str()) {
                task.node_id = Some(node.clone());
            }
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
        if task.node_id.is_none() {
            task.node_id = Some(self.node_id.clone());
        }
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

        let current_slot = task.current_cron_slot()?;
        let ran = if task.on_one_server {
            task.fire_distributed(current_slot, &run_id, parent_ctx, baggage, FireMode::Replay)
                .await?
        } else {
            task.execute_job(current_slot, &run_id, parent_ctx, baggage, FireMode::Replay)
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
        let mut set = tokio::task::JoinSet::new();
        for (idx, task) in self.tasks.iter().enumerate() {
            let task = task.clone();
            set.spawn(async move {
                match task.is_due().await {
                    Ok(true) => match task.fire().await {
                        Ok(true) => Some((idx, task.name.clone())),
                        Ok(false) => None,
                        Err(err) => {
                            tracing::error!(task = %task.name, error = %err, "Scheduled task execution failed during run_due");
                            None
                        }
                    },
                    Ok(false) => None,
                    Err(err) => {
                        tracing::error!(task = %task.name, error = %err, "Failed to evaluate schedule due state");
                        None
                    }
                }
            });
        }
        let mut completed = Vec::new();
        while let Some(res) = set.join_next().await {
            if let Ok(Some(item)) = res {
                completed.push(item);
            }
        }
        completed.sort_by_key(|(idx, _)| *idx);
        Ok(completed.into_iter().map(|(_, name)| name).collect())
    }

    pub async fn run_all(&self) -> Result<Vec<String>> {
        let mut set = tokio::task::JoinSet::new();
        for (idx, task) in self.tasks.iter().enumerate() {
            let task = task.clone();
            set.spawn(async move {
                match task.fire().await {
                    Ok(true) => Some((idx, task.name.clone())),
                    Ok(false) => None,
                    Err(err) => {
                        tracing::error!(task = %task.name, error = %err, "Scheduled task execution failed during run_all");
                        None
                    }
                }
            });
        }
        let mut completed = Vec::new();
        while let Some(res) = set.join_next().await {
            if let Ok(Some(item)) = res {
                completed.push(item);
            }
        }
        completed.sort_by_key(|(idx, _)| *idx);
        Ok(completed.into_iter().map(|(_, name)| name).collect())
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
        let mut last_dispatched_cron_slot: Vec<Option<i64>> = vec![None; self.tasks.len()];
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
            for (idx, task) in self.tasks.iter().enumerate() {
                match task.is_due().await {
                    Ok(true) => {
                        let should_dispatch = match &task.trigger {
                            Trigger::Every(_) => {
                                *task.last_run_instant.write().await = Some(Instant::now());
                                true
                            }
                            Trigger::Cron(_) => match task.current_cron_slot() {
                                Ok(slot) => {
                                    if last_dispatched_cron_slot[idx] == Some(slot) {
                                        false
                                    } else {
                                        last_dispatched_cron_slot[idx] = Some(slot);
                                        true
                                    }
                                }
                                Err(err) => {
                                    tracing::error!(task = %task.name, error = %err, "Failed to compute cron slot");
                                    false
                                }
                            },
                        };
                        if should_dispatch {
                            let task_clone = task.clone();
                            in_flight.spawn(async move {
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
                    Trigger::Cron(expr) => {
                        if is_sub_minute_cron(expr) {
                            let wait_opt =
                                get_or_parse_cron_schedule(expr).ok().and_then(|sched| {
                                    match parse_timezone_offset(task.timezone_offset_secs) {
                                        Ok(Some(tz)) => {
                                            let now = chrono::Utc::now().with_timezone(&tz);
                                            sched
                                                .upcoming(tz)
                                                .next()
                                                .and_then(|next| (next - now).to_std().ok())
                                        }
                                        Ok(None) => {
                                            let now = Local::now();
                                            sched
                                                .upcoming(Local)
                                                .next()
                                                .and_then(|next| (next - now).to_std().ok())
                                        }
                                        Err(_) => None,
                                    }
                                });
                            let wait = wait_opt
                                .unwrap_or(Duration::from_secs(1))
                                .max(Duration::from_millis(50));
                            min_wait = min_wait.min(wait);
                        } else {
                            let now = chrono::Utc::now();
                            let secs_left = 60u64.saturating_sub(now.second() as u64).max(1);
                            min_wait = min_wait.min(Duration::from_secs(secs_left));
                        }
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

pub(super) fn is_sub_minute_cron(expr: &str) -> bool {
    let mut parts = expr.split_whitespace();
    let Some(sec_field) = parts.next() else {
        return false;
    };
    if parts.count() < 5 {
        return false;
    }
    // Only treat a 6- or 7-field cron as minute-level when its seconds field is literally "0".
    // Fixed non-zero seconds (e.g. "30 * * * * *") must tick at second precision so they fire at :30.
    sec_field != "0"
}

pub(super) fn cron_matches_current_second(expr: &str, offset_secs: Option<i32>) -> Result<bool> {
    use chrono::{Duration as ChronoDuration, Timelike};

    let schedule = get_or_parse_cron_schedule(expr)?;

    if let Some(tz) = parse_timezone_offset(offset_secs)? {
        let now = chrono::Utc::now().with_timezone(&tz);
        let start_of_sec = now.with_nanosecond(0).unwrap_or(now);
        let from = start_of_sec - ChronoDuration::seconds(1);
        Ok(schedule
            .after(&from)
            .next()
            .is_some_and(|t| t == start_of_sec))
    } else {
        let now = Local::now();
        let start_of_sec = now.with_nanosecond(0).unwrap_or(now);
        let from = start_of_sec - ChronoDuration::seconds(1);
        Ok(schedule
            .after(&from)
            .next()
            .is_some_and(|t| t == start_of_sec))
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
