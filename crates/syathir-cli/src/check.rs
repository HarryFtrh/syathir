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
        let candidates = [app_root.join("syathir.check.toml"), app_root.join("syathir.toml")];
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
                    "migrations_dir" if !unquoted.is_empty() => cfg.migrations_dir = unquoted.to_string(),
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
        validate_tenant_invariants_with(s, &cfg, &mut report);
        validate_foreign_key_targets(s, &mut report);
    }

    validate_module_boundaries_with(app_root, &cfg, &mut report);
    validate_migration_fk_indexes_with(app_root, &cfg, &mut report);
    super::schema::sql_audit::validate_sql_drift_and_handlers(
        app_root,
        schema.as_ref(),
        &mut report,
    );
    validate_supply_chain_and_tests_with(app_root, &cfg, &mut report);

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

fn validate_tenant_invariants_with(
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

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn strip_line_comments(content: &str) -> String {
    content
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

fn extract_braced_content(s: &str) -> Option<(&str, &str)> {
    if !s.starts_with('{') {
        return None;
    }
    let mut depth = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&s[1..i], &s[i + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

fn extract_sym_token(s: &str) -> String {
    s.trim_start()
        .chars()
        .take_while(|c| is_ident_char(*c) || *c == ':' || *c == '*')
        .collect()
}

fn push_target_refs(target: &str, tail: &str, out: &mut Vec<(String, String)>) {
    let tail_trimmed = tail.trim_start();
    if let Some(after_colons) = tail_trimmed.strip_prefix("::") {
        let after_colons = after_colons.trim_start();
        if let Some((inside, _)) = extract_braced_content(after_colons) {
            for item in split_top_level_commas(inside) {
                let item = item.trim();
                if item.is_empty() {
                    continue;
                }
                let sym = extract_sym_token(item);
                out.push((target.to_string(), sym));
            }
        } else {
            let sym = extract_sym_token(after_colons);
            out.push((target.to_string(), sym));
        }
    } else {
        out.push((target.to_string(), String::new()));
    }
}

fn scan_prefix_refs(
    src: &str,
    prefix: &str,
    self_mod: &str,
    known_modules: Option<&std::collections::BTreeSet<String>>,
    refs: &mut Vec<(String, String)>,
) {
    let mut offset = 0;
    while let Some(rel_idx) = src[offset..].find(prefix) {
        let abs_idx = offset + rel_idx;
        let prev_is_ident = src[..abs_idx]
            .chars()
            .next_back()
            .map(is_ident_char)
            .unwrap_or(false);
        let after_start = abs_idx + prefix.len();
        offset = after_start;
        if prev_is_ident {
            continue;
        }
        let after = src[after_start..].trim_start();
        if let Some((inside, _)) = extract_braced_content(after) {
            for item in split_top_level_commas(inside) {
                let item = item.trim();
                let target: String = item.chars().take_while(|c| is_ident_char(*c)).collect();
                if target.is_empty() || target == self_mod {
                    continue;
                }
                if let Some(known) = known_modules {
                    if !known.contains(&target) {
                        continue;
                    }
                }
                push_target_refs(&target, &item[target.len()..], refs);
            }
        } else {
            let target: String = after.chars().take_while(|c| is_ident_char(*c)).collect();
            if target.is_empty() || target == self_mod {
                continue;
            }
            if let Some(known) = known_modules {
                if !known.contains(&target) {
                    continue;
                }
            }
            push_target_refs(&target, &after[target.len()..], refs);
        }
    }
}

fn scan_cross_module_refs(
    content: &str,
    self_mod: &str,
    known_modules: &std::collections::BTreeSet<String>,
) -> Vec<(String, String)> {
    let stripped = strip_line_comments(content);
    let mut refs = Vec::new();
    scan_prefix_refs(&stripped, "crate::modules::", self_mod, None, &mut refs);
    scan_prefix_refs(
        &stripped,
        "super::",
        self_mod,
        Some(known_modules),
        &mut refs,
    );
    refs
}

fn is_valid_api_sym(sym: &str) -> bool {
    sym == "api" || sym.starts_with("api::")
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

/// Fast fail-closed module boundary guard run before `syathir dev` / `syathir serve`.
/// Rejects cross-module internal imports, circular module dependencies, and leaked `pub mod` internals.
pub(crate) fn enforce_module_boundaries(app_root: &Path) -> Result<()> {
    let mut report = DiagnosticReport::default();
    validate_module_boundaries(app_root, &mut report);

    let leaked_pub: Vec<&String> = report
        .warnings
        .iter()
        .filter(|w| w.contains("pub mod "))
        .collect();

    if !report.errors.is_empty() || !leaked_pub.is_empty() {
        let mut msg = String::from("Refusing to start: module boundary violations detected:\n");
        for err in &report.errors {
            msg.push_str(&format!("  [ERROR] {err}\n"));
        }
        for leak in &leaked_pub {
            msg.push_str(&format!("  [ERROR] {leak}\n"));
        }
        msg.push_str("Fix the boundary violations above (or run `syathir check`) before starting the server.");
        bail!(msg);
    }
    Ok(())
}

fn validate_module_boundaries(app_root: &Path, report: &mut DiagnosticReport) {
    let cfg = CheckConfig::load(app_root);
    validate_module_boundaries_with(app_root, &cfg, report);
}

fn validate_module_boundaries_with(
    app_root: &Path,
    cfg: &CheckConfig,
    report: &mut DiagnosticReport,
) {
    let modules_dir = app_root.join(&cfg.modules_dir);
    if !modules_dir.exists() {
        return;
    }

    let entries = match fs::read_dir(&modules_dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    let mut module_dirs: Vec<(String, std::path::PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        if entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
            let path = entry.path();
            let mod_name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            module_dirs.push((mod_name, path));
        }
    }

    let known_modules: std::collections::BTreeSet<String> =
        module_dirs.iter().map(|(name, _)| name.clone()).collect();

    let module_count = module_dirs.len();
    let mut graph: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        std::collections::BTreeMap::new();
    let mut missing_mod_rs = 0usize;
    let mut boundary_violations = 0usize;

    for (mod_name, path) in &module_dirs {
        let mod_file = path.join("mod.rs");
        if !mod_file.exists() {
            missing_mod_rs += 1;
            report.errors.push(format!(
                "Module `{mod_name}` is missing an entrypoint `mod.rs`"
            ));
        } else if let Ok(mod_src) = fs::read_to_string(&mod_file) {
            for line in mod_src.lines() {
                let trimmed = line.trim();
                if matches!(
                    trimmed,
                    "pub mod model;"
                        | "pub mod models;"
                        | "pub mod handlers;"
                        | "pub mod controllers;"
                        | "pub mod requests;"
                        | "pub mod domain;"
                        | "pub mod routes;"
                        | "pub mod repositories;"
                        | "pub mod services;"
                        | "pub mod resources;"
                ) {
                    report.warnings.push(format!(
                        "Module `{mod_name}` exposes `{trimmed}` publicly — keep internals private and re-export only through `pub mod api;`"
                    ));
                }
            }
        }
        graph.entry(mod_name.clone()).or_default();

        let mut rs_files = Vec::new();
        collect_rs_files(path, &mut rs_files);
        for file in rs_files {
            let Ok(content) = fs::read_to_string(&file) else {
                continue;
            };
            for (target, sym) in scan_cross_module_refs(&content, mod_name, &known_modules) {
                if target == "enums" {
                    continue;
                }
                graph
                    .entry(mod_name.clone())
                    .or_default()
                    .insert(target.clone());
                if !is_valid_api_sym(&sym) {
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

    let cycles = detect_module_cycles(&graph);
    for cycle in &cycles {
        report.errors.push(format!(
            "Circular dependency detected between modules: {cycle}"
        ));
    }

    if module_count > 0 && missing_mod_rs == 0 && boundary_violations == 0 && cycles.is_empty() {
        report.passed_checks.push(format!(
            "Verified {module_count} bounded context module(s) in src/modules/ (0 boundary violations, 0 cycles)"
        ));
    }
}

#[cfg(test)]
fn validate_migration_fk_indexes(app_root: &Path, report: &mut DiagnosticReport) {
    validate_migration_fk_indexes_with(app_root, &CheckConfig::default(), report);
}

fn validate_migration_fk_indexes_with(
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
                            !(u == "CREATE" || u == "TABLE" || u == "IF" || u == "NOT" || u == "EXISTS")
                        })
                        .map(|s| s.trim_matches('"').to_string());
                    current_table = tname;
                } else if trimmed.starts_with(");") {
                    current_table = None;
                } else if upper.contains("REFERENCES ") && !upper.starts_with("--") {
                    if let (Some(tbl), Some(col)) = (&current_table, trimmed.split_whitespace().next()) {
                        let col_clean = col.trim_matches('"').to_string();
                        if col_clean != "FOREIGN" && !upper.contains("UNIQUE") && !upper.contains("PRIMARY KEY") {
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
        let needle = format!("on {} ({}", tbl.to_ascii_lowercase(), col.to_ascii_lowercase());
        let needle_nospace = format!("on {}({}", tbl.to_ascii_lowercase(), col.to_ascii_lowercase());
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
fn validate_supply_chain_and_tests(app_root: &Path, report: &mut DiagnosticReport) {
    validate_supply_chain_and_tests_with(app_root, &CheckConfig::default(), report);
}

fn validate_supply_chain_and_tests_with(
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
            "use crate::modules::inventory::api::reserve;\nuse crate::modules::enums::Role;\n",
        )
        .unwrap();

        let mut ok_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut ok_report);
        assert!(ok_report.is_clean(), "expected clean report, got: {:?}", ok_report.errors);
        assert!(ok_report.warnings.is_empty(), "expected no warnings, got: {:?}", ok_report.warnings);

        fs::write(inv.join("mod.rs"), "pub mod api;\npub mod models;\n").unwrap();
        let mut warn_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut warn_report);
        assert!(warn_report.warnings.iter().any(|w| w.contains("pub mod models;")));
        assert!(
            enforce_module_boundaries(dir.path()).is_err(),
            "enforce_module_boundaries must block leaked `pub mod models;` before dev/serve"
        );
        fs::write(inv.join("mod.rs"), "pub mod api;\nmod models;\n").unwrap();
        assert!(enforce_module_boundaries(dir.path()).is_ok());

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

    #[test]
    fn test_module_boundary_api_variants_comments_grouped_and_super() {
        let dir = tempfile::tempdir().unwrap();
        let sales = dir.path().join("src/modules/sales");
        let inv = dir.path().join("src/modules/inventory");
        fs::create_dir_all(&sales).unwrap();
        fs::create_dir_all(&inv).unwrap();
        fs::write(inv.join("mod.rs"), "pub mod api;\n").unwrap();
        fs::write(
            sales.join("mod.rs"),
            r#"
// use crate::modules::inventory::internal_secret;
use crate::modules::inventory::api;
use crate::modules::inventory::api as inv_api;
use crate::modules::inventory::api::reserve;
use crate::modules::inventory::{api};
use super::inventory::api as rel_api;
use super::local_helper::foo;
"#,
        )
        .unwrap();

        let mut ok_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut ok_report);
        assert!(
            ok_report.is_clean(),
            "expected clean report for valid api forms & comments, got: {:?}",
            ok_report.errors
        );

        // Grouped import violation
        fs::write(
            sales.join("mod.rs"),
            "use crate::modules::{inventory::internal_fn};\n",
        )
        .unwrap();
        let mut grouped_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut grouped_report);
        assert!(!grouped_report.is_clean());
        assert!(grouped_report
            .errors
            .iter()
            .any(|e| e.contains("Module boundary violation")));

        // Sibling relative super:: violation
        fs::write(sales.join("mod.rs"), "use super::inventory::internal_fn;\n").unwrap();
        let mut super_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut super_report);
        assert!(!super_report.is_clean());
        assert!(super_report
            .errors
            .iter()
            .any(|e| e.contains("Module boundary violation")));
    }

    #[test]
    fn test_missing_mod_rs_suppresses_ok_summary() {
        let dir = tempfile::tempdir().unwrap();
        let broken = dir.path().join("src/modules/broken");
        fs::create_dir_all(&broken).unwrap();

        let mut report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut report);
        assert!(!report.is_clean());
        assert!(
            report.passed_checks.is_empty(),
            "expected no [OK] summary when mod.rs is missing, got: {:?}",
            report.passed_checks
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_collect_rs_files_skips_symlink_loops() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("a.rs"), "// ok\n").unwrap();
        std::os::unix::fs::symlink(dir.path(), sub.join("loop")).unwrap();

        let mut out = Vec::new();
        collect_rs_files(dir.path(), &mut out);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn test_migration_fk_index_linter_detects_missing_and_present_indexes() {
        let dir = tempfile::tempdir().unwrap();
        let mig = dir.path().join("db/migrations");
        fs::create_dir_all(&mig).unwrap();
        fs::write(
            mig.join("001_create_orders.sql"),
            "CREATE TABLE orders (\n  id BIGSERIAL PRIMARY KEY,\n  customer_id BIGINT NOT NULL REFERENCES customers(id),\n  vendor_id BIGINT REFERENCES vendors(id)\n);\nCREATE INDEX idx_orders_customer ON orders (customer_id);\n",
        )
        .unwrap();

        let mut report = DiagnosticReport::default();
        validate_migration_fk_indexes(dir.path(), &mut report);
        assert!(report.is_clean());
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("orders.vendor_id"));
    }

    #[test]
    fn test_supply_chain_rejects_floating_branch_and_unlocked_docker() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        fs::write(
            root.join("Cargo.toml"),
            r#"[package]
name = "sample"
version = "0.1.0"
edition = "2021"

[dependencies]
syathir = { git = "https://github.com/HarryFtrh/syathir.git", branch = "master" }
"#,
        )
        .unwrap();
        fs::write(
            root.join("Dockerfile"),
            "FROM rust:1.85\nRUN cargo build --release --bin sample\n",
        )
        .unwrap();

        let mut bad = DiagnosticReport::default();
        validate_supply_chain_and_tests(root, &mut bad);
        assert!(!bad.is_clean());
        assert!(bad
            .errors
            .iter()
            .any(|e| e.contains("Unpinned git dependency in `Cargo.toml`")));
        assert!(bad
            .warnings
            .iter()
            .any(|w| w.contains("without `--locked`")));
        assert!(bad
            .warnings
            .iter()
            .any(|w| w.contains("No HTTP/API integration tests")));

        // Pinned rev + --locked + tests/*.rs passes cleanly with 0 errors and 0 warnings
        fs::write(
            root.join("Cargo.toml"),
            r#"[package]
name = "sample"
version = "0.1.0"
edition = "2021"

[dependencies]
syathir = { git = "https://github.com/HarryFtrh/syathir.git", rev = "bde3705a26441cc7fae4f9c0e3c604e3c5787c64" }
"#,
        )
        .unwrap();
        fs::write(
            root.join("Dockerfile"),
            "FROM rust:1.85\nRUN cargo build --release --locked --bin sample\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::write(root.join("tests/api_test.rs"), "#[test] fn ok() {}\n").unwrap();

        let mut clean = DiagnosticReport::default();
        validate_supply_chain_and_tests(root, &mut clean);
        assert!(clean.is_clean(), "unexpected errors: {:?}", clean.errors);
        assert!(clean.warnings.is_empty(), "unexpected warnings: {:?}", clean.warnings);
    }

    #[test]
    fn test_check_config_customizes_dirs_and_tenant_columns() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("syathir.check.toml"),
            r#"
modules_dir = "custom_modules"
migrations_dir = "db/mig"
tests_dir = "spec"
require_tests = false
require_docker = false
tenant_columns = ["workspace_id"]
"#,
        )
        .unwrap();
        let cfg = CheckConfig::load(root);
        assert_eq!(cfg.modules_dir, "custom_modules");
        assert_eq!(cfg.migrations_dir, "db/mig");
        assert_eq!(cfg.tests_dir, "spec");
        assert!(!cfg.require_tests);
        assert!(!cfg.require_docker);
        assert_eq!(cfg.tenant_columns, vec!["workspace_id".to_string()]);
    }
}
