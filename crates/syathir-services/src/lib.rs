#![forbid(unsafe_code)]

pub mod circuit_breaker;
pub mod entitlement;
pub mod lock;
#[cfg(feature = "database-queue")]
pub mod retention;
pub mod state_machine;

#[cfg(any(feature = "schedule", feature = "queue"))]
pub mod alerts;
#[cfg(any(feature = "schedule", feature = "queue"))]
pub mod retry;

#[cfg(feature = "audit-sink")]
pub mod audit_sink;
#[cfg(feature = "cache")]
pub mod cache;
#[cfg(feature = "event")]
pub mod event;
#[cfg(feature = "feature")]
pub mod feature;
#[cfg(feature = "limiter")]
pub mod limiter;
#[cfg(feature = "mail")]
pub mod mail;
#[cfg(feature = "notify")]
pub mod notify;
#[cfg(feature = "queue")]
pub mod queue;
#[cfg(feature = "schedule")]
pub mod schedule;
#[cfg(feature = "search")]
pub mod search;
#[cfg(feature = "storage")]
pub mod storage;
#[cfg(feature = "queue")]
pub mod workflow;

/// Shared SSRF-safe DNS-pinning resolver for outbound HTTP clients in `syathir-services`.
#[cfg(any(feature = "http-client", feature = "http-mail"))]
#[cfg(any(
    feature = "notify",
    feature = "schedule",
    feature = "queue",
    feature = "http-mail"
))]
pub(crate) struct SafeOutboundDnsResolver;

#[cfg(any(feature = "http-client", feature = "http-mail"))]
#[cfg(any(
    feature = "notify",
    feature = "schedule",
    feature = "queue",
    feature = "http-mail"
))]
impl reqwest::dns::Resolve for SafeOutboundDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = syathir_core::proxy::resolve_safe_host(&host)
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}
