use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};
use syathir_core::{Result, SyathirError};

use super::*;

#[tokio::test]
async fn durable_workflow_suspends_and_resumes_without_rerunning_completed_steps() {
    let runner = WorkflowRunner::memory();
    let step1_runs = Arc::new(AtomicUsize::new(0));
    let step2_runs = Arc::new(AtomicUsize::new(0));

    let run_po = |s1: Arc<AtomicUsize>, s2: Arc<AtomicUsize>, runner: WorkflowRunner| async move {
        runner
            .run("po-101", "purchase_approval", |ctx| {
                let s1 = s1.clone();
                let s2 = s2.clone();
                async move {
                    let draft_id: String = ctx
                        .step("create_draft", || async move {
                            s1.fetch_add(1, Ordering::SeqCst);
                            Ok("DRAFT-101".to_string())
                        })
                        .await?;

                    let Some(approval) = ctx.wait_for_signal::<Value>("cfo_approved").await? else {
                        return Ok(ctx.suspended("cfo_approved").await);
                    };

                    let approver = approval["by"].as_str().unwrap_or("unknown").to_string();
                    let final_code: String = ctx
                        .step("issue_po", || async move {
                            s2.fetch_add(1, Ordering::SeqCst);
                            Ok(format!("{draft_id}:APPROVED_BY:{approver}"))
                        })
                        .await?;

                    Ok(WorkflowOutcome::Completed(final_code))
                }
            })
            .await
    };

    let first = run_po(step1_runs.clone(), step2_runs.clone(), runner.clone())
        .await
        .unwrap();
    assert_eq!(
        first,
        WorkflowOutcome::Suspended {
            workflow_id: "po-101".to_string(),
            signal: "cfo_approved".to_string(),
        }
    );
    assert_eq!(step1_runs.load(Ordering::SeqCst), 1);
    assert_eq!(step2_runs.load(Ordering::SeqCst), 0);

    assert!(runner
        .signal("po-101", "cfo_approved", json!({ "by": "CFO" }))
        .await
        .unwrap());

    let second = run_po(step1_runs.clone(), step2_runs.clone(), runner.clone())
        .await
        .unwrap();
    assert_eq!(
        second,
        WorkflowOutcome::Completed("DRAFT-101:APPROVED_BY:CFO".to_string())
    );
    assert_eq!(step1_runs.load(Ordering::SeqCst), 1);
    assert_eq!(step2_runs.load(Ordering::SeqCst), 1);

    let third = run_po(step1_runs.clone(), step2_runs.clone(), runner.clone())
        .await
        .unwrap();
    assert_eq!(
        third,
        WorkflowOutcome::Completed("DRAFT-101:APPROVED_BY:CFO".to_string())
    );
    assert_eq!(step1_runs.load(Ordering::SeqCst), 1);
    assert_eq!(step2_runs.load(Ordering::SeqCst), 1);
}

#[cfg(feature = "database-queue")]
#[tokio::test]
async fn database_workflow_store_persists_across_runner_restarts() {
    let db = syathir_orm::Db::sqlite("sqlite::memory:").await.unwrap();
    let store = DatabaseWorkflowStore::from_db(&db);
    store.ensure_table().await.unwrap();

    let runner1 = WorkflowRunner::database(&db);
    let s1 = Arc::new(AtomicUsize::new(0));
    let s1_a = s1.clone();
    let first: WorkflowOutcome<String> = runner1
        .run("wf-db-1", "invoice_approval", |ctx| async move {
            let code: String = ctx
                .step("prepare", || async move {
                    s1_a.fetch_add(1, Ordering::SeqCst);
                    Ok("INV-99".to_string())
                })
                .await?;
            let Some(sig) = ctx.wait_for_signal::<Value>("approved").await? else {
                return Ok(ctx.suspended("approved").await);
            };
            Ok(WorkflowOutcome::Completed(format!(
                "{code}:{}",
                sig["by"].as_str().unwrap_or("")
            )))
        })
        .await
        .unwrap();
    assert_eq!(
        first,
        WorkflowOutcome::Suspended {
            workflow_id: "wf-db-1".into(),
            signal: "approved".into(),
        }
    );

    let runner2 = WorkflowRunner::database(&db);
    assert!(runner2
        .signal("wf-db-1", "approved", json!({ "by": "DIRECTOR" }))
        .await
        .unwrap());
    let s1_b = s1.clone();
    let second: WorkflowOutcome<String> = runner2
        .run("wf-db-1", "invoice_approval", |ctx| async move {
            let code: String = ctx
                .step("prepare", || async move {
                    s1_b.fetch_add(1, Ordering::SeqCst);
                    Ok("INV-99".to_string())
                })
                .await?;
            let Some(sig) = ctx.wait_for_signal::<Value>("approved").await? else {
                return Ok(ctx.suspended("approved").await);
            };
            Ok(WorkflowOutcome::Completed(format!(
                "{code}:{}",
                sig["by"].as_str().unwrap_or("")
            )))
        })
        .await
        .unwrap();
    assert_eq!(second, WorkflowOutcome::Completed("INV-99:DIRECTOR".into()));
    assert_eq!(s1.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn saga_compensation_runs_in_reverse_order_and_signal_timeout_expires() {
    let runner = WorkflowRunner::memory();
    let order = Arc::new(tokio::sync::Mutex::new(Vec::<&'static str>::new()));

    let res: Result<WorkflowOutcome<()>> = runner
        .run("saga-1", "order_checkout", |ctx| {
            let order = order.clone();
            async move {
                let o1 = order.clone();
                ctx.step_with_compensation(
                    "reserve_stock",
                    || async move { Ok(()) },
                    move || async move {
                        o1.lock().await.push("release_stock");
                        Ok(())
                    },
                )
                .await?;

                let o2 = order.clone();
                ctx.step_with_compensation(
                    "hold_credit",
                    || async move { Ok(()) },
                    move || async move {
                        o2.lock().await.push("refund_credit");
                        Ok(())
                    },
                )
                .await?;

                Err(SyathirError::Internal("shipping gateway down".into()))
            }
        })
        .await;

    assert!(res.is_err());
    assert_eq!(*order.lock().await, vec!["refund_credit", "release_stock"]);

    let out1: WorkflowOutcome<String> = runner
        .run("wf-timeout-1", "approval_timeout", |ctx| async move {
            match ctx
                .wait_for_signal_with_timeout::<Value>(
                    "mgr_ok",
                    std::time::Duration::from_millis(10),
                )
                .await?
            {
                SignalWaitResult::Received(_) => {
                    Ok(WorkflowOutcome::Completed("approved".to_string()))
                }
                SignalWaitResult::Pending => Ok(ctx.suspended("mgr_ok").await),
                SignalWaitResult::TimedOut => {
                    Ok(WorkflowOutcome::Completed("auto_expired".to_string()))
                }
            }
        })
        .await
        .unwrap();
    assert!(matches!(out1, WorkflowOutcome::Suspended { .. }));

    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    let out2: WorkflowOutcome<String> = runner
        .run("wf-timeout-1", "approval_timeout", |ctx| async move {
            match ctx
                .wait_for_signal_with_timeout::<Value>(
                    "mgr_ok",
                    std::time::Duration::from_millis(10),
                )
                .await?
            {
                SignalWaitResult::Received(_) => {
                    Ok(WorkflowOutcome::Completed("approved".to_string()))
                }
                SignalWaitResult::Pending => Ok(ctx.suspended("mgr_ok").await),
                SignalWaitResult::TimedOut => {
                    Ok(WorkflowOutcome::Completed("auto_expired".to_string()))
                }
            }
        })
        .await
        .unwrap();
    assert_eq!(out2, WorkflowOutcome::Completed("auto_expired".to_string()));
}

#[tokio::test]
async fn workflow_lock_renews_lease_and_awaits_fenced_release() {
    #[derive(Clone, Default)]
    struct TrackingLock {
        holder: Arc<tokio::sync::Mutex<Option<(String, String)>>>,
        extends: Arc<AtomicUsize>,
        releases: Arc<AtomicUsize>,
        rejected_mismatched_release: Arc<AtomicUsize>,
    }
    #[async_trait]
    impl WorkflowLockDriver for TrackingLock {
        async fn acquire(&self, key: &str, owner: &str, _ttl: std::time::Duration) -> Result<bool> {
            let mut h = self.holder.lock().await;
            if h.is_some() {
                return Ok(false);
            }
            *h = Some((key.to_string(), owner.to_string()));
            Ok(true)
        }
        async fn extend(&self, key: &str, owner: &str, _ttl: std::time::Duration) -> Result<bool> {
            let h = self.holder.lock().await;
            if h.as_ref().is_some_and(|(k, o)| k == key && o == owner) {
                self.extends.fetch_add(1, Ordering::SeqCst);
                Ok(true)
            } else {
                Ok(false)
            }
        }
        async fn release(&self, key: &str, owner: &str) -> Result<()> {
            let mut h = self.holder.lock().await;
            if h.as_ref().is_some_and(|(k, o)| k == key && o == owner) {
                *h = None;
                self.releases.fetch_add(1, Ordering::SeqCst);
            } else if h.is_some() {
                self.rejected_mismatched_release
                    .fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        }
    }

    let lock = TrackingLock::default();
    let runner = WorkflowRunner::memory()
        .with_lock(Arc::new(lock.clone()))
        .with_lock_ttl(std::time::Duration::from_secs(1));

    let out: WorkflowOutcome<String> = runner
        .run("wf-lock-1", "long_job", |_ctx| async move {
            // Sleep past one heartbeat interval (~333ms) so extend runs at least once.
            tokio::time::sleep(std::time::Duration::from_millis(450)).await;
            Ok(WorkflowOutcome::Completed("ok".to_string()))
        })
        .await
        .unwrap();
    assert_eq!(out, WorkflowOutcome::Completed("ok".to_string()));
    assert!(lock.extends.load(Ordering::SeqCst) >= 1);
    // Explicit release must have completed before `run` returned.
    assert_eq!(lock.releases.load(Ordering::SeqCst), 1);
    assert!(lock.holder.lock().await.is_none());

    // Mismatched token must never release an active holder's lock.
    assert!(lock
        .acquire("k", "tok-a", std::time::Duration::from_secs(10))
        .await
        .unwrap());
    assert!(!lock
        .extend("k", "tok-b", std::time::Duration::from_secs(10))
        .await
        .unwrap());
    lock.release("k", "tok-b").await.unwrap();
    assert_eq!(lock.rejected_mismatched_release.load(Ordering::SeqCst), 1);
    assert!(lock.holder.lock().await.is_some());
}

#[tokio::test]
async fn workflow_rejects_finished_and_duplicate_signals_and_compensates_on_panic() {
    let runner = WorkflowRunner::memory();

    // Duplicate signal is ignored (first-write-wins).
    let _ = runner
        .run("wf-sig-once", "approval", |ctx| async move {
            let Some(sig) = ctx.wait_for_signal::<Value>("approved").await? else {
                return Ok(ctx.suspended("approved").await);
            };
            Ok(WorkflowOutcome::Completed(sig))
        })
        .await
        .unwrap();
    assert!(runner
        .signal("wf-sig-once", "approved", json!({ "by": "first" }))
        .await
        .unwrap());
    assert!(!runner
        .signal("wf-sig-once", "approved", json!({ "by": "second" }))
        .await
        .unwrap());
    let done = runner
        .run("wf-sig-once", "approval", |ctx| async move {
            let Some(sig) = ctx.wait_for_signal::<Value>("approved").await? else {
                return Ok(ctx.suspended("approved").await);
            };
            Ok(WorkflowOutcome::Completed(sig))
        })
        .await
        .unwrap();
    assert_eq!(done, WorkflowOutcome::Completed(json!({ "by": "first" })));

    // Signal to Completed workflow is rejected.
    assert!(!runner
        .signal("wf-sig-once", "late_signal", json!({ "x": 1 }))
        .await
        .unwrap());

    // Panic in a step still runs previously registered compensations and marks Failed.
    let compensated = Arc::new(tokio::sync::Mutex::new(Vec::<&'static str>::new()));
    let c1 = compensated.clone();
    let c2 = compensated.clone();
    let err: SyathirError = runner
        .run::<(), _, _>("wf-panic-saga", "checkout", |ctx| async move {
            ctx.step_with_compensation(
                "step_one",
                || async { Ok(()) },
                move || async move {
                    c1.lock().await.push("undo_one");
                    Ok(())
                },
            )
            .await?;
            ctx.step_with_compensation(
                "step_two",
                || async { Ok(()) },
                move || async move {
                    c2.lock().await.push("undo_two");
                    panic!("compensation panic should not skip undo_one");
                },
            )
            .await?;
            ctx.step::<(), _, _>("step_boom", || async {
                panic!("step exploded");
            })
            .await?;
            Ok(WorkflowOutcome::Completed(()))
        })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("panicked"));
    assert_eq!(*compensated.lock().await, vec!["undo_two", "undo_one"]);
    assert!(matches!(
        runner.state("wf-panic-saga").await.unwrap().unwrap().status,
        WorkflowStatus::Failed(_)
    ));
    // Signal to Failed workflow is rejected.
    assert!(!runner
        .signal("wf-panic-saga", "retry", json!(true))
        .await
        .unwrap());
}

#[cfg(feature = "database-queue")]
#[tokio::test]
async fn database_workflow_save_decode_error_preserves_row_and_rejects_signals() {
    use syathir_orm::SqlExt;

    let db = syathir_orm::Db::sqlite("sqlite::memory:").await.unwrap();
    let store = DatabaseWorkflowStore::from_db(&db);
    store.ensure_table().await.unwrap();

    // Corrupt state_json must not be silently overwritten on save.
    db.exec(
        &format!(
            "INSERT INTO {DEFAULT_WORKFLOW_TABLE} (id, name, state_json, updated_at) VALUES (?, ?, ?, ?)"
        ),
        syathir_orm::params!["wf-corrupt", "broken", "{not-valid-json", 1i64],
    )
    .await
    .unwrap();

    let err = store
        .save(&WorkflowState::new("wf-corrupt", "broken"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("decode failed"));

    let preserved = db
        .query_str(
            &format!("SELECT state_json FROM {DEFAULT_WORKFLOW_TABLE} WHERE id = ?"),
            "state_json",
            syathir_orm::params!["wf-corrupt"],
        )
        .await
        .unwrap();
    assert_eq!(preserved.as_deref(), Some("{not-valid-json"));

    // Duplicate signal and finished-workflow signal are rejected in DB store.
    let mut st = WorkflowState::new("wf-db-sig", "approval");
    st.status = WorkflowStatus::WaitingSignal("approved".into());
    store.save(&st).await.unwrap();
    assert!(store
        .deliver_signal("wf-db-sig", "approved", json!({ "by": "alice" }))
        .await
        .unwrap());
    assert!(!store
        .deliver_signal("wf-db-sig", "approved", json!({ "by": "mallory" }))
        .await
        .unwrap());
    let loaded = store.load("wf-db-sig").await.unwrap().unwrap();
    assert_eq!(
        loaded.signals.get("approved"),
        Some(&json!({ "by": "alice" }))
    );

    st.status = WorkflowStatus::Completed;
    store.save(&st).await.unwrap();
    assert!(!store
        .deliver_signal("wf-db-sig", "after_done", json!(true))
        .await
        .unwrap());
}
