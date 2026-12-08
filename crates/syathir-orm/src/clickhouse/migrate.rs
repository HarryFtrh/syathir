use serde::Deserialize;

use crate::clickhouse::client::ClickHouseClient;

#[derive(Debug, Clone)]
pub struct ClickHouseMigration {
    pub version: String,
    pub name: String,
    pub sql: String,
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
        }
    }
}

pub struct ClickHouseMigrator {
    migrations: Vec<ClickHouseMigration>,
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
        }
    }

    pub fn register(mut self, migration: ClickHouseMigration) -> Self {
        self.migrations.push(migration);
        self
    }

    pub async fn ensure_table(&self, client: &ClickHouseClient) -> syathir_core::Result<()> {
        let ddl = "CREATE TABLE IF NOT EXISTS _syathir_ch_migrations (\n\
            version String,\n\
            name String,\n\
            applied_at DateTime DEFAULT now()\n\
        ) ENGINE = MergeTree() ORDER BY version";
        client.execute(ddl, &[]).await
    }

    pub async fn applied_versions(
        &self,
        client: &ClickHouseClient,
    ) -> syathir_core::Result<Vec<String>> {
        self.ensure_table(client).await?;
        let rows: Vec<AppliedVersionRow> = client
            .query(
                "SELECT version FROM _syathir_ch_migrations ORDER BY version ASC",
                &[],
            )
            .await?;
        Ok(rows.into_iter().map(|r| r.version).collect())
    }

    pub async fn up(&self, client: &ClickHouseClient) -> syathir_core::Result<Vec<String>> {
        let applied = self.applied_versions(client).await?;
        let mut ran = Vec::new();
        for m in &self.migrations {
            if applied.iter().any(|v| v == &m.version) {
                continue;
            }
            client.execute(&m.sql, &[]).await?;
            client
                .execute(
                    "INSERT INTO _syathir_ch_migrations (version, name) VALUES ({version:String}, {name:String})",
                    &[("version", m.version.as_str()), ("name", m.name.as_str())],
                )
                .await?;
            ran.push(m.version.clone());
        }
        Ok(ran)
    }
}
