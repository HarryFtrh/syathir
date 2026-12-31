use crate::*;

pub(crate) fn detect_migration_dialect(root: &Path, explicit: Option<&str>) -> &'static str {
    if let Some(d) = explicit {
        let lower = d.trim().to_ascii_lowercase();
        if lower == "postgres" || lower == "postgresql" || lower == "pg" {
            return "postgres";
        }
        if lower == "mysql" || lower == "mariadb" {
            return "mysql";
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
                if v.starts_with("mysql://") || v.starts_with("mariadb://") {
                    return "mysql";
                }
                if v.starts_with("sqlite://") || v.starts_with("sqlite:") {
                    return "sqlite";
                }
            }
        }
    }
    "postgres"
}

pub(crate) fn add_migration(name: &str, root: &Path) -> Result<()> {
    add_migration_with_opts(name, root, None, None, false)
}

pub(crate) fn add_migration_with_opts(
    name: &str,
    root: &Path,
    module: Option<&str>,
    dialect: Option<&str>,
    sql: bool,
) -> Result<()> {
    let stamp = chrono::Utc::now().format("%Y_%m_%d_%H%M%S").to_string();
    let slug = to_snake(name);
    let is_root_db_migrations = module.is_none();
    let dir = match module {
        Some(m) if !m.trim().is_empty() => root
            .join("src")
            .join("modules")
            .join(to_snake(m))
            .join("migrations"),
        _ => {
            let db_mig = root.join("db").join("migrations");
            let legacy_mig = root.join("database").join("migrations");
            if !db_mig.exists() && legacy_mig.exists() {
                legacy_mig
            } else {
                db_mig
            }
        }
    };
    fs::create_dir_all(&dir)?;

    let use_sql = sql || dialect.is_some();
    if !use_sql {
        let path = dir.join(format!("{stamp}_{slug}.rs"));
        let template =
            schema::codegen::blueprint::generate_empty_blueprint_migration(&slug, &stamp);
        fs::write(&path, template)?;
        let _ = schema::codegen::blueprint::write_migrations_mod_rs(&dir)?;
        if is_root_db_migrations && dir == root.join("db").join("migrations") {
            let _ = schema::codegen::blueprint::ensure_migrations_mounted_in_lib_rs(root)?;
        }
        println!("Added Blueprint migration {}", path.display());
        return Ok(());
    }

    let path = dir.join(format!("{stamp}_{slug}.sql"));
    let sql_dialect = detect_migration_dialect(root, dialect);

    let table_name = slug
        .strip_prefix("create_")
        .and_then(|s| {
            s.strip_suffix("_tables")
                .or_else(|| s.strip_suffix("_table"))
        })
        .unwrap_or(&slug);

    let is_create =
        slug.starts_with("create_") && (slug.ends_with("_table") || slug.ends_with("_tables"));

    let template = if is_create && sql_dialect == "postgres" {
        format!(
            r"-- migration: {slug}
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
"
        )
    } else if is_create && sql_dialect == "mysql" {
        format!(
            r"-- migration: {slug}
-- dialect: mysql
-- migrate:up
CREATE TABLE IF NOT EXISTS {table_name} (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    uuid CHAR(36) NOT NULL UNIQUE,
    created_at DATETIME(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6),
    updated_at DATETIME(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6)
);

-- migrate:down
DROP TABLE IF EXISTS {table_name};
"
        )
    } else if is_create {
        format!(
            r"-- migration: {slug}
-- dialect: sqlite
-- migrate:up
CREATE TABLE IF NOT EXISTS {table_name} (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at TEXT NOT NULL
);

-- migrate:down
DROP TABLE IF EXISTS {table_name};
"
        )
    } else {
        format!(
            r"-- migration: {slug}
-- dialect: {sql_dialect}
-- migrate:up
-- Write DDL statements here

-- migrate:down
-- Write rollback DDL statements here
"
        )
    };

    fs::write(&path, template)?;
    println!("Added migration {} ({})", path.display(), sql_dialect);
    Ok(())
}

pub(crate) fn build_migrator(root: &Path) -> syathir_orm::Migrator {
    syathir_orm::default_migrator(root)
}

pub(crate) fn redact_database_url(url: &str) -> String {
    syathir_orm::redact_database_url(url)
}

pub(crate) async fn migrate_cmd(path: PathBuf) -> Result<()> {
    use syathir_orm::{resolve_database_url, Db};
    let root = path.canonicalize().unwrap_or(path);
    let url = resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Database: {}", redact_database_url(&url));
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
    println!("Database: {}", redact_database_url(&url));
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
        let batch_str = s.batch.map_or_else(|| "-".to_string(), |b| b.to_string());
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

pub(crate) fn generate_cmd(
    schema_path: &Path,
    project_root: &Path,
    opts: &schema::GeneratorOptions,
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
        "Compiling schema: {} [dialect: {}]",
        schema_file.display(),
        opts.dialect
    );
    let files = schema::generate_from_schema(&schema_file, &root, opts)?;
    println!("Generated {} artifact(s):", files.len());
    for f in &files {
        let display = f.strip_prefix(&root).unwrap_or(f);
        println!("  + {}", display.display());
    }
    println!("\nDone! Your models, validation DTOs, resources, factories, and SQL migrations are in sync.");
    if opts.modular {
        if let Ok(ir) = schema::check_schema(&schema_file) {
            for model in &ir.models {
                let slug = to_snake(&model.name);
                let type_name = format!("{}Module", model.name);
                if wire_module_into_main(&root, &slug, &type_name)? {
                    println!(
                        "  ✓ Wired module into src/main.rs (.modules(&[&modules::{slug}::{type_name}]))"
                    );
                }
            }
        }
        println!("  ✓ Modular monolith mode: generated bounded contexts in src/modules/<domain>/");
    }
    if opts.inertia {
        println!(
            "  ✓ Generated Inertia frontend pages in web/pages/ and TypeScript types in web/types/"
        );
    } else if opts.api_only {
        println!("  ✓ Headless API mode: generated backend models, migrations, DTOs, resources, and controllers.");
    }
    if opts.flutter || schema::is_flutter_project(&root) {
        println!(
            "  ✓ Generated Flutter / Dart models, services, and screens in lib/ or mobile/lib/"
        );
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

fn resolve_in_root(root: &Path, p: &Path) -> PathBuf {
    if p.exists() || !p.is_relative() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

pub(crate) async fn schema_drift_cmd(
    schema_path: PathBuf,
    project_root: PathBuf,
    database_url: Option<String>,
) -> Result<()> {
    use syathir_orm::{resolve_database_url, Db};
    let root = project_root.canonicalize().unwrap_or(project_root);
    let schema = schema::check_schema(&resolve_in_root(&root, &schema_path))?;
    let url = match database_url {
        Some(u) => u,
        None => resolve_database_url(&root).map_err(|e| anyhow::anyhow!("{e}"))?,
    };
    if !url.starts_with("postgres") {
        bail!("schema drift needs a PostgreSQL DATABASE_URL");
    }
    println!("Database: {}", redact_database_url(&url));
    let db = Db::connect(&url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let live = schema::drift::introspect_postgres_columns(&db).await?;
    let report = schema::drift::detect_schema_drift(&schema, &live);
    if report.is_clean() {
        println!(
            "✓ No drift: {} model(s) match the live database",
            schema.models.len()
        );
        if !report.extra_tables.is_empty() {
            println!("{}", report.render());
        }
        return Ok(());
    }
    println!("{}", report.render());
    bail!("schema drift detected; run `syathir schema diff` to generate a migration")
}

pub(crate) fn schema_ts_cmd(
    input: &Path,
    output: &Path,
    title: &str,
    version: &str,
    project_root: &Path,
) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let raw_input = input.to_string_lossy();
    let spec: serde_json::Value = if raw_input.starts_with("http://")
        || raw_input.starts_with("https://")
    {
        let url = raw_input.to_string();
        let rt = tokio::runtime::Runtime::new()?;
        rt.block_on(async move {
                const MAX_OPENAPI_BYTES: usize = 10 * 1024 * 1024;
                let client = reqwest::Client::builder()
                    .connect_timeout(std::time::Duration::from_secs(15))
                    .timeout(std::time::Duration::from_secs(15))
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .context("building HTTP client for OpenAPI fetch")?;
                let mut resp = client
                    .get(&url)
                    .send()
                    .await
                    .with_context(|| format!("fetching OpenAPI spec from {url}"))?;
                if !resp.status().is_success() {
                    bail!("OpenAPI endpoint {url} returned HTTP {}", resp.status());
                }
                if let Some(len) = resp.content_length() {
                    if len > MAX_OPENAPI_BYTES as u64 {
                        bail!(
                            "OpenAPI response from {url} exceeds maximum allowed size ({MAX_OPENAPI_BYTES} bytes)"
                        );
                    }
                }
                let mut body = Vec::new();
                while let Some(chunk) = resp
                    .chunk()
                    .await
                    .with_context(|| format!("reading OpenAPI response from {url}"))?
                {
                    if body.len().saturating_add(chunk.len()) > MAX_OPENAPI_BYTES {
                        bail!(
                            "OpenAPI response from {url} exceeds maximum allowed size ({MAX_OPENAPI_BYTES} bytes)"
                        );
                    }
                    body.extend_from_slice(&chunk);
                }
                serde_json::from_slice::<serde_json::Value>(&body)
                    .with_context(|| format!("parsing OpenAPI JSON from {url}"))
            })?
    } else {
        let input_file = resolve_in_root(&root, input);
        if input_file.extension().and_then(|e| e.to_str()) == Some("json") {
            let text = fs::read_to_string(&input_file)
                .with_context(|| format!("reading {}", input_file.display()))?;
            serde_json::from_str(&text)?
        } else {
            schema::export_openapi_spec(&input_file, title, version)?
        }
    };
    let ts = schema::codegen::openapi_ts::generate_ts_from_openapi(&spec);
    let target = if output.is_relative() {
        root.join(output)
    } else {
        output.to_path_buf()
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&target, ts)?;
    let display = target.strip_prefix(&root).unwrap_or(&target);
    println!(
        "✓ Generated TypeScript types & client at {}",
        display.display()
    );
    Ok(())
}

pub(crate) fn schema_admin_cmd(schema_path: &Path, project_root: &Path) -> Result<()> {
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
    let ir = schema::check_schema(&schema_file)?;
    let files = schema::codegen::admin::generate_admin_panel(&ir, &root)?;
    println!("✓ Generated unified Admin Panel ({} files):", files.len());
    for f in &files {
        let display = f.strip_prefix(&root).unwrap_or(f);
        println!("  + {}", display.display());
    }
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

#[cfg(test)]
mod tests {
    use super::{add_migration, redact_database_url};

    #[test]
    fn test_add_migration_dir_resolution() {
        let dir1 = tempfile::tempdir().unwrap();
        add_migration("create_orders_table", dir1.path()).unwrap();
        assert!(dir1.path().join("db/migrations").is_dir());
        assert!(!dir1.path().join("database/migrations").exists());

        let dir2 = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir2.path().join("database/migrations")).unwrap();
        add_migration("create_legacy_table", dir2.path()).unwrap();
        let legacy_entries: Vec<_> = std::fs::read_dir(dir2.path().join("database/migrations"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(legacy_entries.len(), 2);
        assert!(dir2.path().join("database/migrations/mod.rs").is_file());
        assert!(!dir2.path().join("db/migrations").exists());
    }

    #[test]
    fn test_redact_database_url() {
        assert_eq!(
            redact_database_url("postgres://admin:s3cr3t@localhost:5432/mydb"),
            "postgres://***@localhost:5432/mydb"
        );
        assert_eq!(
            redact_database_url("postgres://admin:p@ss@localhost:5432/mydb"),
            "postgres://***@localhost:5432/mydb"
        );
        assert_eq!(
            redact_database_url("postgres://localhost:5432/mydb?user=a@b.com"),
            "postgres://localhost:5432/mydb?user=a@b.com"
        );
        assert_eq!(
            redact_database_url("sqlite://./app.db"),
            "sqlite://./app.db"
        );
    }
}
