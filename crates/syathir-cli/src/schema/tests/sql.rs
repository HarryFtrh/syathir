use super::super::codegen::sql::{
    generate_migration_sql, MySqlDialect, PostgresDialect, SqliteDialect,
};
use super::super::parser::parse_str;
use super::super::validate::validate_schema;

#[test]
fn test_sql_sqlite_generation() {
    let source = r#"
        model Category {
            id id @primary @autoincrement
            name string(50) @unique
        }
        model Product {
            id id @primary @autoincrement
            category_id id @references(Category.id, on_delete="cascade")
            sku string(50) @unique
            price_cents int @min(0) @default(0)
            created_at datetime @default(now)
        }
    "#;

    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let product_model = &ir.models[1];

    let sql = generate_migration_sql(product_model, &SqliteDialect);
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS products ("));
    assert!(sql.contains("id INTEGER PRIMARY KEY AUTOINCREMENT"));
    assert!(sql.contains("category_id INTEGER NOT NULL"));
    assert!(sql.contains("FOREIGN KEY (category_id) REFERENCES categories(id) ON DELETE CASCADE"));
    assert!(sql.contains("sku VARCHAR(50) NOT NULL UNIQUE"));
    assert!(sql.contains("DEFAULT (datetime('now'))"));
    assert!(sql.contains("DROP TABLE IF EXISTS products;"));
}

#[test]
fn test_sql_postgres_generation() {
    let source = r"
        model Order {
            id id @primary @autoincrement
            total decimal(18, 2) @default(0.0)
            placed_at datetime @default(now)
        }
    ";

    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let order_model = &ir.models[0];

    let sql = generate_migration_sql(order_model, &PostgresDialect);
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS orders ("));
    assert!(sql.contains("id BIGSERIAL PRIMARY KEY"));
    assert!(sql.contains("total NUMERIC(18, 2) NOT NULL DEFAULT 0"));
    assert!(sql.contains("placed_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP"));
    assert!(sql.contains("DROP TABLE IF EXISTS orders;"));
}

#[test]
fn test_sql_generation_determinism() {
    let source = r"
        model Item {
            id id @primary @autoincrement
            code string(20) @unique
            stock int @default(100)
        }
    ";
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let model = &ir.models[0];

    let run1 = generate_migration_sql(model, &SqliteDialect);
    let run2 = generate_migration_sql(model, &SqliteDialect);
    assert_eq!(run1, run2, "Codegen must be strictly deterministic");
}

#[test]
fn test_sql_postgres_tenant_rls_generation() {
    let source = r"
        model BranchOrder {
            id
            @tenant
            order_number string(50)
            @timestamps
        }
    ";

    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let model = &ir.models[0];

    assert!(model.is_tenant_scoped);
    assert!(model.fields.iter().any(|f| f.name == "tenant_id"));
    assert!(!model.fields.iter().any(|f| f.name == "location_id"));

    let sql = generate_migration_sql(model, &PostgresDialect);
    assert!(sql.contains("tenant_id BIGINT NOT NULL"));
    assert!(!sql.contains("location_id BIGINT NOT NULL"));
    assert!(sql.contains("ALTER TABLE branch_orders ENABLE ROW LEVEL SECURITY;"));
    assert!(sql.contains("ALTER TABLE branch_orders FORCE ROW LEVEL SECURITY;"));
    assert!(sql.contains("CREATE POLICY branch_orders_tenant_isolation_policy ON branch_orders"));
    assert!(sql.contains("current_setting('app.current_tenant_id', true)"));
}

#[test]
fn test_sql_postgres_custom_scope_rls_generation() {
    let source = r"
        scope organization
        scope branch parent organization

        model Task {
            id id @primary
            organization_id id @scope(organization)
            branch_id id @scope(branch)
            title string
        }
    ";

    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let model = &ir.models[0];

    assert!(model.is_scoped());
    assert_eq!(model.scoped_fields().len(), 2);

    let sql = generate_migration_sql(model, &PostgresDialect);
    assert!(sql.contains("ALTER TABLE tasks ENABLE ROW LEVEL SECURITY;"));
    assert!(sql.contains("ALTER TABLE tasks FORCE ROW LEVEL SECURITY;"));
    assert!(sql.contains("current_setting('app.current_organization_id', true)"));
    assert!(sql.contains("current_setting('app.current_branch_id', true)"));
}

#[test]
fn test_sql_composite_primary_and_m2m_generation() {
    let source = r#"
        model Role {
            id id @primary
            name string @unique
            @manyToMany(Permission, pivot: role_permissions)
        }

        model Permission {
            id id @primary
            slug string @unique
        }

        model RolePermission {
            role_id id @references(Role)
            permission_id id @references(Permission)
            extra_payload json?
            signature bytes?
            price double @check("price >= 0")
            uuid uuid @default(uuid)
            counter bigint @default(0)
            @primary(role_id, permission_id)
        }
    "#;

    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();

    let role_model = &ir.models[0];
    let sql_role = generate_migration_sql(role_model, &PostgresDialect);
    assert!(sql_role.contains("CREATE TABLE IF NOT EXISTS role_permissions ("));
    assert!(sql_role.contains("role_id BIGINT NOT NULL"));
    assert!(sql_role.contains("permission_id BIGINT NOT NULL"));
    assert!(sql_role.contains("PRIMARY KEY (role_id, permission_id)"));

    let rp_model = &ir.models[2];
    let sql_rp = generate_migration_sql(rp_model, &PostgresDialect);
    assert!(sql_rp.contains("PRIMARY KEY (role_id, permission_id)"));
    assert!(sql_rp.contains("extra_payload JSONB"));
    assert!(sql_rp.contains("signature BYTEA"));
    assert!(sql_rp.contains("price DOUBLE PRECISION NOT NULL CHECK (price >= 0)"));
    assert!(sql_rp.contains("uuid UUID NOT NULL DEFAULT gen_random_uuid()"));
    assert!(sql_rp.contains("counter BIGINT NOT NULL DEFAULT 0"));
}

#[test]
fn test_sql_pivot_singular_fk_and_down_drop() {
    let source = r"
        model Category {
            id id @primary
            name string
            @manyToMany(Product)
        }
        model Product {
            id id @primary
            title string
        }
    ";
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let sql = generate_migration_sql(&ir.models[0], &PostgresDialect);
    assert!(sql.contains("category_id BIGINT NOT NULL"));
    assert!(sql.contains("product_id BIGINT NOT NULL"));
    assert!(!sql.contains("categorie_id"));
    assert!(sql.contains("DROP TABLE IF EXISTS categories_products;"));
}

#[test]
fn test_sql_mysql_inline_indexes_avoid_create_index_if_not_exists() {
    let source = r"
        model Invoice {
            id id @primary @autoincrement
            tenant_id bigint @index
            code string(40)
            status string(20)
            @index(tenant_id, status)
        }
    ";
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let sql = generate_migration_sql(&ir.models[0], &MySqlDialect);
    assert!(sql.contains("id BIGINT AUTO_INCREMENT PRIMARY KEY"));
    assert!(sql.contains("INDEX idx_invoices_tenant_id (tenant_id)"));
    assert!(sql.contains("INDEX idx_invoices_tenant_id_status (tenant_id, status)"));
    assert!(!sql.contains("CREATE INDEX IF NOT EXISTS"));
}

#[test]
fn test_sql_mysql_emits_named_fk_and_check_constraints() {
    let source = r#"
        model User {
            id id @primary @autoincrement
        }
        model Order {
            id id @primary @autoincrement
            user_id id @references(User.id, on_delete="cascade")
            amount int @check("amount > 0")
        }
    "#;
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let sql = generate_migration_sql(&ir.models[1], &MySqlDialect);
    assert!(sql.contains(
        "CONSTRAINT fk_orders_user_id FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE"
    ));
    assert!(sql.contains("CONSTRAINT chk_orders_amount CHECK (amount > 0)"));
    assert!(!sql.contains("amount INT NOT NULL CHECK"));
}

#[test]
fn test_sql_mysql_enum_check_follows_not_null_and_default() {
    let source = r#"
        enum OrderStatus {
            pending
            paid
        }
        model Order {
            id id @primary @autoincrement
            status OrderStatus @default("pending")
        }
    "#;
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let sql = generate_migration_sql(&ir.models[0], &MySqlDialect);
    assert!(sql.contains(
        "status VARCHAR(50) NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'paid'))"
    ));
}

#[test]
fn test_sql_non_id_primary_keys_emit_not_null_and_primary_key() {
    let pg = PostgresDialect;
    let sqlite = SqliteDialect;
    let source = r"
        model ApiToken {
            id uuid @primary
        }
        model Country {
            code string(2) @primary
        }
    ";
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let token_pg = generate_migration_sql(&ir.models[0], &pg);
    let country_pg = generate_migration_sql(&ir.models[1], &pg);
    let country_sqlite = generate_migration_sql(&ir.models[1], &sqlite);

    assert!(token_pg.contains("id UUID NOT NULL PRIMARY KEY"));
    assert!(country_pg.contains("code VARCHAR(2) NOT NULL PRIMARY KEY"));
    assert!(country_sqlite.contains("code VARCHAR(2) NOT NULL PRIMARY KEY"));
}

#[test]
fn test_sql_postgres_tenant_m2m_pivot_rls_generation() {
    let source = r"
        model Project {
            id id @primary
            @tenant
            name string
            @manyToMany(Tag, pivot: project_tags)
        }
        model Tag {
            id id @primary
            label string
        }
    ";
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let sql = super::super::codegen::sql::generate_migration_sql_with_models(
        &ir.models[0],
        &ir.models,
        &PostgresDialect,
    );
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS project_tags ("));
    assert!(sql.contains("tenant_id BIGINT NOT NULL,"));
    assert!(sql.contains("PRIMARY KEY (tenant_id, project_id, tag_id)"));
    assert!(sql.contains("ALTER TABLE project_tags ENABLE ROW LEVEL SECURITY;"));
    assert!(sql.contains("ALTER TABLE project_tags FORCE ROW LEVEL SECURITY;"));
    assert!(sql.contains("CREATE POLICY project_tags_tenant_isolation_policy ON project_tags"));
}

#[test]
fn test_sql_id_column_uses_strip_prefix_when_name_matches_type_substring() {
    let source = r"
        model RefCheck {
            id id @primary
            INT id
        }
    ";
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let sqlite_sql = generate_migration_sql(&ir.models[0], &SqliteDialect);
    assert!(sqlite_sql.contains("INT INTEGER NOT NULL"));
    let pg_sql = generate_migration_sql(&ir.models[0], &PostgresDialect);
    assert!(pg_sql.contains("INT BIGINT NOT NULL"));
}

#[test]
fn test_sql_sensitive_secret_field_defaults_to_empty_string() {
    let source = r"
        model User {
            id id @primary @autoincrement
            email string @unique
            password string
            api_secret text
        }
    ";
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let pg_sql = generate_migration_sql(&ir.models[0], &PostgresDialect);
    assert!(pg_sql.contains("password VARCHAR(255) NOT NULL DEFAULT ''"));
    assert!(pg_sql.contains("api_secret TEXT NOT NULL DEFAULT ''"));
}
