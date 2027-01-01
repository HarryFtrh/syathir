use crate::*;

pub(crate) async fn seed_cmd(path: PathBuf, force: bool) -> Result<()> {
    use syathir_orm::{default_seeder, resolve_database_url, Db};
    let root = path.canonicalize().unwrap_or(path);
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Database: {}", redact_database_url(&url));
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let mut total_ran = 0usize;
    let sql_ran = default_seeder(&root)
        .run(&db, force)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    for name in &sql_ran {
        println!("Seeded (SQL): {name}");
    }
    total_ran += sql_ran.len();

    let rust_seeders_mod = root.join("db/seeders/mod.rs");
    if rust_seeders_mod.is_file() {
        let seed_bin = root.join("src/bin/seed.rs");
        if seed_bin.is_file() {
            println!("Running Rust seeders via `cargo run --quiet --bin seed`...");
            let status = std::process::Command::new("cargo")
                .args(["run", "--quiet", "--bin", "seed"])
                .current_dir(&root)
                .status()
                .map_err(|e| anyhow::anyhow!("failed to execute Rust seeder binary: {e}"))?;
            if !status.success() {
                bail!("Rust seeder binary exited with status {status}");
            }
            total_ran += 1;
        } else {
            println!(
                "Rust seeders detected at db/seeders/mod.rs (invoke `seeders::run(&db).await?` or add `src/bin/seed.rs`)."
            );
        }
    }

    if total_ran == 0 && !rust_seeders_mod.is_file() {
        println!(
            "Nothing to seed (add Rust seeders with `syathir add seeder <Name>` or place .sql files in db/seeders/)."
        );
    } else if total_ran > 0 {
        println!("Done. {total_ran} seeder run(s) applied.");
    }
    Ok(())
}

pub(crate) async fn db_setup_cmd(path: PathBuf) -> Result<()> {
    println!("syathir db setup — running migrations & seeders...");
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

    let ts = chrono::Utc::now().format("%Y_%m_%d_%H%M%S");
    let filename = format!("{ts}_init_syathir_system_tables.sql");
    let file_path = mig_dir.join(&filename);

    let users_managed_externally =
        has_user_model_in_schema(&root) || has_users_table_migration(&mig_dir);

    let _ = dotenvy::from_path(root.join(".env"));
    let raw_cache_table = std::env::var("CACHE_TABLE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "cache".to_string());
    let cache_table = syathir_orm::validate_sql_ident(&raw_cache_table)
        .map_err(|e| anyhow::anyhow!("Invalid CACHE_TABLE identifier `{raw_cache_table}`: {e}"))?;

    let users_up_ddl = if users_managed_externally {
        "-- users table is managed by schema.syathir / create_users_table migration"
    } else {
        r"CREATE TABLE IF NOT EXISTS users (
    id BIGSERIAL PRIMARY KEY,
    email VARCHAR(255) NOT NULL UNIQUE,
    name VARCHAR(255) NOT NULL,
    password VARCHAR(255) NOT NULL,
    role VARCHAR(64) NOT NULL DEFAULT 'user',
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    email_verified_at TIMESTAMPTZ NULL
);"
    };

    let users_down_ddl = if users_managed_externally {
        "-- users table is managed by schema.syathir / create_users_table migration"
    } else {
        "DROP TABLE IF EXISTS users;"
    };

    let ddl = format!(
        r#"-- migration: init_syathir_system_tables
-- dialect: postgres
-- Official Syathir system tables (PostgreSQL-first, exact schema match with all framework stores).
-- Recommended for production with DB_AUTO_ENSURE_TABLES=false.

-- migrate:up
{users_up_ddl}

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
CREATE INDEX IF NOT EXISTS idx_role_permissions_role_id ON role_permissions (role_id);
CREATE INDEX IF NOT EXISTS idx_role_permissions_permission_id ON role_permissions (permission_id);

CREATE TABLE IF NOT EXISTS user_roles (
    user_id BIGINT NOT NULL,
    role_id BIGINT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    scope_type VARCHAR(64) NOT NULL DEFAULT '',
    scope_id VARCHAR(128) NOT NULL DEFAULT '',
    PRIMARY KEY (user_id, role_id, scope_type, scope_id)
);
CREATE INDEX IF NOT EXISTS idx_user_roles_role_id ON user_roles (role_id);

CREATE TABLE IF NOT EXISTS user_permissions (
    user_id BIGINT NOT NULL,
    permission_id BIGINT NOT NULL REFERENCES permissions(id) ON DELETE CASCADE,
    is_deny BOOLEAN NOT NULL DEFAULT FALSE,
    scope_type VARCHAR(64) NOT NULL DEFAULT '',
    scope_id VARCHAR(128) NOT NULL DEFAULT '',
    PRIMARY KEY (user_id, permission_id, scope_type, scope_id)
);
CREATE INDEX IF NOT EXISTS idx_user_permissions_permission_id ON user_permissions (permission_id);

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

CREATE TABLE IF NOT EXISTS {cache_table} (
    "key" VARCHAR(255) PRIMARY KEY,
    value TEXT NOT NULL,
    expiration_ms BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_{cache_table}_exp ON {cache_table} (expiration_ms);

-- migrate:down
DROP TABLE IF EXISTS {cache_table};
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
{users_down_ddl}
"#
    );

    fs::write(&file_path, ddl)?;
    println!(
        "✓ Generated official PostgreSQL system migration: {}",
        file_path.display()
    );
    println!("  Run 'syathir db migrate' (or 'syathir db setup') to apply.");
    Ok(file_path)
}

fn has_user_model_in_schema(root: &Path) -> bool {
    let schema_path = root.join("schema.syathir");
    let Ok(content) = fs::read_to_string(schema_path) else {
        return false;
    };
    content.lines().any(|line| {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("model") {
            let rest = rest.trim_start();
            if let Some(after) = rest.strip_prefix("User") {
                return after.is_empty()
                    || after.starts_with('{')
                    || after.starts_with(char::is_whitespace);
            }
        }
        false
    })
}

fn has_users_table_migration(mig_dir: &Path) -> bool {
    fs::read_dir(mig_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            s.ends_with("_create_users_table.rs") || s.ends_with("_create_users_table.sql")
        })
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
