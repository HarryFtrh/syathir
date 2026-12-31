use super::*;

#[cfg(test)]
mod sql_audit_tests {
    use super::*;
    use crate::schema::check_schema;

    #[test]
    fn parses_create_and_alter_migrations_into_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let mig_dir = dir.path().join("db/migrations");
        fs::create_dir_all(&mig_dir).unwrap();
        fs::write(
            mig_dir.join("001_users.sql"),
            r"
-- migrate:up
CREATE TABLE IF NOT EXISTS users (
    id INTEGER PRIMARY KEY,
    email TEXT NOT NULL,
    age INT
);
-- migrate:down
DROP TABLE users;
",
        )
        .unwrap();
        fs::write(
            mig_dir.join("002_alter_users.sql"),
            r"
-- migrate:up
ALTER TABLE users ADD COLUMN role TEXT NOT NULL DEFAULT 'member';
ALTER TABLE users DROP COLUMN age;
ALTER TABLE users RENAME COLUMN email TO primary_email;
",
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

        fs::create_dir_all(root.join("db/migrations")).unwrap();
        fs::write(
            root.join("db/migrations/001_init.sql"),
            r"
-- migrate:up
CREATE TABLE users (id BIGINT PRIMARY KEY, email TEXT NOT NULL);
CREATE TABLE orders (id BIGINT PRIMARY KEY, user_id BIGINT NOT NULL);
",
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
            !report.errors.iter().any(|e| e.contains("::webhook_ok")),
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

        fs::create_dir_all(root.join("db/migrations")).unwrap();
        fs::write(
            root.join("db/migrations/001_products.sql"),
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
        assert!(
            report.warnings.is_empty(),
            "unexpected warnings: {:?}",
            report.warnings
        );
    }

    #[test]
    fn lexer_handles_unterminated_raw_strings_escapes_utf8_and_cfg_test() {
        let edge_inputs = [
            "",
            "\\",
            "\"",
            "\"\\",
            "\"\\é",
            "\"\\🚀",
            "\"hello\\é\" \"world\\\"",
            "r\"",
            "r#\"",
            "r###\"SELECT 1",
            "r##\"unterminated \"#still open",
            "br#\"SELECT 1",
            "/* unterminated é",
            "// comment 🚀",
            "#[cfg(test)] mod t { let s = r#\"} ;\"#; }",
            "let s = r#\"#[cfg(test)] mod fake { }\"#; pub fn real() {}",
            "SELECT 'café 日本語 🚀' -- trailing\nFROM users /* note */",
            "SELECT 'unterminated café",
        ];
        for input in edge_inputs {
            let _ = extract_rust_string_literals(input);
            let _ = strip_rust_comments_keep_lines(input);
            let _ = strip_cfg_test_blocks(input);
            let _ = strip_sql_comments(input);
            let _ = strip_sql_string_literals(input);
        }

        // Exact assertions for raw strings, escapes, mojibake, and cfg(test)
        assert_eq!(
            extract_rust_string_literals(r##"r#"SELECT 'ok'"# "SELECT 2""##),
            vec!["SELECT 'ok'".to_string(), "SELECT 2".to_string()]
        );
        assert!(extract_rust_string_literals("r#\"SELECT 1").is_empty());
        assert_eq!(
            extract_rust_string_literals("\"a\\éb\""),
            vec!["a\\éb".to_string()]
        );
        assert_eq!(
            extract_rust_string_literals("bar\"SELECT 1\""),
            vec!["SELECT 1".to_string()]
        );
        assert_eq!(
            strip_rust_comments_keep_lines("\"abc\\"),
            "\"abc\\".to_string()
        );
        assert_eq!(
            strip_rust_comments_keep_lines("\"a\\éb\" // note"),
            "\"a\\éb\" ".to_string()
        );
        assert_eq!(
            strip_sql_comments("SELECT 'café 日本語 🚀' -- drop me\n/* and me */ FROM t"),
            "SELECT 'café 日本語 🚀' \n  FROM t"
        );
        assert_eq!(
            strip_sql_comments("SELECT id--note\nFROM/*c*/users"),
            "SELECT id\nFROM users"
        );
        let kept = strip_cfg_test_blocks("let a = r#\"#[cfg(test)] mod fake { }\"#;");
        assert!(kept.contains("mod fake"));
        let stripped = strip_cfg_test_blocks(
            "pub fn keep() {}\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = r#\"} ; \"#; }\n    fn t2() {}\n}\npub fn after() {}",
        );
        assert!(stripped.contains("pub fn keep()"));
        assert!(!stripped.contains("fn t2()"));
        assert!(stripped.contains("pub fn after()"));
    }

    #[test]
    fn parse_create_table_skips_mysql_inline_index_clauses() {
        let sql = r"
CREATE TABLE invoices (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    tenant_id BIGINT NOT NULL,
    code VARCHAR(40) NOT NULL,
    INDEX idx_invoices_tenant_id (tenant_id),
    KEY idx_invoices_code (code),
    FULLTEXT idx_invoices_ft (code)
);
";
        let mut catalog = MigrationCatalog::default();
        parse_create_table(sql, &mut catalog);
        let cols = catalog.tables.get("invoices").expect("invoices table");
        assert!(cols.contains("id"));
        assert!(cols.contains("tenant_id"));
        assert!(cols.contains("code"));
        assert!(!cols.contains("index"));
        assert!(!cols.contains("key"));
        assert!(!cols.contains("fulltext"));
    }

    #[test]
    fn parse_alter_table_handles_short_names_matching_if_exists_or_only() {
        let mut catalog = MigrationCatalog::default();
        parse_alter_table(
            "ALTER TABLE IF EXISTS ex ADD COLUMN status TEXT;",
            &mut catalog,
        );
        let ex_cols = catalog.tables.get("ex").expect("ex table");
        assert!(ex_cols.contains("status"));

        parse_alter_table("ALTER TABLE ONLY on ADD COLUMN flag BOOLEAN;", &mut catalog);
        let on_cols = catalog.tables.get("on").expect("on table");
        assert!(on_cols.contains("flag"));
    }
}
