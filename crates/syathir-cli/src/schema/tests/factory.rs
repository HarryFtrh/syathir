use super::super::codegen::factory::generate_factory_rs;
use super::super::parser::parse_str;
use super::super::validate::validate_schema;

#[test]
fn test_factory_generation() {
    let input = r#"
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

"#;
    let ast = parse_str(input).unwrap();
    let schema = validate_schema(&ast).unwrap();
    let invoice = &schema.models[0];

    let factory_rs = generate_factory_rs(invoice, &schema.enums);

    assert!(factory_rs.contains("pub struct InvoiceFactory"));
    assert!(factory_rs.contains("impl InvoiceFactory"));
    assert!(factory_rs.contains("attributes.insert(\"tenant_id\".to_string(), json!(1))"));
    assert!(factory_rs.contains("attributes.insert(\"location_id\".to_string(), json!(1))"));
    assert!(factory_rs
        .contains("attributes.insert(\"billing_email\".to_string(), json!(\"user@example.com\"))"));
    assert!(factory_rs.contains("attributes.insert(\"status\".to_string(), json!(\"PENDING\"))"));
    assert!(factory_rs.contains("pub fn set(mut self"));
    assert!(factory_rs.contains("pub fn make(&self) -> Value"));
    assert!(factory_rs.contains("pub fn make_many(&self, count: usize) -> Vec<Value>"));
    assert!(factory_rs.contains("pub fn count(&self, count: usize) -> Vec<Value>"));
}
