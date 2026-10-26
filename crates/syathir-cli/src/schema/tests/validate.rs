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

#[test]
fn test_validate_duplicate_enum_error() {
    let source = r#"
        enum Role { Admin, User }
        enum Role { SuperAdmin }
        model User { id id @primary }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0103"));
}

#[test]
fn test_validate_empty_enum_error() {
    let source = r#"
        enum Role {}
        model User { id id @primary }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0104"));
}

#[test]
fn test_validate_unknown_enum_type_error() {
    let source = r#"
        model User {
            id id @primary
            role NonExistentRole
        }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0205"));
}

#[test]
fn test_validate_invalid_composite_column_error() {
    let source = r#"
        model User {
            id id @primary
            email string
            @unique(email, non_existent_col)
        }
    "#;
    let schema = parse_str(source).unwrap();
    let errs = validate_schema(&schema).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0204"));
}

#[test]
fn test_validate_valid_enum_and_composite_constraints() {
    let source = r#"
        enum Status { Pending, Active, Suspended }

        model Account {
            id id @primary
            tenant_id id
            email string
            status Status @default("Active")

            @unique(tenant_id, email)
            @index(status, tenant_id)
        }
    "#;
    let schema = parse_str(source).unwrap();
    let res = validate_schema(&schema);
    assert!(res.is_ok(), "Validation failed: {:?}", res.err());
    let ir = res.unwrap();
    assert_eq!(ir.enums.len(), 1);
    assert_eq!(ir.enums[0].name, "Status");
    assert_eq!(ir.enums[0].variants, vec!["Pending", "Active", "Suspended"]);
    assert_eq!(ir.models[0].composite_uniques.len(), 1);
    assert_eq!(
        ir.models[0].composite_uniques[0],
        vec!["tenant_id", "email"]
    );
    assert_eq!(ir.models[0].composite_indexes.len(), 1);
    assert_eq!(
        ir.models[0].composite_indexes[0],
        vec!["status", "tenant_id"]
    );
}

#[test]
fn test_validate_undefined_scope_error() {
    let source = r#"
        model Project {
            id id @primary
            org_id id @scope(organization)
            name string
        }
    "#;

    let ast = parse_str(source).unwrap();
    let res = validate_schema(&ast);
    assert!(res.is_err());
    let diags = res.unwrap_err();
    assert!(diags.iter().any(|d| d.code == "E0306"));
}

#[test]
fn test_validate_scope_self_parent_error() {
    let source = r#"
        scope loop parent loop
        model Item { id id @primary }
    "#;

    let ast = parse_str(source).unwrap();
    let res = validate_schema(&ast);
    assert!(res.is_err());
    let diags = res.unwrap_err();
    assert!(diags.iter().any(|d| d.code == "E0106"));
}

#[test]
fn test_validate_scope_multihop_cycle_and_m2m_target() {
    let source = r#"
        scope a parent b
        scope b parent a
        model Item {
            id id @primary
            @manyToMany(MissingModel)
        }
    "#;
    let ast = parse_str(source).unwrap();
    let diags = validate_schema(&ast).unwrap_err();
    assert!(diags.iter().any(|d| d.code == "E0106"));
    assert!(diags.iter().any(|d| d.code == "E0201"));
}
