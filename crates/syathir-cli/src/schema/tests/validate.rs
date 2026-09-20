use super::super::parser::parse_str;
use super::super::validate::validate_schema;

#[test]
fn test_validate_duplicate_model_error() {
    let source = r#"
        model User { id id @primary }
        model User { id id @primary }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0101"));
}

#[test]
fn test_validate_duplicate_field_error() {
    let source = r#"
        model User {
            id id @primary
            name string
            name text
        }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0102"));
}

#[test]
fn test_validate_autoincrement_non_primary_error() {
    let source = r#"
        model User {
            id id @primary
            counter int @autoincrement
        }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0302"));
}

#[test]
fn test_validate_multiple_primary_keys_error() {
    let source = r#"
        model User {
            id id @primary
            alt_id id @primary
        }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0303"));
}

#[test]
fn test_validate_default_now_non_datetime_error() {
    let source = r#"
        model User {
            id id @primary
            name string @default(now)
        }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0301"));
}

#[test]
fn test_validate_default_type_mismatch_error() {
    let source = r#"
        model User {
            id id @primary
            age int @default("twenty")
        }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0301"));
}

#[test]
fn test_validate_unknown_referenced_model_error() {
    let source = r#"
        model Order {
            id id @primary
            user_id id @references(UnknownUser.id)
        }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0201"));
}

#[test]
fn test_validate_unknown_referenced_field_error() {
    let source = r#"
        model User {
            id id @primary
        }
        model Order {
            id id @primary
            user_id id @references(User.nonexistent_field)
        }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0202"));
}

#[test]
fn test_validate_fk_type_mismatch_error() {
    let source = r#"
        model User {
            id id @primary
        }
        model Order {
            id id @primary
            user_code string @references(User.id)
        }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0203"));
}

#[test]
fn test_validate_valid_schema() {
    let source = r#"
        model Category {
            id id @primary @autoincrement
            name string(50) @unique
        }
        model Product {
            id id @primary @autoincrement
            category_id id @references(Category.id, on_delete="cascade")
            name string(150)
            price_cents int @min(0) @default(0)
            created_at datetime @default(now)
        }
    "#;
    let schema = parse_str(source).unwrap();
    let res = validate_schema(&schema);
    assert!(res.is_ok());
    let ir = res.unwrap();
    assert_eq!(ir.models.len(), 2);
}
