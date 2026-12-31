/// Enumeration of `QueryIntent` variants for router.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryIntent {
    Read,

    Write,
}

fn strip_sql_string_literals(sql: &str) -> Option<String> {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    let mut prev_is_ident = false;

    while let Some(c) = chars.next() {
        if (c == 'e' || c == 'E') && !prev_is_ident && chars.peek() == Some(&'\'') {
            // PostgreSQL escape string literal `E'...'` / `e'...'` where `\` escapes the next char.
            let _ = chars.next();
            let mut closed = false;
            while let Some(nc) = chars.next() {
                if nc == '\\' {
                    chars.next()?;
                } else if nc == '\'' {
                    if chars.peek() == Some(&'\'') {
                        let _ = chars.next();
                    } else {
                        closed = true;
                        break;
                    }
                }
            }
            if !closed {
                return None;
            }
            out.push('\'');
            prev_is_ident = false;
        } else if c == '\'' {
            let mut closed = false;
            while let Some(nc) = chars.next() {
                if nc == '\\' {
                    match chars.peek().copied() {
                        Some('\\') => {
                            let _ = chars.next();
                        }
                        // Ambiguous between PostgreSQL (literal backslash closing the string)
                        // and MySQL (backslash-escaped quote keeping the string open).
                        Some('\'') | None => return None,
                        Some(_) => {}
                    }
                } else if nc == '\'' {
                    if chars.peek() == Some(&'\'') {
                        let _ = chars.next();
                    } else {
                        closed = true;
                        break;
                    }
                }
            }
            if !closed {
                return None;
            }
            out.push('\'');
            prev_is_ident = false;
        } else if c == '"' {
            let mut closed = false;
            out.push(' ');
            while let Some(nc) = chars.next() {
                if nc == '\\' {
                    match chars.peek().copied() {
                        Some('\\') => {
                            let _ = chars.next();
                        }
                        Some('"') | None => return None,
                        Some(_) => {}
                    }
                } else if nc == '"' {
                    if chars.peek() == Some(&'"') {
                        let _ = chars.next();
                    } else {
                        closed = true;
                        break;
                    }
                }
            }
            if !closed {
                return None;
            }
            prev_is_ident = false;
        } else if c == '`' {
            let mut closed = false;
            out.push(' ');
            while let Some(nc) = chars.next() {
                if nc == '`' {
                    if chars.peek() == Some(&'`') {
                        let _ = chars.next();
                    } else {
                        closed = true;
                        break;
                    }
                }
            }
            if !closed {
                return None;
            }
            prev_is_ident = false;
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
                let mut closed = false;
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
                            closed = true;
                            break;
                        }
                    }
                }
                if !closed {
                    return None;
                }
                prev_is_ident = false;
            } else {
                out.push('$');
                prev_is_ident = true;
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            let _ = chars.next();
            if chars.peek() == Some(&'!') {
                // MySQL conditional/executable comment — route conservatively to primary.
                return None;
            }
            let mut depth = 1usize;
            while let Some(nc) = chars.next() {
                if nc == '/' && chars.peek() == Some(&'*') {
                    let _ = chars.next();
                    if chars.peek() == Some(&'!') {
                        return None;
                    }
                    depth += 1;
                } else if nc == '*' && chars.peek() == Some(&'/') {
                    let _ = chars.next();
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            if depth != 0 {
                return None;
            }
            out.push(' ');
            prev_is_ident = false;
        } else if c == '-' && chars.peek() == Some(&'-') {
            let _ = chars.next();
            for nc in chars.by_ref() {
                if nc == '\n' {
                    break;
                }
            }
            out.push(' ');
            prev_is_ident = false;
        } else {
            out.push(c);
            prev_is_ident = c.is_ascii_alphanumeric() || c == '_';
        }
    }
    Some(out)
}

fn skip_leading_comments(sql: &str) -> Option<&str> {
    let mut trimmed = sql.trim_start();
    while trimmed.starts_with("/*") || trimmed.starts_with("--") {
        if trimmed.starts_with("/*") {
            let bytes = trimmed.as_bytes();
            let mut i = 0;
            let mut depth = 0usize;
            let mut closed = false;
            while i < bytes.len() {
                if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    if i + 2 < bytes.len() && bytes[i + 2] == b'!' {
                        return None;
                    }
                    depth += 1;
                    i += 2;
                } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        trimmed = trimmed[i..].trim_start();
                        closed = true;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            if !closed {
                return None;
            }
        } else if trimmed.starts_with("--") {
            if let Some(end) = trimmed.find('\n') {
                trimmed = trimmed[end + 1..].trim_start();
            } else {
                return Some("");
            }
        }
    }
    Some(trimmed)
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
    let Some(trimmed) = skip_leading_comments(sql) else {
        return QueryIntent::Write;
    };

    let first_word = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();

    match first_word.as_str() {
        "SELECT" | "WITH" | "EXPLAIN" | "SHOW" | "DESCRIBE" => {
            let Some(stripped) = strip_sql_string_literals(trimmed) else {
                return QueryIntent::Write;
            };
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
                    if has_mutating_select_function(&upper_collapsed) {
                        return QueryIntent::Write;
                    }
                    for token in
                        upper_collapsed.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    {
                        if matches!(
                            token,
                            "INSERT"
                                | "UPDATE"
                                | "DELETE"
                                | "MERGE"
                                | "REPLACE"
                                | "CREATE"
                                | "ALTER"
                                | "DROP"
                                | "TRUNCATE"
                                | "COPY"
                                | "CALL"
                                | "DO"
                                | "GRANT"
                                | "REVOKE"
                                | "VACUUM"
                                | "REINDEX"
                                | "REFRESH"
                                | "LOCK"
                        ) {
                            return QueryIntent::Write;
                        }
                    }
                    QueryIntent::Read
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
        assert_eq!(classify_statement("SELECT lastval()"), QueryIntent::Write);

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

    #[test]
    fn test_router_bypass_regressions() {
        // Nested block comments
        assert_eq!(
            classify_statement("/* outer /* inner */ */ SELECT * FROM users"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement("/* outer /* inner */ SELECT * FROM users"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT /* outer /* inner */ */ 1"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement("SELECT /* outer /* inner */ 1"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("/* outer /* inner */ */ DELETE FROM users"),
            QueryIntent::Write
        );
        // MySQL executable conditional comments route to primary
        assert_eq!(
            classify_statement("/*!50000 SELECT 1 */"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT 1 /*!50000 FOR UPDATE */"),
            QueryIntent::Write
        );

        // PostgreSQL E'...' escape strings
        assert_eq!(
            classify_statement(r"SELECT E'it\'s fine' FROM users"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement(r"SELECT E'back\\' FROM users FOR UPDATE"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement(r"SELECT e'it\'s ok'; DELETE FROM users"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement(r"SELECT E'unterminated\' FROM users"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement(r"SELECT * FROM users WHERE name='alice'"),
            QueryIntent::Read
        );

        // Plain strings with ambiguous `\'` (PG vs MySQL divergence) route to primary
        assert_eq!(
            classify_statement(r"SELECT 'x\'; DELETE FROM users; --'"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement(r"SELECT 'path\\', name FROM users"),
            QueryIntent::Read
        );
        assert_eq!(
            classify_statement(r"SELECT 'x\\\'; DELETE FROM users'"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement(r#"SELECT "a\" FROM users"#),
            QueryIntent::Write
        );

        // Unterminated literals route to primary
        assert_eq!(
            classify_statement("SELECT 'unterminated"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT \"unterminated"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT `unterminated"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT $$unterminated"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("SELECT $tag$unterminated$other$"),
            QueryIntent::Write
        );

        // EXPLAIN missing write verbs and parenthesized forms
        assert_eq!(
            classify_statement(
                "EXPLAIN ANALYZE MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN DELETE"
            ),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("EXPLAIN REPLACE INTO users (id) VALUES (1)"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("EXPLAIN (ANALYZE) DELETE FROM users WHERE id = 1"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("EXPLAIN CALL do_mutation()"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("EXPLAIN COPY users TO '/tmp/x'"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("EXPLAIN TRUNCATE users"),
            QueryIntent::Write
        );
        assert_eq!(
            classify_statement("EXPLAIN (ANALYZE, BUFFERS) SELECT * FROM users"),
            QueryIntent::Read
        );
    }
}
