use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

/// Quota cap for a metered SaaS metric (e.g., `seats`, `api_calls`, `storage_mb`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaLimit {
    Unlimited,
    Hard(u64),
}

/// Declarative SaaS subscription plan containing feature flags and numeric quotas.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub code: String,
    pub name: String,
    pub features: HashSet<String>,
    pub quotas: HashMap<String, QuotaLimit>,
}

impl Plan {
    pub fn new(code: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            name: name.into(),
            features: HashSet::new(),
            quotas: HashMap::new(),
        }
    }

    pub fn with_feature(mut self, feature: impl Into<String>) -> Self {
        self.features.insert(feature.into());
        self
    }

    pub fn with_quota(mut self, metric: impl Into<String>, limit: QuotaLimit) -> Self {
        self.quotas.insert(metric.into(), limit);
        self
    }
}

/// Point-in-time usage & remaining quota snapshot for a tenant metric.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageReport {
    pub tenant_id: String,
    pub metric: String,
    pub used: u64,
    pub limit: QuotaLimit,
    pub remaining: Option<u64>,
}

/// Pluggable persistence backend for tenant plan assignments and metered usage counters.
#[async_trait]
pub trait EntitlementStore: Send + Sync {
    async fn set_tenant_plan(&self, tenant_id: &str, plan_code: &str) -> Result<()>;
    async fn get_tenant_plan(&self, tenant_id: &str) -> Result<Option<String>>;
    async fn get_usage(&self, tenant_id: &str, metric: &str) -> Result<u64>;
    /// Atomically checks limit and increments usage if `used + amount <= limit`.
    /// Returns `Ok(Some(new_used))` on success, or `Ok(None)` if quota would be exceeded.
    async fn try_consume(
        &self,
        tenant_id: &str,
        metric: &str,
        amount: u64,
        limit: QuotaLimit,
    ) -> Result<Option<u64>>;
    async fn reset_usage(&self, tenant_id: &str, metric: &str) -> Result<()>;
}

#[derive(Default)]
struct MemoryEntitlementInner {
    plans: HashMap<String, String>,
    usage: HashMap<(String, String), u64>,
}

/// Thread-safe in-memory [`EntitlementStore`] for development, tests, and single-node apps.
#[derive(Clone)]
pub struct MemoryEntitlementStore {
    inner: Arc<RwLock<MemoryEntitlementInner>>,
    max_entries: usize,
}

impl Default for MemoryEntitlementStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryEntitlementStore {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(MemoryEntitlementInner::default())),
            max_entries: 100_000,
        }
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(1);
        self
    }
}

#[async_trait]
impl EntitlementStore for MemoryEntitlementStore {
    async fn set_tenant_plan(&self, tenant_id: &str, plan_code: &str) -> Result<()> {
        let mut g = self
            .inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !g.plans.contains_key(tenant_id) && g.plans.len() >= self.max_entries {
            return Err(SyathirError::Internal(
                "MemoryEntitlementStore plan capacity reached".into(),
            ));
        }
        g.plans.insert(tenant_id.to_string(), plan_code.to_string());
        Ok(())
    }

    async fn get_tenant_plan(&self, tenant_id: &str) -> Result<Option<String>> {
        Ok(self
            .inner
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .plans
            .get(tenant_id)
            .cloned())
    }

    async fn get_usage(&self, tenant_id: &str, metric: &str) -> Result<u64> {
        Ok(self
            .inner
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .usage
            .get(&(tenant_id.to_string(), metric.to_string()))
            .copied()
            .unwrap_or(0))
    }

    async fn try_consume(
        &self,
        tenant_id: &str,
        metric: &str,
        amount: u64,
        limit: QuotaLimit,
    ) -> Result<Option<u64>> {
        let mut g = self
            .inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = (tenant_id.to_string(), metric.to_string());
        let current = g.usage.get(&key).copied().unwrap_or(0);
        if amount == 0 {
            if let QuotaLimit::Hard(cap) = limit {
                if current > cap {
                    return Ok(None);
                }
            }
            // Do not insert a new entry for 0-amount probes (prevents map exhaustion).
            return Ok(Some(current));
        }
        if !g.usage.contains_key(&key) && g.usage.len() >= self.max_entries {
            return Err(SyathirError::Internal(
                "MemoryEntitlementStore usage capacity reached".into(),
            ));
        }
        let Some(next) = current.checked_add(amount) else {
            return Ok(None);
        };
        if let QuotaLimit::Hard(cap) = limit {
            if next > cap {
                return Ok(None);
            }
        }
        g.usage.insert(key, next);
        Ok(Some(next))
    }

    async fn reset_usage(&self, tenant_id: &str, metric: &str) -> Result<()> {
        self.inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .usage
            .remove(&(tenant_id.to_string(), metric.to_string()));
        Ok(())
    }
}

/// High-level SaaS entitlement & quota metering manager.
#[derive(Clone)]
pub struct EntitlementManager {
    plans: Arc<RwLock<HashMap<String, Plan>>>,
    store: Arc<dyn EntitlementStore>,
}

impl EntitlementManager {
    pub fn memory() -> Self {
        Self::new(Arc::new(MemoryEntitlementStore::new()))
    }

    pub fn new(store: Arc<dyn EntitlementStore>) -> Self {
        Self {
            plans: Arc::new(RwLock::new(HashMap::new())),
            store,
        }
    }

    pub fn register_plan(&self, plan: Plan) -> &Self {
        self.plans
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(plan.code.clone(), plan);
        self
    }

    pub async fn assign_plan(&self, tenant_id: &str, plan_code: &str) -> Result<()> {
        let exists = self
            .plans
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(plan_code);
        if !exists {
            return Err(SyathirError::NotFound(format!(
                "Unknown plan '{plan_code}'"
            )));
        }
        self.store.set_tenant_plan(tenant_id, plan_code).await
    }

    async fn resolve_plan(&self, tenant_id: &str) -> Result<Plan> {
        let Some(code) = self.store.get_tenant_plan(tenant_id).await? else {
            return Err(SyathirError::Forbidden);
        };
        self.plans
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&code)
            .cloned()
            .ok_or_else(|| SyathirError::NotFound(format!("Plan '{code}' not registered")))
    }

    pub async fn has_feature(&self, tenant_id: &str, feature: &str) -> Result<bool> {
        let plan = self.resolve_plan(tenant_id).await?;
        Ok(plan.features.contains(feature))
    }

    /// Consumes `amount` units of `metric` for `tenant_id`, failing with
    /// [`SyathirError::Forbidden`] if the plan's hard quota would be exceeded.
    pub async fn consume(&self, tenant_id: &str, metric: &str, amount: u64) -> Result<UsageReport> {
        let plan = self.resolve_plan(tenant_id).await?;
        let limit = plan
            .quotas
            .get(metric)
            .copied()
            .unwrap_or(QuotaLimit::Hard(0));
        let Some(used) = self
            .store
            .try_consume(tenant_id, metric, amount, limit)
            .await?
        else {
            return Err(SyathirError::Forbidden);
        };
        let remaining = match limit {
            QuotaLimit::Unlimited => None,
            QuotaLimit::Hard(cap) => Some(cap.saturating_sub(used)),
        };
        Ok(UsageReport {
            tenant_id: tenant_id.to_string(),
            metric: metric.to_string(),
            used,
            limit,
            remaining,
        })
    }

    pub async fn usage_report(&self, tenant_id: &str, metric: &str) -> Result<UsageReport> {
        let plan = self.resolve_plan(tenant_id).await?;
        let limit = plan
            .quotas
            .get(metric)
            .copied()
            .unwrap_or(QuotaLimit::Hard(0));
        let used = self.store.get_usage(tenant_id, metric).await?;
        let remaining = match limit {
            QuotaLimit::Unlimited => None,
            QuotaLimit::Hard(cap) => Some(cap.saturating_sub(used)),
        };
        Ok(UsageReport {
            tenant_id: tenant_id.to_string(),
            metric: metric.to_string(),
            used,
            limit,
            remaining,
        })
    }
}

/// Normalized payment/billing webhook event kind for provider adapters (Stripe, Midtrans, Xendit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentEventKind {
    PaymentSucceeded,
    PaymentFailed,
    SubscriptionRenewed,
    SubscriptionCanceled,
    Refunded,
}

/// Provider-agnostic billing webhook event payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentEvent {
    pub provider: String,
    pub event_id: String,
    pub kind: PaymentEventKind,
    pub tenant_id: Option<String>,
    pub amount_minor: i64,
    pub currency: String,
    pub occurred_at: DateTime<Utc>,
    pub raw: serde_json::Value,
}

/// Trait implemented by payment gateway adapters (Stripe, Midtrans, Xendit) to verify
/// incoming webhook signatures and normalize events into [`PaymentEvent`].
pub trait PaymentWebhookVerifier: Send + Sync {
    fn provider_name(&self) -> &'static str;
    fn verify_and_parse(
        &self,
        headers: &HashMap<String, String>,
        raw_body: &[u8],
    ) -> Result<PaymentEvent>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn entitlement_manager_enforces_plan_features_and_hard_quotas() {
        let mgr = EntitlementManager::memory();
        mgr.register_plan(
            Plan::new("starter", "Starter")
                .with_feature("exports.csv")
                .with_quota("seats", QuotaLimit::Hard(3)),
        );
        mgr.register_plan(
            Plan::new("enterprise", "Enterprise")
                .with_feature("exports.csv")
                .with_feature("sso.saml")
                .with_quota("seats", QuotaLimit::Unlimited),
        );

        mgr.assign_plan("t1", "starter").await.unwrap();
        assert!(mgr.has_feature("t1", "exports.csv").await.unwrap());
        assert!(!mgr.has_feature("t1", "sso.saml").await.unwrap());

        let r1 = mgr.consume("t1", "seats", 2).await.unwrap();
        assert_eq!(r1.used, 2);
        assert_eq!(r1.remaining, Some(1));

        // Exceeding hard quota (2 + 2 > 3) must fail with Forbidden.
        assert!(matches!(
            mgr.consume("t1", "seats", 2).await,
            Err(SyathirError::Forbidden)
        ));

        // Upgrading tenant to enterprise removes seat cap and unlocks SSO.
        mgr.assign_plan("t1", "enterprise").await.unwrap();
        assert!(mgr.has_feature("t1", "sso.saml").await.unwrap());
        let r2 = mgr.consume("t1", "seats", 50).await.unwrap();
        assert_eq!(r2.used, 52);
        assert_eq!(r2.remaining, None);

        // Zero-amount probe on random metrics must not exhaust max_entries.
        let tiny_store = Arc::new(MemoryEntitlementStore::new().with_max_entries(2));
        let mgr2 = EntitlementManager::new(tiny_store);
        mgr2.register_plan(Plan::new("free", "Free").with_quota("seats", QuotaLimit::Hard(5)));
        mgr2.assign_plan("t1", "free").await.unwrap();
        for i in 0..20 {
            let _ = mgr2.consume("t1", &format!("probe_{i}"), 0).await;
        }
        // Legitimate consumption must still succeed (map not filled by 0-amount probes).
        assert_eq!(mgr2.consume("t1", "seats", 1).await.unwrap().used, 1);
    }
}
