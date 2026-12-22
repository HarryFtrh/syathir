use super::super::codegen::rust::{
    generate_combined_requests_rs, generate_controller_rs, generate_create_request_rs,
    generate_model_rs, generate_module_rs, generate_repository_rs, generate_resource_rs,
    generate_update_request_rs,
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

    let model_code = generate_model_rs(model, &mgr, false);
    assert!(model_code.contains("pub struct Product {"));
    assert!(model_code.contains("pub id: i64,"));
    assert!(model_code.contains("pub name: String,"));
    assert!(model_code.contains("pub description: Option<String>,"));
    assert!(model_code.contains("impl Model for Product {"));

    let create_req = generate_create_request_rs(model, &mgr);
    assert!(create_req.contains("pub struct CreateProductRequest {"));
    assert!(create_req.contains("#[validate(length(max = 100))]"));
    assert!(create_req.contains("pub name: String,"));
    assert!(create_req.contains("#[validate(range(min = 0))]"));
    assert!(create_req.contains("pub price_cents: i64,"));
    assert!(create_req.contains("impl FormRequest for CreateProductRequest {"));

    assert!(!create_req.contains("pub id:"));
    assert!(!create_req.contains("pub created_at:"));

    let update_req = generate_update_request_rs(model, &mgr);
    assert!(update_req.contains("pub struct UpdateProductRequest {"));
    assert!(update_req.contains("pub name: Option<String>,"));
    assert!(update_req.contains("pub price_cents: Option<i64>,"));
    assert!(update_req.contains("impl FormRequest for UpdateProductRequest {"));

    let resource_code = generate_resource_rs(model, &mgr, false);
    assert!(resource_code.contains("pub struct ProductResource;"));
    assert!(resource_code.contains("impl Resource for ProductResource {"));
    assert!(resource_code.contains("fn to_object(model: &Self::Model) -> ResourceObject {"));

    let repo_code = generate_repository_rs(model, &mgr, true);
    assert!(repo_code.contains("pub struct ProductRepository;"));
    assert!(repo_code.contains("Product::query(exec)"));
    assert!(repo_code.contains("Product::create(exec, &fields)"));
    assert!(repo_code.contains("Product::delete_by_id(exec, id)"));

    let ctrl_code = generate_controller_rs(model, &mgr, true);
    assert!(ctrl_code.contains("pub struct ProductController;"));
    assert!(ctrl_code.contains("use super::requests::CreateProductRequest;"));
    assert!(ctrl_code.contains("use super::repositories::ProductRepository;"));
    assert!(ctrl_code.contains("use syathir::prelude::*;"));
    assert!(ctrl_code.contains("db: Db,"));
    assert!(ctrl_code.contains("Query(pagination): Query<PaginationParams>"));
    assert!(ctrl_code.contains("PathId(id): PathId"));
    assert!(ctrl_code
        .contains("ProductRepository::paginate(&db, pagination.page, pagination.per_page)"));
    assert!(!ctrl_code.contains("INSERT INTO"));
    assert!(!ctrl_code.contains("SELECT "));
    assert!(!ctrl_code.contains("Statement::from_sql"));
    assert!(!ctrl_code.contains("use use "));
    assert!(ctrl_code.contains("-> ApiResult {"));
    assert!(ctrl_code.contains("-> CreatedResult {"));
    assert!(ctrl_code.contains("pub fn router<S>() -> Router<S>"));

    assert!(ctrl_code.contains(r#""/{id}""#));
    assert!(
        !ctrl_code.contains(r#""/:"#),
        "generated controller uses axum<0.8 `/:param` syntax"
    );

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
            limit decimal(12, 2) @min(0) @max(100)
        }
    "#;
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let model = &ir.models[0];
    let mgr = StubManager::new(".", None);

    let model_rs = generate_model_rs(model, &mgr, false);
    assert!(model_rs.contains("type Key = syathir::orm::Uuid;"));
    assert!(model_rs.contains("self.key_id"));

    let ctrl_rs = generate_controller_rs(model, &mgr, false);
    assert!(ctrl_rs.contains("Path(id): Path<syathir::orm::Uuid>"));
    assert!(ctrl_rs.contains(".put(Self::update)"));
    assert!(ctrl_rs.contains(".patch(Self::update)"));

    let combined_req = generate_combined_requests_rs(model, &mgr);
    assert!(combined_req.contains("fn validate_re_code("));
    assert!(combined_req.contains("fn validate_re_update_code("));
    assert!(combined_req.contains("std::sync::OnceLock"));
    assert!(combined_req.contains("range(min = 0.0, max = 100.0)"));
    assert!(!combined_req.contains("LazyLock"));
    assert_eq!(combined_req.matches("use serde::Deserialize;").count(), 1);
}

#[test]
fn test_rust_optional_fk_and_manual_non_uuid_pk_and_flutter_enum_import() {
    let source = r#"
        enum Tier {
            Free
            Pro
        }
        model Country {
            code string(2) @primary
            name string(80)
        }
        model Customer {
            id id @primary @autoincrement
            country_code string(2)? @references(Country.code)
            tier Tier @default(Free)
        }
    "#;
    let ast = parse_str(source).unwrap();
    let ir = validate_schema(&ast).unwrap();
    let country = &ir.models[0];
    let customer = &ir.models[1];
    let mgr = StubManager::new(".", None);

    let create_country = generate_create_request_rs(country, &mgr);
    assert!(create_country.contains("pub code: String,"));
    let repo_country = generate_repository_rs(country, &mgr, true);
    assert!(repo_country.contains("payload.code.into_param()"));

    let customer_rs = generate_model_rs(customer, &mgr, false);
    assert!(customer_rs.contains("match &self.country_code {"));
    assert!(customer_rs.contains("Some(id) => store.find(id).await"));

    let dart = super::super::codegen::flutter::generate_dart_model(customer);
    assert!(dart.contains("import 'tier_enum.dart';"));
}
