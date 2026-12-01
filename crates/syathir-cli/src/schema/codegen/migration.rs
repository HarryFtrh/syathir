//! Incremental migration generator from `SchemaDiff`.

use super::super::diff::SchemaDiff;
use super::sql::{
    build_rls_policy_expr, format_default_clause, generate_column_def,
    generate_column_def_with_composite, to_snake_plural, SqlDialect,
};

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
        let is_composite = model.primary_keys.len() > 1;

        let mut col_defs = Vec::new();
        for field in &model.fields {
            let is_pk_field = model.primary_keys.contains(&field.name) || field.is_primary;
            col_defs.push(format!(
                "    {}",
                generate_column_def_with_composite(field, dialect, is_composite && is_pk_field)
            ));
        }

        for field in &model.fields {
            if let Some(fk) = &field.foreign_key {
                let target_table = to_snake_plural(&fk.target_model_name);
                let on_del = fk
                    .on_delete
                    .as_deref()
                    .map(|a| format!(" ON DELETE {}", a.replace('_', " ").to_ascii_uppercase()))
                    .unwrap_or_default();
                col_defs.push(format!(
                    "    FOREIGN KEY ({}) REFERENCES {}({}){on_del}",
                    field.name, target_table, fk.target_field_name
                ));
            }
        }

        if is_composite {
            col_defs.push(format!("    PRIMARY KEY ({})", model.primary_keys.join(", ")));
        }

        for u_cols in &model.composite_uniques {
            col_defs.push(format!("    UNIQUE ({})", u_cols.join(", ")));
        }

        up_lines.push(format!(
            "CREATE TABLE {table_name} (\n{}\n);",
            col_defs.join(",\n")
        ));
        down_lines.push(format!("DROP TABLE IF EXISTS {table_name};"));

        // Non-unique indexes for newly created model (inline UNIQUE is already in column def)
        for field in &model.fields {
            if field.is_indexed && !field.is_primary && !field.is_unique {
                let idx_name = format!("idx_{table_name}_{}", field.name);
                up_lines.push(format!(
                    "CREATE INDEX {idx_name} ON {table_name} ({});",
                    field.name
                ));
                down_lines.insert(0, format!("DROP INDEX IF EXISTS {idx_name};"));
            }
        }

        for idx_cols in &model.composite_indexes {
            let idx_name = format!("idx_{table_name}_{}", idx_cols.join("_"));
            up_lines.push(format!(
                "CREATE INDEX {idx_name} ON {table_name} ({});",
                idx_cols.join(", ")
            ));
            down_lines.insert(0, format!("DROP INDEX IF EXISTS {idx_name};"));
        }

        for m2m in &model.many_to_many {
            let pivot_name = m2m.pivot_table.clone().unwrap_or_else(|| {
                let mut parts = [to_snake_plural(&model.name), to_snake_plural(&m2m.target_model)];
                parts.sort();
                parts.join("_")
            });
            let source_col = format!("{}_id", super::rust::to_snake(&model.name));
            let target_col = format!("{}_id", super::rust::to_snake(&m2m.target_model));
            let target_table = to_snake_plural(&m2m.target_model);
            let id_type = if dialect.name() == "postgres" { "BIGINT" } else { "INTEGER" };
            up_lines.push(format!(
                "CREATE TABLE IF NOT EXISTS {pivot_name} (\n\
                    {source_col} {id_type} NOT NULL,\n\
                    {target_col} {id_type} NOT NULL,\n\
                    PRIMARY KEY ({source_col}, {target_col}),\n\
                    FOREIGN KEY ({source_col}) REFERENCES {table_name}(id) ON DELETE CASCADE,\n\
                    FOREIGN KEY ({target_col}) REFERENCES {target_table}(id) ON DELETE CASCADE\n\
                );"
            ));
            down_lines.insert(0, format!("DROP TABLE IF EXISTS {pivot_name};"));
        }

        // Fail-Closed PostgreSQL Row Level Security (RLS)
        if model.is_scoped() && dialect.name() == "postgres" {
            let policy_expr = build_rls_policy_expr(model);
            up_lines.push(format!(
                "-- Fail-Closed PostgreSQL Row Level Security (RLS)\n\
                ALTER TABLE {table_name} ENABLE ROW LEVEL SECURITY;\n\
                ALTER TABLE {table_name} FORCE ROW LEVEL SECURITY;\n\
                CREATE POLICY {table_name}_tenant_isolation_policy ON {table_name}\n\
                    FOR ALL USING ({policy_expr})\n\
                    WITH CHECK ({policy_expr});"
            ));
        }
    }

    // 2. Dropped models (truly reversible down-migration)
    for model in &diff.dropped_models {
        let table_name = to_snake_plural(&model.name);
        let is_composite = model.primary_keys.len() > 1;
        up_lines.push(format!("DROP TABLE IF EXISTS {table_name};"));

        // Rollback: Re-create dropped table with all its original columns & constraints
        let mut col_defs = Vec::new();
        for field in &model.fields {
            let is_pk_field = model.primary_keys.contains(&field.name) || field.is_primary;
            col_defs.push(format!(
                "    {}",
                generate_column_def_with_composite(field, dialect, is_composite && is_pk_field)
            ));
        }
        for field in &model.fields {
            if let Some(fk) = &field.foreign_key {
                let target_table = to_snake_plural(&fk.target_model_name);
                let on_del = fk
                    .on_delete
                    .as_deref()
                    .map(|a| format!(" ON DELETE {}", a.replace('_', " ").to_ascii_uppercase()))
                    .unwrap_or_default();
                col_defs.push(format!(
                    "    FOREIGN KEY ({}) REFERENCES {}({}){on_del}",
                    field.name, target_table, fk.target_field_name
                ));
            }
        }
        if is_composite {
            col_defs.push(format!("    PRIMARY KEY ({})", model.primary_keys.join(", ")));
        }
        for u_cols in &model.composite_uniques {
            col_defs.push(format!("    UNIQUE ({})", u_cols.join(", ")));
        }
        down_lines.insert(
            0,
            format!("CREATE TABLE {table_name} (\n{}\n);", col_defs.join(",\n")),
        );

        for field in &model.fields {
            if field.is_indexed && !field.is_primary && !field.is_unique {
                let idx_name = format!("idx_{table_name}_{}", field.name);
                down_lines.push(format!(
                    "CREATE INDEX {idx_name} ON {table_name} ({});",
                    field.name
                ));
            }
        }

        if model.is_scoped() && dialect.name() == "postgres" {
            let policy_expr = build_rls_policy_expr(model);
            down_lines.push(format!(
                "ALTER TABLE {table_name} ENABLE ROW LEVEL SECURITY;\n\
                ALTER TABLE {table_name} FORCE ROW LEVEL SECURITY;\n\
                CREATE POLICY {table_name}_tenant_isolation_policy ON {table_name}\n\
                    FOR ALL USING ({policy_expr})\n\
                    WITH CHECK ({policy_expr});"
            ));
        }
    }

    // 3. Altered models
    for model_diff in &diff.altered_models {
        let table_name = to_snake_plural(&model_diff.model_name);

        // Added columns
        for field in &model_diff.added_fields {
            let col_def = generate_column_def(field, dialect);
            up_lines.push(format!("ALTER TABLE {table_name} ADD COLUMN {col_def};"));
            down_lines.insert(
                0,
                format!("ALTER TABLE {table_name} DROP COLUMN {};", field.name),
            );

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

        // Dropped columns (truly reversible down-migration)
        for field in &model_diff.dropped_fields {
            up_lines.push(format!(
                "ALTER TABLE {table_name} DROP COLUMN {};",
                field.name
            ));
            let col_def = generate_column_def(field, dialect);
            down_lines.insert(0, format!("ALTER TABLE {table_name} ADD COLUMN {col_def};"));

            if (field.is_unique || field.is_indexed) && !field.is_primary {
                let idx_name = format!("idx_{table_name}_{}", field.name);
                let unique = if field.is_unique { "UNIQUE " } else { "" };
                down_lines.push(format!(
                    "CREATE {unique}INDEX {idx_name} ON {table_name} ({});",
                    field.name
                ));
            }
        }

        // Altered columns (type, nullability & default value changes)
        if dialect.name() == "postgres" {
            for alter in &model_diff.altered_fields {
                let new_type = dialect.sql_type(&alter.new_field.field_type);
                let old_type = dialect.sql_type(&alter.old_field.field_type);
                if alter.new_field.field_type != alter.old_field.field_type {
                    up_lines.push(format!(
                        "ALTER TABLE {table_name} ALTER COLUMN {} TYPE {new_type};",
                        alter.new_field.name
                    ));
                    down_lines.insert(
                        0,
                        format!(
                            "ALTER TABLE {table_name} ALTER COLUMN {} TYPE {old_type};",
                            alter.old_field.name
                        ),
                    );
                }

                if alter.new_field.optional != alter.old_field.optional {
                    if alter.new_field.optional {
                        up_lines.push(format!(
                            "ALTER TABLE {table_name} ALTER COLUMN {} DROP NOT NULL;",
                            alter.new_field.name
                        ));
                        down_lines.insert(
                            0,
                            format!(
                                "ALTER TABLE {table_name} ALTER COLUMN {} SET NOT NULL;",
                                alter.old_field.name
                            ),
                        );
                    } else {
                        up_lines.push(format!(
                            "ALTER TABLE {table_name} ALTER COLUMN {} SET NOT NULL;",
                            alter.new_field.name
                        ));
                        down_lines.insert(
                            0,
                            format!(
                                "ALTER TABLE {table_name} ALTER COLUMN {} DROP NOT NULL;",
                                alter.old_field.name
                            ),
                        );
                    }
                }

                if alter.new_field.default_value != alter.old_field.default_value {
                    match &alter.new_field.default_value {
                        Some(def) => {
                            let expr = format_default_clause(def, dialect);
                            up_lines.push(format!(
                                "ALTER TABLE {table_name} ALTER COLUMN {} SET DEFAULT {expr};",
                                alter.new_field.name
                            ));
                        }
                        None => {
                            up_lines.push(format!(
                                "ALTER TABLE {table_name} ALTER COLUMN {} DROP DEFAULT;",
                                alter.new_field.name
                            ));
                        }
                    }

                    match &alter.old_field.default_value {
                        Some(def) => {
                            let expr = format_default_clause(def, dialect);
                            down_lines.insert(
                                0,
                                format!(
                                    "ALTER TABLE {table_name} ALTER COLUMN {} SET DEFAULT {expr};",
                                    alter.old_field.name
                                ),
                            );
                        }
                        None => {
                            down_lines.insert(
                                0,
                                format!(
                                    "ALTER TABLE {table_name} ALTER COLUMN {} DROP DEFAULT;",
                                    alter.old_field.name
                                ),
                            );
                        }
                    }
                }
            }
        } else if !model_diff.altered_fields.is_empty() {
            // Executable SQLite table rebuild pattern for altered columns
            let temp_table = format!("{table_name}_dg_tmp");
            let common_cols: Vec<&str> = model_diff
                .new_model
                .fields
                .iter()
                .filter(|nf| {
                    model_diff
                        .old_model
                        .fields
                        .iter()
                        .any(|of| of.name == nf.name)
                })
                .map(|f| f.name.as_str())
                .collect();
            let common_cols_str = common_cols.join(", ");

            let mut new_col_defs = Vec::new();
            for f in &model_diff.new_model.fields {
                new_col_defs.push(format!("    {}", generate_column_def(f, dialect)));
            }
            let new_body = new_col_defs.join(",\n");

            up_lines.push(format!(
                "PRAGMA foreign_keys=off;\n\
CREATE TABLE {temp_table} (\n{new_body}\n);\n\
INSERT INTO {temp_table} ({common_cols_str}) SELECT {common_cols_str} FROM {table_name};\n\
DROP TABLE {table_name};\n\
ALTER TABLE {temp_table} RENAME TO {table_name};\n\
PRAGMA foreign_keys=on;"
            ));

            let mut old_col_defs = Vec::new();
            for f in &model_diff.old_model.fields {
                old_col_defs.push(format!("    {}", generate_column_def(f, dialect)));
            }
            let old_body = old_col_defs.join(",\n");

            down_lines.insert(
                0,
                format!(
                    "PRAGMA foreign_keys=off;\n\
CREATE TABLE {temp_table} (\n{old_body}\n);\n\
INSERT INTO {temp_table} ({common_cols_str}) SELECT {common_cols_str} FROM {table_name};\n\
DROP TABLE {table_name};\n\
ALTER TABLE {temp_table} RENAME TO {table_name};\n\
PRAGMA foreign_keys=on;"
                ),
            );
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

        // Dropped indexes
        for idx in &model_diff.dropped_indexes {
            let idx_name = format!("idx_{table_name}_{}", idx.column_name);
            let unique = if idx.is_unique { "UNIQUE " } else { "" };
            up_lines.push(format!("DROP INDEX IF EXISTS {idx_name};"));
            down_lines.insert(
                0,
                format!(
                    "CREATE {unique}INDEX {idx_name} ON {table_name} ({});",
                    idx.column_name
                ),
            );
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
