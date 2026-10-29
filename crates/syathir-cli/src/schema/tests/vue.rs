use super::super::codegen::vue::{
    generate_ts_types, generate_vue_form, generate_vue_index, generate_vue_show,
};
use super::super::parser::parse_str;
use super::super::stubs::StubManager;
use super::super::validate::validate_schema;

#[test]
fn test_vue_codegen_index_and_show() {
    let input = r#"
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

"#;
    let ast = parse_str(input).unwrap();
    let schema = validate_schema(&ast).unwrap();
    let product = &schema.models[0];
    let mgr = StubManager::new(".", None);

    // 1. TypeScript types
    let ts = generate_ts_types(product, &schema.enums, &mgr);
    assert!(ts.contains("export interface Product {"));
    assert!(ts.contains("export interface CreateProductInput {"));
    assert!(ts.contains("export interface UpdateProductInput {"));
    assert!(ts.contains("export type Status ="));
    assert!(ts.contains("| 'ACTIVE'"));
    assert!(ts.contains("| 'INACTIVE'"));

    // 2. Index.vue
    let index_vue = generate_vue_index(product, &mgr);
    assert!(index_vue.contains("defineProps<{"));
    assert!(index_vue.contains("products: Product[];"));
    assert!(index_vue.contains("router.delete(`/products/${id}`)"));
    assert!(index_vue.contains("filteredItems"));
    // Zero mock fallbacks check!
    assert!(!index_vue.contains(".catch("));

    // 3. Show.vue
    let show_vue = generate_vue_show(product, &mgr);
    assert!(show_vue.contains("item: Product;"));
    assert!(show_vue.contains("router.delete(`/products/${props.item.id}`)"));
    assert!(show_vue.contains("Product Details"));

    // 4. Form.vue
    let form_vue = generate_vue_form(product, &schema.enums, &mgr);
    assert!(form_vue.contains("useForm({"));
    assert!(form_vue.contains("form.post('/products')"));
    assert!(form_vue.contains("form.put(`/products/${props.item.id}`)"));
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

    // 1. Publish default stubs (4 Vue + 5 Rust stubs = 9 total)
    let published = mgr.publish_to(&root.join("stubs"), false).unwrap();
    assert_eq!(published.len(), 9);
    assert!(root.join("stubs/vue/Index.vue.stub").exists());
    assert!(root.join("stubs/vue/Show.vue.stub").exists());
    assert!(root.join("stubs/vue/Form.vue.stub").exists());
    assert!(root.join("stubs/vue/types.ts.stub").exists());
    assert!(root.join("stubs/rust/model.rs.stub").exists());
    assert!(root.join("stubs/rust/controller.rs.stub").exists());
    assert!(root.join("stubs/rust/request.rs.stub").exists());
    assert!(root.join("stubs/rust/resource.rs.stub").exists());
    assert!(root.join("stubs/rust/module.rs.stub").exists());

    // 2. Override Index.vue.stub with custom UI
    let custom_stub = r#"<!-- Custom Tailwind/Shadcn Stub -->
<template>
  <div class="custom-shadcn-table">
    <h1>Custom {{ TitlePlural }}</h1>
  </div>
</template>"#;
    std::fs::write(root.join("stubs/vue/Index.vue.stub"), custom_stub).unwrap();

    // 3. Render using custom local stub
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
        api_only: true, // Headless API mode!
        modular: false,
        flutter: false,
        stubs_dir: None,
    };

    let files = generate_from_schema(&schema_file, &root, &opts).unwrap();
    assert!(!files.is_empty());

    // Backend artifacts must exist
    assert!(root.join("src/models/item.rs").exists());
    assert!(root
        .join("src/http/controllers/item_controller.rs")
        .exists());
    assert!(root
        .join("src/http/requests/create_item_request.rs")
        .exists());

    // Frontend Vue pages must NOT exist because api_only is true
    assert!(!root.join("resources/js/Pages/Item/Index.vue").exists());
    assert!(!root.join("resources/js/types/item.ts").exists());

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
        modular: true, // Modular domain-driven mode!
        flutter: false,
        stubs_dir: None,
    };

    let files = generate_from_schema(&schema_file, &root, &opts).unwrap();
    assert!(!files.is_empty());

    // Domain module artifacts must exist in src/modules/order/
    assert!(root.join("src/modules/order/mod.rs").exists());
    assert!(root.join("src/modules/order/models.rs").exists());
    assert!(root.join("src/modules/order/requests.rs").exists());
    assert!(root.join("src/modules/order/resources.rs").exists());
    assert!(root.join("src/modules/order/controllers.rs").exists());

    // Root module aggregator must exist
    assert!(root.join("src/modules/mod.rs").exists());
    let root_mod = std::fs::read_to_string(root.join("src/modules/mod.rs")).unwrap();
    assert!(root_mod.contains("pub mod order;"));
    assert!(root_mod.contains("pub use order::OrderModule;"));

    let _ = std::fs::remove_dir_all(&root);
}
