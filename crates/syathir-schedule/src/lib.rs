//! Task scheduler — cron + fluent helpers + CLI-friendly registry.

#![forbid(unsafe_code)]

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use chrono::Local;
use cron::Schedule as CronSchedule;
use syathir_core::{Result, SyathirError};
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
}

impl Task {
    pub fn cron(name: impl Into<String>, expr: impl Into<String>, job: JobFn) -> Self {
        Self {
            name: name.into(),
            trigger: Trigger::Cron(expr.into()),
            job,
            without_overlapping: false,
        }
    }

    pub fn every(name: impl Into<String>, every: Duration, job: JobFn) -> Self {
        Self {
            name: name.into(),
            trigger: Trigger::Every(every),
            job,
            without_overlapping: false,
        }
    }

    pub fn without_overlapping(mut self) -> Self {
        self.without_overlapping = true;
        self
    }

    pub async fn fire(&self) -> Result<()> {
        (self.job)().await
    }
}

pub fn job<F, Fut>(f: F) -> JobFn
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    Arc::new(move || Box::pin(f()))
}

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

    /// Run tasks that are due right now (cron minute match / every).
    pub async fn run_due(&self) -> Result<Vec<String>> {
        let mut ran = Vec::new();
        for task in &self.tasks {
            if is_due(task)? {
                task.fire().await?;
                ran.push(task.name.clone());
            }
        }
        Ok(ran)
    }

    pub async fn run_all(&self) -> Result<Vec<String>> {
        let mut ran = Vec::new();
        for task in &self.tasks {
            task.fire().await?;
            ran.push(task.name.clone());
        }
        Ok(ran)
    }

    /// Sleep-loop for interval tasks (use alongside periodic `run_due` for cron).
    pub async fn spin_intervals(&self) -> Result<()> {
        loop {
            let mut min_wait = Duration::from_secs(60);
            for task in &self.tasks {
                if let Trigger::Every(d) = task.trigger {
                    min_wait = min_wait.min(d);
                    task.fire().await?;
                }
            }
            sleep(min_wait).await;
        }
    }
}

fn is_due(task: &Task) -> Result<bool> {
    match &task.trigger {
        Trigger::Every(_) => Ok(true),
        Trigger::Cron(expr) => cron_matches_current_minute(expr),
    }
}

fn cron_matches_current_minute(expr: &str) -> Result<bool> {
    use chrono::Duration as ChronoDuration;

    let with_secs = if expr.split_whitespace().count() == 5 {
        format!("0 {expr}")
    } else {
        expr.to_string()
    };
    let schedule: CronSchedule = with_secs
        .parse()
        .map_err(|e| SyathirError::Config(format!("invalid cron `{expr}`: {e}")))?;

    let now = Local::now();
    let from = now - ChronoDuration::seconds(59);
    Ok(schedule
        .after(&from)
        .next()
        .is_some_and(|t| t <= now + ChronoDuration::seconds(1)))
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
}
