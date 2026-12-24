use std::fs;
use std::path::Path;

use crate::schema::ir::Schema;

use super::{collect_rs_files, CheckConfig, DiagnosticReport};

pub(super) fn validate_tenant_invariants_with(
    schema: &Schema,
    cfg: &CheckConfig,
    report: &mut DiagnosticReport,
) {
    let mut tenant_models = 0;
    for model in &schema.models {
        if model.is_tenant_scoped {
            tenant_models += 1;
            let field_names: Vec<&str> = model.fields.iter().map(|f| f.name.as_str()).collect();

            let has_tenant = cfg
                .tenant_columns
                .iter()
                .any(|col| field_names.contains(&col.as_str()));

            if !has_tenant {
                report.errors.push(format!(
                    "Model `{}` is marked @tenant but lacks a configured tenant identifier ({}). Under Fail-Closed RLS, records without a tenant identifier are inaccessible.",
                    model.name,
                    cfg.tenant_columns.join(", ")
                ));
            } else {
                report.passed_checks.push(format!(
                    "Model `{}` complies with Fail-Closed RLS tenant scoping",
                    model.name
                ));
            }
        }
    }

    if tenant_models > 0 {
        report.passed_checks.push(format!(
            "Verified {tenant_models} multi-tenant model(s) for RLS compliance"
        ));
    }
}

pub(super) fn validate_foreign_key_targets(schema: &Schema, report: &mut DiagnosticReport) {
    let model_names: Vec<&str> = schema.models.iter().map(|m| m.name.as_str()).collect();

    for model in &schema.models {
        for field in &model.fields {
            if let Some(ref fk) = field.foreign_key {
                if !model_names.contains(&fk.target_model_name.as_str()) {
                    report.errors.push(format!(
                        "Field `{}.{}` defines foreign key to unknown model `{}`",
                        model.name, field.name, fk.target_model_name
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
pub(super) fn validate_migration_fk_indexes(app_root: &Path, report: &mut DiagnosticReport) {
    validate_migration_fk_indexes_with(app_root, &CheckConfig::default(), report);
}

pub(super) fn validate_migration_fk_indexes_with(
    app_root: &Path,
    cfg: &CheckConfig,
    report: &mut DiagnosticReport,
) {
    let mig_dir = app_root.join(&cfg.migrations_dir);
    if !mig_dir.is_dir() {
        return;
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

    let mut fk_cols: Vec<(String, String)> = Vec::new();
    let mut all_sql = String::new();
    for path in &sql_files {
        if let Ok(content) = fs::read_to_string(path) {
            let up_part = content.split("-- migrate:down").next().unwrap_or(&content);
            all_sql.push_str(up_part);
            all_sql.push('\n');

            let mut current_table: Option<String> = None;
            for line in up_part.lines() {
                let trimmed = line.trim();
                let upper = trimmed.to_ascii_uppercase();
                if upper.starts_with("CREATE TABLE") {
                    let parts: Vec<&str> = trimmed
                        .split(|c: char| c.is_whitespace() || c == '(')
                        .filter(|s| !s.is_empty())
                        .collect();
                    let tname = parts
                        .iter()
                        .find(|s| {
                            let u = s.to_ascii_uppercase();
                            !(u == "CREATE"
                                || u == "TABLE"
                                || u == "IF"
                                || u == "NOT"
                                || u == "EXISTS")
                        })
                        .map(|s| s.trim_matches('"').to_string());
                    current_table = tname;
                } else if trimmed.starts_with(");") {
                    current_table = None;
                } else if upper.contains("REFERENCES ") && !upper.starts_with("--") {
                    if let (Some(tbl), Some(col)) =
                        (&current_table, trimmed.split_whitespace().next())
                    {
                        let col_clean = col.trim_matches('"').to_string();
                        if col_clean != "FOREIGN"
                            && !upper.contains("UNIQUE")
                            && !upper.contains("PRIMARY KEY")
                        {
                            fk_cols.push((tbl.clone(), col_clean));
                        }
                    }
                }
            }
        }
    }

    let lower_sql = all_sql.to_ascii_lowercase();
    let mut missing = 0usize;
    for (tbl, col) in &fk_cols {
        let needle = format!(
            "on {} ({}",
            tbl.to_ascii_lowercase(),
            col.to_ascii_lowercase()
        );
        let needle_nospace = format!(
            "on {}({}",
            tbl.to_ascii_lowercase(),
            col.to_ascii_lowercase()
        );
        if !lower_sql.contains(&needle) && !lower_sql.contains(&needle_nospace) {
            report.warnings.push(format!(
                "Migration FK `{tbl}.{col}` has no leading CREATE INDEX (add an index to prevent seq scans on JOIN/DELETE)"
            ));
            missing += 1;
        }
    }
    if missing == 0 && !fk_cols.is_empty() {
        report.passed_checks.push(format!(
            "All {} migration foreign keys have matching indexes",
            fk_cols.len()
        ));
    }
}

#[cfg(test)]
pub(super) fn validate_supply_chain_and_tests(app_root: &Path, report: &mut DiagnosticReport) {
    validate_supply_chain_and_tests_with(app_root, &CheckConfig::default(), report);
}

pub(super) fn validate_supply_chain_and_tests_with(
    app_root: &Path,
    cfg: &CheckConfig,
    report: &mut DiagnosticReport,
) {
    let cargo_toml = app_root.join("Cargo.toml");
    if let Ok(content) = fs::read_to_string(&cargo_toml) {
        let mut floating_deps = Vec::new();
        for (idx, raw) in content.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.contains("git =")
                && line.contains("branch =")
                && !line.contains("rev =")
                && !line.contains("tag =")
            {
                floating_deps.push(idx + 1);
                report.errors.push(format!(
                    "Unpinned git dependency in `Cargo.toml` (line {}): uses floating `branch = ...` without `rev = \"...\"` or `tag = \"...\"`; pin an immutable commit/tag so builds remain reproducible.",
                    idx + 1
                ));
            }
        }
        if floating_deps.is_empty() {
            report.passed_checks.push(
                "Cargo.toml dependency pinning check passed (no floating git branch deps)".into(),
            );
        }
    }

    if cfg.require_docker {
        for df_name in ["Dockerfile", "Dockerfile.prod"] {
            let df_path = app_root.join(df_name);
            if let Ok(content) = fs::read_to_string(&df_path) {
                let has_unlocked_build = content.lines().any(|raw| {
                    let line = raw.trim();
                    !line.starts_with('#')
                        && line.contains("cargo build")
                        && !line.contains("--locked")
                });
                if has_unlocked_build {
                    report.warnings.push(format!(
                        "`{df_name}` invokes `cargo build` without `--locked`; pass `--locked` so container builds fail instead of drifting from Cargo.lock."
                    ));
                }
            }
        }
    }

    let tests_dir = app_root.join(&cfg.tests_dir);
    let mut integration_tests = Vec::new();
    if tests_dir.is_dir() {
        collect_rs_files(&tests_dir, &mut integration_tests);
    }
    if integration_tests.is_empty() && cfg.require_tests {
        report.warnings.push(
            "No HTTP/API integration tests found in `tests/*.rs`; add integration tests using `syathir::testing::TestClient` for auth/CSRF, DB transactions, worker, and SSE flows."
                .into(),
        );
    } else if !integration_tests.is_empty() {
        report.passed_checks.push(format!(
            "Found {} integration test file(s) in `{}`",
            integration_tests.len(),
            cfg.tests_dir
        ));
    }
}
