#[cfg(test)]
pub use super::*;
#[cfg(test)]
use async_trait::async_trait;
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use syathir_core::{Result, SyathirError};

#[cfg(test)]
mod memory_queue_tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use syathir_core::SyathirError;

    struct FlakyJob {
        counter: Arc<AtomicU32>,
    }

    #[async_trait]
    impl Job for FlakyJob {
        async fn handle(&self) -> Result<()> {
            let val = self.counter.fetch_add(1, Ordering::SeqCst);
            if val < 2 {
                Err(SyathirError::Validation("temporary failure".into()))
            } else {
                Ok(())
            }
        }

        fn max_retries(&self) -> u32 {
            3
        }

        fn job_name(&self) -> &'static str {
            "FlakyJob"
        }

        fn base_backoff_ms(&self) -> u64 {
            0
        }
    }

    #[tokio::test]
    async fn retry_then_success() {
        let counter = Arc::new(AtomicU32::new(0));
        let job = FlakyJob {
            counter: counter.clone(),
        };

        let queue = MemoryQueue::new();
        queue.push(Box::new(job)).await.unwrap();

        let processed = queue.drain(1).await.unwrap();
        assert_eq!(processed, 0);
        assert_eq!(queue.len().await, 1);

        let processed = queue.drain(1).await.unwrap();
        assert_eq!(processed, 0);
        assert_eq!(queue.len().await, 1);

        let processed = queue.drain(1).await.unwrap();
        assert_eq!(processed, 1);
        assert_eq!(queue.len().await, 0);
        assert_eq!(queue.dlq_len().await, 0);
    }

    struct FailingJob;

    #[async_trait]
    impl Job for FailingJob {
        async fn handle(&self) -> Result<()> {
            Err(SyathirError::Validation("fatal database lock".into()))
        }

        fn max_retries(&self) -> u32 {
            2
        }

        fn job_name(&self) -> &'static str {
            "FailingJob"
        }

        fn base_backoff_ms(&self) -> u64 {
            0
        }
    }

    #[tokio::test]
    async fn exceeds_retries_goes_to_dlq() {
        let queue = MemoryQueue::new();
        queue.push(Box::new(FailingJob)).await.unwrap();

        queue.drain(1).await.unwrap();
        assert_eq!(queue.len().await, 1);
        assert_eq!(queue.dlq_len().await, 0);

        queue.drain(1).await.unwrap();
        assert_eq!(queue.len().await, 0);
        assert_eq!(queue.dlq_len().await, 1);

        let dlq = queue.dlq_items().await;
        assert_eq!(dlq[0].job_name, "FailingJob");
        assert_eq!(dlq[0].attempts, 2);
        assert_eq!(dlq[0].metadata.max_attempts, 2);
        assert!(dlq[0].metadata.job_id.starts_with("job-"));
        assert!(dlq[0].metadata.failed_at_ms.is_some());
        assert_eq!(
            dlq[0].metadata.last_error.as_deref(),
            Some("validation failed: fatal database lock")
        );
    }

    #[tokio::test]
    async fn test_dlq_capacity_eviction_and_pruning() {
        let queue = MemoryQueue::new().with_max_dlq(2);

        for _ in 0..3 {
            queue.push(Box::new(FailingJob)).await.unwrap();
            queue.drain(1).await.unwrap();
            queue.drain(1).await.unwrap();
        }

        assert_eq!(queue.dlq_len().await, 2);

        queue.prune_dlq(1).await;
        assert_eq!(queue.dlq_len().await, 1);

        queue.clear_dlq().await;
        assert_eq!(queue.dlq_len().await, 0);
    }

    #[tokio::test]
    async fn test_job_registry_execution() {
        let registry = JobRegistry::new();
        let executed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let exec_clone = executed.clone();

        registry.register("send_sms", move |payload: String| {
            let flag = exec_clone.clone();
            async move {
                assert_eq!(payload, "08123456789");
                flag.store(true, Ordering::SeqCst);
                Ok(())
            }
        });

        registry.execute("send_sms", "08123456789").await.unwrap();
        assert!(executed.load(Ordering::SeqCst));

        assert!(registry.execute("unknown_job", "").await.is_err());
    }

    #[test]
    fn test_job_payload_serde_roundtrip() {
        let payload = JobPayload {
            id: "job-123".into(),
            name: "SendWelcomeEmail".into(),
            queue: "high-priority".into(),
            payload: r#"{"email":"user@example.com"}"#.into(),
            attempts: 1,
            max_attempts: 3,
            available_at_ms: 1700000000,
            base_backoff_ms: 250,
            leased_at_ms: Some(1700000100),
            traceparent: Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".into()),
            baggage: Some("userId=alice".into()),
            retry_policy: None,
        };

        let json = serde_json::to_string(&payload).unwrap();
        let decoded: JobPayload = serde_json::from_str(&json).unwrap();

        assert_eq!(decoded.id, payload.id);
        assert_eq!(decoded.name, payload.name);
        assert_eq!(decoded.queue, payload.queue);
        assert_eq!(decoded.payload, payload.payload);
        assert_eq!(decoded.attempts, payload.attempts);
        assert_eq!(decoded.max_attempts, payload.max_attempts);
        assert_eq!(decoded.available_at_ms, payload.available_at_ms);
        assert_eq!(decoded.base_backoff_ms, 250);
        assert_eq!(decoded.leased_at_ms, Some(1700000100));
        assert_eq!(
            decoded.traceparent,
            Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".into())
        );
        assert_eq!(decoded.baggage, Some("userId=alice".into()));
    }

    #[cfg(feature = "redis-queue")]
    #[test]
    fn test_redis_queue_builder_and_validation() {
        let queue = RedisQueue::connect("redis://127.0.0.1:6379").unwrap();
        assert_eq!(queue.queue_name(), "default");

        let custom = queue.with_queue("orders");
        assert_eq!(custom.queue_name(), "orders");

        let err = RedisQueue::connect("invalid://:::not a url").unwrap_err();
        assert!(matches!(err, SyathirError::Config(_)));
    }

    #[cfg(feature = "redis-queue")]
    #[tokio::test]
    async fn test_redis_queue_unreachable_server_graceful_error() {
        let queue = RedisQueue::connect("redis://127.0.0.1:16379").unwrap();

        let push_res = queue.push_payload("test_job", "{}", 3).await;
        assert!(push_res.is_err());
        assert!(matches!(push_res.unwrap_err(), SyathirError::Internal(_)));

        let pop_res = queue.pop_payload().await;
        assert!(pop_res.is_err());
        assert!(matches!(pop_res.unwrap_err(), SyathirError::Internal(_)));

        let len_res = queue.count().await;
        assert!(len_res.is_err());
        assert!(matches!(len_res.unwrap_err(), SyathirError::Internal(_)));

        let queue_trait: &dyn Queue = &queue;
        assert!(queue_trait.push(Box::new(FailingJob)).await.is_err());
        assert!(queue_trait.pop().await.is_err());
        assert_eq!(queue_trait.len().await, 0);
    }

    #[tokio::test]
    async fn test_worker_processes_jobs_and_handles_empty() {
        let queue = Arc::new(MemoryQueue::new());
        let hits = Arc::new(AtomicU32::new(0));

        struct CounterJob {
            counter: Arc<AtomicU32>,
        }
        #[async_trait]
        impl Job for CounterJob {
            async fn handle(&self) -> Result<()> {
                self.counter.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        queue
            .push(Box::new(CounterJob {
                counter: hits.clone(),
            }))
            .await
            .unwrap();

        let worker =
            Worker::new(queue.clone()).with_sleep_interval(std::time::Duration::from_millis(10));
        assert!(worker.process_next().await.unwrap());
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        assert!(!worker.process_next().await.unwrap());
    }

    #[tokio::test]
    async fn test_unique_job_deduplication() {
        let queue = Arc::new(MemoryQueue::new());

        struct UniqueInvoiceJob {
            invoice_id: u64,
        }
        #[async_trait]
        impl Job for UniqueInvoiceJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn unique_id(&self) -> Option<String> {
                Some(format!("invoice:{}", self.invoice_id))
            }
            fn unique_for_secs(&self) -> u64 {
                60
            }
        }

        queue
            .push(Box::new(UniqueInvoiceJob { invoice_id: 42 }))
            .await
            .unwrap();
        assert_eq!(queue.len().await, 1);
        assert!(queue.is_unique_locked("invoice:42").await);

        queue
            .push(Box::new(UniqueInvoiceJob { invoice_id: 42 }))
            .await
            .unwrap();
        assert_eq!(queue.len().await, 1);

        queue
            .push(Box::new(UniqueInvoiceJob { invoice_id: 99 }))
            .await
            .unwrap();
        assert_eq!(queue.len().await, 2);

        let job = queue.pop().await.unwrap().unwrap();
        let job_id = job.job_id().unwrap();
        queue.ack(job_id).await.unwrap();
        assert!(!queue.is_unique_locked("invoice:42").await);

        queue
            .push(Box::new(UniqueInvoiceJob { invoice_id: 42 }))
            .await
            .unwrap();
        assert_eq!(queue.len().await, 2);
    }

    #[tokio::test]
    async fn test_worker_retries_and_moves_to_dlq_on_memory_queue() {
        let queue = Arc::new(MemoryQueue::new());
        let attempts_seen = Arc::new(AtomicU32::new(0));

        struct AlwaysFails {
            counter: Arc<AtomicU32>,
        }
        #[async_trait]
        impl Job for AlwaysFails {
            async fn handle(&self) -> Result<()> {
                self.counter.fetch_add(1, Ordering::SeqCst);
                Err(SyathirError::Internal("downstream unavailable".into()))
            }
            fn max_retries(&self) -> u32 {
                2
            }
            fn base_backoff_ms(&self) -> u64 {
                0
            }
            fn job_name(&self) -> &str {
                "always_fails"
            }
        }

        queue
            .push(Box::new(AlwaysFails {
                counter: attempts_seen.clone(),
            }))
            .await
            .unwrap();

        let worker = Worker::new(queue.clone());

        assert!(worker.process_next().await.is_err());
        assert_eq!(attempts_seen.load(Ordering::SeqCst), 1);
        assert_eq!(queue.dlq_len().await, 0);

        assert!(worker.process_next().await.is_err());
        assert_eq!(attempts_seen.load(Ordering::SeqCst), 2);
        assert_eq!(queue.dlq_len().await, 1);
        assert_eq!(queue.len().await, 0);
    }
}

#[cfg(all(test, feature = "database-queue"))]
mod database_queue_tests {
    use super::*;
    use syathir_orm::{ConnectionTrait, Db, TransactionTrait};

    struct EmailJob(&'static str);

    #[async_trait]
    impl Job for EmailJob {
        async fn handle(&self) -> Result<()> {
            Ok(())
        }
        fn job_name(&self) -> &str {
            "send_email"
        }
        fn serialize_payload(&self) -> Result<String> {
            Ok(self.0.to_string())
        }
    }

    async fn sqlite_queue() -> DatabaseQueue {
        let db = Db::memory().await.unwrap().conn;
        let queue = DatabaseQueue::new(db);
        queue.ensure_table().await.unwrap();
        queue
    }

    #[tokio::test]
    async fn ensure_table_is_idempotent() {
        let queue = sqlite_queue().await;
        queue.ensure_table().await.unwrap();
        assert_eq!(queue.count().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn push_in_tx_commit_persists_job() {
        let queue = sqlite_queue().await;
        let tx = queue.db.begin().await.unwrap();
        queue
            .push_in_tx(&tx, Box::new(EmailJob("a@x.io")))
            .await
            .unwrap();
        tx.commit().await.unwrap();

        assert_eq!(queue.count().await.unwrap(), 1);
        let job = queue.pop_payload().await.unwrap().unwrap();
        assert_eq!(job.name, "send_email");
        assert_eq!(job.payload, "a@x.io");
    }

    #[tokio::test]
    async fn push_in_tx_rollback_discards_job() {
        let queue = sqlite_queue().await;
        let tx = queue.db.begin().await.unwrap();
        queue
            .push_in_tx(&tx, Box::new(EmailJob("lost@x.io")))
            .await
            .unwrap();
        tx.rollback().await.unwrap();

        assert_eq!(queue.count().await.unwrap(), 0);
        assert!(queue.pop_payload().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn pop_payload_is_fifo() {
        let queue = sqlite_queue().await;
        for i in 0..20 {
            queue.push_payload("job", &i.to_string(), 1).await.unwrap();
        }
        for i in 0..20 {
            let job = queue.pop_payload().await.unwrap().unwrap();
            assert_eq!(
                job.payload,
                i.to_string(),
                "dequeue order must match enqueue order"
            );
        }
        assert!(queue.pop_payload().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn failed_job_moves_to_dlq_and_can_be_retried() {
        let queue = sqlite_queue().await;
        queue
            .push_payload("invoice_sync", r#"{"invoice_id":42}"#, 2)
            .await
            .unwrap();

        let job1 = queue.pop_payload().await.unwrap().unwrap();
        assert_eq!(job1.attempts, 1);
        queue
            .fail(&job1.id, "gateway timeout", Some(0))
            .await
            .unwrap();
        assert_eq!(queue.failed_jobs(10).await.unwrap().len(), 0);

        let job2 = queue.pop_payload().await.unwrap().unwrap();
        assert_eq!(job2.attempts, 2);
        queue
            .fail(&job2.id, "permanent upstream 500", Some(0))
            .await
            .unwrap();

        assert_eq!(queue.count().await.unwrap(), 0);
        let failed = queue.failed_jobs(10).await.unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].job_name, "invoice_sync");
        assert_eq!(failed[0].attempts, 2);
        assert_eq!(failed[0].error, "permanent upstream 500");
        assert_eq!(failed[0].payload.as_deref(), Some(r#"{"invoice_id":42}"#));

        assert!(queue.retry_failed(&job2.id).await.unwrap());
        assert_eq!(queue.failed_jobs(10).await.unwrap().len(), 0);
        assert_eq!(queue.count().await.unwrap(), 1);

        let retried = queue.pop_payload().await.unwrap().unwrap();
        assert_eq!(retried.id, job2.id);
        assert_eq!(retried.attempts, 1);
        assert_eq!(retried.payload, r#"{"invoice_id":42}"#);
        queue.ack(&retried.id).await.unwrap();
        assert_eq!(queue.count().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn database_queue_preserves_backoff_and_does_not_drop_job_when_dlq_fails() {
        struct CustomBackoffJob;
        #[async_trait]
        impl Job for CustomBackoffJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn job_name(&self) -> &str {
                "custom_backoff_job"
            }
            fn base_backoff_ms(&self) -> u64 {
                750
            }
            fn max_retries(&self) -> u32 {
                1
            }
        }

        let queue = sqlite_queue().await;
        queue.push(Box::new(CustomBackoffJob)).await.unwrap();
        let popped = queue.pop().await.unwrap().unwrap();
        assert_eq!(popped.base_backoff_ms(), 750);

        queue
            .db
            .execute_unprepared(&format!("DROP TABLE {}_failed", queue.table_name()))
            .await
            .unwrap();

        let job_id = popped.job_id().unwrap().to_string();

        assert!(queue.fail(&job_id, "dlq down", Some(0)).await.is_err());
        assert_eq!(queue.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn test_worker_job_timeout() {
        struct HangingJob;
        #[async_trait]
        impl Job for HangingJob {
            async fn handle(&self) -> Result<()> {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                Ok(())
            }
            fn job_name(&self) -> &str {
                "hanging_job"
            }
            fn max_retries(&self) -> u32 {
                1
            }
        }

        let queue = Arc::new(MemoryQueue::new());
        queue.push(Box::new(HangingJob)).await.unwrap();

        let worker =
            Worker::new(queue.clone()).with_job_timeout(std::time::Duration::from_millis(50));

        let res = worker.process_next().await;
        assert!(res.is_err());
        match res.unwrap_err() {
            SyathirError::Timeout(msg) => {
                assert!(msg.contains("hanging_job"));
            }
            other => panic!("Expected SyathirError::Timeout, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_push_batch_and_stats() {
        struct SimpleBatchJob;
        #[async_trait]
        impl Job for SimpleBatchJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn job_name(&self) -> &str {
                "simple_batch_job"
            }
        }

        let queue = Arc::new(MemoryQueue::new());
        let jobs: Vec<Box<dyn Job>> = vec![
            Box::new(SimpleBatchJob),
            Box::new(SimpleBatchJob),
            Box::new(SimpleBatchJob),
        ];

        queue.push_batch(jobs).await.unwrap();

        let initial_stats = queue.stats().await.unwrap();
        assert_eq!(initial_stats.pending, 3);
        assert_eq!(initial_stats.in_flight, 0);
        assert_eq!(initial_stats.failed, 0);

        let worker = Worker::new(queue.clone());
        let processed = worker.process_next().await.unwrap();
        assert!(processed);

        let after_stats = queue.stats().await.unwrap();
        assert_eq!(after_stats.pending, 2);
        assert_eq!(after_stats.in_flight, 0);
    }

    #[tokio::test]
    async fn test_delayed_job_execution() {
        struct DelayedJob {
            delay_ms: u64,
        }

        #[async_trait]
        impl Job for DelayedJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn job_name(&self) -> &str {
                "delayed_job"
            }
            fn delay_ms(&self) -> u64 {
                self.delay_ms
            }
        }

        let queue = Arc::new(MemoryQueue::new());

        queue
            .push(Box::new(DelayedJob { delay_ms: 150 }))
            .await
            .unwrap();

        assert!(queue.pop().await.unwrap().is_none());
        assert_eq!(queue.drain(1).await.unwrap(), 0);

        tokio::time::sleep(tokio::time::Duration::from_millis(160)).await;

        let popped = queue.pop().await.unwrap();
        assert!(popped.is_some());
        assert_eq!(popped.unwrap().job_name(), "delayed_job");
    }

    #[tokio::test]
    async fn test_database_queue_poison_reclaim_dlq_trait_and_non_retryable_alert() {
        use crate::alerts::{AlertKind, InMemoryAlertSink};
        use crate::retry::{RetryCondition, RetryPolicy};

        let db = syathir_orm::Db::memory().await.unwrap();
        let registry = Arc::new(JobRegistry::new());
        registry.register("PoisonJob", |_payload| async { Ok(()) });
        registry.register("ValidationFailJob", |_payload| async {
            Err(SyathirError::Validation("invalid input payload".into()))
        });

        let queue = Arc::new(
            DatabaseQueue::new(db.conn.clone())
                .with_registry(registry)
                .with_visibility_timeout(std::time::Duration::from_millis(30)),
        );
        queue.ensure_table().await.unwrap();

        // 1. Non-retryable Validation error with TransientOnly immediately routes to DLQ on attempt 1 + sends Worker alert.
        struct BadValidationJob;
        #[async_trait]
        impl Job for BadValidationJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn job_name(&self) -> &str {
                "ValidationFailJob"
            }
            fn retry_policy(&self) -> Option<RetryPolicy> {
                Some(RetryPolicy::fixed(5, 50).with_condition(RetryCondition::TransientOnly))
            }
        }
        queue.push(Box::new(BadValidationJob)).await.unwrap();

        let alerts = Arc::new(InMemoryAlertSink::new());
        let worker = Worker::new(queue.clone())
            .with_alert_sink(alerts.clone())
            .without_restart_signal();
        let err = worker.process_next().await.unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));

        let failed_via_trait = Queue::list_failed(&*queue).await.unwrap();
        assert_eq!(failed_via_trait.len(), 1);
        assert_eq!(failed_via_trait[0].job_name, "ValidationFailJob");
        assert!(alerts
            .events()
            .iter()
            .any(|e| matches!(e.kind, AlertKind::WorkerJobDeadLettered)));

        assert!(
            Queue::retry_failed(&*queue, &failed_via_trait[0].metadata.job_id)
                .await
                .unwrap()
        );
        Queue::clear_failed(&*queue).await.unwrap();
        assert!(Queue::list_failed(&*queue).await.unwrap().is_empty());

        // Drain retried item cleanly then test expired-lease poison reclaim at attempts >= max_attempts.
        let _ = worker.process_next().await;
        Queue::clear_failed(&*queue).await.unwrap();

        struct SingleAttemptPoisonJob;
        #[async_trait]
        impl Job for SingleAttemptPoisonJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn job_name(&self) -> &str {
                "PoisonJob"
            }
            fn max_retries(&self) -> u32 {
                1
            }
        }
        queue.push(Box::new(SingleAttemptPoisonJob)).await.unwrap();
        let _crashed_pop = queue.pop().await.unwrap().unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(45)).await;

        // Next pop must move the expired poison job (attempts == max_attempts == 1) to DLQ instead of returning it.
        assert!(queue.pop().await.unwrap().is_none());
        let dlq_after_poison = Queue::list_failed(&*queue).await.unwrap();
        assert_eq!(dlq_after_poison.len(), 1);
        assert_eq!(dlq_after_poison[0].job_name, "PoisonJob");
    }

    #[tokio::test]
    async fn test_database_queue_unique_id_deduplication() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let queue = DatabaseQueue::new(db.conn.clone()).with_queue("uniq_q");
        queue.ensure_table().await.unwrap();

        struct UniqueReportJob(String);
        #[async_trait]
        impl Job for UniqueReportJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn job_name(&self) -> &str {
                "UniqueReportJob"
            }
            fn unique_id(&self) -> Option<String> {
                Some(self.0.clone())
            }
        }

        queue
            .push(Box::new(UniqueReportJob("inv-42".into())))
            .await
            .unwrap();
        queue
            .push(Box::new(UniqueReportJob("inv-42".into())))
            .await
            .unwrap();
        assert_eq!(queue.count().await.unwrap(), 1);

        let popped = queue.pop().await.unwrap().unwrap();
        queue.ack(popped.job_id().unwrap()).await.unwrap();
        assert_eq!(queue.count().await.unwrap(), 0);

        // Once acknowledged, the same unique_id can be enqueued again.
        queue
            .push(Box::new(UniqueReportJob("inv-42".into())))
            .await
            .unwrap();
        assert_eq!(queue.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn database_queue_saturates_large_delays_without_negative_wrap() {
        let queue = sqlite_queue().await;

        struct DelayJob;
        #[async_trait]
        impl Job for DelayJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn job_name(&self) -> &str {
                "DelayJob"
            }
            fn max_retries(&self) -> u32 {
                3
            }
        }

        // 1. `fail_fenced` with u64::MAX delay must saturate `available_at` to i64::MAX.
        queue.push(Box::new(DelayJob)).await.unwrap();
        let popped = queue.pop_payload().await.unwrap().expect("job popped");
        queue
            .fail_fenced(&popped.id, Some(1), "transient", Some(u64::MAX))
            .await
            .unwrap();
        assert!(
            queue.pop_payload().await.unwrap().is_none(),
            "saturated retry delay must not be immediately runnable"
        );

        // 2. `push_payload_delay_conn` with u64::MAX delay must also saturate to i64::MAX.
        let id2 = queue
            .push_payload_delay_conn(&queue.db, "DelayJob", "{}", 3, u64::MAX)
            .await
            .unwrap();
        assert!(
            queue.pop_payload().await.unwrap().is_none(),
            "saturated push delay must not wrap negative and become immediately runnable"
        );
        let row = queue
            .db
            .query_one(syathir_orm::Statement::from_sql_and_values(
                syathir_orm::DatabaseBackend::Sqlite,
                "SELECT available_at FROM _syathir_jobs WHERE id = ?",
                [id2.into()],
            ))
            .await
            .unwrap()
            .expect("row present");
        let avail: i64 = row.try_get("", "available_at").unwrap();
        assert_eq!(avail, i64::MAX);
    }
}
