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
    let stripped = url
        .trim()
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url.trim());
    let after_auth = stripped
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(stripped);
    let authority = after_auth
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    if authority.is_empty() {
        return None;
    }
    if authority.starts_with('[') {
        if let Some(close) = authority.find(']') {
            let after_bracket = &authority[close + 1..];
            if after_bracket.starts_with(':') && after_bracket.len() > 1 {
                Some(authority.to_string())
            } else {
                Some(format!("{authority}:{default_port}"))
            }
        } else {
            None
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

    // 1. Project manifest
    let cargo_toml = root.join("Cargo.toml");
    if cargo_toml.exists() {
        checks.push(DoctorCheck {
            name: "project".into(),
            status: CheckStatus::Ok,
            detail: format!("Cargo.toml found at {}", root.display()),
        });
    } else {
        checks.push(DoctorCheck {
            name: "project".into(),
            status: CheckStatus::Warn,
            detail: format!("No Cargo.toml found in {}", root.display()),
        });
    }

    // 2. .env & APP_KEY
    let env_path = root.join(".env");
    let dotenv = if env_path.exists() {
        let content = tokio::fs::read_to_string(&env_path)
            .await
            .unwrap_or_default();
        checks.push(DoctorCheck {
            name: "env_file".into(),
            status: CheckStatus::Ok,
            detail: ".env present".into(),
        });
        parse_dotenv_file(&content)
    } else {
        checks.push(DoctorCheck {
            name: "env_file".into(),
            status: CheckStatus::Warn,
            detail: ".env not found (using process environment)".into(),
        });
        HashMap::new()
    };

    let app_key = lookup_env(&dotenv, "APP_KEY");
    checks.push(evaluate_app_key(app_key.as_deref()));

    // 3. Database connectivity
    if let Some(db_url) = lookup_env(&dotenv, "DATABASE_URL") {
        if let Some(role_check) = evaluate_database_role(&db_url) {
            checks.push(role_check);
        }
        let ping =
            tokio::time::timeout(Duration::from_secs(5), syathir_orm::Db::connect(&db_url)).await;
        match ping {
            Ok(Ok(_)) => {
                checks.push(DoctorCheck {
                    name: "database".into(),
                    status: CheckStatus::Ok,
                    detail: "connected successfully".into(),
                });
            }
            Ok(Err(e)) => checks.push(DoctorCheck {
                name: "database".into(),
                status: CheckStatus::Fail,
                detail: format!("connection failed: {e}"),
            }),
            Err(_) => checks.push(DoctorCheck {
                name: "database".into(),
                status: CheckStatus::Fail,
                detail: "connection timed out after 5s".into(),
            }),
        }
    } else {
        checks.push(evaluate_database_url_missing());
    }

    // 3b. Read replica connectivity (if configured)
    if let Some(replica_url) = lookup_env(&dotenv, "DATABASE_REPLICA_URL") {
        let ping = tokio::time::timeout(
            Duration::from_secs(5),
            syathir_orm::Db::connect(&replica_url),
        )
        .await;
        match ping {
            Ok(Ok(_)) => checks.push(DoctorCheck {
                name: "database_replica".into(),
                status: CheckStatus::Ok,
                detail: "connected successfully".into(),
            }),
            Ok(Err(e)) => checks.push(DoctorCheck {
                name: "database_replica".into(),
                status: CheckStatus::Fail,
                detail: format!("replica connection failed: {e}"),
            }),
            Err(_) => checks.push(DoctorCheck {
                name: "database_replica".into(),
                status: CheckStatus::Fail,
                detail: "replica connection timed out after 5s".into(),
            }),
        }
    }

    // 4. Redis connectivity
    if let Some(redis_url) = lookup_env(&dotenv, "REDIS_URL") {
        if let Some(addr) = extract_host_port(&redis_url, 6379) {
            if tcp_reachable(&addr).await {
                checks.push(DoctorCheck {
                    name: "redis".into(),
                    status: CheckStatus::Ok,
                    detail: format!("reachable at {addr}"),
                });
            } else {
                checks.push(DoctorCheck {
                    name: "redis".into(),
                    status: CheckStatus::Fail,
                    detail: format!("unreachable at {addr}"),
                });
            }
        }
    } else {
        checks.push(DoctorCheck {
            name: "redis".into(),
            status: CheckStatus::Ok,
            detail: "not configured (optional)".into(),
        });
    }

    // 5. Search engine
    let search_driver = lookup_env(&dotenv, "SEARCH_DRIVER")
        .unwrap_or_else(|| syathir_core::DEFAULT_SEARCH_DRIVER.to_string());
    match search_driver.to_ascii_lowercase().as_str() {
        "memory" | "database" => checks.push(DoctorCheck {
            name: "search".into(),
            status: CheckStatus::Ok,
            detail: format!("driver '{search_driver}' (embedded)"),
        }),
        "meilisearch" => {
            let host = lookup_env(&dotenv, "MEILISEARCH_HOST")
                .or_else(|| lookup_env(&dotenv, "MEILISEARCH_URL"))
                .unwrap_or_else(|| syathir_core::DEFAULT_MEILISEARCH_HOST.to_string());
            let ok = extract_host_port(&host, 7700).map(|a| async move { tcp_reachable(&a).await });
            let reachable = match ok {
                Some(fut) => fut.await,
                None => false,
            };
            checks.push(DoctorCheck {
                name: "search".into(),
                status: if reachable {
                    CheckStatus::Ok
                } else {
                    CheckStatus::Fail
                },
                detail: format!(
                    "meilisearch ({host}) {}",
                    if reachable {
                        "reachable"
                    } else {
                        "unreachable"
                    }
                ),
            });
        }
        "opensearch" => {
            let host = lookup_env(&dotenv, "OPENSEARCH_URL")
                .or_else(|| lookup_env(&dotenv, "OPENSEARCH_HOST"))
                .unwrap_or_else(|| syathir_core::DEFAULT_OPENSEARCH_URL.to_string());
            let reachable = match extract_host_port(&host, 9200) {
                Some(a) => tcp_reachable(&a).await,
                None => false,
            };
            checks.push(DoctorCheck {
                name: "search".into(),
                status: if reachable {
                    CheckStatus::Ok
                } else {
                    CheckStatus::Fail
                },
                detail: format!(
                    "opensearch ({host}) {}",
                    if reachable {
                        "reachable"
                    } else {
                        "unreachable"
                    }
                ),
            });
        }
        "elasticsearch" => {
            let host = lookup_env(&dotenv, "ELASTICSEARCH_URL")
                .or_else(|| lookup_env(&dotenv, "ELASTICSEARCH_HOST"))
                .unwrap_or_else(|| syathir_core::DEFAULT_ELASTICSEARCH_URL.to_string());
            let reachable = match extract_host_port(&host, 9200) {
                Some(a) => tcp_reachable(&a).await,
                None => false,
            };
            checks.push(DoctorCheck {
                name: "search".into(),
                status: if reachable {
                    CheckStatus::Ok
                } else {
                    CheckStatus::Fail
                },
                detail: format!(
                    "elasticsearch ({host}) {}",
                    if reachable {
                        "reachable"
                    } else {
                        "unreachable"
                    }
                ),
            });
        }
        other => checks.push(DoctorCheck {
            name: "search".into(),
            status: CheckStatus::Fail,
            detail: format!("unsupported SEARCH_DRIVER '{other}'"),
        }),
    }

    // 6. Container runtime (Docker / Podman)
    if std::process::Command::new("docker")
        .arg("info")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        checks.push(DoctorCheck {
            name: "container_runtime".into(),
            status: CheckStatus::Ok,
            detail: "Docker daemon active".into(),
        });
    } else if std::process::Command::new("podman")
        .arg("info")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        checks.push(DoctorCheck {
            name: "container_runtime".into(),
            status: CheckStatus::Ok,
            detail: "Podman runtime active".into(),
        });
    } else {
        checks.push(DoctorCheck {
            name: "container_runtime".into(),
            status: CheckStatus::Warn,
            detail: "No container runtime (Docker/Podman) detected".into(),
        });
    }

    // 7. Git & secret hygiene (.env ignored)
    let has_git = std::process::Command::new("git")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let gitignore_protects_env = tokio::fs::read_to_string(root.join(".gitignore"))
        .await
        .map(|s| s.lines().any(|l| l.trim() == ".env"))
        .unwrap_or(false);
    checks.push(if !has_git {
        DoctorCheck {
            name: "git_hygiene".into(),
            status: CheckStatus::Warn,
            detail: "git not found in PATH".into(),
        }
    } else if !gitignore_protects_env {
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
    });

    // 8. Dependency CVE scan (cargo-audit)
    let has_cargo_audit = std::process::Command::new("cargo-audit")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !has_cargo_audit {
        checks.push(DoctorCheck {
            name: "security_audit".into(),
            status: CheckStatus::Warn,
            detail: "cargo-audit not installed (install via `cargo install cargo-audit`)".into(),
        });
    } else if root.join("Cargo.lock").exists() {
        let out = std::process::Command::new("cargo-audit")
            .args(["audit", "--json", "--file"])
            .arg(root.join("Cargo.lock"))
            .output();
        match out {
            Ok(res) => {
                let vuln_count = serde_json::from_slice::<serde_json::Value>(&res.stdout)
                    .ok()
                    .and_then(|v| {
                        v.pointer("/vulnerabilities/found")
                            .and_then(|x| x.as_bool())
                            .map(|found| {
                                if found {
                                    v.pointer("/vulnerabilities/count")
                                        .and_then(|c| c.as_u64())
                                        .unwrap_or(1)
                                } else {
                                    0
                                }
                            })
                    })
                    .unwrap_or(if res.status.success() { 0 } else { 1 });
                if vuln_count == 0 {
                    checks.push(DoctorCheck {
                        name: "security_audit".into(),
                        status: CheckStatus::Ok,
                        detail: "cargo-audit: 0 known CVE vulnerabilities".into(),
                    });
                } else {
                    checks.push(DoctorCheck {
                        name: "security_audit".into(),
                        status: CheckStatus::Fail,
                        detail: format!("cargo-audit detected {vuln_count} CVE vulnerability(ies) — run `cargo audit`"),
                    });
                }
            }
            Err(e) => checks.push(DoctorCheck {
                name: "security_audit".into(),
                status: CheckStatus::Warn,
                detail: format!("cargo-audit failed to run: {e}"),
            }),
        }
    } else {
        checks.push(DoctorCheck {
            name: "security_audit".into(),
            status: CheckStatus::Ok,
            detail: "cargo-audit available (no Cargo.lock yet)".into(),
        });
    }

    let report = DoctorReport::from_checks(checks);
    if json_output {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("\x1b[1;36msyathir doctor\x1b[0m — environment preflight");
        for c in &report.checks {
            let badge = match c.status {
                CheckStatus::Ok => "\x1b[1;32m[OK]\x1b[0m  ",
                CheckStatus::Warn => "\x1b[1;33m[WARN]\x1b[0m",
                CheckStatus::Fail => "\x1b[1;31m[FAIL]\x1b[0m",
            };
            println!("  {badge} {:<18} {}", c.name, c.detail);
        }
    }
    if !report.ok {
        anyhow::bail!("syathir doctor detected one or more failing checks");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
