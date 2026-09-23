//! Prometheus metrics collection and exposition.

pub mod handler;
pub mod middleware;
pub mod registry;

pub use handler::prometheus_metrics_handler;
pub use middleware::metrics_middleware;
#[allow(deprecated)]
pub use registry::MetricsRegistry;
#[allow(deprecated)]
pub use registry::MetricsRegistry as HttpMetricsRegistry;

#[cfg(test)]
#[allow(deprecated)]
mod tests {
    use super::*;

    #[test]
    fn test_metrics_registry_records_and_renders() {
        let registry = MetricsRegistry::new();
        registry.inc_active();
        registry.record_request("GET", 200, 12.5);
        registry.record_request("POST", 201, 85.0);
        registry.record_request("GET", 500, 250.0);
        registry.dec_active();

        let rendered = registry.render();
        assert!(rendered.contains("http_requests_in_flight 0"));
        assert!(rendered.contains("http_requests_total{method=\"GET\",status=\"200\"} 1"));
        assert!(rendered.contains("http_requests_total{method=\"POST\",status=\"201\"} 1"));
        assert!(rendered.contains("http_requests_total{method=\"GET\",status=\"500\"} 1"));
        assert!(rendered.contains("http_request_duration_ms_bucket"));
    }
}
