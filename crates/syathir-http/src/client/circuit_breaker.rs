use std::sync::Arc;
use std::time::Duration;

/// Variants representing `CircuitState` in circuit breaker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    Closed,
    Open,
    HalfOpen,
}

struct CircuitInner {
    state: CircuitState,
    consecutive_failures: usize,
    opened_at: Option<std::time::Instant>,
    half_open_in_flight: bool,
}

/// `CircuitBreaker` type for circuit breaker.
#[derive(Clone)]
pub struct CircuitBreaker {
    failure_threshold: usize,
    recovery_timeout: Duration,
    inner: Arc<std::sync::Mutex<CircuitInner>>,
}

impl CircuitBreaker {
    pub fn new(failure_threshold: usize, recovery_timeout: Duration) -> Self {
        Self {
            failure_threshold: failure_threshold.max(1),
            recovery_timeout,
            inner: Arc::new(std::sync::Mutex::new(CircuitInner {
                state: CircuitState::Closed,
                consecutive_failures: 0,
                opened_at: None,
                half_open_in_flight: false,
            })),
        }
    }

    pub fn state(&self) -> CircuitState {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if g.state == CircuitState::Open {
            if let Some(opened_at) = g.opened_at {
                if opened_at.elapsed() >= self.recovery_timeout {
                    g.state = CircuitState::HalfOpen;
                    g.half_open_in_flight = false;
                }
            }
        }
        g.state
    }

    pub fn allow(&self) -> bool {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if g.state == CircuitState::Open {
            if let Some(opened_at) = g.opened_at {
                if opened_at.elapsed() >= self.recovery_timeout {
                    g.state = CircuitState::HalfOpen;
                    g.half_open_in_flight = false;
                }
            }
        }
        match g.state {
            CircuitState::Closed => true,
            CircuitState::Open => false,
            CircuitState::HalfOpen => {
                if g.half_open_in_flight {
                    false
                } else {
                    g.half_open_in_flight = true;
                    true
                }
            }
        }
    }

    pub fn release_half_open(&self) {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if g.state == CircuitState::HalfOpen {
            g.half_open_in_flight = false;
        }
    }

    pub fn record_success(&self) {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.state = CircuitState::Closed;
        g.consecutive_failures = 0;
        g.opened_at = None;
        g.half_open_in_flight = false;
    }

    pub fn record_failure(&self) {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.half_open_in_flight = false;
        g.consecutive_failures += 1;
        if g.consecutive_failures >= self.failure_threshold || g.state == CircuitState::HalfOpen {
            g.state = CircuitState::Open;
            g.opened_at = Some(std::time::Instant::now());
        }
    }

    pub async fn call<T, E, F>(&self, fut: F) -> std::result::Result<T, String>
    where
        F: std::future::Future<Output = std::result::Result<T, E>>,
        E: std::fmt::Display,
    {
        struct CallGuard<'a> {
            cb: &'a CircuitBreaker,
            armed: bool,
        }
        impl Drop for CallGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    self.cb.record_failure();
                }
            }
        }
        if !self.allow() {
            return Err("Circuit breaker is open".to_string());
        }
        let mut guard = CallGuard {
            cb: self,
            armed: true,
        };
        match fut.await {
            Ok(val) => {
                guard.armed = false;
                self.record_success();
                Ok(val)
            }
            Err(err) => {
                guard.armed = false;
                self.record_failure();
                Err(err.to_string())
            }
        }
    }
}
