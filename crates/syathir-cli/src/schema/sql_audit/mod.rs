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

/// Parses `-- migrate:up` SQL blocks from `db/migrations/*.sql` and Laravel-style
/// Rust Blueprint migrations from `db/migrations/*.rs` (excluding `mod.rs`) into
/// table->columns.
pub fn parse_migrations_dir(app_root: &Path) -> MigrationCatalog {
    let mut catalog = MigrationCatalog::default();
    let mig_dir = app_root.join("db/migrations");
    if !mig_dir.is_dir() {
        return catalog;
    }

    let mut migration_files: Vec<_> = fs::read_dir(&mig_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let ext = p.extension().and_then(|e| e.to_str());
            match ext {
                Some("sql") => true,
                Some("rs") => p.file_name().and_then(|n| n.to_str()) != Some("mod.rs"),
                _ => false,
            }
        })
        .collect();
    migration_files.sort();

    for path in migration_files {
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        match path.extension().and_then(|e| e.to_str()) {
            Some("sql") => {
                let up_sql = content.split("-- migrate:down").next().unwrap_or(&content);
                apply_migration_sql(up_sql, &mut catalog);
            }
            Some("rs") => {
                rust_migrations::apply_rust_migration(&content, &mut catalog);
            }
            _ => {}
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

    let close_idx = find_matching_sql_paren(stmt, open_idx).unwrap_or(stmt.len());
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
            || upper.starts_with("INDEX ")
            || upper.starts_with("KEY ")
            || upper.starts_with("FULLTEXT ")
            || upper.starts_with("SPATIAL ")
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
    let is_sep = |c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';');
    let mut pos = 0usize;
    let mut raw_table: Option<(&str, usize)> = None;

    while pos < stmt.len() {
        while let Some(ch) = stmt[pos..].chars().next() {
            if is_sep(ch) {
                pos += ch.len_utf8();
            } else {
                break;
            }
        }
        if pos >= stmt.len() {
            break;
        }
        let tok_start = pos;
        while let Some(ch) = stmt[pos..].chars().next() {
            if is_sep(ch) {
                break;
            }
            pos += ch.len_utf8();
        }
        let tok = &stmt[tok_start..pos];
        if tok.eq_ignore_ascii_case("ALTER")
            || tok.eq_ignore_ascii_case("TABLE")
            || tok.eq_ignore_ascii_case("ONLY")
            || tok.eq_ignore_ascii_case("IF")
            || tok.eq_ignore_ascii_case("EXISTS")
        {
            continue;
        }
        raw_table = Some((tok, pos));
        break;
    }

    let Some((raw_table, table_end)) = raw_table else {
        return;
    };
    let table = clean_sql_ident(raw_table);
    if table.is_empty() {
        return;
    }

    let rest = &stmt[table_end..];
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
                    .is_some_and(|w| w.eq_ignore_ascii_case("COLUMN"))
                {
                    pos += 1;
                }
                while words.get(pos).is_some_and(|w| {
                    w.eq_ignore_ascii_case("IF")
                        || w.eq_ignore_ascii_case("NOT")
                        || w.eq_ignore_ascii_case("EXISTS")
                }) {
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
                    .is_some_and(|w| w.eq_ignore_ascii_case("COLUMN"))
                {
                    pos += 1;
                }
                while words.get(pos).is_some_and(|w| {
                    w.eq_ignore_ascii_case("IF") || w.eq_ignore_ascii_case("EXISTS")
                }) {
                    pos += 1;
                }
                if let Some(col_tok) = words.get(pos) {
                    if let Some(cols) = catalog.tables.get_mut(&table) {
                        cols.remove(&clean_sql_ident(col_tok));
                    }
                }
            }
            "RENAME" => {
                if words.get(1).is_some_and(|w| w.eq_ignore_ascii_case("TO")) {
                    if let Some(new_tbl) = words.get(2) {
                        let existing = catalog.tables.remove(&table).unwrap_or_default();
                        catalog.tables.insert(clean_sql_ident(new_tbl), existing);
                    }
                } else {
                    let pos = if words
                        .get(1)
                        .is_some_and(|w| w.eq_ignore_ascii_case("COLUMN"))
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
                "Schema/migration drift: model `{}` expects table `{table}`, but it is missing from `db/migrations/` (run `syathir schema generate`).",
                model.name
            ));
            continue;
        };

        for field in &model.fields {
            let col = field.name.to_ascii_lowercase();
            if !mig_cols.contains(&col) {
                report.errors.push(format!(
                    "Schema/migration drift: column `{table}.{col}` declared on model `{}` is missing from `db/migrations/`.",
                    model.name
                ));
            }
        }
        if model.has_timestamps {
            for ts_col in ["created_at", "updated_at"] {
                if !mig_cols.contains(ts_col) {
                    report.errors.push(format!(
                        "Schema/migration drift: timestamp column `{table}.{ts_col}` for model `{}` is missing from `db/migrations/`.",
                        model.name
                    ));
                }
            }
        }
        if model.is_soft_deletes && !mig_cols.contains("deleted_at") {
            report.errors.push(format!(
                "Schema/migration drift: soft-delete column `{table}.deleted_at` for model `{}` is missing from `db/migrations/`.",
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

mod lexers;
mod rust_migrations;
mod sql_refs;

use lexers::*;
use sql_refs::*;

#[cfg(test)]
mod tests;
