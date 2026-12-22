use super::*;

pub(super) fn audit_sql_statement(
    rel: &str,
    line_no: usize,
    sql: &str,
    file_module: Option<&str>,
    catalog: &MigrationCatalog,
    table_owners: &BTreeMap<String, String>,
    report: &mut DiagnosticReport,
) {
    let parsed = parse_sql_references(sql);

    // 1. Cross-module table ownership check
    if let Some(current_mod) = file_module {
        for tbl in &parsed.tables {
            if let Some(owner) = table_owners.get(tbl) {
                if owner != current_mod {
                    report.errors.push(format!(
                        "Cross-module raw SQL access in `{rel}` (line {line_no}): module `{current_mod}` queries table `{tbl}` owned by module `{owner}`; use `crate::modules::{owner}::api` instead."
                    ));
                }
            }
        }
    }

    if catalog.tables.is_empty() {
        return;
    }

    // 2. Table drift against migrations
    for tbl in &parsed.tables {
        if parsed.ctes.contains(tbl) || is_system_table(tbl) {
            continue;
        }
        if !catalog.tables.contains_key(tbl) {
            report.errors.push(format!(
                "Raw SQL drift in `{rel}` (line {line_no}): table `{tbl}` does not exist in `db/migrations/*.sql`."
            ));
        }
    }

    // 3. Qualified column drift (`table_or_alias.col`)
    for (qualifier, col) in &parsed.qualified_cols {
        let resolved_table = parsed
            .aliases
            .get(qualifier)
            .map(String::as_str)
            .unwrap_or(qualifier.as_str());
        if parsed.ctes.contains(resolved_table) || is_system_table(resolved_table) {
            continue;
        }
        if let Some(cols) = catalog.tables.get(resolved_table) {
            if !cols.contains(col) {
                report.errors.push(format!(
                    "Raw SQL drift in `{rel}` (line {line_no}): column `{resolved_table}.{col}` does not exist in `db/migrations/*.sql`."
                ));
            }
        }
    }

    // 4. Unqualified column drift when query touches a single known non-CTE table
    let known_tables: Vec<&String> = parsed
        .tables
        .iter()
        .filter(|t| !parsed.ctes.contains(*t) && catalog.tables.contains_key(*t))
        .collect();

    if known_tables.len() == 1 {
        let tbl = known_tables[0];
        if let Some(cols) = catalog.tables.get(tbl) {
            for col in &parsed.unqualified_cols {
                if parsed.select_aliases.contains(col) {
                    continue;
                }
                if !cols.contains(col) {
                    report.errors.push(format!(
                        "Raw SQL drift in `{rel}` (line {line_no}): column `{tbl}.{col}` does not exist in `db/migrations/*.sql`."
                    ));
                }
            }
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct ParsedSqlRefs {
    ctes: BTreeSet<String>,
    tables: BTreeSet<String>,
    aliases: BTreeMap<String, String>,
    qualified_cols: BTreeSet<(String, String)>,
    unqualified_cols: BTreeSet<String>,
    select_aliases: BTreeSet<String>,
}

pub(super) fn parse_sql_references(sql: &str) -> ParsedSqlRefs {
    let mut refs = ParsedSqlRefs::default();
    let stripped = strip_sql_string_literals(sql);
    let tokens = tokenize_sql(&stripped);
    let upper: Vec<String> = tokens.iter().map(|t| t.to_ascii_uppercase()).collect();

    // Parse CTE names in leading `WITH [RECURSIVE] name AS (...)`
    if upper.first().map(String::as_str) == Some("WITH") {
        let mut i = 1usize;
        if upper.get(i).map(String::as_str) == Some("RECURSIVE") {
            i += 1;
        }
        while i < tokens.len() {
            if is_ident_word(&tokens[i]) && upper.get(i + 1).map(String::as_str) == Some("AS") {
                refs.ctes.insert(clean_sql_ident(&tokens[i]));
                // Skip balanced parens after AS
                if tokens.get(i + 2).map(String::as_str) == Some("(") {
                    let mut depth = 1usize;
                    let mut j = i + 3;
                    while j < tokens.len() && depth > 0 {
                        if tokens[j] == "(" {
                            depth += 1;
                        } else if tokens[j] == ")" {
                            depth -= 1;
                        }
                        j += 1;
                    }
                    if tokens.get(j).map(String::as_str) == Some(",") {
                        i = j + 1;
                        continue;
                    }
                }
            }
            if matches!(upper[i].as_str(), "SELECT" | "INSERT" | "UPDATE" | "DELETE") {
                break;
            }
            i += 1;
        }
    }

    // Collect referenced tables & aliases
    let mut i = 0usize;
    while i < tokens.len() {
        let kw = upper[i].as_str();
        let expects_table = matches!(kw, "FROM" | "JOIN" | "INTO" | "UPDATE")
            && !(kw == "FROM"
                && i > 0
                && matches!(upper[i - 1].as_str(), "EXTRACT" | "DISTINCT" | "TRIM"));
        if expects_table {
            if let Some(tbl_tok) = tokens.get(i + 1) {
                if tbl_tok != "("
                    && is_ident_word(tbl_tok)
                    && !is_sql_keyword(&tbl_tok.to_ascii_uppercase())
                {
                    let tbl = clean_sql_ident(tbl_tok);
                    if !tbl.contains('{') && !tbl.contains('}') {
                        refs.tables.insert(tbl.clone());
                        // Optional alias: `FROM users u` or `FROM users AS u`
                        if let Some(next_tok) = tokens.get(i + 2) {
                            if next_tok.eq_ignore_ascii_case("AS") {
                                if let Some(alias_tok) = tokens.get(i + 3) {
                                    if is_ident_word(alias_tok) {
                                        refs.aliases
                                            .insert(clean_sql_ident(alias_tok), tbl.clone());
                                    }
                                }
                            } else if is_ident_word(next_tok)
                                && !is_sql_keyword(&next_tok.to_ascii_uppercase())
                            {
                                refs.aliases.insert(clean_sql_ident(next_tok), tbl.clone());
                            }
                        }
                    }
                }
            }
        }
        // Check qualified identifier `table.col`
        if i + 2 < tokens.len()
            && tokens[i + 1] == "."
            && is_ident_word(&tokens[i])
            && is_ident_word(&tokens[i + 2])
            && tokens.get(i + 3).map(String::as_str) != Some("(")
        {
            let q = clean_sql_ident(&tokens[i]);
            let c = clean_sql_ident(&tokens[i + 2]);
            if !q.contains('{') && !c.contains('{') {
                refs.qualified_cols.insert((q, c));
            }
        }
        i += 1;
    }

    // Extract explicit unqualified columns for INSERT / UPDATE / SELECT / WHERE / ORDER BY
    collect_unqualified_columns(&stripped, &tokens, &upper, &mut refs);
    refs
}

pub(super) fn collect_unqualified_columns(
    sql: &str,
    tokens: &[String],
    upper: &[String],
    refs: &mut ParsedSqlRefs,
) {
    // 1. `INSERT INTO tbl (col1, col2, ...)`
    if let Some(pos) = upper
        .windows(2)
        .position(|w| w[0] == "INSERT" && w[1] == "INTO")
    {
        if let Some(open_pos) = tokens[pos..].iter().position(|t| t == "(") {
            let start = pos + open_pos + 1;
            let before_values = tokens[pos..start]
                .iter()
                .all(|t| !t.eq_ignore_ascii_case("VALUES"));
            if before_values {
                for tok in &tokens[start..] {
                    if tok == ")" {
                        break;
                    }
                    if is_ident_word(tok) && !is_sql_keyword(&tok.to_ascii_uppercase()) {
                        let col = clean_sql_ident(tok);
                        if !col.contains('{') {
                            refs.unqualified_cols.insert(col);
                        }
                    }
                }
            }
        }
    }

    // 2. `UPDATE tbl SET col1 = ..., col2 = ...`
    if let Some(set_pos) = upper.iter().position(|u| u == "SET") {
        let mut i = set_pos + 1;
        while i < tokens.len() && !matches!(upper[i].as_str(), "WHERE" | "RETURNING" | "FROM") {
            if is_ident_word(&tokens[i])
                && tokens.get(i + 1).map(String::as_str) == Some("=")
                && !is_sql_keyword(&upper[i])
            {
                let col = clean_sql_ident(&tokens[i]);
                if !col.contains('{') {
                    refs.unqualified_cols.insert(col);
                }
            }
            i += 1;
        }
    }

    // 3. `SELECT <items> FROM` bare identifiers & `AS alias`
    if let (Some(sel_pos), Some(from_pos)) = (
        upper.iter().position(|u| u == "SELECT"),
        upper.iter().position(|u| u == "FROM"),
    ) {
        if sel_pos < from_pos {
            let mut i = sel_pos + 1;
            while i < from_pos {
                if upper[i] == "AS" {
                    if let Some(alias) = tokens.get(i + 1) {
                        if is_ident_word(alias) {
                            refs.select_aliases.insert(clean_sql_ident(alias));
                        }
                    }
                    i += 2;
                    continue;
                }
                if is_ident_word(&tokens[i]) && !is_sql_keyword(&upper[i]) {
                    let prev_is_dot_or_as =
                        i > sel_pos + 1 && (tokens[i - 1] == "." || upper[i - 1] == "AS");
                    let next_is_dot_or_call = tokens
                        .get(i + 1)
                        .map(|t| t == "." || t == "(")
                        .unwrap_or(false);
                    if !prev_is_dot_or_as && !next_is_dot_or_call {
                        let col = clean_sql_ident(&tokens[i]);
                        if !col.contains('{') {
                            refs.unqualified_cols.insert(col);
                        }
                    }
                }
                i += 1;
            }
        }
    }

    // 4. `WHERE col = ...` / `ORDER BY col` bare comparison LHS
    let _ = sql;
    if let Some(where_pos) = upper.iter().position(|u| u == "WHERE") {
        let mut i = where_pos + 1;
        while i < tokens.len()
            && !matches!(upper[i].as_str(), "GROUP" | "ORDER" | "LIMIT" | "RETURNING")
        {
            if is_ident_word(&tokens[i]) && !is_sql_keyword(&upper[i]) {
                let prev_is_dot_or_op = i > where_pos + 1
                    && (tokens[i - 1] == "."
                        || matches!(
                            tokens[i - 1].as_str(),
                            "=" | "<" | ">" | "<=" | ">=" | "!=" | "<>"
                        ));
                let next_is_comp = tokens
                    .get(i + 1)
                    .map(|t| {
                        matches!(
                            t.to_ascii_uppercase().as_str(),
                            "=" | "<"
                                | ">"
                                | "<="
                                | ">="
                                | "!="
                                | "<>"
                                | "IS"
                                | "IN"
                                | "LIKE"
                                | "ILIKE"
                                | "BETWEEN"
                        )
                    })
                    .unwrap_or(false);
                if !prev_is_dot_or_op && next_is_comp {
                    let col = clean_sql_ident(&tokens[i]);
                    if !col.contains('{') {
                        refs.unqualified_cols.insert(col);
                    }
                }
            }
            i += 1;
        }
    }
}

pub(super) fn audit_handler_extractors(
    rel: &str,
    raw_src: &str,
    stripped: &str,
    report: &mut DiagnosticReport,
) {
    let raw_lines: Vec<&str> = raw_src.lines().collect();
    let bytes = stripped.as_bytes();
    let mut i = 0usize;

    while let Some(rel_idx) = stripped[i..].find("async fn ") {
        let fn_start = i + rel_idx;
        let line_no = stripped[..fn_start].bytes().filter(|&b| b == b'\n').count() + 1;

        let after_fn = &stripped[fn_start + "async fn ".len()..];
        let fn_name: String = after_fn
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();

        let Some(open_rel) = after_fn.find('(') else {
            i = fn_start + "async fn ".len();
            continue;
        };
        let open_abs = fn_start + "async fn ".len() + open_rel;
        let Some(close_abs) = find_matching_paren(stripped, open_abs) else {
            break;
        };

        let sig_params = &stripped[open_abs + 1..close_abs];
        let close_line_no = stripped[..close_abs]
            .bytes()
            .filter(|&b| b == b'\n')
            .count()
            + 1;
        let fn_allowed_raw_json =
            has_allow_annotation_range(&raw_lines, line_no, close_line_no, "allow-raw-json");

        for param in split_top_level_angles_parens_commas(sig_params) {
            let p = param.trim();
            if p.is_empty() || p == "self" || p == "&self" || p == "&mut self" {
                continue;
            }
            if !fn_allowed_raw_json
                && (contains_bare_extractor(p, "Json") || contains_bare_extractor(p, "Form"))
            {
                let kind = if contains_bare_extractor(p, "Json") {
                    "Json<T>"
                } else {
                    "Form<T>"
                };
                report.errors.push(format!(
                    "Unvalidated `{kind}` extractor in `{rel}::{fn_name}` (line {line_no}); use `ValidatedJson<T>`, `FormReq<T>`, or `ValidatedForm<T>` (or annotate `// syathir:allow-raw-json` for raw webhooks)."
                ));
            }
            if let Some(inner_path) = extract_generic_inner(p, "Path") {
                let clean_inner = inner_path.trim();
                if matches!(
                    clean_inner,
                    "i64" | "i32" | "u64" | "u32" | "isize" | "usize"
                ) {
                    report.errors.push(format!(
                        "Unvalidated numeric `Path<{clean_inner}>` extractor in `{rel}::{fn_name}` (line {line_no}); use `PathId` or `ValidatedPath<T>` so non-positive IDs return 422 ProblemDetails."
                    ));
                }
            }
            if let Some(inner_query) = extract_generic_inner(p, "Query") {
                let is_safe_query = inner_query.contains("PaginationParams")
                    || inner_query.contains("PaginationQuery")
                    || inner_query.contains("RawQuery")
                    || inner_query.contains("ValidatedQuery");
                if !is_safe_query {
                    report.warnings.push(format!(
                        "Raw `Query<{}>` extractor in `{rel}::{fn_name}` (line {line_no}); prefer `ValidatedQuery<T>` or `PaginationParams` for range validation.",
                        inner_query.trim()
                    ));
                }
            }
        }

        let _ = bytes;
        i = close_abs + 1;
    }
}

pub(super) fn contains_bare_extractor(param: &str, name: &str) -> bool {
    let mut search_from = 0usize;
    while let Some(pos) = param[search_from..].find(name) {
        let abs = search_from + pos;
        let before_ok = abs == 0
            || !param[..abs]
                .chars()
                .next_back()
                .map(|c| c.is_ascii_alphanumeric() || c == '_')
                .unwrap_or(false);
        let after_slice = param[abs + name.len()..].trim_start();
        let after_ok = after_slice.starts_with('(') || after_slice.starts_with('<');
        if before_ok && after_ok {
            return true;
        }
        search_from = abs + name.len();
    }
    false
}

pub(super) fn extract_generic_inner<'a>(param: &'a str, name: &str) -> Option<&'a str> {
    let mut search_from = 0usize;
    while let Some(pos) = param[search_from..].find(name) {
        let abs = search_from + pos;
        let before_ok = abs == 0
            || !param[..abs]
                .chars()
                .next_back()
                .map(|c| c.is_ascii_alphanumeric() || c == '_')
                .unwrap_or(false);
        let after = param[abs + name.len()..].trim_start();
        if before_ok && after.starts_with('<') {
            let mut depth = 0usize;
            for (idx, ch) in after.char_indices() {
                match ch {
                    '<' => depth += 1,
                    '>' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(&after[1..idx]);
                        }
                    }
                    _ => {}
                }
            }
        }
        search_from = abs + name.len();
    }
    None
}
