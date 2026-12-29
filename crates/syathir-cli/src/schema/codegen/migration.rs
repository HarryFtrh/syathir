use super::super::diff::SchemaDiff;
use super::super::ir::Field;
use super::sql::{
    build_create_table_ddl, build_m2m_pivot_ddls, build_rls_ddl, format_default_clause,
    generate_column_def, to_snake_plural, SqlDialect,
};

fn drop_index_sql(dialect: &dyn SqlDialect, table_name: &str, idx_name: &str) -> String {
    if dialect.name() == "mysql" {
        format!("DROP INDEX {idx_name} ON {table_name};")
    } else {
        format!("DROP INDEX IF EXISTS {idx_name};")
    }
}

fn mysql_modify_column_def(field: &Field, dialect: &dyn SqlDialect) -> String {
    let sql_ty = dialect.sql_type(&field.field_type);
    let nullability = if field.optional { "NULL" } else { "NOT NULL" };
    let default_sql = field
        .default_value
        .as_ref()
        .map(|def| format!(" DEFAULT {}", format_default_clause(def, dialect)))
        .unwrap_or_default();
    format!("{} {sql_ty} {nullability}{default_sql}", field.name)
}

pub fn generate_diff_migration_sql(
    diff: &SchemaDiff,
    migration_name: &str,
    dialect: &dyn SqlDialect,
) -> String {
    let mut up_lines = Vec::new();
    let mut down_lines = Vec::new();

    for model in &diff.created_models {
        let table_name = to_snake_plural(&model.name);
        up_lines.push(build_create_table_ddl(model, dialect, false));
        down_lines.push(format!("DROP TABLE IF EXISTS {table_name};"));

        if dialect.name() != "mysql" {
            for field in &model.fields {
                if field.is_indexed && !field.is_primary && !field.is_unique {
                    let idx_name = format!("idx_{table_name}_{}", field.name);
                    up_lines.push(format!(
                        "CREATE INDEX {idx_name} ON {table_name} ({});",
                        field.name
                    ));
                    down_lines.insert(0, drop_index_sql(dialect, &table_name, &idx_name));
                }
            }

            for idx_cols in &model.composite_indexes {
                let idx_name = format!("idx_{table_name}_{}", idx_cols.join("_"));
                up_lines.push(format!(
                    "CREATE INDEX {idx_name} ON {table_name} ({});",
                    idx_cols.join(", ")
                ));
                down_lines.insert(0, drop_index_sql(dialect, &table_name, &idx_name));
            }
        }

        let pivot_models = if diff.all_models.is_empty() {
            &diff.created_models
        } else {
            &diff.all_models
        };
        for (pivot_name, pivot_ddl) in build_m2m_pivot_ddls(model, pivot_models, dialect) {
            up_lines.push(pivot_ddl);
            down_lines.insert(0, format!("DROP TABLE IF EXISTS {pivot_name};"));
        }

        if let Some(rls_sql) = build_rls_ddl(model, dialect, true) {
            up_lines.push(rls_sql);
        }
    }

    for model in &diff.dropped_models {
        let table_name = to_snake_plural(&model.name);
        up_lines.push(format!("DROP TABLE IF EXISTS {table_name};"));
        down_lines.insert(0, build_create_table_ddl(model, dialect, false));

        if dialect.name() != "mysql" {
            for field in &model.fields {
                if field.is_indexed && !field.is_primary && !field.is_unique {
                    let idx_name = format!("idx_{table_name}_{}", field.name);
                    down_lines.push(format!(
                        "CREATE INDEX {idx_name} ON {table_name} ({});",
                        field.name
                    ));
                }
            }
        }

        if let Some(rls_sql) = build_rls_ddl(model, dialect, false) {
            down_lines.push(rls_sql);
        }
    }

    for model_diff in &diff.altered_models {
        let table_name = to_snake_plural(&model_diff.model_name);
        let mut model_down_lines = Vec::new();
        let pg_rls_changed = dialect.name() == "postgres"
            && (model_diff.tenant_scoped_changed.is_some() || model_diff.scope_fields_changed);
        let rls_policy_name = format!("{table_name}_tenant_isolation_policy");

        if pg_rls_changed {
            up_lines.push(format!(
                "DROP POLICY IF EXISTS {rls_policy_name} ON {table_name};"
            ));
        }

        let sqlite_will_rebuild = dialect.name() != "postgres"
            && dialect.name() != "mysql"
            && !model_diff.altered_fields.is_empty();

        if !sqlite_will_rebuild {
            for field in &model_diff.added_fields {
                let mut col_def = generate_column_def(field, dialect);
                if dialect.name() == "sqlite" {
                    // SQLite forbids `ALTER TABLE ADD COLUMN ... UNIQUE`; enforce via CREATE UNIQUE INDEX below.
                    col_def = col_def.replace(" UNIQUE", "");
                }
                up_lines.push(format!("ALTER TABLE {table_name} ADD COLUMN {col_def};"));
                model_down_lines.insert(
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
                    model_down_lines.insert(0, drop_index_sql(dialect, &table_name, &idx_name));
                }
            }

            for field in &model_diff.dropped_fields {
                up_lines.push(format!(
                    "ALTER TABLE {table_name} DROP COLUMN {};",
                    field.name
                ));
                let mut col_def = generate_column_def(field, dialect);
                if dialect.name() == "sqlite" {
                    col_def = col_def.replace(" UNIQUE", "");
                }
                model_down_lines
                    .insert(0, format!("ALTER TABLE {table_name} ADD COLUMN {col_def};"));

                if (field.is_unique || field.is_indexed) && !field.is_primary {
                    let idx_name = format!("idx_{table_name}_{}", field.name);
                    let unique = if field.is_unique { "UNIQUE " } else { "" };
                    model_down_lines.push(format!(
                        "CREATE {unique}INDEX {idx_name} ON {table_name} ({});",
                        field.name
                    ));
                }
            }
        }

        if dialect.name() == "postgres" {
            for alter in &model_diff.altered_fields {
                let new_type = dialect.sql_type(&alter.new_field.field_type);
                let old_type = dialect.sql_type(&alter.old_field.field_type);
                if alter.new_field.field_type != alter.old_field.field_type {
                    up_lines.push(format!(
                        "ALTER TABLE {table_name} ALTER COLUMN {} TYPE {new_type};",
                        alter.new_field.name
                    ));
                    model_down_lines.insert(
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
                        model_down_lines.insert(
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
                        model_down_lines.insert(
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
                            model_down_lines.insert(
                                0,
                                format!(
                                    "ALTER TABLE {table_name} ALTER COLUMN {} SET DEFAULT {expr};",
                                    alter.old_field.name
                                ),
                            );
                        }
                        None => {
                            model_down_lines.insert(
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
        } else if dialect.name() == "mysql" {
            for alter in &model_diff.altered_fields {
                let new_def = mysql_modify_column_def(&alter.new_field, dialect);
                let old_def = mysql_modify_column_def(&alter.old_field, dialect);
                up_lines.push(format!("ALTER TABLE {table_name} MODIFY COLUMN {new_def};"));
                model_down_lines.insert(
                    0,
                    format!("ALTER TABLE {table_name} MODIFY COLUMN {old_def};"),
                );
            }
        } else if !model_diff.altered_fields.is_empty() {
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

            let new_temp_ddl = build_create_table_ddl(&model_diff.new_model, dialect, false)
                .replacen(
                    &format!("CREATE TABLE {table_name}"),
                    &format!("CREATE TABLE {temp_table}"),
                    1,
                );
            let mut new_idx_stmts = Vec::new();
            for field in &model_diff.new_model.fields {
                if (field.is_indexed || field.is_unique) && !field.is_primary {
                    let unique = if field.is_unique { "UNIQUE " } else { "" };
                    let idx_name = format!("idx_{table_name}_{}", field.name);
                    new_idx_stmts.push(format!(
                        "CREATE {unique}INDEX IF NOT EXISTS {idx_name} ON {table_name} ({});",
                        field.name
                    ));
                }
            }
            for idx_cols in &model_diff.new_model.composite_indexes {
                let idx_name = format!("idx_{table_name}_{}", idx_cols.join("_"));
                new_idx_stmts.push(format!(
                    "CREATE INDEX IF NOT EXISTS {idx_name} ON {table_name} ({});",
                    idx_cols.join(", ")
                ));
            }
            let new_idx_block = if new_idx_stmts.is_empty() {
                String::new()
            } else {
                format!("\n{}", new_idx_stmts.join("\n"))
            };

            up_lines.push(format!(
                "PRAGMA foreign_keys=off;\n\
BEGIN TRANSACTION;\n\
{new_temp_ddl}\n\
INSERT INTO {temp_table} ({common_cols_str}) SELECT {common_cols_str} FROM {table_name};\n\
DROP TABLE {table_name};\n\
ALTER TABLE {temp_table} RENAME TO {table_name};{new_idx_block}\n\
COMMIT;\n\
PRAGMA foreign_keys=on;"
            ));

            let old_temp_ddl = build_create_table_ddl(&model_diff.old_model, dialect, false)
                .replacen(
                    &format!("CREATE TABLE {table_name}"),
                    &format!("CREATE TABLE {temp_table}"),
                    1,
                );
            let mut old_idx_stmts = Vec::new();
            for field in &model_diff.old_model.fields {
                if (field.is_indexed || field.is_unique) && !field.is_primary {
                    let unique = if field.is_unique { "UNIQUE " } else { "" };
                    let idx_name = format!("idx_{table_name}_{}", field.name);
                    old_idx_stmts.push(format!(
                        "CREATE {unique}INDEX IF NOT EXISTS {idx_name} ON {table_name} ({});",
                        field.name
                    ));
                }
            }
            for idx_cols in &model_diff.old_model.composite_indexes {
                let idx_name = format!("idx_{table_name}_{}", idx_cols.join("_"));
                old_idx_stmts.push(format!(
                    "CREATE INDEX IF NOT EXISTS {idx_name} ON {table_name} ({});",
                    idx_cols.join(", ")
                ));
            }
            let old_idx_block = if old_idx_stmts.is_empty() {
                String::new()
            } else {
                format!("\n{}", old_idx_stmts.join("\n"))
            };

            model_down_lines.insert(
                0,
                format!(
                    "PRAGMA foreign_keys=off;\n\
BEGIN TRANSACTION;\n\
{old_temp_ddl}\n\
INSERT INTO {temp_table} ({common_cols_str}) SELECT {common_cols_str} FROM {table_name};\n\
DROP TABLE {table_name};\n\
ALTER TABLE {temp_table} RENAME TO {table_name};{old_idx_block}\n\
COMMIT;\n\
PRAGMA foreign_keys=on;"
                ),
            );
        }

        if !sqlite_will_rebuild {
            for idx in &model_diff.dropped_indexes {
                let idx_name = format!("idx_{table_name}_{}", idx.column_name);
                let unique = if idx.is_unique { "UNIQUE " } else { "" };
                up_lines.push(drop_index_sql(dialect, &table_name, &idx_name));
                model_down_lines.insert(
                    0,
                    format!(
                        "CREATE {unique}INDEX {idx_name} ON {table_name} ({});",
                        idx.column_name
                    ),
                );
            }

            for idx in &model_diff.added_indexes {
                let idx_name = format!("idx_{table_name}_{}", idx.column_name);
                let unique = if idx.is_unique { "UNIQUE " } else { "" };
                up_lines.push(format!(
                    "CREATE {unique}INDEX {idx_name} ON {table_name} ({});",
                    idx.column_name
                ));
                model_down_lines.insert(0, drop_index_sql(dialect, &table_name, &idx_name));
            }
        }

        if pg_rls_changed {
            if let Some(rls_sql) = build_rls_ddl(&model_diff.new_model, dialect, true) {
                up_lines.push(rls_sql);
            } else {
                up_lines.push(format!(
                    "ALTER TABLE {table_name} NO FORCE ROW LEVEL SECURITY;\n\
                    ALTER TABLE {table_name} DISABLE ROW LEVEL SECURITY;"
                ));
            }

            model_down_lines.insert(
                0,
                format!("DROP POLICY IF EXISTS {rls_policy_name} ON {table_name};"),
            );
            if let Some(old_rls_sql) = build_rls_ddl(&model_diff.old_model, dialect, false) {
                model_down_lines.push(old_rls_sql);
            } else {
                model_down_lines.push(format!(
                    "ALTER TABLE {table_name} NO FORCE ROW LEVEL SECURITY;\n\
                    ALTER TABLE {table_name} DISABLE ROW LEVEL SECURITY;"
                ));
            }
        }

        for line in model_down_lines.into_iter().rev() {
            down_lines.insert(0, line);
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
