use serde::Deserialize;

use crate::clickhouse::client::ClickHouseClient;

/// `ClickHouseMigration` type for migrate.
#[derive(Debug, Clone)]
pub struct ClickHouseMigration {
    pub version: String,
    pub name: String,
    pub sql: String,
    pub down_sql: Option<String>,
}

impl ClickHouseMigration {
    pub fn new(
        version: impl Into<String>,
        name: impl Into<String>,
        sql: impl Into<String>,
    ) -> Self {
        Self {
            version: version.into(),
            name: name.into(),
            sql: sql.into(),
            down_sql: None,
        }
    }

    pub fn with_down(mut self, down_sql: impl Into<String>) -> Self {
        self.down_sql = Some(down_sql.into());
        self
    }
}

/// `ClickHouseMigrator` type for migrate.
pub struct ClickHouseMigrator {
    migrations: Vec<ClickHouseMigration>,
    table_name: String,
}

impl Default for ClickHouseMigrator {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Deserialize)]
struct AppliedVersionRow {
    version: String,
}

impl ClickHouseMigrator {
    pub fn new() -> Self {
        Self {
            migrations: Vec::new(),
            table_name: syathir_core::env_or(
                "CLICKHOUSE_MIGRATIONS_TABLE",
                "_syathir_ch_migrations",
            ),
        }
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table_name = table.into();
        self
    }

    pub fn register(mut self, migration: ClickHouseMigration) -> Self {
        self.migrations.push(migration);
        self
    }

    fn validated_table(&self) -> syathir_core::Result<String> {
        Ok(crate::validate_sql_ident(&self.table_name)?.to_string())
    }

    pub async fn ensure_table(&self, client: &ClickHouseClient) -> syathir_core::Result<()> {
        let table = self.validated_table()?;
        let ddl = format!(
            "CREATE TABLE IF NOT EXISTS {table} (\n\
            version String,\n\
            name String,\n\
            applied_at DateTime DEFAULT now()\n\
        ) ENGINE = MergeTree() ORDER BY version"
        );
        client.execute(&ddl, &[]).await
    }

    pub async fn applied_versions(
        &self,
        client: &ClickHouseClient,
    ) -> syathir_core::Result<Vec<String>> {
        let table = self.validated_table()?;
        self.ensure_table(client).await?;
        let rows: Vec<AppliedVersionRow> = client
            .query(
                &format!("SELECT version FROM {table} ORDER BY version ASC"),
                &[],
            )
            .await?;
        Ok(rows.into_iter().map(|r| r.version).collect())
    }

    pub async fn up(&self, client: &ClickHouseClient) -> syathir_core::Result<Vec<String>> {
        let table = self.validated_table()?;
        let applied = self.applied_versions(client).await?;
        let mut ran = Vec::new();
        for m in &self.migrations {
            if applied.iter().any(|v| v == &m.version) {
                continue;
            }
            client.execute(&m.sql, &[]).await?;
            client
                .execute(
                    &format!("INSERT INTO {table} (version, name) VALUES ({{version:String}}, {{name:String}})"),
                    &[("version", m.version.as_str()), ("name", m.name.as_str())],
                )
                .await?;
            ran.push(m.version.clone());
        }
        Ok(ran)
    }

    /// Roll back the last `steps` applied ClickHouse migrations that define `down_sql`.
    pub async fn down(
        &self,
        client: &ClickHouseClient,
        steps: usize,
    ) -> syathir_core::Result<Vec<String>> {
        if steps == 0 {
            return Ok(Vec::new());
        }
        let table = self.validated_table()?;
        let applied = self.applied_versions(client).await?;
        let mut rolled_back = Vec::new();
        for version in applied.into_iter().rev() {
            if rolled_back.len() >= steps {
                break;
            }
            let Some(m) = self.migrations.iter().find(|m| m.version == version) else {
                continue;
            };
            let Some(ref down_sql) = m.down_sql else {
                return Err(syathir_core::SyathirError::Config(format!(
                    "ClickHouse migration '{}' ({}) has no down_sql configured",
                    m.version, m.name
                )));
            };
            client.execute(down_sql, &[]).await?;
            client
                .execute(
                    &format!("ALTER TABLE {table} DELETE WHERE version = {{version:String}} SETTINGS mutations_sync = 1"),
                    &[("version", m.version.as_str())],
                )
                .await?;
            rolled_back.push(m.version.clone());
        }
        Ok(rolled_back)
    }
}
