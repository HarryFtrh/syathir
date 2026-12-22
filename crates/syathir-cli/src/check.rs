use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{bail, Result};
use syn::visit::{self, Visit};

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

const ALLOWED_PUBLIC_SUBMODS: &[&str] = &[
    "api",
    "contract",
    "contracts",
    "events",
    "dto",
    "dtos",
    "tests",
];

const KNOWN_PRIVATE_SUBMODS: &[&str] = &[
    "model",
    "models",
    "handlers",
    "handler",
    "controllers",
    "controller",
    "requests",
    "request",
    "domain",
    "routes",
    "route",
    "repositories",
    "repository",
    "repo",
    "services",
    "service",
    "resources",
    "resource",
    "internal",
    "internals",
    "db",
    "store",
];

#[derive(Debug, Clone)]
struct ResolvedUse {
    segments: Vec<String>,
    local_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AliasTarget {
    ModulesRoot,
    Module { target_mod: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolvedTarget {
    ModulesRoot,
    CrossModule { target: String, sub: Vec<String> },
}

fn flatten_use_tree(tree: &syn::UseTree, prefix: &mut Vec<String>, out: &mut Vec<ResolvedUse>) {
    match tree {
        syn::UseTree::Path(p) => {
            prefix.push(p.ident.to_string());
            flatten_use_tree(&p.tree, prefix, out);
            prefix.pop();
        }
        syn::UseTree::Name(n) => {
            let ident = n.ident.to_string();
            if ident == "self" {
                let local_name = prefix.last().cloned();
                out.push(ResolvedUse {
                    segments: prefix.clone(),
                    local_name,
                });
            } else {
                let mut segments = prefix.clone();
                segments.push(ident.clone());
                out.push(ResolvedUse {
                    segments,
                    local_name: Some(ident),
                });
            }
        }
        syn::UseTree::Rename(r) => {
            let ident = r.ident.to_string();
            let rename = r.rename.to_string();
            let local_name = (rename != "_").then_some(rename);
            if ident == "self" {
                out.push(ResolvedUse {
                    segments: prefix.clone(),
                    local_name,
                });
            } else {
                let mut segments = prefix.clone();
                segments.push(ident);
                out.push(ResolvedUse {
                    segments,
                    local_name,
                });
            }
        }
        syn::UseTree::Glob(_) => {
            let mut segments = prefix.clone();
            segments.push("*".to_string());
            out.push(ResolvedUse {
                segments,
                local_name: None,
            });
        }
        syn::UseTree::Group(g) => {
            for item in &g.items {
                flatten_use_tree(item, prefix, out);
            }
        }
    }
}

fn format_public_visibility(vis: &syn::Visibility) -> Option<String> {
    match vis {
        syn::Visibility::Public(_) => Some("pub".to_string()),
        syn::Visibility::Restricted(r) => {
            if r.path.is_ident("self") {
                None
            } else if r.path.is_ident("crate") {
                Some("pub(crate)".to_string())
            } else if r.path.is_ident("super") {
                Some("pub(super)".to_string())
            } else {
                let path_str = r
                    .path
                    .segments
                    .iter()
                    .map(|s| s.ident.to_string())
                    .collect::<Vec<_>>()
                    .join("::");
                Some(format!("pub(in {path_str})"))
            }
        }
        syn::Visibility::Inherited => None,
    }
}

fn path_escapes_module(attr_path: &str, base_depth: isize) -> bool {
    let normalized = attr_path.replace('\\', "/");
    if normalized.starts_with('/') || (normalized.len() >= 2 && normalized.as_bytes()[1] == b':') {
        return true;
    }
    let mut depth = base_depth;
    for seg in normalized.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                depth -= 1;
                if depth < 0 {
                    return true;
                }
            }
            _ => depth += 1,
        }
    }
    false
}

fn file_mod_depth(file: &Path, mod_root: &Path) -> usize {
    let rel = file
        .strip_prefix(mod_root)
        .unwrap_or_else(|_| Path::new("mod.rs"));
    let components = rel.components().count().max(1);
    let is_mod_rs = file.file_name().and_then(|n| n.to_str()) == Some("mod.rs");
    if is_mod_rs {
        components
    } else {
        components + 1
    }
}

fn modules_dir_segments(modules_dir: &str) -> Vec<String> {
    let normalized = modules_dir
        .trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_end_matches('/')
        .to_string();
    let rel = normalized.strip_prefix("src/").unwrap_or(&normalized);
    let segs: Vec<String> = rel
        .split('/')
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if segs.is_empty() {
        vec!["modules".to_string()]
    } else {
        segs
    }
}

fn check_mod_rs_visibility(
    syntax: &syn::File,
    mod_name: &str,
    modules_prefix: &[String],
    report: &mut DiagnosticReport,
    boundary_violations: &mut usize,
) {
    let mut declared_private_mods = BTreeSet::new();
    for item in &syntax.items {
        if let syn::Item::Mod(item_mod) = item {
            let name = item_mod.ident.to_string();
            if !ALLOWED_PUBLIC_SUBMODS.contains(&name.as_str()) {
                declared_private_mods.insert(name.clone());
                if let Some(vis_str) = format_public_visibility(&item_mod.vis) {
                    report.warnings.push(format!(
                        "Module `{mod_name}` exposes `{vis_str} mod {name};` publicly — keep internals private and re-export only through `pub mod api;`"
                    ));
                }
            }
        }
    }

    for item in &syntax.items {
        if let syn::Item::Use(item_use) = item {
            if item_use.leading_colon.is_some() {
                continue;
            }
            let Some(vis_str) = format_public_visibility(&item_use.vis) else {
                continue;
            };
            let mut resolved = Vec::new();
            let mut prefix = Vec::new();
            flatten_use_tree(&item_use.tree, &mut prefix, &mut resolved);
            for ru in resolved {
                let leaks_private = match ru.segments.as_slice() {
                    [first, sub, ..] if first == "self" => {
                        !ALLOWED_PUBLIC_SUBMODS.contains(&sub.as_str())
                    }
                    segs if segs.len() >= 1 + modules_prefix.len() + 2
                        && segs[0] == "crate"
                        && segs[1..1 + modules_prefix.len()] == *modules_prefix
                        && segs[1 + modules_prefix.len()] == mod_name =>
                    {
                        let sub = &segs[1 + modules_prefix.len() + 1];
                        !ALLOWED_PUBLIC_SUBMODS.contains(&sub.as_str())
                    }
                    [first, ..] if first != "crate" && first != "super" && first != "self" => {
                        !ALLOWED_PUBLIC_SUBMODS.contains(&first.as_str())
                            && (declared_private_mods.contains(first)
                                || KNOWN_PRIVATE_SUBMODS.contains(&first.as_str()))
                    }
                    _ => false,
                };
                if leaks_private {
                    *boundary_violations += 1;
                    let use_path = ru.segments.join("::");
                    report.errors.push(format!(
                        "Module `{mod_name}` re-exports private internals via `{vis_str} use {use_path};` in `mod.rs` — re-export only through `pub mod api;`"
                    ));
                }
            }
        }
    }
}

struct ModuleBoundaryVisitor<'a> {
    self_mod: &'a str,
    modules_prefix: &'a [String],
    known_modules: &'a BTreeSet<String>,
    file_dir_depth: isize,
    current_mod_depth: usize,
    alias_scopes: Vec<BTreeMap<String, AliasTarget>>,
    cross_refs: Vec<(String, Vec<String>)>,
    escaping_paths: Vec<String>,
}

impl<'a> ModuleBoundaryVisitor<'a> {
    fn new(
        self_mod: &'a str,
        modules_prefix: &'a [String],
        known_modules: &'a BTreeSet<String>,
        file: &Path,
        mod_root: &Path,
    ) -> Self {
        let rel_dir = file
            .parent()
            .and_then(|p| p.strip_prefix(mod_root).ok())
            .unwrap_or_else(|| Path::new(""));
        Self {
            self_mod,
            modules_prefix,
            known_modules,
            file_dir_depth: rel_dir.components().count() as isize,
            current_mod_depth: file_mod_depth(file, mod_root),
            alias_scopes: vec![BTreeMap::new()],
            cross_refs: Vec::new(),
            escaping_paths: Vec::new(),
        }
    }

    fn lookup_alias(&self, ident: &str) -> Option<&AliasTarget> {
        for scope in self.alias_scopes.iter().rev() {
            if let Some(target) = scope.get(ident) {
                return Some(target);
            }
        }
        None
    }

    fn insert_alias(&mut self, ident: String, target: AliasTarget) -> bool {
        if let Some(scope) = self.alias_scopes.last_mut() {
            match scope.get(&ident) {
                Some(existing) if existing == &target => false,
                _ => {
                    scope.insert(ident, target);
                    true
                }
            }
        } else {
            false
        }
    }

    fn resolve_under_modules_root(&self, rest: &[String]) -> Option<ResolvedTarget> {
        let Some((target, tail)) = rest.split_first() else {
            return Some(ResolvedTarget::ModulesRoot);
        };
        if target == self.self_mod || target == "enums" {
            return None;
        }
        Some(ResolvedTarget::CrossModule {
            target: target.clone(),
            sub: tail.to_vec(),
        })
    }

    fn resolve_segments(&self, segments: &[String]) -> Option<ResolvedTarget> {
        let (first, tail) = segments.split_first()?;

        if let Some(alias) = self.lookup_alias(first) {
            return match alias {
                AliasTarget::ModulesRoot => self.resolve_under_modules_root(tail),
                AliasTarget::Module { target_mod } => Some(ResolvedTarget::CrossModule {
                    target: target_mod.clone(),
                    sub: tail.to_vec(),
                }),
            };
        }

        let super_count = segments
            .iter()
            .take_while(|s| s.as_str() == "super")
            .count();
        if super_count > 0 {
            let rest = &segments[super_count..];
            let depth_after = self.current_mod_depth as isize - super_count as isize;
            return match depth_after {
                d if d > 0 => None,
                0 => {
                    let Some((target, sub)) = rest.split_first() else {
                        return Some(ResolvedTarget::ModulesRoot);
                    };
                    if target != self.self_mod
                        && target != "enums"
                        && self.known_modules.contains(target)
                    {
                        Some(ResolvedTarget::CrossModule {
                            target: target.clone(),
                            sub: sub.to_vec(),
                        })
                    } else {
                        None
                    }
                }
                d if d < 0 => {
                    let up = (-d) as usize;
                    if up <= self.modules_prefix.len() {
                        let expected = &self.modules_prefix[self.modules_prefix.len() - up..];
                        if rest.len() >= expected.len() && rest[..expected.len()] == *expected {
                            self.resolve_under_modules_root(&rest[expected.len()..])
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            };
        }

        if segments.len() > self.modules_prefix.len()
            && segments[0] == "crate"
            && segments[1..1 + self.modules_prefix.len()] == *self.modules_prefix
        {
            return self.resolve_under_modules_root(&segments[1 + self.modules_prefix.len()..]);
        }

        None
    }

    fn register_use_aliases(&mut self, uses: &[&syn::ItemUse]) {
        loop {
            let mut changed = false;
            for item_use in uses {
                if item_use.leading_colon.is_some() {
                    continue;
                }
                let mut resolved = Vec::new();
                let mut prefix = Vec::new();
                flatten_use_tree(&item_use.tree, &mut prefix, &mut resolved);
                for ru in resolved {
                    let Some(local_name) = ru.local_name else {
                        continue;
                    };
                    match self.resolve_segments(&ru.segments) {
                        Some(ResolvedTarget::ModulesRoot) => {
                            if self.insert_alias(local_name, AliasTarget::ModulesRoot) {
                                changed = true;
                            }
                        }
                        Some(ResolvedTarget::CrossModule { target, sub }) if sub.is_empty() => {
                            if self.insert_alias(
                                local_name,
                                AliasTarget::Module { target_mod: target },
                            ) {
                                changed = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn collect_item_aliases(&mut self, items: &[syn::Item]) {
        let uses: Vec<&syn::ItemUse> = items
            .iter()
            .filter_map(|item| match item {
                syn::Item::Use(u) => Some(u),
                _ => None,
            })
            .collect();
        self.register_use_aliases(&uses);
    }

    fn check_syn_path(&mut self, path: &syn::Path, limit: Option<usize>) {
        if path.leading_colon.is_some() {
            return;
        }
        let segments: Vec<String> = path
            .segments
            .iter()
            .take(limit.unwrap_or(usize::MAX))
            .map(|s| s.ident.to_string())
            .collect();
        if let Some(ResolvedTarget::CrossModule { target, sub }) = self.resolve_segments(&segments)
        {
            self.cross_refs.push((target, sub));
        }
    }
}

impl<'ast> Visit<'ast> for ModuleBoundaryVisitor<'_> {
    fn visit_file(&mut self, node: &'ast syn::File) {
        self.collect_item_aliases(&node.items);
        visit::visit_file(self, node);
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        for attr in &node.attrs {
            if let syn::Meta::NameValue(nv) = &attr.meta {
                if nv.path.is_ident("path") {
                    if let syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(lit_str),
                        ..
                    }) = &nv.value
                    {
                        let attr_path = lit_str.value();
                        if path_escapes_module(&attr_path, self.file_dir_depth) {
                            self.escaping_paths.push(attr_path);
                        }
                    }
                }
            }
        }

        if let Some((_, ref items)) = node.content {
            self.current_mod_depth += 1;
            let saved_scopes = std::mem::replace(&mut self.alias_scopes, vec![BTreeMap::new()]);
            self.collect_item_aliases(items);
            visit::visit_item_mod(self, node);
            self.alias_scopes = saved_scopes;
            self.current_mod_depth -= 1;
        } else {
            visit::visit_item_mod(self, node);
        }
    }

    fn visit_block(&mut self, node: &'ast syn::Block) {
        self.alias_scopes.push(BTreeMap::new());
        let uses: Vec<&syn::ItemUse> = node
            .stmts
            .iter()
            .filter_map(|stmt| match stmt {
                syn::Stmt::Item(syn::Item::Use(u)) => Some(u),
                _ => None,
            })
            .collect();
        self.register_use_aliases(&uses);
        visit::visit_block(self, node);
        self.alias_scopes.pop();
    }

    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        if node.leading_colon.is_some() {
            return;
        }
        let mut resolved = Vec::new();
        let mut prefix = Vec::new();
        flatten_use_tree(&node.tree, &mut prefix, &mut resolved);
        for ru in resolved {
            if let Some(ResolvedTarget::CrossModule { target, sub }) =
                self.resolve_segments(&ru.segments)
            {
                self.cross_refs.push((target, sub));
            }
        }
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        match &node.qself {
            None => self.check_syn_path(&node.path, None),
            Some(q) if q.position > 0 => self.check_syn_path(&node.path, Some(q.position)),
            Some(_) => {}
        }
        visit::visit_expr_path(self, node);
    }

    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        match &node.qself {
            None => self.check_syn_path(&node.path, None),
            Some(q) if q.position > 0 => self.check_syn_path(&node.path, Some(q.position)),
            Some(_) => {}
        }
        visit::visit_type_path(self, node);
    }

    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        if node.qself.is_none() {
            self.check_syn_path(&node.path, None);
        }
        visit::visit_expr_struct(self, node);
    }

    fn visit_pat_struct(&mut self, node: &'ast syn::PatStruct) {
        if node.qself.is_none() {
            self.check_syn_path(&node.path, None);
        }
        visit::visit_pat_struct(self, node);
    }

    fn visit_pat_tuple_struct(&mut self, node: &'ast syn::PatTupleStruct) {
        if node.qself.is_none() {
            self.check_syn_path(&node.path, None);
        }
        visit::visit_pat_tuple_struct(self, node);
    }

    fn visit_trait_bound(&mut self, node: &'ast syn::TraitBound) {
        self.check_syn_path(&node.path, None);
        visit::visit_trait_bound(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        if let Some((ref trait_path, _)) = node.trait_ {
            self.check_syn_path(trait_path, None);
        }
        visit::visit_item_impl(self, node);
    }
}

fn detect_module_cycles(graph: &BTreeMap<String, BTreeSet<String>>) -> Vec<String> {
    fn dfs(
        node: &str,
        graph: &BTreeMap<String, BTreeSet<String>>,
        state: &mut BTreeMap<String, u8>,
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

    let mut state = BTreeMap::new();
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
        .filter(|w| {
            w.contains("pub mod ")
                || w.contains("pub(crate) mod ")
                || w.contains("pub(super) mod ")
                || w.contains("exposes `pub(")
        })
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

    let known_modules: BTreeSet<String> =
        module_dirs.iter().map(|(name, _)| name.clone()).collect();
    let modules_prefix = modules_dir_segments(&cfg.modules_dir);
    let crate_modules_prefix = format!("crate::{}", modules_prefix.join("::"));

    let module_count = module_dirs.len();
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut missing_mod_rs = 0usize;
    let mut boundary_violations = 0usize;

    for (mod_name, path) in &module_dirs {
        let mod_file = path.join("mod.rs");
        if !mod_file.exists() {
            missing_mod_rs += 1;
            report.errors.push(format!(
                "Module `{mod_name}` is missing an entrypoint `mod.rs`"
            ));
        }
        graph.entry(mod_name.clone()).or_default();

        let mut rs_files = Vec::new();
        collect_rs_files(path, &mut rs_files);
        for file in rs_files {
            let Ok(content) = fs::read_to_string(&file) else {
                continue;
            };
            let rel = file.strip_prefix(app_root).unwrap_or(&file);
            let syntax = match syn::parse_file(&content) {
                Ok(parsed) => parsed,
                Err(err) => {
                    boundary_violations += 1;
                    report.errors.push(format!(
                        "Failed to parse `{}` as Rust AST for module boundary analysis: {err}",
                        rel.display()
                    ));
                    continue;
                }
            };

            if file == mod_file {
                check_mod_rs_visibility(
                    &syntax,
                    mod_name,
                    &modules_prefix,
                    report,
                    &mut boundary_violations,
                );
            }

            let mut visitor =
                ModuleBoundaryVisitor::new(mod_name, &modules_prefix, &known_modules, &file, path);
            visitor.visit_file(&syntax);

            for attr_path in visitor.escaping_paths {
                boundary_violations += 1;
                report.errors.push(format!(
                    "Module boundary violation in `{}`: `#[path = \"{}\"]` escapes module `{mod_name}` boundary",
                    rel.display(),
                    attr_path
                ));
            }
            for (target, sub) in visitor.cross_refs {
                if target == "enums" {
                    continue;
                }
                graph
                    .entry(mod_name.clone())
                    .or_default()
                    .insert(target.clone());
                if sub.is_empty() {
                    continue;
                }
                if sub.first().map(String::as_str) != Some("api") {
                    boundary_violations += 1;
                    let sym = sub.join("::");
                    report.errors.push(format!(
                        "Module boundary violation in `{}`: `{mod_name}` imports `{crate_modules_prefix}::{target}::{sym}` directly instead of `{crate_modules_prefix}::{target}::api::*`",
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
        assert!(
            ok_report.is_clean(),
            "expected clean report, got: {:?}",
            ok_report.errors
        );
        assert!(
            ok_report.warnings.is_empty(),
            "expected no warnings, got: {:?}",
            ok_report.warnings
        );

        fs::write(inv.join("mod.rs"), "pub mod api;\npub mod models;\n").unwrap();
        let mut warn_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut warn_report);
        assert!(warn_report
            .warnings
            .iter()
            .any(|w| w.contains("pub mod models;")));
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
        assert!(report
            .errors
            .iter()
            .any(|e| e.contains("Circular dependency")));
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
        assert!(
            clean.warnings.is_empty(),
            "unexpected warnings: {:?}",
            clean.warnings
        );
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

    #[test]
    fn test_module_boundary_catches_visibility_reexport_and_path_bypasses() {
        let dir = tempfile::tempdir().unwrap();
        let sales = dir.path().join("src/modules/sales");
        let inv = dir.path().join("src/modules/inventory");
        fs::create_dir_all(&sales).unwrap();
        fs::create_dir_all(&inv).unwrap();
        fs::write(inv.join("mod.rs"), "pub mod api;\n").unwrap();

        // 1. pub(crate) mod <private> bypass
        fs::write(
            sales.join("mod.rs"),
            "pub mod api;\npub(crate) mod repositories;\n",
        )
        .unwrap();
        let mut vis_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut vis_report);
        assert!(vis_report
            .warnings
            .iter()
            .any(|w| w.contains("pub(crate) mod repositories;")));
        assert!(enforce_module_boundaries(dir.path()).is_err());

        // 2. pub use <private>::* re-export bypass
        fs::write(sales.join("mod.rs"), "pub mod api;\npub use models::*;\n").unwrap();
        let mut reexport_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut reexport_report);
        assert!(!reexport_report.is_clean());
        assert!(reexport_report
            .errors
            .iter()
            .any(|e| e.contains("re-exports private internals")));
        assert!(enforce_module_boundaries(dir.path()).is_err());

        // 3. #[path = "../inventory/models.rs"] cross-module bypass
        fs::write(
            sales.join("mod.rs"),
            "pub mod api;\n#[path = \"../inventory/models.rs\"]\nmod stolen;\n",
        )
        .unwrap();
        let mut path_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut path_report);
        assert!(!path_report.is_clean());
        assert!(path_report
            .errors
            .iter()
            .any(|e| e.contains("#[path = \"../inventory/models.rs\"]")));
        assert!(enforce_module_boundaries(dir.path()).is_err());
    }

    #[test]
    fn test_ast_ignores_string_literals_and_block_comments() {
        let dir = tempfile::tempdir().unwrap();
        let orders = dir.path().join("src/modules/orders");
        let other = dir.path().join("src/modules/other");
        fs::create_dir_all(&orders).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("mod.rs"), "pub mod api;\n").unwrap();
        fs::write(
            orders.join("mod.rs"),
            r##"
pub mod api;

/* crate::modules::other::models */
/*
 * use crate::modules::other::models::Secret;
 * #[path = "../other/models.rs"]
 * pub mod models;
 */
pub fn doc_url() -> &'static str {
    let _url = "https://example.com//crate::modules::other::models";
    let _raw = r#"use crate::modules::other::models::Secret; #[path = "../other/models.rs"]"#;
    _url
}
"##,
        )
        .unwrap();

        let mut report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut report);
        assert!(
            report.is_clean(),
            "expected no errors for string literals and block comments, got: {:?}",
            report.errors
        );
        assert!(
            report.warnings.is_empty(),
            "expected no warnings, got: {:?}",
            report.warnings
        );
    }

    #[test]
    fn test_ast_catches_module_aliases_and_inline_paths() {
        let dir = tempfile::tempdir().unwrap();
        let orders = dir.path().join("src/modules/orders");
        let other = dir.path().join("src/modules/other");
        fs::create_dir_all(&orders).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("mod.rs"), "pub mod api;\n").unwrap();

        // 1. Alias to crate::modules via `{self as m}`
        fs::write(
            orders.join("mod.rs"),
            r#"
pub mod api;
use crate::modules::{self as m};
fn f() {
    m::other::models::Secret::get();
}
"#,
        )
        .unwrap();
        let mut alias_root_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut alias_root_report);
        assert!(
            !alias_root_report.is_clean(),
            "expected violation for `m::other::models::Secret::get()`"
        );
        assert!(alias_root_report
            .errors
            .iter()
            .any(|e| e.contains("crate::modules::other::models::Secret::get")));

        // 2. Alias to sibling module `use crate::modules::other as o;`
        fs::write(
            orders.join("mod.rs"),
            r#"
pub mod api;
use crate::modules::other as o;
fn ok() {
    o::api::allowed();
}
"#,
        )
        .unwrap();
        let mut alias_ok_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut alias_ok_report);
        assert!(
            alias_ok_report.is_clean(),
            "expected `o::api::allowed()` to be clean, got: {:?}",
            alias_ok_report.errors
        );

        fs::write(
            orders.join("mod.rs"),
            r#"
pub mod api;
use crate::modules::other as o;
fn bad(_s: o::models::Secret) {
    o::models::Secret::get();
}
"#,
        )
        .unwrap();
        let mut alias_bad_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut alias_bad_report);
        assert!(!alias_bad_report.is_clean());
        assert!(alias_bad_report
            .errors
            .iter()
            .any(|e| e.contains("crate::modules::other::models::Secret")));

        // 3. Direct inline ExprPath and TypePath without `use`
        fs::write(
            orders.join("mod.rs"),
            r#"
pub mod api;
fn inline_bypass(_x: crate::modules::other::models::Foo) {
    crate::modules::other::models::Foo::leak();
}
"#,
        )
        .unwrap();
        let mut inline_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut inline_report);
        assert!(!inline_report.is_clean());
        assert!(inline_report
            .errors
            .iter()
            .any(|e| e.contains("crate::modules::other::models::Foo")));
    }

    #[test]
    fn test_ast_super_depth_resolution_and_path_escape() {
        let dir = tempfile::tempdir().unwrap();
        let orders = dir.path().join("src/modules/orders");
        let users = dir.path().join("src/modules/users");
        let other = dir.path().join("src/modules/other");
        fs::create_dir_all(&orders).unwrap();
        fs::create_dir_all(&users).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(users.join("mod.rs"), "pub mod api;\n").unwrap();
        fs::write(other.join("mod.rs"), "pub mod api;\n").unwrap();
        fs::write(
            orders.join("mod.rs"),
            "pub mod api;\nmod sub;\nmod users;\n",
        )
        .unwrap();
        fs::write(orders.join("users.rs"), "pub fn local_helper() {}\n").unwrap();

        // `super::users` inside `orders/sub.rs` refers to `orders::users`, NOT sibling module `users`
        fs::write(
            orders.join("sub.rs"),
            "use super::users::local_helper;\npub fn run() { local_helper(); }\n",
        )
        .unwrap();
        let mut ok_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut ok_report);
        assert!(
            ok_report.is_clean(),
            "expected no false positive for `super::users` inside `orders/sub.rs`, got: {:?}",
            ok_report.errors
        );

        // `super::super::users::models::Secret` inside `orders/sub.rs` DOES cross module boundary
        fs::write(
            orders.join("sub.rs"),
            "use super::super::users::models::Secret;\n",
        )
        .unwrap();
        let mut super_bad_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut super_bad_report);
        assert!(!super_bad_report.is_clean());
        assert!(super_bad_report
            .errors
            .iter()
            .any(|e| e.contains("crate::modules::users::models::Secret")));

        // `#[path = "../other/models.rs"] mod stolen;` is caught via AST ItemMod attribute
        fs::write(
            orders.join("sub.rs"),
            "#[path = \"../other/models.rs\"]\nmod stolen;\n",
        )
        .unwrap();
        let mut path_report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut path_report);
        assert!(!path_report.is_clean());
        assert!(path_report
            .errors
            .iter()
            .any(|e| e.contains("#[path = \"../other/models.rs\"]")));
    }

    #[test]
    fn test_ast_mod_rs_visibility_and_reexport_leaks() {
        let dir = tempfile::tempdir().unwrap();
        let orders = dir.path().join("src/modules/orders");
        fs::create_dir_all(&orders).unwrap();

        fs::write(
            orders.join("mod.rs"),
            r#"
pub mod api;
pub(crate) mod models;
pub(super) mod services;
pub use models::*;
pub use self::repository::*;
pub(crate) use models::Order;
"#,
        )
        .unwrap();

        let mut report = DiagnosticReport::default();
        validate_module_boundaries(dir.path(), &mut report);
        assert!(report
            .warnings
            .iter()
            .any(|w| w.contains("pub(crate) mod models;")));
        assert!(report
            .warnings
            .iter()
            .any(|w| w.contains("pub(super) mod services;")));
        assert!(report
            .errors
            .iter()
            .any(|e| e.contains("pub use models::*;")));
        assert!(report
            .errors
            .iter()
            .any(|e| e.contains("pub use self::repository::*;")));
        assert!(report
            .errors
            .iter()
            .any(|e| e.contains("pub(crate) use models::Order;")));
        assert!(enforce_module_boundaries(dir.path()).is_err());
    }

    #[test]
    fn test_ast_enforces_boundaries_for_custom_modules_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("syathir.toml"),
            "[check]\nmodules_dir = \"src/domains\"\n",
        )
        .unwrap();

        let orders = root.join("src/domains/orders");
        let billing = root.join("src/domains/billing");
        fs::create_dir_all(&orders).unwrap();
        fs::create_dir_all(&billing).unwrap();
        fs::write(billing.join("mod.rs"), "pub mod api;\n").unwrap();
        fs::write(
            orders.join("mod.rs"),
            r#"
pub mod api;
use crate::domains::{self as d};
fn bad() {
    d::billing::models::Invoice::secret();
}
"#,
        )
        .unwrap();

        let mut report = DiagnosticReport::default();
        validate_module_boundaries(root, &mut report);
        assert!(
            !report.is_clean(),
            "expected violation under custom modules_dir `src/domains`"
        );
        assert!(report
            .errors
            .iter()
            .any(|e| e.contains("crate::domains::billing::models::Invoice::secret")));
    }
}
