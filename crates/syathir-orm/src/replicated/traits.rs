//! SeaORM ConnectionTrait implementation for automatic statement routing.

use async_trait::async_trait;
use crate::driver::{ConnectionTrait, DatabaseBackend, DbErr, ExecResult, QueryResult, Statement};

use crate::replicated::db::ReplicatedDb;
use crate::replicated::router::{classify_statement, QueryIntent};

/// Only fall back from replica to primary on transport/connection/pool errors,
/// NOT on SQL syntax, constraint, permission, or query timeout errors (prevents blind primary DoS).
fn is_replica_connectivity_error(err: &DbErr) -> bool {
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("connection")
        || msg.contains("broken pipe")
        || msg.contains("eof")
        || msg.contains("refused")
        || msg.contains("reset by peer")
        || msg.contains("pool")
        || msg.contains("closed")
        || msg.contains("unreachable")
}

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
                Err(err) if is_replica_connectivity_error(&err) => {
                    tracing::warn!(error = %err, "Read replica connection error; falling back to primary");
                    self.primary.conn.execute(stmt).await
                }
                Err(err) => Err(err),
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
                Err(err) if is_replica_connectivity_error(&err) => {
                    tracing::warn!(error = %err, "Read replica connection error; falling back to primary");
                    self.primary.conn.execute_unprepared(sql).await
                }
                Err(err) => Err(err),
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
                Err(err) if is_replica_connectivity_error(&err) => {
                    tracing::warn!(error = %err, "Read replica connection error; falling back to primary");
                    self.primary.conn.query_one(stmt).await
                }
                Err(err) => Err(err),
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
                Err(err) if is_replica_connectivity_error(&err) => {
                    tracing::warn!(error = %err, "Read replica connection error; falling back to primary");
                    self.primary.conn.query_all(stmt).await
                }
                Err(err) => Err(err),
            }
        } else {
            self.primary.conn.query_all(stmt).await
        }
    }
}
