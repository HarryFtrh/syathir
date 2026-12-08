use crate::*;

pub(crate) fn add(kind: AddKind, name: &str, root: &Path) -> Result<()> {
    match kind {
        AddKind::Controller => add_controller(name, root)?,
        AddKind::Model => add_model(name, root)?,
        AddKind::Migration => add_migration(name, root)?,
        AddKind::Job => add_job(name, root)?,
        AddKind::Event => add_event(name, root)?,
        AddKind::Listener => add_listener(name, root)?,
        AddKind::Mail => add_mail(name, root)?,
        AddKind::Notification => add_notification(name, root)?,
        AddKind::Middleware => add_middleware(name, root)?,
        AddKind::Request => add_request(name, root)?,
        AddKind::Policy => add_policy(name, root)?,
        AddKind::Resource => add_resource(name, root)?,
        AddKind::Factory => add_factory(name, root)?,
        AddKind::Seeder => add_seeder(name, root)?,
        AddKind::Module => add_module(name, root)?,
        AddKind::Command => add_command(name, root)?,
        AddKind::Contract => add_contract(name, root)?,
        AddKind::Channel => add_channel(name, root)?,
    }
    Ok(())
}

pub(crate) fn resolve_target_dir(name: &str, default_subpath: &str, root: &Path) -> (PathBuf, String) {
    if let Some((module, item_name)) = name.split_once(['/', ':', '\\']) {
        let mod_slug = to_snake(module.trim());
        let item_slug = item_name.trim();
        (root.join("src/modules").join(mod_slug), item_slug.to_string())
    } else {
        (root.join(default_subpath), name.to_string())
    }
}

pub(crate) fn add_controller(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/http/controllers", root);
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
    println!("Added controller {}", path.display());
    Ok(())
}

pub(crate) fn add_model(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/models", root);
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
    println!("Added model {}", path.display());
    Ok(())
}

pub(crate) fn detect_migration_dialect(root: &Path, explicit: Option<&str>) -> &'static str {
    if let Some(d) = explicit {
        let lower = d.trim().to_ascii_lowercase();
        if lower == "postgres" || lower == "postgresql" || lower == "pg" {
            return "postgres";
        }
        return "sqlite";
    }
    if let Ok(env_text) = fs::read_to_string(root.join(".env")) {
        for line in env_text.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("DATABASE_URL=") {
                let v = val.trim().trim_matches('"').trim_matches('\'');
                if v.starts_with("postgres://") || v.starts_with("postgresql://") {
                    return "postgres";
                }
            }
        }
    }
    "sqlite"
}

pub(crate) fn add_migration(name: &str, root: &Path) -> Result<()> {
    add_migration_with_opts(name, root, None, None)
}

pub(crate) fn add_migration_with_opts(
    name: &str,
    root: &Path,
    module: Option<&str>,
    dialect: Option<&str>,
) -> Result<()> {
    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");
    let slug = to_snake(name);
    let dir = match module {
        Some(m) if !m.trim().is_empty() => root
            .join("src")
            .join("modules")
            .join(to_snake(m))
            .join("migrations"),
        _ => root.join("database").join("migrations"),
    };
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{stamp}_{slug}.sql"));
    let sql_dialect = detect_migration_dialect(root, dialect);

    let table_name = slug
        .strip_prefix("create_")
        .and_then(|s| s.strip_suffix("_tables").or_else(|| s.strip_suffix("_table")))
        .unwrap_or(&slug);

    let is_create = slug.starts_with("create_")
        && (slug.ends_with("_table") || slug.ends_with("_tables"));

    let template = if is_create && sql_dialect == "postgres" {
        format!(
            r#"-- migration: {slug}
-- dialect: postgres
-- migrate:up
CREATE TABLE IF NOT EXISTS {table_name} (
    id BIGSERIAL PRIMARY KEY,
    uuid UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- migrate:down
DROP TABLE IF EXISTS {table_name};
"#
        )
    } else if is_create {
        format!(
            r#"-- migration: {slug}
-- dialect: sqlite
-- migrate:up
CREATE TABLE IF NOT EXISTS {table_name} (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at TEXT NOT NULL
);

-- migrate:down
DROP TABLE IF EXISTS {table_name};
"#
        )
    } else {
        format!(
            r#"-- migration: {slug}
-- dialect: {sql_dialect}
-- migrate:up
-- Write DDL statements here

-- migrate:down
-- Write rollback DDL statements here
"#
        )
    };

    fs::write(&path, template)?;
    println!("Added migration {} ({})", path.display(), sql_dialect);
    Ok(())
}

pub(crate) fn build_migrator(root: &Path) -> syathir_orm::Migrator {
    syathir_orm::default_migrator(root)
}

pub(crate) async fn migrate_cmd(path: PathBuf) -> Result<()> {
    use syathir_orm::{resolve_database_url, Db};
    let root = path.canonicalize().unwrap_or(path);
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Database: {url}");
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let migrator = build_migrator(&root);
    let ran = migrator.up(&db).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    if ran.is_empty() {
        println!("Nothing to migrate.");
    } else {
        for name in &ran {
            println!("Migrated: {name}");
        }
        println!("Done. {} migration(s).", ran.len());
    }
    Ok(())
}

pub(crate) async fn rollback_cmd(path: PathBuf, steps: u32) -> Result<()> {
    use syathir_orm::{resolve_database_url, Db};
    let root = path.canonicalize().unwrap_or(path);
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Database: {url}");
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let migrator = build_migrator(&root);
    let rolled = migrator
        .down(&db, steps)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if rolled.is_empty() {
        println!("Nothing to roll back.");
    } else {
        for name in &rolled {
            println!("Rolled back: {name}");
        }
        println!("Done. {} migration(s).", rolled.len());
    }
    Ok(())
}

pub(crate) async fn migration_status_cmd(path: PathBuf) -> Result<()> {
    use syathir_orm::{resolve_database_url, Db};
    let root = path.canonicalize().unwrap_or(path);
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let migrator = build_migrator(&root);
    let statuses = migrator
        .status(&db)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if statuses.is_empty() {
        println!("No migrations found.");
        return Ok(());
    }

    println!("{:<45} {:<10} {:<8}", "Migration", "Status", "Batch");
    println!("{:-<45} {:-<10} {:-<8}", "", "", "");
    for s in &statuses {
        let status_str = if s.applied { "APPLIED" } else { "PENDING" };
        let batch_str = s
            .batch
            .map(|b| b.to_string())
            .unwrap_or_else(|| "-".to_string());
        println!("{:<45} {:<10} {:<8}", s.name, status_str, batch_str);
    }
    Ok(())
}

pub(crate) fn schema_check_cmd(schema_path: &Path, project_root: &Path) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let schema_file = if schema_path.exists() {
        schema_path.to_path_buf()
    } else if schema_path.is_relative() {
        root.join(schema_path)
    } else {
        schema_path.to_path_buf()
    };

    println!("Checking schema: {}", schema_file.display());
    let schema = schema::check_schema(&schema_file)?;
    println!("✓ Syntax OK");
    println!("✓ Semantic validation passed");
    println!("Found {} valid model(s):", schema.models.len());
    for m in &schema.models {
        println!("  - Model `{}` ({} fields)", m.name, m.fields.len());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn generate_cmd(
    schema_path: &Path,
    project_root: &Path,
    dialect: &str,
    inertia: bool,
    api_only: bool,
    modular: bool,
    flutter: bool,
    stubs: Option<PathBuf>,
) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let schema_file = if schema_path.exists() {
        schema_path.to_path_buf()
    } else if schema_path.is_relative() {
        root.join(schema_path)
    } else {
        schema_path.to_path_buf()
    };

    println!(
        "Compiling schema: {} [dialect: {dialect}]",
        schema_file.display()
    );
    let opts = schema::GeneratorOptions {
        dialect: dialect.to_string(),
        inertia: inertia && !api_only,
        factories: true,
        api_only,
        modular,
        flutter,
        stubs_dir: stubs,
    };
    let files = schema::generate_from_schema(&schema_file, &root, &opts)?;
    println!("Generated {} artifact(s):", files.len());
    for f in &files {
        let display = f.strip_prefix(&root).unwrap_or(f);
        println!("  + {}", display.display());
    }
    println!("\nDone! Your models, validation DTOs, resources, factories, and SQL migrations are in sync.");
    if modular {
        if let Ok(ir) = schema::check_schema(&schema_file) {
            for model in &ir.models {
                let slug = to_snake(&model.name);
                let type_name = format!("{}Module", model.name);
                if wire_module_into_main(&root, &slug, &type_name)? {
                    println!("  ✓ Wired module into src/main.rs (.module(&modules::{slug}::{type_name}))");
                }
            }
        }
        println!(
            "  ✓ Modular monolith mode: generated bounded contexts in src/modules/<domain>/"
        );
    }
    if opts.inertia {
        println!("  ✓ Generated Inertia frontend pages in resources/js/Pages/ and TypeScript types in resources/js/types/");
    } else if api_only {
        println!("  ✓ Headless API mode: generated backend models, migrations, DTOs, resources, and controllers.");
    }
    if opts.flutter || schema::is_flutter_project(&root) {
        println!("  ✓ Generated Flutter / Dart models, services, and screens in lib/ or mobile/lib/");
    }
    Ok(())
}

pub(crate) fn stub_publish_cmd(project_root: &Path, force: bool) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let target_stubs_dir = root.join("stubs");
    let mgr = schema::stubs::StubManager::new(&root, None);
    let published = mgr.publish_to(&target_stubs_dir, force)?;
    if published.is_empty() {
        println!(
            "No stubs were published (stubs already exist in {}). Use --force to overwrite.",
            target_stubs_dir.display()
        );
    } else {
        println!(
            "Published {} stub template(s) to {}:",
            published.len(),
            target_stubs_dir.display()
        );
        for p in &published {
            let rel = p.strip_prefix(&root).unwrap_or(p);
            println!("  + {}", rel.display());
        }
        println!("\nYou can now customize these templates for your UI library (Tailwind, Shadcn-Vue, PrimeVue, etc.)!");
    }
    Ok(())
}

pub(crate) fn openapi_export_cmd(
    schema_path: &Path,
    output_path: &Path,
    title: &str,
    version: &str,
    project_root: &Path,
) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let schema_file = if schema_path.exists() {
        schema_path.to_path_buf()
    } else if schema_path.is_relative() {
        root.join(schema_path)
    } else {
        schema_path.to_path_buf()
    };

    let target_out = if output_path.is_relative() {
        root.join(output_path)
    } else {
        output_path.to_path_buf()
    };

    println!(
        "Exporting OpenAPI 3.1 specification for {}",
        schema_file.display()
    );
    let spec = schema::export_openapi_spec(&schema_file, title, version)?;
    let json_pretty = serde_json::to_string_pretty(&spec)?;
    fs::write(&target_out, json_pretty)?;

    let display = target_out.strip_prefix(&root).unwrap_or(&target_out);
    println!(
        "✓ Successfully exported OpenAPI 3.1 specification to {}",
        display.display()
    );
    Ok(())
}

pub(crate) fn migrate_diff_cmd(
    name: Option<&str>,
    schema_path: &Path,
    project_root: &Path,
    dialect: &str,
) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let schema_file = if schema_path.exists() {
        schema_path.to_path_buf()
    } else if schema_path.is_relative() {
        root.join(schema_path)
    } else {
        schema_path.to_path_buf()
    };

    println!(
        "Diffing schema: {} against .syathir.lock [dialect: {dialect}]",
        schema_file.display()
    );
    let (mig_path, diff) = schema::generate_migration_diff(&schema_file, &root, name, dialect)?;

    println!("✓ Computed schema delta:");
    if !diff.created_models.is_empty() {
        println!("  + Created {} model(s):", diff.created_models.len());
        for m in &diff.created_models {
            println!("    - `{}`", m.name);
        }
    }
    if !diff.dropped_models.is_empty() {
        println!("  - Dropped {} model(s):", diff.dropped_models.len());
        for m in &diff.dropped_models {
            println!("    - `{}`", m.name);
        }
    }
    if !diff.altered_models.is_empty() {
        println!("  ~ Altered {} model(s):", diff.altered_models.len());
        for m in &diff.altered_models {
            println!(
                "    - `{}` (added {} cols, dropped {} cols, altered {} cols, added {} idx, dropped {} idx)",
                m.model_name,
                m.added_fields.len(),
                m.dropped_fields.len(),
                m.altered_fields.len(),
                m.added_indexes.len(),
                m.dropped_indexes.len()
            );
        }
    }

    let display = mig_path.strip_prefix(&root).unwrap_or(&mig_path);
    println!("\nGenerated migration: {}", display.display());
    println!("Updated lockfile: .syathir.lock");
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

use clap::Args;
use syathir_core::Result;

#[derive(Args, Debug, Clone)]
pub struct {type_name} {{
    #[arg(short, long)]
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
            r#"//! {type_name} contract for decoupled bounded contexts

use async_trait::async_trait;
use serde::{{Deserialize, Serialize}};
use syathir::contracts::ServiceContract;
use syathir_core::Result;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct {type_name}Dto {{
    pub id: String,
    pub payload: serde_json::Value,
}}

#[async_trait]
pub trait {type_name}: ServiceContract {{
    async fn execute(&self, dto: {type_name}Dto) -> Result<serde_json::Value>;
}}
"#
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
use syathir_core::Result;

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
            r#"use syathir::http::extract::Request;
use syathir::http::middleware::Next;
use syathir::http::response::Response;

pub async fn {file_stem}(req: Request, next: Next) -> Response {{
    next.run(req).await
}}
"#
        ),
    )?;
    println!("Added middleware {}", path.display());
    Ok(())
}

pub(crate) fn add_request(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/http/requests", root);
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
            r#"use async_trait::async_trait;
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
"#
        ),
    )?;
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

use syathir::auth::User;

pub struct {type_name};

impl {type_name} {{
    pub fn view_any(user: Option<&User>) -> bool {{
        user.is_some()
    }}

    pub fn create(user: Option<&User>) -> bool {{
        user.is_some()
    }}

    pub fn update(user: Option<&User>) -> bool {{
        user.map(|u| u.has_permission("{resource}:update")).unwrap_or(false)
    }}

    pub fn delete(user: Option<&User>) -> bool {{
        user.map(|u| u.has_permission("{resource}:delete")).unwrap_or(false)
    }}
}}
"#
        ),
    )?;
    println!("Added policy {}", path.display());
    Ok(())
}

pub(crate) fn add_resource(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "src/http/resources", root);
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

pub(crate) fn add_seeder(name: &str, root: &Path) -> Result<()> {
    let (dir, clean_name) = resolve_target_dir(name, "database/seeders", root);
    let mut type_name: String = to_pascal(&clean_name);
    if !type_name.ends_with("Seeder") {
        type_name.push_str("Seeder");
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
            r#"use async_trait::async_trait;
use syathir::orm::DatabaseConnection;
use syathir::prelude::*;
use syathir::seeder::Seeder;

#[derive(Default)]
pub struct {type_name};

#[async_trait]
impl Seeder for {type_name} {{
    fn seeder_name(&self) -> &'static str {{
        "{type_name}"
    }}

    async fn run(&self, _db: &DatabaseConnection) -> Result<()> {{
        Ok(())
    }}
}}
"#
        ),
    )?;
    println!("Added seeder {}", path.display());
    Ok(())
}

fn detect_inertia_frontend(root: &Path) -> Option<&'static str> {
    let pkg = fs::read_to_string(root.join("package.json")).ok()?;
    if pkg.contains("@inertiajs/vue3") {
        Some("vue")
    } else if pkg.contains("@inertiajs/svelte") {
        Some("svelte")
    } else if pkg.contains("@inertiajs/react") {
        Some("react")
    } else {
        None
    }
}

pub(crate) fn add_module(name: &str, root: &Path) -> Result<()> {
    let slug = to_snake(name);
    let pascal = to_pascal(&slug);
    let type_name = format!("{pascal}Module");
    let mod_dir = root.join("src/modules").join(&slug);
    if mod_dir.exists() {
        bail!("already exists: {}", mod_dir.display());
    }
    fs::create_dir_all(&mod_dir)?;

    fs::write(
        mod_dir.join("mod.rs"),
        format!(
            r#"pub mod api;
mod handlers;
mod model;

use syathir::prelude::*;

define_module!(
    {type_name},
    "{slug}",
    "/{slug}",
    Router::new().route("/", get(handlers::index))
);
"#
        ),
    )?;

    fs::write(
        mod_dir.join("api.rs"),
        format!(
            r#"use super::model::{pascal}Summary;
use syathir::core::Result;

pub async fn status() -> Result<{pascal}Summary> {{
    Ok({pascal}Summary {{
        module: "{slug}".to_string(),
        status: "ok".to_string(),
    }})
}}
"#
        ),
    )?;

    fs::write(
        mod_dir.join("model.rs"),
        format!(
            r#"use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct {pascal}Summary {{
    pub module: String,
    pub status: String,
}}
"#
        ),
    )?;

    fs::write(
        mod_dir.join("handlers.rs"),
        format!(
            r#"use syathir::prelude::*;

use super::model::{pascal}Summary;

pub(super) async fn index() -> ApiResult<{pascal}Summary> {{
    ok({pascal}Summary {{
        module: "{slug}".to_string(),
        status: "ok".to_string(),
    }})
}}
"#
        ),
    )?;

    if let Some(frontend) = detect_inertia_frontend(root) {
        let pages_dir = mod_dir.join("pages");
        fs::create_dir_all(&pages_dir)?;
        match frontend {
            "vue" => {
                fs::write(
                    pages_dir.join("Index.vue"),
                    format!(
                        r#"<script setup>
import {{ Head }} from '@inertiajs/vue3';

defineProps({{
  module: {{ type: String, default: '{slug}' }},
}});
</script>

<template>
  <Head title="{pascal}" />
  <main class="p-6">
    <h1 class="text-2xl font-semibold">{pascal}</h1>
  </main>
</template>
"#
                    ),
                )?;
            }
            "svelte" => {
                fs::write(
                    pages_dir.join("Index.svelte"),
                    format!(
                        r#"<script>
  let {{ module = '{slug}' }} = $props();
</script>

<main class="p-6">
  <h1 class="text-2xl font-semibold">{pascal} ({{module}})</h1>
</main>
"#
                    ),
                )?;
            }
            "react" => {
                fs::write(
                    pages_dir.join("Index.tsx"),
                    format!(
                        r#"import React from 'react';
import {{ Head }} from '@inertiajs/react';

export default function Index() {{
  return (
    <>
      <Head title="{pascal}" />
      <main className="p-6">
        <h1 className="text-2xl font-semibold">{pascal}</h1>
      </main>
    </>
  );
}}
"#
                    ),
                )?;
            }
            _ => {}
        }
    }

    let modules_mod = root.join("src/modules/mod.rs");
    if !modules_mod.exists() {
        fs::create_dir_all(root.join("src/modules"))?;
        fs::write(
            &modules_mod,
            "// Bounded contexts — cross-module imports only via `::api`.\n",
        )?;
    }
    let mut mods = fs::read_to_string(&modules_mod)?;
    let decl = format!("pub mod {slug};");
    if !mods.contains(&decl) {
        if !mods.ends_with('\n') {
            mods.push('\n');
        }
        mods.push_str(&format!("{decl}\n"));
        fs::write(&modules_mod, mods)?;
    }

    let wired = wire_module_into_main(root, &slug, &type_name)?;
    println!("Added module {}", mod_dir.display());
    if wired {
        println!("  Wired into src/main.rs (.module(&{type_name}))");
    } else {
        println!("  Mount manually: .module(&modules::{slug}::{type_name})");
    }
    println!("  Import: use crate::modules::{slug}::api;");
    println!("  Split:  syathir split module {slug}");
    Ok(())
}

pub(crate) fn wire_module_into_main(root: &Path, slug: &str, type_name: &str) -> Result<bool> {
    let main_path = root.join("src/main.rs");
    if !main_path.exists() {
        return Ok(false);
    }
    let mut src = fs::read_to_string(&main_path)?;
    let mount = format!(".module(&modules::{slug}::{type_name})");

    if src.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.starts_with("//") && trimmed.contains(&mount)
    }) {
        return Ok(true);
    }

    let scaffold_let_comment = format!("// let app = app.module(&modules::{slug}::{type_name});");
    let generic_let_comment = "// let app = app.module(&modules::orders::OrdersModule);";
    let live_let = format!("let app = app.module(&modules::{slug}::{type_name});");
    if src.contains(&scaffold_let_comment) {
        src = src.replace(&scaffold_let_comment, &live_let);
        fs::write(&main_path, src)?;
        return Ok(true);
    }
    if src.contains(generic_let_comment) {
        src = src.replace(generic_let_comment, &live_let);
        fs::write(&main_path, src)?;
        return Ok(true);
    }

    let commented = format!("// .module(&modules::{slug}::{type_name})");
    let generic_comment = "// .module(&modules::orders::OrdersModule)";
    let live = format!(".module(&modules::{slug}::{type_name})");
    if src.contains(&commented) {
        src = src.replace(&commented, &live);
        fs::write(&main_path, src)?;
        return Ok(true);
    }
    if src.contains(generic_comment) {
        src = src.replace(generic_comment, &live);
        fs::write(&main_path, src)?;
        return Ok(true);
    }

    if let Some(pos) = src
        .find("    app.run_cli()")
        .or_else(|| src.find("    app.serve()"))
    {
        let insert = format!("    let app = app.module(&modules::{slug}::{type_name});\n");
        src.insert_str(pos, &insert);
        fs::write(&main_path, src)?;
        return Ok(true);
    }

    let insert = format!("        .module(&modules::{slug}::{type_name})\n");
    if let Some(pos) = src.find(".with_auth(") {
        src.insert_str(pos, &insert);
        fs::write(&main_path, src)?;
        return Ok(true);
    }
    if let Some(pos) = src.find(".run_cli()").or_else(|| src.find(".serve()")) {
        src.insert_str(pos, &insert);
        fs::write(&main_path, src)?;
        return Ok(true);
    }

    Ok(false)
}

pub(crate) fn split_module(name: &str, root: &Path) -> Result<()> {
    let slug = to_snake(name);
    let type_name = format!("{}Module", to_pascal(&slug));
    let mod_src = root.join("src/modules").join(&slug);
    if !mod_src.exists() {
        bail!(
            "module not found: {} — run `syathir add module {slug}` first",
            mod_src.display()
        );
    }

    let svc = root.join("services").join(&slug);
    if svc.exists() {
        bail!("already exists: {}", svc.display());
    }
    fs::create_dir_all(svc.join("src"))?;

    let syathir_dep_line = fs::read_to_string(root.join("Cargo.toml"))
        .ok()
        .and_then(|toml| {
            toml.lines()
                .map(str::trim)
                .find(|l| l.starts_with("syathir =") || l.starts_with("syathir="))
                .map(str::to_string)
        })
        .unwrap_or_else(|| r#"syathir = "0.1""#.to_string());

    let crate_name = format!("{slug}_service");
    fs::write(
        svc.join("Cargo.toml"),
        format!(
            r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2021"
publish = false

# Standalone binary for the `{slug}` module.
[dependencies]
{syathir_dep_line}
async-trait = "0.1"
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"
tokio = {{ version = "1", features = ["full"] }}
"#
        ),
    )?;

    fs::write(
        svc.join("src/main.rs"),
        format!(
            r#"//! `{slug}` as a standalone service (extracted from the modular monolith).

use syathir::prelude::*;

#[tokio::main]
pub(crate) async fn main() -> Result<()> {{
    std::env::set_var("APP_NAME", "{slug}-service");

    App::new()
        .route("/health", get(|| async {{ Json(serde_json::json!({{ "service": "{slug}", "ok": true }})) }}))
        .serve()
        .await
}}
"#
        ),
    )?;

    fs::write(
        svc.join("SPLIT.md"),
        format!(
            r#"# Split: `{slug}`

Extracted from the Syathir modular monolith.

## Cut-over

1. Copy `src/modules/{slug}/` into this service (or publish a shared crate).
2. Uncomment `.module(&{type_name})` in `src/main.rs`.
3. In the monolith, keep `modules::{slug}::api` but implement it as an HTTP/gRPC
   client with the **same** function signatures (facade) so callers barely change.
4. Run on its own port (`APP_PORT=8100`).
5. Add auth / mTLS between monolith and this service when you go beyond localhost.

Other modules stay in the monolith — only `{slug}` moves.
"#
        ),
    )?;

    println!("Scaffolded service {}", svc.display());
    println!("  Read {}", svc.join("SPLIT.md").display());
    println!("  Remaining modules stay in the monolith.");
    Ok(())
}

