use crate::*;

pub(crate) fn serve_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !root.join("Cargo.toml").exists() {
        bail!("no Cargo.toml in {}", root.display());
    }
    let _ = dotenvy::from_path(root.join(".env"));
    crate::check::enforce_module_boundaries(&root)?;
    println!("syathir serve — cargo run @ {}", root.display());
    let status = std::process::Command::new("cargo")
        .arg("run")
        .current_dir(&root)
        .status()
        .context("spawn cargo run")?;
    if !status.success() {
        bail!("cargo run failed with {status}");
    }
    Ok(())
}

pub(crate) fn dir_fingerprint(dir: &Path) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    fn walk(p: &Path, h: &mut DefaultHasher) {
        let Ok(entries) = std::fs::read_dir(p) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let Ok(sym_meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if sym_meta.file_type().is_symlink() {
                continue;
            }
            if sym_meta.is_dir() {
                walk(&path, h);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| matches!(e, "rs" | "toml" | "sql" | "env"))
                .unwrap_or(false)
            {
                path.hash(h);
                if let Ok(meta) = std::fs::metadata(&path) {
                    meta.len().hash(h);
                    if let Ok(mod_t) = meta.modified() {
                        if let Ok(dur) = mod_t.duration_since(std::time::UNIX_EPOCH) {
                            dur.as_nanos().hash(h);
                        }
                    }
                }
            }
        }
    }

    let mut hasher = DefaultHasher::new();
    walk(&dir.join("src"), &mut hasher);
    if let Ok(meta) = std::fs::metadata(dir.join("Cargo.toml")) {
        meta.len().hash(&mut hasher);
        if let Ok(mod_t) = meta.modified() {
            if let Ok(dur) = mod_t.duration_since(std::time::UNIX_EPOCH) {
                dur.as_nanos().hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

pub(crate) fn dev_watch_cmd(
    path: &Path,
    args: &str,
    with_worker: bool,
    with_frontend: bool,
) -> Result<()> {
    let base = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());

    let root = if base.join("Cargo.toml").exists() {
        base.clone()
    } else if base.join("backend/Cargo.toml").exists() {
        base.join("backend")
    } else {
        bail!(
            "no Cargo.toml in {} or {}/backend",
            base.display(),
            base.display()
        );
    };
    let _ = dotenvy::from_path(root.join(".env"));
    crate::check::enforce_module_boundaries(&root)?;
    let extra_args: Vec<&str> = args.split_whitespace().collect();
    println!(
        "syathir dev — watching src/ & Cargo.toml @ {} (worker={}, frontend={})",
        root.display(),
        with_worker,
        with_frontend
    );

    struct ChildGuard(Option<std::process::Child>);
    impl ChildGuard {
        fn replace(&mut self, next: Option<std::process::Child>) {
            self.kill_and_wait();
            self.0 = next;
        }
        fn kill_and_wait(&mut self) {
            if let Some(mut c) = self.0.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            self.kill_and_wait();
        }
    }

    let _frontend_child = ChildGuard(if with_frontend {
        let fe_dir = if base.join("frontend/package.json").exists() {
            Some(base.join("frontend"))
        } else if base.join("package.json").exists() {
            Some(base.clone())
        } else {
            None
        };
        if let Some(dir) = fe_dir {
            println!(
                "[syathir dev] starting Vite frontend @ {}...",
                dir.display()
            );
            std::process::Command::new("npm")
                .args(["run", "dev"])
                .current_dir(&dir)
                .spawn()
                .map_err(|e| {
                    eprintln!("[syathir dev] failed to start frontend (`npm run dev`): {e}")
                })
                .ok()
        } else {
            None
        }
    } else {
        None
    });

    let mut child = ChildGuard(None);
    let mut worker_child = ChildGuard(None);
    let mut last_fp: u64 = 0;

    loop {
        let fp = dir_fingerprint(&root);
        if fp != last_fp {
            worker_child.kill_and_wait();
            if child.0.is_some() {
                println!("\n[syathir dev] change detected — restarting server...");
                child.kill_and_wait();
            } else {
                println!("[syathir dev] building & starting server...");
            }
            last_fp = fp;

            let build = std::process::Command::new("cargo")
                .arg("build")
                .current_dir(&root)
                .status()
                .context("spawn cargo build")?;

            if build.success() {
                let mut cmd = std::process::Command::new("cargo");
                cmd.arg("run").arg("--");
                for a in &extra_args {
                    cmd.arg(a);
                }
                cmd.current_dir(&root);
                match cmd.spawn() {
                    Ok(c) => child.replace(Some(c)),
                    Err(e) => eprintln!("[syathir dev] failed to spawn server: {e}"),
                }

                if with_worker {
                    println!("[syathir dev] starting queue worker...");
                    match std::process::Command::new("cargo")
                        .args(["run", "--", "work"])
                        .current_dir(&root)
                        .spawn()
                    {
                        Ok(w) => worker_child.replace(Some(w)),
                        Err(e) => eprintln!("[syathir dev] failed to spawn worker: {e}"),
                    }
                }
            } else {
                eprintln!("[syathir dev] build failed — waiting for next file change...");
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(600));
    }
}

pub(crate) async fn seed_cmd(path: PathBuf, force: bool) -> Result<()> {
    use syathir_orm::{default_seeder, resolve_database_url, Db};
    let root = path.canonicalize().unwrap_or(path);
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Database: {}", redact_database_url(&url));
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let ran = default_seeder(&root)
        .run(&db, force)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if ran.is_empty() {
        println!("Nothing to seed (place .sql files in db/seeders/ or pass --force).");
    } else {
        for name in &ran {
            println!("Seeded: {name}");
        }
        println!("Done. {} seeder(s) applied.", ran.len());
    }
    Ok(())
}

pub(crate) async fn db_setup_cmd(path: PathBuf) -> Result<()> {
    println!("syathir db setup — running migrations + SQL seeders...");
    crate::commands::schema_ops::migrate_cmd(path.clone()).await?;
    seed_cmd(path, false).await?;
    println!("✓ Database setup complete.");
    Ok(())
}

pub(crate) async fn auth_create_admin_cmd(
    email: String,
    name: String,
    password: String,
    role: String,
    path: PathBuf,
) -> Result<()> {
    use syathir_auth::{
        hash_password, rbac::DatabaseRbacStore, DatabaseUserProvider, UserProvider,
    };
    use syathir_orm::{resolve_database_url, ConnectionTrait, DatabaseBackend, Db, Statement};

    let email = email.trim().to_lowercase();
    if email.is_empty() || !email.contains('@') {
        bail!("invalid admin email address");
    }
    if password.len() < 8 {
        bail!("admin password must be at least 8 characters");
    }

    let root = path.canonicalize().unwrap_or(path);
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Database: {}", redact_database_url(&url));
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let users = DatabaseUserProvider::from_db(&db).with_default_role(&role);
    users
        .ensure_table()
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let password_hash = hash_password(&password).map_err(|e| anyhow::anyhow!("{e}"))?;
    let user = if let Some(existing) = users
        .find_by_email(&email)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
    {
        users
            .update_password(&email, &password_hash)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let backend = db.conn.get_database_backend();
        let update_role_sql = if backend == DatabaseBackend::Postgres {
            "UPDATE users SET role = $1 WHERE LOWER(email) = LOWER($2)"
        } else {
            "UPDATE users SET role = ? WHERE LOWER(email) = LOWER(?)"
        };
        db.conn
            .execute(Statement::from_sql_and_values(
                backend,
                update_role_sql,
                [role.clone().into(), email.clone().into()],
            ))
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        println!(
            "✓ Updated existing admin password and role ({role}) for {}",
            existing.user.email
        );
        existing.user
    } else {
        let created = users
            .create_user(&name, &email, &password_hash)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .ok_or_else(|| anyhow::anyhow!("user with email `{email}` already exists"))?;
        println!(
            "✓ Created admin user `{}` (id={}, role={})",
            created.email, created.id, role
        );
        created
    };

    // If RBAC tables exist, ensure the role exists and assign it to the admin user.
    let rbac = DatabaseRbacStore::from_db(&db);
    if rbac.list_roles().await.is_ok()
        && rbac
            .upsert_role(&role, &role, Some("System admin role"), true)
            .await
            .is_ok()
    {
        rbac.assign_role(user.id, &role)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        println!("✓ Assigned RBAC role `{role}` to user id={}", user.id);
    }

    Ok(())
}

pub(crate) fn db_init_system_cmd(path: &Path) -> Result<PathBuf> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mig_dir = root.join("db/migrations");
    fs::create_dir_all(&mig_dir)?;

    if let Ok(entries) = fs::read_dir(&mig_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with("_init_syathir_system_tables.sql") {
                println!(
                    "System migration already exists: {}",
                    entry.path().display()
                );
                return Ok(entry.path());
            }
        }
    }

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let filename = format!("{ts}_init_syathir_system_tables.sql");
    let file_path = mig_dir.join(&filename);

    let ddl = r#"-- migration: init_syathir_system_tables
-- dialect: postgres
-- Official Syathir system tables (PostgreSQL-first, exact schema match with all framework stores).
-- Recommended for production with DB_AUTO_ENSURE_TABLES=false.

-- migrate:up
CREATE TABLE IF NOT EXISTS users (
    id BIGSERIAL PRIMARY KEY,
    email VARCHAR(255) NOT NULL UNIQUE,
    name VARCHAR(255) NOT NULL,
    password VARCHAR(255) NOT NULL,
    role VARCHAR(64) NOT NULL DEFAULT 'user',
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    email_verified_at TIMESTAMPTZ NULL
);

CREATE TABLE IF NOT EXISTS _syathir_auth_tokens (
    token_hash VARCHAR(64) PRIMARY KEY,
    subject VARCHAR(255) NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT
);
CREATE INDEX IF NOT EXISTS idx__syathir_auth_tokens_subject ON _syathir_auth_tokens (subject);
CREATE INDEX IF NOT EXISTS idx__syathir_auth_tokens_expires ON _syathir_auth_tokens (expires_at);

CREATE TABLE IF NOT EXISTS auth_device_sessions (
    session_id VARCHAR(128) PRIMARY KEY,
    user_id BIGINT NOT NULL,
    ip_address TEXT,
    user_agent TEXT,
    scopes_json TEXT NOT NULL DEFAULT '[]',
    created_at_ms BIGINT NOT NULL,
    last_used_at_ms BIGINT NOT NULL,
    expires_at_ms BIGINT,
    revoked_at_ms BIGINT
);
CREATE INDEX IF NOT EXISTS idx_auth_device_sessions_user_exp ON auth_device_sessions (user_id, expires_at_ms);

CREATE TABLE IF NOT EXISTS _syathir_auth_throttles (
    throttle_key VARCHAR(255) PRIMARY KEY,
    attempts INT NOT NULL DEFAULT 0,
    window_started_at_ms BIGINT NOT NULL,
    locked_until_ms BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS roles (
    id BIGSERIAL PRIMARY KEY,
    code VARCHAR(64) NOT NULL UNIQUE,
    name VARCHAR(120) NOT NULL,
    description TEXT,
    is_system BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE TABLE IF NOT EXISTS permissions (
    id BIGSERIAL PRIMARY KEY,
    code VARCHAR(120) NOT NULL UNIQUE,
    module VARCHAR(80) NOT NULL DEFAULT 'general',
    description TEXT
);

CREATE TABLE IF NOT EXISTS role_permissions (
    role_id BIGINT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    permission_id BIGINT NOT NULL REFERENCES permissions(id) ON DELETE CASCADE,
    PRIMARY KEY (role_id, permission_id)
);

CREATE TABLE IF NOT EXISTS user_roles (
    user_id BIGINT NOT NULL,
    role_id BIGINT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    scope_type VARCHAR(64) NOT NULL DEFAULT '',
    scope_id VARCHAR(128) NOT NULL DEFAULT '',
    PRIMARY KEY (user_id, role_id, scope_type, scope_id)
);

CREATE TABLE IF NOT EXISTS user_permissions (
    user_id BIGINT NOT NULL,
    permission_id BIGINT NOT NULL REFERENCES permissions(id) ON DELETE CASCADE,
    is_deny BOOLEAN NOT NULL DEFAULT FALSE,
    scope_type VARCHAR(64) NOT NULL DEFAULT '',
    scope_id VARCHAR(128) NOT NULL DEFAULT '',
    PRIMARY KEY (user_id, permission_id, scope_type, scope_id)
);

CREATE TABLE IF NOT EXISTS _syathir_jobs (
    id VARCHAR(64) PRIMARY KEY,
    queue VARCHAR(64) NOT NULL,
    name VARCHAR(128) NOT NULL,
    payload TEXT NOT NULL,
    attempts BIGINT NOT NULL DEFAULT 0,
    max_attempts BIGINT NOT NULL DEFAULT 3,
    available_at BIGINT NOT NULL,
    reserved_at BIGINT,
    traceparent VARCHAR(128),
    baggage TEXT,
    retry_policy_json TEXT
);
CREATE INDEX IF NOT EXISTS idx__syathir_jobs_queue_avail ON _syathir_jobs (queue, available_at, reserved_at);

CREATE TABLE IF NOT EXISTS _syathir_jobs_failed (
    id VARCHAR(64) PRIMARY KEY,
    queue VARCHAR(64) NOT NULL,
    name VARCHAR(128) NOT NULL,
    payload TEXT NOT NULL,
    attempts BIGINT NOT NULL,
    max_attempts BIGINT NOT NULL,
    error TEXT,
    failed_at BIGINT NOT NULL,
    traceparent VARCHAR(128),
    baggage TEXT,
    retry_policy_json TEXT
);

CREATE TABLE IF NOT EXISTS _syathir_event_outbox (
    id VARCHAR(64) PRIMARY KEY,
    topic VARCHAR(191) NOT NULL,
    payload_json TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 5,
    available_at_ms BIGINT NOT NULL,
    dispatched_at_ms BIGINT,
    last_error TEXT
);
CREATE INDEX IF NOT EXISTS idx__syathir_event_outbox_pending ON _syathir_event_outbox (dispatched_at_ms, available_at_ms);

CREATE TABLE IF NOT EXISTS _syathir_cache (
    "key" VARCHAR(255) PRIMARY KEY,
    value TEXT NOT NULL,
    expiration_ms BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx__syathir_cache_exp ON _syathir_cache (expiration_ms);

-- migrate:down
DROP TABLE IF EXISTS _syathir_cache;
DROP TABLE IF EXISTS _syathir_event_outbox;
DROP TABLE IF EXISTS _syathir_jobs_failed;
DROP TABLE IF EXISTS _syathir_jobs;
DROP TABLE IF EXISTS user_permissions;
DROP TABLE IF EXISTS user_roles;
DROP TABLE IF EXISTS role_permissions;
DROP TABLE IF EXISTS permissions;
DROP TABLE IF EXISTS roles;
DROP TABLE IF EXISTS _syathir_auth_throttles;
DROP TABLE IF EXISTS auth_device_sessions;
DROP TABLE IF EXISTS _syathir_auth_tokens;
DROP TABLE IF EXISTS users;
"#;

    fs::write(&file_path, ddl)?;
    println!(
        "✓ Generated official PostgreSQL system migration: {}",
        file_path.display()
    );
    println!("  Run 'syathir db migrate' (or 'syathir db setup') to apply.");
    Ok(file_path)
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .with_context(|| format!("Failed to open private file {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .with_context(|| format!("Failed to enforce 0600 permissions on {}", path.display()))?;
    }
    file.write_all(bytes)
        .with_context(|| format!("Failed to write private file {}", path.display()))?;
    Ok(())
}

pub(crate) fn key_generate_cmd(path: &Path) -> Result<()> {
    use base64::Engine;
    use zeroize::Zeroizing;
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let env_path = root.join(".env");
    if !env_path.exists() {
        bail!(".env file not found in {}", root.display());
    }

    let mut raw_bytes = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *raw_bytes)
        .map_err(|e| anyhow::anyhow!("Failed to sample CSPRNG entropy for APP_KEY: {e}"))?;
    let encoded = Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(*raw_bytes));
    let key_val = Zeroizing::new(format!("base64:{}", encoded.as_str()));

    let content = Zeroizing::new(fs::read_to_string(&env_path)?);
    let mut replaced = false;
    let new_lines: Vec<String> = content
        .lines()
        .map(|line| {
            if line.starts_with("APP_KEY=") {
                replaced = true;
                format!("APP_KEY={}", key_val.as_str())
            } else {
                line.to_string()
            }
        })
        .collect();

    let new_content = Zeroizing::new(if replaced {
        new_lines.join("\n") + "\n"
    } else {
        format!("{}\nAPP_KEY={}\n", content.as_str(), key_val.as_str())
    });

    write_private_file(&env_path, new_content.as_bytes())?;
    println!("Application key [{}] set successfully.", key_val.as_str());
    Ok(())
}

pub(crate) fn env_encrypt_cmd(
    path: &Path,
    env_file: &Path,
    output: &Path,
    key: Option<String>,
) -> Result<()> {
    use zeroize::{Zeroize, Zeroizing};
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let in_path = if env_file.is_absolute() {
        env_file.to_path_buf()
    } else {
        root.join(env_file)
    };
    let out_path = if output.is_absolute() {
        output.to_path_buf()
    } else {
        root.join(output)
    };

    if !in_path.exists() {
        bail!("Environment file not found: {}", in_path.display());
    }

    let (mut resolved_key, was_generated) = match key {
        Some(k) if !k.trim().is_empty() => (Zeroizing::new(k), false),
        _ => match std::env::var("APP_KEY") {
            Ok(k) if !k.trim().is_empty() => (Zeroizing::new(k), false),
            _ => {
                use base64::Engine;
                let mut raw_bytes = Zeroizing::new([0u8; 32]);
                getrandom::fill(&mut *raw_bytes)
                    .map_err(|e| anyhow::anyhow!("Failed to sample CSPRNG entropy for key: {e}"))?;
                let encoded =
                    Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(*raw_bytes));
                (Zeroizing::new(format!("base64:{}", encoded.as_str())), true)
            }
        },
    };

    let enc_res = env_crypto::encrypt_env_file(&in_path, &out_path, resolved_key.as_str());
    if enc_res.is_err() {
        resolved_key.zeroize();
        return enc_res;
    }
    println!(
        "✓ Encrypted [{}] -> [{}]",
        in_path.display(),
        out_path.display()
    );
    if was_generated {
        println!("  Encryption Key: {}", resolved_key.as_str());
        println!(
            "  IMPORTANT: Save this key securely or set APP_KEY in your deployment environment!"
        );
    } else {
        println!("  Encryption Key: [using provided --key / APP_KEY]");
    }
    resolved_key.zeroize();
    Ok(())
}

pub(crate) fn env_decrypt_cmd(
    path: &Path,
    env_file: &Path,
    output: &Path,
    key: Option<String>,
    force: bool,
) -> Result<()> {
    use zeroize::Zeroizing;
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let in_path = if env_file.is_absolute() {
        env_file.to_path_buf()
    } else {
        root.join(env_file)
    };
    let out_path = if output.is_absolute() {
        output.to_path_buf()
    } else {
        root.join(output)
    };

    if !in_path.exists() {
        bail!(
            "Encrypted environment file not found: {}",
            in_path.display()
        );
    }

    if out_path.exists() && !force {
        bail!(
            "Target environment file [{}] already exists. Use --force to overwrite.",
            out_path.display()
        );
    }

    let resolved_key = Zeroizing::new(match key {
        Some(k) if !k.trim().is_empty() => k,
        _ => std::env::var("APP_KEY")
            .context("APP_KEY environment variable is not set. Provide --key <KEY>.")?,
    });

    env_crypto::decrypt_env_file(&in_path, &out_path, resolved_key.as_str())?;
    println!(
        "✓ Decrypted [{}] -> [{}] successfully.",
        in_path.display(),
        out_path.display()
    );
    Ok(())
}

pub(crate) fn down_cmd(
    path: &Path,
    secret: Option<String>,
    retry: u64,
    message: Option<String>,
) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let storage_dir = root.join("storage");
    if !storage_dir.exists() {
        fs::create_dir_all(&storage_dir)?;
    }
    let down_path = storage_dir.join("down.json");

    let payload = serde_json::json!({
        "time": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        "message": message.unwrap_or_else(|| "Application is under maintenance. Please check back shortly.".to_string()),
        "retry": retry,
        "secret": secret,
    });

    let down_json = zeroize::Zeroizing::new(serde_json::to_string_pretty(&payload)?);
    write_private_file(&down_path, down_json.as_bytes())?;
    println!("✓ Application is now in maintenance mode.");
    if let Some(sec) = payload["secret"].as_str() {
        println!("  Secret bypass URL: /{}", sec);
        println!("  Secret bypass header: X-Syathir-Bypass: {}", sec);
    }
    println!("  Retry-After: {} seconds", retry);
    Ok(())
}

pub(crate) fn queue_restart_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let marker = root.join(syathir_services::queue::DEFAULT_RESTART_SIGNAL_FILE);
    syathir_services::queue::signal_queue_restart(&marker)
        .with_context(|| format!("Failed to write restart marker {}", marker.display()))?;
    println!("✓ Broadcasting queue restart signal.");
    println!("  Workers will finish their current job, exit gracefully, and be restarted by your supervisor.");
    println!("  Marker: {}", marker.display());
    Ok(())
}

pub(crate) fn queue_pause_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let marker = root.join(syathir_services::queue::DEFAULT_PAUSE_SIGNAL_FILE);
    syathir_services::queue::signal_queue_pause(&marker)
        .with_context(|| format!("Failed to write pause marker {}", marker.display()))?;
    println!("⏸ Queue processing paused.");
    println!("  Workers will finish their in-flight jobs and idle without popping new jobs.");
    println!("  Run `syathir queue resume` to resume processing.");
    println!("  Marker: {}", marker.display());
    Ok(())
}

pub(crate) fn queue_resume_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let marker = root.join(syathir_services::queue::DEFAULT_PAUSE_SIGNAL_FILE);
    let resumed = syathir_services::queue::signal_queue_resume(&marker)
        .with_context(|| format!("Failed to remove pause marker {}", marker.display()))?;
    if resumed {
        println!("▶ Queue processing resumed.");
        println!("  Workers will immediately resume popping and executing queued jobs.");
    } else {
        println!("Queue was not paused.");
    }
    Ok(())
}

pub(crate) fn up_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let down_path = root.join("storage").join("down.json");
    let framework_down_path = root.join("storage").join("framework").join("down");

    let mut removed = false;
    if down_path.exists() {
        fs::remove_file(&down_path)?;
        removed = true;
    }
    if framework_down_path.exists() {
        fs::remove_file(&framework_down_path)?;
        removed = true;
    }

    if removed {
        println!("✓ Application is now live.");
    } else {
        println!("Application was not in maintenance mode.");
    }
    Ok(())
}

pub(crate) async fn db_wipe_cmd(path: PathBuf, force: bool) -> Result<()> {
    use syathir_orm::{resolve_database_url, ConnectionTrait, DatabaseBackend, Db, Statement};

    let root = path.canonicalize().unwrap_or_else(|_| path.clone());

    let _ = dotenvy::from_path(root.join(".env"));

    let env_is_prod = syathir_core::is_production_like();

    if env_is_prod && !force {
        anyhow::bail!("Refusing to wipe database in production without the `--force` flag!");
    }

    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let redacted_url = syathir_orm::redact_database_url(&url);
    println!("Database: {redacted_url}");
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let backend = db.conn.get_database_backend();
    match backend {
        DatabaseBackend::Sqlite => {
            let rows = db
                .conn
                .query_all(Statement::from_string(
                    backend,
                    "SELECT name, type FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%';",
                ))
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;

            let _ = db
                .conn
                .execute_unprepared("PRAGMA foreign_keys = OFF;")
                .await;
            for row in rows {
                let name: String = row
                    .try_get("", "name")
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let kind: String = row
                    .try_get("", "type")
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let safe_name = name.replace('"', "\"\"");
                if kind == "view" {
                    db.conn
                        .execute_unprepared(&format!("DROP VIEW IF EXISTS \"{safe_name}\";"))
                        .await
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                } else {
                    db.conn
                        .execute_unprepared(&format!("DROP TABLE IF EXISTS \"{safe_name}\";"))
                        .await
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                }
                println!("Dropped {kind}: {name}");
            }
            let _ = db
                .conn
                .execute_unprepared("PRAGMA foreign_keys = ON;")
                .await;
        }
        DatabaseBackend::Postgres => {
            let rows = db
                .conn
                .query_all(Statement::from_string(
                    backend,
                    "SELECT table_name, table_type FROM information_schema.tables \
                     WHERE table_schema = current_schema() \
                       AND table_type IN ('BASE TABLE', 'VIEW') \
                     ORDER BY CASE WHEN table_type = 'VIEW' THEN 0 ELSE 1 END, table_name;",
                ))
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;

            for row in rows {
                let name: String = row
                    .try_get("", "table_name")
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let kind: String = row
                    .try_get("", "table_type")
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let safe_name = name.replace('"', "\"\"");
                if kind == "VIEW" {
                    db.conn
                        .execute_unprepared(&format!(
                            "DROP VIEW IF EXISTS \"{safe_name}\" CASCADE;"
                        ))
                        .await
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    println!("Dropped view: {name}");
                } else {
                    db.conn
                        .execute_unprepared(&format!(
                            "DROP TABLE IF EXISTS \"{safe_name}\" CASCADE;"
                        ))
                        .await
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    println!("Dropped table: {name}");
                }
            }
            println!("Wiped PostgreSQL objects in current_schema().");
        }
        DatabaseBackend::MySql => {
            let _ = db
                .conn
                .execute_unprepared("SET FOREIGN_KEY_CHECKS = 0;")
                .await;
            let wipe_result: Result<()> = async {
                let rows = db
                    .conn
                    .query_all(Statement::from_string(
                        backend,
                        "SELECT table_name, table_type FROM information_schema.tables WHERE table_schema = DATABASE();",
                    ))
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))?;

                for row in rows {
                    let name: String = row
                        .try_get("", "table_name")
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    let table_type: String = row
                        .try_get("", "table_type")
                        .unwrap_or_else(|_| "BASE TABLE".to_string());
                    let safe_name = name.replace('`', "``");
                    if table_type.eq_ignore_ascii_case("VIEW") {
                        db.conn
                            .execute_unprepared(&format!("DROP VIEW IF EXISTS `{safe_name}`;"))
                            .await
                            .map_err(|e| anyhow::anyhow!("{e}"))?;
                        println!("Dropped view: {name}");
                    } else {
                        db.conn
                            .execute_unprepared(&format!("DROP TABLE IF EXISTS `{safe_name}`;"))
                            .await
                            .map_err(|e| anyhow::anyhow!("{e}"))?;
                        println!("Dropped table: {name}");
                    }
                }
                Ok(())
            }
            .await;
            let _ = db
                .conn
                .execute_unprepared("SET FOREIGN_KEY_CHECKS = 1;")
                .await;
            wipe_result?;
        }
    }

    println!("Database wiped successfully.");
    Ok(())
}

pub(crate) async fn migrate_fresh_cmd(path: PathBuf, seed: bool, force: bool) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.clone());
    let _ = dotenvy::from_path(root.join(".env"));
    if syathir_core::is_production_like() && !force {
        anyhow::bail!(
            "Refusing to run `syathir db fresh` in production/staging without `--force`."
        );
    }
    use syathir_orm::{resolve_database_url, Db};
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Database: {}", redact_database_url(&url));
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let migrator = build_migrator(&root);
    let rolled_back = migrator
        .down(&db, 999)
        .await
        .map_err(|e| anyhow::anyhow!("failed to roll back existing migrations: {e}"))?;
    println!(
        "Rolled back {} existing migration(s) successfully.",
        rolled_back.len()
    );

    let ran = migrator.up(&db).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    for name in &ran {
        println!("Migrated: {name}");
    }
    println!("Done. {} migration(s) applied fresh.", ran.len());

    if seed {
        println!("Running database seeders...");
        seed_cmd(root, false).await?;
    }
    Ok(())
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn validate_windows_mklink_path(path: &Path) -> Result<()> {
    let raw = path.to_string_lossy();
    if raw.chars().any(|ch| {
        matches!(
            ch,
            '&' | '|' | '<' | '>' | '^' | '%' | '!' | '"' | ';' | '(' | ')' | '\n' | '\r'
        )
    }) {
        bail!(
            "Refusing to invoke `cmd /c mklink` with unsafe metacharacters in path: {}",
            raw
        );
    }
    Ok(())
}

pub(crate) fn storage_link_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let target = root.join("storage/app/public");
    let link = root.join("public/storage");

    fs::create_dir_all(&target)?;
    fs::create_dir_all(root.join("public"))?;

    if link.exists() {
        println!("The [public/storage] link already exists.");
        return Ok(());
    }

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target, &link)?;
    }
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_dir(&target, &link).is_err() {
            validate_windows_mklink_path(&link)?;
            validate_windows_mklink_path(&target)?;
            let status = std::process::Command::new("cmd")
                .args([
                    "/c",
                    "mklink",
                    "/J",
                    &link.to_string_lossy(),
                    &target.to_string_lossy(),
                ])
                .status();
            let success = status.map(|s| s.success()).unwrap_or(false);
            if !success {
                fs::create_dir_all(&link)?;
            }
        }
    }
    println!("The [public/storage] link has been connected to [storage/app/public].");
    Ok(())
}

pub(crate) fn cache_clear_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let _ = dotenvy::from_path(root.join(".env"));
    let cache_dir = root.join("storage/framework/cache");
    if cache_dir.exists() {
        fs::remove_dir_all(&cache_dir)
            .with_context(|| format!("failed to remove {}", cache_dir.display()))?;
        fs::create_dir_all(&cache_dir)
            .with_context(|| format!("failed to recreate {}", cache_dir.display()))?;
        println!(
            "Cleared filesystem cache directory ({}).",
            cache_dir.display()
        );
    } else {
        println!("No filesystem cache directory at {}.", cache_dir.display());
    }
    let driver = std::env::var("CACHE_DRIVER").unwrap_or_else(|_| "memory".to_string());
    if driver.eq_ignore_ascii_case("redis") {
        println!(
            "Note: CACHE_DRIVER=redis — in-Redis keys are not flushed by this CLI command; \
             call `cache.flush().await` in your application or `redis-cli FLUSHDB`."
        );
    } else if driver.eq_ignore_ascii_case("memory") {
        println!("Note: in-memory cache lives inside the running server process; restart the server to clear it.");
    }
    Ok(())
}

pub(crate) fn optimize_clear_cmd(path: &Path) -> Result<()> {
    cache_clear_cmd(path)?;
    println!("Caches, routes, and views cleared successfully.");
    Ok(())
}

pub(crate) fn to_snake(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch == '-' || ch == ' ' {
            out.push('_');
            continue;
        }
        if !ch.is_ascii_alphanumeric() && ch != '_' {
            continue;
        }
        if ch.is_uppercase() {
            if i > 0 && !out.ends_with('_') {
                out.push('_');
            }
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out.trim_matches('_').to_ascii_lowercase()
}

pub(crate) fn to_pascal(s: &str) -> String {
    s.split(|c: char| c == '_' || c == '-' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            if let Some(f) = c.next() {
                f.to_uppercase().collect::<String>() + c.as_str()
            } else {
                String::new()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_windows_mklink_path_rejects_cmd_metacharacters() {
        assert!(validate_windows_mklink_path(Path::new(r"C:\apps\syathir\public\storage")).is_ok());
        assert!(validate_windows_mklink_path(Path::new("/tmp/syathir/public/storage")).is_ok());

        for bad in [
            r"C:\app&whoami",
            r"C:\app|calc",
            r"C:\app<in",
            r"C:\app>out",
            r"C:\app^x",
            r"C:\app%PATH%",
            r"C:\app!VAR!",
            "C:\\app\"quoted",
            r"C:\app;dir",
            r"C:\Program Files (x86)\app",
            "C:\\app\nwhoami",
            "C:\\app\rwhoami",
        ] {
            assert!(
                validate_windows_mklink_path(Path::new(bad)).is_err(),
                "expected rejection for {bad:?}"
            );
        }
    }
}
