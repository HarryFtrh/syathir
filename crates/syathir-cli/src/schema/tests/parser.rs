use super::super::ast::*;
use super::super::parser::parse_str;

#[test]
fn test_parser_valid_schema() {
    let source = r#"
        model Category {
            id id @primary @autoincrement
            name string(50) @unique
        }

        model Product {
            id id @primary @autoincrement
            category_id id @references(Category.id, on_delete="cascade")
            name string @max(150)
            description text?
            price_cents int @min(0) @default(0)
            created_at datetime @default(now)
        }
    "#;

    let schema = parse_str(source).expect("parsing schema should succeed");
    assert_eq!(schema.models.len(), 2);

    let cat = &schema.models[0];
    assert_eq!(cat.name, "Category");
    assert_eq!(cat.fields.len(), 2);

    let prod = &schema.models[1];
    assert_eq!(prod.name, "Product");
    assert_eq!(prod.fields.len(), 6);

    let cat_id = &prod.fields[1];
    assert_eq!(cat_id.name, "category_id");
    let fk = cat_id.references().expect("should have reference");
    assert_eq!(fk.target_model, "Category");
    assert_eq!(fk.target_field, "id");
    assert_eq!(fk.on_delete.as_deref(), Some("cascade"));

    let desc = &prod.fields[3];
    assert!(desc.optional);
    assert_eq!(desc.field_type, FieldType::Text);
}

#[test]
fn test_parser_syntax_error() {
    let source = r#"
        model Product {
            id id @primary
            name string
        // missing closing brace
    "#;

    let err = parse_str(source).unwrap_err();
    assert!(err.message.contains("Expected"));
}

#[test]
fn test_parser_ergonomic_sugars() {
    let source = r#"
        model Article {
            id
            title string(100)
            content text
            @timestamps
            @soft_deletes
        }
    "#;

    let schema = parse_str(source).expect("parsing ergonomic schema should succeed");
    assert_eq!(schema.models.len(), 1);

    let article = &schema.models[0];
    assert_eq!(article.name, "Article");
    // Fields: id, title, content, created_at, updated_at, deleted_at
    assert_eq!(article.fields.len(), 6);

    let id_field = &article.fields[0];
    assert_eq!(id_field.name, "id");
    assert_eq!(id_field.field_type, FieldType::Id);
    assert!(id_field.is_primary());
    assert!(id_field.is_autoincrement());

    let created_at = &article.fields[3];
    assert_eq!(created_at.name, "created_at");
    assert_eq!(created_at.field_type, FieldType::DateTime);
    assert!(!created_at.optional);

    let updated_at = &article.fields[4];
    assert_eq!(updated_at.name, "updated_at");
    assert_eq!(updated_at.field_type, FieldType::DateTime);
    assert!(!updated_at.optional);

    let deleted_at = &article.fields[5];
    assert_eq!(deleted_at.name, "deleted_at");
    assert_eq!(deleted_at.field_type, FieldType::DateTime);
    assert!(deleted_at.optional);
}

#[test]
fn test_parser_scope_hierarchy_and_attributes() {
    let source = r#"
        scope organization
        scope branch parent organization

        model Employee {
            id id @primary
            organization_id id @scope(organization)
            branch_id id @scope(branch)
            full_name string
        }
    "#;

    let schema = parse_str(source).expect("parsing scoped schema should succeed");
    assert_eq!(schema.scopes.len(), 2);
    assert_eq!(schema.scopes[0].name, "organization");
    assert_eq!(schema.scopes[0].parent, None);
    assert_eq!(schema.scopes[1].name, "branch");
    assert_eq!(schema.scopes[1].parent.as_deref(), Some("organization"));

    let emp = &schema.models[0];
    assert_eq!(emp.name, "Employee");
    assert_eq!(emp.fields[1].name, "organization_id");
    assert_eq!(emp.fields[1].scope(), Some("organization"));
    assert_eq!(emp.fields[2].name, "branch_id");
    assert_eq!(emp.fields[2].scope(), Some("branch"));
}

#[test]
fn test_parser_composite_keys_m2m_and_rich_types() {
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
            metadata json?
            raw_payload bytes?
            price double @check("price >= 0")
            uuid uuid @default(uuid)
            counter bigint @default(0)
            @primary(role_id, permission_id)
        }
    "#;

    let schema = parse_str(source).expect("parsing rich schema should succeed");
    assert_eq!(schema.models.len(), 3);

    let role = &schema.models[0];
    assert_eq!(role.many_to_many.len(), 1);
    assert_eq!(role.many_to_many[0].target_model, "Permission");
    assert_eq!(role.many_to_many[0].pivot_table.as_deref(), Some("role_permissions"));

    let rp = &schema.models[2];
    assert_eq!(rp.primary_keys, vec!["role_id", "permission_id"]);
    assert_eq!(rp.fields.len(), 7);
    assert_eq!(rp.fields[0].references().unwrap().target_field, "id"); // shorthand reference
    assert_eq!(rp.fields[2].field_type, FieldType::Json);
    assert_eq!(rp.fields[3].field_type, FieldType::Bytes);
    assert_eq!(rp.fields[4].field_type, FieldType::Double);
    assert_eq!(rp.fields[4].check_expression(), Some("price >= 0"));
    assert_eq!(rp.fields[5].field_type, FieldType::Uuid);
    assert_eq!(rp.fields[6].field_type, FieldType::BigInt);
}

#[test]
fn test_parser_polymorphic_morph_directive() {
    let source = r#"
        model Comment {
            id id @primary @autoincrement
            body text
            @morph(commentable)
            @timestamps
        }
    "#;

    let schema = parse_str(source).expect("parsing schema with @morph should succeed");
    let model = &schema.models[0];
    assert!(model.fields.iter().any(|f| f.name == "commentable_id" && f.field_type == FieldType::Id));
    assert!(model.fields.iter().any(|f| f.name == "commentable_type" && f.field_type == FieldType::String(None)));
    assert!(model.composite_indexes.iter().any(|idx| idx == &vec!["commentable_type".to_string(), "commentable_id".to_string()]));
}
