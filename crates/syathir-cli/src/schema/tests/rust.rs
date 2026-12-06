use super::super::codegen::rust::{
    generate_combined_requests_rs, generate_controller_rs, generate_create_request_rs,
    generate_model_rs, generate_module_rs, generate_resource_rs, generate_update_request_rs,
};
use super::super::parser::parse_str;
use super::super::stubs::StubManager;
use super::super::validate::validate_schema;

#[test]
fn test_rust_code_generation() {
    let source = r#"
        model Product {
            id id @primary @autoincrement
            name string(100)
            description text?
            price_cents int @min(0)
            created_at datetime @default(now)
        }
    "#;

    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let model = &ir.models[0];
    let mgr = StubManager::new(".", None);

    // 1. Model
    let model_code = generate_model_rs(model, &mgr, false);
    assert!(model_code.contains("pub struct Product {"));
    assert!(model_code.contains("pub id: i64,"));
    assert!(model_code.contains("pub name: String,"));
    assert!(model_code.contains("pub description: Option<String>,"));
    assert!(model_code.contains("impl Model for Product {"));

    // 2. Create Request DTO
    let create_req = generate_create_request_rs(model, &mgr);
    assert!(create_req.contains("pub struct CreateProductRequest {"));
    assert!(create_req.contains("#[validate(length(max = 100))]"));
    assert!(create_req.contains("pub name: String,"));
    assert!(create_req.contains("#[validate(range(min = 0))]"));
    assert!(create_req.contains("pub price_cents: i64,"));
    assert!(create_req.contains("impl FormRequest for CreateProductRequest {"));
    // primary key and timestamps must NOT be in create request
    assert!(!create_req.contains("pub id:"));
    assert!(!create_req.contains("pub created_at:"));

    // 3. Update Request DTO
    let update_req = generate_update_request_rs(model, &mgr);
    assert!(update_req.contains("pub struct UpdateProductRequest {"));
    assert!(update_req.contains("pub name: Option<String>,"));
    assert!(update_req.contains("pub price_cents: Option<i64>,"));
    assert!(update_req.contains("impl FormRequest for UpdateProductRequest {"));

    // 4. Resource Transformer
    let resource_code = generate_resource_rs(model, &mgr, false);
    assert!(resource_code.contains("pub struct ProductResource;"));
    assert!(resource_code.contains("impl Resource for ProductResource {"));
    assert!(resource_code.contains("fn to_object(model: &Self::Model) -> ResourceObject {"));

    // 5. Controller
    let ctrl_code = generate_controller_rs(model, &mgr, true);
    assert!(ctrl_code.contains("pub struct ProductController;"));
    assert!(ctrl_code.contains("use super::requests::CreateProductRequest;"));
    assert!(ctrl_code.contains("use syathir::prelude::*;"));
    assert!(ctrl_code.contains("pub async fn index(db: Db)"));
    assert!(!ctrl_code.contains("use use "));
    assert!(ctrl_code.contains("-> ApiResult {"));
    assert!(ctrl_code.contains("-> CreatedResult {"));
    assert!(ctrl_code.contains("pub fn router<S>() -> Router<S>"));
    // axum 0.8 panics at router construction on legacy `/:param` captures.
    assert!(ctrl_code.contains(r#""/{id}""#));
    assert!(!ctrl_code.contains(r#""/:"#), "generated controller uses axum<0.8 `/:param` syntax");

    // 6. Module
    let mod_code = generate_module_rs(model, &mgr);
    assert!(mod_code.contains("pub struct ProductModule;"));
    assert!(mod_code.contains("impl Module for ProductModule {"));
    assert!(mod_code.contains(r#"fn name(&self) -> &'static str"#));
}

#[test]
fn test_rust_generation_determinism() {
    let source = r#"
        model Account {
            id id @primary @autoincrement
            username string(30) @unique
        }
    "#;
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let model = &ir.models[0];
    let mgr = StubManager::new(".", None);

    let m1 = generate_model_rs(model, &mgr, false);
    let m2 = generate_model_rs(model, &mgr, false);
    assert_eq!(m1, m2);

    let c1 = generate_create_request_rs(model, &mgr);
    let c2 = generate_create_request_rs(model, &mgr);
    assert_eq!(c1, c2);

    let u1 = generate_update_request_rs(model, &mgr);
    let u2 = generate_update_request_rs(model, &mgr);
    assert_eq!(u1, u2);
}

#[test]
fn test_rust_pk_types_and_deduplicated_regex_requests() {
    let source = r#"
        model ApiKey {
            key_id uuid @primary
            code string(64) @regex("^[A-Z0-9_]+$")
        }
    "#;
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let model = &ir.models[0];
    let mgr = StubManager::new(".", None);

    let model_rs = generate_model_rs(model, &mgr, false);
    assert!(model_rs.contains("type Key = uuid::Uuid;"));
    assert!(model_rs.contains("self.key_id"));

    let ctrl_rs = generate_controller_rs(model, &mgr, false);
    assert!(ctrl_rs.contains("Path(id): Path<uuid::Uuid>"));
    assert!(ctrl_rs.contains(".put(Self::update)"));
    assert!(ctrl_rs.contains(".patch(Self::update)"));

    let combined_req = generate_combined_requests_rs(model, &mgr);
    assert!(combined_req.contains("static RE_CODE:"));
    assert!(combined_req.contains("static RE_UPDATE_CODE:"));
    assert_eq!(combined_req.matches("use serde::Deserialize;").count(), 1);
}
