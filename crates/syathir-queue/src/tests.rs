#[cfg(test)]
use async_trait::async_trait;
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use syathir_core::{Result, SyathirError};
#[cfg(test)]
pub use super::*;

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
            0 // zero delay for instantaneous unit test execution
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

        // Attempt 1 fails, reenqueued
        let processed = queue.drain(1).await.unwrap();
        assert_eq!(processed, 0);
        assert_eq!(queue.len().await, 1);

        // Attempt 2 fails, reenqueued
        let processed = queue.drain(1).await.unwrap();
        assert_eq!(processed, 0);
        assert_eq!(queue.len().await, 1);

        // Attempt 3 succeeds!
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
            0 // zero delay for test
        }
    }

    #[tokio::test]
    async fn exceeds_retries_goes_to_dlq() {
        let queue = MemoryQueue::new();
        queue.push(Box::new(FailingJob)).await.unwrap();

        // Attempt 1 fails, reenqueued
        queue.drain(1).await.unwrap();
        assert_eq!(queue.len().await, 1);
        assert_eq!(queue.dlq_len().await, 0);

        // Attempt 2 fails, exceeds max_retries -> DLQ!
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

        // Capped at max 2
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

        // Non-existent job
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
        assert_eq!(decoded.traceparent, Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".into()));
        assert_eq!(decoded.baggage, Some("userId=alice".into()));
    }

    #[cfg(feature = "redis-driver")]
    #[test]
    fn test_redis_queue_builder_and_validation() {
        // Valid URL
        let queue = RedisQueue::connect("redis://127.0.0.1:6379").unwrap();
        assert_eq!(queue.queue_name(), "default");

        let custom = queue.with_queue("orders");
        assert_eq!(custom.queue_name(), "orders");

        // Invalid URL
        let err = RedisQueue::connect("invalid://:::not a url").unwrap_err();
        assert!(matches!(err, SyathirError::Config(_)));
    }

    #[cfg(feature = "redis-driver")]
    #[tokio::test]
    async fn test_redis_queue_unreachable_server_graceful_error() {
        // Connect to an unused port on localhost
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

        // Test Queue trait implementation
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

        let worker = Worker::new(queue.clone()).with_sleep_interval(std::time::Duration::from_millis(10));
        assert!(worker.process_next().await.unwrap());
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Next poll returns false as queue is now empty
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

        // First push succeeds
        queue.push(Box::new(UniqueInvoiceJob { invoice_id: 42 })).await.unwrap();
        assert_eq!(queue.len().await, 1);
        assert!(queue.is_unique_locked("invoice:42").await);

        // Duplicate push with same unique_id within TTL is deduplicated (ignored)
        queue.push(Box::new(UniqueInvoiceJob { invoice_id: 42 })).await.unwrap();
        assert_eq!(queue.len().await, 1);

        // Push with different unique_id succeeds
        queue.push(Box::new(UniqueInvoiceJob { invoice_id: 99 })).await.unwrap();
        assert_eq!(queue.len().await, 2);

        // Pop first job and ack it -> releases unique lock
        let job = queue.pop().await.unwrap().unwrap();
        let job_id = job.job_id().unwrap();
        queue.ack(job_id).await.unwrap();
        assert!(!queue.is_unique_locked("invoice:42").await);

        // Now pushing invoice 42 succeeds again
        queue.push(Box::new(UniqueInvoiceJob { invoice_id: 42 })).await.unwrap();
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
        // Attempt 1 fails -> re-queued via Queue::fail
        assert!(worker.process_next().await.is_err());
        assert_eq!(attempts_seen.load(Ordering::SeqCst), 1);
        assert_eq!(queue.dlq_len().await, 0);

        // Attempt 2 fails -> reaches max_retries (2) -> moved to DLQ!
        assert!(worker.process_next().await.is_err());
        assert_eq!(attempts_seen.load(Ordering::SeqCst), 2);
        assert_eq!(queue.dlq_len().await, 1);
        assert_eq!(queue.len().await, 0);
    }
}

#[cfg(all(test, feature = "database-driver"))]
mod database_queue_tests {
    use super::*;
    use sea_orm::{ConnectOptions, ConnectionTrait, Database, TransactionTrait};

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
        let mut opts = ConnectOptions::new("sqlite::memory:");
        // Single connection: every pooled connection to `sqlite::memory:` is a separate database.
        opts.max_connections(1).min_connections(1).sqlx_logging(false);
        let db = Database::connect(opts).await.unwrap();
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
        queue.push_in_tx(&tx, Box::new(EmailJob("a@x.io"))).await.unwrap();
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
        queue.push_in_tx(&tx, Box::new(EmailJob("lost@x.io"))).await.unwrap();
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
            assert_eq!(job.payload, i.to_string(), "dequeue order must match enqueue order");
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

        // First attempt fails -> released back to main queue
        let job1 = queue.pop_payload().await.unwrap().unwrap();
        assert_eq!(job1.attempts, 1);
        queue
            .fail(&job1.id, "gateway timeout", Some(0))
            .await
            .unwrap();
        assert_eq!(queue.failed_jobs(10).await.unwrap().len(), 0);

        // Second attempt reaches max_attempts (2) -> moved to {table}_failed DLQ!
        let job2 = queue.pop_payload().await.unwrap().unwrap();
        assert_eq!(job2.attempts, 2);
        queue
            .fail(&job2.id, "permanent upstream 500", Some(0))
            .await
            .unwrap();

        // Main queue is now empty, and DLQ has the failed job with full payload & error
        assert_eq!(queue.count().await.unwrap(), 0);
        let failed = queue.failed_jobs(10).await.unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].job_name, "invoice_sync");
        assert_eq!(failed[0].attempts, 2);
        assert_eq!(failed[0].error, "permanent upstream 500");
        assert_eq!(
            failed[0].payload.as_deref(),
            Some(r#"{"invoice_id":42}"#)
        );

        // Re-enqueue from DLQ via retry_failed()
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

        // Drop the failed table to simulate a transient DLQ failure
        queue
            .db
            .execute_unprepared(&format!("DROP TABLE {}_failed", queue.table_name()))
            .await
            .unwrap();

        let job_id = popped.job_id().unwrap().to_string();
        // Failing when DLQ table is unavailable must return Err AND keep the job in the active table unreserved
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

        let worker = Worker::new(queue.clone())
            .with_job_timeout(std::time::Duration::from_millis(50));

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
        // Push a job delayed by 150ms
        queue.push(Box::new(DelayedJob { delay_ms: 150 })).await.unwrap();

        // Immediately popping or draining should find nothing available
        assert!(queue.pop().await.unwrap().is_none());
        assert_eq!(queue.drain(1).await.unwrap(), 0);

        // Wait until delay elapses
        tokio::time::sleep(tokio::time::Duration::from_millis(160)).await;

        // Now the job is ready
        let popped = queue.pop().await.unwrap();
        assert!(popped.is_some());
        assert_eq!(popped.unwrap().job_name(), "delayed_job");
    }
}

