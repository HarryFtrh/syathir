use anyhow::{bail, Context, Result};
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerRuntime {
    Kiri,
    Docker,
    Podman,
}

impl ContainerRuntime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Kiri => "kiri",
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }

    pub fn binary(self) -> &'static str {
        self.as_str()
    }

    pub fn compose_args<'a>(self, compose_file: Option<&'a str>, subargs: &[&'a str]) -> Vec<&'a str> {
        let mut out = vec!["compose"];
        if let Some(f) = compose_file {
            out.push("-f");
            out.push(f);
        }
        out.extend_from_slice(subargs);
        out
    }
}

pub fn parse_container_runtime(raw: &str) -> Option<ContainerRuntime> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "kiri" => Some(ContainerRuntime::Kiri),
        "docker" => Some(ContainerRuntime::Docker),
        "podman" => Some(ContainerRuntime::Podman),
        _ => None,
    }
}

fn command_exists(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let candidate = dir.join(bin);
                candidate.is_file()
                    || (cfg!(windows) && dir.join(format!("{bin}.exe")).is_file())
            })
        })
        .unwrap_or(false)
}

pub fn detect_container_runtime() -> Option<ContainerRuntime> {
    if let Ok(override_rt) = std::env::var("SYATHIR_CONTAINER_RUNTIME") {
        if let Some(rt) = parse_container_runtime(&override_rt) {
            return Some(rt);
        }
    }

    if command_exists("kiri") {
        return Some(ContainerRuntime::Kiri);
    }
    if command_exists("docker") {
        return Some(ContainerRuntime::Docker);
    }
    if command_exists("podman") {
        return Some(ContainerRuntime::Podman);
    }
    None
}

fn resolve_compose_file(root: &Path) -> Option<&'static str> {
    [
        "compose.yml",
        "compose.yaml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ]
    .into_iter()
    .find(|candidate| root.join(candidate).exists())
}

pub fn print_kiri_status(root: &Path) -> Result<()> {
    println!("\x1b[1;36m=== Syathir Container Runtime Status ===\x1b[0m");
    match detect_container_runtime() {
        Some(rt) => println!("  Active Runtime : \x1b[1;32m{}\x1b[0m", rt.as_str()),
        None => {
            println!("  Active Runtime : \x1b[1;33mnone detected\x1b[0m");
            return Ok(());
        }
    }

    if let Some(cf) = resolve_compose_file(root) {
        println!("  Compose File   : {cf}");
    }

    if command_exists("kiri") {
        println!("\nRunning `kiri ps`:");
        let _ = Command::new("kiri").arg("ps").current_dir(root).status();
    }
    Ok(())
}

pub fn run_compose_command(root: &Path, compose_file: Option<&str>, subargs: &[&str]) -> Result<()> {
    let rt = detect_container_runtime().ok_or_else(|| {
        anyhow::anyhow!(
            "No container runtime (`kiri`, `docker`, or `podman`) found on PATH."
        )
    })?;

    let effective_file = compose_file.or_else(|| resolve_compose_file(root));
    let args = rt.compose_args(effective_file, subargs);
    println!(
        "\x1b[1;36m→ Running `{} {}`\x1b[0m",
        rt.binary(),
        args.join(" ")
    );
    let status = Command::new(rt.binary())
        .args(&args)
        .current_dir(root)
        .status()
        .with_context(|| format!("Failed to spawn `{}`", rt.binary()))?;
    if !status.success() {
        bail!("`{} {}` exited with status {status}", rt.binary(), args.join(" "));
    }
    Ok(())
}

pub fn run_kiri_share(root: &Path, port: u16, name: Option<&str>) -> Result<()> {
    if !command_exists("kiri") {
        bail!("`kiri` CLI is required on PATH for HTTPS port sharing.");
    }
    let port_str = port.to_string();
    let mut args = vec!["share", port_str.as_str()];
    if let Some(n) = name {
        args.push("--name");
        args.push(n);
    }
    println!("\x1b[1;36m→ Sharing local port {port} via `kiri {}`\x1b[0m", args.join(" "));
    let status = Command::new("kiri")
        .args(&args)
        .current_dir(root)
        .status()
        .context("Failed to execute `kiri share`")?;
    if !status.success() {
        bail!("`kiri share` exited with status {status}");
    }
    Ok(())
}

pub fn run_kiri_k8s(root: &Path, action: &str) -> Result<()> {
    if !command_exists("kiri") {
        bail!("`kiri` CLI is required on PATH for `kiri k8s`.");
    }
    let args: Vec<&str> = match action {
        "start" => vec!["k8s", "start", "--use"],
        "stop" => vec!["k8s", "stop"],
        "delete" => vec!["k8s", "delete"],
        _ => vec!["k8s", "status"],
    };
    println!("\x1b[1;36m→ Running `kiri {}`\x1b[0m", args.join(" "));
    let status = Command::new("kiri")
        .args(&args)
        .current_dir(root)
        .status()
        .context("Failed to execute `kiri k8s`")?;
    if !status.success() {
        bail!("`kiri k8s` exited with status {status}");
    }
    Ok(())
}

fn resolve_app_port() -> u16 {
    std::env::var("APP_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(8000)
}

fn resolve_healthcheck_path() -> String {
    std::env::var("DOCKER_HEALTHCHECK_PATH")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "/readyz".to_string())
}

pub(crate) fn generate_secret_hex(num_bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; num_bytes];
    getrandom::fill(&mut buf).map_err(|e| anyhow::anyhow!("CSPRNG failed: {e}"))?;
    let mut hex = String::with_capacity(num_bytes * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn ensure_compose_env_secrets(
    root: &Path,
    with_clickhouse: bool,
    with_meilisearch: bool,
    with_opensearch: bool,
    with_elasticsearch: bool,
) -> Result<bool> {
    let env_path = root.join(".env");
    let existing = if env_path.exists() {
        fs::read_to_string(&env_path).with_context(|| format!("Failed to read {:?}", env_path))?
    } else {
        String::new()
    };

    let has_pg_pass = existing
        .lines()
        .any(|l| l.trim_start().starts_with("POSTGRES_PASSWORD="));
    let has_redis_pass = existing
        .lines()
        .any(|l| l.trim_start().starts_with("REDIS_PASSWORD="));
    let has_ch_pass = !with_clickhouse
        || existing
            .lines()
            .any(|l| l.trim_start().starts_with("CLICKHOUSE_PASSWORD="));
    let has_meili_key = !with_meilisearch
        || existing
            .lines()
            .any(|l| l.trim_start().starts_with("MEILISEARCH_KEY="));
    let has_os_pass = !with_opensearch
        || existing
            .lines()
            .any(|l| l.trim_start().starts_with("OPENSEARCH_PASSWORD="));
    let has_es_pass = !with_elasticsearch
        || existing
            .lines()
            .any(|l| l.trim_start().starts_with("ELASTICSEARCH_PASSWORD="));

    if has_pg_pass && has_redis_pass && has_ch_pass && has_meili_key && has_os_pass && has_es_pass {
        return Ok(false);
    }

    let mut out = existing;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !has_pg_pass {
        let pass = generate_secret_hex(16)?;
        out.push_str(&format!("POSTGRES_PASSWORD={pass}\n"));
    }
    if !has_redis_pass {
        let pass = generate_secret_hex(16)?;
        out.push_str(&format!("REDIS_PASSWORD={pass}\n"));
    }
    if !has_ch_pass {
        let pass = generate_secret_hex(16)?;
        out.push_str(&format!("CLICKHOUSE_PASSWORD={pass}\n"));
    }
    if !has_meili_key {
        let key = generate_secret_hex(24)?;
        out.push_str(&format!("MEILISEARCH_KEY={key}\n"));
    }
    if !has_os_pass {
        let hex = generate_secret_hex(12)?;
        out.push_str(&format!("OPENSEARCH_PASSWORD=Os!{hex}A9\n"));
    }
    if !has_es_pass {
        let pass = generate_secret_hex(16)?;
        out.push_str(&format!("ELASTICSEARCH_PASSWORD={pass}\n"));
    }
    fs::write(&env_path, out).with_context(|| format!("Failed to write {:?}", env_path))?;
    Ok(true)
}

fn validate_safe_name(value: &str, label: &str) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        bail!("Invalid {label} '{value}': must be 1..=64 ASCII alphanumeric, '-', or '_' characters");
    }
    Ok(trimmed.to_string())
}

#[allow(clippy::too_many_arguments)]
pub fn init_docker(
    root: &Path,
    app_name: &str,
    force: bool,
    with_replica: bool,
    with_clickhouse: bool,
    with_meilisearch: bool,
    with_opensearch: bool,
    with_elasticsearch: bool,
) -> Result<()> {
    let validated = validate_safe_name(app_name, "app name")?;
    let clean_app = validated.replace('-', "_");

    let dockerfile_path = root.join("Dockerfile");
    if dockerfile_path.exists() && !force {
        println!("\x1b[33m! Dockerfile already exists. Use --force to overwrite.\x1b[0m");
    } else {
        let rust_builder_image = std::env::var("RUST_BUILDER_IMAGE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "lukemathwalker/cargo-chef:latest-rust-1.85-alpine".to_string());
        let alpine_runtime_image = std::env::var("ALPINE_RUNTIME_IMAGE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "alpine:3.20".to_string());

        let app_port = resolve_app_port();
        let health_path = resolve_healthcheck_path();

        let has_frontend = root.join("package.json").exists();
        let node_stage = if has_frontend {
            r#"
FROM node:22-alpine AS assets
WORKDIR /app
COPY package*.json ./
RUN npm ci
COPY . .
RUN npm run build
"#
        } else {
            ""
        };
        let copy_assets = if has_frontend {
            "\nCOPY --from=assets --chown=syathir:syathir /app/public /app/public"
        } else {
            ""
        };

        let dockerfile_content = format!(
            r#"# syntax=docker/dockerfile:1.4
# Multi-stage ultra-fast Rust build using cargo-chef dependency caching
{node_stage}
FROM {rust_builder_image} AS chef
WORKDIR /app
RUN apk add --no-cache musl-dev gcc make openssl-dev pkgconfig

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
COPY --from=planner /app/recipe.json recipe.json
# Build and cache dependencies layer
RUN cargo chef cook --release --locked --recipe-path recipe.json

# Copy source and compile application binary
COPY . .
RUN mkdir -p /app/database /app/views /app/public && cargo build --release --locked --bin {clean_app}

# Minimal, secure production runtime
FROM {alpine_runtime_image} AS runtime
WORKDIR /app

RUN apk add --no-cache ca-certificates tzdata curl libgcc \
    && addgroup -g 10001 -S syathir \
    && adduser -u 10001 -S syathir -G syathir \
    && mkdir -p /app/storage/uploads /app/database /app/public /app/views \
    && chown -R syathir:syathir /app

COPY --from=builder --chown=syathir:syathir /app/target/release/{clean_app} /usr/local/bin/app
COPY --from=builder --chown=syathir:syathir /app/database /app/database
COPY --from=builder --chown=syathir:syathir /app/views /app/views{copy_assets}

USER syathir:syathir

ENV APP_ENV=production \
    APP_PORT={app_port} \
    STORAGE_DISK=local \
    STORAGE_ROOT=/app/storage/uploads \
    RUST_LOG=info

EXPOSE {app_port}

HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD sh -c "curl -f http://127.0.0.1:${{APP_PORT:-{app_port}}}{health_path} || exit 1"

ENTRYPOINT ["/usr/local/bin/app", "serve"]
"#
        );
        fs::write(&dockerfile_path, dockerfile_content)
            .with_context(|| format!("Failed to write {:?}", dockerfile_path))?;
        println!("\x1b[1;32m✓ Created Dockerfile (Multi-stage cargo-chef, Kiri & OCI compatible)\x1b[0m");
    }

    let compose_path = root.join("compose.yml");
    if compose_path.exists() && !force {
        println!("\x1b[33m! compose.yml already exists. Use --force to overwrite.\x1b[0m");
    } else {
        let replica_env = if with_replica {
            format!(
                "\n      DATABASE_REPLICA_URL: postgres://${{POSTGRES_USER:-postgres}}:${{POSTGRES_PASSWORD:?Set POSTGRES_PASSWORD in .env}}@postgres_replica:5432/${{POSTGRES_DB:-{clean_app}}}"
            )
        } else {
            String::new()
        };
        let replica_depends = if with_replica {
            "\n      postgres_replica:\n        condition: service_healthy"
        } else {
            ""
        };
        let primary_cmd = if with_replica {
            "\n    command: [\"postgres\", \"-c\", \"wal_level=replica\", \"-c\", \"max_wal_senders=10\", \"-c\", \"hot_standby=on\"]"
        } else {
            ""
        };
        let replica_service = if with_replica {
            format!(
                r#"
  postgres_replica:
    image: postgres:16-alpine
    container_name: {clean_app}_db_replica
    restart: unless-stopped
    ports:
      - "127.0.0.1:5433:5432"
    environment:
      PGPASSWORD: ${{POSTGRES_PASSWORD:?Set POSTGRES_PASSWORD in .env}}
    entrypoint:
      - sh
      - -c
      - |
        if [ ! -s /var/lib/postgresql/data/PG_VERSION ]; then
          rm -rf /var/lib/postgresql/data/*
          until pg_isready -h postgres -U "${{POSTGRES_USER:-postgres}}"; do sleep 1; done
          pg_basebackup -h postgres -U "${{POSTGRES_USER:-postgres}}" -D /var/lib/postgresql/data -Fp -Xs -R
          chmod 700 /var/lib/postgresql/data
        fi
        exec docker-entrypoint.sh postgres -c hot_standby=on
    volumes:
      - pgreplica:/var/lib/postgresql/data
    depends_on:
      postgres:
        condition: service_healthy
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U ${{POSTGRES_USER:-postgres}}"]
      interval: 5s
      timeout: 3s
      retries: 10
"#
            )
        } else {
            String::new()
        };
        let replica_vol = if with_replica { "\n  pgreplica:" } else { "" };
        let ch_env = if with_clickhouse {
            format!(
                "\n      CLICKHOUSE_URL: http://clickhouse:8123\n      CLICKHOUSE_DB: ${{CLICKHOUSE_DB:-{clean_app}_analytics}}\n      CLICKHOUSE_USER: ${{CLICKHOUSE_USER:-default}}\n      CLICKHOUSE_PASSWORD: ${{CLICKHOUSE_PASSWORD:?Set CLICKHOUSE_PASSWORD in .env}}"
            )
        } else {
            String::new()
        };
        let ch_depends = if with_clickhouse {
            "\n      clickhouse:\n        condition: service_healthy"
        } else {
            ""
        };
        let ch_service = if with_clickhouse {
            format!(
                r#"
  clickhouse:
    image: clickhouse/clickhouse-server:24-alpine
    container_name: {clean_app}_clickhouse
    restart: unless-stopped
    ports:
      - "127.0.0.1:8123:8123"
      - "127.0.0.1:9000:9000"
    environment:
      CLICKHOUSE_DB: ${{CLICKHOUSE_DB:-{clean_app}_analytics}}
      CLICKHOUSE_USER: ${{CLICKHOUSE_USER:-default}}
      CLICKHOUSE_PASSWORD: ${{CLICKHOUSE_PASSWORD:?Set CLICKHOUSE_PASSWORD in .env}}
      CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT: 1
    volumes:
      - chdata:/var/lib/clickhouse
    healthcheck:
      test: ["CMD", "wget", "--no-verbose", "--tries=1", "--spider", "http://127.0.0.1:8123/ping"]
      interval: 5s
      timeout: 3s
      retries: 10
"#
            )
        } else {
            String::new()
        };
        let ch_vol = if with_clickhouse { "\n  chdata:" } else { "" };
        let meili_env = if with_meilisearch {
            "\n      SEARCH_DRIVER: meilisearch\n      MEILISEARCH_HOST: http://meilisearch:7700\n      MEILISEARCH_KEY: ${MEILISEARCH_KEY:?Set MEILISEARCH_KEY in .env}"
        } else {
            ""
        };
        let meili_depends = if with_meilisearch {
            "\n      meilisearch:\n        condition: service_healthy"
        } else {
            ""
        };
        let meili_service = if with_meilisearch {
            format!(
                r#"
  meilisearch:
    image: getmeili/meilisearch:v1.12
    container_name: {clean_app}_meilisearch
    restart: unless-stopped
    ports:
      - "127.0.0.1:7700:7700"
    environment:
      MEILI_ENV: production
      MEILI_MASTER_KEY: ${{MEILISEARCH_KEY:?Set MEILISEARCH_KEY in .env}}
    volumes:
      - meilidata:/meili_data
    healthcheck:
      test: ["CMD-SHELL", "curl -fsS http://127.0.0.1:7700/health >/dev/null"]
      interval: 10s
      timeout: 5s
      retries: 10
"#
            )
        } else {
            String::new()
        };
        let meili_vol = if with_meilisearch { "\n  meilidata:" } else { "" };
        let os_env = if with_opensearch {
            "\n      SEARCH_DRIVER: opensearch\n      OPENSEARCH_URL: https://opensearch:9200\n      OPENSEARCH_USER: admin\n      OPENSEARCH_PASSWORD: ${OPENSEARCH_PASSWORD:?Set OPENSEARCH_PASSWORD in .env}\n      OPENSEARCH_TLS_INSECURE: \"true\""
        } else {
            ""
        };
        let os_depends = if with_opensearch {
            "\n      opensearch:\n        condition: service_healthy"
        } else {
            ""
        };
        let os_service = if with_opensearch {
            format!(
                r#"
  opensearch:
    image: opensearchproject/opensearch:2.18.0
    container_name: {clean_app}_opensearch
    restart: unless-stopped
    ports:
      - "127.0.0.1:9200:9200"
    environment:
      discovery.type: single-node
      OPENSEARCH_INITIAL_ADMIN_PASSWORD: ${{OPENSEARCH_PASSWORD:?Set OPENSEARCH_PASSWORD in .env}}
      OPENSEARCH_JAVA_OPTS: "-Xms512m -Xmx512m"
    volumes:
      - osdata:/usr/share/opensearch/data
    healthcheck:
      test: ["CMD-SHELL", "curl -kfsS -u admin:\"$$OPENSEARCH_INITIAL_ADMIN_PASSWORD\" https://127.0.0.1:9200/_cluster/health >/dev/null"]
      interval: 10s
      timeout: 5s
      retries: 15
"#
            )
        } else {
            String::new()
        };
        let os_vol = if with_opensearch { "\n  osdata:" } else { "" };
        let es_env = if with_elasticsearch {
            "\n      SEARCH_DRIVER: elasticsearch\n      ELASTICSEARCH_URL: http://elasticsearch:9200\n      ELASTICSEARCH_USER: elastic\n      ELASTICSEARCH_PASSWORD: ${ELASTICSEARCH_PASSWORD:?Set ELASTICSEARCH_PASSWORD in .env}"
        } else {
            ""
        };
        let es_depends = if with_elasticsearch {
            "\n      elasticsearch:\n        condition: service_healthy"
        } else {
            ""
        };
        let es_service = if with_elasticsearch {
            format!(
                r#"
  elasticsearch:
    image: docker.elastic.co/elasticsearch/elasticsearch:8.17.0
    container_name: {clean_app}_es
    restart: unless-stopped
    ports:
      - "127.0.0.1:9200:9200"
    environment:
      discovery.type: single-node
      xpack.security.enabled: "true"
      xpack.security.http.ssl.enabled: "false"
      ELASTIC_PASSWORD: ${{ELASTICSEARCH_PASSWORD:?Set ELASTICSEARCH_PASSWORD in .env}}
      ES_JAVA_OPTS: "-Xms512m -Xmx512m"
    volumes:
      - esdata:/usr/share/elasticsearch/data
    healthcheck:
      test: ["CMD-SHELL", "curl -fsS -u elastic:\"$$ELASTIC_PASSWORD\" http://127.0.0.1:9200/_cluster/health >/dev/null"]
      interval: 10s
      timeout: 5s
      retries: 15
"#
            )
        } else {
            String::new()
        };
        let es_vol = if with_elasticsearch { "\n  esdata:" } else { "" };

        let has_queue_worker = project_supports_queue(root);
        let worker_service = if has_queue_worker {
            format!(
                r#"
  worker:
    build:
      context: .
      dockerfile: Dockerfile
    container_name: {clean_app}_worker
    restart: unless-stopped
    stop_grace_period: 35s
    entrypoint: ["/usr/local/bin/app", "work", "--concurrency", "4", "--drain-timeout", "30"]
    environment:
      APP_ENV: production
      APP_KEY: ${{APP_KEY:?Set APP_KEY in .env}}
      STORAGE_DISK: local
      STORAGE_ROOT: /app/storage/uploads
      DATABASE_URL: postgres://${{POSTGRES_USER:-postgres}}:${{POSTGRES_PASSWORD:?Set POSTGRES_PASSWORD in .env}}@postgres:5432/${{POSTGRES_DB:-{clean_app}}}
      REDIS_URL: redis://:${{REDIS_PASSWORD:?Set REDIS_PASSWORD in .env}}@redis:6379/0{ch_env}{meili_env}{os_env}{es_env}
      RUST_LOG: info
    volumes:
      - uploads:/app/storage/uploads
    depends_on:
      migrator:
        condition: service_completed_successfully
      postgres:
        condition: service_healthy
      redis:
        condition: service_healthy{ch_depends}{meili_depends}{os_depends}{es_depends}
"#
            )
        } else {
            String::new()
        };

        let app_port = resolve_app_port();
        let health_path = resolve_healthcheck_path();
        let default_rate_max = syathir_core::DEFAULT_RATE_LIMIT_MAX;
        let default_rate_window = syathir_core::DEFAULT_RATE_LIMIT_WINDOW_SECS;

        let compose_content = format!(
            r#"# Docker Compose stack (also compatible with Kiri / Podman Compose)
# Requires POSTGRES_PASSWORD and REDIS_PASSWORD in .env (auto-generated by `syathir docker`).
services:
  migrator:
    build:
      context: .
      dockerfile: Dockerfile
    container_name: {clean_app}_migrator
    restart: "no"
    entrypoint: ["/usr/local/bin/app", "migrate", "--seed"]
    environment:
      APP_ENV: production
      APP_KEY: ${{APP_KEY:?Set APP_KEY in .env}}
      DATABASE_URL: postgres://${{POSTGRES_USER:-postgres}}:${{POSTGRES_PASSWORD:?Set POSTGRES_PASSWORD in .env}}@postgres:5432/${{POSTGRES_DB:-{clean_app}}}
      RUST_LOG: info
    depends_on:
      postgres:
        condition: service_healthy

  app:
    build:
      context: .
      dockerfile: Dockerfile
    container_name: {clean_app}_web
    restart: unless-stopped
    stop_grace_period: 35s
    ports:
      - "{app_port}:{app_port}"
    environment:
      APP_ENV: production
      APP_PORT: {app_port}
      APP_KEY: ${{APP_KEY:?Set APP_KEY in .env}}
      RATE_LIMIT_MAX: ${{RATE_LIMIT_MAX:-{default_rate_max}}}
      RATE_LIMIT_WINDOW_SECS: ${{RATE_LIMIT_WINDOW_SECS:-{default_rate_window}}}
      STORAGE_DISK: local
      STORAGE_ROOT: /app/storage/uploads
      CORS_ALLOWED_ORIGINS: ${{CORS_ALLOWED_ORIGINS:-http://localhost:{app_port},http://127.0.0.1:{app_port}}}
      DATABASE_URL: postgres://${{POSTGRES_USER:-postgres}}:${{POSTGRES_PASSWORD:?Set POSTGRES_PASSWORD in .env}}@postgres:5432/${{POSTGRES_DB:-{clean_app}}}{replica_env}
      REDIS_URL: redis://:${{REDIS_PASSWORD:?Set REDIS_PASSWORD in .env}}@redis:6379/0{ch_env}{meili_env}{os_env}{es_env}
      RUST_LOG: info
    volumes:
      - uploads:/app/storage/uploads
    depends_on:
      migrator:
        condition: service_completed_successfully
      postgres:
        condition: service_healthy{replica_depends}
      redis:
        condition: service_healthy{ch_depends}{meili_depends}{os_depends}{es_depends}
    healthcheck:
      test: ["CMD-SHELL", "curl -f http://127.0.0.1:{app_port}{health_path} || exit 1"]
      interval: 15s
      timeout: 3s
      retries: 3
      start_period: 10s
{worker_service}
  postgres:
    image: postgres:16-alpine
    container_name: {clean_app}_db
    restart: unless-stopped{primary_cmd}
    ports:
      - "127.0.0.1:5432:5432"
    environment:
      POSTGRES_DB: ${{POSTGRES_DB:-{clean_app}}}
      POSTGRES_USER: ${{POSTGRES_USER:-postgres}}
      POSTGRES_PASSWORD: ${{POSTGRES_PASSWORD:?Set POSTGRES_PASSWORD in .env}}
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U ${{POSTGRES_USER:-postgres}}"]
      interval: 5s
      timeout: 3s
      retries: 5
{replica_service}
  redis:
    image: redis:7-alpine
    container_name: {clean_app}_redis
    restart: unless-stopped
    command: ["redis-server", "--requirepass", "${{REDIS_PASSWORD:?Set REDIS_PASSWORD in .env}}"]
    ports:
      - "127.0.0.1:6379:6379"
    environment:
      REDIS_PASSWORD: ${{REDIS_PASSWORD:?Set REDIS_PASSWORD in .env}}
    volumes:
      - redisdata:/data
    healthcheck:
      test: ["CMD-SHELL", "redis-cli -a \"$$REDIS_PASSWORD\" ping | grep -q PONG"]
      interval: 5s
      timeout: 3s
      retries: 5
{ch_service}{meili_service}{os_service}{es_service}
volumes:
  pgdata:{replica_vol}
  redisdata:
  uploads:{ch_vol}{meili_vol}{os_vol}{es_vol}
"#
        );
        fs::write(&compose_path, compose_content)
            .with_context(|| format!("Failed to write {:?}", compose_path))?;
        if ensure_compose_env_secrets(root, with_clickhouse, with_meilisearch, with_opensearch, with_elasticsearch)? {
            println!("\x1b[1;32m✓ Generated strong random secrets in .env\x1b[0m");
        }
        println!("\x1b[1;32m✓ Created compose.yml (App, Worker, PostgreSQL{}, Redis{}{}{}{})\x1b[0m",
            if with_replica { " Primary + Replica" } else { "" },
            if with_clickhouse { ", ClickHouse" } else { "" },
            if with_meilisearch { ", Meilisearch" } else { "" },
            if with_opensearch { ", OpenSearch" } else { "" },
            if with_elasticsearch { ", Elasticsearch" } else { "" },
        );
    }

    let dockerignore_path = root.join(".dockerignore");
    if !dockerignore_path.exists() || force {
        let dockerignore_content = r#"target/
.git/
.env
node_modules/
dist/
coverage/
*.log
storage/app/public/
"#;
        fs::write(&dockerignore_path, dockerignore_content)?;
        println!("\x1b[1;32m✓ Created .dockerignore\x1b[0m");
    }

    Ok(())
}

pub fn init_systemd(root: &Path, app_name: &str, user: &str) -> Result<()> {
    let validated_app = validate_safe_name(app_name, "app name")?;
    let user = validate_safe_name(user, "systemd user")?;
    let deploy_dir = root.join("deploy").join("systemd");
    fs::create_dir_all(&deploy_dir)?;

    let clean_app = validated_app.replace('-', "_");

    let web_service_path = deploy_dir.join(format!("{clean_app}.service"));
    let web_unit = format!(
        r#"[Unit]
Description=Syathir Web Application ({clean_app})
After=network.target postgresql.service redis.service
Wants=postgresql.service redis.service

[Service]
Type=simple
User={user}
Group={user}
WorkingDirectory=/var/www/{clean_app}
ExecStart=/var/www/{clean_app}/target/release/{clean_app}
Restart=always
RestartSec=5s
TimeoutStopSec=35s
LimitNOFILE=65535
EnvironmentFile=-/var/www/{clean_app}/.env
Environment=APP_ENV=production
Environment=APP_PORT=8000

[Install]
WantedBy=multi-user.target
"#
    );
    fs::write(&web_service_path, web_unit)?;
    println!("\x1b[1;32m✓ Created systemd service: {:?}\x1b[0m", web_service_path);

    if project_supports_queue(root) {
        let worker_service_path = deploy_dir.join(format!("{clean_app}-worker.service"));
        let worker_unit = format!(
            r#"[Unit]
Description=Syathir Queue Worker ({clean_app})
After=network.target postgresql.service redis.service
Wants=postgresql.service redis.service

[Service]
Type=simple
User={user}
Group={user}
WorkingDirectory=/var/www/{clean_app}
ExecStart=/var/www/{clean_app}/target/release/{clean_app} work --concurrency 4 --drain-timeout 30
Restart=always
RestartSec=5s
TimeoutStopSec=35s
LimitNOFILE=65535
EnvironmentFile=-/var/www/{clean_app}/.env
Environment=APP_ENV=production

[Install]
WantedBy=multi-user.target
"#
        );
        fs::write(&worker_service_path, worker_unit)?;
        println!("\x1b[1;32m✓ Created systemd worker service: {:?}\x1b[0m", worker_service_path);
    }

    Ok(())
}

fn project_supports_queue(root: &Path) -> bool {
    let Ok(toml) = fs::read_to_string(root.join("Cargo.toml")) else {
        return true;
    };
    let Some(dep_line) = toml
        .lines()
        .map(str::trim)
        .find(|l| !l.starts_with('#') && (l.starts_with("syathir =") || l.starts_with("syathir=")))
    else {
        return true;
    };
    if !dep_line.contains("default-features = false") && !dep_line.contains("default-features=false") {
        return true;
    }
    dep_line.contains("\"queue\"")
        || dep_line.contains("\"database-queue\"")
        || dep_line.contains("\"redis-queue\"")
        || dep_line.contains("\"api-slim\"")
        || dep_line.contains("\"api-full\"")
        || dep_line.contains("\"fullstack\"")
        || dep_line.contains("\"full\"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_init_docker_generates_all_files() {
        let dir = tempdir().unwrap();
        init_docker(dir.path(), "my_app", false, false, false, false, false, false).unwrap();

        assert!(dir.path().join("Dockerfile").exists());
        assert!(dir.path().join("compose.yml").exists());
        assert!(dir.path().join(".dockerignore").exists());

        let dockerfile = fs::read_to_string(dir.path().join("Dockerfile")).unwrap();
        assert!(dockerfile.contains("lukemathwalker/cargo-chef"));
        assert!(dockerfile.contains("cargo build --release --locked --bin my_app"));
        assert!(dockerfile.contains("STORAGE_ROOT=/app/storage/uploads"));
        assert!(dockerfile.contains("/app/database"));

        let compose = fs::read_to_string(dir.path().join("compose.yml")).unwrap();
        assert!(compose.contains("postgres:16-alpine"));
        assert!(compose.contains("redis:7-alpine"));
        assert!(!compose.contains("kiri.local"));
        assert!(compose.contains("http://localhost:8000"));
        assert!(!compose.contains("postgres:postgres"));
        assert!(compose.contains("POSTGRES_PASSWORD:?"));
        assert!(compose.contains("--requirepass"));
        assert!(compose.contains("migrator:"));
        assert!(compose.contains("\"migrate\", \"--seed\""));
        assert!(compose.contains("RATE_LIMIT_MAX"));
        assert!(dockerfile.contains("/readyz || exit 1"));
        assert!(compose.contains("stop_grace_period: 35s"));
        assert!(compose.contains("uploads:/app/storage/uploads"));

        let env_file = fs::read_to_string(dir.path().join(".env")).unwrap();
        assert!(env_file.contains("POSTGRES_PASSWORD="));
        assert!(env_file.contains("REDIS_PASSWORD="));
    }

    #[test]
    fn test_kiri_container_runtime_parsing_and_compose_args() {
        assert_eq!(parse_container_runtime("kiri"), Some(ContainerRuntime::Kiri));
        assert_eq!(parse_container_runtime("DOCKER"), Some(ContainerRuntime::Docker));
        assert_eq!(parse_container_runtime("podman"), Some(ContainerRuntime::Podman));
        assert_eq!(parse_container_runtime("unknown"), None);

        let args = ContainerRuntime::Kiri.compose_args(Some("compose.yml"), &["up", "-d"]);
        assert_eq!(args, vec!["compose", "-f", "compose.yml", "up", "-d"]);
    }

    #[test]
    fn test_init_systemd_generates_unit_files() {
        let dir = tempdir().unwrap();
        init_systemd(dir.path(), "my_app", "www-data").unwrap();

        let web = dir.path().join("deploy/systemd/my_app.service");
        let worker = dir.path().join("deploy/systemd/my_app-worker.service");
        assert!(web.exists());
        assert!(worker.exists());

        let content = fs::read_to_string(web).unwrap();
        assert!(content.contains("User=www-data"));
        assert!(content.contains("Restart=always"));
    }
}
