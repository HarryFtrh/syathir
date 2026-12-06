//! SeaORM ConnectionTrait implementation for automatic statement routing.

use async_trait::async_trait;
use crate::driver::{ConnectionTrait, DatabaseBackend, DbErr, ExecResult, QueryResult, Statement};

use crate::replicated::db::ReplicatedDb;
use crate::replicated::router::{classify_statement, QueryIntent};

#[async_trait]
impl ConnectionTrait for ReplicatedDb {
    fn get_database_backend(&self) -> DatabaseBackend {
        self.primary.conn.get_database_backend()
    }

    async fn execute(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr> {
        let intent = classify_statement(&stmt.sql);
        if intent == QueryIntent::Write {
            self.mark_written();
            self.primary.conn.execute(stmt).await
        } else if self.is_sticky() {
            self.primary.conn.execute(stmt).await
        } else if let Some(ref replica) = self.replica {
            match replica.conn.execute(stmt.clone()).await {
                Ok(res) => Ok(res),
                Err(err) => {
                    tracing::warn!(error = %err, "Read replica execute failed; falling back to primary");
                    self.primary.conn.execute(stmt).await
                }
            }
        } else {
            self.primary.conn.execute(stmt).await
        }
    }

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr> {
        let intent = classify_statement(sql);
        if intent == QueryIntent::Write {
            self.mark_written();
            self.primary.conn.execute_unprepared(sql).await
        } else if self.is_sticky() {
            self.primary.conn.execute_unprepared(sql).await
        } else if let Some(ref replica) = self.replica {
            match replica.conn.execute_unprepared(sql).await {
                Ok(res) => Ok(res),
                Err(err) => {
                    tracing::warn!(error = %err, "Read replica execute_unprepared failed; falling back to primary");
                    self.primary.conn.execute_unprepared(sql).await
                }
            }
        } else {
            self.primary.conn.execute_unprepared(sql).await
        }
    }

    async fn query_one(&self, stmt: Statement) -> std::result::Result<Option<QueryResult>, DbErr> {
        let intent = classify_statement(&stmt.sql);
        if intent == QueryIntent::Write || self.is_sticky() {
            if intent == QueryIntent::Write {
                self.mark_written();
            }
            self.primary.conn.query_one(stmt).await
        } else if let Some(ref replica) = self.replica {
            match replica.conn.query_one(stmt.clone()).await {
                Ok(res) => Ok(res),
                Err(err) => {
                    tracing::warn!(error = %err, "Read replica query_one failed; falling back to primary");
                    self.primary.conn.query_one(stmt).await
                }
            }
        } else {
            self.primary.conn.query_one(stmt).await
        }
    }

    async fn query_all(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr> {
        let intent = classify_statement(&stmt.sql);
        if intent == QueryIntent::Write || self.is_sticky() {
            if intent == QueryIntent::Write {
                self.mark_written();
            }
            self.primary.conn.query_all(stmt).await
        } else if let Some(ref replica) = self.replica {
            match replica.conn.query_all(stmt.clone()).await {
                Ok(res) => Ok(res),
                Err(err) => {
                    tracing::warn!(error = %err, "Read replica query_all failed; falling back to primary");
                    self.primary.conn.query_all(stmt).await
                }
            }
        } else {
            self.primary.conn.query_all(stmt).await
        }
    }
}
