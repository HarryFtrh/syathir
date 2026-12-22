use super::*;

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
        assert!(snaps
            .iter()
            .any(|s| s.name == "high" && s.state == "stopped" && s.restarts == 0));
        assert!(snaps
            .iter()
            .any(|s| s.name == "default" && s.state == "stopped" && s.restarts == 0));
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

        let res = tokio::time::timeout(std::time::Duration::from_secs(3), worker.run_pool(2)).await;
        assert!(
            res.is_ok(),
            "run_pool(2) hung instead of exiting on max_jobs"
        );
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
