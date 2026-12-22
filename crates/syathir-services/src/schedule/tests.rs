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

    let handle1 = tokio::spawn(async move { schedule_node1.run_due().await.unwrap() });
    let handle2 = tokio::spawn(async move { schedule_node2.run_due().await.unwrap() });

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
    let ok_task = Task::every(
        "ok_task",
        Duration::from_millis(10),
        job(|| async { Ok(()) }),
    )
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
    let task_utc = Task::cron("utc_task", "* * * * *", job(|| async { Ok(()) })).utc();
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

    let acquired = driver
        .acquire("cron:sync_orders", Duration::from_secs(5))
        .await
        .unwrap();
    assert!(acquired);

    let second = driver
        .acquire("cron:sync_orders", Duration::from_secs(5))
        .await
        .unwrap();
    assert!(!second);

    driver.release("cron:sync_orders").await.unwrap();

    let third = driver
        .acquire("cron:sync_orders", Duration::from_secs(5))
        .await
        .unwrap();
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
    assert_eq!(
        desc[3],
        ("day_time".to_string(), "cron:30 14 * * *".to_string())
    );
    assert_eq!(
        desc[4],
        ("week".to_string(), "cron:0 0 * * SUN".to_string())
    );
    assert_eq!(desc[5], ("month".to_string(), "cron:0 0 1 * *".to_string()));
}

#[tokio::test]
async fn test_task_retry_policy_history_dead_letter_replay_and_alerts() {
    let store = Arc::new(InMemoryScheduleStore::new());
    let alerts = Arc::new(InMemoryAlertSink::new());
    let attempts_flaky = Arc::new(AtomicUsize::new(0));
    let af = attempts_flaky.clone();

    let flaky_task = Task::every(
        "flaky_sync",
        Duration::from_secs(60),
        job(move || {
            let af = af.clone();
            async move {
                let n = af.fetch_add(1, Ordering::SeqCst) + 1;
                if n < 2 {
                    Err(SyathirError::Database("temporary connection drop".into()))
                } else {
                    Ok(())
                }
            }
        }),
    )
    .with_retry_policy(RetryPolicy::fixed(3, 5).with_condition(RetryCondition::TransientOnly));

    let should_recover = Arc::new(AtomicBool::new(false));
    let sr = should_recover.clone();
    let failing_task = Task::every(
        "always_bad",
        Duration::from_secs(60),
        job(move || {
            let sr = sr.clone();
            async move {
                if sr.load(Ordering::SeqCst) {
                    Ok(())
                } else {
                    Err(SyathirError::Internal("downstream outage".into()))
                }
            }
        }),
    )
    .with_retry_policy(RetryPolicy::fixed(2, 5))
    .alert_after_failures(2);

    let schedule = Schedule::new()
        .with_store(store.clone())
        .with_alert_sink(alerts.clone())
        .task(flaky_task)
        .task(failing_task);

    let ran = schedule.run_all().await.unwrap();
    assert_eq!(ran, vec!["flaky_sync"]);

    let flaky_runs = store.list_runs(Some("flaky_sync"), 10).await.unwrap();
    assert_eq!(flaky_runs.len(), 2);
    assert_eq!(flaky_runs[0].status, ScheduleRunStatus::Succeeded);
    assert_eq!(flaky_runs[1].status, ScheduleRunStatus::Retrying);
    assert!(flaky_runs[0].traceparent.is_some());

    // Trigger a second consecutive failure to cross consecutive-failure threshold.
    let _ = schedule.tasks()[1].fire().await;

    let dlq = store.list_dead_letters(10).await.unwrap();
    assert_eq!(dlq.len(), 2);
    assert_eq!(dlq[0].task_name, "always_bad");
    assert_eq!(dlq[0].attempts, 2);

    let evs = alerts.events();
    assert!(evs
        .iter()
        .any(|e| matches!(e.kind, AlertKind::TaskDeadLettered)));
    assert!(evs
        .iter()
        .any(|e| matches!(e.kind, AlertKind::ConsecutiveFailures { count: 2 })));

    // Replay dead letter after outage clears.
    should_recover.store(true, Ordering::SeqCst);
    let dlq_id = dlq[0].id.clone();
    assert!(schedule.replay_dead_letter(&dlq_id).await.unwrap());
    let replayed = store.get_dead_letter(&dlq_id).await.unwrap().unwrap();
    assert!(replayed.replayed_at_ms.is_some());
}

#[cfg(feature = "database-schedule")]
#[tokio::test]
async fn test_database_schedule_store_lock_extend_and_panic_release() {
    let db = syathir_orm::Db::memory().await.unwrap().conn;
    let lock_driver = Arc::new(DatabaseScheduleLockDriver::new(db.clone()));
    lock_driver.ensure_table().await.unwrap();
    let store = Arc::new(DatabaseScheduleStore::new(db));
    store.ensure_tables().await.unwrap();

    assert!(lock_driver
        .acquire("ext_key", Duration::from_secs(1))
        .await
        .unwrap());
    assert!(lock_driver
        .extend("ext_key", Duration::from_secs(10))
        .await
        .unwrap());
    lock_driver.release("ext_key").await.unwrap();

    let alerts = Arc::new(InMemoryAlertSink::new());
    let panic_task = Task::every(
        "panicky_cron",
        Duration::from_secs(60),
        job(|| async { panic!("unexpected task panic") }),
    )
    .on_one_server();

    let schedule = Schedule::new()
        .with_lock_driver(lock_driver.clone())
        .with_store(store.clone())
        .with_alert_sink(alerts.clone())
        .task(panic_task);

    let err = schedule.tasks()[0].fire().await.unwrap_err();
    assert!(err.to_string().contains("panicked"));

    // Lock MUST be released even after panic.
    assert!(
        lock_driver
            .acquire("schedule:exec:panicky_cron", Duration::from_secs(5))
            .await
            .unwrap(),
        "exec lock leaked after task panic"
    );
    lock_driver
        .release("schedule:exec:panicky_cron")
        .await
        .unwrap();

    let runs = store.list_runs(Some("panicky_cron"), 10).await.unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, ScheduleRunStatus::DeadLettered);
    assert_eq!(store.list_dead_letters(10).await.unwrap().len(), 1);
}

#[cfg(feature = "notify")]
#[tokio::test]
async fn test_notifier_alert_sink_delivers_mail_and_db_notifications() {
    use crate::mail::{Mail, MemoryMailer};
    use crate::notify::{Channel, Notifiable, Notifier};

    struct OpsAdmin;
    impl Notifiable for OpsAdmin {
        fn route_notification_for_mail(&self) -> Option<String> {
            Some("ops@example.com".to_string())
        }
        fn key(&self) -> String {
            "ops-admin".to_string()
        }
    }

    let mail_store = MemoryMailer::new();
    let (notifier, fake) = Notifier::fake();
    let notifier = notifier.with_mail(Mail::memory(mail_store.clone()));
    let sink = NotifierAlertSink::new(notifier, Arc::new(OpsAdmin))
        .with_channels(vec![Channel::Mail, Channel::Database]);
    let ev = AlertEvent::from_params(AlertEventParams {
        source: AlertSource::Scheduler,
        kind: AlertKind::TaskDeadLettered,
        severity: AlertSeverity::Critical,
        task_or_job: "nightly_invoice_rollup".into(),
        attempt: 3,
        max_attempts: 3,
        message: "SQL connection timeout".into(),
        traceparent: Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".into()),
    });
    sink.notify(&ev).await.unwrap();
    fake.assert_sent_times("ops-admin", 1).await;
    assert_eq!(mail_store.all().await.len(), 1);
    assert!(mail_store.assert_sent_to("ops@example.com").await);
}

#[tokio::test]
async fn test_schedule_run_until_graceful_shutdown() {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let schedule = Schedule::new().task(Task::every(
        "fast_tick",
        Duration::from_millis(25),
        job(move || {
            let h = h.clone();
            async move {
                h.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }),
    ));

    schedule
        .run_until(async {
            tokio::time::sleep(Duration::from_millis(90)).await;
        })
        .await
        .unwrap();
    assert!(hits.load(Ordering::SeqCst) >= 2);
}

#[cfg(feature = "database-schedule")]
#[tokio::test]
async fn test_database_schedule_lock_driver_propagates_expired_cleanup_error() {
    let db = syathir_orm::Db::memory().await.unwrap().conn;
    let driver = DatabaseScheduleLockDriver::new(db);
    // Deliberately omit ensure_table(): expired-lock cleanup must fail closed instead of returning Ok(false).
    let err = driver
        .acquire("cron:missing_table", Duration::from_secs(5))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("cleanup expired schedule lock"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn test_distributed_task_emits_alert_when_lock_release_fails() {
    struct FailingReleaseDriver {
        allow_exec: bool,
    }
    #[async_trait]
    impl ScheduleLockDriver for FailingReleaseDriver {
        async fn acquire(&self, key: &str, _ttl: Duration) -> Result<bool> {
            if key.starts_with("schedule:exec:") {
                Ok(self.allow_exec)
            } else {
                Ok(true)
            }
        }
        async fn release(&self, _key: &str) -> Result<()> {
            Err(SyathirError::Internal(
                "simulated lock release failure".into(),
            ))
        }
    }

    // Case 1: Exec lock already held -> slot lock release fails -> emits LockReleaseFailed alert.
    let alerts1 = Arc::new(InMemoryAlertSink::new());
    let sched1 = Schedule::new()
        .with_lock_driver(Arc::new(FailingReleaseDriver { allow_exec: false }))
        .with_alert_sink(alerts1.clone())
        .task(
            Task::every(
                "slot_rel_fail",
                Duration::from_secs(60),
                job(|| async { Ok(()) }),
            )
            .on_one_server(),
        );
    assert!(!sched1.tasks()[0].fire().await.unwrap());
    assert!(alerts1
        .events()
        .iter()
        .any(|e| e.kind == AlertKind::LockReleaseFailed));

    // Case 2: Exec succeeds -> exec lock release fails -> emits LockReleaseFailed alert.
    let alerts2 = Arc::new(InMemoryAlertSink::new());
    let sched2 = Schedule::new()
        .with_lock_driver(Arc::new(FailingReleaseDriver { allow_exec: true }))
        .with_alert_sink(alerts2.clone())
        .task(
            Task::every(
                "exec_rel_fail",
                Duration::from_secs(60),
                job(|| async { Ok(()) }),
            )
            .on_one_server(),
        );
    assert!(sched2.tasks()[0].fire().await.unwrap());
    assert!(alerts2
        .events()
        .iter()
        .any(|e| e.kind == AlertKind::LockReleaseFailed));
}

#[test]
fn test_cron_helpers_parse_and_fire_on_expected_weekdays() {
    use chrono::{Datelike, TimeZone, Timelike, Weekday};

    // Anchor: Wednesday, 2026-01-07 12:00:00 UTC.
    let anchor = chrono::Utc.with_ymd_and_hms(2026, 1, 7, 12, 0, 0).unwrap();

    let every_min_s = get_or_parse_cron_schedule(&every_minute()).unwrap();
    assert_eq!(
        every_min_s.after(&anchor).next().unwrap(),
        chrono::Utc.with_ymd_and_hms(2026, 1, 7, 12, 1, 0).unwrap()
    );

    let hourly_s = get_or_parse_cron_schedule(&hourly()).unwrap();
    assert_eq!(
        hourly_s.after(&anchor).next().unwrap(),
        chrono::Utc.with_ymd_and_hms(2026, 1, 7, 13, 0, 0).unwrap()
    );

    let daily_s = get_or_parse_cron_schedule(&daily()).unwrap();
    assert_eq!(
        daily_s.after(&anchor).next().unwrap(),
        chrono::Utc.with_ymd_and_hms(2026, 1, 8, 0, 0, 0).unwrap()
    );

    let daily_at_s = get_or_parse_cron_schedule(&daily_at(14, 30)).unwrap();
    let next_daily_at = daily_at_s.after(&anchor).next().unwrap();
    assert_eq!((next_daily_at.hour(), next_daily_at.minute()), (14, 30));

    let weekly_s = get_or_parse_cron_schedule(&weekly()).unwrap();
    let next_weekly = weekly_s.after(&anchor).next().unwrap();
    assert_eq!(next_weekly.weekday(), Weekday::Sun);
    assert_eq!(
        next_weekly,
        chrono::Utc.with_ymd_and_hms(2026, 1, 11, 0, 0, 0).unwrap()
    );

    let monthly_s = get_or_parse_cron_schedule(&monthly()).unwrap();
    let next_monthly = monthly_s.after(&anchor).next().unwrap();
    assert_eq!(next_monthly.day(), 1);
    assert_eq!(
        next_monthly,
        chrono::Utc.with_ymd_and_hms(2026, 2, 1, 0, 0, 0).unwrap()
    );

    let weekdays_s = get_or_parse_cron_schedule(&weekdays()).unwrap();
    let wd: Vec<Weekday> = weekdays_s
        .after(&anchor)
        .take(5)
        .map(|t| t.weekday())
        .collect();
    assert_eq!(
        wd,
        vec![
            Weekday::Thu,
            Weekday::Fri,
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
        ]
    );

    let weekends_s = get_or_parse_cron_schedule(&weekends()).unwrap();
    let we: Vec<Weekday> = weekends_s
        .after(&anchor)
        .take(2)
        .map(|t| t.weekday())
        .collect();
    assert_eq!(we, vec![Weekday::Sat, Weekday::Sun]);
}

#[tokio::test]
async fn test_invalid_timezone_offset_returns_error() {
    let task = Task::cron("bad_tz", every_minute(), job(|| async { Ok(()) }))
        .with_timezone_offset(999_999);
    let err = task.is_due().await.unwrap_err();
    assert!(matches!(err, SyathirError::Config(_)));
    let fire_err = task.fire().await.unwrap_err();
    assert!(matches!(fire_err, SyathirError::Config(_)));
}

#[tokio::test]
async fn test_schedule_lock_per_acquisition_fencing_token() {
    let driver = InMemoryScheduleLockDriver::new();
    let tok1 = driver
        .acquire_with_token("fenced_key", Duration::from_millis(30))
        .await
        .unwrap()
        .expect("first acquire");

    tokio::time::sleep(Duration::from_millis(50)).await;

    let tok2 = driver
        .acquire_with_token("fenced_key", Duration::from_secs(5))
        .await
        .unwrap()
        .expect("second acquire after expiry");
    assert_ne!(tok1, tok2);

    // Stale token from the same driver instance must neither extend nor release the new lock.
    assert!(!driver
        .extend_with_token("fenced_key", &tok1, Duration::from_secs(5))
        .await
        .unwrap());
    driver
        .release_with_token("fenced_key", &tok1)
        .await
        .unwrap();
    assert!(driver
        .acquire_with_token("fenced_key", Duration::from_secs(5))
        .await
        .unwrap()
        .is_none());

    assert!(driver
        .extend_with_token("fenced_key", &tok2, Duration::from_secs(5))
        .await
        .unwrap());
    driver
        .release_with_token("fenced_key", &tok2)
        .await
        .unwrap();
    assert!(driver
        .acquire_with_token("fenced_key", Duration::from_secs(5))
        .await
        .unwrap()
        .is_some());
}

#[cfg(feature = "database-schedule")]
#[tokio::test]
async fn test_database_schedule_lock_per_acquisition_fencing_token() {
    let db = syathir_orm::Db::memory().await.unwrap().conn;
    let driver = DatabaseScheduleLockDriver::new(db);
    driver.ensure_table().await.unwrap();

    let tok1 = driver
        .acquire_with_token("db_fenced_key", Duration::from_millis(30))
        .await
        .unwrap()
        .expect("first acquire");
    tokio::time::sleep(Duration::from_millis(50)).await;

    let tok2 = driver
        .acquire_with_token("db_fenced_key", Duration::from_secs(5))
        .await
        .unwrap()
        .expect("second acquire");
    assert_ne!(tok1, tok2);
    assert!(!driver
        .extend_with_token("db_fenced_key", &tok1, Duration::from_secs(5))
        .await
        .unwrap());
    driver
        .release_with_token("db_fenced_key", &tok1)
        .await
        .unwrap();
    assert!(driver
        .acquire_with_token("db_fenced_key", Duration::from_secs(5))
        .await
        .unwrap()
        .is_none());
    driver
        .release_with_token("db_fenced_key", &tok2)
        .await
        .unwrap();
}

#[tokio::test]
async fn test_replay_dead_letter_honors_overlap_and_on_one_server_locks() {
    let store = Arc::new(InMemoryScheduleStore::new());
    let lock_driver = Arc::new(InMemoryScheduleLockDriver::new());
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let should_fail = Arc::new(AtomicBool::new(true));

    let st = started.clone();
    let rel = release.clone();
    let sf = should_fail.clone();
    let task = Task::cron(
        "guarded_job",
        every_minute(),
        job(move || {
            let st = st.clone();
            let rel = rel.clone();
            let sf = sf.clone();
            async move {
                if sf.load(Ordering::SeqCst) {
                    return Err(SyathirError::Internal("initial failure".into()));
                }
                st.notify_one();
                rel.notified().await;
                Ok(())
            }
        }),
    )
    .without_overlapping()
    .on_one_server();

    let schedule = Schedule::new()
        .with_store(store.clone())
        .with_lock_driver(lock_driver.clone())
        .task(task);

    // First run fails in the current minute and records a DLQ entry (leaving slot lock held).
    assert!(schedule.tasks()[0].fire().await.is_err());
    let dlq = store.list_dead_letters(10).await.unwrap();
    assert_eq!(dlq.len(), 1);
    let dlq_id = dlq[0].id.clone();

    // Hold execution lock externally via another acquire -> replay must skip (Ok(false)).
    let held_tok = lock_driver
        .acquire_with_token("schedule:exec:guarded_job", Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    assert!(!schedule.replay_dead_letter(&dlq_id).await.unwrap());
    assert!(store
        .get_dead_letter(&dlq_id)
        .await
        .unwrap()
        .unwrap()
        .replayed_at_ms
        .is_none());
    lock_driver
        .release_with_token("schedule:exec:guarded_job", &held_tok)
        .await
        .unwrap();

    // Start a real in-flight replay; a concurrent replay must be skipped by overlap/exec locks.
    should_fail.store(false, Ordering::SeqCst);
    let sched_bg = schedule.clone();
    let id_bg = dlq_id.clone();
    let h = tokio::spawn(async move { sched_bg.replay_dead_letter(&id_bg).await.unwrap() });
    started.notified().await;

    assert!(!schedule.replay_dead_letter(&dlq_id).await.unwrap());
    release.notify_one();
    assert!(h.await.unwrap());
    assert!(store
        .get_dead_letter(&dlq_id)
        .await
        .unwrap()
        .unwrap()
        .replayed_at_ms
        .is_some());
}

#[tokio::test]
async fn test_schedule_store_clamps_huge_u64_limits() {
    let store = InMemoryScheduleStore::new();
    let rec = ScheduleRunRecord {
        run_id: "r1".into(),
        task_name: "t1".into(),
        attempt: 1,
        max_attempts: 1,
        status: ScheduleRunStatus::Succeeded,
        started_at_ms: 100,
        finished_at_ms: Some(101),
        duration_ms: Some(1),
        error: None,
        node_id: "n1".into(),
        traceparent: None,
        baggage: None,
    };
    store.record_run(&rec).await.unwrap();
    assert_eq!(store.list_runs(None, u64::MAX).await.unwrap().len(), 1);
    assert_eq!(store.prune_runs(u64::MAX).await.unwrap(), 1);

    let dlq = ScheduleDeadLetter {
        id: "d1".into(),
        task_name: "t1".into(),
        trigger_desc: "cron:* * * * *".into(),
        attempts: 1,
        max_attempts: 1,
        last_error: "err".into(),
        failed_at_ms: 100,
        traceparent: None,
        baggage: None,
        replayed_at_ms: None,
    };
    store.record_dead_letter(&dlq).await.unwrap();
    assert_eq!(store.list_dead_letters(u64::MAX).await.unwrap().len(), 1);
    assert_eq!(store.purge_dead_letters(Some(u64::MAX)).await.unwrap(), 1);

    #[cfg(feature = "database-schedule")]
    {
        let db = syathir_orm::Db::memory().await.unwrap().conn;
        let db_store = DatabaseScheduleStore::new(db);
        db_store.ensure_tables().await.unwrap();
        db_store.record_run(&rec).await.unwrap();
        assert_eq!(db_store.list_runs(None, u64::MAX).await.unwrap().len(), 1);
        assert_eq!(db_store.prune_runs(u64::MAX).await.unwrap(), 1);
        db_store.record_dead_letter(&dlq).await.unwrap();
        assert_eq!(db_store.list_dead_letters(u64::MAX).await.unwrap().len(), 1);
        assert_eq!(
            db_store.purge_dead_letters(Some(u64::MAX)).await.unwrap(),
            1
        );
    }
}
