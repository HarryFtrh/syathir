use super::super::codegen::migration::generate_diff_migration_sql;
use super::super::codegen::sql::{MySqlDialect, PostgresDialect, SqliteDialect};
use super::super::diff::diff_schemas;
use super::super::parser::parse_str;
use super::super::validate::validate_schema;

#[test]
fn test_diff_empty_to_initial_schema() {
    let source = r"
        model User {
            id id @primary
            email string @unique @email
        }
    ";
    let ast = parse_str(source).unwrap();
    let new_schema = validate_schema(&ast).unwrap();
    let old_schema = super::super::ir::Schema::default();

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
    let v1_source = r"
        model Product {
            id id @primary
            name string
        }
    ";
    let v2_source = r"
        model Product {
            id id @primary
            name string
            sku string(50) @unique
            stock int @default(0)
        }
    ";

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

    let sqlite_sql =
        generate_diff_migration_sql(&diff, "add_sku_and_stock_to_products", &SqliteDialect);
    assert!(sqlite_sql.contains("ALTER TABLE products ADD COLUMN sku VARCHAR(50) NOT NULL;"));
    assert!(sqlite_sql.contains("CREATE UNIQUE INDEX idx_products_sku ON products (sku);"));
    assert!(
        sqlite_sql.contains("ALTER TABLE products ADD COLUMN stock INTEGER NOT NULL DEFAULT 0;")
    );
    assert!(sqlite_sql.contains("ALTER TABLE products DROP COLUMN sku;"));
    assert!(sqlite_sql.contains("ALTER TABLE products DROP COLUMN stock;"));

    let pg_sql =
        generate_diff_migration_sql(&diff, "add_sku_and_stock_to_products", &PostgresDialect);
    assert!(pg_sql.contains("ALTER TABLE products ADD COLUMN sku VARCHAR(50) NOT NULL UNIQUE;"));
    assert!(pg_sql.contains("ALTER TABLE products ADD COLUMN stock BIGINT NOT NULL DEFAULT 0;"));
}

#[test]
fn test_diff_drop_model() {
    let v1_source = "model Obsolete { id id @primary }";
    let v1_ast = parse_str(v1_source).unwrap();
    let v1_schema = validate_schema(&v1_ast).unwrap();

    let v2_schema = super::super::ir::Schema::default();

    let diff = diff_schemas(&v1_schema, &v2_schema);
    assert_eq!(diff.dropped_models.len(), 1);
    assert_eq!(diff.dropped_models[0].name, "Obsolete");

    let sql = generate_diff_migration_sql(&diff, "drop_obsolete", &PostgresDialect);
    assert!(sql.contains("DROP TABLE IF EXISTS obsoletes;"));

    assert!(sql.contains("CREATE TABLE obsoletes ("));
}

#[test]
fn test_diff_altered_field_type_and_dropped_index() {
    let v1_source = r"
        model Item {
            id id @primary
            description string(100) @unique
            notes string?
        }
    ";
    let v2_source = r"
        model Item {
            id id @primary
            description text
            notes text
        }
    ";

    let v1_ast = parse_str(v1_source).unwrap();
    let v1_schema = validate_schema(&v1_ast).unwrap();

    let v2_ast = parse_str(v2_source).unwrap();
    let v2_schema = validate_schema(&v2_ast).unwrap();

    let diff = diff_schemas(&v1_schema, &v2_schema);
    assert_eq!(diff.altered_models.len(), 1);
    let m_diff = &diff.altered_models[0];
    assert_eq!(m_diff.altered_fields.len(), 2);
    assert_eq!(m_diff.dropped_indexes.len(), 1);

    let pg_sql = generate_diff_migration_sql(&diff, "alter_item_fields", &PostgresDialect);

    assert!(pg_sql.contains("ALTER TABLE items ALTER COLUMN description TYPE TEXT;"));
    assert!(pg_sql.contains("DROP INDEX IF EXISTS idx_items_description;"));

    assert!(pg_sql.contains("ALTER TABLE items ALTER COLUMN description TYPE VARCHAR(100);"));
    assert!(pg_sql.contains("CREATE UNIQUE INDEX idx_items_description ON items (description);"));
}

#[test]
fn test_diff_tenant_model_generates_postgres_rls() {
    let source = r"
        model TenantProduct {
            @tenant
            id id @primary
            name string
        }
    ";
    let ast = parse_str(source).unwrap();
    let new_schema = validate_schema(&ast).unwrap();
    let old_schema = super::super::ir::Schema::default();

    let diff = diff_schemas(&old_schema, &new_schema);
    assert_eq!(diff.created_models.len(), 1);

    let sql = generate_diff_migration_sql(&diff, "create_tenant_products", &PostgresDialect);
    assert!(sql.contains("CREATE TABLE tenant_products"));
    assert!(sql.contains("ALTER TABLE tenant_products ENABLE ROW LEVEL SECURITY;"));
    assert!(sql.contains("ALTER TABLE tenant_products FORCE ROW LEVEL SECURITY;"));
    assert!(
        sql.contains("CREATE POLICY tenant_products_tenant_isolation_policy ON tenant_products")
    );
    assert!(sql.contains(
        "tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint);"
    ));
    assert!(!sql.contains("app.current_location_id"));
}

#[test]
fn test_diff_altered_default_value_in_postgres() {
    let v1_source = r"
        model Setting {
            id id @primary
            active boolean @default(false)
            count int
        }
    ";
    let v2_source = r"
        model Setting {
            id id @primary
            active boolean @default(true)
            count int @default(10)
        }
    ";

    let v1_ast = parse_str(v1_source).unwrap();
    let v1_schema = validate_schema(&v1_ast).unwrap();

    let v2_ast = parse_str(v2_source).unwrap();
    let v2_schema = validate_schema(&v2_ast).unwrap();

    let diff = diff_schemas(&v1_schema, &v2_schema);
    let sql = generate_diff_migration_sql(&diff, "alter_setting_defaults", &PostgresDialect);

    assert!(sql.contains("ALTER TABLE settings ALTER COLUMN active SET DEFAULT TRUE;"));
    assert!(sql.contains("ALTER TABLE settings ALTER COLUMN count SET DEFAULT 10;"));

    assert!(sql.contains("ALTER TABLE settings ALTER COLUMN active SET DEFAULT FALSE;"));
    assert!(sql.contains("ALTER TABLE settings ALTER COLUMN count DROP DEFAULT;"));
}

#[test]
fn test_diff_altered_field_sqlite_table_rebuild() {
    let v1_source = r"
        model Profile {
            id id @primary
            bio string(100)
        }
    ";
    let v2_source = r"
        model Profile {
            id id @primary
            bio text
        }
    ";

    let v1_ast = parse_str(v1_source).unwrap();
    let v1_schema = validate_schema(&v1_ast).unwrap();

    let v2_ast = parse_str(v2_source).unwrap();
    let v2_schema = validate_schema(&v2_ast).unwrap();

    let diff = diff_schemas(&v1_schema, &v2_schema);
    let sql = generate_diff_migration_sql(&diff, "alter_profile_bio", &SqliteDialect);

    assert!(sql.contains("CREATE TABLE profiles_dg_tmp ("));
    assert!(sql.contains("INSERT INTO profiles_dg_tmp (id, bio) SELECT id, bio FROM profiles;"));
    assert!(sql.contains("DROP TABLE profiles;"));
    assert!(sql.contains("ALTER TABLE profiles_dg_tmp RENAME TO profiles;"));

    assert!(sql.contains("-- migrate:down"));
    assert!(sql.contains("CREATE TABLE profiles_dg_tmp ("));
}

#[test]
fn test_diff_altered_field_and_dropped_index_mysql() {
    let v1_source = r"
        model Item {
            id id @primary
            description string(100) @unique
            notes string?
        }
    ";
    let v2_source = r"
        model Item {
            id id @primary
            description text
            notes text
        }
    ";

    let v1_ast = parse_str(v1_source).unwrap();
    let v1_schema = validate_schema(&v1_ast).unwrap();
    let v2_ast = parse_str(v2_source).unwrap();
    let v2_schema = validate_schema(&v2_ast).unwrap();

    let diff = diff_schemas(&v1_schema, &v2_schema);
    let mysql_sql = generate_diff_migration_sql(&diff, "alter_item_fields_mysql", &MySqlDialect);

    assert!(mysql_sql.contains("ALTER TABLE items MODIFY COLUMN description TEXT NOT NULL;"));
    assert!(mysql_sql.contains("ALTER TABLE items MODIFY COLUMN notes TEXT NOT NULL;"));
    assert!(mysql_sql.contains("DROP INDEX idx_items_description ON items;"));
    assert!(!mysql_sql.contains("PRAGMA"));
    assert!(!mysql_sql.contains("DROP INDEX IF EXISTS"));
    assert!(
        mysql_sql.contains("ALTER TABLE items MODIFY COLUMN description VARCHAR(100) NOT NULL;")
    );
    assert!(mysql_sql.contains("ALTER TABLE items MODIFY COLUMN notes VARCHAR(255) NULL;"));
    assert!(mysql_sql.contains("CREATE UNIQUE INDEX idx_items_description ON items (description);"));
}

#[test]
fn test_diff_sqlite_rebuild_with_added_field_avoids_down_drop_conflict() {
    let v1_source = r"
        model Entry {
            a int
            b int
            slug string(50) @index
            @primary(a, b)
        }
    ";
    let v2_source = r"
        model Entry {
            a int
            b int
            slug text @index
            extra string(20)?
            @primary(a, b)
        }
    ";
    let v1 = validate_schema(&parse_str(v1_source).unwrap()).unwrap();
    let v2 = validate_schema(&parse_str(v2_source).unwrap()).unwrap();
    let diff = diff_schemas(&v1, &v2);
    let sql = generate_diff_migration_sql(&diff, "rebuild_entry", &SqliteDialect);

    let (up, down) = sql.split_once("-- migrate:down").unwrap();
    assert!(up.contains("CREATE TABLE entries_dg_tmp ("));
    assert!(up.contains("PRIMARY KEY (a, b)"));
    assert!(up.contains("CREATE INDEX IF NOT EXISTS idx_entries_slug ON entries (slug);"));
    assert!(!down.contains("DROP COLUMN extra;"));
    assert!(down.contains("PRIMARY KEY (a, b)"));
}

#[test]
fn test_diff_detects_timestamps_and_soft_deletes_changes() {
    let v1 = validate_schema(&parse_str("model Post { id id @primary\n title string }").unwrap())
        .unwrap();
    let v2 = validate_schema(
        &parse_str("model Post { id id @primary\n title string\n @timestamps\n @soft_deletes }")
            .unwrap(),
    )
    .unwrap();

    let diff = diff_schemas(&v1, &v2);
    assert_eq!(diff.altered_models.len(), 1);
    let m_diff = &diff.altered_models[0];
    assert!(m_diff.timestamps_changed);
    assert!(m_diff.soft_deletes_changed);
    assert_eq!(m_diff.added_fields.len(), 3);

    // Flag-only change (e.g. programmatic IR without synthetic columns yet)
    let mut old_ir = v1.clone();
    let mut new_ir = v1;
    old_ir.models[0].has_timestamps = false;
    new_ir.models[0].has_timestamps = true;
    new_ir.models[0].is_soft_deletes = true;
    let flag_diff = diff_schemas(&old_ir, &new_ir);
    assert_eq!(flag_diff.altered_models.len(), 1);
    let fm = &flag_diff.altered_models[0];
    assert!(fm.timestamps_changed);
    assert!(fm.soft_deletes_changed);
    let names: Vec<&str> = fm.added_fields.iter().map(|f| f.name.as_str()).collect();
    assert!(names.contains(&"created_at"));
    assert!(names.contains(&"updated_at"));
    assert!(names.contains(&"deleted_at"));
}

#[test]
fn test_diff_unique_and_index_do_not_emit_duplicate_indexes() {
    let v1 = validate_schema(
        &parse_str("model User { id id @primary\n email string @unique }").unwrap(),
    )
    .unwrap();
    let v2 = validate_schema(
        &parse_str("model User { id id @primary\n email string @unique @index }").unwrap(),
    )
    .unwrap();
    let same_idx = diff_schemas(&v1, &v2);
    assert!(
        same_idx.is_empty(),
        "adding @index to an already @unique field should not emit a duplicate index diff: {same_idx:?}"
    );

    let v3 =
        validate_schema(&parse_str("model User { id id @primary\n email string @index }").unwrap())
            .unwrap();
    let upgrade = diff_schemas(&v3, &v2);
    assert_eq!(upgrade.altered_models.len(), 1);
    let um = &upgrade.altered_models[0];
    assert_eq!(um.dropped_indexes.len(), 1);
    assert!(!um.dropped_indexes[0].is_unique);
    assert_eq!(um.added_indexes.len(), 1);
    assert!(um.added_indexes[0].is_unique);
    let sql = generate_diff_migration_sql(&upgrade, "upgrade_email_idx", &PostgresDialect);
    let (up, _) = sql.split_once("-- migrate:down").unwrap();
    let drop_pos = up.find("DROP INDEX").unwrap();
    let create_pos = up.find("CREATE UNIQUE INDEX").unwrap();
    assert!(drop_pos < create_pos);
}

#[test]
fn test_diff_sqlite_rebuild_with_added_index_emits_create_index_once() {
    let v1_source = r"
        model Article {
            id id @primary
            title string(100)
            slug string(80)
        }
    ";
    let v2_source = r"
        model Article {
            id id @primary
            title text
            slug string(80) @index
        }
    ";
    let v1 = validate_schema(&parse_str(v1_source).unwrap()).unwrap();
    let v2 = validate_schema(&parse_str(v2_source).unwrap()).unwrap();
    let diff = diff_schemas(&v1, &v2);
    let sql = generate_diff_migration_sql(&diff, "rebuild_article_with_index", &SqliteDialect);

    let (up, _down) = sql.split_once("-- migrate:down").unwrap();
    assert!(up.contains("CREATE TABLE articles_dg_tmp ("));
    let idx_occurrences = up.matches("idx_articles_slug").count();
    assert_eq!(
        idx_occurrences, 1,
        "SQLite rebuild + added index must emit CREATE INDEX only once in migrate:up, got:\n{up}"
    );
}

#[test]
fn test_diff_m2m_pivot_uses_preexisting_model_pk_type_and_rls() {
    let v1_source = r"
        model TenantTag {
            id uuid @primary
            @tenant
            name string(80)
        }
    ";
    let v2_source = r"
        model TenantTag {
            id uuid @primary
            @tenant
            name string(80)
        }

        model Article {
            id id @primary
            title string(120)
            @manyToMany(TenantTag)
        }
    ";
    let v1 = validate_schema(&parse_str(v1_source).unwrap()).unwrap();
    let v2 = validate_schema(&parse_str(v2_source).unwrap()).unwrap();
    let diff = diff_schemas(&v1, &v2);
    assert_eq!(diff.created_models.len(), 1);
    assert_eq!(diff.all_models.len(), 2);

    let sql = generate_diff_migration_sql(&diff, "add_articles_with_tags", &PostgresDialect);
    let (up, _down) = sql.split_once("-- migrate:down").unwrap();
    assert!(
        up.contains("tenant_tag_id UUID NOT NULL")
            && up.contains("FOREIGN KEY (tenant_tag_id) REFERENCES tenant_tags(id)"),
        "Expected pivot table to use pre-existing model's UUID PK type, got:\n{up}"
    );
    assert!(
        up.contains("ENABLE ROW LEVEL SECURITY"),
        "Expected pivot table referencing @tenant pre-existing model to enable RLS, got:\n{up}"
    );
}

#[test]
fn test_diff_composite_unique_and_index_add_and_drop() {
    let v1_source = r"
        model Membership {
            id id @primary
            org_id bigint
            user_id bigint
            role string(32)
            @unique(org_id, user_id)
            @index(org_id, role)
        }
    ";
    let v2_source = r"
        model Membership {
            id id @primary
            org_id bigint
            user_id bigint
            role string(32)
            @unique(user_id, role)
            @index(user_id, org_id)
        }
    ";
    let v1 = validate_schema(&parse_str(v1_source).unwrap()).unwrap();
    let v2 = validate_schema(&parse_str(v2_source).unwrap()).unwrap();
    let diff = diff_schemas(&v1, &v2);
    assert_eq!(diff.altered_models.len(), 1);
    assert!(diff.altered_models[0].composite_uniques_changed);
    assert!(diff.altered_models[0].composite_indexes_changed);

    let pg_sql = generate_diff_migration_sql(&diff, "update_membership_indexes", &PostgresDialect);
    let (pg_up, pg_down) = pg_sql.split_once("-- migrate:down").unwrap();
    assert!(pg_up.contains(
        "ALTER TABLE memberships DROP CONSTRAINT IF EXISTS memberships_org_id_user_id_key;"
    ));
    assert!(pg_up.contains("DROP INDEX IF EXISTS uq_memberships_org_id_user_id;"));
    assert!(pg_up.contains(
        "CREATE UNIQUE INDEX uq_memberships_user_id_role ON memberships (user_id, role);"
    ));
    assert!(pg_up.contains("DROP INDEX IF EXISTS idx_memberships_org_id_role;"));
    assert!(pg_up
        .contains("CREATE INDEX idx_memberships_user_id_org_id ON memberships (user_id, org_id);"));
    assert!(pg_down.contains(
        "CREATE UNIQUE INDEX uq_memberships_org_id_user_id ON memberships (org_id, user_id);"
    ));
    assert!(
        pg_down.contains("CREATE INDEX idx_memberships_org_id_role ON memberships (org_id, role);")
    );

    let mysql_sql = generate_diff_migration_sql(&diff, "update_membership_indexes", &MySqlDialect);
    let (mysql_up, _) = mysql_sql.split_once("-- migrate:down").unwrap();
    assert!(mysql_up.contains("DROP INDEX uq_memberships_org_id_user_id ON memberships;"));
    assert!(mysql_up.contains(
        "CREATE UNIQUE INDEX uq_memberships_user_id_role ON memberships (user_id, role);"
    ));
    assert!(mysql_up.contains("DROP INDEX idx_memberships_org_id_role ON memberships;"));
    assert!(mysql_up
        .contains("CREATE INDEX idx_memberships_user_id_org_id ON memberships (user_id, org_id);"));
}

#[test]
fn test_diff_m2m_add_and_remove_on_existing_model() {
    let v1_source = r"
        model Article {
            id id @primary
            title string
            @manyToMany(Label, pivot: article_labels)
        }
        model Label {
            id id @primary
            name string
        }
        model Topic {
            id id @primary
            name string
        }
    ";
    let v2_source = r"
        model Article {
            id id @primary
            title string
            @manyToMany(Topic, pivot: article_topics)
        }
        model Label {
            id id @primary
            name string
        }
        model Topic {
            id id @primary
            name string
        }
    ";
    let v1 = validate_schema(&parse_str(v1_source).unwrap()).unwrap();
    let v2 = validate_schema(&parse_str(v2_source).unwrap()).unwrap();
    let diff = diff_schemas(&v1, &v2);
    assert_eq!(diff.altered_models.len(), 1);
    assert!(diff.altered_models[0].many_to_many_changed);

    let sql = generate_diff_migration_sql(&diff, "swap_article_m2m", &PostgresDialect);
    let (up, down) = sql.split_once("-- migrate:down").unwrap();
    assert!(up.contains("CREATE TABLE IF NOT EXISTS article_topics ("));
    assert!(up.contains("DROP TABLE IF EXISTS article_labels;"));
    assert!(down.contains("DROP TABLE IF EXISTS article_topics;"));
    assert!(down.contains("CREATE TABLE IF NOT EXISTS article_labels ("));
}

#[test]
fn test_diff_drop_single_column_unique_all_dialects() {
    let v1_source = r"
        model Account {
            id id @primary
            email string(120) @unique
        }
    ";
    let v2_source = r"
        model Account {
            id id @primary
            email string(120)
        }
    ";
    let v1 = validate_schema(&parse_str(v1_source).unwrap()).unwrap();
    let v2 = validate_schema(&parse_str(v2_source).unwrap()).unwrap();
    let diff = diff_schemas(&v1, &v2);

    let pg_sql = generate_diff_migration_sql(&diff, "drop_email_unique", &PostgresDialect);
    let (pg_up, _) = pg_sql.split_once("-- migrate:down").unwrap();
    assert!(pg_up.contains("ALTER TABLE accounts DROP CONSTRAINT IF EXISTS accounts_email_key;"));
    assert!(pg_up.contains("DROP INDEX IF EXISTS idx_accounts_email;"));

    let mysql_sql = generate_diff_migration_sql(&diff, "drop_email_unique", &MySqlDialect);
    let (mysql_up, _) = mysql_sql.split_once("-- migrate:down").unwrap();
    assert!(mysql_up.contains("DROP INDEX idx_accounts_email ON accounts;"));

    let sqlite_sql = generate_diff_migration_sql(&diff, "drop_email_unique", &SqliteDialect);
    let (sqlite_up, _) = sqlite_sql.split_once("-- migrate:down").unwrap();
    assert!(
        sqlite_up.contains("CREATE TABLE accounts_dg_tmp ("),
        "SQLite must rebuild table to drop inline UNIQUE constraint, got:\n{sqlite_up}"
    );
}

#[test]
fn test_diff_fk_and_check_constraint_changes() {
    let v1_source = r#"
        model Author {
            id id @primary
        }
        model Book {
            id id @primary
            author_id id
            price int @check("price >= 0")
        }
    "#;
    let v2_source = r#"
        model Author {
            id id @primary
        }
        model Book {
            id id @primary
            author_id id @references(Author.id, on_delete="cascade")
            price int @check("price > 0")
        }
    "#;
    let v1 = validate_schema(&parse_str(v1_source).unwrap()).unwrap();
    let v2 = validate_schema(&parse_str(v2_source).unwrap()).unwrap();
    let diff = diff_schemas(&v1, &v2);

    let pg_sql = generate_diff_migration_sql(&diff, "update_book_constraints", &PostgresDialect);
    let (pg_up, pg_down) = pg_sql.split_once("-- migrate:down").unwrap();
    assert!(pg_up.contains(
        "ALTER TABLE books ADD CONSTRAINT books_author_id_fkey FOREIGN KEY (author_id) REFERENCES authors(id) ON DELETE CASCADE;"
    ));
    assert!(pg_up.contains("ALTER TABLE books DROP CONSTRAINT IF EXISTS books_price_check;"));
    assert!(pg_up.contains("ALTER TABLE books ADD CONSTRAINT books_price_check CHECK (price > 0);"));
    assert!(pg_down.contains("ALTER TABLE books DROP CONSTRAINT IF EXISTS books_author_id_fkey;"));
    assert!(
        pg_down.contains("ALTER TABLE books ADD CONSTRAINT books_price_check CHECK (price >= 0);")
    );

    let mysql_sql = generate_diff_migration_sql(&diff, "update_book_constraints", &MySqlDialect);
    let (mysql_up, mysql_down) = mysql_sql.split_once("-- migrate:down").unwrap();
    assert!(mysql_up.contains(
        "ALTER TABLE books ADD CONSTRAINT fk_books_author_id FOREIGN KEY (author_id) REFERENCES authors(id) ON DELETE CASCADE;"
    ));
    assert!(mysql_up.contains("ALTER TABLE books DROP CHECK chk_books_price;"));
    assert!(
        mysql_up.contains("ALTER TABLE books ADD CONSTRAINT chk_books_price CHECK (price > 0);")
    );
    assert!(mysql_down.contains("ALTER TABLE books DROP FOREIGN KEY fk_books_author_id;"));
}

#[test]
fn test_diff_added_field_with_foreign_key_all_dialects() {
    let v1_source = r"
        model Author {
            id id @primary
        }
        model Article {
            id id @primary
            title string(120)
        }
    ";
    let v2_source = r#"
        model Author {
            id id @primary
        }
        model Article {
            id id @primary
            title string(120)
            author_id id @references(Author.id, on_delete="cascade")
            rating int @check("rating >= 1")
        }
    "#;
    let v1 = validate_schema(&parse_str(v1_source).unwrap()).unwrap();
    let v2 = validate_schema(&parse_str(v2_source).unwrap()).unwrap();
    let diff = diff_schemas(&v1, &v2);

    let pg_sql = generate_diff_migration_sql(&diff, "add_article_author", &PostgresDialect);
    let (pg_up, pg_down) = pg_sql.split_once("-- migrate:down").unwrap();
    assert!(pg_up.contains(
        "ALTER TABLE articles ADD CONSTRAINT articles_author_id_fkey FOREIGN KEY (author_id) REFERENCES authors(id) ON DELETE CASCADE;"
    ));
    assert!(
        pg_down.contains("ALTER TABLE articles DROP CONSTRAINT IF EXISTS articles_author_id_fkey;")
    );

    let mysql_sql = generate_diff_migration_sql(&diff, "add_article_author", &MySqlDialect);
    let (mysql_up, mysql_down) = mysql_sql.split_once("-- migrate:down").unwrap();
    assert!(mysql_up.contains(
        "ALTER TABLE articles ADD CONSTRAINT fk_articles_author_id FOREIGN KEY (author_id) REFERENCES authors(id) ON DELETE CASCADE;"
    ));
    assert!(mysql_up
        .contains("ALTER TABLE articles ADD CONSTRAINT chk_articles_rating CHECK (rating >= 1);"));
    assert!(mysql_down.contains("ALTER TABLE articles DROP FOREIGN KEY fk_articles_author_id;"));
    assert!(mysql_down.contains("ALTER TABLE articles DROP CHECK chk_articles_rating;"));

    let sqlite_sql = generate_diff_migration_sql(&diff, "add_article_author", &SqliteDialect);
    let (sqlite_up, _) = sqlite_sql.split_once("-- migrate:down").unwrap();
    assert!(sqlite_up.contains("PRAGMA foreign_keys=off;"));
    assert!(sqlite_up.contains("FOREIGN KEY (author_id) REFERENCES authors(id) ON DELETE CASCADE"));
}
