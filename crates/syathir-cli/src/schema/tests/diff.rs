use super::super::codegen::migration::generate_diff_migration_sql;
use super::super::codegen::sql::{PostgresDialect, SqliteDialect};
use super::super::diff::diff_schemas;
use super::super::parser::parse_str;
use super::super::validate::validate_schema;

#[test]
fn test_diff_empty_to_initial_schema() {
    let source = r#"
        model User {
            id id @primary
            email string @unique @email
        }
    "#;
    let ast = parse_str(source).unwrap();
    let new_schema = validate_schema(&ast).unwrap();
    let old_schema = super::super::ir::Schema { models: Vec::new() };

    let diff = diff_schemas(&old_schema, &new_schema);
    assert_eq!(diff.created_models.len(), 1);
    assert_eq!(diff.dropped_models.len(), 0);
    assert_eq!(diff.altered_models.len(), 0);

    let sql = generate_diff_migration_sql(&diff, "create_users", &SqliteDialect);
    assert!(sql.contains("-- migrate:up"));
    assert!(sql.contains("CREATE TABLE users"));
    assert!(sql.contains("-- migrate:down"));
    assert!(sql.contains("DROP TABLE IF EXISTS users;"));
}

#[test]
fn test_diff_add_column_alter_table() {
    let v1_source = r#"
        model Product {
            id id @primary
            name string
        }
    "#;
    let v2_source = r#"
        model Product {
            id id @primary
            name string
            sku string(50) @unique
            stock int @default(0)
        }
    "#;

    let v1_ast = parse_str(v1_source).unwrap();
    let v1_schema = validate_schema(&v1_ast).unwrap();

    let v2_ast = parse_str(v2_source).unwrap();
    let v2_schema = validate_schema(&v2_ast).unwrap();

    let diff = diff_schemas(&v1_schema, &v2_schema);
    assert_eq!(diff.created_models.len(), 0);
    assert_eq!(diff.altered_models.len(), 1);

    let p_diff = &diff.altered_models[0];
    assert_eq!(p_diff.model_name, "Product");
    assert_eq!(p_diff.added_fields.len(), 2);
    assert_eq!(p_diff.added_fields[0].name, "sku");
    assert_eq!(p_diff.added_fields[1].name, "stock");

    // Test SQLite evolution
    let sqlite_sql = generate_diff_migration_sql(&diff, "add_sku_and_stock_to_products", &SqliteDialect);
    assert!(sqlite_sql.contains("ALTER TABLE products ADD COLUMN sku VARCHAR(50) NOT NULL UNIQUE;"));
    assert!(sqlite_sql.contains("ALTER TABLE products ADD COLUMN stock INTEGER NOT NULL DEFAULT 0;"));
    assert!(sqlite_sql.contains("ALTER TABLE products DROP COLUMN sku;"));
    assert!(sqlite_sql.contains("ALTER TABLE products DROP COLUMN stock;"));

    // Test Postgres evolution
    let pg_sql = generate_diff_migration_sql(&diff, "add_sku_and_stock_to_products", &PostgresDialect);
    assert!(pg_sql.contains("ALTER TABLE products ADD COLUMN sku VARCHAR(50) NOT NULL UNIQUE;"));
    assert!(pg_sql.contains("ALTER TABLE products ADD COLUMN stock BIGINT NOT NULL DEFAULT 0;"));
}

#[test]
fn test_diff_drop_model() {
    let v1_source = "model Obsolete { id id @primary }";
    let v1_ast = parse_str(v1_source).unwrap();
    let v1_schema = validate_schema(&v1_ast).unwrap();

    let v2_schema = super::super::ir::Schema { models: Vec::new() };

    let diff = diff_schemas(&v1_schema, &v2_schema);
    assert_eq!(diff.dropped_models.len(), 1);
    assert_eq!(diff.dropped_models[0], "Obsolete");

    let sql = generate_diff_migration_sql(&diff, "drop_obsolete", &PostgresDialect);
    assert!(sql.contains("DROP TABLE IF EXISTS obsoletes;"));
}
