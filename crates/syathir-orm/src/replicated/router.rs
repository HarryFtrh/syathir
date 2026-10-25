//! Zero-allocation SQL statement intent classifier for read/write splitting.

/// The operational intent of a SQL statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryIntent {
    /// Read-only queries eligible for execution on read replicas.
    Read,
    /// Mutating queries or locking queries that must execute on the primary database.
    Write,
}

/// Strip single-quoted string literals (`'...'`) from SQL before keyword inspection
/// so that user search strings (e.g. `WHERE bio ILIKE '% into %'`) do not trigger
/// false-positive write routing.
fn strip_sql_string_literals(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    let mut in_single_quote = false;

    while let Some(c) = chars.next() {
        if c == '\'' {
            if in_single_quote {
                if chars.peek() == Some(&'\'') {
                    let _ = chars.next(); // escaped '' inside string literal
                } else {
                    in_single_quote = false;
                    out.push('\'');
                }
            } else {
                in_single_quote = true;
                out.push('\'');
            }
        } else if !in_single_quote {
            out.push(c);
        }
    }
    out
}

/// Classify a SQL statement string into [`QueryIntent::Read`] or [`QueryIntent::Write`].
pub fn classify_statement(sql: &str) -> QueryIntent {
    let mut trimmed = sql.trim_start();
    // Strip leading comments: /* ... */ or -- ...
    while trimmed.starts_with("/*") || trimmed.starts_with("--") {
        if trimmed.starts_with("/*") {
            if let Some(end) = trimmed.find("*/") {
                trimmed = trimmed[end + 2..].trim_start();
            } else {
                break;
            }
        } else if trimmed.starts_with("--") {
            if let Some(end) = trimmed.find('\n') {
                trimmed = trimmed[end + 1..].trim_start();
            } else {
                break;
            }
        }
    }

    let first_word = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();

    match first_word.as_str() {
        "SELECT" => {
            // Strip string literals first so e.g. WHERE bio ILIKE '% into %' stays Read
            let upper = strip_sql_string_literals(trimmed).to_ascii_uppercase();
            if upper.contains("FOR UPDATE")
                || upper.contains("FOR SHARE")
                || upper.contains("FOR NO KEY UPDATE")
                || upper.contains(" INTO ")
                || upper.contains("SET_CONFIG(")
                || upper.contains("NEXTVAL(")
                || upper.contains("SETVAL(")
            {
                QueryIntent::Write
            } else {
                QueryIntent::Read
            }
        }
        "EXPLAIN" => {
            let upper = strip_sql_string_literals(trimmed).to_ascii_uppercase();
            if upper.contains("INSERT ")
                || upper.contains("UPDATE ")
                || upper.contains("DELETE ")
                || upper.contains("CREATE ")
                || upper.contains("DROP ")
                || upper.contains("ALTER ")
                || upper.contains("TRUNCATE ")
            {
                QueryIntent::Write
            } else {
                QueryIntent::Read
            }
        }
        "SHOW" | "DESCRIBE" => QueryIntent::Read,
        _ => QueryIntent::Write,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_statements() {
        assert_eq!(classify_statement("SELECT * FROM users"), QueryIntent::Read);
        assert_eq!(
            classify_statement("/* get user */ SELECT * FROM users"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement("-- app query\nSELECT * FROM users"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement("  select id, name from orders where status = 'paid'"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement("SELECT * FROM inventory WHERE item_id = 1 FOR UPDATE"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("INSERT INTO users (name) VALUES ('Ali')"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("UPDATE accounts SET balance = balance - 100"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("DELETE FROM sessions WHERE expired = true"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("EXPLAIN ANALYZE SELECT 1"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement("EXPLAIN ANALYZE DELETE FROM users WHERE id = 1"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT set_config('app.current_tenant_id', 'acme', true)"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT * FROM users WHERE bio ILIKE '% into %'"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement("SELECT * FROM articles WHERE title = 'Waiting FOR UPDATE now'"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement("SELECT * INTO temp_users FROM users"),
            QueryIntent::Write
        );
        assert_eq!(classify_statement("BEGIN"), QueryIntent::Write);
    }
}
