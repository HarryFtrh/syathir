use super::super::ir::{Field, Model, ResolvedDefault, ResolvedType};

pub trait SqlDialect {
    fn name(&self) -> &'static str;
    fn id_column(&self, name: &str, primary: bool, autoincrement: bool) -> String;
    fn string_type(&self, len: Option<usize>) -> String;
    fn text_type(&self) -> &str;
    fn int_type(&self) -> &str;
    fn bigint_type(&self) -> &str;
    fn decimal_type(&self, precision: Option<(u8, u8)>) -> String;
    fn double_type(&self) -> &str;
    fn boolean_type(&self) -> &str;
    fn datetime_type(&self) -> &str;
    fn uuid_type(&self) -> &str;
    fn json_type(&self) -> &str;
    fn bytes_type(&self) -> &str;
    fn default_now_clause(&self) -> &str;

    fn sql_type(&self, ty: &ResolvedType) -> String {
        match ty {
            ResolvedType::Id => self.id_column("", false, false).trim().to_string(),
            ResolvedType::String(len) => self.string_type(*len),
            ResolvedType::Text => self.text_type().to_string(),
            ResolvedType::Int => self.int_type().to_string(),
            ResolvedType::BigInt => self.bigint_type().to_string(),
            ResolvedType::Decimal(precision) => self.decimal_type(*precision),
            ResolvedType::Double => self.double_type().to_string(),
            ResolvedType::Boolean => self.boolean_type().to_string(),
            ResolvedType::DateTime => self.datetime_type().to_string(),
            ResolvedType::Uuid => self.uuid_type().to_string(),
            ResolvedType::Json => self.json_type().to_string(),
            ResolvedType::Bytes => self.bytes_type().to_string(),
            ResolvedType::Enum { .. } => "VARCHAR(50)".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SqliteDialect;

impl SqlDialect for SqliteDialect {
    fn name(&self) -> &'static str {
        "sqlite"
    }

    fn id_column(&self, name: &str, primary: bool, autoincrement: bool) -> String {
        if primary && autoincrement {
            format!("{name} INTEGER PRIMARY KEY AUTOINCREMENT")
        } else if primary {
            format!("{name} INTEGER PRIMARY KEY")
        } else {
            format!("{name} INTEGER")
        }
    }

    fn string_type(&self, len: Option<usize>) -> String {
        match len {
            Some(l) => format!("VARCHAR({l})"),
            None => "VARCHAR(255)".to_string(),
        }
    }

    fn text_type(&self) -> &str {
        "TEXT"
    }

    fn int_type(&self) -> &str {
        "INTEGER"
    }

    fn bigint_type(&self) -> &str {
        "INTEGER"
    }

    fn decimal_type(&self, precision: Option<(u8, u8)>) -> String {
        let (p, s) = precision.unwrap_or((12, 2));
        format!("DECIMAL({p}, {s})")
    }

    fn double_type(&self) -> &str {
        "REAL"
    }

    fn boolean_type(&self) -> &str {
        "INTEGER"
    }

    fn datetime_type(&self) -> &str {
        "TEXT"
    }

    fn uuid_type(&self) -> &str {
        "TEXT"
    }

    fn json_type(&self) -> &str {
        "TEXT"
    }

    fn bytes_type(&self) -> &str {
        "BLOB"
    }

    fn default_now_clause(&self) -> &str {
        "(datetime('now'))"
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MySqlDialect;

impl SqlDialect for MySqlDialect {
    fn name(&self) -> &'static str {
        "mysql"
    }

    fn id_column(&self, name: &str, primary: bool, autoincrement: bool) -> String {
        if primary && autoincrement {
            format!("{name} BIGINT AUTO_INCREMENT PRIMARY KEY")
        } else if primary {
            format!("{name} BIGINT PRIMARY KEY")
        } else {
            format!("{name} BIGINT")
        }
    }

    fn string_type(&self, len: Option<usize>) -> String {
        format!("VARCHAR({})", len.unwrap_or(255))
    }

    fn text_type(&self) -> &str {
        "TEXT"
    }

    fn int_type(&self) -> &str {
        "INT"
    }

    fn bigint_type(&self) -> &str {
        "BIGINT"
    }

    fn decimal_type(&self, precision: Option<(u8, u8)>) -> String {
        let (p, s) = precision.unwrap_or((12, 2));
        format!("DECIMAL({p}, {s})")
    }

    fn double_type(&self) -> &str {
        "DOUBLE"
    }

    fn boolean_type(&self) -> &str {
        "BOOLEAN"
    }

    fn datetime_type(&self) -> &str {
        "DATETIME(6)"
    }

    fn uuid_type(&self) -> &str {
        "CHAR(36)"
    }

    fn json_type(&self) -> &str {
        "JSON"
    }

    fn bytes_type(&self) -> &str {
        "LONGBLOB"
    }

    fn default_now_clause(&self) -> &str {
        "CURRENT_TIMESTAMP(6)"
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PostgresDialect;

impl SqlDialect for PostgresDialect {
    fn name(&self) -> &'static str {
        "postgres"
    }

    fn id_column(&self, name: &str, primary: bool, autoincrement: bool) -> String {
        if primary && autoincrement {
            format!("{name} BIGSERIAL PRIMARY KEY")
        } else if primary {
            format!("{name} BIGINT PRIMARY KEY")
        } else {
            format!("{name} BIGINT")
        }
    }

    fn string_type(&self, len: Option<usize>) -> String {
        match len {
            Some(l) => format!("VARCHAR({l})"),
            None => "VARCHAR(255)".to_string(),
        }
    }

    fn text_type(&self) -> &str {
        "TEXT"
    }

    fn int_type(&self) -> &str {
        "BIGINT"
    }

    fn bigint_type(&self) -> &str {
        "BIGINT"
    }

    fn decimal_type(&self, precision: Option<(u8, u8)>) -> String {
        let (p, s) = precision.unwrap_or((12, 2));
        format!("NUMERIC({p}, {s})")
    }

    fn double_type(&self) -> &str {
        "DOUBLE PRECISION"
    }

    fn boolean_type(&self) -> &str {
        "BOOLEAN"
    }

    fn datetime_type(&self) -> &str {
        "TIMESTAMPTZ"
    }

    fn uuid_type(&self) -> &str {
        "UUID"
    }

    fn json_type(&self) -> &str {
        "JSONB"
    }

    fn bytes_type(&self) -> &str {
        "BYTEA"
    }

    fn default_now_clause(&self) -> &str {
        "CURRENT_TIMESTAMP"
    }
}

pub(super) fn build_create_table_ddl(
    model: &Model,
    dialect: &dyn SqlDialect,
    if_not_exists: bool,
) -> String {
    let table_name = to_snake_plural(&model.name);
    let is_composite = model.primary_keys.len() > 1;
    let mut elements = Vec::new();
    for field in &model.fields {
        let is_pk_field = model.primary_keys.contains(&field.name) || field.is_primary;
        elements.push(format!(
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
                .and_then(|a| {
                    let norm = a.trim().replace('_', " ").to_ascii_uppercase();
                    match norm.as_str() {
                        "CASCADE" | "RESTRICT" | "SET NULL" | "SET DEFAULT" | "NO ACTION" => {
                            Some(format!(" ON DELETE {norm}"))
                        }
                        _ => None,
                    }
                })
                .unwrap_or_default();
            if dialect.name() == "mysql" {
                elements.push(format!(
                    "    CONSTRAINT fk_{table_name}_{} FOREIGN KEY ({}) REFERENCES {}({}){on_del}",
                    field.name, field.name, target_table, fk.target_field_name
                ));
            } else {
                elements.push(format!(
                    "    FOREIGN KEY ({}) REFERENCES {}({}){on_del}",
                    field.name, target_table, fk.target_field_name
                ));
            }
        }
        if dialect.name() == "mysql" {
            if let Some(check_expr) = &field.check_expr {
                elements.push(format!(
                    "    CONSTRAINT chk_{table_name}_{} CHECK ({check_expr})",
                    field.name
                ));
            }
        }
    }
    if is_composite {
        elements.push(format!(
            "    PRIMARY KEY ({})",
            model.primary_keys.join(", ")
        ));
    }
    for u_cols in &model.composite_uniques {
        if dialect.name() == "mysql" {
            let uq_name = format!("uq_{table_name}_{}", u_cols.join("_"));
            elements.push(format!(
                "    UNIQUE INDEX {uq_name} ({})",
                u_cols.join(", ")
            ));
        } else {
            elements.push(format!("    UNIQUE ({})", u_cols.join(", ")));
        }
    }
    if dialect.name() == "mysql" {
        for field in &model.fields {
            let is_pk_field = model.primary_keys.contains(&field.name) || field.is_primary;
            if field.is_unique && !is_pk_field {
                elements.push(format!(
                    "    UNIQUE INDEX idx_{table_name}_{} ({})",
                    field.name, field.name
                ));
            } else if (field.is_indexed || field.scope.is_some()) && !is_pk_field {
                elements.push(format!(
                    "    INDEX idx_{table_name}_{} ({})",
                    field.name, field.name
                ));
            }
        }
        for idx_cols in &model.composite_indexes {
            let idx_name = format!("idx_{table_name}_{}", idx_cols.join("_"));
            elements.push(format!("    INDEX {idx_name} ({})", idx_cols.join(", ")));
        }
    }
    let ine = if if_not_exists { "IF NOT EXISTS " } else { "" };
    format!(
        "CREATE TABLE {ine}{table_name} (\n{}\n);",
        elements.join(",\n")
    )
}

pub(super) fn build_m2m_pivot_ddls(
    model: &Model,
    all_models: &[Model],
    dialect: &dyn SqlDialect,
) -> Vec<(String, String)> {
    let table_name = to_snake_plural(&model.name);
    let (source_pk, source_sql_ty) = resolve_pk_col_and_sql_type(model, dialect);
    let default_id_ty = dialect.bigint_type().to_string();

    model
        .many_to_many
        .iter()
        .map(|m2m| {
            let pivot_name = m2m.pivot_table.clone().unwrap_or_else(|| {
                let mut parts = [to_snake_plural(&model.name), to_snake_plural(&m2m.target_model)];
                parts.sort();
                parts.join("_")
            });
            let source_col = format!("{}_id", super::rust::to_snake(&model.name));
            let target_col = format!("{}_id", super::rust::to_snake(&m2m.target_model));
            let target_table = to_snake_plural(&m2m.target_model);
            let target_model = all_models.iter().find(|m| m.name == m2m.target_model);
            let (target_pk, target_sql_ty) = target_model.map_or_else(|| ("id".to_string(), default_id_ty.clone()), |tm| resolve_pk_col_and_sql_type(tm, dialect));

            let is_scoped =
                model.is_scoped() || target_model.is_some_and(super::super::ir::Model::is_scoped);
            let scope_specs: Vec<(String, String, &'static str, String)> = if is_scoped {
                let mut specs: Vec<(String, String, &'static str, String)> = Vec::new();
                let mut seen_cols = std::collections::HashSet::new();
                for m in [Some(model), target_model].into_iter().flatten() {
                    for sf in m.scoped_fields() {
                        if seen_cols.insert(sf.name.clone()) {
                            specs.push((
                                sf.name.clone(),
                                dialect.sql_type(&sf.field_type),
                                rls_cast_for_type(&sf.field_type),
                                rls_guc_key_for_field(sf),
                            ));
                        }
                    }
                }
                if specs.is_empty() {
                    let fallback_field = [Some(model), target_model]
                        .into_iter()
                        .flatten()
                        .find_map(|m| {
                            ["tenant_id", "org_id", "account_id"]
                                .into_iter()
                                .find_map(|name| m.fields.iter().find(|f| f.name == name))
                        });
                    if let Some(tf) = fallback_field {
                        specs.push((
                            tf.name.clone(),
                            dialect.sql_type(&tf.field_type),
                            rls_cast_for_type(&tf.field_type),
                            rls_guc_key_for_field(tf),
                        ));
                    } else {
                        specs.push((
                            "tenant_id".to_string(),
                            default_id_ty.clone(),
                            "::bigint",
                            "app.current_tenant_id".to_string(),
                        ));
                    }
                }
                specs
            } else {
                Vec::new()
            };

            let mut ddl = if !scope_specs.is_empty() {
                let scope_col_defs: String = scope_specs
                    .iter()
                    .map(|(col, ty, _, _)| format!("{col} {ty} NOT NULL,\n"))
                    .collect();
                let scope_pk_cols: String = scope_specs
                    .iter()
                    .map(|(col, _, _, _)| format!("{col}, "))
                    .collect();
                format!(
                    "CREATE TABLE IF NOT EXISTS {pivot_name} (\n\
                        {scope_col_defs}\
                        {source_col} {source_sql_ty} NOT NULL,\n\
                        {target_col} {target_sql_ty} NOT NULL,\n\
                        PRIMARY KEY ({scope_pk_cols}{source_col}, {target_col}),\n\
                        FOREIGN KEY ({source_col}) REFERENCES {table_name}({source_pk}) ON DELETE CASCADE,\n\
                        FOREIGN KEY ({target_col}) REFERENCES {target_table}({target_pk}) ON DELETE CASCADE\n\
                    );"
                )
            } else {
                format!(
                    "CREATE TABLE IF NOT EXISTS {pivot_name} (\n\
                        {source_col} {source_sql_ty} NOT NULL,\n\
                        {target_col} {target_sql_ty} NOT NULL,\n\
                        PRIMARY KEY ({source_col}, {target_col}),\n\
                        FOREIGN KEY ({source_col}) REFERENCES {table_name}({source_pk}) ON DELETE CASCADE,\n\
                        FOREIGN KEY ({target_col}) REFERENCES {target_table}({target_pk}) ON DELETE CASCADE\n\
                    );"
                )
            };

            if !scope_specs.is_empty() && dialect.name() == "postgres" {
                let policy_expr = scope_specs
                    .iter()
                    .map(|(col, _, cast, guc_key)| {
                        format!("{col} = NULLIF(current_setting('{guc_key}', true), ''){cast}")
                    })
                    .collect::<Vec<_>>()
                    .join(" AND ");
                ddl.push_str(&format!(
                    "\n\n-- Fail-Closed PostgreSQL Row Level Security (RLS)\n\
                    ALTER TABLE {pivot_name} ENABLE ROW LEVEL SECURITY;\n\
                    ALTER TABLE {pivot_name} FORCE ROW LEVEL SECURITY;\n\
                    CREATE POLICY {pivot_name}_tenant_isolation_policy ON {pivot_name}\n\
                        FOR ALL USING ({policy_expr})\n\
                        WITH CHECK ({policy_expr});"
                ));
            }
            (pivot_name, ddl)
        })
        .collect()
}

pub(super) fn build_rls_ddl(
    model: &Model,
    dialect: &dyn SqlDialect,
    with_comment: bool,
) -> Option<String> {
    if !model.is_scoped() || dialect.name() != "postgres" {
        return None;
    }
    let table_name = to_snake_plural(&model.name);
    let policy_expr = build_rls_policy_expr(model);
    let prefix = if with_comment {
        "-- Fail-Closed PostgreSQL Row Level Security (RLS)\n"
    } else {
        ""
    };
    Some(format!(
        "{prefix}ALTER TABLE {table_name} ENABLE ROW LEVEL SECURITY;\n\
        ALTER TABLE {table_name} FORCE ROW LEVEL SECURITY;\n\
        CREATE POLICY {table_name}_tenant_isolation_policy ON {table_name}\n\
            FOR ALL USING ({policy_expr})\n\
            WITH CHECK ({policy_expr});"
    ))
}

#[cfg(test)]
pub fn generate_migration_sql(model: &Model, dialect: &dyn SqlDialect) -> String {
    generate_migration_sql_with_models(model, &[], dialect)
}

pub fn generate_migration_sql_with_models(
    model: &Model,
    all_models: &[Model],
    dialect: &dyn SqlDialect,
) -> String {
    let table_name = to_snake_plural(&model.name);
    let mut indexes = Vec::new();

    if dialect.name() != "mysql" {
        for field in &model.fields {
            let is_pk_field = model.primary_keys.contains(&field.name) || field.is_primary;
            if field.is_indexed || (field.scope.is_some() && !is_pk_field && !field.is_unique) {
                indexes.push(format!(
                    "CREATE INDEX IF NOT EXISTS idx_{table_name}_{} ON {table_name} ({});",
                    field.name, field.name
                ));
            }
        }

        for idx_cols in &model.composite_indexes {
            let idx_name = format!("idx_{table_name}_{}", idx_cols.join("_"));
            indexes.push(format!(
                "CREATE INDEX IF NOT EXISTS {idx_name} ON {table_name} ({});",
                idx_cols.join(", ")
            ));
        }
    }

    let mut up_sql = build_create_table_ddl(model, dialect, true);

    if !indexes.is_empty() {
        up_sql.push_str("\n\n");
        up_sql.push_str(&indexes.join("\n"));
    }

    let mut down_stmts = Vec::new();

    for (pivot_name, pivot_body) in build_m2m_pivot_ddls(model, all_models, dialect) {
        let target_note = format!("-- Many-to-many pivot table for {pivot_name}");
        up_sql.push_str(&format!("\n\n{target_note}\n{pivot_body}"));
        down_stmts.push(format!("DROP TABLE IF EXISTS {pivot_name};"));
    }

    if let Some(rls_sql) = build_rls_ddl(model, dialect, true) {
        up_sql.push_str("\n\n");
        up_sql.push_str(&rls_sql);
    }

    down_stmts.push(format!("DROP TABLE IF EXISTS {table_name};"));
    let down_sql = down_stmts.join("\n");

    format!(
        "-- migration: create_{table_name}_table\n-- dialect: {}\n-- migrate:up\n{up_sql}\n\n-- migrate:down\n{down_sql}\n",
        dialect.name()
    )
}

pub fn resolve_pk_col_and_sql_type(model: &Model, dialect: &dyn SqlDialect) -> (String, String) {
    let default_id_ty = dialect.bigint_type().to_string();
    let pk_field = model.primary_field().or_else(|| {
        model
            .primary_keys
            .first()
            .and_then(|pk_name| model.fields.iter().find(|f| &f.name == pk_name))
    });
    let Some(f) = pk_field else {
        return ("id".to_string(), default_id_ty);
    };
    let sql_ty = match &f.field_type {
        ResolvedType::Uuid => dialect.uuid_type().to_string(),
        ResolvedType::String(len) => dialect.string_type(*len),
        ResolvedType::Int => dialect.int_type().to_string(),
        _ => default_id_ty,
    };
    (f.name.clone(), sql_ty)
}

pub fn rls_cast_for_type(ty: &ResolvedType) -> &'static str {
    match ty {
        ResolvedType::Uuid => "::uuid",
        ResolvedType::String(_) | ResolvedType::Text | ResolvedType::Enum { .. } => "::text",
        _ => "::bigint",
    }
}

fn rls_guc_key_for_field(f: &Field) -> String {
    if let Some(s) = f.scope.as_deref() {
        let s_snake = super::rust::to_snake(s);
        if s_snake.ends_with("_id") {
            format!("app.current_{s_snake}")
        } else {
            format!("app.current_{s_snake}_id")
        }
    } else {
        format!("app.current_{}", f.name)
    }
}

pub fn build_rls_policy_expr(model: &Model) -> String {
    let scoped = model.scoped_fields();
    if !scoped.is_empty() {
        scoped
            .iter()
            .map(|f| {
                let guc_key = rls_guc_key_for_field(f);
                let cast = rls_cast_for_type(&f.field_type);
                format!(
                    "{name} = NULLIF(current_setting('{guc_key}', true), ''){cast}",
                    name = f.name
                )
            })
            .collect::<Vec<_>>()
            .join("\n                AND ")
    } else {
        let tenant_field = model
            .fields
            .iter()
            .find(|f| matches!(f.name.as_str(), "tenant_id" | "org_id" | "account_id"));
        let tenant_expr = if let Some(tf) = tenant_field {
            let cast = rls_cast_for_type(&tf.field_type);
            format!(
                "{col} = NULLIF(current_setting('app.current_{col}', true), ''){cast}",
                col = tf.name
            )
        } else {
            "tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint"
                .to_string()
        };
        if let Some(lf) = model.fields.iter().find(|f| f.name == "location_id") {
            let cast = rls_cast_for_type(&lf.field_type);
            format!(
                "{tenant_expr}\n            AND location_id = NULLIF(current_setting('app.current_location_id', true), ''){cast}"
            )
        } else {
            tenant_expr
        }
    }
}

pub fn generate_column_def(field: &Field, dialect: &dyn SqlDialect) -> String {
    generate_column_def_with_composite(field, dialect, false)
}

pub fn generate_column_def_with_composite(
    field: &Field,
    dialect: &dyn SqlDialect,
    is_composite_pk: bool,
) -> String {
    let name = &field.name;

    if matches!(field.field_type, ResolvedType::Id) && field.is_primary && !is_composite_pk {
        return dialect.id_column(name, true, field.is_autoincrement);
    }

    let mut def = format!("{name} ");

    match &field.field_type {
        ResolvedType::Id => {
            let col_ddl = dialect.id_column(name, false, false);
            let ty = col_ddl.strip_prefix(name).unwrap_or(&col_ddl).trim();
            def.push_str(ty);
        }
        ResolvedType::String(len) => def.push_str(&dialect.string_type(*len)),
        ResolvedType::Text => def.push_str(dialect.text_type()),
        ResolvedType::Int => def.push_str(dialect.int_type()),
        ResolvedType::BigInt => def.push_str(dialect.bigint_type()),
        ResolvedType::Decimal(precision) => def.push_str(&dialect.decimal_type(*precision)),
        ResolvedType::Double => def.push_str(dialect.double_type()),
        ResolvedType::Boolean => def.push_str(dialect.boolean_type()),
        ResolvedType::DateTime => def.push_str(dialect.datetime_type()),
        ResolvedType::Uuid => def.push_str(dialect.uuid_type()),
        ResolvedType::Json => def.push_str(dialect.json_type()),
        ResolvedType::Bytes => def.push_str(dialect.bytes_type()),
        ResolvedType::Enum { .. } => def.push_str("VARCHAR(50)"),
    }

    if !field.optional || field.is_primary || is_composite_pk {
        def.push_str(" NOT NULL");
    }

    if field.is_primary && !is_composite_pk {
        def.push_str(" PRIMARY KEY");
    }

    if field.is_unique && !field.is_primary && !is_composite_pk && dialect.name() != "mysql" {
        def.push_str(" UNIQUE");
    }

    if dialect.name() != "mysql" {
        if let Some(check_expr) = &field.check_expr {
            def.push_str(&format!(" CHECK ({check_expr})"));
        }
    }

    if let Some(def_val) = &field.default_value {
        def.push_str(&format!(
            " DEFAULT {}",
            format_default_clause(def_val, dialect)
        ));
    } else if !field.optional
        && !field.is_primary
        && !is_composite_pk
        && super::is_sensitive_secret_field(&field.name)
        && matches!(
            field.field_type,
            ResolvedType::String(_) | ResolvedType::Text
        )
    {
        def.push_str(" DEFAULT ''");
    }

    if let ResolvedType::Enum { variants, .. } = &field.field_type {
        let quoted: Vec<String> = variants.iter().map(|v| format!("'{v}'")).collect();
        def.push_str(&format!(" CHECK ({name} IN ({}))", quoted.join(", ")));
    }

    def
}

pub fn format_default_clause(def_val: &ResolvedDefault, dialect: &dyn SqlDialect) -> String {
    match def_val {
        ResolvedDefault::Now => dialect.default_now_clause().to_string(),
        ResolvedDefault::Integer(i) => i.to_string(),
        ResolvedDefault::Float(f) => f.to_string(),
        ResolvedDefault::Boolean(b) => {
            if dialect.name() == "sqlite" {
                if *b {
                    "1".to_string()
                } else {
                    "0".to_string()
                }
            } else if *b {
                "TRUE".to_string()
            } else {
                "FALSE".to_string()
            }
        }
        ResolvedDefault::String(s) => {
            let escaped = if dialect.name() == "mysql" {
                s.replace('\\', "\\\\").replace('\'', "''")
            } else {
                s.replace('\'', "''")
            };
            format!("'{escaped}'")
        }
        ResolvedDefault::Uuid => {
            if dialect.name() == "postgres" {
                "gen_random_uuid()".to_string()
            } else {
                "''".to_string()
            }
        }
        ResolvedDefault::Null => "NULL".to_string(),
    }
}

pub fn to_snake_plural(name: &str) -> String {
    let mut snake = String::new();
    for (i, ch) in name.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                snake.push('_');
            }
            snake.extend(ch.to_lowercase());
        } else {
            snake.push(ch);
        }
    }

    if snake.ends_with('y')
        && !snake.ends_with("ay")
        && !snake.ends_with("ey")
        && !snake.ends_with("iy")
        && !snake.ends_with("oy")
        && !snake.ends_with("uy")
    {
        snake.pop();
        snake.push_str("ies");
    } else if snake.ends_with('s')
        || snake.ends_with("sh")
        || snake.ends_with("ch")
        || snake.ends_with('x')
        || snake.ends_with('z')
    {
        snake.push_str("es");
    } else {
        snake.push('s');
    }
    snake
}
