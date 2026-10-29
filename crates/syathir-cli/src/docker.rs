//! DevOps & Production deployment scaffolding (Docker & systemd).

use anyhow::{Context, Result};
use std::fs;
use std::path::Path;

/// Generate Dockerfile with multi-stage cargo-chef caching, compose.yml, and .dockerignore.
pub fn init_docker(root: &Path, app_name: &str, force: bool) -> Result<()> {
    let clean_app = app_name.replace('-', "_");

    // 1. Dockerfile
    let dockerfile_path = root.join("Dockerfile");
    if dockerfile_path.exists() && !force {
        println!("\x1b[33m! Dockerfile already exists. Use --force to overwrite.\x1b[0m");
    } else {
        let dockerfile_content = format!(
            r#"# syntax=docker/dockerfile:1.4
# Multi-stage ultra-fast Rust build using cargo-chef dependency caching

FROM lukemathwalker/cargo-chef:latest-rust-1.85-alpine AS chef
WORKDIR /app
RUN apk add --no-cache musl-dev gcc make openssl-dev pkgconfig

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
COPY --from=planner /app/recipe.json recipe.json
# Build and cache dependencies layer
RUN cargo chef cook --release --recipe-path recipe.json

# Copy source and compile application binary
COPY . .
RUN cargo build --release --bin {}

# Minimal, secure production runtime
FROM alpine:3.20 AS runtime
WORKDIR /app

RUN apk add --no-cache ca-certificates tzdata curl libgcc \
    && addgroup -g 10001 -S syathir \
    && adduser -u 10001 -S syathir -G syathir

COPY --from=builder /app/target/release/{} /usr/local/bin/app

USER syathir:syathir

ENV APP_ENV=production \
    APP_PORT=8000 \
    RUST_LOG=info

EXPOSE 8000

HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -f http://127.0.0.1:8000/health || exit 1

ENTRYPOINT ["/usr/local/bin/app"]
"#,
            clean_app, clean_app
        );
        fs::write(&dockerfile_path, dockerfile_content)
            .with_context(|| format!("Failed to write {:?}", dockerfile_path))?;
        println!("\x1b[1;32m✓ Created Dockerfile (Multi-stage cargo-chef)\x1b[0m");
    }

    // 2. compose.yml
    let compose_path = root.join("compose.yml");
    if compose_path.exists() && !force {
        println!("\x1b[33m! compose.yml already exists. Use --force to overwrite.\x1b[0m");
    } else {
        let compose_content = format!(
            r#"services:
  app:
    build:
      context: .
      dockerfile: Dockerfile
    container_name: {clean_app}_web
    restart: unless-stopped
    ports:
      - "8000:8000"
    environment:
      APP_ENV: production
      APP_PORT: 8000
      DATABASE_URL: postgres://postgres:postgres@postgres:5432/{clean_app}
      REDIS_URL: redis://redis:6379/0
      RUST_LOG: info
    depends_on:
      postgres:
        condition: service_healthy
      redis:
        condition: service_healthy

  worker:
    build:
      context: .
      dockerfile: Dockerfile
    container_name: {clean_app}_worker
    restart: unless-stopped
    entrypoint: ["/usr/local/bin/app", "work", "--concurrency", "4"]
    environment:
      APP_ENV: production
      DATABASE_URL: postgres://postgres:postgres@postgres:5432/{clean_app}
      REDIS_URL: redis://redis:6379/0
      RUST_LOG: info
    depends_on:
      postgres:
        condition: service_healthy
      redis:
        condition: service_healthy

  postgres:
    image: postgres:16-alpine
    container_name: {clean_app}_db
    restart: unless-stopped
    ports:
      - "5432:5432"
    environment:
      POSTGRES_DB: {clean_app}
      POSTGRES_USER: postgres
      POSTGRES_PASSWORD: postgres
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U postgres"]
      interval: 5s
      timeout: 3s
      retries: 5

  redis:
    image: redis:7-alpine
    container_name: {clean_app}_redis
    restart: unless-stopped
    ports:
      - "6379:6379"
    volumes:
      - redisdata:/data
    healthcheck:
      test: ["CMD", "redis-cli", "ping"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  pgdata:
  redisdata:
"#
        );
        fs::write(&compose_path, compose_content)
            .with_context(|| format!("Failed to write {:?}", compose_path))?;
        println!("\x1b[1;32m✓ Created compose.yml (App, Worker, PostgreSQL, Redis)\x1b[0m");
    }

    // 3. .dockerignore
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

/// Generate production Linux systemd service unit files.
pub fn init_systemd(root: &Path, app_name: &str, user: &str) -> Result<()> {
    let deploy_dir = root.join("deploy").join("systemd");
    fs::create_dir_all(&deploy_dir)?;

    let clean_app = app_name.replace('-', "_");

    // Web service unit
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

    // Queue worker service unit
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
ExecStart=/var/www/{clean_app}/target/release/{clean_app} work --concurrency 4
Restart=always
RestartSec=5s
LimitNOFILE=65535
EnvironmentFile=-/var/www/{clean_app}/.env
Environment=APP_ENV=production

[Install]
WantedBy=multi-user.target
"#
    );
    fs::write(&worker_service_path, worker_unit)?;
    println!("\x1b[1;32m✓ Created systemd worker service: {:?}\x1b[0m", worker_service_path);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_init_docker_generates_all_files() {
        let dir = tempdir().unwrap();
        init_docker(dir.path(), "my_app", false).unwrap();

        assert!(dir.path().join("Dockerfile").exists());
        assert!(dir.path().join("compose.yml").exists());
        assert!(dir.path().join(".dockerignore").exists());

        let dockerfile = fs::read_to_string(dir.path().join("Dockerfile")).unwrap();
        assert!(dockerfile.contains("lukemathwalker/cargo-chef"));
        assert!(dockerfile.contains("my_app"));

        let compose = fs::read_to_string(dir.path().join("compose.yml")).unwrap();
        assert!(compose.contains("postgres:16-alpine"));
        assert!(compose.contains("redis:7-alpine"));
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
