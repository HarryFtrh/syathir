use super::*;

pub(crate) fn add_controller(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name, layer_mod) =
        resolve_layer_target(name, "controllers", "src/http/controllers", root)?;
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} controller

use syathir::prelude::*;

pub async fn index() -> Json<serde_json::Value> {{
    Json(serde_json::json!({{ "controller": "{type_name}", "action": "index" }}))
}}
"#
        ),
    )?;
    ensure_submod_export(layer_mod.as_deref(), &file_stem)?;
    println!("Added controller {}", path.display());
    Ok(())
}

pub(crate) fn add_service(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name, layer_mod) =
        resolve_layer_target(name, "services", "src/services", root)?;
    let mut type_name = to_pascal(&clean_name);
    if !type_name.ends_with("Service") {
        type_name.push_str("Service");
    }
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! `{type_name}` domain service orchestrating repositories, policies & events.

use syathir::orm::DbExec;
use syathir::prelude::*;

pub struct {type_name};

impl {type_name} {{
    pub async fn execute<E: DbExec>(_exec: &E) -> Result<serde_json::Value> {{
        Ok(serde_json::json!({{ "service": "{type_name}", "status": "ok" }}))
    }}
}}
"#
        ),
    )?;
    ensure_submod_export(layer_mod.as_deref(), &file_stem)?;
    println!("Added service {}", path.display());
    Ok(())
}

pub(crate) fn add_repository(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name, layer_mod) =
        resolve_layer_target(name, "repositories", "src/repositories", root)?;
    let mut type_name = to_pascal(&clean_name);
    if !type_name.ends_with("Repository") {
        type_name.push_str("Repository");
    }
    let model_name = type_name.trim_end_matches("Repository").to_string();
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r"//! `{type_name}` typed repository backed by `Record` & `DbExec`.

use syathir::orm::DbExec;
use syathir::prelude::*;

pub struct {type_name};

impl {type_name} {{
    pub async fn list<E: DbExec>(_exec: &E, _limit: u64) -> Result<Vec<serde_json::Value>> {{
        // Replace with `{model_name}::query(exec).order_col_desc({model_name}::C_ID).limit(limit).get().await`
        Ok(Vec::new())
    }}
}}
"
        ),
    )?;
    ensure_submod_export(layer_mod.as_deref(), &file_stem)?;
    println!("Added repository {}", path.display());
    Ok(())
}

pub(crate) fn add_model(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name, layer_mod) = resolve_layer_target(name, "models", "src/models", root)?;
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    let table_name = if file_stem.ends_with('s') {
        file_stem.clone()
    } else {
        format!("{file_stem}s")
    };
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} model (Syathir Native Record)

use syathir::prelude::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Record)]
#[table("{table_name}")]
pub struct {type_name} {{
    #[pk]
    pub id: i64,
    #[skip_insert]
    #[skip_update]
    pub created_at: String,
    #[skip_insert]
    pub updated_at: String,
}}
"#
        ),
    )?;
    ensure_submod_export(layer_mod.as_deref(), &file_stem)?;
    println!("Added model {}", path.display());
    Ok(())
}

pub(crate) fn add_job(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/jobs", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"use async_trait::async_trait;
use syathir::core::Result;
use syathir::queue::Job;
use syathir::tracing;

pub struct {type_name};

#[async_trait]
impl Job for {type_name} {{
    async fn handle(&self) -> Result<()> {{
        tracing::info!("{type_name} handled");
        Ok(())
    }}
}}
"#
        ),
    )?;
    println!("Added job {}", path.display());
    Ok(())
}

pub(crate) fn add_event(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/events", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    let event_topic = file_stem.replace('_', ".");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} domain event

use serde::{{Deserialize, Serialize}};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct {type_name} {{
    pub id: String,
}}

impl syathir::event::Event for {type_name} {{
    fn event_name() -> &'static str {{
        "{event_topic}"
    }}
}}
"#
        ),
    )?;
    println!("Added event {}", path.display());
    Ok(())
}

pub(crate) fn add_listener(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/listeners", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} event listener

use async_trait::async_trait;
use syathir::prelude::*;

pub struct {type_name};

#[async_trait]
impl<E: syathir::event::Event> syathir::event::Listener<E> for {type_name} {{
    async fn handle(&self, _event: &E) -> Result<()> {{
        tracing::info!("Handled event in {{}}", stringify!({type_name}));
        Ok(())
    }}
}}
"#
        ),
    )?;
    println!("Added listener {}", path.display());
    Ok(())
}

pub(crate) fn add_mail(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/mail", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} mailable

use async_trait::async_trait;
use syathir::mail::{{Mailable, Message}};
use syathir::prelude::*;

pub struct {type_name} {{
    pub to: String,
    pub subject: String,
}}

impl {type_name} {{
    pub fn new(to: impl Into<String>, subject: impl Into<String>) -> Self {{
        Self {{
            to: to.into(),
            subject: subject.into(),
        }}
    }}
}}

#[async_trait]
impl Mailable for {type_name} {{
    async fn envelope(&self) -> Result<Message> {{
        Ok(Message::to(&self.to)
            .subject(&self.subject)
            .html(format!("<h1>Hello</h1><p>Mailable message from {{}}.</p>", stringify!({type_name}))))
    }}
}}
"#
        ),
    )?;
    println!("Added mail {}", path.display());
    Ok(())
}

pub(crate) fn add_notification(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/notifications", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} notification

use async_trait::async_trait;
use syathir::notify::{{Channel, Notifiable, Notification}};
use syathir::mail::Message;
use syathir::prelude::*;

pub struct {type_name} {{
    pub title: String,
}}

impl {type_name} {{
    pub fn new(title: impl Into<String>) -> Self {{
        Self {{
            title: title.into(),
        }}
    }}
}}

#[async_trait]
impl Notification for {type_name} {{
    fn via(&self) -> Vec<Channel> {{
        vec![Channel::Mail, Channel::Database]
    }}

    async fn to_mail(&self, notifiable: &dyn Notifiable) -> Result<Option<Message>> {{
        if let Some(to) = notifiable.route_notification_for_mail() {{
            Ok(Some(
                Message::to(to)
                    .subject(&self.title)
                    .body(format!("Notification: {{}}", self.title)),
            ))
        }} else {{
            Ok(None)
        }}
    }}

    async fn to_database(&self, _notifiable: &dyn Notifiable) -> Result<Option<serde_json::Value>> {{
        Ok(Some(serde_json::json!({{
            "title": self.title,
        }})))
    }}
}}
"#
        ),
    )?;
    println!("Added notification {}", path.display());
    Ok(())
}

pub(crate) fn add_command(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/commands", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} console command

use syathir::core::Result;

#[derive(Debug, Clone, Default)]
pub struct {type_name} {{
    pub name: Option<String>,
}}

impl {type_name} {{
    pub async fn handle(&self) -> Result<()> {{
        println!("Executing command {type_name} with argument: {{:?}}", self.name);
        Ok(())
    }}
}}
"#
        ),
    )?;
    println!("Added command {}", path.display());
    Ok(())
}

pub(crate) fn add_contract(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/contracts", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r"//! {type_name} contract for decoupled bounded contexts

use async_trait::async_trait;
use serde::{{Deserialize, Serialize}};
use syathir::core::Result;
use syathir::ServiceContract;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct {type_name}Dto {{
    pub id: String,
    pub payload: serde_json::Value,
}}

#[async_trait]
pub trait {type_name}: ServiceContract {{
    async fn execute(&self, dto: {type_name}Dto) -> Result<serde_json::Value>;
}}
"
        ),
    )?;
    println!("Added contract {}", path.display());
    Ok(())
}

pub(crate) fn add_channel(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/channels", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! {type_name} custom notification channel

use async_trait::async_trait;
use serde_json::Value;
use syathir::notify::{{CustomChannel, Notifiable}};
use syathir::core::Result;
use syathir::tracing;

#[derive(Clone, Default)]
pub struct {type_name};

impl {type_name} {{
    pub fn new() -> Self {{
        Self
    }}
}}

#[async_trait]
impl CustomChannel for {type_name} {{
    async fn send(&self, notifiable: &dyn Notifiable, payload: Value) -> Result<()> {{
        let recipient_key = notifiable.key();
        tracing::info!(
            recipient = %recipient_key,
            payload = %payload,
            "Delivered notification via {type_name}"
        );
        Ok(())
    }}
}}
"#
        ),
    )?;
    println!("Added channel {}", path.display());
    Ok(())
}

pub(crate) fn add_middleware(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/http/middleware", root);
    let type_name = to_pascal(&clean_name);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r"use syathir::http::{{Next, Request, Response}};

pub async fn {file_stem}(req: Request, next: Next) -> Response {{
    next.run(req).await
}}
"
        ),
    )?;
    println!("Added middleware {}", path.display());
    Ok(())
}

pub(crate) fn add_request(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name, layer_mod) =
        resolve_layer_target(name, "requests", "src/http/requests", root)?;
    let mut type_name: String = to_pascal(&clean_name);
    if !type_name.ends_with("Request") {
        type_name.push_str("Request");
    }
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r"use async_trait::async_trait;
use serde::Deserialize;
use syathir::prelude::*;

#[derive(Debug, Deserialize, Validate)]
pub struct {type_name} {{
    #[validate(length(min = 1))]
    pub name: String,
}}

#[async_trait]
impl FormRequest for {type_name} {{
    async fn authorize(&self) -> bool {{
        true
    }}
}}
"
        ),
    )?;
    ensure_submod_export(layer_mod.as_deref(), &file_stem)?;
    println!("Added request {}", path.display());
    Ok(())
}

pub(crate) fn add_policy(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/policies", root);
    let mut type_name: String = to_pascal(&clean_name);
    if !type_name.ends_with("Policy") {
        type_name.push_str("Policy");
    }
    let resource = type_name.trim_end_matches("Policy").to_string();
    let resource_slug = to_snake(&resource);
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"//! Authorization policy for `{resource}` resources.

use syathir::auth::{{Authorizable, User}};

pub struct {type_name};

impl {type_name} {{
    pub fn view_any(user: Option<&User>) -> bool {{
        user.is_some()
    }}

    pub fn create(user: Option<&User>) -> bool {{
        user.is_some()
    }}

    pub fn update(user: Option<&User>) -> bool {{
        user.map(|u| u.has_permission("{resource_slug}:update")).unwrap_or(false)
    }}

    pub fn delete(user: Option<&User>) -> bool {{
        user.map(|u| u.has_permission("{resource_slug}:delete")).unwrap_or(false)
    }}
}}
"#
        ),
    )?;
    println!("Added policy {}", path.display());
    Ok(())
}

pub(crate) fn add_resource(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name, layer_mod) =
        resolve_layer_target(name, "resources", "src/http/resources", root)?;
    let mut type_name: String = to_pascal(&clean_name);
    if !type_name.ends_with("Resource") {
        type_name.push_str("Resource");
    }
    let model = type_name.trim_end_matches("Resource").to_string();
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"use syathir::prelude::*;
use syathir::resource::ResourceObject;

pub struct {type_name};

impl Resource for {type_name} {{
    type Model = (); // replace with {model}

    fn to_object(_model: &Self::Model) -> ResourceObject {{
        ResourceObject::new()
            .put("id", 0)
    }}
}}
"#
        ),
    )?;
    ensure_submod_export(layer_mod.as_deref(), &file_stem)?;
    println!("Added resource {}", path.display());
    Ok(())
}

pub(crate) fn add_factory(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/factories", root);
    let mut type_name: String = to_pascal(&clean_name);
    if !type_name.ends_with("Factory") {
        type_name.push_str("Factory");
    }
    let model_name = type_name.trim_end_matches("Factory").to_string();
    let file_stem = to_snake(&type_name);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }

    let schema_file = root.join("schema.syathir");
    let content = if schema_file.exists() {
        if let Ok(schema) = schema::check_schema(&schema_file) {
            if let Some(m) = schema
                .models
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(&model_name))
            {
                schema::codegen::factory::generate_factory_rs(m, &schema.enums)
            } else {
                schema_fallback_factory(&type_name)
            }
        } else {
            schema_fallback_factory(&type_name)
        }
    } else {
        schema_fallback_factory(&type_name)
    };

    fs::write(&path, content)?;
    println!("Added factory {}", path.display());
    Ok(())
}

pub(crate) fn schema_fallback_factory(type_name: &str) -> String {
    format!(
        r#"//! `{type_name}` generated by Syathir.

use std::collections::HashMap;
use serde_json::{{json, Value}};

#[derive(Debug, Clone)]
pub struct {type_name} {{
    pub attributes: HashMap<String, Value>,
}}

impl Default for {type_name} {{
    fn default() -> Self {{
        Self::new()
    }}
}}

impl {type_name} {{
    pub fn new() -> Self {{
        let mut attributes = HashMap::new();
        attributes.insert("id".to_string(), json!(1));
        Self {{ attributes }}
    }}

    pub fn set(mut self, key: &str, value: impl Into<Value>) -> Self {{
        self.attributes.insert(key.to_string(), value.into());
        self
    }}

    pub fn make(&self) -> Value {{
        Value::Object(self.attributes.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
    }}
}}
"#
    )
}

fn is_valid_rust_seeder_ident(s: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
        "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait",
        "true", "type", "unsafe", "use", "where", "while", "abstract", "become", "box", "do",
        "final", "macro", "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
    ];
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() && first != '_' {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    !KEYWORDS.contains(&s)
}

pub(crate) fn write_default_database_seeder(seeders_dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(seeders_dir)?;
    let path = seeders_dir.join("database_seeder.rs");
    if !path.exists() {
        fs::write(
            &path,
            r#"use async_trait::async_trait;
use syathir::prelude::*;

/// Root application database seeder (Laravel-style `DatabaseSeeder`).
///
/// Provision initial admin credentials securely via `syathir auth create-admin`,
/// and invoke domain sub-seeders here via `self.call_seeder::<YourSeeder>(db).await?`.
#[derive(Default)]
pub struct AppDatabaseSeeder;

#[async_trait]
impl Seeder for AppDatabaseSeeder {
    async fn run(&self, _db: &DatabaseConnection) -> Result<()> {
        // Example:
        // self.call_seeder::<super::role_seeder::RoleSeeder>(_db).await?;
        Ok(())
    }

    fn seeder_name(&self) -> &'static str {
        "AppDatabaseSeeder"
    }
}
"#,
        )?;
    }
    write_seeders_mod_rs(seeders_dir)?;
    Ok(path)
}

pub(crate) fn write_seeders_mod_rs(seeders_dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(seeders_dir)?;
    let mut modules = Vec::new();
    for entry in fs::read_dir(seeders_dir)?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem == "mod" || !is_valid_rust_seeder_ident(stem) {
            continue;
        }
        modules.push(stem.to_string());
    }
    modules.sort();

    let has_root = modules.iter().any(|m| m == "database_seeder");
    let mut out = String::from(
        "// Auto-maintained by Syathir CLI — registers all Rust seeders in `db/seeders/`.\n",
    );
    for m in &modules {
        out.push_str(&format!("pub mod {m};\n"));
    }
    out.push_str("\nuse syathir::prelude::*;\n\n");
    out.push_str("/// Returns the application's [`DatabaseSeeder`] registry.\n");
    out.push_str("pub fn seeder() -> DatabaseSeeder {\n");
    out.push_str("    let mut registry = DatabaseSeeder::new();\n");
    if has_root {
        out.push_str("    registry.call::<database_seeder::AppDatabaseSeeder>();\n");
    }
    out.push_str("    registry\n");
    out.push_str("}\n\n");
    out.push_str("/// Runs all registered application seeders against `db`.\n");
    out.push_str("pub async fn run(db: &DatabaseConnection) -> Result<()> {\n");
    out.push_str("    seeder().run(db).await\n");
    out.push_str("}\n");

    let mod_path = seeders_dir.join("mod.rs");
    fs::write(&mod_path, out)?;
    Ok(mod_path)
}

pub(crate) fn ensure_seeders_mounted_in_lib_rs(root: &Path) -> Result<()> {
    let lib_rs = root.join("src/lib.rs");
    if !lib_rs.is_file() {
        return Ok(());
    }
    let content = fs::read_to_string(&lib_rs)?;
    let already_mounted = content.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.starts_with("//") && trimmed.contains("pub mod seeders;")
    });
    if already_mounted {
        return Ok(());
    }

    let eol = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mount_lines = ["#[path = \"../db/seeders/mod.rs\"]", "pub mod seeders;"];
    let mut lines: Vec<&str> = content.lines().collect();

    if let Some(pos) = lines.iter().position(|l| l.trim() == "pub mod migrations;") {
        lines.insert(pos + 1, mount_lines[1]);
        lines.insert(pos + 1, mount_lines[0]);
    } else {
        // Insert after any leading inner attributes (`#![...]`), crate docs (`//!`), or blank lines.
        let mut insert_idx = 0;
        while insert_idx < lines.len() {
            let t = lines[insert_idx].trim();
            if t.is_empty() || t.starts_with("#![") || t.starts_with("//!") {
                insert_idx += 1;
            } else {
                break;
            }
        }
        lines.insert(insert_idx, mount_lines[1]);
        lines.insert(insert_idx, mount_lines[0]);
    }

    let mut updated = lines.join(eol);
    updated.push_str(eol);
    fs::write(&lib_rs, updated)?;
    Ok(())
}

pub(crate) fn add_seeder(name: &str, root: &Path) -> Result<()> {
    let slug = to_snake(name.trim());
    if slug.is_empty() || !is_valid_rust_seeder_ident(&slug) {
        bail!(
            "invalid seeder name `{name}`: must start with an ASCII letter and contain only letters, digits, or underscores"
        );
    }
    if matches!(slug.as_str(), "seeder" | "database" | "database_seeder") {
        bail!(
            "reserved seeder name `{name}`: use a domain-specific name (e.g. `ProductSeeder` or `RoleSeeder`)"
        );
    }

    let dir = root.join("db/seeders");
    write_default_database_seeder(&dir)?;

    let pascal = to_pascal(&slug);
    let struct_name = if pascal.ends_with("Seeder") {
        pascal
    } else {
        format!("{pascal}Seeder")
    };
    let file_stem = if slug.ends_with("_seeder") {
        slug
    } else {
        format!("{slug}_seeder")
    };
    let path = dir.join(format!("{file_stem}.rs"));
    if path.exists() {
        bail!("already exists: {}", path.display());
    }
    fs::write(
        &path,
        format!(
            r#"use async_trait::async_trait;
use syathir::prelude::*;

#[derive(Default)]
pub struct {struct_name};

#[async_trait]
impl Seeder for {struct_name} {{
    async fn run(&self, _db: &DatabaseConnection) -> Result<()> {{
        // Add idempotent seed inserts here (never hardcode plaintext passwords).
        Ok(())
    }}

    fn seeder_name(&self) -> &'static str {{
        "{struct_name}"
    }}
}}
"#
        ),
    )?;
    write_seeders_mod_rs(&dir)?;
    ensure_seeders_mounted_in_lib_rs(root)?;
    println!("Added Rust seeder {}", path.display());
    println!(
        "Register it in db/seeders/database_seeder.rs with:\n  self.call_seeder::<super::{file_stem}::{struct_name}>(db).await?;"
    );
    Ok(())
}
