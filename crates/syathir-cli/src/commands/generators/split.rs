use super::*;

#[cfg(test)]
pub(crate) fn split_module(name: &str, root: &Path) -> Result<()> {
    split_module_with_opts(name, root, false)
}

pub(crate) fn split_module_with_opts(name: &str, root: &Path, grpc: bool) -> Result<()> {
    let slug = to_snake(name);
    let pascal = to_pascal(&slug);
    let type_name = format!("{pascal}Module");
    let mod_src = root.join("src/modules").join(&slug);
    if !mod_src.exists() {
        bail!(
            "module not found: {} — run `syathir add module {slug}` first",
            mod_src.display()
        );
    }

    let svc = root.join("services").join(&slug);
    if svc.exists() {
        bail!("already exists: {}", svc.display());
    }
    fs::create_dir_all(svc.join("src"))?;

    let syathir_dep_line = rewrite_split_syathir_dep(root);
    let grpc_deps = if grpc {
        "tonic = \"0.13\"\nprost = \"0.13\"\n\n[build-dependencies]\ntonic-build = \"0.13\"\n"
    } else {
        ""
    };

    let crate_name = format!("{slug}_service");
    fs::write(
        svc.join("Cargo.toml"),
        format!(
            r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2021"
publish = false

# Standalone binary for the `{slug}` module.
[dependencies]
{syathir_dep_line}
async-trait = "0.1"
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"
tokio = {{ version = "1", features = ["full"] }}
{grpc_deps}"#
        ),
    )?;

    if grpc {
        let proto_dir = svc.join("proto");
        fs::create_dir_all(&proto_dir)?;
        fs::write(
            proto_dir.join(format!("{slug}.proto")),
            format!(
                r#"syntax = "proto3";

package syathir.{slug}.v1;

service {pascal}Service {{
  rpc HealthCheck (HealthRequest) returns (HealthReply);
}}

message HealthRequest {{}}

message HealthReply {{
  string service = 1;
  bool ok = 2;
}}
"#
            ),
        )?;
        fs::write(
            svc.join("build.rs"),
            format!(
                r#"fn main() -> Result<(), Box<dyn std::error::Error>> {{
    tonic_build::compile_protos("proto/{slug}.proto")?;
    Ok(())
}}
"#
            ),
        )?;
    }

    let main_rs = if grpc {
        format!(
            r#"//! `{slug}` as a standalone HTTP + gRPC microservice (extracted from the modular monolith).

use std::net::SocketAddr;
use syathir::prelude::*;
use tonic::{{transport::Server, Request as GrpcRequest, Response as GrpcResponse, Status}};

pub mod pb {{
    tonic::include_proto!("syathir.{slug}.v1");
}}

use pb::{{{slug}_service_server::{{{pascal}Service, {pascal}ServiceServer}}, HealthReply, HealthRequest}};

#[derive(Default)]
pub struct {pascal}GrpcServer;

#[tonic::async_trait]
impl {pascal}Service for {pascal}GrpcServer {{
    async fn health_check(
        &self,
        _request: GrpcRequest<HealthRequest>,
    ) -> std::result::Result<GrpcResponse<HealthReply>, Status> {{
        Ok(GrpcResponse::new(HealthReply {{
            service: "{slug}".to_string(),
            ok: true,
        }}))
    }}
}}

#[tokio::main]
async fn main() -> Result<()> {{
    std::env::set_var("APP_NAME", "{slug}-service");

    let grpc_port: u16 = syathir::env_parse("GRPC_PORT", 50051);
    let grpc_addr: SocketAddr = format!("0.0.0.0:{{grpc_port}}")
        .parse()
        .map_err(|e| SyathirError::Config(format!("invalid GRPC_PORT: {{e}}")))?;

    let grpc_fut = async move {{
        tracing::info!(%grpc_addr, service = "{slug}", "Starting gRPC server");
        Server::builder()
            .add_service({pascal}ServiceServer::new({pascal}GrpcServer))
            .serve(grpc_addr)
            .await
            .map_err(|e| SyathirError::Internal(format!("gRPC server error: {{e}}")))
    }};

    let http_fut = App::new()
        .route("/healthz", get(|| async {{ Json(serde_json::json!({{ "service": "{slug}", "ok": true }})) }}))
        .serve();

    tokio::try_join!(http_fut, grpc_fut)?;
    Ok(())
}}
"#
        )
    } else {
        format!(
            r#"//! `{slug}` as a standalone service (extracted from the modular monolith).

use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {{
    std::env::set_var("APP_NAME", "{slug}-service");

    App::new()
        .route("/healthz", get(|| async {{ Json(serde_json::json!({{ "service": "{slug}", "ok": true }})) }}))
        .serve()
        .await
}}
"#
        )
    };
    fs::write(svc.join("src/main.rs"), main_rs)?;

    // Generate typed client facade in the monolith (`src/modules/<slug>/client.rs`)
    // so existing callers can switch from in-process `api.rs` to remote HTTP/gRPC cleanly.
    let env_url_key = format!("{}_SERVICE_URL", slug.to_ascii_uppercase());
    let client_path = mod_src.join("client.rs");
    if !client_path.exists() {
        let client_rs = if grpc {
            format!(
                r#"//! Remote HTTP/gRPC client facade for the extracted `{slug}` microservice.
//! Configure `{env_url_key}` (e.g. `http://127.0.0.1:8100` or `http://127.0.0.1:50051`).

use syathir::core::{{env_or, Result, SyathirError}};

#[derive(Clone, Debug)]
pub struct {pascal}Client {{
    base_url: String,
}}

impl {pascal}Client {{
    pub fn from_env() -> Self {{
        Self::new(env_or("{env_url_key}", "http://127.0.0.1:8100"))
    }}

    pub fn new(base_url: impl Into<String>) -> Self {{
        Self {{
            base_url: base_url.into().trim_end_matches('/').to_string(),
        }}
    }}

    pub fn base_url(&self) -> &str {{
        &self.base_url
    }}

    /// Endpoint URL for `{slug}` health check (HTTP `/healthz` or gRPC `syathir.{slug}.v1.{pascal}Service/HealthCheck`).
    pub fn healthz_url(&self) -> Result<String> {{
        if self.base_url.is_empty() {{
            return Err(SyathirError::Config("{env_url_key} cannot be empty".into()));
        }}
        Ok(format!("{{}}/healthz", self.base_url))
    }}
}}
"#
            )
        } else {
            format!(
                r#"//! Remote HTTP client facade for the extracted `{slug}` microservice.
//! Configure `{env_url_key}` (e.g. `http://127.0.0.1:8100`).

use syathir::core::{{env_or, Result, SyathirError}};

#[derive(Clone, Debug)]
pub struct {pascal}Client {{
    base_url: String,
}}

impl {pascal}Client {{
    pub fn from_env() -> Self {{
        Self::new(env_or("{env_url_key}", "http://127.0.0.1:8100"))
    }}

    pub fn new(base_url: impl Into<String>) -> Self {{
        Self {{
            base_url: base_url.into().trim_end_matches('/').to_string(),
        }}
    }}

    pub fn base_url(&self) -> &str {{
        &self.base_url
    }}

    pub fn healthz_url(&self) -> Result<String> {{
        if self.base_url.is_empty() {{
            return Err(SyathirError::Config("{env_url_key} cannot be empty".into()));
        }}
        Ok(format!("{{}}/healthz", self.base_url))
    }}
}}
"#
            )
        };
        fs::write(&client_path, client_rs)?;
    }

    fs::write(
        svc.join("SPLIT.md"),
        format!(
            r#"# Split: `{slug}`

Extracted from the Syathir modular monolith.

## Cut-over

1. Copy `src/modules/{slug}/` into this service (or publish a shared crate) and register `{type_name}` in `src/main.rs` (`mod {slug}; ... app = app.module(&{slug}::{type_name});`).
2. Update `App::new()` in `src/main.rs` to boot via `syathir::boot().await?.module(&...).serve().await` once the module's routes and dependencies are moved over.
3. In the monolith, keep `modules::{slug}::api` but implement it as an HTTP/gRPC
   client with the **same** function signatures (facade) so callers barely change.
4. Run on its own port (`APP_PORT=8100`).
5. Add auth / mTLS between monolith and this service when you go beyond localhost.

Other modules stay in the monolith — only `{slug}` moves.
"#
        ),
    )?;

    println!("Scaffolded service {}", svc.display());
    println!("  Read {}", svc.join("SPLIT.md").display());
    println!("  Remaining modules stay in the monolith.");
    Ok(())
}

fn rewrite_split_syathir_dep(root: &Path) -> String {
    let fallback = format!(r#"syathir = "{}""#, env!("CARGO_PKG_VERSION"));
    let Ok(toml) = fs::read_to_string(root.join("Cargo.toml")) else {
        return fallback;
    };
    let Some(raw) = toml
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("syathir =") || l.starts_with("syathir="))
    else {
        return fallback;
    };

    if raw.contains("workspace = true") || raw.contains("workspace=true") {
        let mut dir = root.to_path_buf();
        loop {
            let cand = dir.join("crates/syathir");
            if cand.join("Cargo.toml").exists() {
                return format!(r#"syathir = {{ path = "{}" }}"#, cand.display().to_string().replace('\\', "/"));
            }
            if !dir.pop() {
                break;
            }
        }
        return fallback;
    }

    if let Some(start) = raw.find("path = \"") {
        let after = &raw[start + 8..];
        if let Some(end) = after.find('"') {
            let orig_path = &after[..end];
            let p = Path::new(orig_path);
            let adjusted = if p.is_absolute() {
                orig_path.to_string()
            } else {
                let resolved = root.join(p);
                if let Ok(canon) = resolved.canonicalize() {
                    let s = canon.to_string_lossy();
                    s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\', "/")
                } else {
                    format!("../../{}", orig_path.trim_start_matches("./"))
                }
            };
            let mut out = String::with_capacity(raw.len() + 16);
            out.push_str(&raw[..start + 8]);
            out.push_str(&adjusted);
            out.push_str(&after[end..]);
            return out;
        }
    }

    raw.to_string()
}

