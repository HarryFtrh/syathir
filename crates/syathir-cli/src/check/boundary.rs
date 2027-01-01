use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{bail, Result};
use syn::visit::{self, Visit};

use super::{collect_rs_files, CheckConfig, DiagnosticReport};

const ALLOWED_PUBLIC_SUBMODS: &[&str] = &[
    "contracts",
    "contract",
    "api",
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
                        "Module `{mod_name}` exposes `{vis_str} mod {name};` publicly — keep internals private and re-export only through `pub mod contracts;`"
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
                        "Module `{mod_name}` re-exports private internals via `{vis_str} use {use_path};` in `mod.rs` — re-export only through `pub mod contracts;`"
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
        // Bound fixpoint iterations so conflicting #[cfg(...)]-gated duplicate aliases
        // targeting different modules can never oscillate infinitely.
        let max_iters = uses.len().saturating_add(1);
        for _ in 0..max_iters {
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

pub(super) fn validate_module_boundaries(app_root: &Path, report: &mut DiagnosticReport) {
    let cfg = CheckConfig::load(app_root);
    validate_module_boundaries_with(app_root, &cfg, report);
}

pub(super) fn validate_module_boundaries_with(
    app_root: &Path,
    cfg: &CheckConfig,
    report: &mut DiagnosticReport,
) {
    let modules_dir = app_root.join(&cfg.modules_dir);
    if !modules_dir.exists() {
        return;
    }

    let Ok(entries) = fs::read_dir(&modules_dir) else {
        return;
    };

    let mut module_dirs: Vec<(String, std::path::PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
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
                if !matches!(sub.first().map(String::as_str), Some("contracts" | "api")) {
                    boundary_violations += 1;
                    let sym = sub.join("::");
                    report.errors.push(format!(
                        "Module boundary violation in `{}`: `{mod_name}` imports `{crate_modules_prefix}::{target}::{sym}` directly instead of `{crate_modules_prefix}::{target}::contracts::*`",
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
