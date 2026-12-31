use std::time::Duration;

/// Configuration options for `DbOptions` in options.
#[derive(Debug, Clone)]
pub struct DbOptions {
    pub max_connections: u32,
    pub min_connections: u32,
    pub connect_timeout: Duration,
    pub idle_timeout: Option<Duration>,
    pub max_lifetime: Option<Duration>,
    pub sqlx_logging: bool,
    pub sqlite_foreign_keys: bool,
    pub sqlite_busy_timeout: Duration,
    pub sqlite_wal: bool,
}

pub const DEFAULT_DB_MAX_CONNECTIONS: u32 = syathir_core::config::DEFAULT_DB_MAX_CONNECTIONS;
pub const DEFAULT_DB_MIN_CONNECTIONS: u32 = syathir_core::config::DEFAULT_DB_MIN_CONNECTIONS;

pub const DEFAULT_CONNECT_TIMEOUT: Duration =
    Duration::from_secs(syathir_core::config::DEFAULT_DB_CONNECT_TIMEOUT_SECS);

pub const DEFAULT_IDLE_TIMEOUT: Duration =
    Duration::from_secs(syathir_core::config::DEFAULT_DB_IDLE_TIMEOUT_SECS);

pub const DEFAULT_MAX_LIFETIME: Duration =
    Duration::from_secs(syathir_core::config::DEFAULT_DB_MAX_LIFETIME_SECS);

impl Default for DbOptions {
    fn default() -> Self {
        Self {
            max_connections: DEFAULT_DB_MAX_CONNECTIONS,
            min_connections: DEFAULT_DB_MIN_CONNECTIONS,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            idle_timeout: Some(DEFAULT_IDLE_TIMEOUT),
            max_lifetime: Some(DEFAULT_MAX_LIFETIME),
            sqlx_logging: syathir_core::env_bool("DB_LOGGING", false),
            sqlite_foreign_keys: syathir_core::env_bool("DB_SQLITE_FOREIGN_KEYS", true),
            sqlite_busy_timeout: Duration::from_secs(
                syathir_core::env_parse(
                    "DB_SQLITE_BUSY_TIMEOUT_SECS",
                    syathir_core::config::DEFAULT_SQLITE_BUSY_TIMEOUT_SECS,
                )
                .unwrap_or(syathir_core::config::DEFAULT_SQLITE_BUSY_TIMEOUT_SECS),
            ),
            sqlite_wal: !syathir_core::env_or(
                "DB_SQLITE_JOURNAL_MODE",
                syathir_core::config::DEFAULT_SQLITE_JOURNAL_MODE,
            )
            .eq_ignore_ascii_case("delete"),
        }
    }
}

impl DbOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn max_connections(mut self, n: u32) -> Self {
        self.max_connections = n;
        self
    }

    pub fn min_connections(mut self, n: u32) -> Self {
        self.min_connections = n;
        self
    }

    pub fn connect_timeout(mut self, d: Duration) -> Self {
        self.connect_timeout = d;
        self
    }

    pub fn idle_timeout(mut self, d: Option<Duration>) -> Self {
        self.idle_timeout = d;
        self
    }

    pub fn max_lifetime(mut self, d: Option<Duration>) -> Self {
        self.max_lifetime = d;
        self
    }

    pub fn sqlite_foreign_keys(mut self, on: bool) -> Self {
        self.sqlite_foreign_keys = on;
        self
    }

    pub fn sqlite_busy_timeout(mut self, d: Duration) -> Self {
        self.sqlite_busy_timeout = d;
        self
    }

    pub fn sqlite_wal(mut self, on: bool) -> Self {
        self.sqlite_wal = on;
        self
    }

    pub fn sqlx_logging(mut self, on: bool) -> Self {
        self.sqlx_logging = on;
        self
    }
}

/// SQL transaction isolation levels (PostgreSQL / MySQL / SQLite).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationLevel {
    /// Default PostgreSQL level (`READ COMMITTED`): good for standard OLTP / POS writes with `for_update()`.
    ReadCommitted,
    /// Snapshot Isolation (`REPEATABLE READ`): consistent point-in-time reads across multiple tables (POS shift closing / EOD / financial reports).
    RepeatableRead,
    /// Strictest isolation (`SERIALIZABLE`): prevents write skew across multi-table invariants (use with `transaction_with_options_retry`).
    Serializable,
}

impl IsolationLevel {
    pub fn as_sql(self) -> &'static str {
        match self {
            Self::ReadCommitted => "READ COMMITTED",
            Self::RepeatableRead => "REPEATABLE READ",
            Self::Serializable => "SERIALIZABLE",
        }
    }
}

/// Configuration for starting an isolated or read-only snapshot transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxOptions {
    pub isolation: IsolationLevel,
    pub read_only: bool,
    /// PostgreSQL `DEFERRABLE` hint (only valid with `SERIALIZABLE READ ONLY`; guarantees zero serialization aborts).
    pub deferrable: bool,
    /// Optional PostgreSQL `SET LOCAL lock_timeout` guard (prevents stuck `FOR UPDATE` locks from exhausting the pool).
    pub lock_timeout: Option<Duration>,
    /// Optional PostgreSQL `SET LOCAL statement_timeout` guard (aborts runaway queries inside the transaction).
    pub statement_timeout: Option<Duration>,
}

impl Default for TxOptions {
    fn default() -> Self {
        Self {
            isolation: IsolationLevel::ReadCommitted,
            read_only: false,
            deferrable: false,
            lock_timeout: None,
            statement_timeout: None,
        }
    }
}

impl TxOptions {
    pub fn new(isolation: IsolationLevel) -> Self {
        Self {
            isolation,
            read_only: false,
            deferrable: false,
            lock_timeout: None,
            statement_timeout: None,
        }
    }

    /// Consistent point-in-time snapshot (`REPEATABLE READ READ ONLY`) for reports, shift closing, and audits.
    pub fn snapshot() -> Self {
        Self {
            isolation: IsolationLevel::RepeatableRead,
            read_only: true,
            deferrable: false,
            lock_timeout: None,
            statement_timeout: None,
        }
    }

    /// Strict `SERIALIZABLE READ WRITE` transaction for complex financial/inventory invariants.
    pub fn serializable() -> Self {
        Self {
            isolation: IsolationLevel::Serializable,
            read_only: false,
            deferrable: false,
            lock_timeout: None,
            statement_timeout: None,
        }
    }

    /// PostgreSQL `SERIALIZABLE READ ONLY DEFERRABLE` snapshot for zero-abort analytical/EOD closing queries.
    pub fn serializable_read_only() -> Self {
        Self {
            isolation: IsolationLevel::Serializable,
            read_only: true,
            deferrable: true,
            lock_timeout: None,
            statement_timeout: None,
        }
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    pub fn deferrable(mut self, deferrable: bool) -> Self {
        self.deferrable = deferrable;
        self
    }

    /// Set PostgreSQL `SET LOCAL lock_timeout` for this transaction.
    pub fn lock_timeout(mut self, timeout: Duration) -> Self {
        self.lock_timeout = Some(timeout);
        self
    }

    /// Set PostgreSQL `SET LOCAL statement_timeout` for this transaction.
    pub fn statement_timeout(mut self, timeout: Duration) -> Self {
        self.statement_timeout = Some(timeout);
        self
    }

    /// Render the PostgreSQL `SET TRANSACTION ...` statement for these options.
    pub fn postgres_set_transaction_sql(self) -> String {
        let access = if self.read_only {
            "READ ONLY"
        } else {
            "READ WRITE"
        };
        if self.deferrable && self.read_only && self.isolation == IsolationLevel::Serializable {
            format!(
                "SET TRANSACTION ISOLATION LEVEL {} {access} DEFERRABLE",
                self.isolation.as_sql()
            )
        } else {
            format!(
                "SET TRANSACTION ISOLATION LEVEL {} {access}",
                self.isolation.as_sql()
            )
        }
    }

    /// Render optional PostgreSQL `SET LOCAL lock_timeout` / `statement_timeout` statements.
    /// `Duration::ZERO` disables the timeout (`0ms`), while positive sub-millisecond durations
    /// round up to `1ms`.
    pub fn postgres_timeout_sqls(self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(d) = self.lock_timeout {
            let ms = if d.is_zero() { 0 } else { d.as_millis().max(1) };
            out.push(format!("SET LOCAL lock_timeout = '{ms}ms'"));
        }
        if let Some(d) = self.statement_timeout {
            let ms = if d.is_zero() { 0 } else { d.as_millis().max(1) };
            out.push(format!("SET LOCAL statement_timeout = '{ms}ms'"));
        }
        out
    }

    /// Render the MySQL `SET TRANSACTION ...` statement (applies to the next transaction
    /// started on the same connection).
    pub fn mysql_set_transaction_sql(self) -> String {
        let access = if self.read_only {
            "READ ONLY"
        } else {
            "READ WRITE"
        };
        format!(
            "SET TRANSACTION ISOLATION LEVEL {}, {access}",
            self.isolation.as_sql()
        )
    }

    /// Render optional MySQL session timeout statements (`innodb_lock_wait_timeout` in seconds,
    /// `max_execution_time` in milliseconds).
    pub fn mysql_timeout_sqls(self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(d) = self.lock_timeout {
            let secs = d.as_secs().max(1);
            out.push(format!("SET SESSION innodb_lock_wait_timeout = {secs}"));
        }
        if let Some(d) = self.statement_timeout {
            let ms = if d.is_zero() { 0 } else { d.as_millis().max(1) };
            out.push(format!("SET SESSION max_execution_time = {ms}"));
        }
        out
    }

    /// Render MySQL `SET SESSION ... = DEFAULT` cleanup statements to restore pooled
    /// connection timeout settings before commit/rollback, preventing session poisoning.
    pub fn mysql_reset_timeout_sqls(self) -> Vec<String> {
        let mut out = Vec::new();
        if self.lock_timeout.is_some() {
            out.push("SET SESSION innodb_lock_wait_timeout = DEFAULT".to_string());
        }
        if self.statement_timeout.is_some() {
            out.push("SET SESSION max_execution_time = DEFAULT".to_string());
        }
        out
    }
}
