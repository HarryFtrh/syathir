//! Zero-downtime single-command VPS deployment (`syathir deploy init | run | rollback`).
//!
//! Workflow:
//! 1. Build release binary locally (`cargo build --release`) unless `--skip-build`
//! 2. Upload binary via `scp` to `<remote_dir>/<binary>.new`
//! 3. Atomically back up previous binary (`<binary>.prev`), swap `<binary>.new` → `<binary>`,
//!    and restart the systemd service
//! 4. Verify `<health_url>` via remote `curl`; automatically roll back to `<binary>.prev` if unhealthy

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

/// Configuration loaded from `deploy.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployConfig {
    pub app_name: String,
    pub host: String,
    pub user: String,
    pub port: u16,
    pub binary_name: String,
    pub remote_dir: String,
    pub service_name: String,
    pub health_url: String,
    pub build_cmd: String,
}

fn validate_safe_identifier(field: &str, value: &str) -> Result<()> {
    if value.is_empty() {
        bail!("deploy.toml: `{field}` must not be empty");
    }
    if value.starts_with('-') || value.starts_with('.') {
        bail!("deploy.toml: `{field}` must not start with `-` or `.`: `{value}`");
    }
    let safe = value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !safe || value.contains("..") {
        bail!("deploy.toml: `{field}` contains unsafe characters: `{value}`");
    }
    Ok(())
}

fn validate_safe_host(field: &str, value: &str) -> Result<()> {
    if value.is_empty() || value.starts_with('-') {
        bail!("deploy.toml: `{field}` is invalid: `{value}`");
    }
    let safe = value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'));
    if !safe || value.contains("..") {
        bail!("deploy.toml: `{field}` contains unsafe characters: `{value}`");
    }
    Ok(())
}

fn validate_safe_dir(field: &str, value: &str) -> Result<()> {
    if value.is_empty() || value.starts_with('-') || !value.starts_with('/') {
        bail!("deploy.toml: `{field}` must be an absolute path not starting with `-`: `{value}`");
    }
    let safe = value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/'));
    if !safe || value.contains("..") {
        bail!("deploy.toml: `{field}` contains unsafe characters: `{value}`");
    }
    Ok(())
}

impl DeployConfig {
    /// Parse a simple key = "value" `deploy.toml` file.
    pub fn parse(content: &str) -> Result<Self> {
        let mut app_name = String::new();
        let mut host = String::new();
        let mut user = "root".to_string();
        let mut port: u16 = 22;
        let mut binary_name = String::new();
        let mut remote_dir = String::new();
        let mut service_name = String::new();
        let mut health_url = "http://127.0.0.1:8000/readyz".to_string();
        let mut build_cmd = "cargo build --release".to_string();

        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
            match key {
                "app_name" => app_name = val,
                "host" => host = val,
                "user" => user = val,
                "port" => {
                    port = val
                        .parse()
                        .with_context(|| format!("Invalid SSH port `{val}` in deploy.toml"))?;
                }
                "binary_name" => binary_name = val,
                "remote_dir" => remote_dir = val,
                "service_name" => service_name = val,
                "health_url" => health_url = val,
                "build_cmd" => build_cmd = val,
                _ => {}
            }
        }

        if binary_name.is_empty() && !app_name.is_empty() {
            binary_name = app_name.clone();
        }
        if service_name.is_empty() && !app_name.is_empty() {
            service_name = app_name.clone();
        }
        if remote_dir.is_empty() && !app_name.is_empty() {
            remote_dir = format!("/opt/{app_name}");
        }

        validate_safe_identifier("app_name", &app_name)?;
        validate_safe_host("host", &host)?;
        validate_safe_identifier("user", &user)?;
        validate_safe_identifier("binary_name", &binary_name)?;
        validate_safe_dir("remote_dir", &remote_dir)?;
        validate_safe_identifier("service_name", &service_name)?;
        if !(health_url.starts_with("http://") || health_url.starts_with("https://")) {
            bail!("deploy.toml: `health_url` must start with http:// or https://");
        }
        if health_url.chars().any(|c| matches!(c, '\'' | '"' | ';' | '&' | '|' | '$' | '`' | '\n' | '\r')) {
            bail!("deploy.toml: `health_url` contains unsafe characters");
        }

        Ok(Self {
            app_name,
            host,
            user,
            port,
            binary_name,
            remote_dir,
            service_name,
            health_url,
            build_cmd,
        })
    }

    pub fn load(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)
            .with_context(|| format!("Failed to read {}. Run `syathir deploy init` first.", path.display()))?;
        Self::parse(&content)
    }

    /// Generate the remote atomic swap + healthcheck + auto-rollback shell script.
    pub fn remote_swap_script(&self) -> String {
        let bin = format!("{}/{}", self.remote_dir.trim_end_matches('/'), self.binary_name);
        format!(
            "set -e; \
             if [ -f '{bin}' ]; then cp '{bin}' '{bin}.prev'; fi; \
             chmod +x '{bin}.new'; \
             mv -f '{bin}.new' '{bin}'; \
             systemctl restart '{svc}'; \
             ok=0; \
             for i in 1 2 3 4 5 6 7 8 9 10; do \
               if curl -fsS --max-time 2 '{health}' >/dev/null 2>&1; then ok=1; break; fi; \
               sleep 1; \
             done; \
             if [ \"$ok\" -ne 1 ]; then \
               echo 'Healthcheck failed — rolling back to previous binary' >&2; \
               if [ -f '{bin}.prev' ]; then mv -f '{bin}.prev' '{bin}'; fi; \
               systemctl restart '{svc}'; \
               exit 1; \
             fi",
            bin = bin,
            svc = self.service_name,
            health = self.health_url
        )
    }

    /// Generate the remote manual rollback shell script.
    pub fn remote_rollback_script(&self) -> String {
        let bin = format!("{}/{}", self.remote_dir.trim_end_matches('/'), self.binary_name);
        format!(
            "set -e; \
             if [ ! -f '{bin}.prev' ]; then echo 'No previous binary ({bin}.prev) found' >&2; exit 1; fi; \
             mv -f '{bin}.prev' '{bin}'; \
             systemctl restart '{svc}'",
            bin = bin,
            svc = self.service_name
        )
    }
}

/// Scaffold a starter `deploy.toml` in `project_root`.
pub fn init_deploy_config(project_root: &Path, app_name: &str, force: bool) -> Result<PathBuf> {
    let dest = project_root.join("deploy.toml");
    if dest.exists() && !force {
        bail!(
            "{} already exists (pass --force to overwrite)",
            dest.display()
        );
    }

    let template = format!(
        r#"# Syathir Zero-Downtime VPS Deployment Configuration
# Usage:
#   syathir deploy run --dry-run
#   syathir deploy run
#   syathir deploy rollback

app_name = "{app_name}"
host = "203.0.113.10"
user = "root"
port = 22
binary_name = "{app_name}"
remote_dir = "/opt/{app_name}"
service_name = "{app_name}"
health_url = "http://127.0.0.1:8000/readyz"
build_cmd = "cargo build --release"
"#
    );
    fs::write(&dest, template)?;
    println!("✓ Created {}", dest.display());
    Ok(dest)
}

/// Execute zero-downtime deployment (or print plan in `--dry-run` mode).
pub fn run_deploy(
    project_root: &Path,
    config_path: &Path,
    skip_build: bool,
    dry_run: bool,
) -> Result<()> {
    let full_cfg_path = if config_path.is_absolute() {
        config_path.to_path_buf()
    } else {
        project_root.join(config_path)
    };
    let cfg = DeployConfig::load(&full_cfg_path)?;
    let local_bin = project_root
        .join("target")
        .join("release")
        .join(&cfg.binary_name);
    let remote_new = format!(
        "{}@{}:{}/{}.new",
        cfg.user,
        cfg.host,
        cfg.remote_dir.trim_end_matches('/'),
        cfg.binary_name
    );
    let swap_script = cfg.remote_swap_script();

    if dry_run {
        println!("[dry-run] Syathir Deploy Plan for `{}`:", cfg.app_name);
        if !skip_build {
            println!("  1. Build : {}", cfg.build_cmd);
        } else {
            println!("  1. Build : (skipped)");
        }
        println!("  2. Upload: scp -P {} {} {}", cfg.port, local_bin.display(), remote_new);
        println!("  3. Swap  : ssh -p {} {}@{} \"{}\"", cfg.port, cfg.user, cfg.host, swap_script);
        return Ok(());
    }

    if !skip_build {
        println!("→ Building release binary (`{}`)...", cfg.build_cmd);
        let status = Command::new("sh")
            .arg("-c")
            .arg(&cfg.build_cmd)
            .current_dir(project_root)
            .status()
            .context("Failed to execute build command")?;
        if !status.success() {
            bail!("Release build failed with exit code {:?}", status.code());
        }
    }

    if !local_bin.exists() {
        bail!("Release binary not found at {}", local_bin.display());
    }

    println!("→ Uploading {} to {}...", local_bin.display(), remote_new);
    let scp_status = Command::new("scp")
        .arg("-P")
        .arg(cfg.port.to_string())
        .arg("--")
        .arg(&local_bin)
        .arg(&remote_new)
        .status()
        .context("Failed to invoke `scp`")?;
    if !scp_status.success() {
        bail!("Upload via scp failed");
    }

    println!("→ Swapping binary, restarting `{}` & verifying {}...", cfg.service_name, cfg.health_url);
    let ssh_status = Command::new("ssh")
        .arg("-p")
        .arg(cfg.port.to_string())
        .arg("--")
        .arg(format!("{}@{}", cfg.user, cfg.host))
        .arg(&swap_script)
        .status()
        .context("Failed to invoke `ssh`")?;
    if !ssh_status.success() {
        bail!("Remote deployment or healthcheck failed (automatic rollback attempted)");
    }

    println!("✓ Deployed `{}` to {} successfully!", cfg.app_name, cfg.host);
    Ok(())
}

/// Roll back remote deployment to `<binary>.prev`.
pub fn run_rollback(project_root: &Path, config_path: &Path, dry_run: bool) -> Result<()> {
    let full_cfg_path = if config_path.is_absolute() {
        config_path.to_path_buf()
    } else {
        project_root.join(config_path)
    };
    let cfg = DeployConfig::load(&full_cfg_path)?;
    let script = cfg.remote_rollback_script();

    if dry_run {
        println!(
            "[dry-run] ssh -p {} {}@{} \"{}\"",
            cfg.port, cfg.user, cfg.host, script
        );
        return Ok(());
    }

    let status = Command::new("ssh")
        .arg("-p")
        .arg(cfg.port.to_string())
        .arg("--")
        .arg(format!("{}@{}", cfg.user, cfg.host))
        .arg(&script)
        .status()
        .context("Failed to invoke `ssh` for rollback")?;
    if !status.success() {
        bail!("Remote rollback failed");
    }
    println!("✓ Rolled back `{}` on {}", cfg.app_name, cfg.host);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deploy_init_and_parse_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = init_deploy_config(dir.path(), "my_erp", false).unwrap();
        let cfg = DeployConfig::load(&cfg_path).unwrap();
        assert_eq!(cfg.app_name, "my_erp");
        assert_eq!(cfg.binary_name, "my_erp");
        assert_eq!(cfg.remote_dir, "/opt/my_erp");
        assert_eq!(cfg.service_name, "my_erp");
        assert_eq!(cfg.port, 22);

        // Dry run succeeds without SSH or built binary
        run_deploy(dir.path(), Path::new("deploy.toml"), true, true).unwrap();
        run_rollback(dir.path(), Path::new("deploy.toml"), true).unwrap();
    }

    #[test]
    fn deploy_config_rejects_shell_injection_characters() {
        let bad = r#"
app_name = "demo"
host = "1.2.3.4; rm -rf /"
user = "root"
"#;
        assert!(DeployConfig::parse(bad).is_err());

        let bad_health = r#"
app_name = "demo"
host = "1.2.3.4"
health_url = "http://127.0.0.1:8000/readyz;whoami"
"#;
        assert!(DeployConfig::parse(bad_health).is_err());
    }
}
