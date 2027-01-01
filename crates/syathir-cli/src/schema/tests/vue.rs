use super::super::codegen::vue::{
    generate_ts_types, generate_vue_form, generate_vue_index, generate_vue_show,
};
use super::super::parser::parse_str;
use super::super::stubs::StubManager;
use super::super::validate::validate_schema;

#[test]
fn test_vue_codegen_index_and_show() {
    let input = r"
enum Status {
    ACTIVE
    INACTIVE
}

model Product {
    id
    @tenant
    name string(100)
    price decimal(10, 2)
    is_published bool @default(false)
    status Status @default(ACTIVE)
    @timestamps
}

";
    let ast = parse_str(input).unwrap();
    let schema = validate_schema(&ast).unwrap();
    let product = &schema.models[0];
    let mgr = StubManager::new(".", None);

    let ts = generate_ts_types(product, &schema.enums, &mgr);
    assert!(ts.contains("export interface Product {"));
    assert!(ts.contains("export interface CreateProductInput {"));
    assert!(ts.contains("export interface UpdateProductInput {"));
    assert!(ts.contains("export type Status ="));
    assert!(ts.contains("| 'ACTIVE'"));
    assert!(ts.contains("| 'INACTIVE'"));

    let index_vue = generate_vue_index(product, &mgr);
    assert!(index_vue.contains("defineProps<{"));
    assert!(index_vue.contains("products: Product[];"));
    assert!(index_vue.contains("router.delete(`/products/${encodeURIComponent(String(id))}`)"));
    assert!(index_vue.contains("filteredItems"));

    assert!(!index_vue.contains(".catch("));

    let show_vue = generate_vue_show(product, &mgr);
    assert!(show_vue.contains("item: Product;"));
    assert!(show_vue
        .contains("router.delete(`/products/${encodeURIComponent(String(props.item.id))}`)"));
    assert!(show_vue.contains("Product Details"));

    let form_vue = generate_vue_form(product, &schema.enums, &mgr);
    assert!(form_vue.contains("useForm({"));
    assert!(form_vue.contains("form.post('/products')"));
    assert!(form_vue.contains("form.put(`/products/${encodeURIComponent(String(props.item.id))}`)"));
    assert!(form_vue.contains("form.errors.name"));
    assert!(form_vue.contains("<select"));
    assert!(form_vue.contains(r#"<option value="ACTIVE">ACTIVE</option>"#));
}

#[test]
fn test_stub_manager_publish_and_override() {
    let test_id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("syathir_stub_test_{test_id}"));
    std::fs::create_dir_all(&root).unwrap();

    let mgr = StubManager::new(&root, None);

    let published = mgr.publish_to(&root.join("stubs"), false).unwrap();
    assert_eq!(published.len(), 10);
    assert!(root.join("stubs/vue/Index.vue.stub").exists());
    assert!(root.join("stubs/vue/Show.vue.stub").exists());
    assert!(root.join("stubs/vue/Form.vue.stub").exists());
    assert!(root.join("stubs/vue/types.ts.stub").exists());
    assert!(root.join("stubs/rust/model.rs.stub").exists());
    assert!(root.join("stubs/rust/repository.rs.stub").exists());
    assert!(root.join("stubs/rust/controller.rs.stub").exists());
    assert!(root.join("stubs/rust/request.rs.stub").exists());
    assert!(root.join("stubs/rust/resource.rs.stub").exists());
    assert!(root.join("stubs/rust/module.rs.stub").exists());

    let custom_stub = r#"<!-- Custom Tailwind/Shadcn Stub -->
<template>
  <div class="custom-shadcn-table">
    <h1>Custom {{ TitlePlural }}</h1>
  </div>
</template>"#;
    std::fs::write(root.join("stubs/vue/Index.vue.stub"), custom_stub).unwrap();

    let input = "model Customer {\n    id\n    name string\n}\n";
    let ast = parse_str(input).unwrap();
    let schema = validate_schema(&ast).unwrap();
    let customer = &schema.models[0];

    let rendered = generate_vue_index(customer, &mgr);
    assert!(rendered.contains("<!-- Custom Tailwind/Shadcn Stub -->"));
    assert!(rendered.contains("Custom Customers"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_headless_api_generation() {
    use super::super::{generate_from_schema, GeneratorOptions};

    let test_id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("syathir_api_test_{test_id}"));
    std::fs::create_dir_all(&root).unwrap();

    let schema_file = root.join("schema.syathir");
    std::fs::write(&schema_file, "model Item {\n    id\n    title string\n}\n").unwrap();

    let opts = GeneratorOptions {
        dialect: "sqlite".to_string(),
        inertia: true,
        factories: true,
        api_only: true,
        modular: false,
        flutter: false,
        sql_migrations: false,
        stubs_dir: None,
    };

    let files = generate_from_schema(&schema_file, &root, &opts).unwrap();
    assert!(!files.is_empty());

    assert!(root.join("src/models/item.rs").exists());
    assert!(root
        .join("src/http/controllers/item_controller.rs")
        .exists());
    assert!(root
        .join("src/http/requests/create_item_request.rs")
        .exists());

    assert!(!root.join("web/pages/Item/Index.vue").exists());
    assert!(!root.join("web/types/item.ts").exists());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_modular_domain_driven_generation() {
    use super::super::{generate_from_schema, GeneratorOptions};

    let test_id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("syathir_modular_test_{test_id}"));
    std::fs::create_dir_all(&root).unwrap();

    let schema_file = root.join("schema.syathir");
    std::fs::write(
        &schema_file,
        "model Order {\n    id\n    total decimal(10,2)\n}\n",
    )
    .unwrap();

    let opts = GeneratorOptions {
        dialect: "sqlite".to_string(),
        inertia: false,
        factories: false,
        api_only: true,
        modular: true,
        flutter: false,
        sql_migrations: false,
        stubs_dir: None,
    };

    let files = generate_from_schema(&schema_file, &root, &opts).unwrap();
    assert!(!files.is_empty());

    assert!(root.join("src/modules/order/mod.rs").exists());
    assert!(root.join("src/modules/order/contracts.rs").exists());
    assert!(root.join("src/modules/order/models.rs").exists());
    assert!(root.join("src/modules/order/repositories.rs").exists());
    assert!(root.join("src/modules/order/requests.rs").exists());
    assert!(root.join("src/modules/order/resources.rs").exists());
    assert!(root.join("src/modules/order/controllers.rs").exists());
    let order_mod = std::fs::read_to_string(root.join("src/modules/order/mod.rs")).unwrap();
    assert!(order_mod.contains("pub mod contracts;"));
    assert!(order_mod.contains("mod models;"));
    assert!(!order_mod.contains("pub mod models;"));

    assert!(root.join("src/modules/mod.rs").exists());
    let root_mod = std::fs::read_to_string(root.join("src/modules/mod.rs")).unwrap();
    assert!(root_mod.contains("pub mod order;"));
    assert!(root_mod.contains("pub use order::OrderModule;"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_vue_excludes_sensitive_fields_from_types_and_views() {
    let input = r"
model Account {
    id
    email string(120)
    password_hash string(255)
    secret string(255)
    role string(32)
    is_admin bool @default(false)
    permissions text?
}
";
    let ast = parse_str(input).unwrap();
    let schema = validate_schema(&ast).unwrap();
    let account = &schema.models[0];
    let mgr = StubManager::new(".", None);

    let ts = generate_ts_types(account, &schema.enums, &mgr);
    let index_vue = generate_vue_index(account, &mgr);
    let show_vue = generate_vue_show(account, &mgr);
    let form_vue = generate_vue_form(account, &schema.enums, &mgr);

    for out in [&ts, &index_vue, &show_vue, &form_vue] {
        assert!(!out.contains("password_hash"));
        assert!(!out.contains("secret"));
    }
    assert!(!form_vue.contains("id=\"role\""));
    assert!(!form_vue.contains("id=\"is_admin\""));
    assert!(!form_vue.contains("id=\"permissions\""));
    let (_, create_part) = ts
        .split_once("export interface CreateAccountInput {")
        .unwrap();
    let (create_body, update_body) = create_part
        .split_once("export interface UpdateAccountInput {")
        .unwrap();
    for body in [create_body, update_body] {
        assert!(body.contains("email"));
        assert!(!body.contains("role"));
        assert!(!body.contains("is_admin"));
        assert!(!body.contains("permissions"));
    }
}

#[test]
fn test_vue_react_svelte_exclude_implicit_tenant_scope_columns() {
    use super::super::codegen::react::{
        generate_react_form, generate_react_index, generate_react_show,
    };
    use super::super::codegen::svelte::{
        generate_svelte_form, generate_svelte_index, generate_svelte_show,
    };

    let input = r"
model Product {
    id
    @tenant
    name string(100)
    price decimal(10, 2)
}
";
    let ast = parse_str(input).unwrap();
    let schema = validate_schema(&ast).unwrap();
    let product = &schema.models[0];
    let mgr = StubManager::new(".", None);

    let ts = generate_ts_types(product, &schema.enums, &mgr);
    let (_, create_part) = ts
        .split_once("export interface CreateProductInput {")
        .unwrap();
    let (create_body, update_body) = create_part
        .split_once("export interface UpdateProductInput {")
        .unwrap();
    assert!(!create_body.contains("tenant_id"));
    assert!(!update_body.contains("tenant_id"));

    for out in [
        generate_vue_form(product, &schema.enums, &mgr),
        generate_vue_index(product, &mgr),
        generate_vue_show(product, &mgr),
        generate_svelte_form(product),
        generate_svelte_index(product),
        generate_svelte_show(product),
    ] {
        assert!(
            !out.contains("tenant_id"),
            "implicit @tenant column must not leak into frontend forms/views"
        );
    }

    let react_form = generate_react_form(product, &schema.enums);
    assert!(!react_form.contains("id=\"tenant_id\""));
    assert!(!react_form.contains("data.tenant_id"));
    assert!(!react_form.contains("setData('tenant_id'"));

    let react_index = generate_react_index(product);
    assert!(!react_index.contains("item.tenant_id"));
    assert!(!react_index.contains("Tenant Id"));

    let react_show = generate_react_show(product);
    assert!(!react_show.contains("item.tenant_id"));
    assert!(!react_show.contains("Tenant Id"));
}
