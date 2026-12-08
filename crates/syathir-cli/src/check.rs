use std::fs;
use std::path::Path;

use anyhow::{bail, Result};

use super::schema::check_schema;
use super::schema::ir::Schema;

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

pub fn run_preflight_check(app_root: &Path, schema_file: &Path) -> Result<()> {
    let mut report = DiagnosticReport::default();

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
        validate_tenant_invariants(s, &mut report);
        validate_foreign_key_targets(s, &mut report);
    }

    validate_module_boundaries(app_root, &mut report);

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

fn validate_tenant_invariants(schema: &Schema, report: &mut DiagnosticReport) {
    let mut tenant_models = 0;
    for model in &schema.models {
        if model.is_tenant_scoped {
            tenant_models += 1;
            let field_names: Vec<&str> = model.fields.iter().map(|f| f.name.as_str()).collect();

            let has_tenant = field_names.contains(&"tenant_id")
                || field_names.contains(&"org_id")
                || field_names.contains(&"account_id");

            if !has_tenant {
                report.errors.push(format!(
                    "Model `{}` is marked @tenant but lacks a tenant identifier (`tenant_id`, `org_id`, or `account_id`). Under Fail-Closed RLS, records without a tenant identifier are inaccessible.",
                    model.name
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

fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                collect_rs_files(&p, out);
            } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(p);
            }
        }
    }
}

fn scan_cross_module_refs(content: &str, self_mod: &str) -> Vec<(String, String)> {
    let mut refs = Vec::new();
    let needle = "crate::modules::";
    for line in content.lines() {
        let mut rest = line;
        while let Some(idx) = rest.find(needle) {
            let after = &rest[idx + needle.len()..];
            let target: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !target.is_empty() && target != self_mod {
                let tail = &after[target.len()..];
                let sym = tail.strip_prefix("::").unwrap_or("");
                refs.push((target, sym.to_string()));
            }
            rest = after;
        }
    }
    refs
}

fn detect_module_cycles(
    graph: &std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
) -> Vec<String> {
    fn dfs(
        node: &str,
        graph: &std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
        state: &mut std::collections::BTreeMap<String, u8>,
        stack: &mut Vec<String>,
        cycles: &mut Vec<String>,
    ) {
        state.insert(node.to_string(), 1);
        stack.push(node.to_string());
        if let Some(neighbors) = graph.get(node) {
            for next in neighbors {
                match state.get(next).copied().unwrap_or(0) {
                    0 => dfs(next, graph, state, stack, cycles),
                    1 => {
                        if let Some(pos) = stack.iter().position(|s| s == next) {
                            let mut path: Vec<String> = stack[pos..].to_vec();
                            path.push(next.clone());
                            cycles.push(path.join(" -> "));
                        }
                    }
                    _ => {}
                }
            }
        }
        stack.pop();
        state.insert(node.to_string(), 2);
    }

    let mut state = std::collections::BTreeMap::new();
    let mut stack = Vec::new();
    let mut cycles = Vec::new();
    for node in graph.keys() {
        if state.get(node).copied().unwrap_or(0) == 0 {
            dfs(node, graph, &mut state, &mut stack, &mut cycles);
        }
    }
    cycles
}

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
    let mut graph: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        std::collections::BTreeMap::new();
    let mut boundary_violations = 0usize;

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            module_count += 1;
            let mod_name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let mod_file = path.join("mod.rs");
            if !mod_file.exists() {
                report.errors.push(format!(
                    "Module `{mod_name}` is missing an entrypoint `mod.rs`"
                ));
            } else if let Ok(mod_src) = fs::read_to_string(&mod_file) {
                for line in mod_src.lines() {
                    let trimmed = line.trim();
                    if trimmed == "pub mod model;" || trimmed == "pub mod handlers;" {
                        report.warnings.push(format!(
                            "Module `{mod_name}` exposes `{trimmed}` publicly — keep internals private and re-export only through `pub mod api;`"
                        ));
                    }
                }
            }
            graph.entry(mod_name.clone()).or_default();

            let mut rs_files = Vec::new();
            collect_rs_files(&path, &mut rs_files);
            for file in rs_files {
                let Ok(content) = fs::read_to_string(&file) else {
                    continue;
                };
                for (target, sym) in scan_cross_module_refs(&content, &mod_name) {
                    graph.entry(mod_name.clone()).or_default().insert(target.clone());
                    let via_api = sym == "api" || sym.starts_with("api::");
                    if !via_api {
                        boundary_violations += 1;
                        let rel = file.strip_prefix(app_root).unwrap_or(&file);
                        report.errors.push(format!(
                            "Module boundary violation in `{}`: `{mod_name}` imports `crate::modules::{target}::{sym}` directly instead of `crate::modules::{target}::api::*`",
                            rel.display()
                        ));
                    }
                }
            }
        }
    }

    let cycles = detect_module_cycles(&graph);
    for cycle in &cycles {
        report.errors.push(format!(
            "Circular dependency detected between modules: {cycle}"
        ));
    }

    if module_count > 0 && boundary_violations == 0 && cycles.is_empty() {
        report.passed_checks.push(format!(
            "Verified {module_count} bounded context module(s) in src/modules/ (0 boundary violations, 0 cycles)"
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
        assert!(report.is_clean());

        report.errors.push("Error A".into());
        assert!(!report.is_clean());
    }

    #[test]
    fn test_module_boundary_allows_api_and_rejects_internal_import() {
        let dir = tempfile::tempdir().unwrap();
        let sales = dir.path().join("src/modules/sales");
        let inv = dir.path().join("src/modules/inventory");
        fs::create_dir_all(&sales).unwrap();
        fs::create_dir_all(&inv).unwrap();
        fs::write(inv.join("mod.rs"), "pub mod api;\n").unwrap();
        fs::write(inv.join("api.rs"), "pub fn reserve() {}\n").unwrap();
        fs::write(
            sales.join("mod.rs"),
            "use crate::modules::inventory::api::reserve;\n",
        )
        .unwrap();

        let mut ok_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut ok_report);
        assert!(ok_report.is_clean(), "expected clean report, got: {:?}", ok_report.errors);

        fs::write(
            sales.join("mod.rs"),
            "use crate::modules::inventory::internal_fn;\n",
        )
        .unwrap();
        let mut bad_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut bad_report);
        assert!(!bad_report.is_clean());
        assert!(bad_report.errors[0].contains("Module boundary violation"));
    }

    #[test]
    fn test_module_boundary_detects_circular_dependency() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("src/modules/alpha");
        let b = dir.path().join("src/modules/beta");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("mod.rs"), "use crate::modules::beta::api::ping;\n").unwrap();
        fs::write(b.join("mod.rs"), "use crate::modules::alpha::api::pong;\n").unwrap();

        let mut report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut report);
        assert!(!report.is_clean());
        assert!(report.errors.iter().any(|e| e.contains("Circular dependency")));
    }
}
