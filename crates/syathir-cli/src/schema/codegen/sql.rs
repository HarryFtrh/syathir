//! SQL DDL and migration generator for `.syathir` Schema DSL.
//!
//! Consumes the Semantic IR (`ir::Model`) and generates deterministic DDL.

use super::super::ir::{Field, Model, ResolvedDefault, ResolvedType};

pub trait SqlDialect {
    fn name(&self) -> &'static str;
    fn id_column(&self, name: &str, primary: bool, autoincrement: bool) -> String;
    fn string_type(&self, len: Option<usize>) -> String;
    fn text_type(&self) -> &str;
    fn int_type(&self) -> &str;
    fn decimal_type(&self, precision: Option<(u8, u8)>) -> String;
    fn boolean_type(&self) -> &str;
    fn datetime_type(&self) -> &str;
    fn default_now_clause(&self) -> &str;

    fn sql_type(&self, ty: &ResolvedType) -> String {
        match ty {
            ResolvedType::Id => self.id_column("", false, false).trim().to_string(),
            ResolvedType::String(len) => self.string_type(*len),
            ResolvedType::Text => self.text_type().to_string(),
            ResolvedType::Int => self.int_type().to_string(),
            ResolvedType::Decimal(precision) => self.decimal_type(*precision),
            ResolvedType::Boolean => self.boolean_type().to_string(),
            ResolvedType::DateTime => self.datetime_type().to_string(),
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

    fn decimal_type(&self, precision: Option<(u8, u8)>) -> String {
        let (p, s) = precision.unwrap_or((12, 2));
        format!("DECIMAL({p}, {s})")
    }

    fn boolean_type(&self) -> &str {
        "INTEGER"
    }

    fn datetime_type(&self) -> &str {
        "TEXT"
    }

    fn default_now_clause(&self) -> &str {
        "(datetime('now'))"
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

    fn decimal_type(&self, precision: Option<(u8, u8)>) -> String {
        let (p, s) = precision.unwrap_or((12, 2));
        format!("NUMERIC({p}, {s})")
    }

    fn boolean_type(&self) -> &str {
        "BOOLEAN"
    }

    fn datetime_type(&self) -> &str {
        "TIMESTAMPTZ"
    }

    fn default_now_clause(&self) -> &str {
        "CURRENT_TIMESTAMP"
    }
}

pub fn generate_migration_sql(model: &Model, dialect: &dyn SqlDialect) -> String {
    let table_name = to_snake_plural(&model.name);
    let mut columns = Vec::new();
    let mut fks = Vec::new();
    let mut indexes = Vec::new();

    for field in &model.fields {
        let col_def = generate_column_def(field, dialect);
        columns.push(format!("    {col_def}"));

        if let Some(fk) = &field.foreign_key {
            let target_table = to_snake_plural(&fk.target_model_name);
            let action = fk
                .on_delete
                .as_deref()
                .map(|a| format!(" ON DELETE {}", a.to_ascii_uppercase()))
                .unwrap_or_default();
            fks.push(format!(
                "    FOREIGN KEY ({}) REFERENCES {}({}){}",
                field.name, target_table, fk.target_field_name, action
            ));
        }

        if field.is_indexed {
            indexes.push(format!(
                "CREATE INDEX IF NOT EXISTS idx_{table_name}_{} ON {table_name} ({});",
                field.name, field.name
            ));
        }
    }

    let mut body_elements = columns;
    body_elements.extend(fks);

    for u_cols in &model.composite_uniques {
        body_elements.push(format!("    UNIQUE ({})", u_cols.join(", ")));
    }

    for idx_cols in &model.composite_indexes {
        let idx_name = format!("idx_{table_name}_{}", idx_cols.join("_"));
        indexes.push(format!(
            "CREATE INDEX IF NOT EXISTS {idx_name} ON {table_name} ({});",
            idx_cols.join(", ")
        ));
    }

    let body_str = body_elements.join(",\n");
    let mut up_sql = format!("CREATE TABLE IF NOT EXISTS {table_name} (\n{body_str}\n);");

    if !indexes.is_empty() {
        up_sql.push_str("\n\n");
        up_sql.push_str(&indexes.join("\n"));
    }

    if model.is_scoped() && dialect.name() == "postgres" {
        let scoped = model.scoped_fields();
        let policy_expr = if !scoped.is_empty() {
            scoped
                .iter()
                .map(|f| {
                    format!(
                        "{name} = NULLIF(current_setting('app.current_{name}', true), '')::bigint",
                        name = f.name
                    )
                })
                .collect::<Vec<_>>()
                .join("\n                AND ")
        } else if model.fields.iter().any(|f| f.name == "location_id") {
            "tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint\n\
                AND location_id = NULLIF(current_setting('app.current_location_id', true), '')::bigint".to_string()
        } else {
            "tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint"
                .to_string()
        };
        up_sql.push_str(&format!(
            "\n\n-- Fail-Closed PostgreSQL Row Level Security (RLS)\n\
            ALTER TABLE {table_name} ENABLE ROW LEVEL SECURITY;\n\
            ALTER TABLE {table_name} FORCE ROW LEVEL SECURITY;\n\
            CREATE POLICY {table_name}_tenant_isolation_policy ON {table_name}\n\
                FOR ALL USING ({policy_expr})\n\
                WITH CHECK ({policy_expr});"
        ));
    }

    let down_sql = format!("DROP TABLE IF EXISTS {table_name};");

    format!(
        "-- migration: create_{table_name}_table\n-- dialect: {}\n-- migrate:up\n{up_sql}\n\n-- migrate:down\n{down_sql}\n",
        dialect.name()
    )
}

pub fn generate_column_def(field: &Field, dialect: &dyn SqlDialect) -> String {
    let name = &field.name;

    if matches!(field.field_type, ResolvedType::Id) && field.is_primary {
        return dialect.id_column(name, true, field.is_autoincrement);
    }

    let mut def = format!("{name} ");

    match &field.field_type {
        ResolvedType::Id => def.push_str(
            dialect
                .id_column(name, false, false)
                .replace(name, "")
                .trim(),
        ),
        ResolvedType::String(len) => def.push_str(&dialect.string_type(*len)),
        ResolvedType::Text => def.push_str(dialect.text_type()),
        ResolvedType::Int => def.push_str(dialect.int_type()),
        ResolvedType::Decimal(precision) => def.push_str(&dialect.decimal_type(*precision)),
        ResolvedType::Boolean => def.push_str(dialect.boolean_type()),
        ResolvedType::DateTime => def.push_str(dialect.datetime_type()),
        ResolvedType::Enum { variants, .. } => {
            let quoted: Vec<String> = variants.iter().map(|v| format!("'{v}'")).collect();
            let check = format!("CHECK ({name} IN ({}))", quoted.join(", "));
            def.push_str(&format!("VARCHAR(50) {check}"));
        }
    }

    if !field.optional && !field.is_primary {
        def.push_str(" NOT NULL");
    }

    if field.is_unique && !field.is_primary {
        def.push_str(" UNIQUE");
    }

    if let Some(def_val) = &field.default_value {
        def.push_str(&format!(
            " DEFAULT {}",
            format_default_clause(def_val, dialect)
        ));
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
            } else {
                if *b {
                    "TRUE".to_string()
                } else {
                    "FALSE".to_string()
                }
            }
        }
        ResolvedDefault::String(s) => format!("'{s}'"),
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
        && !snake.ends_with("oy")
    {
        snake.pop();
        snake.push_str("ies");
    } else if snake.ends_with('s')
        || snake.ends_with("sh")
        || snake.ends_with("ch")
        || snake.ends_with('x')
    {
        snake.push_str("es");
    } else {
        snake.push('s');
    }
    snake
}
