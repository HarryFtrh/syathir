use super::*;

pub struct SchemaStatement {
    op: SchemaOp,
}

impl SchemaStatement {
    pub fn to_sql(&self, backend: DatabaseBackend) -> Result<Vec<String>> {
        match &self.op {
            SchemaOp::Create { table, blueprint } => {
                let tbl = validate_sql_ident(table)?;
                if blueprint.columns.is_empty() {
                    return Err(SyathirError::Validation(format!(
                        "Schema::create('{tbl}') requires at least 1 column"
                    )));
                }
                let mut col_defs = Vec::with_capacity(blueprint.columns.len());
                let mut stmts = Vec::new();
                for col in &blueprint.columns {
                    col_defs.push(col.render(backend)?);
                }
                for (cname, expr) in &blueprint.checks {
                    let cn = validate_sql_ident(cname)?;
                    validate_ddl_expr(expr, "CHECK")?;
                    col_defs.push(format!("CONSTRAINT {cn} CHECK ({expr})"));
                }
                let partition_suffix = match (&blueprint.partition_by, backend) {
                    (Some((strategy, col)), DatabaseBackend::Postgres) => {
                        let c = validate_sql_ident(col)?;
                        format!(" PARTITION BY {strategy} ({c})")
                    }
                    _ => String::new(),
                };
                stmts.push(format!(
                    "CREATE TABLE IF NOT EXISTS {tbl} (\n    {}\n){partition_suffix}",
                    col_defs.join(",\n    ")
                ));

                for col in &blueprint.columns {
                    if col.indexed {
                        let c = validate_sql_ident(&col.name)?;
                        let idx_name = format!("idx_{tbl}_{c}");
                        stmts.push(Self::create_index_sql(backend, false, &idx_name, tbl, &[c]));
                    }
                }

                for idx in &blueprint.indexes {
                    if idx.cols.is_empty() {
                        continue;
                    }
                    let mut validated = Vec::with_capacity(idx.cols.len());
                    for c in &idx.cols {
                        validated.push(validate_sql_ident(c)?);
                    }
                    let prefix = if idx.unique { "uq" } else { "idx" };
                    let suffix = match idx.using {
                        Some("GIN") => "_gin",
                        _ => "",
                    };
                    let idx_name = format!("{prefix}_{tbl}_{}{suffix}", validated.join("_"));
                    let mut idx_sql = if matches!(idx.using, Some("GIN"))
                        && backend == DatabaseBackend::Postgres
                    {
                        format!(
                            "CREATE INDEX IF NOT EXISTS {idx_name} ON {tbl} USING GIN ({})",
                            validated.join(", ")
                        )
                    } else {
                        Self::create_index_sql(backend, idx.unique, &idx_name, tbl, &validated)
                    };
                    if let Some(ref wh) = idx.where_clause {
                        validate_ddl_expr(wh, "partial index WHERE")?;
                        if matches!(backend, DatabaseBackend::Postgres | DatabaseBackend::Sqlite) {
                            idx_sql.push_str(&format!(" WHERE ({wh})"));
                        }
                    }
                    stmts.push(idx_sql);
                }
                for ft_cols in &blueprint.fulltext_indexes {
                    if let Some(s) = Self::create_fulltext_index_sql(backend, tbl, ft_cols)? {
                        stmts.push(s);
                    }
                }
                Ok(stmts)
            }
            SchemaOp::Alter { table, blueprint } => {
                let tbl = validate_sql_ident(table)?;
                let mut stmts = Vec::new();
                for col in &blueprint.columns {
                    let rendered = col.render(backend)?;
                    stmts.push(format!("ALTER TABLE {tbl} ADD COLUMN {rendered}"));
                    if col.indexed {
                        let c = validate_sql_ident(&col.name)?;
                        let idx_name = format!("idx_{tbl}_{c}");
                        stmts.push(Self::create_index_sql(backend, false, &idx_name, tbl, &[c]));
                    }
                }
                for (from, to) in &blueprint.rename_columns {
                    let f = validate_sql_ident(from)?;
                    let t = validate_sql_ident(to)?;
                    stmts.push(format!("ALTER TABLE {tbl} RENAME COLUMN {f} TO {t}"));
                }
                for col in &blueprint.drop_columns {
                    let c = validate_sql_ident(col)?;
                    stmts.push(format!("ALTER TABLE {tbl} DROP COLUMN {c}"));
                }
                for idx in &blueprint.indexes {
                    if idx.cols.is_empty() {
                        continue;
                    }
                    let mut validated = Vec::with_capacity(idx.cols.len());
                    for c in &idx.cols {
                        validated.push(validate_sql_ident(c)?);
                    }
                    let prefix = if idx.unique { "uq" } else { "idx" };
                    let suffix = match idx.using {
                        Some("GIN") => "_gin",
                        _ => "",
                    };
                    let idx_name = format!("{prefix}_{tbl}_{}{suffix}", validated.join("_"));
                    let mut idx_sql = if matches!(idx.using, Some("GIN"))
                        && backend == DatabaseBackend::Postgres
                    {
                        format!(
                            "CREATE INDEX IF NOT EXISTS {idx_name} ON {tbl} USING GIN ({})",
                            validated.join(", ")
                        )
                    } else {
                        Self::create_index_sql(backend, idx.unique, &idx_name, tbl, &validated)
                    };
                    if let Some(ref wh) = idx.where_clause {
                        validate_ddl_expr(wh, "partial index WHERE")?;
                        if matches!(backend, DatabaseBackend::Postgres | DatabaseBackend::Sqlite) {
                            idx_sql.push_str(&format!(" WHERE ({wh})"));
                        }
                    }
                    stmts.push(idx_sql);
                }
                for ft_cols in &blueprint.fulltext_indexes {
                    if let Some(s) = Self::create_fulltext_index_sql(backend, tbl, ft_cols)? {
                        stmts.push(s);
                    }
                }
                Ok(stmts)
            }
            SchemaOp::Drop { table, if_exists } => {
                let tbl = validate_sql_ident(table)?;
                if *if_exists {
                    Ok(vec![format!("DROP TABLE IF EXISTS {tbl}")])
                } else {
                    Ok(vec![format!("DROP TABLE {tbl}")])
                }
            }
            SchemaOp::Rename { from, to } => {
                let f = validate_sql_ident(from)?;
                let t = validate_sql_ident(to)?;
                Ok(vec![format!("ALTER TABLE {f} RENAME TO {t}")])
            }
            SchemaOp::CreateRangePartition {
                parent,
                partition,
                from,
                to,
            } => {
                if backend != DatabaseBackend::Postgres {
                    return Err(SyathirError::Database(
                        "CreateRangePartition is only supported on PostgreSQL".into(),
                    ));
                }
                let p = validate_sql_ident(parent)?;
                let part = validate_sql_ident(partition)?;
                let f = from.replace('\'', "''");
                let t = to.replace('\'', "''");
                Ok(vec![format!(
                    "CREATE TABLE IF NOT EXISTS {part} PARTITION OF {p} FOR VALUES FROM ('{f}') TO ('{t}')"
                )])
            }
            SchemaOp::CreateMaterializedView { name, select_sql } => {
                if backend != DatabaseBackend::Postgres {
                    return Err(SyathirError::Database(
                        "CreateMaterializedView is only supported on PostgreSQL".into(),
                    ));
                }
                let v = validate_sql_ident(name)?;
                Ok(vec![format!(
                    "CREATE MATERIALIZED VIEW IF NOT EXISTS {v} AS {select_sql}"
                )])
            }
            SchemaOp::RefreshMaterializedView { name, concurrently } => {
                if backend != DatabaseBackend::Postgres {
                    return Err(SyathirError::Database(
                        "RefreshMaterializedView is only supported on PostgreSQL".into(),
                    ));
                }
                let v = validate_sql_ident(name)?;
                let conc = if *concurrently { "CONCURRENTLY " } else { "" };
                Ok(vec![format!("REFRESH MATERIALIZED VIEW {conc}{v}")])
            }
            SchemaOp::DropMaterializedView { name, if_exists } => {
                if backend != DatabaseBackend::Postgres {
                    return Err(SyathirError::Database(
                        "DropMaterializedView is only supported on PostgreSQL".into(),
                    ));
                }
                let v = validate_sql_ident(name)?;
                let ie = if *if_exists { "IF EXISTS " } else { "" };
                Ok(vec![format!("DROP MATERIALIZED VIEW {ie}{v}")])
            }
        }
    }

    fn create_index_sql(
        backend: DatabaseBackend,
        unique: bool,
        idx_name: &str,
        table: &str,
        cols: &[&str],
    ) -> String {
        let uq = if unique { "UNIQUE " } else { "" };
        match backend {
            DatabaseBackend::MySql => {
                format!(
                    "CREATE {uq}INDEX {idx_name} ON {table} ({})",
                    cols.join(", ")
                )
            }
            _ => format!(
                "CREATE {uq}INDEX IF NOT EXISTS {idx_name} ON {table} ({})",
                cols.join(", ")
            ),
        }
    }

    fn create_fulltext_index_sql(
        backend: DatabaseBackend,
        table: &str,
        cols: &[String],
    ) -> Result<Option<String>> {
        if cols.is_empty() {
            return Ok(None);
        }
        let mut validated = Vec::with_capacity(cols.len());
        for c in cols {
            validated.push(validate_sql_ident(c)?);
        }
        let idx_name = format!("fts_{table}_{}", validated.join("_"));
        match backend {
            DatabaseBackend::Postgres => {
                let expr = validated
                    .iter()
                    .map(|c| format!("coalesce({c}, '')"))
                    .collect::<Vec<_>>()
                    .join(" || ' ' || ");
                let fts_lang = crate::query_builder::types::configured_fts_language();
                Ok(Some(format!(
                    "CREATE INDEX IF NOT EXISTS {idx_name} ON {table} USING gin(to_tsvector('{fts_lang}', {expr}))"
                )))
            }
            DatabaseBackend::MySql => Ok(Some(format!(
                "CREATE FULLTEXT INDEX {idx_name} ON {table} ({})",
                validated.join(", ")
            ))),
            DatabaseBackend::Sqlite => Ok(None),
        }
    }

    pub async fn run<E: DbExec>(self, exec: &E) -> Result<()> {
        let conn = exec.as_query_conn();
        let backend = match conn {
            QueryConn::Db(c) => c.get_database_backend(),
            QueryConn::Tx(t) => t.get_database_backend(),
            QueryConn::Replicated(r) => r.primary().conn.get_database_backend(),
        };
        let statements = self.to_sql(backend)?;
        for sql in statements {
            let stmt = Statement::from_string(backend, sql);
            match conn {
                QueryConn::Db(c) => c.execute(stmt).await,
                QueryConn::Tx(t) => t.execute(stmt).await,
                QueryConn::Replicated(r) => {
                    r.mark_written();
                    r.write().conn.execute(stmt).await
                }
            }
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        }
        Ok(())
    }
}

pub struct Schema;

impl Schema {
    pub fn create(table: impl Into<String>, f: impl FnOnce(&mut Blueprint)) -> SchemaStatement {
        let mut blueprint = Blueprint::default();
        f(&mut blueprint);
        SchemaStatement {
            op: SchemaOp::Create {
                table: table.into(),
                blueprint,
            },
        }
    }

    pub fn table(table: impl Into<String>, f: impl FnOnce(&mut Blueprint)) -> SchemaStatement {
        let mut blueprint = Blueprint::default();
        f(&mut blueprint);
        SchemaStatement {
            op: SchemaOp::Alter {
                table: table.into(),
                blueprint,
            },
        }
    }

    pub fn drop(table: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::Drop {
                table: table.into(),
                if_exists: false,
            },
        }
    }

    pub fn drop_if_exists(table: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::Drop {
                table: table.into(),
                if_exists: true,
            },
        }
    }

    pub fn rename(from: impl Into<String>, to: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::Rename {
                from: from.into(),
                to: to.into(),
            },
        }
    }

    pub fn create_range_partition(
        parent: impl Into<String>,
        partition: impl Into<String>,
        from: impl Into<String>,
        to: impl Into<String>,
    ) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::CreateRangePartition {
                parent: parent.into(),
                partition: partition.into(),
                from: from.into(),
                to: to.into(),
            },
        }
    }

    pub fn create_materialized_view(
        name: impl Into<String>,
        select_sql: impl Into<String>,
    ) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::CreateMaterializedView {
                name: name.into(),
                select_sql: select_sql.into(),
            },
        }
    }

    pub fn refresh_materialized_view(
        name: impl Into<String>,
        concurrently: bool,
    ) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::RefreshMaterializedView {
                name: name.into(),
                concurrently,
            },
        }
    }

    pub fn drop_materialized_view(name: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::DropMaterializedView {
                name: name.into(),
                if_exists: true,
            },
        }
    }

    pub async fn has_table<E: DbExec>(exec: &E, table: &str) -> Result<bool> {
        let tbl = validate_sql_ident(table)?;
        let conn = exec.as_query_conn();
        let backend = match conn {
            QueryConn::Db(c) => c.get_database_backend(),
            QueryConn::Tx(t) => t.get_database_backend(),
            QueryConn::Replicated(r) => r.primary().conn.get_database_backend(),
        };
        let (sql, vals) = match backend {
            DatabaseBackend::Sqlite => (
                "SELECT 1 AS ok FROM sqlite_master WHERE type = 'table' AND name = ? LIMIT 1",
                vec![tbl.to_string().into()],
            ),
            DatabaseBackend::Postgres => (
                "SELECT 1 AS ok FROM information_schema.tables WHERE table_schema = current_schema() AND table_name = $1 LIMIT 1",
                vec![tbl.to_string().into()],
            ),
            DatabaseBackend::MySql => (
                "SELECT 1 AS ok FROM information_schema.tables WHERE table_schema = DATABASE() AND table_name = ? LIMIT 1",
                vec![tbl.to_string().into()],
            ),
        };
        let stmt = Statement::from_sql_and_values(backend, sql, vals);
        let row = match conn {
            QueryConn::Db(c) => c.query_one(stmt).await,
            QueryConn::Tx(t) => t.query_one(stmt).await,
            QueryConn::Replicated(r) => r.read().conn.query_one(stmt).await,
        }
        .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(row.is_some())
    }
}
