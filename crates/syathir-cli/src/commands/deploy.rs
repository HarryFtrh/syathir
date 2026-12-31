use std::fs;
use std::path::Path;

use anyhow::{bail, Context, Result};

#[derive(Debug, Clone)]
pub(crate) struct DeployInitOptions {
    pub app: String,
    pub host: String,
    pub domain: String,
    pub port: u16,
    pub remote_dir: String,
    pub force: bool,
}

fn validate_safe_ident(label: &str, value: &str) -> Result<()> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.starts_with('-')
        || trimmed.contains("..")
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        bail!("{label} must contain only ASCII alphanumeric characters, '-', '_', or '.' (and must not start with '.'/'-' or contain '..')");
    }
    Ok(())
}

fn validate_safe_host(label: &str, value: &str) -> Result<()> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'))
    {
        bail!("{label} must contain only ASCII alphanumeric characters, '-', '_', '.', or '@' (and must not start with '-')");
    }
    if let Some((user, host)) = trimmed.split_once('@') {
        if user.is_empty() || host.is_empty() || host.contains('@') || host.starts_with('-') {
            bail!("{label} must be a valid host or user@host");
        }
    }
    Ok(())
}

fn validate_safe_path(label: &str, value: &str) -> Result<()> {
    let trimmed = value.trim();
    if !trimmed.starts_with('/')
        || trimmed.trim_end_matches('/').is_empty()
        || trimmed.contains("..")
        || trimmed.chars().any(|c| {
            c.is_whitespace() || matches!(c, '\\' | '\'' | '"' | ';' | '&' | '|' | '$' | '`')
        })
    {
        bail!("{label} must be a non-root absolute path without spaces, backslashes, or shell metacharacters");
    }
    Ok(())
}

fn write_artifact(path: &Path, content: &str, force: bool, executable: bool) -> Result<()> {
    if path.exists() && !force {
        bail!(
            "Refusing to overwrite existing file {} (pass --force to overwrite)",
            path.display()
        );
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create directory {}", parent.display()))?;
    }
    fs::write(path, content).with_context(|| format!("Failed to write {}", path.display()))?;

    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    let _ = executable;

    Ok(())
}

pub(crate) fn deploy_init_cmd(project_root: &Path, opts: &DeployInitOptions) -> Result<()> {
    validate_safe_ident("--app", &opts.app)?;
    validate_safe_host("--host", &opts.host)?;
    validate_safe_ident("--domain", &opts.domain)?;
    validate_safe_path("--remote-dir", &opts.remote_dir)?;
    if opts.port == 0 {
        bail!("--port must be between 1 and 65535");
    }

    let app = opts.app.trim();
    let host = opts.host.trim();
    let domain = opts.domain.trim();
    let port = opts.port;
    let remote_dir = opts.remote_dir.trim().trim_end_matches('/');

    let deploy_dir = project_root.join("deploy");

    let deploy_sh = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail

# Zero-downtime local-build binary deploy for {app}
# Never compiles Rust on the VPS — builds release locally, rsyncs atomically, and drains cleanly.
HOST="${{DEPLOY_HOST:-{host}}}"
APP="{app}"
REMOTE_DIR="{remote_dir}"
BIN_LOCAL="target/release/${{APP}}"

SKIP_BUILD=false
for arg in "$@"; do
  if [ "$arg" = "--skip-build" ]; then
    SKIP_BUILD=true
  fi
done

if [ "$SKIP_BUILD" = "false" ]; then
  echo "-> Building release binary locally..."
  cargo build --release --bin "$APP"
fi

if [ ! -f "$BIN_LOCAL" ]; then
  echo "ERROR: release binary not found at $BIN_LOCAL" >&2
  exit 1
fi

echo "-> Uploading binary to ${{HOST}}:${{REMOTE_DIR}}/bin/${{APP}}.new ..."
ssh -- "$HOST" "mkdir -p '${{REMOTE_DIR}}/bin' '${{REMOTE_DIR}}/storage'"
rsync -az --progress -- "$BIN_LOCAL" "${{HOST}}:${{REMOTE_DIR}}/bin/${{APP}}.new"

echo "-> Swapping binary atomically and restarting ${{APP}}.service (graceful SIGTERM drain)..."
ssh -- "$HOST" "set -e
  chmod 0755 '${{REMOTE_DIR}}/bin/${{APP}}.new'
  mv -f '${{REMOTE_DIR}}/bin/${{APP}}.new' '${{REMOTE_DIR}}/bin/${{APP}}'
  sudo systemctl reload-or-restart '${{APP}}.service'
  sleep 2
  curl -fsS http://127.0.0.1:{port}/health >/dev/null
  echo '-> Health check passed (HTTP 200).'
"
echo "-> Zero-downtime deployment complete!"
"#
    );

    let protect_home_line = if remote_dir.starts_with("/home/") || remote_dir == "/home" {
        ""
    } else {
        "ProtectHome=true\n"
    };

    let systemd_unit = format!(
        r"[Unit]
Description={app} (Syathir Web Service)
After=network-online.target postgresql.service redis-server.service
Wants=network-online.target

[Service]
Type=simple
User=www-data
Group=www-data
WorkingDirectory={remote_dir}
EnvironmentFile={remote_dir}/.env
ExecStart={remote_dir}/bin/{app}
Restart=always
RestartSec=2

# Graceful connection drain (handled by Syathir ConnectionDrainState)
KillSignal=SIGTERM
TimeoutStopSec=30

# Resource & Security Hardening (ideal for 2 GB VPS)
MemoryMax=512M
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
{protect_home_line}ReadWritePaths={remote_dir}/storage

[Install]
WantedBy=multi-user.target
"
    );

    let caddyfile = format!(
        r#"{domain} {{
    encode zstd gzip

    reverse_proxy 127.0.0.1:{port} {{
        # Only forward CF-Connecting-IP if Caddy is configured with Cloudflare trusted_proxies:
        # header_up X-Real-IP {{http.request.header.CF-Connecting-IP}}
        header_up X-Forwarded-Proto {{scheme}}
        health_uri /health
        health_interval 15s
        health_timeout 3s
    }}

    header {{
        Strict-Transport-Security "max-age=31536000; includeSubDomains; preload"
        X-Content-Type-Options "nosniff"
        X-Frame-Options "SAMEORIGIN"
        Referrer-Policy "strict-origin-when-cross-origin"
        -Server
    }}
}}
"#
    );

    let script_path = deploy_dir.join("deploy.sh");
    let service_path = deploy_dir.join(format!("{app}.service"));
    let caddy_path = deploy_dir.join("Caddyfile");

    write_artifact(&script_path, &deploy_sh, opts.force, true)?;
    write_artifact(&service_path, &systemd_unit, opts.force, false)?;
    write_artifact(&caddy_path, &caddyfile, opts.force, false)?;

    println!("Generated zero-downtime deployment artifacts:");
    println!("  - {}", script_path.display());
    println!("  - {}", service_path.display());
    println!("  - {}", caddy_path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deploy_init_generates_script_systemd_and_caddyfile() {
        let dir = tempfile::tempdir().unwrap();
        let opts = DeployInitOptions {
            app: "acme_edge".into(),
            host: "deploy-host".into(),
            domain: "edge.example.com".into(),
            port: 8085,
            remote_dir: "/var/www/acme-edge".into(),
            force: false,
        };

        deploy_init_cmd(dir.path(), &opts).unwrap();

        let sh = fs::read_to_string(dir.path().join("deploy/deploy.sh")).unwrap();
        assert!(sh.contains("cargo build --release --bin \"$APP\""));
        assert!(sh.contains("rsync -az"));
        assert!(sh.contains("127.0.0.1:8085/health"));

        let svc = fs::read_to_string(dir.path().join("deploy/acme_edge.service")).unwrap();
        assert!(svc.contains("KillSignal=SIGTERM"));
        assert!(svc.contains("MemoryMax=512M"));
        assert!(svc.contains("NoNewPrivileges=true"));

        let caddy = fs::read_to_string(dir.path().join("deploy/Caddyfile")).unwrap();
        assert!(caddy.contains("edge.example.com"));
        assert!(caddy.contains("CF-Connecting-IP"));
        assert!(caddy.contains("reverse_proxy 127.0.0.1:8085"));

        // Second call without --force must fail cleanly
        assert!(deploy_init_cmd(dir.path(), &opts).is_err());
    }

    #[test]
    fn deploy_init_rejects_shell_injection_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let bad = DeployInitOptions {
            app: "app;rm -rf /".into(),
            host: "deploy-host".into(),
            domain: "example.com".into(),
            port: 8080,
            remote_dir: "/var/www/app".into(),
            force: false,
        };
        assert!(deploy_init_cmd(dir.path(), &bad).is_err());

        let zero_port = DeployInitOptions {
            app: "acme".into(),
            host: "deploy-host".into(),
            domain: "example.com".into(),
            port: 0,
            remote_dir: "/var/www/app".into(),
            force: false,
        };
        assert!(deploy_init_cmd(dir.path(), &zero_port).is_err());
    }
}
