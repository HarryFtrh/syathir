use super::Db;
use crate::driver::DatabaseBackend;
use std::time::Duration;
use syathir_core::{Result, SyathirError};

/// Enumeration of `Backend` variants for manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
    MySql,
}

impl Backend {
    pub fn try_from_url(url: &str) -> Result<Self> {
        let lower = url.trim().to_ascii_lowercase();
        if lower.starts_with("postgres://") || lower.starts_with("postgresql://") {
            Ok(Self::Postgres)
        } else if lower.starts_with("mysql://") || lower.starts_with("mariadb://") {
            Ok(Self::MySql)
        } else if lower.starts_with("sqlite:") || lower == ":memory:" {
            Ok(Self::Sqlite)
        } else {
            let scheme = lower.split("://").next().unwrap_or("<missing>");
            Err(SyathirError::Config(format!(
                "Unsupported database URL scheme '{scheme}'. Expected postgres://, mysql://, or sqlite:"
            )))
        }
    }

    pub fn from_url(url: &str) -> Self {
        Self::try_from_url(url).unwrap_or_else(|_| {
            let lower = url.trim().to_ascii_lowercase();
            if lower.starts_with("postgres") {
                Self::Postgres
            } else if lower.starts_with("mysql") {
                Self::MySql
            } else {
                Self::Sqlite
            }
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::MySql => "mysql",
        }
    }

    pub fn is_enabled(self) -> bool {
        match self {
            Self::Sqlite => cfg!(feature = "sqlite"),
            Self::Postgres => cfg!(feature = "postgres"),
            Self::MySql => cfg!(feature = "mysql"),
        }
    }
}

impl From<DatabaseBackend> for Backend {
    fn from(value: DatabaseBackend) -> Self {
        match value {
            DatabaseBackend::Postgres => Self::Postgres,
            DatabaseBackend::MySql => Self::MySql,
            DatabaseBackend::Sqlite => Self::Sqlite,
        }
    }
}

/// Format a 1-based positional SQL parameter placeholder for the target backend.
pub fn sql_placeholder(backend: impl Into<Backend>, idx: usize) -> String {
    match backend.into() {
        Backend::Postgres => format!("${idx}"),
        Backend::MySql | Backend::Sqlite => "?".to_string(),
    }
}

/// Rewrite `?` positional SQL placeholders (outside quoted strings, quoted identifiers,
/// comments, dollar-quoted literals, and PostgreSQL JSONB `?|` / `?&` / `\?` operators)
/// into PostgreSQL `$1, $2, ...` placeholders; returns `Cow::Borrowed(sql)` with zero
/// allocation on SQLite and MySQL.
pub fn rewrite_placeholders(backend: impl Into<Backend>, sql: &str) -> std::borrow::Cow<'_, str> {
    if backend.into() != Backend::Postgres || !sql.contains('?') {
        return std::borrow::Cow::Borrowed(sql);
    }
    let mut idx = 1usize;
    std::borrow::Cow::Owned(crate::query_builder::types::rewrite_raw_placeholders(
        sql,
        DatabaseBackend::Postgres,
        &mut idx,
    ))
}

/// Named multi-database connection pool registry (e.g. `"default"`, `"reporting"`, `"billing"`).
#[derive(Clone)]
pub struct DbManager {
    connections: std::sync::Arc<std::collections::HashMap<String, Db>>,
    default_name: String,
}

impl Default for DbManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DbManager {
    pub fn new() -> Self {
        Self {
            connections: std::sync::Arc::new(std::collections::HashMap::new()),
            default_name: "default".to_string(),
        }
    }

    pub fn with_default(mut self, name: impl Into<String>, db: Db) -> Self {
        let name = name.into();
        self.default_name.clone_from(&name);
        self.register(name, db)
    }

    pub fn register(mut self, name: impl Into<String>, db: Db) -> Self {
        let mut map = (*self.connections).clone();
        map.insert(name.into(), db);
        self.connections = std::sync::Arc::new(map);
        self
    }

    pub fn connection(&self, name: &str) -> Result<&Db> {
        self.connections.get(name).ok_or_else(|| {
            SyathirError::Config(format!(
                "Database connection `{name}` is not registered in DbManager"
            ))
        })
    }

    pub fn default_connection(&self) -> Result<&Db> {
        self.connection(&self.default_name)
    }

    pub fn names(&self) -> Vec<&str> {
        self.connections.keys().map(String::as_str).collect()
    }
}

pub(super) fn ensure_driver(url: &str) -> Result<()> {
    let backend = Backend::from_url(url);
    if backend.is_enabled() {
        return Ok(());
    }
    Err(SyathirError::Config(format!(
        "DATABASE_URL uses `{backend}` but this build of syathir-orm was compiled without that driver. \
         Enable Cargo feature `{feat}` (or `full`). URL prefix hint: {hint}",
        backend = backend.as_str(),
        feat = backend.as_str(),
        hint = match backend {
            Backend::Sqlite => "sqlite:… / sqlite::memory:",
            Backend::Postgres => "postgres://…",
            Backend::MySql => "mysql://…",
        }
    )))
}

pub fn is_retryable_tx_error(err: &SyathirError) -> bool {
    let msg = match err {
        SyathirError::Database(m) => m.to_ascii_lowercase(),
        other => other.to_string().to_ascii_lowercase(),
    };
    const MARKERS: &[&str] = &[
        "40p01",
        "40001",
        "deadlock",
        "could not serialize access",
        "serialization failure",
        "1213",
        "1205",
        "lock wait timeout",
        "database is locked",
        "database table is locked",
        "sqlite_busy",
    ];
    MARKERS.iter().any(|m| msg.contains(m))
}

pub(crate) fn retry_backoff_delay(base: Duration, attempt: u32) -> Duration {
    let exp = base.saturating_mul(1u32 << attempt.saturating_sub(1).min(10));
    let capped = exp.min(Duration::from_secs(5));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let jitter_ms = (capped.as_millis() as u64 / 2).max(1);
    capped + Duration::from_millis(nanos as u64 % jitter_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    #[test]
    fn rewrite_placeholders_preserves_comments_quotes_dollar_quotes_and_jsonb_ops() {
        let sql = concat!(
            "-- line comment with ?\n",
            "/* outer /* nested ? */ still comment ? */ ",
            "SELECT \"col?\"\"name\" FROM t ",
            "WHERE note = 'what''s ?' ",
            "AND body = $$dollar ? body$$ ",
            "AND tagged = $tag$tagged ? body$tag$ ",
            "AND data ?| ? ",
            "AND data ?& ? ",
            "AND data \\? ? ",
            "AND id = ?"
        );
        let rewritten = rewrite_placeholders(Backend::Postgres, sql);
        assert_eq!(
            rewritten.as_ref(),
            concat!(
                "-- line comment with ?\n",
                "/* outer /* nested ? */ still comment ? */ ",
                "SELECT \"col?\"\"name\" FROM t ",
                "WHERE note = 'what''s ?' ",
                "AND body = $$dollar ? body$$ ",
                "AND tagged = $tag$tagged ? body$tag$ ",
                "AND data ?| $1 ",
                "AND data ?& $2 ",
                "AND data ? $3 ",
                "AND id = $4"
            )
        );

        assert!(matches!(
            rewrite_placeholders(Backend::Sqlite, "SELECT * FROM t WHERE id = ?"),
            Cow::Borrowed(_)
        ));
        assert!(matches!(
            rewrite_placeholders(Backend::MySql, "SELECT * FROM t WHERE id = ?"),
            Cow::Borrowed(_)
        ));
    }
}
