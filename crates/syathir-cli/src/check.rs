//! Static pre-flight diagnostics analyzer (Pavex-inspired).
//!
//! Validates schema integrity, Fail-Closed multi-tenancy rules, cross-module FK references,
//! and architecture boundary constraints before code compilation.

use std::fs;
use std::path::Path;

use anyhow::{bail, Result};

use super::schema::check_schema;
use super::schema::ir::Schema;

/// Diagnostics report containing errors and warnings.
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

/// Run comprehensive pre-flight verification on application root.
pub fn run_preflight_check(app_root: &Path, schema_file: &Path) -> Result<()> {
    let mut report = DiagnosticReport::default();

    println!("Checking application at `{}`...", app_root.display());

    // 1. Check Schema DSL Syntax and Semantic IR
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

    // 2. Validate Fail-Closed Multi-Tenancy invariants
    if let Some(ref s) = schema {
        validate_tenant_invariants(s, &mut report);
        validate_foreign_key_targets(s, &mut report);
    }

    // 3. Validate Module Boundaries
    validate_module_boundaries(app_root, &mut report);

    // 4. Output Summary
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

/// Verify that every model with @tenant has fail-closed isolation columns.
fn validate_tenant_invariants(schema: &Schema, report: &mut DiagnosticReport) {
    let mut tenant_models = 0;
    for model in &schema.models {
        if model.is_tenant_scoped {
            tenant_models += 1;
            let field_names: Vec<&str> = model.fields.iter().map(|f| f.name.as_str()).collect();

            let has_tenant = field_names.contains(&"tenant_id")
                || field_names.contains(&"org_id")
                || field_names.contains(&"account_id");
            let has_location = field_names.contains(&"location_id")
                || field_names.contains(&"branch_id");

            if !has_tenant {
                report.errors.push(format!(
                    "Model `{}` is marked @tenant but lacks a tenant identifier (`tenant_id`, `org_id`, or `account_id`). Under Fail-Closed RLS, records without a tenant identifier are inaccessible.",
                    model.name
                ));
            }

            if !has_location {
                report.errors.push(format!(
                    "Model `{}` is marked @tenant but lacks a branch/location identifier (`location_id` or `branch_id`). Under Multi-Branch Fail-Closed RLS, branch isolation cannot be guaranteed.",
                    model.name
                ));
            }

            if has_tenant && has_location {
                report.passed_checks.push(format!(
                    "Model `{}` complies with Multi-Tenant & Multi-Branch Fail-Closed RLS",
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

/// Verify that foreign key targets point to existing models.
fn validate_foreign_key_targets(schema: &Schema, report: &mut DiagnosticReport) {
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

/// Verify modular monolith architecture rules (e.g. src/modules/).
fn validate_module_boundaries(app_root: &Path, report: &mut DiagnosticReport) {
    let modules_dir = app_root.join("src/modules");
    if !modules_dir.exists() {
        return;
    }

    let entries = match fs::read_dir(&modules_dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    let mut module_count = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            module_count += 1;
            let mod_file = path.join("mod.rs");
            if !mod_file.exists() {
                report.errors.push(format!(
                    "Module `{}` is missing an entrypoint `mod.rs`",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
        }
    }

    if module_count > 0 {
        report.passed_checks.push(format!(
            "Verified {module_count} bounded context module(s) in src/modules/"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_diagnostic_report_clean() {
        let mut report = DiagnosticReport::default();
        report.passed_checks.push("Check A passed".into());
        assert!(report.is_clean());

        report.warnings.push("Warning A".into());
        assert!(report.is_clean()); // Warnings don't fail the build

        report.errors.push("Error A".into());
        assert!(!report.is_clean());
    }
}
