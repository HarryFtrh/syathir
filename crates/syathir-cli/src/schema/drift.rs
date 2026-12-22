use std::collections::{BTreeMap, BTreeSet};

use super::codegen::sql::to_snake_plural;
use super::ir::{Model, ResolvedType, Schema};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveColumn {
    pub table: String,
    pub column: String,
    pub data_type: String,
    pub nullable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnMismatch {
    pub table: String,
    pub column: String,
    pub expected: String,
    pub actual: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DriftReport {
    pub missing_tables: Vec<String>,
    pub extra_tables: Vec<String>,
    pub missing_columns: Vec<(String, String)>,
    pub extra_columns: Vec<(String, String)>,
    pub type_mismatches: Vec<ColumnMismatch>,
    pub nullability_mismatches: Vec<ColumnMismatch>,
}

impl DriftReport {
    pub fn is_clean(&self) -> bool {
        self.missing_tables.is_empty()
            && self.missing_columns.is_empty()
            && self.extra_columns.is_empty()
            && self.type_mismatches.is_empty()
            && self.nullability_mismatches.is_empty()
    }

    pub fn render(&self) -> String {
        let mut out = Vec::new();
        for t in &self.missing_tables {
            out.push(format!("  - missing table `{t}`"));
        }
        for t in &self.extra_tables {
            out.push(format!("  ~ untracked table `{t}`"));
        }
        for (t, c) in &self.missing_columns {
            out.push(format!("  - missing column `{t}.{c}`"));
        }
        for (t, c) in &self.extra_columns {
            out.push(format!("  + extra column `{t}.{c}`"));
        }
        for m in &self.type_mismatches {
            out.push(format!(
                "  ! type `{}.{}`: expected {}, live {}",
                m.table, m.column, m.expected, m.actual
            ));
        }
        for m in &self.nullability_mismatches {
            out.push(format!(
                "  ! nullability `{}.{}`: expected {}, live {}",
                m.table, m.column, m.expected, m.actual
            ));
        }
        out.join("\n")
    }
}

pub fn pg_type_family(ty: &ResolvedType) -> &'static str {
    match ty {
        // PostgreSQL codegen (`sql.rs`) emits `BIGINT` for `ResolvedType::Int`.
        ResolvedType::Id | ResolvedType::BigInt | ResolvedType::Int => "bigint",
        ResolvedType::String(_) | ResolvedType::Text | ResolvedType::Enum { .. } => "text",
        ResolvedType::Decimal(_) => "numeric",
        ResolvedType::Double => "double",
        ResolvedType::Boolean => "boolean",
        ResolvedType::DateTime => "timestamp",
        ResolvedType::Uuid => "uuid",
        ResolvedType::Json => "json",
        ResolvedType::Bytes => "bytes",
    }
}

pub fn live_type_family(data_type: &str) -> &'static str {
    let t = data_type.trim().to_ascii_lowercase();
    match t.as_str() {
        "bigint" | "int8" | "bigserial" => "bigint",
        "integer" | "int" | "int4" | "smallint" | "int2" | "serial" => "integer",
        "character varying" | "varchar" | "text" | "character" | "char" | "citext"
        | "user-defined" => "text",
        "numeric" | "decimal" => "numeric",
        "double precision" | "real" | "float8" | "float4" => "double",
        "boolean" | "bool" => "boolean",
        "uuid" => "uuid",
        "json" | "jsonb" => "json",
        "bytea" => "bytes",
        _ if t.starts_with("timestamp") || t == "date" => "timestamp",
        _ => "other",
    }
}

fn implicit_columns(model: &Model) -> Vec<&'static str> {
    let mut cols = Vec::new();
    if model.has_timestamps {
        cols.push("created_at");
        cols.push("updated_at");
    }
    if model.is_soft_deletes {
        cols.push("deleted_at");
    }
    cols
}

pub fn detect_schema_drift(schema: &Schema, live: &[LiveColumn]) -> DriftReport {
    let mut live_tables: BTreeMap<&str, BTreeMap<&str, &LiveColumn>> = BTreeMap::new();
    for col in live {
        live_tables
            .entry(col.table.as_str())
            .or_default()
            .insert(col.column.as_str(), col);
    }

    let mut report = DriftReport::default();
    let mut expected_tables = BTreeSet::new();

    for model in &schema.models {
        let table = to_snake_plural(&model.name);
        expected_tables.insert(table.clone());
        let Some(live_cols) = live_tables.get(table.as_str()) else {
            report.missing_tables.push(table);
            continue;
        };

        let mut expected_cols = BTreeSet::new();
        for field in &model.fields {
            expected_cols.insert(field.name.as_str());
            let Some(live_col) = live_cols.get(field.name.as_str()) else {
                report
                    .missing_columns
                    .push((table.clone(), field.name.clone()));
                continue;
            };
            let expected = pg_type_family(&field.field_type);
            let actual = live_type_family(&live_col.data_type);
            if expected != actual {
                report.type_mismatches.push(ColumnMismatch {
                    table: table.clone(),
                    column: field.name.clone(),
                    expected: expected.to_string(),
                    actual: live_col.data_type.clone(),
                });
            }
            let is_pk = field.is_primary || model.primary_keys.iter().any(|pk| pk == &field.name);
            let expected_nullable = field.optional && !is_pk;
            if expected_nullable != live_col.nullable {
                let label = |n: bool| if n { "NULL" } else { "NOT NULL" }.to_string();
                report.nullability_mismatches.push(ColumnMismatch {
                    table: table.clone(),
                    column: field.name.clone(),
                    expected: label(expected_nullable),
                    actual: label(live_col.nullable),
                });
            }
        }

        let implicit = implicit_columns(model);
        for imp_col in &implicit {
            if !expected_cols.contains(imp_col) && !live_cols.contains_key(imp_col) {
                report
                    .missing_columns
                    .push((table.clone(), (*imp_col).to_string()));
            }
        }
        for live_name in live_cols.keys() {
            if !expected_cols.contains(live_name) && !implicit.contains(live_name) {
                report
                    .extra_columns
                    .push((table.clone(), live_name.to_string()));
            }
        }
    }

    for table in live_tables.keys() {
        if !expected_tables.contains(*table) && !table.starts_with('_') {
            report.extra_tables.push(table.to_string());
        }
    }

    report
}

pub const PG_COLUMNS_SQL: &str = "SELECT table_name::text AS table_name, column_name::text AS column_name, data_type::text AS data_type, (is_nullable = 'YES') AS nullable FROM information_schema.columns WHERE table_schema = current_schema() ORDER BY table_name, ordinal_position";

pub async fn introspect_postgres_columns(db: &syathir_orm::Db) -> anyhow::Result<Vec<LiveColumn>> {
    let rows = syathir_orm::SqlExt::query_all(db, PG_COLUMNS_SQL, Vec::<syathir_orm::Value>::new())
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let get = |name: &str| {
            row.try_get::<String>("", name)
                .map_err(|e| anyhow::anyhow!("{e}"))
        };
        out.push(LiveColumn {
            table: get("table_name")?,
            column: get("column_name")?,
            data_type: get("data_type")?,
            nullable: row
                .try_get::<bool>("", "nullable")
                .map_err(|e| anyhow::anyhow!("{e}"))?,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> Schema {
        let ast = super::super::parser::parse_str(src).expect("parse");
        super::super::validate::validate_schema(&ast).expect("validate")
    }

    fn col(table: &str, column: &str, ty: &str, nullable: bool) -> LiveColumn {
        LiveColumn {
            table: table.into(),
            column: column.into(),
            data_type: ty.into(),
            nullable,
        }
    }

    #[test]
    fn detects_missing_extra_and_mismatched_columns() {
        let schema = parse("model Product {\n  id id @primary\n  name string\n  price decimal(12, 2)\n  note text?\n}\n");
        let live = vec![
            col("products", "id", "bigint", false),
            col("products", "name", "character varying", true),
            col("products", "price", "integer", false),
            col("products", "legacy", "text", true),
            col("orders", "id", "bigint", false),
            col("_syathir_migrations", "id", "bigint", false),
        ];
        let report = detect_schema_drift(&schema, &live);
        assert!(!report.is_clean());
        assert_eq!(
            report.missing_columns,
            vec![("products".into(), "note".into())]
        );
        assert_eq!(
            report.extra_columns,
            vec![("products".into(), "legacy".into())]
        );
        assert_eq!(report.extra_tables, vec!["orders".to_string()]);
        assert_eq!(report.type_mismatches.len(), 1);
        assert_eq!(report.type_mismatches[0].column, "price");
        assert_eq!(report.nullability_mismatches.len(), 1);
        assert_eq!(report.nullability_mismatches[0].column, "name");
    }

    #[test]
    fn clean_schema_reports_no_drift() {
        let schema = parse("model Tag {\n  id id @primary\n  label string\n}\n");
        let live = vec![
            col("tags", "id", "bigint", false),
            col("tags", "label", "text", false),
        ];
        assert!(detect_schema_drift(&schema, &live).is_clean());
    }
}
