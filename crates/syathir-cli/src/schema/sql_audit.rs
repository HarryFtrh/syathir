use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::check::DiagnosticReport;

use super::codegen::sql::to_snake_plural;
use super::ir::Schema;

#[derive(Debug, Default)]
pub struct MigrationCatalog {
    /// Lowercased table name -> set of lowercased column names.
    pub tables: BTreeMap<String, BTreeSet<String>>,
}

/// Audits `schema.syathir` vs migrations parity, raw-SQL table/column drift,
/// cross-module raw-SQL access, raw SQL inside controllers/handlers, and
/// unvalidated Axum extractors (`Json`, `Form`, raw integer `Path<i64>`).
pub fn validate_sql_drift_and_handlers(
    app_root: &Path,
    schema: Option<&Schema>,
    report: &mut DiagnosticReport,
) {
    let catalog = parse_migrations_dir(app_root);

    if let (Some(schema), false) = (schema, catalog.tables.is_empty()) {
        check_schema_migration_parity(schema, &catalog, report);
    }

    let src_dir = app_root.join("src");
    if !src_dir.is_dir() {
        return;
    }

    let mut rs_files = Vec::new();
    crate::check::collect_rs_files_excluding(&src_dir, None, &mut rs_files);
    rs_files.sort();

    let table_owners = collect_table_owners(app_root, &rs_files);
    let mut audited_sql_sites = 0usize;
    let mut audited_handler_files = 0usize;
    let initial_errors = report.errors.len();

    for file in &rs_files {
        let Ok(raw_src) = fs::read_to_string(file) else {
            continue;
        };
        let rel = file
            .strip_prefix(app_root)
            .unwrap_or(file)
            .display()
            .to_string();
        let file_module = module_name_for_path(app_root, file);
        let prod_src = strip_cfg_test_blocks(&raw_src);
        let stripped = strip_rust_comments_keep_lines(&prod_src);

        // 1. Raw SQL audit
        let sql_sites = extract_sql_call_sites(&stripped);
        audited_sql_sites += sql_sites.len();
        let is_http_layer = is_controller_or_handler_path(&rel);

        for (line_no, sql) in sql_sites {
            if has_allow_annotation(&raw_src, line_no, "allow-raw-sql") {
                continue;
            }
            if is_http_layer {
                report.errors.push(format!(
                    "Raw SQL is forbidden in controller/handler `{rel}` (line {line_no}); move database queries into a repository using `Record` / `ModelQuery` / `Column`."
                ));
            }
            audit_sql_statement(
                &rel,
                line_no,
                &sql,
                file_module.as_deref(),
                &catalog,
                &table_owners,
                report,
            );
        }

        // 2. Handler / extractor audit
        if should_audit_handlers(&rel) {
            audited_handler_files += 1;
            audit_handler_extractors(&rel, &raw_src, &stripped, report);
        }
    }

    if report.errors.len() == initial_errors {
        report.passed_checks.push(format!(
            "SQL drift & handler extractor audit passed ({} migration table(s), {audited_sql_sites} raw-SQL site(s), {audited_handler_files} handler file(s))",
            catalog.tables.len()
        ));
    }
}

/// Parses `-- migrate:up` SQL blocks from `database/migrations/*.sql` into table->columns.
pub fn parse_migrations_dir(app_root: &Path) -> MigrationCatalog {
    let mut catalog = MigrationCatalog::default();
    let mig_dir = app_root.join("database/migrations");
    if !mig_dir.is_dir() {
        return catalog;
    }

    let mut sql_files: Vec<_> = fs::read_dir(&mig_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("sql"))
        .collect();
    sql_files.sort();

    for path in sql_files {
        if let Ok(content) = fs::read_to_string(&path) {
            let up_sql = content.split("-- migrate:down").next().unwrap_or(&content);
            apply_migration_sql(up_sql, &mut catalog);
        }
    }

    catalog
}

fn apply_migration_sql(sql: &str, catalog: &mut MigrationCatalog) {
    let clean = strip_sql_comments(sql);
    for stmt in split_sql_statements(&clean) {
        let trimmed = stmt.trim();
        if trimmed.is_empty() {
            continue;
        }
        let upper = trimmed.to_ascii_uppercase();
        if upper.starts_with("CREATE TABLE") {
            parse_create_table(trimmed, catalog);
        } else if upper.starts_with("DROP TABLE") {
            parse_drop_table(trimmed, catalog);
        } else if upper.starts_with("ALTER TABLE") {
            parse_alter_table(trimmed, catalog);
        }
    }
}

fn parse_create_table(stmt: &str, catalog: &mut MigrationCatalog) {
    let Some(open_idx) = stmt.find('(') else {
        return;
    };
    let header = &stmt[..open_idx];
    let Some(table) = extract_table_name_after(header, &["CREATE", "TABLE", "IF", "NOT", "EXISTS"])
    else {
        return;
    };

    let close_idx = find_matching_paren(stmt, open_idx).unwrap_or(stmt.len());
    let body = &stmt[open_idx + 1..close_idx];
    let entry = catalog.tables.entry(table).or_default();

    for item in split_top_level_sql_commas(body) {
        let col_line = item.trim();
        if col_line.is_empty() {
            continue;
        }
        let upper = col_line.to_ascii_uppercase();
        if upper.starts_with("CONSTRAINT ")
            || upper.starts_with("PRIMARY KEY")
            || upper.starts_with("FOREIGN KEY")
            || upper.starts_with("UNIQUE")
            || upper.starts_with("CHECK")
            || upper.starts_with("EXCLUDE")
            || upper.starts_with("LIKE ")
        {
            continue;
        }
        if let Some(col_tok) = col_line.split_whitespace().next() {
            let col = clean_sql_ident(col_tok);
            if !col.is_empty() {
                entry.insert(col);
            }
        }
    }
}

fn parse_drop_table(stmt: &str, catalog: &mut MigrationCatalog) {
    if let Some(table) = extract_table_name_after(stmt, &["DROP", "TABLE", "IF", "EXISTS"]) {
        catalog.tables.remove(&table);
    }
}

fn parse_alter_table(stmt: &str, catalog: &mut MigrationCatalog) {
    let tokens = tokenize_words(stmt);
    // Skip `ALTER TABLE [ONLY] <table>`
    let mut idx = 0usize;
    while idx < tokens.len() {
        let u = tokens[idx].to_ascii_uppercase();
        if u == "ALTER" || u == "TABLE" || u == "ONLY" || u == "IF" || u == "EXISTS" {
            idx += 1;
        } else {
            break;
        }
    }
    let Some(raw_table) = tokens.get(idx) else {
        return;
    };
    let table = clean_sql_ident(raw_table);
    if table.is_empty() {
        return;
    }

    let lower_stmt = stmt.to_ascii_lowercase();
    let raw_lower = raw_table.to_ascii_lowercase();
    let table_kw_end = lower_stmt.find("table").map(|p| p + 5).unwrap_or(0);
    let Some(rel_pos) = lower_stmt[table_kw_end..].find(&raw_lower) else {
        return;
    };
    let rest = &stmt[table_kw_end + rel_pos + raw_lower.len()..];
    for action in split_top_level_sql_commas(rest) {
        let words = tokenize_words(action);
        if words.is_empty() {
            continue;
        }
        let first = words[0].to_ascii_uppercase();
        match first.as_str() {
            "ADD" => {
                let mut pos = 1usize;
                if words
                    .get(pos)
                    .map(|w| w.eq_ignore_ascii_case("COLUMN"))
                    .unwrap_or(false)
                {
                    pos += 1;
                }
                while words
                    .get(pos)
                    .map(|w| {
                        w.eq_ignore_ascii_case("IF")
                            || w.eq_ignore_ascii_case("NOT")
                            || w.eq_ignore_ascii_case("EXISTS")
                    })
                    .unwrap_or(false)
                {
                    pos += 1;
                }
                if let Some(col_tok) = words.get(pos) {
                    let upper = col_tok.to_ascii_uppercase();
                    if !matches!(
                        upper.as_str(),
                        "CONSTRAINT" | "PRIMARY" | "FOREIGN" | "UNIQUE" | "CHECK"
                    ) {
                        catalog
                            .tables
                            .entry(table.clone())
                            .or_default()
                            .insert(clean_sql_ident(col_tok));
                    }
                }
            }
            "DROP" => {
                let mut pos = 1usize;
                if words
                    .get(pos)
                    .map(|w| w.eq_ignore_ascii_case("COLUMN"))
                    .unwrap_or(false)
                {
                    pos += 1;
                }
                while words
                    .get(pos)
                    .map(|w| w.eq_ignore_ascii_case("IF") || w.eq_ignore_ascii_case("EXISTS"))
                    .unwrap_or(false)
                {
                    pos += 1;
                }
                if let Some(col_tok) = words.get(pos) {
                    if let Some(cols) = catalog.tables.get_mut(&table) {
                        cols.remove(&clean_sql_ident(col_tok));
                    }
                }
            }
            "RENAME" => {
                if words
                    .get(1)
                    .map(|w| w.eq_ignore_ascii_case("TO"))
                    .unwrap_or(false)
                {
                    if let Some(new_tbl) = words.get(2) {
                        let existing = catalog.tables.remove(&table).unwrap_or_default();
                        catalog.tables.insert(clean_sql_ident(new_tbl), existing);
                    }
                } else {
                    let pos = if words
                        .get(1)
                        .map(|w| w.eq_ignore_ascii_case("COLUMN"))
                        .unwrap_or(false)
                    {
                        2
                    } else {
                        1
                    };
                    if let (Some(old_col), Some(to_kw), Some(new_col)) =
                        (words.get(pos), words.get(pos + 1), words.get(pos + 2))
                    {
                        if to_kw.eq_ignore_ascii_case("TO") {
                            let cols = catalog.tables.entry(table.clone()).or_default();
                            cols.remove(&clean_sql_ident(old_col));
                            cols.insert(clean_sql_ident(new_col));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn check_schema_migration_parity(
    schema: &Schema,
    catalog: &MigrationCatalog,
    report: &mut DiagnosticReport,
) {
    for model in &schema.models {
        let table = to_snake_plural(&model.name);
        let Some(mig_cols) = catalog.tables.get(&table) else {
            report.errors.push(format!(
                "Schema/migration drift: model `{}` expects table `{table}`, but it is missing from `database/migrations/*.sql` (run `syathir schema generate`).",
                model.name
            ));
            continue;
        };

        for field in &model.fields {
            let col = field.name.to_ascii_lowercase();
            if !mig_cols.contains(&col) {
                report.errors.push(format!(
                    "Schema/migration drift: column `{table}.{col}` declared on model `{}` is missing from `database/migrations/*.sql`.",
                    model.name
                ));
            }
        }
        if model.has_timestamps {
            for ts_col in ["created_at", "updated_at"] {
                if !mig_cols.contains(ts_col) {
                    report.errors.push(format!(
                        "Schema/migration drift: timestamp column `{table}.{ts_col}` for model `{}` is missing from `database/migrations/*.sql`.",
                        model.name
                    ));
                }
            }
        }
        if model.is_soft_deletes && !mig_cols.contains("deleted_at") {
            report.errors.push(format!(
                "Schema/migration drift: soft-delete column `{table}.deleted_at` for model `{}` is missing from `database/migrations/*.sql`.",
                model.name
            ));
        }
    }
}

fn collect_table_owners(app_root: &Path, rs_files: &[PathBuf]) -> BTreeMap<String, String> {
    let mut owners = BTreeMap::new();
    for file in rs_files {
        let Some(mod_name) = module_name_for_path(app_root, file) else {
            continue;
        };
        let Ok(raw) = fs::read_to_string(file) else {
            continue;
        };
        let clean = strip_rust_comments_keep_lines(&strip_cfg_test_blocks(&raw));
        let lines: Vec<&str> = clean.lines().collect();

        for (i, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            if let Some(table) = extract_table_attr(trimmed) {
                owners.insert(table, mod_name.clone());
                continue;
            }
            if let Some(struct_name) = extract_pub_struct_name(trimmed) {
                let lookback_start = i.saturating_sub(6);
                let has_record = lines[lookback_start..i]
                    .iter()
                    .any(|l| l.contains("derive") && l.contains("Record"));
                let has_explicit_table = lines[lookback_start..i]
                    .iter()
                    .any(|l| extract_table_attr(l.trim()).is_some());
                if has_record && !has_explicit_table {
                    owners.insert(to_snake_plural(&struct_name), mod_name.clone());
                }
            }
        }
    }
    owners
}

fn extract_table_attr(line: &str) -> Option<String> {
    let idx = line.find("#[table")?;
    let after = &line[idx..];
    let q1 = after.find('"')? + 1;
    let q2 = after[q1..].find('"')?;
    let table = after[q1..q1 + q2].trim().to_ascii_lowercase();
    (!table.is_empty()).then_some(table)
}

fn extract_pub_struct_name(line: &str) -> Option<String> {
    let rest = line
        .strip_prefix("pub struct ")
        .or_else(|| line.strip_prefix("struct "))?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!name.is_empty()).then_some(name)
}

fn audit_sql_statement(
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
                "Raw SQL drift in `{rel}` (line {line_no}): table `{tbl}` does not exist in `database/migrations/*.sql`."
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
                    "Raw SQL drift in `{rel}` (line {line_no}): column `{resolved_table}.{col}` does not exist in `database/migrations/*.sql`."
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
                        "Raw SQL drift in `{rel}` (line {line_no}): column `{tbl}.{col}` does not exist in `database/migrations/*.sql`."
                    ));
                }
            }
        }
    }
}

#[derive(Debug, Default)]
struct ParsedSqlRefs {
    ctes: BTreeSet<String>,
    tables: BTreeSet<String>,
    aliases: BTreeMap<String, String>,
    qualified_cols: BTreeSet<(String, String)>,
    unqualified_cols: BTreeSet<String>,
    select_aliases: BTreeSet<String>,
}

fn parse_sql_references(sql: &str) -> ParsedSqlRefs {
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
            if is_ident_word(&tokens[i])
                && upper.get(i + 1).map(String::as_str) == Some("AS")
            {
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
            if matches!(
                upper[i].as_str(),
                "SELECT" | "INSERT" | "UPDATE" | "DELETE"
            ) {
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
                if tbl_tok != "(" && is_ident_word(tbl_tok) && !is_sql_keyword(&tbl_tok.to_ascii_uppercase()) {
                    let tbl = clean_sql_ident(tbl_tok);
                    if !tbl.contains('{') && !tbl.contains('}') {
                        refs.tables.insert(tbl.clone());
                        // Optional alias: `FROM users u` or `FROM users AS u`
                        if let Some(next_tok) = tokens.get(i + 2) {
                            if next_tok.eq_ignore_ascii_case("AS") {
                                if let Some(alias_tok) = tokens.get(i + 3) {
                                    if is_ident_word(alias_tok) {
                                        refs.aliases.insert(clean_sql_ident(alias_tok), tbl.clone());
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

fn collect_unqualified_columns(
    sql: &str,
    tokens: &[String],
    upper: &[String],
    refs: &mut ParsedSqlRefs,
) {
    // 1. `INSERT INTO tbl (col1, col2, ...)`
    if let Some(pos) = upper.windows(2).position(|w| w[0] == "INSERT" && w[1] == "INTO") {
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
                    let prev_is_dot_or_as = i > sel_pos + 1
                        && (tokens[i - 1] == "." || upper[i - 1] == "AS");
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
                        || matches!(tokens[i - 1].as_str(), "=" | "<" | ">" | "<=" | ">=" | "!=" | "<>"));
                let next_is_comp = tokens
                    .get(i + 1)
                    .map(|t| {
                        matches!(
                            t.to_ascii_uppercase().as_str(),
                            "=" | "<" | ">" | "<=" | ">=" | "!=" | "<>" | "IS" | "IN" | "LIKE" | "ILIKE" | "BETWEEN"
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

fn audit_handler_extractors(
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
        let close_line_no = stripped[..close_abs].bytes().filter(|&b| b == b'\n').count() + 1;
        let fn_allowed_raw_json = has_allow_annotation_range(&raw_lines, line_no, close_line_no, "allow-raw-json");

        for param in split_top_level_angles_parens_commas(sig_params) {
            let p = param.trim();
            if p.is_empty() || p == "self" || p == "&self" || p == "&mut self" {
                continue;
            }
            if !fn_allowed_raw_json && (contains_bare_extractor(p, "Json") || contains_bare_extractor(p, "Form")) {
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

fn contains_bare_extractor(param: &str, name: &str) -> bool {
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

fn extract_generic_inner<'a>(param: &'a str, name: &str) -> Option<&'a str> {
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

fn extract_sql_call_sites(src: &str) -> Vec<(usize, String)> {
    const PREFIXES: &[&str] = &[
        ".query_one(",
        ".query_all(",
        ".query_opt(",
        ".query_scalar(",
        ".execute_raw(",
        ".exec(",
        "Statement::from_sql_and_values(",
        "sqlx::query(",
        "sqlx::query_as(",
        "sqlx::query_scalar(",
    ];

    let mut sites = Vec::new();
    let mut i = 0usize;
    while i < src.len() {
        let rest = &src[i..];
        let matched = PREFIXES.iter().find_map(|p| {
            rest.starts_with(p).then_some(*p)
        });
        if let Some(prefix) = matched {
            let line_no = src[..i].bytes().filter(|&b| b == b'\n').count() + 1;
            let open_abs = i + prefix.len() - 1;
            if let Some(close_abs) = find_matching_paren(src, open_abs) {
                let args = &src[open_abs + 1..close_abs];
                for lit in extract_rust_string_literals(args) {
                    if looks_like_sql(&lit) {
                        sites.push((line_no, lit));
                    }
                }
                i = close_abs + 1;
                continue;
            }
        }
        let step = src[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        i += step;
    }
    sites
}

fn looks_like_sql(s: &str) -> bool {
    let u = s.trim_start().to_ascii_uppercase();
    u.starts_with("SELECT ")
        || u.starts_with("INSERT ")
        || u.starts_with("UPDATE ")
        || u.starts_with("DELETE ")
        || u.starts_with("WITH ")
}

fn extract_rust_string_literals(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // Check raw string `r"..."` or `r#"..."#`
        if bytes[i] == b'r' {
            let mut hashes = 0usize;
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'"' {
                let start = j + 1;
                j = start;
                while j < bytes.len() {
                    if bytes[j] == b'"' {
                        let end_hashes = bytes[j + 1..]
                            .iter()
                            .take(hashes)
                            .filter(|&&b| b == b'#')
                            .count();
                        if end_hashes == hashes {
                            out.push(s[start..j].to_string());
                            i = j + 1 + hashes;
                            break;
                        }
                    }
                    j += 1;
                }
                continue;
            }
        }
        // Standard string `"..."`
        if bytes[i] == b'"' {
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() {
                if bytes[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if bytes[j] == b'"' {
                    out.push(s[start..j].to_string());
                    i = j + 1;
                    break;
                }
                j += 1;
            }
            if j >= bytes.len() {
                break;
            }
            continue;
        }
        i += 1;
    }
    out
}

fn strip_rust_comments_keep_lines(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < bytes.len() {
        // Preserve strings intact
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(&src[start..i]);
            continue;
        }
        if bytes[i] == b'r' {
            let mut hashes = 0usize;
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'"' {
                j += 1;
                while j < bytes.len() {
                    if bytes[j] == b'"'
                        && bytes[j + 1..]
                            .iter()
                            .take(hashes)
                            .filter(|&&b| b == b'#')
                            .count()
                            == hashes
                    {
                        j += 1 + hashes;
                        break;
                    }
                    j += 1;
                }
                out.push_str(&src[i..j]);
                i = j;
                continue;
            }
        }
        // Line comment `// ...`
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */` preserving newlines
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_cfg_test_blocks(src: &str) -> String {
    let bytes = src.as_bytes();
    let needle = b"#[cfg(test)]";
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    let mut in_str = false;
    let mut in_line_comment = false;
    let mut block_comment_depth = 0usize;

    while i < bytes.len() {
        if in_line_comment {
            let ch = src[i..].chars().next().unwrap();
            out.push(ch);
            if ch == '\n' {
                in_line_comment = false;
            }
            i += ch.len_utf8();
            continue;
        }
        if block_comment_depth > 0 {
            if bytes[i..].starts_with(b"/*") {
                block_comment_depth += 1;
                out.push_str("/*");
                i += 2;
                continue;
            }
            if bytes[i..].starts_with(b"*/") {
                block_comment_depth -= 1;
                out.push_str("*/");
                i += 2;
                continue;
            }
            let ch = src[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if in_str {
            let ch = src[i..].chars().next().unwrap();
            out.push(ch);
            if ch == '\\' && i + 1 < bytes.len() {
                let next_ch = src[i + 1..].chars().next().unwrap();
                out.push(next_ch);
                i += 1 + next_ch.len_utf8();
                continue;
            }
            if ch == '"' {
                in_str = false;
            }
            i += ch.len_utf8();
            continue;
        }
        if bytes[i..].starts_with(b"//") {
            in_line_comment = true;
            out.push_str("//");
            i += 2;
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            block_comment_depth = 1;
            out.push_str("/*");
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(needle) {
            let mut j = i + needle.len();
            let mut depth = 0usize;
            let mut seen_brace = false;
            let mut s_str = false;
            let mut s_lcmt = false;
            let mut s_bcmt = 0usize;
            while j < bytes.len() {
                if s_lcmt {
                    let ch = src[j..].chars().next().unwrap();
                    if ch == '\n' {
                        out.push('\n');
                        s_lcmt = false;
                    }
                    j += ch.len_utf8();
                    continue;
                }
                if s_bcmt > 0 {
                    if bytes[j..].starts_with(b"/*") {
                        s_bcmt += 1;
                        j += 2;
                        continue;
                    }
                    if bytes[j..].starts_with(b"*/") {
                        s_bcmt -= 1;
                        j += 2;
                        continue;
                    }
                    let ch = src[j..].chars().next().unwrap();
                    if ch == '\n' {
                        out.push('\n');
                    }
                    j += ch.len_utf8();
                    continue;
                }
                if s_str {
                    let ch = src[j..].chars().next().unwrap();
                    if ch == '\\' && j + 1 < bytes.len() {
                        let nch = src[j + 1..].chars().next().unwrap();
                        if nch == '\n' {
                            out.push('\n');
                        }
                        j += 1 + nch.len_utf8();
                        continue;
                    }
                    if ch == '"' {
                        s_str = false;
                    } else if ch == '\n' {
                        out.push('\n');
                    }
                    j += ch.len_utf8();
                    continue;
                }
                if bytes[j..].starts_with(b"//") {
                    s_lcmt = true;
                    j += 2;
                    continue;
                }
                if bytes[j..].starts_with(b"/*") {
                    s_bcmt = 1;
                    j += 2;
                    continue;
                }
                if bytes[j] == b'"' {
                    s_str = true;
                    j += 1;
                    continue;
                }
                if bytes[j] == b'{' {
                    seen_brace = true;
                    depth += 1;
                } else if bytes[j] == b'}' && seen_brace {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        j += 1;
                        break;
                    }
                } else if bytes[j] == b';' && !seen_brace {
                    j += 1;
                    break;
                } else if bytes[j] == b'\n' {
                    out.push('\n');
                }
                j += 1;
            }
            i = j;
            continue;
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn has_allow_annotation(raw_src: &str, line_no: usize, marker: &str) -> bool {
    let lines: Vec<&str> = raw_src.lines().collect();
    has_allow_annotation_lines(&lines, line_no, marker)
}

fn has_allow_annotation_lines(lines: &[&str], line_no: usize, marker: &str) -> bool {
    has_allow_annotation_range(lines, line_no, line_no, marker)
}

fn has_allow_annotation_range(
    lines: &[&str],
    start_line_no: usize,
    end_line_no: usize,
    marker: &str,
) -> bool {
    let start_idx = start_line_no.saturating_sub(2);
    let end_idx = end_line_no.min(lines.len());
    let needle = format!("syathir:{marker}");
    lines
        .get(start_idx..end_idx)
        .map(|slice| slice.iter().any(|l| l.contains(&needle)))
        .unwrap_or(false)
}

fn is_controller_or_handler_path(rel: &str) -> bool {
    rel.ends_with("/controllers.rs")
        || rel.contains("/controllers/")
        || rel.ends_with("/handlers.rs")
        || rel.contains("/handlers/")
        || rel.ends_with("controllers.rs")
}

fn should_audit_handlers(rel: &str) -> bool {
    is_controller_or_handler_path(rel)
        || rel.starts_with("src/modules/")
        || rel.starts_with("src/http/")
        || rel.starts_with("src/routes/")
}

fn module_name_for_path(app_root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(app_root.join("src/modules")).ok()?;
    rel.components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .map(str::to_string)
}

fn strip_sql_comments(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let bytes = sql.as_bytes();
    let mut i = 0usize;
    let mut in_single = false;
    while i < bytes.len() {
        if in_single {
            out.push(bytes[i] as char);
            if bytes[i] == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'\'' {
            in_single = true;
            out.push('\'');
            i += 1;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let ch = sql[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_sql_string_literals(sql: &str) -> String {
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

fn split_sql_statements(sql: &str) -> Vec<&str> {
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

fn split_top_level_sql_commas(s: &str) -> Vec<&str> {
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

fn split_top_level_angles_parens_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut paren = 0usize;
    let mut angle = 0usize;
    let mut bracket = 0usize;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            '<' => angle += 1,
            '>' => {
                // Skip `->` or `=>`? Params rarely have `=>`; handle safely
                if !s[..i].ends_with('-') && !s[..i].ends_with('=') {
                    angle = angle.saturating_sub(1);
                }
            }
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            ',' if paren == 0 && angle == 0 && bracket == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_quote = false;
    let mut prev_escape = false;
    for (offset, ch) in s[open_idx..].char_indices() {
        if in_quote {
            if prev_escape {
                prev_escape = false;
            } else if ch == '\\' {
                prev_escape = true;
            } else if ch == '"' {
                in_quote = false;
            }
            continue;
        }
        match ch {
            '"' => in_quote = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open_idx + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_table_name_after(header: &str, skip_words: &[&str]) -> Option<String> {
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

fn tokenize_words(s: &str) -> Vec<String> {
    s.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';'))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn tokenize_sql(sql: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = sql.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if i + 1 < chars.len()
            && matches!(
                (c, chars[i + 1]),
                ('<', '=') | ('>', '=') | ('!', '=') | ('<', '>')
            )
        {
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

fn clean_sql_ident(tok: &str) -> String {
    let no_schema = tok.rsplit('.').next().unwrap_or(tok);
    no_schema
        .trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'))
        .to_ascii_lowercase()
}

fn is_ident_word(tok: &str) -> bool {
    let cleaned = tok.trim_matches(|c| matches!(c, '"' | '`'));
    !cleaned.is_empty()
        && cleaned
            .chars()
            .next()
            .map(|c| c.is_ascii_alphabetic() || c == '_')
            .unwrap_or(false)
}

fn is_system_table(tbl: &str) -> bool {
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

fn is_sql_keyword(upper: &str) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::check_schema;

    #[test]
    fn parses_create_and_alter_migrations_into_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let mig_dir = dir.path().join("database/migrations");
        fs::create_dir_all(&mig_dir).unwrap();
        fs::write(
            mig_dir.join("001_users.sql"),
            r#"
-- migrate:up
CREATE TABLE IF NOT EXISTS users (
    id INTEGER PRIMARY KEY,
    email TEXT NOT NULL,
    age INT
);
-- migrate:down
DROP TABLE users;
"#,
        )
        .unwrap();
        fs::write(
            mig_dir.join("002_alter_users.sql"),
            r#"
-- migrate:up
ALTER TABLE users ADD COLUMN role TEXT NOT NULL DEFAULT 'member';
ALTER TABLE users DROP COLUMN age;
ALTER TABLE users RENAME COLUMN email TO primary_email;
"#,
        )
        .unwrap();

        let catalog = parse_migrations_dir(dir.path());
        let cols = catalog.tables.get("users").unwrap();
        assert!(cols.contains("id"));
        assert!(cols.contains("primary_email"));
        assert!(cols.contains("role"));
        assert!(!cols.contains("email"));
        assert!(!cols.contains("age"));
    }

    #[test]
    fn detects_raw_sql_drift_cross_module_and_handler_violations() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        fs::create_dir_all(root.join("database/migrations")).unwrap();
        fs::write(
            root.join("database/migrations/001_init.sql"),
            r#"
-- migrate:up
CREATE TABLE users (id BIGINT PRIMARY KEY, email TEXT NOT NULL);
CREATE TABLE orders (id BIGINT PRIMARY KEY, user_id BIGINT NOT NULL);
"#,
        )
        .unwrap();

        fs::create_dir_all(root.join("src/modules/sales/models")).unwrap();
        fs::create_dir_all(root.join("src/modules/billing/repositories")).unwrap();
        fs::create_dir_all(root.join("src/modules/billing/controllers")).unwrap();

        fs::write(
            root.join("src/modules/sales/models/order.rs"),
            "#[derive(Record)]\n#[table = \"orders\"]\npub struct Order { pub id: i64 }\n",
        )
        .unwrap();

        fs::write(
            root.join("src/modules/billing/repositories/bad_repo.rs"),
            r#"
pub async fn find_bad(db: &Db) {
    let _ = db.query_all("SELECT nope FROM users").await;
    let _ = db.query_all("SELECT id FROM orders").await;
    let _ = db.query_all("SELECT id FROM ghost_table").await;
}
"#,
        )
        .unwrap();

        fs::write(
            root.join("src/modules/billing/controllers/bad_controller.rs"),
            r#"
pub async fn create(Json(p): Json<CreateDto>, Path(id): Path<i64>, Query(q): Query<SearchFilter>) -> ApiResult {
    let _ = db.query_one("SELECT email FROM users").await;
    Ok(())
}
pub async fn webhook_ok(
    // syathir:allow-raw-json
    Json(raw): Json<serde_json::Value>,
    PathId(id): PathId,
    Query(p): Query<PaginationParams>,
) -> ApiResult {
    Ok(())
}
"#,
        )
        .unwrap();

        let mut report = DiagnosticReport::default();
        validate_sql_drift_and_handlers(root, None, &mut report);

        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("column `users.nope` does not exist")),
            "expected column drift error, got: {:?}",
            report.errors
        );
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("table `ghost_table` does not exist")),
            "expected missing table drift error, got: {:?}",
            report.errors
        );
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("Cross-module raw SQL access") && e.contains("`orders`")),
            "expected cross-module table error, got: {:?}",
            report.errors
        );
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("Raw SQL is forbidden in controller/handler")),
            "expected controller raw SQL error, got: {:?}",
            report.errors
        );
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("Unvalidated `Json<T>` extractor") && e.contains("::create")),
            "expected unvalidated Json error on `create`, got: {:?}",
            report.errors
        );
        assert!(
            !report
                .errors
                .iter()
                .any(|e| e.contains("::webhook_ok")),
            "webhook_ok with annotation should pass, got: {:?}",
            report.errors
        );
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("Unvalidated numeric `Path<i64>`")),
            "expected unvalidated Path<i64> error, got: {:?}",
            report.errors
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("Raw `Query<SearchFilter>`")),
            "expected raw Query<SearchFilter> warning, got: {:?}",
            report.warnings
        );
        assert!(
            !report
                .warnings
                .iter()
                .any(|w| w.contains("Raw `Query<PaginationParams>`") || w.contains("::webhook_ok")),
            "PaginationParams must be exempt from Query warning, got: {:?}",
            report.warnings
        );
    }

    #[test]
    fn clean_generated_app_and_schema_parity_pass() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("schema.syathir"),
            "model Product {\n  id\n  name string\n  @timestamps\n}\n",
        )
        .unwrap();
        let schema = check_schema(&root.join("schema.syathir")).unwrap();

        fs::create_dir_all(root.join("database/migrations")).unwrap();
        fs::write(
            root.join("database/migrations/001_products.sql"),
            "-- migrate:up\nCREATE TABLE products (id INTEGER PRIMARY KEY, name TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);\n",
        )
        .unwrap();

        fs::create_dir_all(root.join("src/modules/catalog/controllers")).unwrap();
        fs::write(
            root.join("src/modules/catalog/controllers/product.rs"),
            "pub async fn show(db: Db, PathId(id): PathId, ValidatedJson(p): ValidatedJson<Dto>) -> ApiResult { Ok(()) }\n",
        )
        .unwrap();

        let mut report = DiagnosticReport::default();
        validate_sql_drift_and_handlers(root, Some(&schema), &mut report);
        assert!(report.is_clean(), "unexpected errors: {:?}", report.errors);
        assert!(report.warnings.is_empty(), "unexpected warnings: {:?}", report.warnings);
    }
}
