use super::*;

/// Configuration options for `WorkerPoolConfig` in supervisor.
#[derive(Clone)]
pub struct WorkerPoolConfig {
    pub name: String,
    pub worker: Worker,
    pub concurrency: usize,
    pub max_restarts: usize,
    pub restart_backoff: std::time::Duration,
}

impl WorkerPoolConfig {
    pub fn new(name: impl Into<String>, worker: Worker, concurrency: usize) -> Self {
        Self {
            name: name.into(),
            worker,
            concurrency: concurrency.max(1),
            max_restarts: 5,
            restart_backoff: std::time::Duration::from_millis(100),
        }
    }

    pub fn with_max_restarts(mut self, max_restarts: usize) -> Self {
        self.max_restarts = max_restarts;
        self
    }

    pub fn with_restart_backoff(mut self, backoff: std::time::Duration) -> Self {
        self.restart_backoff = backoff;
        self
    }
}

/// `PoolSnapshot` type for supervisor.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PoolSnapshot {
    pub name: String,
    pub concurrency: usize,
    pub state: String,
    pub restarts: usize,
}

/// `SupervisorRegistry` type for supervisor.
#[derive(Clone, Default)]
pub struct SupervisorRegistry {
    pools: Arc<std::sync::RwLock<Vec<PoolSnapshot>>>,
}

impl SupervisorRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> Vec<PoolSnapshot> {
        self.pools
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn upsert(&self, snap: PoolSnapshot) {
        let mut pools = self
            .pools
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = pools.iter_mut().find(|p| p.name == snap.name) {
            *existing = snap;
        } else {
            pools.push(snap);
        }
    }
}

/// `WorkerSupervisor` type for supervisor.
pub struct WorkerSupervisor {
    pools: Vec<WorkerPoolConfig>,
    registry: SupervisorRegistry,
    alert_sinks: Vec<Arc<dyn ScheduleAlertSink>>,
}

impl Default for WorkerSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkerSupervisor {
    pub fn new() -> Self {
        Self {
            pools: Vec::new(),
            registry: SupervisorRegistry::new(),
            alert_sinks: Vec::new(),
        }
    }

    pub fn with_alert_sink(mut self, sink: Arc<dyn ScheduleAlertSink>) -> Self {
        self.alert_sinks.push(sink);
        self
    }

    pub fn add_pool(mut self, name: impl Into<String>, worker: Worker, concurrency: usize) -> Self {
        self.pools
            .push(WorkerPoolConfig::new(name, worker, concurrency));
        self
    }

    pub fn add_pool_config(mut self, config: WorkerPoolConfig) -> Self {
        self.pools.push(config);
        self
    }

    pub fn registry(&self) -> SupervisorRegistry {
        self.registry.clone()
    }

    pub async fn run_until<F>(self, shutdown: F) -> Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let stop_tx_shutdown = stop_tx.clone();
        tokio::spawn(async move {
            shutdown.await;
            let _ = stop_tx_shutdown.send(true);
        });

        let supervisor_sinks = self.alert_sinks.clone();
        let mut handles = Vec::with_capacity(self.pools.len());
        for pool in self.pools {
            let reg = self.registry.clone();
            let pool_sinks = supervisor_sinks.clone();
            let mut rx = stop_rx.clone();
            reg.upsert(PoolSnapshot {
                name: pool.name.clone(),
                concurrency: pool.concurrency,
                state: "running".to_string(),
                restarts: 0,
            });

            let handle = tokio::spawn(async move {
                let mut restarts = 0usize;
                loop {
                    if *rx.borrow() {
                        reg.upsert(PoolSnapshot {
                            name: pool.name.clone(),
                            concurrency: pool.concurrency,
                            state: "stopped".to_string(),
                            restarts,
                        });
                        break;
                    }
                    reg.upsert(PoolSnapshot {
                        name: pool.name.clone(),
                        concurrency: pool.concurrency,
                        state: "running".to_string(),
                        restarts,
                    });
                    let worker_clone = pool.worker.clone();
                    let concurrency = pool.concurrency;
                    let drain_timeout = pool.worker.drain_timeout;
                    let child_stop_rx = rx.clone();
                    let mut child = tokio::spawn(async move {
                        worker_clone
                            .run_pool_inner(concurrency, Some(child_stop_rx))
                            .await
                    });

                    let stop_signal = async {
                        if *rx.borrow() {
                            return;
                        }
                        while rx.changed().await.is_ok() {
                            if *rx.borrow() {
                                return;
                            }
                        }
                    };

                    tokio::select! {
                        _ = stop_signal => {

                            if tokio::time::timeout(drain_timeout, &mut child).await.is_err() {
                                tracing::warn!(
                                    pool = %pool.name,
                                    ?drain_timeout,
                                    "Worker pool did not drain within timeout — aborting"
                                );
                                child.abort();
                            }
                            reg.upsert(PoolSnapshot {
                                name: pool.name.clone(),
                                concurrency: pool.concurrency,
                                state: "stopped".to_string(),
                                restarts,
                            });
                            break;
                        }
                        res = &mut child => {
                            match res {
                                Ok(Ok(())) => {
                                    if *rx.borrow() {
                                        reg.upsert(PoolSnapshot {
                                            name: pool.name.clone(),
                                            concurrency: pool.concurrency,
                                            state: "stopped".to_string(),
                                            restarts,
                                        });
                                        break;
                                    }
                                    tracing::info!(
                                        pool = %pool.name,
                                        "Worker pool exited cleanly (recycle) while supervisor is active — respawning"
                                    );
                                    reg.upsert(PoolSnapshot {
                                        name: pool.name.clone(),
                                        concurrency: pool.concurrency,
                                        state: "restarting".to_string(),
                                        restarts,
                                    });
                                    let stop_during_backoff = async {
                                        if *rx.borrow() {
                                            return;
                                        }
                                        while rx.changed().await.is_ok() {
                                            if *rx.borrow() {
                                                return;
                                            }
                                        }
                                    };
                                    tokio::select! {
                                        _ = stop_during_backoff => {
                                            reg.upsert(PoolSnapshot {
                                                name: pool.name.clone(),
                                                concurrency: pool.concurrency,
                                                state: "stopped".to_string(),
                                                restarts,
                                            });
                                            break;
                                        }
                                        _ = tokio::time::sleep(pool.restart_backoff) => {}
                                    }
                                }
                                Ok(Err(e)) => {
                                    tracing::error!(pool = %pool.name, error = %e, "Worker pool exited with error");
                                    if restarts >= pool.max_restarts {
                                        reg.upsert(PoolSnapshot {
                                            name: pool.name.clone(),
                                            concurrency: pool.concurrency,
                                            state: "failed".to_string(),
                                            restarts,
                                        });
                                        let ev = AlertEvent::from_params(AlertEventParams {
                                            source: AlertSource::Worker,
                                            kind: AlertKind::WorkerPoolExited,
                                            severity: AlertSeverity::Critical,
                                            task_or_job: pool.name.clone(),
                                            attempt: restarts as u32,
                                            max_attempts: pool.max_restarts as u32,
                                            message: format!("Worker pool '{}' exceeded max_restarts after error: {e}", pool.name),
                                            traceparent: None,
                                        });
                                        dispatch_alerts(&pool_sinks, &ev).await;
                                        break;
                                    }
                                    restarts += 1;
                                    reg.upsert(PoolSnapshot {
                                        name: pool.name.clone(),
                                        concurrency: pool.concurrency,
                                        state: "restarting".to_string(),
                                        restarts,
                                    });
                                    let stop_during_backoff = async {
                                        if *rx.borrow() {
                                            return;
                                        }
                                        while rx.changed().await.is_ok() {
                                            if *rx.borrow() {
                                                return;
                                            }
                                        }
                                    };
                                    tokio::select! {
                                        _ = stop_during_backoff => break,
                                        _ = tokio::time::sleep(pool.restart_backoff) => {}
                                    }
                                }
                                Err(join_err) => {
                                    tracing::error!(pool = %pool.name, error = %join_err, "Worker pool panicked — respawning");
                                    if restarts >= pool.max_restarts {
                                        reg.upsert(PoolSnapshot {
                                            name: pool.name.clone(),
                                            concurrency: pool.concurrency,
                                            state: "failed".to_string(),
                                            restarts,
                                        });
                                        let ev = AlertEvent::from_params(AlertEventParams {
                                            source: AlertSource::Worker,
                                            kind: AlertKind::WorkerPoolExited,
                                            severity: AlertSeverity::Critical,
                                            task_or_job: pool.name.clone(),
                                            attempt: restarts as u32,
                                            max_attempts: pool.max_restarts as u32,
                                            message: format!("Worker pool '{}' panicked and exceeded max_restarts: {join_err}", pool.name),
                                            traceparent: None,
                                        });
                                        dispatch_alerts(&pool_sinks, &ev).await;
                                        break;
                                    }
                                    restarts += 1;
                                    reg.upsert(PoolSnapshot {
                                        name: pool.name.clone(),
                                        concurrency: pool.concurrency,
                                        state: "restarting".to_string(),
                                        restarts,
                                    });
                                    let stop_during_backoff = async {
                                        if *rx.borrow() {
                                            return;
                                        }
                                        while rx.changed().await.is_ok() {
                                            if *rx.borrow() {
                                                return;
                                            }
                                        }
                                    };
                                    tokio::select! {
                                        _ = stop_during_backoff => break,
                                        _ = tokio::time::sleep(pool.restart_backoff) => {}
                                    }
                                }
                            }
                        }
                    }
                }
            });
            handles.push(handle);
        }

        for h in handles {
            let _ = h.await;
        }
        Ok(())
    }
}
