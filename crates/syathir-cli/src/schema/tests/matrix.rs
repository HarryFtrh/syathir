use super::super::parser::parse_str;
use super::super::validate::validate_schema;

#[test]
fn test_error_code_e0001_syntax_error() {
    let source = "model Broken { name string ";
    let err = parse_str(source).unwrap_err();
    assert_eq!(err.code, "E0001");
}

#[test]
fn test_error_code_e0101_duplicate_model() {
    let source = "model Item { id id @primary } model Item { id id @primary }";
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0101"));
}

#[test]
fn test_error_code_e0102_duplicate_field() {
    let source = "model Item { id id @primary title string title text }";
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0102"));
}

#[test]
fn test_error_code_e0201_unknown_model() {
    let source = "model Item { id id @primary parent_id id @references(Unknown.id) }";
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0201"));
}

#[test]
fn test_error_code_e0202_unknown_field() {
    let source = r#"
        model Parent { id id @primary }
        model Item { id id @primary parent_id id @references(Parent.missing_id) }
    "#;
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0202"));
}

#[test]
fn test_error_code_e0203_incompatible_fk_type() {
    let source = r#"
        model Parent { id id @primary }
        model Item { id id @primary parent_code string @references(Parent.id) }
    "#;
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0203"));
}

#[test]
fn test_error_code_e0301_invalid_default() {
    let source = "model Item { id id @primary stock int @default(\"none\") }";
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0301"));
}

#[test]
fn test_error_code_e0302_invalid_autoincrement() {
    let source = "model Item { id id @primary slug string @autoincrement }";
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0302"));
}

#[test]
fn test_error_code_e0303_multiple_primary_keys() {
    let source = "model Item { id1 id @primary id2 id @primary }";
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0303"));
}

#[test]
fn test_error_code_e0304_incompatible_constraint() {
    let source = "model Item { id id @primary description text @min(10) }";
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0304"));
}

#[test]
fn test_error_code_e0002_unterminated_string() {
    let source = "model Item { id id @primary name string @default(\"unclosed) }";
    let err = parse_str(source).unwrap_err();
    assert_eq!(err.code, "E0002");
    assert!(err.message.contains("Unterminated string"));
}

#[test]
fn test_error_code_e0003_unexpected_character() {
    let source = "model Item { id id @primary name string # }";
    let err = parse_str(source).unwrap_err();
    assert_eq!(err.code, "E0003");
    assert!(err.message.contains("Unexpected character `#`"));
}

#[test]
fn test_error_code_e0305_missing_primary_key() {
    let source = "model Item { title string }";
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    assert!(errs.iter().any(|e| e.code == "E0305"));
}

#[test]
fn test_diagnostic_pretty_rendering() {
    let source = "model Item { id id @primary parent_code string @references(Parent.id) }";
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    let rendered = errs[0].render(source);
    assert!(rendered.contains("error[E0201]"));
    assert!(rendered.contains("--> schema.syathir:1:"));
    assert!(rendered.contains("= note:"));
    assert!(rendered.contains("= help:"));
}

#[test]
fn test_diagnostic_with_labels() {
    let source = r#"
        model Parent { id id @primary }
        model Item { id id @primary parent_code string @references(Parent.id) }
    "#;
    let ast = parse_str(source).unwrap();
    let errs = validate_schema(&ast).unwrap_err();
    let fk_err = errs.iter().find(|e| e.code == "E0203").unwrap();
    let rendered = fk_err.render(source);
    assert!(rendered.contains("error[E0203]"));
    assert!(rendered.contains("incompatible foreign key type"));
    assert!(rendered.contains("= note:"));
    assert!(rendered.contains("= help:"));
}
