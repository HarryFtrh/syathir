//! Syathir Pingora Declarative Edge Gateway (100% Rust)
//!
//! Provides a zero-maintenance, declarative edge proxy experience powered by
//! Cloudflare Pingora with zero-touch ACME webroot challenge support.

use async_trait::async_trait;
use pingora_core::server::Server;
use pingora_core::upstreams::peer::HttpPeer;
use pingora_core::Result;
use pingora_load_balancing::{health_check, selection::RoundRobin, LoadBalancer};
use pingora_proxy::{ProxyHttp, Session};
use std::env;
use std::sync::Arc;

pub struct SyathirLoadBalancer {
    pub lb: Arc<LoadBalancer<RoundRobin>>,
    pub upstream_addr: String,
}

#[async_trait]
impl ProxyHttp for SyathirLoadBalancer {
    type CTX = ();

    fn new_ctx(&self) -> Self::CTX {}

    async fn request_filter(&self, session: &mut Session, _ctx: &mut Self::CTX) -> Result<bool> {
        let path = session.req_header().uri.path();
        // Zero-Touch ACME Webroot Challenge Resolver:
        // Serves Let's Encrypt validation files from shared volume directly without port 80 collisions!
        if path.starts_with("/.well-known/acme-challenge/") {
            let token = path.trim_start_matches("/.well-known/acme-challenge/");
            let challenge_file = format!("/var/www/acme-challenges/.well-known/acme-challenge/{token}");
            if let Ok(content) = std::fs::read(&challenge_file) {
                let mut header = pingora_core::http::ResponseHeader::build(200, None).unwrap();
                header.insert_header("Content-Type", "text/plain").unwrap();
                header.insert_header("Content-Length", content.len().to_string()).unwrap();
                session.write_response_header(Box::new(header)).await?;
                session.write_response_body(Some(content.into()), true).await?;
                return Ok(true); // Challenge answered, do not forward to upstream
            }
        }
        Ok(false)
    }

    async fn upstream_peer(
        &self,
        _session: &mut Session,
        _ctx: &mut Self::CTX,
    ) -> Result<Box<HttpPeer>> {
        let upstream = self
            .lb
            .select(b"", 256)
            .ok_or_else(|| pingora_core::Error::new(pingora_core::ErrorType::HTTPStatus(503)))?;

        let peer = Box::new(HttpPeer::new(upstream, false, String::new()));
        Ok(peer)
    }

    async fn response_filter(
        &self,
        _session: &mut Session,
        upstream_response: &mut pingora_core::http::ResponseHeader,
        _ctx: &mut Self::CTX,
    ) -> Result<()> {
        upstream_response.insert_header("Server", "Syathir-Pingora-Gateway")?;
        Ok(())
    }
}

fn main() {
    env_logger::init();

    let upstream_addr = env::var("PINGORA_UPSTREAM").unwrap_or_else(|_| "app:8000".to_string());
    let listen_addr = env::var("PINGORA_LISTEN").unwrap_or_else(|_| "0.0.0.0:80".to_string());
    let health_path = env::var("PINGORA_HEALTH_PATH").unwrap_or_else(|_| "/readyz".to_string());
    let health_interval_secs: u64 = env::var("PINGORA_HEALTH_INTERVAL")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);

    println!("==========================================================");
    println!(" [🚀] Starting Syathir Pingora Edge Gateway (100% Rust)");
    println!("      Listen:   {}", listen_addr);
    println!("      Upstream: {}", upstream_addr);
    println!("      Probe:    {} (every {}s)", health_path, health_interval_secs);
    println!("      ACME:     Webroot challenge auto-resolver enabled");
    println!("==========================================================");

    let mut server = Server::new(None).expect("Failed to initialize Pingora server");
    server.bootstrap();

    let mut upstreams = LoadBalancer::try_from_iter([upstream_addr.as_str()])
        .expect("Failed to initialize upstream cluster");

    let mut hc = health_check::HttpHealthCheck::new("app", false);
    if let Ok(uri) = health_path.parse::<http::Uri>() {
        hc.req.set_uri(uri);
    }
    upstreams.set_health_check(hc);
    upstreams.health_check_frequency = Some(std::time::Duration::from_secs(health_interval_secs));

    let background = health_check::health_check_service(upstreams);
    let lb = background.task();

    let mut proxy_service = pingora_proxy::http_proxy_service(
        &server.configuration,
        SyathirLoadBalancer {
            lb,
            upstream_addr,
        },
    );
    proxy_service.add_tcp(&listen_addr);

    server.add_service(proxy_service);
    server.add_service(background);
    server.run_forever();
}
