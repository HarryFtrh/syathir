pub(in crate::schema::sql_audit) fn strip_sql_comments(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    let mut in_single = false;
    while let Some(ch) = chars.next() {
        if in_single {
            out.push(ch);
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        if ch == '\'' {
            in_single = true;
            out.push('\'');
            continue;
        }
        if ch == '-' && chars.peek() == Some(&'-') {
            chars.next();
            for c in chars.by_ref() {
                if c == '\n' {
                    out.push('\n');
                    break;
                }
            }
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut prev = '\0';
            for c in chars.by_ref() {
                if prev == '*' && c == '/' {
                    break;
                }
                prev = c;
            }
            out.push(' ');
            continue;
        }
        out.push(ch);
    }
    out
}

pub(in crate::schema::sql_audit) fn strip_sql_string_literals(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut in_single = false;
    let mut prev_quote = false;
    for ch in sql.chars() {
        if in_single {
            if ch == '\'' {
                if prev_quote {
                    prev_quote = false;
                } else {
                    prev_quote = true;
                    in_single = false;
                }
            }
            out.push(' ');
        } else if ch == '\'' {
            in_single = true;
            prev_quote = false;
            out.push_str(" '' ");
        } else {
            out.push(ch);
        }
    }
    out
}

pub(in crate::schema::sql_audit) fn split_sql_statements(sql: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut in_single = false;
    for (i, ch) in sql.char_indices() {
        match ch {
            '\'' => in_single = !in_single,
            ';' if !in_single => {
                out.push(&sql[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < sql.len() {
        out.push(&sql[start..]);
    }
    out
}

pub(in crate::schema::sql_audit) fn split_top_level_sql_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '\'' => in_single = !in_single,
            '(' if !in_single => depth += 1,
            ')' if !in_single => depth = depth.saturating_sub(1),
            ',' if !in_single && depth == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

pub(in crate::schema::sql_audit) fn find_matching_sql_paren(
    s: &str,
    open_idx: usize,
) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = open_idx;
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }

        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

pub(in crate::schema::sql_audit) fn extract_table_name_after(
    header: &str,
    skip_words: &[&str],
) -> Option<String> {
    for tok in tokenize_words(header) {
        let upper = tok.to_ascii_uppercase();
        if skip_words.contains(&upper.as_str()) {
            continue;
        }
        let cleaned = clean_sql_ident(&tok);
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    None
}

pub(in crate::schema::sql_audit) fn tokenize_words(s: &str) -> Vec<String> {
    s.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';'))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

pub(in crate::schema::sql_audit) fn tokenize_sql(sql: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = sql.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if i + 1 < chars.len() && matches!((c, chars[i + 1]), ('<' | '>' | '!', '=') | ('<', '>')) {
            tokens.push(format!("{c}{}", chars[i + 1]));
            i += 2;
            continue;
        }
        if matches!(c, '(' | ')' | ',' | '.' | '=' | '<' | '>' | ';' | '*') {
            tokens.push(c.to_string());
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len()
            && !chars[i].is_whitespace()
            && !matches!(
                chars[i],
                '(' | ')' | ',' | '.' | '=' | '<' | '>' | ';' | '*'
            )
        {
            i += 1;
        }
        tokens.push(chars[start..i].iter().collect());
    }
    tokens
}

pub(in crate::schema::sql_audit) fn clean_sql_ident(tok: &str) -> String {
    let no_schema = tok.rsplit('.').next().unwrap_or(tok);
    no_schema
        .trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'))
        .to_ascii_lowercase()
}

pub(in crate::schema::sql_audit) fn is_ident_word(tok: &str) -> bool {
    let cleaned = tok.trim_matches(|c| matches!(c, '"' | '`'));
    !cleaned.is_empty()
        && cleaned
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
}

pub(in crate::schema::sql_audit) fn is_system_table(tbl: &str) -> bool {
    matches!(
        tbl,
        "sqlite_master"
            | "sqlite_schema"
            | "pg_catalog"
            | "information_schema"
            | "dual"
            | "schema_migrations"
    )
}

pub(in crate::schema::sql_audit) fn is_sql_keyword(upper: &str) -> bool {
    matches!(
        upper,
        "SELECT"
            | "DISTINCT"
            | "ALL"
            | "FROM"
            | "WHERE"
            | "AND"
            | "OR"
            | "NOT"
            | "IN"
            | "IS"
            | "NULL"
            | "TRUE"
            | "FALSE"
            | "AS"
            | "ON"
            | "USING"
            | "JOIN"
            | "INNER"
            | "LEFT"
            | "RIGHT"
            | "FULL"
            | "OUTER"
            | "CROSS"
            | "GROUP"
            | "BY"
            | "HAVING"
            | "ORDER"
            | "ASC"
            | "DESC"
            | "LIMIT"
            | "OFFSET"
            | "UNION"
            | "INTERSECT"
            | "EXCEPT"
            | "INSERT"
            | "INTO"
            | "VALUES"
            | "UPDATE"
            | "SET"
            | "DELETE"
            | "RETURNING"
            | "CONFLICT"
            | "DO"
            | "NOTHING"
            | "WITH"
            | "RECURSIVE"
            | "CASE"
            | "WHEN"
            | "THEN"
            | "ELSE"
            | "END"
            | "CAST"
            | "LIKE"
            | "ILIKE"
            | "BETWEEN"
            | "EXISTS"
            | "COUNT"
            | "SUM"
            | "AVG"
            | "MIN"
            | "MAX"
            | "COALESCE"
            | "NOW"
            | "CURRENT_TIMESTAMP"
            | "FOR"
            | "KEY"
            | "SHARE"
            | "EXCLUDED"
            | "DEFAULT"
            | "ONLY"
    )
}
