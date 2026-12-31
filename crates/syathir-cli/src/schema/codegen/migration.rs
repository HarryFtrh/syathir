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

fn drop_unique_index_sql(dialect: &dyn SqlDialect, table_name: &str, column_name: &str) -> String {
    let idx_name = format!("idx_{table_name}_{column_name}");
    if dialect.name() == "postgres" {
        format!(
            "ALTER TABLE {table_name} DROP CONSTRAINT IF EXISTS {table_name}_{column_name}_key;\nDROP INDEX IF EXISTS {idx_name};"
        )
    } else {
        drop_index_sql(dialect, table_name, &idx_name)
    }
}

fn format_fk_on_delete(on_delete: Option<&str>) -> String {
    on_delete
        .and_then(|a| {
            let norm = a.trim().replace('_', " ").to_ascii_uppercase();
            match norm.as_str() {
                "CASCADE" | "RESTRICT" | "SET NULL" | "SET DEFAULT" | "NO ACTION" => {
                    Some(format!(" ON DELETE {norm}"))
                }
                _ => None,
            }
        })
        .unwrap_or_default()
}

pub fn has_executable_ddl(sql: &str) -> bool {
    let after_up = sql
        .split_once("-- migrate:up")
        .map_or(sql, |(_, rest)| rest);
    let up_section = after_up
        .split_once("-- migrate:down")
        .map_or(after_up, |(up, _)| up);
    up_section.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.is_empty() && !trimmed.starts_with("--")
    })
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
            && (!model_diff.altered_fields.is_empty()
                || model_diff
                    .added_fields
                    .iter()
                    .any(|f| f.foreign_key.is_some())
                || model_diff.dropped_indexes.iter().any(|i| i.is_unique)
                || model_diff.composite_uniques_changed
                || model_diff.primary_keys_changed);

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

                if dialect.name() == "mysql" {
                    if let Some(expr) = &field.check_expr {
                        let chk_name = format!("chk_{table_name}_{}", field.name);
                        up_lines.push(format!(
                            "ALTER TABLE {table_name} ADD CONSTRAINT {chk_name} CHECK ({expr});"
                        ));
                        model_down_lines.insert(
                            0,
                            format!("ALTER TABLE {table_name} DROP CHECK {chk_name};"),
                        );
                    }
                }

                if let Some(fk) = &field.foreign_key {
                    let target_table = to_snake_plural(&fk.target_model_name);
                    let on_del = format_fk_on_delete(fk.on_delete.as_deref());
                    if dialect.name() == "postgres" {
                        let fk_name = format!("{table_name}_{}_fkey", field.name);
                        up_lines.push(format!(
                            "ALTER TABLE {table_name} ADD CONSTRAINT {fk_name} FOREIGN KEY ({}) REFERENCES {target_table}({}){on_del};",
                            field.name, fk.target_field_name
                        ));
                        model_down_lines.insert(
                            0,
                            format!(
                                "ALTER TABLE {table_name} DROP CONSTRAINT IF EXISTS {fk_name};"
                            ),
                        );
                    } else if dialect.name() == "mysql" {
                        let fk_name = format!("fk_{table_name}_{}", field.name);
                        up_lines.push(format!(
                            "ALTER TABLE {table_name} ADD CONSTRAINT {fk_name} FOREIGN KEY ({}) REFERENCES {target_table}({}){on_del};",
                            field.name, fk.target_field_name
                        ));
                        model_down_lines.insert(
                            0,
                            format!("ALTER TABLE {table_name} DROP FOREIGN KEY {fk_name};"),
                        );
                    }
                }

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

                let fk_changed = alter.old_field.foreign_key.as_ref().map(|fk| {
                    (
                        fk.target_model_name.as_str(),
                        fk.target_field_name.as_str(),
                        fk.on_delete.as_deref(),
                    )
                }) != alter.new_field.foreign_key.as_ref().map(|fk| {
                    (
                        fk.target_model_name.as_str(),
                        fk.target_field_name.as_str(),
                        fk.on_delete.as_deref(),
                    )
                });
                if fk_changed {
                    let col = &alter.new_field.name;
                    let fk_name = format!("{table_name}_{col}_fkey");
                    if alter.old_field.foreign_key.is_some() {
                        up_lines.push(format!(
                            "ALTER TABLE {table_name} DROP CONSTRAINT IF EXISTS {fk_name};"
                        ));
                    }
                    if let Some(fk) = &alter.new_field.foreign_key {
                        let target_table = to_snake_plural(&fk.target_model_name);
                        let on_del = format_fk_on_delete(fk.on_delete.as_deref());
                        up_lines.push(format!(
                            "ALTER TABLE {table_name} ADD CONSTRAINT {fk_name} FOREIGN KEY ({col}) REFERENCES {target_table}({}){on_del};",
                            fk.target_field_name
                        ));
                    }
                    if let Some(old_fk) = &alter.old_field.foreign_key {
                        let target_table = to_snake_plural(&old_fk.target_model_name);
                        let on_del = format_fk_on_delete(old_fk.on_delete.as_deref());
                        model_down_lines.insert(
                            0,
                            format!(
                                "ALTER TABLE {table_name} ADD CONSTRAINT {fk_name} FOREIGN KEY ({col}) REFERENCES {target_table}({}){on_del};",
                                old_fk.target_field_name
                            ),
                        );
                    }
                    if alter.new_field.foreign_key.is_some() {
                        model_down_lines.insert(
                            0,
                            format!(
                                "ALTER TABLE {table_name} DROP CONSTRAINT IF EXISTS {fk_name};"
                            ),
                        );
                    }
                }

                if alter.new_field.check_expr != alter.old_field.check_expr {
                    let col = &alter.new_field.name;
                    let chk_name = format!("{table_name}_{col}_check");
                    if alter.old_field.check_expr.is_some() {
                        up_lines.push(format!(
                            "ALTER TABLE {table_name} DROP CONSTRAINT IF EXISTS {chk_name};"
                        ));
                    }
                    if let Some(expr) = &alter.new_field.check_expr {
                        up_lines.push(format!(
                            "ALTER TABLE {table_name} ADD CONSTRAINT {chk_name} CHECK ({expr});"
                        ));
                    }
                    if let Some(old_expr) = &alter.old_field.check_expr {
                        model_down_lines.insert(
                            0,
                            format!(
                                "ALTER TABLE {table_name} ADD CONSTRAINT {chk_name} CHECK ({old_expr});"
                            ),
                        );
                    }
                    if alter.new_field.check_expr.is_some() {
                        model_down_lines.insert(
                            0,
                            format!(
                                "ALTER TABLE {table_name} DROP CONSTRAINT IF EXISTS {chk_name};"
                            ),
                        );
                    }
                }
            }
        } else if dialect.name() == "mysql" {
            for alter in &model_diff.altered_fields {
                if alter.new_field.field_type != alter.old_field.field_type
                    || alter.new_field.optional != alter.old_field.optional
                    || alter.new_field.default_value != alter.old_field.default_value
                {
                    let new_def = mysql_modify_column_def(&alter.new_field, dialect);
                    let old_def = mysql_modify_column_def(&alter.old_field, dialect);
                    up_lines.push(format!("ALTER TABLE {table_name} MODIFY COLUMN {new_def};"));
                    model_down_lines.insert(
                        0,
                        format!("ALTER TABLE {table_name} MODIFY COLUMN {old_def};"),
                    );
                }

                let fk_changed = alter.old_field.foreign_key.as_ref().map(|fk| {
                    (
                        fk.target_model_name.as_str(),
                        fk.target_field_name.as_str(),
                        fk.on_delete.as_deref(),
                    )
                }) != alter.new_field.foreign_key.as_ref().map(|fk| {
                    (
                        fk.target_model_name.as_str(),
                        fk.target_field_name.as_str(),
                        fk.on_delete.as_deref(),
                    )
                });
                if fk_changed {
                    let col = &alter.new_field.name;
                    let fk_name = format!("fk_{table_name}_{col}");
                    if alter.old_field.foreign_key.is_some() {
                        up_lines.push(format!(
                            "-- Note: tables created prior to named FK support may use auto-generated {table_name}_ibfk_N names.\nALTER TABLE {table_name} DROP FOREIGN KEY {fk_name};"
                        ));
                    }
                    if let Some(fk) = &alter.new_field.foreign_key {
                        let target_table = to_snake_plural(&fk.target_model_name);
                        let on_del = format_fk_on_delete(fk.on_delete.as_deref());
                        up_lines.push(format!(
                            "ALTER TABLE {table_name} ADD CONSTRAINT {fk_name} FOREIGN KEY ({col}) REFERENCES {target_table}({}){on_del};",
                            fk.target_field_name
                        ));
                    }
                    if let Some(old_fk) = &alter.old_field.foreign_key {
                        let target_table = to_snake_plural(&old_fk.target_model_name);
                        let on_del = format_fk_on_delete(old_fk.on_delete.as_deref());
                        model_down_lines.insert(
                            0,
                            format!(
                                "ALTER TABLE {table_name} ADD CONSTRAINT {fk_name} FOREIGN KEY ({col}) REFERENCES {target_table}({}){on_del};",
                                old_fk.target_field_name
                            ),
                        );
                    }
                    if alter.new_field.foreign_key.is_some() {
                        model_down_lines.insert(
                            0,
                            format!("ALTER TABLE {table_name} DROP FOREIGN KEY {fk_name};"),
                        );
                    }
                }

                if alter.new_field.check_expr != alter.old_field.check_expr {
                    let col = &alter.new_field.name;
                    let chk_name = format!("chk_{table_name}_{col}");
                    if alter.old_field.check_expr.is_some() {
                        up_lines.push(format!(
                            "-- Note: tables created prior to named CHECK support may use auto-generated {table_name}_chk_N names.\nALTER TABLE {table_name} DROP CHECK {chk_name};"
                        ));
                    }
                    if let Some(expr) = &alter.new_field.check_expr {
                        up_lines.push(format!(
                            "ALTER TABLE {table_name} ADD CONSTRAINT {chk_name} CHECK ({expr});"
                        ));
                    }
                    if let Some(old_expr) = &alter.old_field.check_expr {
                        model_down_lines.insert(
                            0,
                            format!(
                                "ALTER TABLE {table_name} ADD CONSTRAINT {chk_name} CHECK ({old_expr});"
                            ),
                        );
                    }
                    if alter.new_field.check_expr.is_some() {
                        model_down_lines.insert(
                            0,
                            format!("ALTER TABLE {table_name} DROP CHECK {chk_name};"),
                        );
                    }
                }
            }
        } else if sqlite_will_rebuild {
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
                if idx.is_unique {
                    up_lines.push(drop_unique_index_sql(
                        dialect,
                        &table_name,
                        &idx.column_name,
                    ));
                } else {
                    up_lines.push(drop_index_sql(dialect, &table_name, &idx_name));
                }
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

            if model_diff.composite_uniques_changed {
                for u_cols in &model_diff.old_model.composite_uniques {
                    if !model_diff.new_model.composite_uniques.contains(u_cols) {
                        let cols_joined = u_cols.join("_");
                        let cols_comma = u_cols.join(", ");
                        let uq_name = format!("uq_{table_name}_{cols_joined}");
                        if dialect.name() == "postgres" {
                            up_lines.push(format!(
                                "ALTER TABLE {table_name} DROP CONSTRAINT IF EXISTS {table_name}_{cols_joined}_key;\nDROP INDEX IF EXISTS {uq_name};"
                            ));
                        } else {
                            up_lines.push(drop_index_sql(dialect, &table_name, &uq_name));
                        }
                        model_down_lines.insert(
                            0,
                            format!(
                                "CREATE UNIQUE INDEX {uq_name} ON {table_name} ({cols_comma});"
                            ),
                        );
                    }
                }
                for u_cols in &model_diff.new_model.composite_uniques {
                    if !model_diff.old_model.composite_uniques.contains(u_cols) {
                        let cols_joined = u_cols.join("_");
                        let cols_comma = u_cols.join(", ");
                        let uq_name = format!("uq_{table_name}_{cols_joined}");
                        up_lines.push(format!(
                            "CREATE UNIQUE INDEX {uq_name} ON {table_name} ({cols_comma});"
                        ));
                        model_down_lines.insert(0, drop_index_sql(dialect, &table_name, &uq_name));
                    }
                }
            }

            if model_diff.composite_indexes_changed {
                for idx_cols in &model_diff.old_model.composite_indexes {
                    if !model_diff.new_model.composite_indexes.contains(idx_cols) {
                        let idx_name = format!("idx_{table_name}_{}", idx_cols.join("_"));
                        up_lines.push(drop_index_sql(dialect, &table_name, &idx_name));
                        model_down_lines.insert(
                            0,
                            format!(
                                "CREATE INDEX {idx_name} ON {table_name} ({});",
                                idx_cols.join(", ")
                            ),
                        );
                    }
                }
                for idx_cols in &model_diff.new_model.composite_indexes {
                    if !model_diff.old_model.composite_indexes.contains(idx_cols) {
                        let idx_name = format!("idx_{table_name}_{}", idx_cols.join("_"));
                        up_lines.push(format!(
                            "CREATE INDEX {idx_name} ON {table_name} ({});",
                            idx_cols.join(", ")
                        ));
                        model_down_lines.insert(0, drop_index_sql(dialect, &table_name, &idx_name));
                    }
                }
            }
        }

        if model_diff.many_to_many_changed {
            let pivot_models = if diff.all_models.is_empty() {
                &diff.created_models
            } else {
                &diff.all_models
            };
            let old_pivots = build_m2m_pivot_ddls(&model_diff.old_model, pivot_models, dialect);
            let new_pivots = build_m2m_pivot_ddls(&model_diff.new_model, pivot_models, dialect);

            for (pivot_name, pivot_ddl) in &new_pivots {
                if !old_pivots.iter().any(|(n, _)| n == pivot_name) {
                    up_lines.push(pivot_ddl.clone());
                    model_down_lines.insert(0, format!("DROP TABLE IF EXISTS {pivot_name};"));
                }
            }
            for (pivot_name, pivot_ddl) in &old_pivots {
                if !new_pivots.iter().any(|(n, _)| n == pivot_name) {
                    up_lines.push(format!("DROP TABLE IF EXISTS {pivot_name};"));
                    model_down_lines.insert(0, pivot_ddl.clone());
                }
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

    let safe_name: String = migration_name
        .chars()
        .filter(|&c| !c.is_ascii_control())
        .collect();
    let needs_no_tx = up_str.contains("PRAGMA foreign_keys=off")
        || down_str.contains("PRAGMA foreign_keys=off")
        || up_str.contains("BEGIN TRANSACTION")
        || down_str.contains("BEGIN TRANSACTION");
    let no_tx_header = if needs_no_tx {
        "-- migrate:no-transaction\n"
    } else {
        ""
    };
    format!(
        "-- migration: {safe_name}\n-- dialect: {}\n{no_tx_header}-- migrate:up\n{up_str}\n\n-- migrate:down\n{down_str}\n",
        dialect.name()
    )
}
