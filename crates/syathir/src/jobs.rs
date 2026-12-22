use std::sync::Arc;

use async_trait::async_trait;
use syathir_core::{current_trace_headers, Result};
use syathir_services::queue::{Job, Queue, RetryPolicy};
use syathir_services::schedule::{job, JobFn};

/// Wrapper preserving the active W3C `traceparent` & `baggage` captured when enqueueing from a scheduler task or HTTP request.
struct TracedJob<J> {
    inner: J,
    traceparent: Option<String>,
    baggage: Option<String>,
}

#[async_trait]
impl<J: Job> Job for TracedJob<J> {
    async fn handle(&self) -> Result<()> {
        self.inner.handle().await
    }

    fn max_retries(&self) -> u32 {
        self.inner.max_retries()
    }

    fn retry_policy(&self) -> Option<RetryPolicy> {
        self.inner.retry_policy()
    }

    fn traceparent(&self) -> Option<&str> {
        self.traceparent
            .as_deref()
            .or_else(|| self.inner.traceparent())
    }

    fn baggage(&self) -> Option<&str> {
        self.baggage.as_deref().or_else(|| self.inner.baggage())
    }

    fn job_name(&self) -> &str {
        self.inner.job_name()
    }

    fn queue_name(&self) -> &str {
        self.inner.queue_name()
    }

    fn base_backoff_ms(&self) -> u64 {
        self.inner.base_backoff_ms()
    }

    fn serialize_payload(&self) -> Result<String> {
        self.inner.serialize_payload()
    }

    fn job_id(&self) -> Option<&str> {
        self.inner.job_id()
    }

    fn attempts(&self) -> u32 {
        self.inner.attempts()
    }

    fn timeout_secs(&self) -> Option<u64> {
        self.inner.timeout_secs()
    }

    fn unique_id(&self) -> Option<String> {
        self.inner.unique_id()
    }

    fn unique_for_secs(&self) -> u64 {
        self.inner.unique_for_secs()
    }

    fn delay_ms(&self) -> u64 {
        self.inner.delay_ms()
    }
}

pub fn enqueue<Q, J, F>(queue: Arc<Q>, make: F) -> JobFn
where
    Q: Queue + ?Sized + 'static,
    J: Job + 'static,
    F: Fn() -> J + Send + Sync + 'static,
{
    job(move || {
        let queue = queue.clone();
        let j = make();
        let (traceparent, baggage) = current_trace_headers();
        let traced = TracedJob {
            inner: j,
            traceparent,
            baggage,
        };
        async move { queue.push(Box::new(traced)).await }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    use std::time::Duration;

    use syathir_core::{current_trace_context, W3cTraceContext};
    use syathir_services::queue::{DatabaseQueue, JobRegistry, MemoryQueue, Worker};
    use syathir_services::schedule::{
        AlertKind, InMemoryAlertSink, InMemoryScheduleStore, Schedule, ScheduleRunStatus,
        ScheduleStore, Task,
    };

    struct Inc(&'static AtomicUsize);

    #[async_trait]
    impl Job for Inc {
        async fn handle(&self) -> Result<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn schedule_enqueues_onto_memory_queue() {
        static N: AtomicUsize = AtomicUsize::new(0);
        let q = Arc::new(MemoryQueue::new());
        let schedule = Schedule::new().task(Task::every(
            "inc",
            Duration::from_secs(1),
            enqueue(q.clone(), || Inc(&N)),
        ));
        schedule.run_all().await.unwrap();
        assert_eq!(q.len().await, 1);
        assert_eq!(N.load(Ordering::SeqCst), 0);
        assert_eq!(q.drain(8).await.unwrap(), 1);
        assert_eq!(N.load(Ordering::SeqCst), 1);
    }

    type TraceObservations = Arc<Mutex<Vec<(String, Option<String>, Option<String>)>>>;

    struct CaptureTraceJob {
        observed: TraceObservations,
    }

    #[async_trait]
    impl Job for CaptureTraceJob {
        async fn handle(&self) -> Result<()> {
            let active = current_trace_context().expect("worker should bind task-local trace");
            self.observed.lock().unwrap().push((
                active.context.trace_id.clone(),
                active.context.parent_id.clone(),
                active.baggage.get("schedule.task").map(str::to_string),
            ));
            Ok(())
        }
    }

    #[tokio::test]
    async fn scheduler_to_worker_propagates_w3c_trace_across_memory_and_database_queues() {
        // 1. MemoryQueue roundtrip
        let store = Arc::new(InMemoryScheduleStore::new());
        let alerts = Arc::new(InMemoryAlertSink::new());
        let q = Arc::new(MemoryQueue::new());
        let observed = Arc::new(Mutex::new(Vec::new()));
        let observed_ref = observed.clone();

        let schedule = Schedule::new()
            .with_store(store.clone())
            .with_alert_sink(alerts.clone())
            .task(Task::every(
                "sync_orders",
                Duration::from_secs(60),
                enqueue(q.clone(), move || CaptureTraceJob {
                    observed: observed_ref.clone(),
                }),
            ));

        schedule.run_all().await.unwrap();

        let runs = store.list_runs(Some("sync_orders"), 10).await.unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, ScheduleRunStatus::Succeeded);
        let sched_ctx =
            W3cTraceContext::parse(runs[0].traceparent.as_deref().unwrap(), None).unwrap();

        let worker = Worker::new(q.clone()).without_restart_signal();
        assert!(worker.process_next().await.unwrap());

        let captured = observed.lock().unwrap().clone();
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0].0, sched_ctx.trace_id);
        assert_eq!(
            captured[0].1.as_deref(),
            Some(
                runs[0]
                    .traceparent
                    .as_deref()
                    .unwrap()
                    .split('-')
                    .nth(2)
                    .unwrap()
            )
        );
        assert_eq!(captured[0].2.as_deref(), Some("sync_orders"));
        assert!(alerts.events().is_empty());

        // 2. DatabaseQueue roundtrip (SQLite in-memory)
        let db = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        let registry = Arc::new(JobRegistry::new());
        let db_observed = Arc::new(Mutex::new(Vec::new()));
        let db_observed_ref = db_observed.clone();
        registry.register("SyncBillingJob", move |_payload| {
            let db_observed_ref = db_observed_ref.clone();
            async move {
                let active =
                    current_trace_context().expect("worker should bind trace from DB queue");
                db_observed_ref.lock().unwrap().push((
                    active.context.trace_id,
                    active.baggage.get("schedule.task").map(str::to_string),
                ));
                Ok(())
            }
        });
        let db_q = Arc::new(DatabaseQueue::new(db.conn.clone()).with_registry(registry));
        db_q.ensure_table().await.unwrap();

        struct NamedBillingJob;
        #[async_trait]
        impl Job for NamedBillingJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn job_name(&self) -> &str {
                "SyncBillingJob"
            }
            fn retry_policy(&self) -> Option<RetryPolicy> {
                Some(RetryPolicy::fixed(2, 10))
            }
        }

        let db_store = Arc::new(InMemoryScheduleStore::new());
        let sched2 = Schedule::new()
            .with_store(db_store.clone())
            .task(Task::every(
                "billing_cron",
                Duration::from_secs(60),
                enqueue(db_q.clone(), || NamedBillingJob),
            ));
        sched2.run_all().await.unwrap();

        let db_runs = db_store.list_runs(Some("billing_cron"), 10).await.unwrap();
        let sched2_trace_id =
            W3cTraceContext::parse(db_runs[0].traceparent.as_deref().unwrap(), None)
                .unwrap()
                .trace_id;

        let db_worker = Worker::new(db_q.clone()).without_restart_signal();
        assert!(db_worker.process_next().await.unwrap());

        let db_cap = db_observed.lock().unwrap().clone();
        assert_eq!(db_cap.len(), 1);
        assert_eq!(db_cap[0].0, sched2_trace_id);
        assert_eq!(db_cap[0].1.as_deref(), Some("billing_cron"));
        let _ = AlertKind::TaskDeadLettered;
    }
}
