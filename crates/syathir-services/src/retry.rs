use std::time::Duration;

use serde::{Deserialize, Serialize};
use syathir_core::SyathirError;

/// Enumeration of `BackoffStrategy` variants for retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackoffStrategy {
    Fixed,
    Linear,
    #[default]
    Exponential,
}

/// Enumeration of `RetryCondition` variants for retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryCondition {
    /// Retry all errors up to `max_attempts`.
    #[default]
    AnyError,
    /// Retry transient/infrastructure errors (`Database`, `Timeout`, `Internal`,
    /// `TooManyRequests`, `Conflict`) and fail fast on `Validation`, `Config`,
    /// `NotFound`, `Unauthorized`, or `Forbidden`.
    TransientOnly,
}

impl RetryCondition {
    pub fn is_retryable(self, err: &SyathirError) -> bool {
        match self {
            Self::AnyError => true,
            Self::TransientOnly => !matches!(
                err,
                SyathirError::Validation(_)
                    | SyathirError::Config(_)
                    | SyathirError::NotFound(_)
                    | SyathirError::Unauthorized
                    | SyathirError::Forbidden
            ),
        }
    }
}

/// `RetryPolicy` type for retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
    pub jitter_ms: u64,
    pub strategy: BackoffStrategy,
    pub condition: RetryCondition,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self::no_retry()
    }
}

impl RetryPolicy {
    /// Single attempt only (no automatic retries).
    pub fn no_retry() -> Self {
        Self {
            max_attempts: 1,
            base_backoff_ms: 0,
            max_backoff_ms: 0,
            jitter_ms: 0,
            strategy: BackoffStrategy::Fixed,
            condition: RetryCondition::AnyError,
        }
    }

    pub fn exponential(max_attempts: u32, base_backoff_ms: u64) -> Self {
        Self {
            max_attempts: max_attempts.max(1),
            base_backoff_ms,
            max_backoff_ms: 60_000,
            jitter_ms: 50,
            strategy: BackoffStrategy::Exponential,
            condition: RetryCondition::AnyError,
        }
    }

    pub fn fixed(max_attempts: u32, delay_ms: u64) -> Self {
        Self {
            max_attempts: max_attempts.max(1),
            base_backoff_ms: delay_ms,
            max_backoff_ms: delay_ms,
            jitter_ms: 0,
            strategy: BackoffStrategy::Fixed,
            condition: RetryCondition::AnyError,
        }
    }

    pub fn linear(max_attempts: u32, step_ms: u64) -> Self {
        Self {
            max_attempts: max_attempts.max(1),
            base_backoff_ms: step_ms,
            max_backoff_ms: 60_000,
            jitter_ms: 0,
            strategy: BackoffStrategy::Linear,
            condition: RetryCondition::AnyError,
        }
    }

    pub fn with_max_backoff(mut self, max: Duration) -> Self {
        self.max_backoff_ms = max.as_millis() as u64;
        self
    }

    pub fn with_jitter_ms(mut self, jitter_ms: u64) -> Self {
        self.jitter_ms = jitter_ms;
        self
    }

    pub fn with_condition(mut self, condition: RetryCondition) -> Self {
        self.condition = condition;
        self
    }

    /// Returns `true` if `attempt` (1-indexed) may retry after `err`.
    pub fn should_retry(&self, err: &SyathirError, attempt: u32) -> bool {
        attempt < self.max_attempts.max(1) && self.condition.is_retryable(err)
    }

    /// Computes wait duration after failed `attempt` (1-indexed), bounded by `max_backoff_ms`.
    pub fn delay_for_attempt(&self, attempt: u32) -> Duration {
        if self.base_backoff_ms == 0 {
            return Duration::ZERO;
        }
        let n = attempt.max(1);
        let raw_ms = match self.strategy {
            BackoffStrategy::Fixed => self.base_backoff_ms,
            BackoffStrategy::Linear => self.base_backoff_ms.saturating_mul(n as u64),
            BackoffStrategy::Exponential => {
                let factor = 2u64.saturating_pow(n.saturating_sub(1).min(30));
                self.base_backoff_ms.saturating_mul(factor)
            }
        };
        let capped = if self.max_backoff_ms > 0 {
            raw_ms.min(self.max_backoff_ms)
        } else {
            raw_ms
        };
        let jitter = random_jitter_ms(self.jitter_ms);
        let total = capped.saturating_add(jitter);
        let bounded = if self.max_backoff_ms > 0 {
            total.min(self.max_backoff_ms)
        } else {
            total
        };
        Duration::from_millis(bounded)
    }
}

fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_ok() {
        u64::from_le_bytes(bytes)
    } else {
        let [a, b, c, d, e, f, g, h, ..] = *uuid::Uuid::new_v4().as_bytes();
        u64::from_le_bytes([a, b, c, d, e, f, g, h])
    }
}

fn random_jitter_ms(max_jitter_ms: u64) -> u64 {
    if max_jitter_ms == 0 {
        return 0;
    }
    let Some(bound) = max_jitter_ms.checked_add(1) else {
        return random_u64();
    };
    // Rejection sampling avoids modulo bias across `0..=max_jitter_ms`.
    let limit = u64::MAX - (u64::MAX % bound);
    loop {
        let sample = random_u64();
        if sample < limit {
            return sample % bound;
        }
    }
}

pub(crate) struct CatchUnwindFuture<F>(pub F);

impl<F: std::future::Future + Unpin> std::future::Future for CatchUnwindFuture<F> {
    type Output = std::result::Result<F::Output, Box<dyn std::any::Any + Send>>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            std::pin::Pin::new(&mut self.0).poll(cx)
        })) {
            Ok(std::task::Poll::Ready(val)) => std::task::Poll::Ready(Ok(val)),
            Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
            Err(payload) => std::task::Poll::Ready(Err(payload)),
        }
    }
}

pub(crate) fn format_panic_payload(payload: &(dyn std::any::Any + Send), label: &str) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        format!("{label} panicked: {s}")
    } else if let Some(s) = payload.downcast_ref::<String>() {
        format!("{label} panicked: {s}")
    } else {
        format!("{label} panicked")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_policy_backoff_strategies_and_caps() {
        let fixed = RetryPolicy::fixed(3, 250);
        assert_eq!(fixed.delay_for_attempt(1), Duration::from_millis(250));
        assert_eq!(fixed.delay_for_attempt(2), Duration::from_millis(250));

        let linear = RetryPolicy::linear(4, 100).with_max_backoff(Duration::from_millis(250));
        assert_eq!(linear.delay_for_attempt(1), Duration::from_millis(100));
        assert_eq!(linear.delay_for_attempt(2), Duration::from_millis(200));
        assert_eq!(linear.delay_for_attempt(3), Duration::from_millis(250));

        let exp = RetryPolicy::exponential(5, 100)
            .with_max_backoff(Duration::from_millis(350))
            .with_jitter_ms(0);
        assert_eq!(exp.delay_for_attempt(1), Duration::from_millis(100));
        assert_eq!(exp.delay_for_attempt(2), Duration::from_millis(200));
        assert_eq!(exp.delay_for_attempt(3), Duration::from_millis(350));
    }

    #[test]
    fn transient_only_skips_non_retryable_errors() {
        let policy = RetryPolicy::exponential(3, 10).with_condition(RetryCondition::TransientOnly);
        assert!(!policy.should_retry(&SyathirError::Validation("bad".into()), 1));
        assert!(!policy.should_retry(&SyathirError::NotFound("missing".into()), 1));
        assert!(!policy.should_retry(&SyathirError::Forbidden, 1));
        assert!(policy.should_retry(&SyathirError::Database("conn lost".into()), 1));
        assert!(policy.should_retry(&SyathirError::Timeout("slow".into()), 2));
        assert!(!policy.should_retry(&SyathirError::Timeout("slow".into()), 3));
    }

    #[test]
    fn jitter_is_clamped_to_max_backoff_and_varies() {
        let clamped = RetryPolicy::exponential(5, 100)
            .with_max_backoff(Duration::from_millis(120))
            .with_jitter_ms(500);
        for attempt in 1..=5 {
            for _ in 0..40 {
                let d = clamped.delay_for_attempt(attempt);
                assert!(
                    d <= Duration::from_millis(120),
                    "attempt {attempt} delay {d:?} exceeded max_backoff 120ms"
                );
            }
        }

        let varied = RetryPolicy::fixed(3, 100)
            .with_max_backoff(Duration::from_millis(500))
            .with_jitter_ms(50);
        let mut samples = std::collections::HashSet::new();
        for _ in 0..64 {
            let ms = varied.delay_for_attempt(1).as_millis();
            assert!((100..=150).contains(&ms));
            samples.insert(ms);
        }
        assert!(
            samples.len() > 1,
            "expected random jitter to vary across samples"
        );

        let huge_jitter = RetryPolicy::fixed(2, 50)
            .with_max_backoff(Duration::from_millis(200))
            .with_jitter_ms(u64::MAX);
        assert!(huge_jitter.delay_for_attempt(1) <= Duration::from_millis(200));
    }
}
