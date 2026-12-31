use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::driver::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement, Value};
use serde_json::Value as JsonValue;
use syathir_core::{Result, SyathirError};

/// Response or result type `FixtureReport` for fixtures.
#[derive(Clone, Debug, Default)]
pub struct FixtureReport {
    pub tables_count: usize,

    pub total_rows: usize,

    pub details: HashMap<String, usize>,
}

/// `FixtureTable` type for fixtures.
#[derive(Clone, Debug)]
pub struct FixtureTable {
    pub table_name: String,
    pub rows: Vec<HashMap<String, JsonValue>>,
}

impl FixtureTable {
    fn extract_table_name(path: &Path) -> String {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("fixture");
        // Support numeric ordering prefixes like `01_roles.json` or `02-role_permissions.json` -> `roles`
        if let Some((prefix, rest)) = stem.split_once(['_', '-']) {
            if !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()) && !rest.is_empty()
            {
                return rest.to_string();
            }
        }
        stem.to_string()
    }

    pub fn from_json_file(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path).map_err(|e| {
            SyathirError::Config(format!("Failed to read fixture file {path:?}: {e}"))
        })?;
        let table_name = Self::extract_table_name(path);

        let val: JsonValue = serde_json::from_str(&content)
            .map_err(|e| SyathirError::Config(format!("Invalid JSON in {path:?}: {e}")))?;

        let array = match val {
            JsonValue::Array(arr) => arr,
            JsonValue::Object(obj) => vec![JsonValue::Object(obj)],
            _ => {
                return Err(SyathirError::Config(format!(
                    "Fixture JSON in {path:?} must be an array of objects"
                )))
            }
        };

        let mut rows = Vec::with_capacity(array.len());
        for item in array {
            if let JsonValue::Object(map) = item {
                rows.push(map.into_iter().collect());
            }
        }

        Ok(Self { table_name, rows })
    }

    pub fn from_csv_file(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)
            .map_err(|e| SyathirError::Config(format!("Failed to read CSV {path:?}: {e}")))?;
        let table_name = Self::extract_table_name(path);

        let mut lines = content.lines().filter(|l| !l.trim().is_empty());
        let Some(header_line) = lines.next() else {
            return Ok(Self {
                table_name,
                rows: Vec::new(),
            });
        };

        let headers: Vec<String> = parse_csv_line(header_line);
        let mut rows = Vec::new();

        for line in lines {
            let fields = parse_csv_line(line);
            let mut row = HashMap::new();
            for (i, h) in headers.iter().enumerate() {
                if let Some(field_val) = fields.get(i) {
                    row.insert(h.clone(), parse_inferred_value(field_val));
                }
            }
            if !row.is_empty() {
                rows.push(row);
            }
        }

        Ok(Self { table_name, rows })
    }
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    current.push('"');
                } else {
                    in_quotes = false;
                }
            }
            '"' => {
                in_quotes = true;
            }
            ',' if !in_quotes => {
                fields.push(current.trim().to_string());
                current.clear();
            }
            _ => {
                current.push(c);
            }
        }
    }
    fields.push(current.trim().to_string());
    fields
}

fn parse_inferred_value(s: &str) -> JsonValue {
    let trimmed = s.trim();
    if trimmed.eq_ignore_ascii_case("true") {
        return JsonValue::Bool(true);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return JsonValue::Bool(false);
    }
    if trimmed.eq_ignore_ascii_case("null") {
        return JsonValue::Null;
    }
    if let Ok(int_val) = trimmed.parse::<i64>() {
        return JsonValue::Number(int_val.into());
    }
    if let Ok(float_val) = trimmed.parse::<f64>() {
        if let Some(num) = serde_json::Number::from_f64(float_val) {
            return JsonValue::Number(num);
        }
    }
    JsonValue::String(trimmed.to_string())
}

/// `FixtureLoader` type for fixtures.
pub struct FixtureLoader;

impl FixtureLoader {
    pub async fn load_directory(db: &DatabaseConnection, dir_path: &Path) -> Result<FixtureReport> {
        let dir_owned = dir_path.to_path_buf();
        let tables = tokio::task::spawn_blocking(move || -> Result<Vec<FixtureTable>> {
            if !dir_owned.exists() {
                return Ok(Vec::new());
            }

            let mut entries: Vec<PathBuf> = fs::read_dir(&dir_owned)
                .map_err(|e| {
                    SyathirError::Config(format!(
                        "Failed to read fixture directory {dir_owned:?}: {e}"
                    ))
                })?
                .filter_map(|e| e.ok().map(|ent| ent.path()))
                .filter(|p| {
                    if let Some(ext) = p.extension().and_then(|x| x.to_str()) {
                        ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("csv")
                    } else {
                        false
                    }
                })
                .collect();

            entries.sort();

            let mut loaded = Vec::with_capacity(entries.len());
            for file_path in entries {
                let ext = file_path
                    .extension()
                    .and_then(|x| x.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();

                let table = if ext == "json" {
                    FixtureTable::from_json_file(&file_path)?
                } else if ext == "csv" {
                    FixtureTable::from_csv_file(&file_path)?
                } else {
                    continue;
                };
                loaded.push(table);
            }
            Ok(loaded)
        })
        .await
        .map_err(|e| SyathirError::Internal(format!("Fixture loading task failed: {e}")))??;

        let mut report = FixtureReport::default();
        for table in tables {
            let inserted_count = Self::insert_table(db, &table).await?;
            report.tables_count += 1;
            report.total_rows += inserted_count;
            *report.details.entry(table.table_name).or_insert(0) += inserted_count;
        }

        Ok(report)
    }

    pub async fn insert_table(db: &DatabaseConnection, table: &FixtureTable) -> Result<usize> {
        if table.rows.is_empty() {
            return Ok(0);
        }

        let backend = db.get_database_backend();
        let table_ident = crate::validate_sql_ident(&table.table_name)?;
        let table_quoted = match backend {
            DatabaseBackend::MySql => format!("`{table_ident}`"),
            _ => format!("\"{table_ident}\""),
        };

        // Group rows by identical sorted column set so homogeneous fixtures (CSV & standard JSON)
        // execute in chunked multi-row INSERT statements instead of O(N) per-row round-trips.
        let mut groups: std::collections::BTreeMap<Vec<String>, Vec<&_>> =
            std::collections::BTreeMap::new();
        for row in &table.rows {
            if row.is_empty() {
                continue;
            }
            let mut cols: Vec<String> = row.keys().cloned().collect();
            cols.sort();
            groups.entry(cols).or_default().push(row);
        }

        let mut count = 0usize;
        for (cols, rows) in groups {
            let mut validated_cols = Vec::with_capacity(cols.len());
            for c in &cols {
                let id = crate::validate_sql_ident(c)?;
                validated_cols.push(match backend {
                    DatabaseBackend::MySql => format!("`{id}`"),
                    _ => format!("\"{id}\""),
                });
            }
            let col_list = validated_cols.join(", ");
            let chunk_size = (900 / cols.len().max(1)).clamp(1, 500);

            for chunk in rows.chunks(chunk_size) {
                let mut tuple_strs = Vec::with_capacity(chunk.len());
                let mut values = Vec::with_capacity(chunk.len() * cols.len());
                let mut param_idx = 0usize;

                for row in chunk {
                    let mut phs = Vec::with_capacity(cols.len());
                    for col_name in &cols {
                        let json_val = row.get(col_name).unwrap_or(&JsonValue::Null);
                        if matches!(json_val, JsonValue::Null) {
                            phs.push("NULL".to_string());
                            continue;
                        }
                        param_idx += 1;
                        phs.push(match backend {
                            DatabaseBackend::Postgres => format!("${param_idx}"),
                            DatabaseBackend::Sqlite | DatabaseBackend::MySql => "?".to_string(),
                        });
                        let sea_val = match json_val {
                            JsonValue::Null => unreachable!(),
                            JsonValue::Bool(b) => Value::Bool(Some(*b)),
                            JsonValue::Number(n) => {
                                if let Some(i) = n.as_i64() {
                                    Value::BigInt(Some(i))
                                } else if let Some(f) = n.as_f64() {
                                    Value::Double(Some(f))
                                } else {
                                    Value::String(Some(Box::new(n.to_string())))
                                }
                            }
                            JsonValue::String(s) => Value::String(Some(Box::new(s.clone()))),
                            other => Value::String(Some(Box::new(other.to_string()))),
                        };
                        values.push(sea_val);
                    }
                    tuple_strs.push(format!("({})", phs.join(", ")));
                }

                let values_sql = tuple_strs.join(", ");
                let sql = match backend {
                    DatabaseBackend::MySql => format!(
                        "INSERT IGNORE INTO {table_quoted} ({col_list}) VALUES {values_sql}"
                    ),
                    _ => format!(
                        "INSERT INTO {table_quoted} ({col_list}) VALUES {values_sql} ON CONFLICT DO NOTHING"
                    ),
                };

                let stmt = Statement::from_sql_and_values(backend, sql, values);
                let exec_res = db.execute(stmt).await.map_err(|e| {
                    SyathirError::Database(format!(
                        "Failed to insert fixture into '{}': {e}",
                        table.table_name
                    ))
                })?;

                count += exec_res.rows_affected() as usize;
            }
        }

        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_table_name_strips_numeric_prefix() {
        assert_eq!(
            FixtureTable::extract_table_name(Path::new("01_roles.json")),
            "roles"
        );
        assert_eq!(
            FixtureTable::extract_table_name(Path::new("02-role_permissions.json")),
            "role_permissions"
        );
        assert_eq!(
            FixtureTable::extract_table_name(Path::new("permissions.json")),
            "permissions"
        );
    }

    #[tokio::test]
    async fn test_fixture_loader_ordered_and_idempotent() {
        let db = crate::Db::connect("sqlite::memory:").await.unwrap();
        db.conn
            .execute_unprepared(
                "CREATE TABLE roles (id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL);",
            )
            .await
            .unwrap();

        let dir = std::env::temp_dir().join(format!(
            "syathir_fixture_idem_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("01_roles.json"),
            r#"[{"id": 1, "name": "super_admin"}, {"id": 2, "name": "viewer"}]"#,
        )
        .unwrap();

        let first = FixtureLoader::load_directory(&db.conn, &dir).await.unwrap();
        assert_eq!(first.tables_count, 1);
        assert_eq!(first.total_rows, 2);

        let second = FixtureLoader::load_directory(&db.conn, &dir).await.unwrap();
        assert_eq!(second.tables_count, 1);
        assert_eq!(
            second.total_rows, 0,
            "re-running fixtures must be idempotent"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_parse_csv_lines() {
        let line = r#"1, "Springfield, Central District", true, 42.5"#;
        let fields = parse_csv_line(line);
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[0], "1");
        assert_eq!(fields[1], "Springfield, Central District");
        assert_eq!(fields[2], "true");
        assert_eq!(fields[3], "42.5");
    }

    #[test]
    fn test_parse_inferred_values() {
        assert_eq!(parse_inferred_value("true"), JsonValue::Bool(true));
        assert_eq!(parse_inferred_value("1024"), JsonValue::Number(1024.into()));
        assert_eq!(
            parse_inferred_value("hello world"),
            JsonValue::String("hello world".into())
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_fixture_loader_nonblocking_json_csv_and_missing_dir() {
        let db = crate::Db::connect("sqlite::memory:").await.unwrap();
        db.conn
            .execute_unprepared("CREATE TABLE roles (id INTEGER PRIMARY KEY, name TEXT NOT NULL);")
            .await
            .unwrap();
        db.conn
            .execute_unprepared("CREATE TABLE tags (id INTEGER PRIMARY KEY, label TEXT NOT NULL);")
            .await
            .unwrap();

        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("does_not_exist");
        let empty_report = FixtureLoader::load_directory(&db.conn, &missing)
            .await
            .unwrap();
        assert_eq!(empty_report.tables_count, 0);
        assert_eq!(empty_report.total_rows, 0);

        std::fs::write(
            tmp.path().join("01_roles.json"),
            r#"[{"id": 1, "name": "admin"}]"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("02_tags.csv"), "id,label\n1,urgent\n").unwrap();

        let report = FixtureLoader::load_directory(&db.conn, tmp.path())
            .await
            .unwrap();
        assert_eq!(report.tables_count, 2);
        assert_eq!(report.total_rows, 2);
        assert_eq!(report.details.get("roles"), Some(&1));
        assert_eq!(report.details.get("tags"), Some(&1));
    }
}
