#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryIntent {

    Read,

    Write,
}

fn strip_sql_string_literals(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    let mut in_single_quote = false;

    while let Some(c) = chars.next() {
        if in_single_quote {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    let _ = chars.next();
                } else {
                    in_single_quote = false;
                    out.push('\'');
                }
            }
            continue;
        }

        if c == '"' {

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
        } else if c == '`' {

            out.push(' ');
            while let Some(nc) = chars.next() {
                if nc == '`' {
                    if chars.peek() == Some(&'`') {
                        let _ = chars.next();
                    } else {
                        break;
                    }
                }
            }
        } else if c == '$' {

            let mut lookahead = chars.clone();
            let mut tag = String::new();
            let mut is_dollar_quote = false;
            if lookahead.peek() == Some(&'$') {
                let _ = lookahead.next();
                is_dollar_quote = true;
            } else if lookahead
                .peek()
                .is_some_and(|ch| ch.is_ascii_alphabetic() || *ch == '_')
            {
                while let Some(&ch) = lookahead.peek() {
                    if ch.is_ascii_alphanumeric() || ch == '_' {
                        tag.push(ch);
                        let _ = lookahead.next();
                    } else {
                        break;
                    }
                }
                if lookahead.peek() == Some(&'$') {
                    let _ = lookahead.next();
                    is_dollar_quote = true;
                }
            }

            if is_dollar_quote {
                chars = lookahead;
                out.push(' ');
                while let Some(nc) = chars.next() {
                    if nc == '$' {
                        let mut close = chars.clone();
                        let mut matched = true;
                        for expected in tag.chars() {
                            if close.next() != Some(expected) {
                                matched = false;
                                break;
                            }
                        }
                        if matched && close.next() == Some('$') {
                            chars = close;
                            break;
                        }
                    }
                }
            } else {
                out.push('$');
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

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn has_mutating_select_function(upper_collapsed: &str) -> bool {
    upper_collapsed.contains("FOR UPDATE")
        || upper_collapsed.contains("FOR SHARE")
        || upper_collapsed.contains("FOR NO KEY UPDATE")
        || upper_collapsed.contains("FOR KEY SHARE")
        || upper_collapsed.contains("LOCK IN SHARE MODE")
        || upper_collapsed.contains(" INTO ")
        || upper_collapsed.contains("SET_CONFIG(")
        || upper_collapsed.contains("SET_CONFIG (")
        || upper_collapsed.contains("NEXTVAL(")
        || upper_collapsed.contains("NEXTVAL (")
        || upper_collapsed.contains("SETVAL(")
        || upper_collapsed.contains("SETVAL (")
        || upper_collapsed.contains("PG_ADVISORY_LOCK")
        || upper_collapsed.contains("PG_TRY_ADVISORY_LOCK")
        || upper_collapsed.contains("PG_ADVISORY_XACT_LOCK")
        || upper_collapsed.contains("PG_TRY_ADVISORY_XACT_LOCK")
        || upper_collapsed.contains("PG_NOTIFY")
        || upper_collapsed.contains("CURRVAL")
        || upper_collapsed.contains("LASTVAL")
}

fn has_multiple_statements(stripped: &str) -> bool {
    let trimmed = stripped.trim_end();
    let without_trailing_semi = trimmed.trim_end_matches(';').trim_end();
    without_trailing_semi.contains(';')
}

pub fn classify_statement(sql: &str) -> QueryIntent {
    let mut trimmed = sql.trim_start();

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
        "SELECT" | "WITH" | "EXPLAIN" | "SHOW" | "DESCRIBE" => {

            let stripped = strip_sql_string_literals(trimmed);
            if has_multiple_statements(&stripped) {
                return QueryIntent::Write;
            }
            let upper_collapsed = collapse_ws(&stripped).to_ascii_uppercase();
            match first_word.as_str() {
                "SELECT" => {
                    if has_mutating_select_function(&upper_collapsed) {
                        QueryIntent::Write
                    } else {
                        QueryIntent::Read
                    }
                }
                "WITH" => {
                    if has_mutating_select_function(&upper_collapsed) {
                        return QueryIntent::Write;
                    }
                    let mut has_select = false;
                    for token in
                        upper_collapsed.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    {
                        match token {
                            "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "CREATE" | "ALTER"
                            | "DROP" | "TRUNCATE" | "REPLACE" => return QueryIntent::Write,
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
                    if has_mutating_select_function(&upper_collapsed)
                        || upper_collapsed.contains("INSERT ")
                        || upper_collapsed.contains("UPDATE ")
                        || upper_collapsed.contains("DELETE ")
                        || upper_collapsed.contains("CREATE ")
                        || upper_collapsed.contains("DROP ")
                        || upper_collapsed.contains("ALTER ")
                        || upper_collapsed.contains("TRUNCATE ")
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

        assert_eq!(
            classify_statement("SELECT `a'b`, `FOR UPDATE` FROM `users`"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement("SELECT $$hello 'world' FOR UPDATE; DELETE FROM users$$"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement("SELECT $tag$hello FOR UPDATE; DROP TABLE x$tag$"),
            QueryIntent::Read
        );

        assert_eq!(
            classify_statement("SELECT * FROM users WHERE id = $1 FOR UPDATE"),
            QueryIntent::Write
        );

        assert_eq!(
            classify_statement("SELECT set_config ('app.tenant', 'acme', true)"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT nextval\n('users_id_seq')"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT setval   ('users_id_seq', 10)"),
            QueryIntent::Write
        );

        assert_eq!(
            classify_statement("WITH c AS (SELECT 1) SELECT * FROM c; DELETE FROM users"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("WITH c AS (SELECT 1) SELECT * FROM c FOR\nUPDATE"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("EXPLAIN\nDELETE\nFROM users WHERE id = 1"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("EXPLAIN SELECT 1; DROP TABLE users"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SHOW TABLES; DROP TABLE users"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("DESCRIBE users; UPDATE users SET a = 1"),
            QueryIntent::Write
        );
        assert_eq!(classify_statement("SHOW TABLES"), QueryIntent::Read);
        assert_eq!(classify_statement("DESCRIBE users"), QueryIntent::Read);
    }
}
