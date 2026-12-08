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

        let ran1 = schedule.run_due().await.unwrap();
        assert_eq!(ran1, vec!["hourly_job"]);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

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

        let task_clone = task.clone();
        let handle = tokio::spawn(async move {
            let res = task_clone.fire().await.unwrap();
            assert!(res);
        });

        tokio::time::sleep(Duration::from_millis(10)).await;

        let res2 = task.fire().await.unwrap();
        assert!(!res2);

        handle.await.unwrap();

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

        let handle1 = tokio::spawn(async move {
            schedule_node1.run_due().await.unwrap()
        });
        let handle2 = tokio::spawn(async move {
            schedule_node2.run_due().await.unwrap()
        });

        let (res1, res2) = tokio::join!(handle1, handle2);
        let ran1 = res1.unwrap();
        let ran2 = res2.unwrap();

        assert_eq!(ran1.len() + ran2.len(), 1);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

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

        assert_eq!(sched_a.run_due().await.unwrap().len(), 1);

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

        let acquired = driver.acquire("cron:sync_orders", Duration::from_secs(5)).await.unwrap();
        assert!(acquired);

        let second = driver.acquire("cron:sync_orders", Duration::from_secs(5)).await.unwrap();
        assert!(!second);

        driver.release("cron:sync_orders").await.unwrap();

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
