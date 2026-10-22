//! Syathir Tinker — interactive runtime inspection console & REPL.
//!
//! Provides interactive command-line access to introspect models, schemas,
//! database tables, raw SQL queries, application routes, and compliance audit logs.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result};
use syathir_orm::{
    resolve_database_url, AuditLog, ConnectionTrait, DatabaseBackend, Db, FromQueryResult,
    Statement,
};

use super::check;
use super::routes;
use super::schema::check_schema;

/// Run the Tinker console either interactively or by executing a one-shot command.
pub async fn run_tinker(app_root: &Path, execute: Option<String>) -> Result<()> {
    // Attempt to load .env from project root if present
    let env_file = app_root.join(".env");
    if env_file.exists() {
        let _ = dotenvy::from_path(&env_file);
    } else {
        let _ = dotenvy::dotenv();
    }

    if let Some(cmd) = execute {
        handle_command(app_root, &cmd).await?;
        return Ok(());
    }

    print_banner();

    let stdin = io::stdin();
    loop {
        print!("syathir> ");
        io::stdout().flush().context("flush stdout")?;

        let mut line = String::new();
        if stdin.read_line(&mut line)? == 0 {
            // EOF reached (Ctrl+D)
            println!("\nGoodbye.");
            break;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if trimmed == "exit" || trimmed == "quit" || trimmed == "\\q" {
            println!("Goodbye.");
            break;
        }

        if let Err(e) = handle_command(app_root, trimmed).await {
            eprintln!("Error: {e}");
        }
        println!();
    }

    Ok(())
}

fn print_banner() {
    println!(
        r#"
   ______              __   __    _     
  / __/ /_____ _____ _/ /__/ /_  (_)____
 _\ \/ // / _ `/ __// _  / _ \/ // __/
/___/\_, /\_,_/\__/ \_,_/_//_/_//_/   
    /___/ 
 Syathir Tinker REPL — precision in motion
 Type 'help' for available commands, or 'exit' to quit.
"#
    );
}

async fn handle_command(app_root: &Path, input: &str) -> Result<()> {
    let parts: Vec<&str> = input.split_whitespace().collect();
    if parts.is_empty() {
        return Ok(());
    }

    let cmd = parts[0];
    match cmd {
        "help" => {
            print_help();
        }
        "clear" | "cls" => {
            print!("\x1B[2J\x1B[1;1H");
            io::stdout().flush()?;
        }
        "routes" | "route:list" => {
            println!("Scanning routes in {}...", app_root.display());
            let found = routes::scan_routes(app_root)?;
            routes::print_route_table(&found);
        }
        "schema" => {
            inspect_schema(app_root)?;
        }
        "check" => {
            let schema_path = app_root.join("schema.syathir");
            check::run_preflight_check(app_root, &schema_path)?;
        }
        "tables" => {
            list_tables(app_root).await?;
        }
        "health" => {
            inspect_health(app_root).await?;
        }
        "audit" => {
            let limit: u64 = parts.get(1).and_then(|s| s.parse().ok()).unwrap_or(10);
            inspect_audit_logs(app_root, limit).await?;
        }
        "sql" => {
            if parts.len() < 2 {
                println!("Usage: sql <query>");
                return Ok(());
            }
            let query = input.strip_prefix("sql").unwrap_or("").trim();
            execute_sql(app_root, query).await?;
        }
        _ => {
            let upper = cmd.to_ascii_uppercase();
            if upper == "SELECT"
                || upper == "SHOW"
                || upper == "PRAGMA"
                || upper == "EXPLAIN"
                || upper == "INSERT"
                || upper == "UPDATE"
                || upper == "DELETE"
            {
                execute_sql(app_root, input).await?;
            } else {
                println!("Unknown command: '{cmd}'. Type 'help' for available commands.");
            }
        }
    }

    Ok(())
}

fn print_help() {
    println!("Available Tinker Commands:");
    println!("  schema           Inspect defined models and fields from schema.syathir");
    println!("  routes           Scan and list application routes, handlers & security scopes");
    println!("  check            Run static pre-flight diagnostics (RLS, schema, modules)");
    println!("  tables           List all database tables in active connection");
    println!("  sql <query>      Execute raw SQL query against active database");
    println!("  audit [limit]    Inspect recent security & compliance audit log entries");
    println!("  health           Inspect database connectivity and environment health");
    println!("  clear            Clear the console screen");
    println!("  exit / quit      Exit the Tinker console");
    println!("\nDirect SQL execution: type any SELECT / SHOW / EXPLAIN query directly.");
}

fn inspect_schema(app_root: &Path) -> Result<()> {
    let schema_file = app_root.join("schema.syathir");
    if !schema_file.exists() {
        println!("No 'schema.syathir' found at {}", schema_file.display());
        return Ok(());
    }

    let schema = check_schema(&schema_file)
        .map_err(|e| anyhow::anyhow!("Schema error: {e}"))?;

    println!("Schema file: {}", schema_file.display());
    println!("Models defined: {}\n", schema.models.len());

    for model in &schema.models {
        println!("Model: \x1b[1;36m{}\x1b[0m", model.name);
        println!("  Tenant Scoped: {}", model.is_tenant_scoped);
        println!("  Fields ({}):", model.fields.len());
        for f in &model.fields {
            let mut attrs = Vec::new();
            if f.is_primary {
                attrs.push("pk");
            }
            if f.is_unique {
                attrs.push("unique");
            }
            if f.is_indexed {
                attrs.push("index");
            }
            if f.optional {
                attrs.push("optional");
            }
            let attr_str = if attrs.is_empty() {
                String::new()
            } else {
                format!(" [{}]", attrs.join(", "))
            };
            println!("    - {:<18} {:<16}{}", f.name, format!("{:?}", f.field_type), attr_str);
        }
        println!();
    }

    Ok(())
}

async fn get_db(app_root: &Path) -> Result<Db> {
    let url = resolve_database_url(app_root).map_err(|e| anyhow::anyhow!("{e}"))?;
    Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to connect to database ({url}): {e}"))
}

async fn list_tables(app_root: &Path) -> Result<()> {
    let db = get_db(app_root).await?;
    let backend = db.conn.get_database_backend();

    let sql = match backend {
        DatabaseBackend::Postgres => {
            "SELECT table_name FROM information_schema.tables WHERE table_schema = 'public' ORDER BY table_name"
        }
        DatabaseBackend::Sqlite => {
            "SELECT name AS table_name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name"
        }
        DatabaseBackend::MySql => "SHOW TABLES",
    };

    let stmt = Statement::from_string(backend, sql);
    let rows = db
        .conn
        .query_all(stmt)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    println!("Tables in database ({}):", rows.len());
    for row in rows {
        if let Ok(name) = row.try_get_by_index::<String>(0) {
            println!("  - {name}");
        }
    }
    Ok(())
}

async fn execute_sql(app_root: &Path, query: &str) -> Result<()> {
    let db = get_db(app_root).await?;
    let backend = db.conn.get_database_backend();
    let stmt = Statement::from_string(backend, query);

    let upper = query.trim_start().to_ascii_uppercase();
    if upper.starts_with("SELECT")
        || upper.starts_with("SHOW")
        || upper.starts_with("EXPLAIN")
        || upper.starts_with("PRAGMA")
    {
        let rows = db
            .conn
            .query_all(stmt)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        if rows.is_empty() {
            println!("(0 rows returned)");
        } else {
            println!("Returned {} row(s):", rows.len());
            for (idx, row) in rows.iter().enumerate().take(50) {
                let mut cols = Vec::new();
                for col_idx in 0..10 {
                    if let Ok(val) = row.try_get_by_index::<String>(col_idx) {
                        cols.push(val);
                    } else if let Ok(val) = row.try_get_by_index::<i64>(col_idx) {
                        cols.push(val.to_string());
                    } else if let Ok(val) = row.try_get_by_index::<i32>(col_idx) {
                        cols.push(val.to_string());
                    } else if let Ok(val) = row.try_get_by_index::<bool>(col_idx) {
                        cols.push(val.to_string());
                    } else if let Ok(val) = row.try_get_by_index::<f64>(col_idx) {
                        cols.push(val.to_string());
                    } else {
                        break;
                    }
                }
                if cols.is_empty() {
                    println!("  [{idx}]: (row retrieved)");
                } else {
                    println!("  [{idx}]: {}", cols.join(" | "));
                }
            }
            if rows.len() > 50 {
                println!("  ... and {} more rows.", rows.len() - 50);
            }
        }
    } else {
        let exec_result = db
            .conn
            .execute(stmt)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        println!("Query OK, {} rows affected", exec_result.rows_affected());
    }

    Ok(())
}

async fn inspect_health(app_root: &Path) -> Result<()> {
    println!("Inspecting environment health...");
    match resolve_database_url(app_root) {
        Ok(url) => {
            println!("Database URL: {}", mask_url(&url));
            match Db::connect(&url).await {
                Ok(db) => {
                    let backend = db.conn.get_database_backend();
                    println!("Connection:   \x1b[1;32mHealthy (connected)\x1b[0m");
                    println!("Backend:      {:?}", backend);
                }
                Err(e) => {
                    println!("Connection:   \x1b[1;31mFailed ({e})\x1b[0m");
                }
            }
        }
        Err(e) => {
            println!("Database URL: \x1b[1;33mNot configured ({e})\x1b[0m");
        }
    }

    let schema_file = app_root.join("schema.syathir");
    if schema_file.exists() {
        println!("Schema file:  Present ({})", schema_file.display());
    } else {
        println!("Schema file:  Not found");
    }

    Ok(())
}

async fn inspect_audit_logs(app_root: &Path, limit: u64) -> Result<()> {
    let db = get_db(app_root).await?;
    let backend = db.conn.get_database_backend();

    let sql = match backend {
        DatabaseBackend::Postgres => format!(
            "SELECT id, actor_id, actor_ip, action, auditable_type, auditable_id, old_values::text, new_values::text, created_at::text FROM syathir_audit_logs ORDER BY id DESC LIMIT {limit}"
        ),
        DatabaseBackend::Sqlite | DatabaseBackend::MySql => format!(
            "SELECT id, actor_id, actor_ip, action, auditable_type, auditable_id, old_values, new_values, created_at FROM syathir_audit_logs ORDER BY id DESC LIMIT {limit}"
        ),
    };

    let stmt = Statement::from_string(backend, &sql);
    let results = AuditLog::find_by_statement(stmt)
        .all(&db.conn)
        .await;

    match results {
        Ok(logs) => {
            if logs.is_empty() {
                println!("No audit log records found in 'syathir_audit_logs'.");
            } else {
                println!("Recent Audit Logs ({} records):", logs.len());
                for log in &logs {
                    let actor = log.actor_id.as_deref().unwrap_or("system");
                    let ip = log.actor_ip.as_deref().unwrap_or("unknown");
                    println!(
                        "  [{}] {:<8} {}#{} by {} ({}) at {}",
                        log.id, log.action, log.auditable_type, log.auditable_id, actor, ip, log.created_at
                    );
                    if let Some(old) = &log.old_values {
                        println!("       old: {old}");
                    }
                    if let Some(new) = &log.new_values {
                        println!("       new: {new}");
                    }
                }
            }
        }
        Err(e) => {
            println!("Could not query 'syathir_audit_logs' table ({e}). Ensure audit migration has run.");
        }
    }

    Ok(())
}

fn mask_url(url: &str) -> String {
    if let Some(at_idx) = url.find('@') {
        if let Some(colon_idx) = url[..at_idx].rfind(':') {
            if let Some(proto_idx) = url.find("://") {
                if colon_idx > proto_idx + 2 {
                    return format!("{}:********@{}", &url[..colon_idx], &url[at_idx + 1..]);
                }
            }
        }
    }
    url.to_string()
}
