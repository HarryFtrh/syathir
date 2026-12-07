//! Zero-allocation SQL statement intent classifier for read/write splitting.

/// The operational intent of a SQL statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryIntent {
    /// Read-only queries eligible for execution on read replicas.
    Read,
    /// Mutating queries or locking queries that must execute on the primary database.
    Write,
}

/// Strip single-quoted string literals (`'...'`) and SQL comments (`/* ... */`, `-- ...`)
/// from SQL before keyword inspection so that user search strings or comments
/// (e.g. `WHERE bio ILIKE '% into %'`) do not trigger false-positive write routing.
fn strip_sql_string_literals(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    let mut in_single_quote = false;

    while let Some(c) = chars.next() {
        if in_single_quote {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    let _ = chars.next(); // escaped '' inside string literal
                } else {
                    in_single_quote = false;
                    out.push('\'');
                }
            }
            continue;
        }

        if c == '"' {
            // Skip double-quoted identifier (e.g. "a'b") so embedded single quotes do not desync parser
            out.push(' ');
            while let Some(nc) = chars.next() {
                if nc == '"' {
                    if chars.peek() == Some(&'"') {
                        let _ = chars.next();
                    } else {
                        break;
                    }
                }
            }
        } else if c == '\'' {
            in_single_quote = true;
            out.push('\'');
        } else if c == '/' && chars.peek() == Some(&'*') {
            let _ = chars.next();
            while let Some(nc) = chars.next() {
                if nc == '*' && chars.peek() == Some(&'/') {
                    let _ = chars.next();
                    break;
                }
            }
            out.push(' ');
        } else if c == '-' && chars.peek() == Some(&'-') {
            let _ = chars.next();
            for nc in chars.by_ref() {
                if nc == '\n' {
                    break;
                }
            }
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

fn has_mutating_select_function(upper_collapsed: &str) -> bool {
    upper_collapsed.contains("FOR UPDATE")
        || upper_collapsed.contains("FOR SHARE")
        || upper_collapsed.contains("FOR NO KEY UPDATE")
        || upper_collapsed.contains("FOR KEY SHARE")
        || upper_collapsed.contains(" INTO ")
        || upper_collapsed.contains("SET_CONFIG(")
        || upper_collapsed.contains("NEXTVAL(")
        || upper_collapsed.contains("SETVAL(")
        || upper_collapsed.contains("PG_ADVISORY_LOCK")
        || upper_collapsed.contains("CURRVAL")
        || upper_collapsed.contains("LASTVAL")
}

/// Returns `true` if `stripped` contains a semicolon followed by another non-empty statement
/// (e.g. `SELECT 1; UPDATE users SET ...`).
fn has_multiple_statements(stripped: &str) -> bool {
    let trimmed = stripped.trim_end();
    let without_trailing_semi = trimmed.trim_end_matches(';').trim_end();
    without_trailing_semi.contains(';')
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
            // Strip string literals, double-quoted idents, and comments first so
            // `WHERE bio ILIKE '% into %'` stays Read while `SELECT 1; UPDATE ...` and
            // `FOR\nUPDATE` are classified as Write.
            let stripped = strip_sql_string_literals(trimmed);
            if has_multiple_statements(&stripped) {
                return QueryIntent::Write;
            }
            let upper_collapsed = stripped
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_uppercase();
            if has_mutating_select_function(&upper_collapsed) {
                QueryIntent::Write
            } else {
                QueryIntent::Read
            }
        }
        "WITH" => {
            let upper = strip_sql_string_literals(trimmed).to_ascii_uppercase();
            if has_mutating_select_function(&upper) {
                return QueryIntent::Write;
            }
            let mut has_select = false;
            for token in upper.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                match token {
                    "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "CREATE" | "ALTER" | "DROP"
                    | "TRUNCATE" | "REPLACE" => return QueryIntent::Write,
                    "SELECT" => has_select = true,
                    _ => {}
                }
            }
            if has_select {
                QueryIntent::Read
            } else {
                QueryIntent::Write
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
        assert_eq!(
            classify_statement(
                "WITH recent_orders AS (SELECT * FROM orders WHERE total > 100) SELECT * FROM recent_orders"
            ),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement(
                "WITH purged AS (DELETE FROM sessions WHERE expired = true RETURNING id) SELECT * FROM purged"
            ),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT pg_advisory_lock(42)"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT currval('users_id_seq')"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT lastval()"),
            QueryIntent::Write
        );
    }
}
