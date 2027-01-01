use anyhow::Result;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorCheck {
    pub name: String,
    pub status: CheckStatus,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub ok: bool,
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    pub fn from_checks(checks: Vec<DoctorCheck>) -> Self {
        let ok = checks.iter().all(|c| c.status != CheckStatus::Fail);
        Self { ok, checks }
    }
}

pub(crate) fn parse_dotenv_file(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cleaned = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        if let Some((k, v)) = cleaned.split_once('=') {
            let key = k.trim().to_string();
            let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
            if !key.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

fn lookup_env(dotenv: &HashMap<String, String>, key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| dotenv.get(key).cloned().filter(|s| !s.trim().is_empty()))
}

pub(crate) fn evaluate_app_key(app_key: Option<&str>) -> DoctorCheck {
    match app_key {
        None => DoctorCheck {
            name: "app_key".into(),
            status: CheckStatus::Warn,
            detail: "APP_KEY not set (ok for local dev, required for production)".into(),
        },
        Some(raw) => {
            let val = raw.trim();
            let lower = val.to_ascii_lowercase();
            let is_placeholder = lower.contains("changeme")
                || lower.contains("example")
                || lower.contains("replace")
                || lower == "secret"
                || lower == "dev";
            let key_bytes = syathir_core::decode_key_material(val);
            if is_placeholder || key_bytes.len() < 32 {
                DoctorCheck {
                    name: "app_key".into(),
                    status: CheckStatus::Fail,
                    detail: "APP_KEY is weak or placeholder (use `syathir env key`, >= 32 bytes)"
                        .into(),
                }
            } else {
                DoctorCheck {
                    name: "app_key".into(),
                    status: CheckStatus::Ok,
                    detail: format!("configured ({} bytes)", key_bytes.len()),
                }
            }
        }
    }
}

fn extract_host_port(url: &str, default_port: u16) -> Option<String> {
    let trimmed = url.trim();
    let stripped = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    let after_auth = stripped.rsplit_once('@').map_or(stripped, |(_, h)| h);
    let authority = after_auth
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    if authority.is_empty() {
        return None;
    }
    if authority.starts_with('[') {
        let close = authority.find(']')?;
        let after_bracket = &authority[close + 1..];
        if after_bracket.starts_with(':') && after_bracket.len() > 1 {
            Some(authority.to_string())
        } else {
            Some(format!("{authority}:{default_port}"))
        }
    } else if authority.contains(':') {
        Some(authority.to_string())
    } else {
        Some(format!("{authority}:{default_port}"))
    }
}

async fn tcp_reachable(addr: &str) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(3), tokio::net::TcpStream::connect(addr)).await,
        Ok(Ok(_))
    )
}

pub(crate) fn evaluate_database_url_missing() -> DoctorCheck {
    DoctorCheck {
        name: "database".into(),
        status: CheckStatus::Warn,
        detail: "DATABASE_URL not set (default database is PostgreSQL)".into(),
    }
}

pub(crate) fn evaluate_database_role(db_url: &str) -> Option<DoctorCheck> {
    let trimmed = db_url.trim();
    let rest = trimmed
        .strip_prefix("postgres://")
        .or_else(|| trimmed.strip_prefix("postgresql://"))?;
    let (authority_and_path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let authority = authority_and_path.split('/').next().unwrap_or("");
    let user_from_authority = authority
        .rsplit_once('@')
        .map(|(userinfo, _)| userinfo.split(':').next().unwrap_or("").trim())
        .filter(|u| !u.is_empty());
    let user_from_query = query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k.eq_ignore_ascii_case("user") {
            let v = v.trim();
            if !v.is_empty() {
                return Some(v);
            }
        }
        None
    });
    let user = user_from_authority.or(user_from_query)?;
    if user.eq_ignore_ascii_case("postgres") {
        Some(DoctorCheck {
            name: "database_role".into(),
            status: CheckStatus::Warn,
            detail: "DATABASE_URL connects as PostgreSQL superuser `postgres` (bypasses FORCE ROW LEVEL SECURITY); use a dedicated NOSUPERUSER NOBYPASSRLS role such as `syathir_app`".into(),
        })
    } else {
        None
    }
}

pub async fn run_doctor(root: &Path, json_output: bool) -> Result<()> {
    let mut checks = Vec::new();

    checks.push(check_project_manifest(root));
    checks.push(check_cli_version(root));

    let (env_check, dotenv) = load_env_file(root).await;
    checks.push(env_check);

    let app_key = lookup_env(&dotenv, "APP_KEY");
    checks.push(evaluate_app_key(app_key.as_deref()));

    checks.extend(check_databases(&dotenv).await);

    if let Some(redis_check) = check_redis(&dotenv).await {
        checks.push(redis_check);
    }

    checks.push(check_search(&dotenv).await);
    checks.push(check_container_runtime());
    checks.push(check_git_hygiene(root).await);
    checks.push(check_security_audit(root));

    let report = DoctorReport::from_checks(checks);
    print_doctor_report(&report, json_output)?;

    if !report.ok {
        anyhow::bail!("syathir doctor detected one or more failing checks");
    }
    Ok(())
}

fn check_project_manifest(root: &Path) -> DoctorCheck {
    if root.join("Cargo.toml").exists() {
        DoctorCheck {
            name: "project".into(),
            status: CheckStatus::Ok,
            detail: format!("Cargo.toml found at {}", root.display()),
        }
    } else {
        DoctorCheck {
            name: "project".into(),
            status: CheckStatus::Warn,
            detail: format!("No Cargo.toml found in {}", root.display()),
        }
    }
}

fn find_workspace_file(start: &Path, filename: &str) -> Option<std::path::PathBuf> {
    let mut cur = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    for _ in 0..5 {
        let candidate = cur.join(filename);
        if candidate.is_file() {
            return Some(candidate);
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

fn parse_syathir_version_from_lock(content: &str) -> Option<String> {
    let mut in_pkg = false;
    let mut is_syathir = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed == "[[package]]" {
            in_pkg = true;
            is_syathir = false;
            continue;
        }
        if !in_pkg {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("name =") {
            let name = rest.trim().trim_matches('"');
            is_syathir = name == "syathir" || name == "syathir-core";
        } else if is_syathir {
            if let Some(rest) = trimmed.strip_prefix("version =") {
                let ver = rest.trim().trim_matches('"').trim();
                if !ver.is_empty() {
                    return Some(ver.to_string());
                }
            }
        }
    }
    None
}

fn extract_toml_inline_str(table: &str, key: &str) -> Option<String> {
    let mut search_from = 0;
    while let Some(rel) = table[search_from..].find(key) {
        let idx = search_from + rel;
        let prev_ok = idx == 0
            || !table.as_bytes()[idx - 1].is_ascii_alphanumeric()
                && table.as_bytes()[idx - 1] != b'_';
        let after = &table[idx + key.len()..];
        let next_ok = after
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'=');
        if prev_ok && next_ok {
            let trimmed = after.trim_start();
            if let Some(after_eq) = trimmed.strip_prefix('=') {
                let after_eq = after_eq.trim_start();
                if let Some(stripped) = after_eq.strip_prefix('"') {
                    if let Some(end) = stripped.find('"') {
                        return Some(stripped[..end].to_string());
                    }
                }
            }
        }
        search_from = idx + key.len();
    }
    None
}

fn parse_syathir_version_from_cargo_toml(content: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once('=') else {
            continue;
        };
        if lhs.trim() != "syathir" {
            continue;
        }
        let rest = rhs.trim();
        if let Some(stripped) = rest.strip_prefix('"') {
            if let Some(end) = stripped.find('"') {
                let ver = stripped[..end]
                    .trim()
                    .trim_start_matches(['^', '~', '=', '>', '<', ' ']);
                if !ver.is_empty() {
                    return Some(ver.to_string());
                }
            }
        } else if let Some(ver) = extract_toml_inline_str(rest, "version") {
            let clean = ver
                .trim()
                .trim_start_matches(['^', '~', '=', '>', '<', ' ']);
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        } else if let Some(tag) = extract_toml_inline_str(rest, "tag") {
            let clean = tag.trim().trim_start_matches(['v', 'V']);
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

pub(crate) fn detect_project_framework_version(root: &Path) -> Option<String> {
    if let Some(lock_path) = find_workspace_file(root, "Cargo.lock") {
        if let Ok(content) = std::fs::read_to_string(&lock_path) {
            if let Some(ver) = parse_syathir_version_from_lock(&content) {
                return Some(ver);
            }
        }
    }
    let cargo_toml = root.join("Cargo.toml");
    if let Ok(content) = std::fs::read_to_string(&cargo_toml) {
        if let Some(ver) = parse_syathir_version_from_cargo_toml(&content) {
            return Some(ver);
        }
    }
    None
}

fn update_cli_hint() -> &'static str {
    "cargo install --git https://github.com/HarryFtrh/syathir syathir-cli --force"
}

pub(crate) fn evaluate_cli_version(
    cli_version: &str,
    project_version: Option<&str>,
    hint: &str,
) -> DoctorCheck {
    match project_version {
        Some(proj) if proj == cli_version => DoctorCheck {
            name: "cli_version".into(),
            status: CheckStatus::Ok,
            detail: format!("syathir-cli v{cli_version} matches project framework v{proj}"),
        },
        Some(proj) => DoctorCheck {
            name: "cli_version".into(),
            status: CheckStatus::Warn,
            detail: format!(
                "syathir-cli v{cli_version} differs from project framework v{proj} — update with `{hint}`"
            ),
        },
        None => DoctorCheck {
            name: "cli_version".into(),
            status: CheckStatus::Ok,
            detail: format!("syathir-cli v{cli_version}"),
        },
    }
}

pub(crate) fn check_cli_version(root: &Path) -> DoctorCheck {
    let cli_version = env!("CARGO_PKG_VERSION");
    let project_version = detect_project_framework_version(root);
    evaluate_cli_version(cli_version, project_version.as_deref(), update_cli_hint())
}

pub(crate) fn warn_if_cli_version_mismatched(root: &Path) {
    let cli_version = env!("CARGO_PKG_VERSION");
    let Some(project_version) = detect_project_framework_version(root) else {
        return;
    };
    if project_version != cli_version {
        let hint = update_cli_hint();
        eprintln!(
            "\x1b[1;33m⚠ Syathir CLI (v{cli_version}) does not match project framework (v{project_version}).\x1b[0m\n  Update CLI: {hint}"
        );
    }
}

async fn load_env_file(root: &Path) -> (DoctorCheck, HashMap<String, String>) {
    let env_path = root.join(".env");
    if !env_path.exists() {
        return (
            DoctorCheck {
                name: "env_file".into(),
                status: CheckStatus::Warn,
                detail: ".env not found (using process environment)".into(),
            },
            HashMap::new(),
        );
    }
    let content = tokio::fs::read_to_string(&env_path)
        .await
        .unwrap_or_default();
    let check = DoctorCheck {
        name: "env_file".into(),
        status: CheckStatus::Ok,
        detail: ".env present".into(),
    };
    (check, parse_dotenv_file(&content))
}

async fn ping_database(name: &str, url: &str, err_prefix: &str) -> DoctorCheck {
    let ping = tokio::time::timeout(Duration::from_secs(5), syathir_orm::Db::connect(url)).await;
    match ping {
        Ok(Ok(_)) => DoctorCheck {
            name: name.into(),
            status: CheckStatus::Ok,
            detail: "connected successfully".into(),
        },
        Ok(Err(e)) => DoctorCheck {
            name: name.into(),
            status: CheckStatus::Fail,
            detail: format!("{err_prefix}connection failed: {e}"),
        },
        Err(_) => DoctorCheck {
            name: name.into(),
            status: CheckStatus::Fail,
            detail: format!("{err_prefix}connection timed out after 5s"),
        },
    }
}

async fn check_databases(dotenv: &HashMap<String, String>) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();
    if let Some(db_url) = lookup_env(dotenv, "DATABASE_URL") {
        if let Some(role_check) = evaluate_database_role(&db_url) {
            checks.push(role_check);
        }
        checks.push(ping_database("database", &db_url, "").await);
    } else {
        checks.push(evaluate_database_url_missing());
    }

    if let Some(replica_url) = lookup_env(dotenv, "DATABASE_REPLICA_URL") {
        checks.push(ping_database("database_replica", &replica_url, "replica ").await);
    }
    checks
}

async fn check_redis(dotenv: &HashMap<String, String>) -> Option<DoctorCheck> {
    let Some(redis_url) = lookup_env(dotenv, "REDIS_URL") else {
        return Some(DoctorCheck {
            name: "redis".into(),
            status: CheckStatus::Ok,
            detail: "not configured (optional)".into(),
        });
    };
    let addr = extract_host_port(&redis_url, 6379)?;
    let (status, detail) = if tcp_reachable(&addr).await {
        (CheckStatus::Ok, format!("reachable at {addr}"))
    } else {
        (CheckStatus::Fail, format!("unreachable at {addr}"))
    };
    Some(DoctorCheck {
        name: "redis".into(),
        status,
        detail,
    })
}

async fn check_search_endpoint(engine: &str, host: &str, default_port: u16) -> DoctorCheck {
    let reachable = match extract_host_port(host, default_port) {
        Some(addr) => tcp_reachable(&addr).await,
        None => false,
    };
    let safe_host = syathir_core::proxy::redact_url_credentials(host);
    DoctorCheck {
        name: "search".into(),
        status: if reachable {
            CheckStatus::Ok
        } else {
            CheckStatus::Fail
        },
        detail: format!(
            "{engine} ({safe_host}) {}",
            if reachable {
                "reachable"
            } else {
                "unreachable"
            }
        ),
    }
}

async fn check_search(dotenv: &HashMap<String, String>) -> DoctorCheck {
    let search_driver = lookup_env(dotenv, "SEARCH_DRIVER")
        .unwrap_or_else(|| syathir_core::DEFAULT_SEARCH_DRIVER.to_string());
    match search_driver.to_ascii_lowercase().as_str() {
        "memory" | "database" => DoctorCheck {
            name: "search".into(),
            status: CheckStatus::Ok,
            detail: format!("driver '{search_driver}' (embedded)"),
        },
        "meilisearch" => {
            let host = lookup_env(dotenv, "MEILISEARCH_HOST")
                .or_else(|| lookup_env(dotenv, "MEILISEARCH_URL"))
                .unwrap_or_else(|| syathir_core::DEFAULT_MEILISEARCH_HOST.to_string());
            check_search_endpoint("meilisearch", &host, 7700).await
        }
        "opensearch" => {
            let host = lookup_env(dotenv, "OPENSEARCH_URL")
                .or_else(|| lookup_env(dotenv, "OPENSEARCH_HOST"))
                .unwrap_or_else(|| syathir_core::DEFAULT_OPENSEARCH_URL.to_string());
            check_search_endpoint("opensearch", &host, 9200).await
        }
        "elasticsearch" => {
            let host = lookup_env(dotenv, "ELASTICSEARCH_URL")
                .or_else(|| lookup_env(dotenv, "ELASTICSEARCH_HOST"))
                .unwrap_or_else(|| syathir_core::DEFAULT_ELASTICSEARCH_URL.to_string());
            check_search_endpoint("elasticsearch", &host, 9200).await
        }
        other => DoctorCheck {
            name: "search".into(),
            status: CheckStatus::Fail,
            detail: format!("unsupported SEARCH_DRIVER '{other}'"),
        },
    }
}

fn command_succeeds(program: &str, args: &[&str]) -> bool {
    std::process::Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub(crate) fn evaluate_container_runtime(
    kiri_active: bool,
    kiri_cli_installed: bool,
    docker_active: bool,
    podman_active: bool,
) -> DoctorCheck {
    if kiri_active {
        DoctorCheck {
            name: "container_runtime".into(),
            status: CheckStatus::Ok,
            detail: "Kiri runtime active (via `docker --context kiri`)".into(),
        }
    } else if docker_active {
        DoctorCheck {
            name: "container_runtime".into(),
            status: CheckStatus::Ok,
            detail: "Docker daemon active".into(),
        }
    } else if podman_active {
        DoctorCheck {
            name: "container_runtime".into(),
            status: CheckStatus::Ok,
            detail: "Podman runtime active".into(),
        }
    } else if kiri_cli_installed {
        DoctorCheck {
            name: "container_runtime".into(),
            status: CheckStatus::Warn,
            detail: "Kiri CLI detected, but engine is not running (run `kiri engine start` or open Kiri)".into(),
        }
    } else {
        DoctorCheck {
            name: "container_runtime".into(),
            status: CheckStatus::Warn,
            detail: "No container runtime (Kiri/Docker/Podman) detected".into(),
        }
    }
}

fn check_container_runtime() -> DoctorCheck {
    let kiri_active = command_succeeds("kiri", &["engine", "status"])
        || command_succeeds("docker", &["--context", "kiri", "info"])
        || command_succeeds("kiri", &["info"]);
    let kiri_cli = kiri_active || command_succeeds("kiri", &["--version"]);
    let docker_active = !kiri_active && command_succeeds("docker", &["info"]);
    let podman_active = !kiri_active && !docker_active && command_succeeds("podman", &["info"]);
    evaluate_container_runtime(kiri_active, kiri_cli, docker_active, podman_active)
}

async fn check_git_hygiene(root: &Path) -> DoctorCheck {
    if !command_succeeds("git", &["--version"]) {
        return DoctorCheck {
            name: "git_hygiene".into(),
            status: CheckStatus::Warn,
            detail: "git not found in PATH".into(),
        };
    }
    let gitignore_protects_env = tokio::fs::read_to_string(root.join(".gitignore"))
        .await
        .is_ok_and(|s| s.lines().any(|l| l.trim() == ".env"));
    if !gitignore_protects_env {
        DoctorCheck {
            name: "git_hygiene".into(),
            status: CheckStatus::Fail,
            detail: ".env is not listed in .gitignore — secrets could leak to Git!".into(),
        }
    } else {
        DoctorCheck {
            name: "git_hygiene".into(),
            status: CheckStatus::Ok,
            detail: "git available & .env protected in .gitignore".into(),
        }
    }
}

fn parse_cargo_audit_vulns(stdout: &[u8], success: bool) -> u64 {
    serde_json::from_slice::<serde_json::Value>(stdout)
        .ok()
        .and_then(|v| {
            let found = v.pointer("/vulnerabilities/found")?.as_bool()?;
            if found {
                Some(
                    v.pointer("/vulnerabilities/count")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(1),
                )
            } else {
                Some(0)
            }
        })
        .unwrap_or_else(|| u64::from(!success))
}

fn check_security_audit(root: &Path) -> DoctorCheck {
    if !command_succeeds("cargo-audit", &["--version"]) {
        return DoctorCheck {
            name: "security_audit".into(),
            status: CheckStatus::Warn,
            detail: "cargo-audit not installed (install via `cargo install cargo-audit`)".into(),
        };
    }

    let lockfile = root.join("Cargo.lock");
    if !lockfile.exists() {
        return DoctorCheck {
            name: "security_audit".into(),
            status: CheckStatus::Ok,
            detail: "cargo-audit available (no Cargo.lock yet)".into(),
        };
    }

    let out = std::process::Command::new("cargo-audit")
        .args(["audit", "--json", "--file"])
        .arg(&lockfile)
        .output();
    match out {
        Ok(res) => {
            let vuln_count = parse_cargo_audit_vulns(&res.stdout, res.status.success());
            if vuln_count == 0 {
                DoctorCheck {
                    name: "security_audit".into(),
                    status: CheckStatus::Ok,
                    detail: "cargo-audit: 0 known CVE vulnerabilities".into(),
                }
            } else {
                DoctorCheck {
                    name: "security_audit".into(),
                    status: CheckStatus::Fail,
                    detail: format!(
                        "cargo-audit detected {vuln_count} CVE vulnerability(ies) — run `cargo audit`"
                    ),
                }
            }
        }
        Err(e) => DoctorCheck {
            name: "security_audit".into(),
            status: CheckStatus::Warn,
            detail: format!("cargo-audit failed to run: {e}"),
        },
    }
}

fn print_doctor_report(report: &DoctorReport, json_output: bool) -> Result<()> {
    if json_output {
        println!("{}", serde_json::to_string_pretty(report)?);
        return Ok(());
    }

    println!("\x1b[1;36msyathir doctor\x1b[0m — environment preflight");
    for c in &report.checks {
        let badge = match c.status {
            CheckStatus::Ok => "\x1b[1;32m[OK]\x1b[0m  ",
            CheckStatus::Warn => "\x1b[1;33m[WARN]\x1b[0m",
            CheckStatus::Fail => "\x1b[1;31m[FAIL]\x1b[0m",
        };
        println!("  {badge} {:<18} {}", c.name, c.detail);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_evaluate_container_runtime_detects_kiri_docker_podman() {
        let kiri_ok = evaluate_container_runtime(true, true, false, false);
        assert_eq!(kiri_ok.status, CheckStatus::Ok);
        assert!(kiri_ok.detail.contains("Kiri"));

        let kiri_stopped = evaluate_container_runtime(false, true, false, false);
        assert_eq!(kiri_stopped.status, CheckStatus::Warn);
        assert!(kiri_stopped.detail.contains("kiri engine start"));

        let docker_ok = evaluate_container_runtime(false, false, true, false);
        assert_eq!(docker_ok.status, CheckStatus::Ok);

        let podman_ok = evaluate_container_runtime(false, false, false, true);
        assert_eq!(podman_ok.status, CheckStatus::Ok);

        let none = evaluate_container_runtime(false, false, false, false);
        assert_eq!(none.status, CheckStatus::Warn);
        assert!(none.detail.contains("Kiri/Docker/Podman"));
    }

    #[test]
    fn test_cli_version_detection_and_mismatch_warning() {
        let lock = r#"
[[package]]
name = "serde"
version = "1.0.230"

[[package]]
name = "syathir"
version = "3.2.0"
"#;
        assert_eq!(
            parse_syathir_version_from_lock(lock).as_deref(),
            Some("3.2.0")
        );

        let toml = r#"
[dependencies]
syathir = { version = ">=3.2.0", features = ["orm"] }
"#;
        assert_eq!(
            parse_syathir_version_from_cargo_toml(toml).as_deref(),
            Some("3.2.0")
        );

        let git_tag_toml = r#"
[dependencies]
syathir = { git = "https://github.com/HarryFtrh/syathir.git", tag = "v3.2.0", features = ["inertia"] }
"#;
        assert_eq!(
            parse_syathir_version_from_cargo_toml(git_tag_toml).as_deref(),
            Some("3.2.0")
        );

        let ok = evaluate_cli_version("3.2.0", Some("3.2.0"), "cargo install syathir-cli --force");
        assert_eq!(ok.status, CheckStatus::Ok);

        let warn =
            evaluate_cli_version("3.0.1", Some("3.2.0"), "cargo install syathir-cli --force");
        assert_eq!(warn.status, CheckStatus::Warn);
        assert!(warn.detail.contains("v3.0.1"));
        assert!(warn.detail.contains("v3.2.0"));
        assert!(warn.detail.contains("cargo install syathir-cli --force"));
    }

    #[test]
    fn test_dotenv_parsing_and_app_key_evaluation() {
        let parsed = parse_dotenv_file(
            "# comment\nAPP_KEY=\"0123456789abcdef0123456789abcdef\"\nexport SEARCH_DRIVER=opensearch\n",
        );
        assert_eq!(
            parsed.get("APP_KEY").map(String::as_str),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            parsed.get("SEARCH_DRIVER").map(String::as_str),
            Some("opensearch")
        );

        assert_eq!(evaluate_app_key(None).status, CheckStatus::Warn);
        assert_eq!(
            evaluate_app_key(Some("changeme-123456789012345678901234567890")).status,
            CheckStatus::Fail
        );
        assert_eq!(evaluate_app_key(Some("short")).status, CheckStatus::Fail);
        assert_eq!(
            evaluate_app_key(Some("a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4")).status,
            CheckStatus::Ok
        );
    }

    #[test]
    fn test_extract_host_port_and_report_json() {
        assert_eq!(
            extract_host_port("redis://:secret@127.0.0.1:6379/0", 6379).as_deref(),
            Some("127.0.0.1:6379")
        );
        assert_eq!(
            extract_host_port("http://opensearch:9200", 9200).as_deref(),
            Some("opensearch:9200")
        );
        let rep = DoctorReport::from_checks(vec![
            DoctorCheck {
                name: "a".into(),
                status: CheckStatus::Ok,
                detail: "good".into(),
            },
            DoctorCheck {
                name: "b".into(),
                status: CheckStatus::Warn,
                detail: "heads up".into(),
            },
        ]);
        assert!(rep.ok);
        let j = serde_json::to_string(&rep).unwrap();
        assert!(j.contains("\"ok\":true"));
    }

    #[test]
    fn test_default_database_message_references_postgres() {
        let check = evaluate_database_url_missing();
        assert_eq!(check.name, "database");
        assert_eq!(check.status, CheckStatus::Warn);
        assert!(check.detail.contains("PostgreSQL"));
        assert!(!check.detail.to_ascii_lowercase().contains("sqlite"));
    }

    #[test]
    fn test_database_role_warns_on_postgres_superuser() {
        let warn = evaluate_database_role("postgres://postgres:secret@localhost:5432/app")
            .expect("superuser postgres should trigger a warning");
        assert_eq!(warn.name, "database_role");
        assert_eq!(warn.status, CheckStatus::Warn);
        assert!(warn.detail.contains("NOSUPERUSER"));

        let warn_query = evaluate_database_role("postgresql://localhost:5432/app?user=postgres")
            .expect("query user=postgres should trigger a warning");
        assert_eq!(warn_query.status, CheckStatus::Warn);

        assert!(
            evaluate_database_role("postgres://syathir_app:secret@localhost:5432/app").is_none()
        );
        assert!(evaluate_database_role("sqlite://./app.db").is_none());
    }
}
