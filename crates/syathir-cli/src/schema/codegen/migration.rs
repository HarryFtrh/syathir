//! Incremental migration generator from `SchemaDiff`.

use super::super::diff::SchemaDiff;
use super::sql::{generate_column_def, to_snake_plural, SqlDialect};

/// Generate full SQL migration file containing `-- migrate:up` and `-- migrate:down` blocks.
pub fn generate_diff_migration_sql(
    diff: &SchemaDiff,
    migration_name: &str,
    dialect: &dyn SqlDialect,
) -> String {
    let mut up_lines = Vec::new();
    let mut down_lines = Vec::new();

    // 1. Created models
    for model in &diff.created_models {
        let table_name = to_snake_plural(&model.name);

        let mut col_defs = Vec::new();
        for field in &model.fields {
            col_defs.push(format!("    {}", generate_column_def(field, dialect)));
        }

        for field in &model.fields {
            if let Some(fk) = &field.foreign_key {
                let target_table = to_snake_plural(&fk.target_model_name);
                let on_del = fk
                    .on_delete
                    .as_deref()
                    .map(|a| format!(" ON DELETE {}", a.to_ascii_uppercase()))
                    .unwrap_or_default();
                col_defs.push(format!(
                    "    FOREIGN KEY ({}) REFERENCES {}({}){on_del}",
                    field.name, target_table, fk.target_field_name
                ));
            }
        }

        up_lines.push(format!(
            "CREATE TABLE {table_name} (\n{}\n);",
            col_defs.join(",\n")
        ));
        down_lines.push(format!("DROP TABLE IF EXISTS {table_name};"));

        // Indexes for newly created model
        for field in &model.fields {
            if (field.is_unique || field.is_indexed) && !field.is_primary {
                let idx_name = format!("idx_{table_name}_{}", field.name);
                let unique = if field.is_unique { "UNIQUE " } else { "" };
                up_lines.push(format!(
                    "CREATE {unique}INDEX {idx_name} ON {table_name} ({});",
                    field.name
                ));
                down_lines.insert(0, format!("DROP INDEX IF EXISTS {idx_name};"));
            }
        }
    }

    // 2. Dropped models
    for model_name in &diff.dropped_models {
        let table_name = to_snake_plural(model_name);
        up_lines.push(format!("DROP TABLE IF EXISTS {table_name};"));
        down_lines.push(format!(
            "-- Rollback note: recreate dropped table `{table_name}` if needed"
        ));
    }

    // 3. Altered models
    for model_diff in &diff.altered_models {
        let table_name = to_snake_plural(&model_diff.model_name);

        // Added columns
        for field in &model_diff.added_fields {
            let col_def = generate_column_def(field, dialect);
            up_lines.push(format!("ALTER TABLE {table_name} ADD COLUMN {col_def};"));
            down_lines.push(format!("ALTER TABLE {table_name} DROP COLUMN {};", field.name));

            if (field.is_unique || field.is_indexed) && !field.is_primary {
                let idx_name = format!("idx_{table_name}_{}", field.name);
                let unique = if field.is_unique { "UNIQUE " } else { "" };
                up_lines.push(format!(
                    "CREATE {unique}INDEX {idx_name} ON {table_name} ({});",
                    field.name
                ));
                down_lines.insert(0, format!("DROP INDEX IF EXISTS {idx_name};"));
            }
        }

        // Dropped columns
        for col_name in &model_diff.dropped_fields {
            up_lines.push(format!("ALTER TABLE {table_name} DROP COLUMN {col_name};"));
            down_lines.push(format!(
                "-- Rollback note: re-add column `{col_name}` to `{table_name}`"
            ));
        }

        // Added indexes
        for idx in &model_diff.added_indexes {
            let idx_name = format!("idx_{table_name}_{}", idx.column_name);
            let unique = if idx.is_unique { "UNIQUE " } else { "" };
            up_lines.push(format!(
                "CREATE {unique}INDEX {idx_name} ON {table_name} ({});",
                idx.column_name
            ));
            down_lines.insert(0, format!("DROP INDEX IF EXISTS {idx_name};"));
        }
    }

    let up_str = if up_lines.is_empty() {
        "-- no schema changes".to_string()
    } else {
        up_lines.join("\n\n")
    };

    let down_str = if down_lines.is_empty() {
        "-- no schema changes".to_string()
    } else {
        down_lines.join("\n\n")
    };

    format!(
        "-- migration: {migration_name}\n-- dialect: {}\n-- migrate:up\n{up_str}\n\n-- migrate:down\n{down_str}\n",
        dialect.name()
    )
}
