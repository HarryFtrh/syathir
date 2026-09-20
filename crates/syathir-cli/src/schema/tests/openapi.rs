use super::super::codegen::openapi::generate_openapi_spec;
use super::super::parser::parse_str;
use super::super::validate::validate_schema;


#[test]
fn test_openapi_spec_generation() {
    let input = r#"
enum Priority {
    LOW
    HIGH
}

model Task {
    id
    @tenant
    title string(100)
    score int @min(3)
    user_email string @email
    priority Priority @default(LOW)
    is_done bool @default(false)
    @timestamps
}


"#;
    let ast = parse_str(input).unwrap();
    let schema = validate_schema(&ast).unwrap();

    let spec = generate_openapi_spec(&schema, "Tasks API", "2.0.0");

    assert_eq!(spec["openapi"], "3.1.0");
    assert_eq!(spec["info"]["title"], "Tasks API");
    assert_eq!(spec["info"]["version"], "2.0.0");

    // Paths
    let paths = spec["paths"].as_object().unwrap();
    assert!(paths.contains_key("/api/tasks"));
    assert!(paths.contains_key("/api/tasks/{id}"));

    let list_op = &paths["/api/tasks"]["get"];
    assert_eq!(list_op["summary"], "List all tasks");

    let create_op = &paths["/api/tasks"]["post"];
    assert_eq!(create_op["summary"], "Create a new Task");

    // Components
    let schemas = spec["components"]["schemas"].as_object().unwrap();
    assert!(schemas.contains_key("Task"));
    assert!(schemas.contains_key("CreateTaskRequest"));
    assert!(schemas.contains_key("UpdateTaskRequest"));
    assert!(schemas.contains_key("Priority"));
    assert!(schemas.contains_key("ValidationError"));

    // Check Priority enum
    let priority_schema = &schemas["Priority"];
    assert_eq!(priority_schema["type"], "string");
    let variants = priority_schema["enum"].as_array().unwrap();
    assert_eq!(variants.len(), 2);

    // Check validation constraints on CreateTaskRequest
    let create_props = &schemas["CreateTaskRequest"]["properties"];
    assert_eq!(create_props["title"]["maxLength"], 100);
    assert_eq!(create_props["score"]["minimum"], 3);
    assert_eq!(create_props["user_email"]["format"], "email");

}
