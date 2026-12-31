use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

/// State of a [`ServiceCircuitBreaker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceCircuitState {
    Closed,
    Open,
    HalfOpen,
}

/// Configuration for a [`ServiceCircuitBreaker`].
#[derive(Debug, Clone, Copy)]
pub struct CircuitBreakerConfig {
    /// Consecutive failures required to trip the breaker from `Closed` to `Open`.
    pub failure_threshold: u32,
    /// Consecutive successes required in `HalfOpen` to close the breaker again.
    pub success_threshold: u32,
    /// Cooldown window while `Open` before transitioning to `HalfOpen`.
    pub open_duration: Duration,
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: 5,
            success_threshold: 2,
            open_duration: Duration::from_secs(30),
        }
    }
}

/// Point-in-time telemetry snapshot for dashboards and health probes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CircuitBreakerSnapshot {
    pub name: String,
    pub state: ServiceCircuitState,
    pub consecutive_failures: u32,
    pub consecutive_successes: u32,
    pub total_calls: u64,
    pub total_rejected: u64,
    pub total_failures: u64,
}

struct BreakerInner {
    state: ServiceCircuitState,
    opened_at: Option<Instant>,
    consecutive_failures: u32,
    consecutive_successes: u32,
    half_open_in_flight: bool,
}

/// Generic async circuit breaker (`Closed` -> `Open` -> `HalfOpen`) protecting any
/// downstream dependency (database, payment gateway, shipping API, RPC, etc.).
#[derive(Clone)]
pub struct ServiceCircuitBreaker {
    name: String,
    config: CircuitBreakerConfig,
    inner: Arc<std::sync::Mutex<BreakerInner>>,
    total_calls: Arc<AtomicU64>,
    total_rejected: Arc<AtomicU64>,
    total_failures: Arc<AtomicU64>,
    failure_threshold: u32,
    success_threshold: u32,
}

impl ServiceCircuitBreaker {
    pub fn new(name: impl Into<String>, config: CircuitBreakerConfig) -> Self {
        let failure_threshold = config.failure_threshold.max(1);
        let success_threshold = config.success_threshold.max(1);
        Self {
            name: name.into(),
            config: CircuitBreakerConfig {
                failure_threshold,
                success_threshold,
                open_duration: config.open_duration.max(Duration::from_millis(1)),
            },
            inner: Arc::new(std::sync::Mutex::new(BreakerInner {
                state: ServiceCircuitState::Closed,
                opened_at: None,
                consecutive_failures: 0,
                consecutive_successes: 0,
                half_open_in_flight: false,
            })),
            total_calls: Arc::new(AtomicU64::new(0)),
            total_rejected: Arc::new(AtomicU64::new(0)),
            total_failures: Arc::new(AtomicU64::new(0)),
            failure_threshold,
            success_threshold,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn state(&self) -> ServiceCircuitState {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.refresh_state_locked(&mut g);
        g.state
    }

    pub fn snapshot(&self) -> CircuitBreakerSnapshot {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.refresh_state_locked(&mut g);
        CircuitBreakerSnapshot {
            name: self.name.clone(),
            state: g.state,
            consecutive_failures: g.consecutive_failures,
            consecutive_successes: g.consecutive_successes,
            total_calls: self.total_calls.load(Ordering::Relaxed),
            total_rejected: self.total_rejected.load(Ordering::Relaxed),
            total_failures: self.total_failures.load(Ordering::Relaxed),
        }
    }

    /// Manually resets the breaker back to `Closed` (e.g., from an ops dashboard).
    pub fn reset(&self) {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.state = ServiceCircuitState::Closed;
        g.opened_at = None;
        g.consecutive_failures = 0;
        g.consecutive_successes = 0;
        g.half_open_in_flight = false;
    }

    fn refresh_state_locked(&self, g: &mut BreakerInner) {
        if g.state == ServiceCircuitState::Open {
            if let Some(opened) = g.opened_at {
                if opened.elapsed() >= self.config.open_duration {
                    g.state = ServiceCircuitState::HalfOpen;
                    g.consecutive_successes = 0;
                    g.half_open_in_flight = false;
                }
            }
        }
    }

    fn try_enter(&self) -> std::result::Result<bool, SyathirError> {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.refresh_state_locked(&mut g);
        match g.state {
            ServiceCircuitState::Closed => Ok(false),
            ServiceCircuitState::Open => {
                self.total_rejected.fetch_add(1, Ordering::Relaxed);
                Err(SyathirError::Internal(format!(
                    "Circuit breaker '{}' is open",
                    self.name
                )))
            }
            ServiceCircuitState::HalfOpen => {
                // Only one probe request is admitted at a time to avoid thundering herds.
                if g.half_open_in_flight {
                    self.total_rejected.fetch_add(1, Ordering::Relaxed);
                    Err(SyathirError::Internal(format!(
                        "Circuit breaker '{}' is half-open (probe in progress)",
                        self.name
                    )))
                } else {
                    g.half_open_in_flight = true;
                    Ok(true)
                }
            }
        }
    }

    fn record_success(&self, was_half_open: bool) {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.consecutive_failures = 0;
        if was_half_open {
            g.half_open_in_flight = false;
        }
        if g.state == ServiceCircuitState::HalfOpen {
            g.consecutive_successes = g.consecutive_successes.saturating_add(1);
            if g.consecutive_successes >= self.success_threshold {
                g.state = ServiceCircuitState::Closed;
                g.opened_at = None;
                g.consecutive_successes = 0;
            }
        }
    }

    fn record_failure(&self, was_half_open: bool) {
        self.total_failures.fetch_add(1, Ordering::Relaxed);
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if was_half_open {
            g.half_open_in_flight = false;
        }
        g.consecutive_successes = 0;
        g.consecutive_failures = g.consecutive_failures.saturating_add(1);
        if g.state == ServiceCircuitState::HalfOpen
            || g.consecutive_failures >= self.failure_threshold
        {
            g.state = ServiceCircuitState::Open;
            g.opened_at = Some(Instant::now());
        }
    }

    /// Executes `f` guarded by this circuit breaker.
    pub async fn call<T, F, Fut>(&self, f: F) -> Result<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        self.total_calls.fetch_add(1, Ordering::Relaxed);
        let is_half_open_probe = self.try_enter()?;

        // Release half-open probe gate even if the future is cancelled/dropped mid-flight.
        struct ProbeCancelGuard<'a> {
            breaker: &'a ServiceCircuitBreaker,
            armed: bool,
        }
        impl Drop for ProbeCancelGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    let mut g = self
                        .breaker
                        .inner
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    g.half_open_in_flight = false;
                }
            }
        }
        let mut guard = ProbeCancelGuard {
            breaker: self,
            armed: is_half_open_probe,
        };

        let result = f().await;
        guard.armed = false;
        match result {
            Ok(v) => {
                self.record_success(is_half_open_probe);
                Ok(v)
            }
            Err(e) => {
                self.record_failure(is_half_open_probe);
                Err(e)
            }
        }
    }
}

/// Thread-safe registry of named [`ServiceCircuitBreaker`] instances (e.g. per external vendor).
#[derive(Clone)]
pub struct CircuitBreakerRegistry {
    breakers: Arc<RwLock<HashMap<String, ServiceCircuitBreaker>>>,
    default_config: CircuitBreakerConfig,
    max_entries: usize,
}

impl Default for CircuitBreakerRegistry {
    fn default() -> Self {
        Self::new(CircuitBreakerConfig::default())
    }
}

impl CircuitBreakerRegistry {
    pub fn new(default_config: CircuitBreakerConfig) -> Self {
        Self {
            breakers: Arc::new(RwLock::new(HashMap::new())),
            default_config,
            max_entries: 1_024,
        }
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(1);
        self
    }

    pub fn get_or_create(&self, name: &str) -> ServiceCircuitBreaker {
        if let Some(existing) = self
            .breakers
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(name)
            .cloned()
        {
            return existing;
        }
        let mut map = self
            .breakers
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = map.get(name).cloned() {
            return existing;
        }
        if map.len() >= self.max_entries {
            tracing::warn!(
                breaker = name,
                max_entries = self.max_entries,
                "CircuitBreakerRegistry capacity reached; returning ephemeral breaker"
            );
            return ServiceCircuitBreaker::new(name, self.default_config);
        }
        let cb = ServiceCircuitBreaker::new(name, self.default_config);
        map.insert(name.to_string(), cb.clone());
        cb
    }

    pub fn register(&self, breaker: ServiceCircuitBreaker) {
        let mut map = self
            .breakers
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !map.contains_key(breaker.name()) && map.len() >= self.max_entries {
            tracing::warn!(
                breaker = breaker.name(),
                max_entries = self.max_entries,
                "CircuitBreakerRegistry capacity reached; ignoring register()"
            );
            return;
        }
        map.insert(breaker.name().to_string(), breaker);
    }

    pub fn snapshots(&self) -> Vec<CircuitBreakerSnapshot> {
        let mut out: Vec<CircuitBreakerSnapshot> = self
            .breakers
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .map(ServiceCircuitBreaker::snapshot)
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[tokio::test]
    async fn circuit_breaker_transitions_closed_open_half_open_closed() {
        let cb = ServiceCircuitBreaker::new(
            "payment-gateway",
            CircuitBreakerConfig {
                failure_threshold: 2,
                success_threshold: 2,
                open_duration: Duration::from_millis(40),
            },
        );
        assert_eq!(cb.state(), ServiceCircuitState::Closed);

        // 2 consecutive failures trip to Open.
        for _ in 0..2 {
            let err = cb
                .call(|| async { Err::<(), _>(SyathirError::Internal("upstream 503".into())) })
                .await;
            assert!(err.is_err());
        }
        assert_eq!(cb.state(), ServiceCircuitState::Open);

        // Immediate call while Open is rejected fast without executing closure.
        let executed = Arc::new(AtomicBool::new(false));
        let ex = executed.clone();
        let rej = cb
            .call(|| async move {
                ex.store(true, Ordering::SeqCst);
                Ok::<_, SyathirError>(())
            })
            .await;
        assert!(rej.is_err());
        assert!(!executed.load(Ordering::SeqCst));
        assert_eq!(cb.snapshot().total_rejected, 1);

        // Wait for cooldown -> HalfOpen -> 2 successes -> Closed.
        tokio::time::sleep(Duration::from_millis(55)).await;
        assert_eq!(cb.state(), ServiceCircuitState::HalfOpen);
        cb.call(|| async { Ok::<_, SyathirError>(1) })
            .await
            .unwrap();
        assert_eq!(cb.state(), ServiceCircuitState::HalfOpen);
        cb.call(|| async { Ok::<_, SyathirError>(2) })
            .await
            .unwrap();
        assert_eq!(cb.state(), ServiceCircuitState::Closed);
    }

    #[tokio::test]
    async fn circuit_breaker_registry_tracks_multiple_services() {
        let reg = CircuitBreakerRegistry::default();
        let a = reg.get_or_create("midtrans");
        let b = reg.get_or_create("jne");
        assert_eq!(a.name(), "midtrans");
        assert_eq!(b.name(), "jne");
        let snaps = reg.snapshots();
        assert_eq!(snaps.len(), 2);
        assert_eq!(snaps[0].name, "jne");
        assert_eq!(snaps[1].name, "midtrans");

        // register() must respect max_entries cap.
        let capped = CircuitBreakerRegistry::default().with_max_entries(1);
        capped.register(ServiceCircuitBreaker::new(
            "first",
            CircuitBreakerConfig::default(),
        ));
        capped.register(ServiceCircuitBreaker::new(
            "second",
            CircuitBreakerConfig::default(),
        ));
        assert_eq!(capped.snapshots().len(), 1);
    }
}
