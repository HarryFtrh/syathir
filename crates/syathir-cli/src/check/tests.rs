use super::boundary::validate_module_boundaries;
use super::rules::{validate_migration_fk_indexes, validate_supply_chain_and_tests};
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
fn test_module_boundary_allows_contracts_import() {
    let dir = tempfile::tempdir().unwrap();
    let sales = dir.path().join("src/modules/sales");
    let inv = dir.path().join("src/modules/inventory");
    fs::create_dir_all(&sales).unwrap();
    fs::create_dir_all(&inv).unwrap();
    fs::write(inv.join("mod.rs"), "pub mod contracts;\n").unwrap();
    fs::write(inv.join("contracts.rs"), "pub fn reserve() {}\n").unwrap();
    fs::write(
        sales.join("mod.rs"),
        "use crate::modules::inventory::contracts::reserve;\nuse crate::modules::enums::Role;\n",
    )
    .unwrap();

    let mut ok_report = DiagnosticReport::default();
    validate_module_boundaries(dir.path(), &mut ok_report);
    assert!(
        ok_report.is_clean(),
        "expected clean report for `contracts`, got: {:?}",
        ok_report.errors
    );
    assert!(
        ok_report.warnings.is_empty(),
        "expected no warnings for `contracts`, got: {:?}",
        ok_report.warnings
    );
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
        r"
// use crate::modules::inventory::internal_secret;
use crate::modules::inventory::api;
use crate::modules::inventory::api as inv_api;
use crate::modules::inventory::api::reserve;
use crate::modules::inventory::{api};
use super::inventory::api as rel_api;
use super::local_helper::foo;
",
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
        r"
pub mod api;
use crate::modules::{self as m};
fn f() {
    m::other::models::Secret::get();
}
",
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
        r"
pub mod api;
use crate::modules::other as o;
fn ok() {
    o::api::allowed();
}
",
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
        r"
pub mod api;
use crate::modules::other as o;
fn bad(_s: o::models::Secret) {
    o::models::Secret::get();
}
",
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
        r"
pub mod api;
fn inline_bypass(_x: crate::modules::other::models::Foo) {
    crate::modules::other::models::Foo::leak();
}
",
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
        r"
pub mod api;
pub(crate) mod models;
pub(super) mod services;
pub use models::*;
pub use self::repository::*;
pub(crate) use models::Order;
",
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
        r"
pub mod api;
use crate::domains::{self as d};
fn bad() {
    d::billing::models::Invoice::secret();
}
",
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
