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
