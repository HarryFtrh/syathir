use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use syathir_orm::{
    classify_statement, resolve_database_url, AuditLog, ConnectionTrait, DatabaseBackend, Db,
    FromQueryResult, QueryIntent, Statement,
};

use super::check;
use super::routes;
use super::schema::check_schema;

const MAX_ROWS: usize = 50;

struct Session {
    app_root: PathBuf,
    db: Option<Db>,
    interactive: bool,
    allow_write: bool,
}

impl Session {
    async fn db(&mut self) -> Result<&Db> {
        if self.db.is_none() {
            let url = resolve_database_url(&self.app_root).map_err(|e| anyhow::anyhow!("{e}"))?;
            let db = Db::connect(&url).await.map_err(|e| {
                anyhow::anyhow!("Failed to connect to database ({}): {e}", mask_url(&url))
            })?;
            return Ok(self.db.insert(db));
        }
        self.db
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Database session is not initialized"))
    }
}

pub async fn run_repl(app_root: &Path, execute: Option<String>, allow_write: bool) -> Result<()> {
    let env_file = app_root.join(".env");
    if env_file.exists() {
        let _ = dotenvy::from_path(&env_file);
    } else {
        let _ = dotenvy::dotenv();
    }

    let mut session = Session {
        app_root: app_root.to_path_buf(),
        db: None,
        interactive: execute.is_none(),
        allow_write,
    };

    if let Some(cmd) = execute {
        return handle_command(&mut session, &cmd).await;
    }

    print_banner();
    if is_production() {
        println!(
            "\x1b[1;33m⚠ APP_ENV=production — write statements require confirmation.\x1b[0m\n"
        );
    }

    let stdin = io::stdin();
    loop {
        print!("syathir> ");
        io::stdout().flush().context("flush stdout")?;

        let mut line = String::new();
        if stdin.lock().read_line(&mut line)? == 0 {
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

        if let Err(e) = handle_command(&mut session, trimmed).await {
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
 Syathir Repl REPL — precision in motion
 Type 'help' for available commands, or 'exit' to quit.
"#
    );
}

#[derive(Debug, PartialEq, Eq)]
enum Command<'a> {
    Help,
    Clear,
    Routes,
    Schema,
    Check,
    Tables,
    Health,
    Audit(u64),
    Sql(&'a str),
    Unknown(&'a str),
}

const SQL_KEYWORDS: &[&str] = &[
    "SELECT", "SHOW", "PRAGMA", "EXPLAIN", "DESCRIBE", "WITH", "VALUES", "INSERT", "UPDATE",
    "DELETE", "CREATE", "ALTER", "DROP", "TRUNCATE",
];

fn parse_command(input: &str) -> Command<'_> {
    let input = input.trim();
    let mut parts = input.split_whitespace();
    let Some(cmd) = parts.next() else {
        return Command::Unknown("");
    };
    match cmd {
        "help" => Command::Help,
        "clear" | "cls" => Command::Clear,
        "routes" | "route:list" => Command::Routes,
        "schema" => Command::Schema,
        "check" => Command::Check,
        "tables" => Command::Tables,
        "health" => Command::Health,
        "audit" => Command::Audit(
            parts
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(10)
                .min(1000),
        ),
        "sql" => Command::Sql(input[3..].trim()),
        _ if SQL_KEYWORDS.contains(&cmd.to_ascii_uppercase().as_str()) => Command::Sql(input),
        _ => Command::Unknown(cmd),
    }
}

async fn handle_command(session: &mut Session, input: &str) -> Result<()> {
    match parse_command(input) {
        Command::Help => print_help(),
        Command::Clear => {
            print!("\x1B[2J\x1B[1;1H");
            io::stdout().flush()?;
        }
        Command::Routes => {
            println!("Scanning routes in {}...", session.app_root.display());
            let found = routes::scan_routes(&session.app_root)?;
            routes::print_route_table(&found);
        }
        Command::Schema => inspect_schema(&session.app_root)?,
        Command::Check => {
            let schema_path = session.app_root.join("schema.syathir");
            check::run_preflight_check(&session.app_root, &schema_path)?;
        }
        Command::Tables => list_tables(session).await?,
        Command::Health => inspect_health(session).await?,
        Command::Audit(limit) => inspect_audit_logs(session, limit).await?,
        Command::Sql("") => println!("Usage: sql <query>"),
        Command::Sql(query) => execute_sql(session, query).await?,
        Command::Unknown(cmd) => {
            println!("Unknown command: '{cmd}'. Type 'help' for available commands.")
        }
    }
    Ok(())
}

fn print_help() {
    println!("Available Repl Commands:");
    println!("  schema           Inspect defined models and fields from schema.syathir");
    println!("  routes           Scan and list application routes, handlers & security scopes");
    println!("  check            Run static pre-flight diagnostics (RLS, schema, modules)");
    println!("  tables           List all database tables in active connection");
    println!("  sql <query>      Execute raw SQL query against active database");
    println!("  audit [limit]    Inspect recent security & compliance audit log entries");
    println!("  health           Inspect database connectivity and environment health");
    println!("  clear            Clear the console screen");
    println!("  exit / quit      Exit the Repl console");
    println!("\nDirect SQL execution: type any SELECT / SHOW / EXPLAIN query directly.");
}

fn inspect_schema(app_root: &Path) -> Result<()> {
    let schema_file = app_root.join("schema.syathir");
    if !schema_file.exists() {
        println!("No 'schema.syathir' found at {}", schema_file.display());
        return Ok(());
    }

    let schema = check_schema(&schema_file).map_err(|e| anyhow::anyhow!("Schema error: {e}"))?;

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
            println!(
                "    - {:<18} {:<16}{}",
                f.name,
                format!("{:?}", f.field_type),
                attr_str
            );
        }
        println!();
    }

    Ok(())
}

async fn list_tables(session: &mut Session) -> Result<()> {
    let db = session.db().await?;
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

    let rows = db
        .conn
        .query_all(Statement::from_string(backend, sql))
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

fn is_production() -> bool {
    syathir_core::is_production()
}

fn strip_sql_comments_for_guard(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            out.push(' ');
            continue;
        }
        if bytes[i] == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        let ch = sql[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_read_only(sql: &str) -> bool {
    let body = sql.trim().trim_end_matches(';');
    if body.contains(';') {
        return false;
    }
    let stripped = strip_sql_comments_for_guard(body);
    let norm_upper = stripped
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase();
    if norm_upper.contains(" INTO ") {
        return false;
    }
    classify_statement(&stripped) == QueryIntent::Read
}

fn returns_rows(sql: &str) -> bool {
    let upper = sql.trim_start().to_ascii_uppercase();
    upper.starts_with("SELECT")
        || upper.starts_with("SHOW")
        || upper.starts_with("EXPLAIN")
        || upper.starts_with("DESCRIBE")
        || upper.starts_with("PRAGMA")
        || upper.starts_with("WITH")
        || upper.starts_with("VALUES")
        || upper.contains(" RETURNING ")
}

async fn execute_sql(session: &mut Session, query: &str) -> Result<()> {
    let read_only = is_read_only(query);
    if !read_only && is_production() && !session.allow_write {
        if !session.interactive {
            bail!("refusing to run a write statement with APP_ENV=production (pass --allow-write to override)");
        }
        print!("\x1b[1;33mAPP_ENV=production: execute write statement? [y/N] \x1b[0m");
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().lock().read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            println!("Aborted.");
            return Ok(());
        }
    }

    let db = session.db().await?;
    let backend = db.conn.get_database_backend();
    let stmt = Statement::from_string(backend, query.trim().trim_end_matches(';'));

    if read_only || returns_rows(query) {
        let rows = db
            .conn
            .query_all(stmt)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        if rows.is_empty() {
            println!("(0 rows returned)");
            return Ok(());
        }
        let columns = rows[0].column_names();
        println!("{}", columns.join(" | "));
        println!("{}", "-".repeat(columns.join(" | ").len().max(3)));
        for row in rows.iter().take(MAX_ROWS) {
            let cells: Vec<String> = (0..columns.len()).map(|i| render_cell(row, i)).collect();
            println!("{}", cells.join(" | "));
        }
        if rows.len() > MAX_ROWS {
            println!("... and {} more rows.", rows.len() - MAX_ROWS);
        }
        println!("({} row(s))", rows.len());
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

fn render_cell(row: &syathir_orm::QueryResult, idx: usize) -> String {
    macro_rules! try_type {
        ($t:ty) => {
            if let Ok(v) = row.try_get_by_index::<Option<$t>>(idx) {
                return v.map(|v| v.to_string()).unwrap_or_else(|| "NULL".into());
            }
        };
    }
    try_type!(String);
    try_type!(i64);
    try_type!(i32);
    try_type!(f64);
    try_type!(bool);
    try_type!(chrono::NaiveDateTime);
    try_type!(chrono::DateTime<chrono::Utc>);
    if let Ok(v) = row.try_get_by_index::<Option<Vec<u8>>>(idx) {
        return v
            .map(|b| format!("<{} bytes>", b.len()))
            .unwrap_or_else(|| "NULL".into());
    }
    "<unsupported type>".into()
}

async fn inspect_health(session: &mut Session) -> Result<()> {
    println!("Inspecting environment health...");
    match resolve_database_url(&session.app_root) {
        Ok(url) => {
            println!("Database URL: {}", mask_url(&url));
            match session.db().await {
                Ok(db) => {
                    let backend = db.conn.get_database_backend();
                    match db
                        .conn
                        .execute(Statement::from_string(backend, "SELECT 1"))
                        .await
                    {
                        Ok(_) => println!("Connection:   \x1b[1;32mHealthy (SELECT 1 ok)\x1b[0m"),
                        Err(e) => println!("Connection:   \x1b[1;31mFailed ({e})\x1b[0m"),
                    }
                    println!("Backend:      {backend:?}");
                }
                Err(e) => println!("Connection:   \x1b[1;31mFailed ({e})\x1b[0m"),
            }
        }
        Err(e) => println!("Database URL: \x1b[1;33mNot configured ({e})\x1b[0m"),
    }

    let schema_file = session.app_root.join("schema.syathir");
    if schema_file.exists() {
        println!("Schema file:  Present ({})", schema_file.display());
    } else {
        println!("Schema file:  Not found");
    }
    println!(
        "Environment:  {}",
        std::env::var("APP_ENV").unwrap_or_else(|_| "(APP_ENV unset)".into())
    );

    Ok(())
}

async fn inspect_audit_logs(session: &mut Session, limit: u64) -> Result<()> {
    let db = session.db().await?;
    let backend = db.conn.get_database_backend();

    let sql = match backend {
        DatabaseBackend::Postgres => format!(
            "SELECT id, actor_id, actor_ip, action, auditable_type, auditable_id, old_values::text, new_values::text, created_at::text FROM syathir_audit_logs ORDER BY id DESC LIMIT {limit}"
        ),
        DatabaseBackend::MySql => format!(
            "SELECT id, actor_id, actor_ip, action, auditable_type, auditable_id, CAST(old_values AS CHAR) AS old_values, CAST(new_values AS CHAR) AS new_values, CAST(created_at AS CHAR) AS created_at FROM syathir_audit_logs ORDER BY id DESC LIMIT {limit}"
        ),
        DatabaseBackend::Sqlite => format!(
            "SELECT id, actor_id, actor_ip, action, auditable_type, auditable_id, old_values, new_values, created_at FROM syathir_audit_logs ORDER BY id DESC LIMIT {limit}"
        ),
    };

    let results = db
        .conn
        .query_all(Statement::from_string(backend, sql))
        .await
        .and_then(|rows| {
            rows.iter()
                .map(|r| AuditLog::from_query_result(r, ""))
                .collect::<Result<Vec<AuditLog>, _>>()
        });

    match results {
        Ok(logs) if logs.is_empty() => {
            println!("No audit log records found in 'syathir_audit_logs'.")
        }
        Ok(logs) => {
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
        Err(e) => println!(
            "Could not query 'syathir_audit_logs' table ({e}). Ensure AuditLogger::ensure_table has run."
        ),
    }

    Ok(())
}

fn mask_url(url: &str) -> String {
    let mut masked = if let Some(scheme_end) = url.find("://").map(|i| i + 3) {
        let authority_end = url[scheme_end..]
            .find(['/', '?', '#'])
            .map(|i| scheme_end + i)
            .unwrap_or(url.len());
        if let Some(at) = url[scheme_end..authority_end]
            .rfind('@')
            .map(|i| scheme_end + i)
        {
            match url[scheme_end..at].find(':').map(|i| scheme_end + i) {
                Some(colon) => format!("{}:********{}", &url[..colon], &url[at..]),
                None => url.to_string(),
            }
        } else {
            url.to_string()
        }
    } else {
        url.to_string()
    };

    if let Some(q_idx) = masked.find('?') {
        let (base, rest) = masked.split_at(q_idx + 1);
        let (query, frag) = match rest.find('#') {
            Some(f_idx) => (&rest[..f_idx], &rest[f_idx..]),
            None => (rest, ""),
        };
        let redacted_query: Vec<String> = query
            .split('&')
            .map(|pair| {
                if let Some((k, _)) = pair.split_once('=') {
                    if matches!(
                        k.to_ascii_lowercase().as_str(),
                        "password"
                            | "pass"
                            | "pwd"
                            | "token"
                            | "access_token"
                            | "auth"
                            | "secret"
                            | "api_key"
                            | "apikey"
                    ) {
                        return format!("{k}=********");
                    }
                }
                pair.to_string()
            })
            .collect();
        masked = format!("{base}{}{frag}", redacted_query.join("&"));
    }

    masked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_url_hides_password_only() {
        assert_eq!(
            mask_url("postgres://app:s3cr3t@db:5432/app"),
            "postgres://app:********@db:5432/app"
        );

        assert_eq!(
            mask_url("postgres://app:p@ss@db/app"),
            "postgres://app:********@db/app"
        );
        assert_eq!(mask_url("postgres://app@db/app"), "postgres://app@db/app");
        assert_eq!(
            mask_url("sqlite://data.db?mode=rwc"),
            "sqlite://data.db?mode=rwc"
        );
        assert_eq!(mask_url("sqlite::memory:"), "sqlite::memory:");
    }

    #[test]
    fn mask_url_redacts_sensitive_query_params() {
        assert_eq!(
            mask_url("postgres://app@db:5432/app?password=s3cr3t&sslmode=require"),
            "postgres://app@db:5432/app?password=********&sslmode=require"
        );
        assert_eq!(
            mask_url("postgres://app:pw@db:5432/app?mode=rwc&password=s3cr3t&token=tok123#frag"),
            "postgres://app:********@db:5432/app?mode=rwc&password=********&token=********#frag"
        );
        assert_eq!(
            mask_url("https://api.example.com/v1?TOKEN=abc&api_key=xyz&ok=1"),
            "https://api.example.com/v1?TOKEN=********&api_key=********&ok=1"
        );
    }

    #[test]
    fn parse_commands() {
        assert_eq!(parse_command("audit 5"), Command::Audit(5));
        assert_eq!(parse_command("audit"), Command::Audit(10));
        assert_eq!(parse_command("audit 999999"), Command::Audit(1000));
        assert_eq!(parse_command("sql   SELECT 1"), Command::Sql("SELECT 1"));
        assert_eq!(parse_command("sql"), Command::Sql(""));
        assert_eq!(
            parse_command("select * from users"),
            Command::Sql("select * from users")
        );
        assert_eq!(
            parse_command("with x as (select 1) select * from x"),
            Command::Sql("with x as (select 1) select * from x")
        );
        assert_eq!(parse_command("route:list"), Command::Routes);
        assert_eq!(parse_command("frobnicate"), Command::Unknown("frobnicate"));
    }

    #[test]
    fn read_only_classification_is_conservative() {
        assert!(is_read_only("SELECT * FROM users"));
        assert!(is_read_only("select 1;"));
        assert!(is_read_only("EXPLAIN SELECT 1"));
        assert!(!is_read_only("SELECT 1; DELETE FROM users"));
        assert!(!is_read_only("SELECT * INTO backup FROM users"));
        assert!(!is_read_only("SELECT * FROM users FOR UPDATE"));
        assert!(!is_read_only(
            "WITH d AS (DELETE FROM users RETURNING *) SELECT * FROM d"
        ));
        assert!(!is_read_only("PRAGMA journal_mode = DELETE"));
        assert!(!is_read_only("DELETE FROM users"));
    }

    #[tokio::test]
    async fn sql_renders_null_and_mixed_columns() {
        let db = Db::connect("sqlite::memory:").await.unwrap();
        let rows = db
            .conn
            .query_all(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT 1 AS a, NULL AS b, 'x' AS c, 2.5 AS d",
            ))
            .await
            .unwrap();
        let row = &rows[0];
        assert_eq!(row.column_names(), vec!["a", "b", "c", "d"]);
        let cells: Vec<String> = (0..4).map(|i| render_cell(row, i)).collect();
        assert_eq!(cells, vec!["1", "NULL", "x", "2.5"]);
    }
}
