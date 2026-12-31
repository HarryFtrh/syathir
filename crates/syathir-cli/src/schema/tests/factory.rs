use super::super::codegen::factory::generate_factory_rs;
use super::super::parser::parse_str;
use super::super::validate::validate_schema;

#[test]
fn test_factory_generation() {
    let input = r"
enum Status {
    PENDING
    DONE
}

model Invoice {
    id
    @tenant
    customer_name string
    billing_email string @email
    total_amount decimal(12, 2)
    status Status @default(PENDING)
    @timestamps
}

";
    let ast = parse_str(input).unwrap();
    let schema = validate_schema(&ast).unwrap();
    let invoice = &schema.models[0];

    let factory_rs = generate_factory_rs(invoice, &schema.enums);

    assert!(factory_rs.contains("pub struct InvoiceFactory"));
    assert!(factory_rs.contains("impl InvoiceFactory"));
    assert!(factory_rs.contains("attributes.insert(\"tenant_id\".to_string(), json!(1))"));
    assert!(!factory_rs.contains("attributes.insert(\"location_id\""));
    assert!(factory_rs
        .contains("attributes.insert(\"billing_email\".to_string(), json!(\"user@example.com\"))"));
    assert!(factory_rs.contains("attributes.insert(\"status\".to_string(), json!(\"PENDING\"))"));
    assert!(factory_rs.contains("pub fn set(mut self"));
    assert!(factory_rs.contains("pub fn make(&self) -> Value"));
    assert!(factory_rs.contains("pub fn make_many(&self, count: usize) -> Vec<Value>"));
    assert!(factory_rs.contains("pub fn count(&self, count: usize) -> Vec<Value>"));
}

#[test]
fn test_factory_defaults_respect_field_type_over_name_heuristics() {
    let input = r"
model Account {
    id
    email_verified bool
    email_verified_at datetime
    total_count int
    price_currency string
    has_description bool
}
";
    let ast = parse_str(input).unwrap();
    let schema = validate_schema(&ast).unwrap();
    let factory_rs = generate_factory_rs(&schema.models[0], &schema.enums);

    assert!(factory_rs.contains("attributes.insert(\"email_verified\".to_string(), json!(true))"));
    assert!(factory_rs.contains(
        "attributes.insert(\"email_verified_at\".to_string(), json!(\"2026-01-01T00:00:00Z\"))"
    ));
    assert!(factory_rs.contains("attributes.insert(\"total_count\".to_string(), json!(1))"));
    assert!(factory_rs
        .contains("attributes.insert(\"price_currency\".to_string(), json!(\"Sample text\"))"));
    assert!(factory_rs.contains("attributes.insert(\"has_description\".to_string(), json!(true))"));
}
