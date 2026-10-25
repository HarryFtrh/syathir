//! 100% Rust Production Gateway using Cloudflare Pingora
//!
//! Features:
//! - Multi-threaded Tokio async I/O
//! - Active background health checking to Syathir `/readyz` probe
//! - Zero memory-safety overhead, Zero-GC pause

use async_trait::async_trait;
use pingora_core::server::Server;
use pingora_core::upstreams::peer::HttpPeer;
use pingora_core::Result;
use pingora_load_balancing::{health_check, selection::RoundRobin, LoadBalancer};
use pingora_proxy::{ProxyHttp, Session};
use std::sync::Arc;

pub struct SyathirLoadBalancer {
    pub lb: Arc<LoadBalancer<RoundRobin>>,
}

#[async_trait]
impl ProxyHttp for SyathirLoadBalancer {
    type CTX = ();

    fn new_ctx(&self) -> Self::CTX {}

    async fn upstream_peer(
        &self,
        _session: &mut Session,
        _ctx: &mut Self::CTX,
    ) -> Result<Box<HttpPeer>> {
        let upstream = self
            .lb
            .select(b"", 256)
            .ok_or_else(|| pingora_core::Error::new(pingora_core::ErrorType::HTTPStatus(503)))?;

        // Route dynamically to healthy Syathir backend replica
        let peer = Box::new(HttpPeer::new(upstream, false, String::new()));
        Ok(peer)
    }

    async fn response_filter(
        &self,
        _session: &mut Session,
        upstream_response: &mut pingora_core::http::ResponseHeader,
        _ctx: &mut Self::CTX,
    ) -> Result<()> {
        // Tag responses processed by native Rust Pingora Gateway
        upstream_response.insert_header("Server", "Syathir-Pingora-Gateway")?;
        Ok(())
    }
}

fn main() {
    env_logger::init();

    let mut server = Server::new(None).expect("Failed to initialize Pingora server");
    server.bootstrap();

    // Configure upstream backend replicas
    let mut upstreams = LoadBalancer::try_from_iter(["app:8000"])
        .expect("Failed to initialize upstream backend cluster");

    // Configure active HTTP health checking via /readyz probe
    let mut hc = health_check::HttpHealthCheck::new("app", false);
    hc.req.set_uri(http::Uri::from_static("/readyz"));
    upstreams.set_health_check(hc);
    upstreams.health_check_frequency = Some(std::time::Duration::from_secs(3));

    let background = health_check::health_check_service(upstreams);
    let lb = background.task();

    let mut proxy_service = pingora_proxy::http_proxy_service(
        &server.configuration,
        SyathirLoadBalancer { lb },
    );
    proxy_service.add_tcp("0.0.0.0:80");

    server.add_service(proxy_service);
    server.add_service(background);
    server.run_forever();
}
