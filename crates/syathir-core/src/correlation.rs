use std::cell::RefCell;
use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};

/// `RequestCorrelation` type for correlation.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RequestCorrelation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant_scope: Option<String>,
}

tokio::task_local! {
    static CURRENT_CORRELATION: RefCell<RequestCorrelation>;
    static CURRENT_SQL_LOG: RefCell<Vec<String>>;
}

pub async fn scope_request_correlation<F, T>(ctx: RequestCorrelation, fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    CURRENT_CORRELATION
        .scope(
            RefCell::new(ctx),
            CURRENT_SQL_LOG.scope(RefCell::new(Vec::new()), fut),
        )
        .await
}

pub fn current_request_correlation() -> RequestCorrelation {
    CURRENT_CORRELATION
        .try_with(|c| c.borrow().clone())
        .unwrap_or_default()
}

pub fn set_correlation_user(user_id: impl Into<String>) {
    let val = user_id.into();
    let _ = CURRENT_CORRELATION.try_with(|c| {
        c.borrow_mut().user_id = Some(val);
    });
}

pub fn set_correlation_tenant_scope(scope: impl Into<String>) {
    let val = scope.into();
    let _ = CURRENT_CORRELATION.try_with(|c| {
        c.borrow_mut().tenant_scope = Some(val);
    });
}

pub fn record_request_sql_trace(entry: String) {
    let max_entries = crate::config::sql_trace_max_entries();
    let _ = CURRENT_SQL_LOG.try_with(|log| {
        let mut guard = log.borrow_mut();
        if guard.len() < max_entries {
            guard.push(entry);
        }
    });
}

pub fn take_request_sql_trace() -> Vec<String> {
    CURRENT_SQL_LOG
        .try_with(|log| std::mem::take(&mut *log.borrow_mut()))
        .unwrap_or_default()
}

/// `SqlObservation` type for correlation.
#[derive(Debug, Clone)]
pub struct SqlObservation {
    pub sql: String,
    pub duration_ms: f64,
    pub backend: String,
    pub ok: bool,
    pub correlation: RequestCorrelation,
}

pub type SqlObserver = Arc<dyn Fn(&SqlObservation) + Send + Sync>;

static SQL_OBSERVERS: OnceLock<RwLock<Vec<SqlObserver>>> = OnceLock::new();

pub fn register_sql_observer(observer: SqlObserver) {
    let lock = SQL_OBSERVERS.get_or_init(|| RwLock::new(Vec::new()));
    lock.write()
        .unwrap_or_else(|e| e.into_inner())
        .push(observer);
}

pub fn notify_sql_observers(obs: &SqlObservation) {
    if let Some(lock) = SQL_OBSERVERS.get() {
        let observers = lock.read().unwrap_or_else(|e| e.into_inner()).clone();
        for cb in observers {
            cb(obs);
        }
    }
}
