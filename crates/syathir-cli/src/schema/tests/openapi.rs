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

    let paths = spec["paths"].as_object().unwrap();
    assert!(paths.contains_key("/api/tasks"));
    assert!(paths.contains_key("/api/tasks/{id}"));

    let list_op = &paths["/api/tasks"]["get"];
    assert_eq!(list_op["summary"], "List all tasks");

    let create_op = &paths["/api/tasks"]["post"];
    assert_eq!(create_op["summary"], "Create a new Task");

    let schemas = spec["components"]["schemas"].as_object().unwrap();
    assert!(schemas.contains_key("Task"));
    assert!(schemas.contains_key("CreateTaskRequest"));
    assert!(schemas.contains_key("UpdateTaskRequest"));
    assert!(schemas.contains_key("Priority"));
    assert!(schemas.contains_key("ValidationError"));

    let priority_schema = &schemas["Priority"];
    assert_eq!(priority_schema["type"], "string");
    let variants = priority_schema["enum"].as_array().unwrap();
    assert_eq!(variants.len(), 2);

    let create_props = &schemas["CreateTaskRequest"]["properties"];
    assert_eq!(create_props["title"]["maxLength"], 100);
    assert_eq!(create_props["score"]["minimum"], 3);
    assert_eq!(create_props["user_email"]["format"], "email");
}

#[test]
fn test_openapi_excludes_sensitive_fields_from_update_schema() {
    let input = r#"
model Account {
    id
    email string @email
    password_hash string
    api_key string
    remember_token string?
    role string
    is_admin bool @default(false)
    permissions text?
}
"#;
    let ast = parse_str(input).unwrap();
    let schema = validate_schema(&ast).unwrap();
    let spec = generate_openapi_spec(&schema, "Auth API", "1.0.0");
    let schemas = spec["components"]["schemas"].as_object().unwrap();

    let model_props = schemas["Account"]["properties"].as_object().unwrap();
    assert!(!model_props.contains_key("password_hash"));
    assert!(!model_props.contains_key("api_key"));
    assert!(!model_props.contains_key("remember_token"));
    assert!(model_props.contains_key("email"));

    for req_name in ["CreateAccountRequest", "UpdateAccountRequest"] {
        let props = schemas[req_name]["properties"].as_object().unwrap();
        assert!(props.contains_key("email"), "{req_name} should keep email");
        for blocked in [
            "password_hash",
            "api_key",
            "remember_token",
            "role",
            "is_admin",
            "permissions",
        ] {
            assert!(
                !props.contains_key(blocked),
                "{req_name} must exclude sensitive field `{blocked}`"
            );
        }
    }
}
