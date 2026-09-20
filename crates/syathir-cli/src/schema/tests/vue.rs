use super::super::codegen::vue::{
    generate_ts_types, generate_vue_form, generate_vue_index, generate_vue_show,
};
use super::super::parser::parse_str;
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

    // 1. TypeScript types
    let ts = generate_ts_types(product, &schema.enums);
    assert!(ts.contains("export interface Product {"));
    assert!(ts.contains("export interface CreateProductInput {"));
    assert!(ts.contains("export interface UpdateProductInput {"));
    assert!(ts.contains("export type Status ="));
    assert!(ts.contains("| 'ACTIVE'"));
    assert!(ts.contains("| 'INACTIVE'"));

    // 2. Index.vue
    let index_vue = generate_vue_index(product);
    assert!(index_vue.contains("defineProps<{"));
    assert!(index_vue.contains("products: Product[];"));
    assert!(index_vue.contains("router.delete(`/products/${id}`)"));
    assert!(index_vue.contains("filteredItems"));
    // Zero mock fallbacks check!
    assert!(!index_vue.contains(".catch("));

    // 3. Show.vue
    let show_vue = generate_vue_show(product);
    assert!(show_vue.contains("item: Product;"));
    assert!(show_vue.contains("router.delete(`/products/${props.item.id}`)"));
    assert!(show_vue.contains("Product Details"));

    // 4. Form.vue
    let form_vue = generate_vue_form(product, &schema.enums);
    assert!(form_vue.contains("useForm({"));
    assert!(form_vue.contains("form.post('/products')"));
    assert!(form_vue.contains("form.put(`/products/${props.item.id}`)"));
    assert!(form_vue.contains("form.errors.name"));
    assert!(form_vue.contains("<select"));
    assert!(form_vue.contains(r#"<option value="ACTIVE">ACTIVE</option>"#));
}
