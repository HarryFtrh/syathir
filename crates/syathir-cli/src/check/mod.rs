mod boundary;
mod rules;
#[cfg(test)]
mod tests;

use std::fs;
use std::path::Path;

use anyhow::{bail, Result};

use super::schema::check_schema;

pub(crate) use boundary::enforce_module_boundaries;

#[derive(Debug, Default)]
pub struct DiagnosticReport {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub passed_checks: Vec<String>,
}

impl DiagnosticReport {
    pub fn is_clean(&self) -> bool {
        self.errors.is_empty()
    }

    pub fn print_summary(&self) {
        println!("\n=== Syathir Pre-flight Diagnostics ===");
        for passed in &self.passed_checks {
            println!("  [OK] {passed}");
        }
        for warning in &self.warnings {
            println!("  [WARN] {warning}");
        }
        for err in &self.errors {
            println!("  [FAIL] {err}");
        }
        println!("======================================\n");
    }
}

#[derive(Debug, Clone)]
pub struct CheckConfig {
    pub modules_dir: String,
    pub migrations_dir: String,
    pub tests_dir: String,
    pub require_tests: bool,
    pub require_docker: bool,
    pub tenant_columns: Vec<String>,
}

impl Default for CheckConfig {
    fn default() -> Self {
        Self {
            modules_dir: "src/modules".to_string(),
            migrations_dir: "db/migrations".to_string(),
            tests_dir: "tests".to_string(),
            require_tests: true,
            require_docker: true,
            tenant_columns: vec![
                "tenant_id".to_string(),
                "org_id".to_string(),
                "account_id".to_string(),
            ],
        }
    }
}

impl CheckConfig {
    pub fn load(app_root: &Path) -> Self {
        let mut cfg = Self::default();
        let candidates = [
            app_root.join("syathir.check.toml"),
            app_root.join("syathir.toml"),
        ];
        for path in candidates {
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let is_dedicated = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == "syathir.check.toml");
            let mut in_section = is_dedicated;
            for raw_line in raw.lines() {
                let line = raw_line.split('#').next().unwrap_or("").trim();
                if line.is_empty() {
                    continue;
                }
                if line.starts_with('[') && line.ends_with(']') {
                    in_section = line == "[check]";
                    continue;
                }
                if !in_section {
                    continue;
                }
                let Some((k, v)) = line.split_once('=') else {
                    continue;
                };
                let key = k.trim();
                let val = v.trim();
                let unquoted = val.trim_matches('"').trim_matches('\'');
                match key {
                    "modules_dir" if !unquoted.is_empty() => cfg.modules_dir = unquoted.to_string(),
                    "migrations_dir" if !unquoted.is_empty() => {
                        cfg.migrations_dir = unquoted.to_string()
                    }
                    "tests_dir" if !unquoted.is_empty() => cfg.tests_dir = unquoted.to_string(),
                    "require_tests" => cfg.require_tests = unquoted.eq_ignore_ascii_case("true"),
                    "require_docker" => cfg.require_docker = unquoted.eq_ignore_ascii_case("true"),
                    "tenant_columns" => {
                        let inner = val.trim().trim_start_matches('[').trim_end_matches(']');
                        let parsed: Vec<String> = inner
                            .split(',')
                            .map(|s| s.trim().trim_matches('"').trim_matches('\'').to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        if !parsed.is_empty() {
                            cfg.tenant_columns = parsed;
                        }
                    }
                    _ => {}
                }
            }
            break;
        }
        cfg
    }
}

pub fn run_preflight_check(app_root: &Path, schema_file: &Path) -> Result<()> {
    let mut report = DiagnosticReport::default();
    let cfg = CheckConfig::load(app_root);

    println!("Checking application at `{}`...", app_root.display());

    let schema = match check_schema(schema_file) {
        Ok(s) => {
            report.passed_checks.push(format!(
                "Schema `{}` parsed and resolved successfully ({} models, {} enums)",
                schema_file.display(),
                s.models.len(),
                s.enums.len()
            ));
            Some(s)
        }
        Err(e) => {
            report.errors.push(format!("Schema check failed: {e}"));
            None
        }
    };

    if let Some(ref s) = schema {
        rules::validate_tenant_invariants_with(s, &cfg, &mut report);
        rules::validate_foreign_key_targets(s, &mut report);
    }

    boundary::validate_module_boundaries_with(app_root, &cfg, &mut report);
    rules::validate_migration_fk_indexes_with(app_root, &cfg, &mut report);
    super::schema::sql_audit::validate_sql_drift_and_handlers(
        app_root,
        schema.as_ref(),
        &mut report,
    );
    rules::validate_supply_chain_and_tests_with(app_root, &cfg, &mut report);

    report.print_summary();

    if !report.is_clean() {
        bail!(
            "Pre-flight checks encountered {} error(s)",
            report.errors.len()
        );
    }

    println!("All pre-flight checks passed cleanly!");
    Ok(())
}

pub(crate) fn collect_rs_files_excluding(
    dir: &Path,
    exclude: Option<&Path>,
    out: &mut Vec<std::path::PathBuf>,
) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if exclude.is_some_and(|ex| p == ex) {
                continue;
            }
            if entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
                collect_rs_files_excluding(&p, exclude, out);
            } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(p);
            }
        }
    }
}

fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    collect_rs_files_excluding(dir, None, out);
}
