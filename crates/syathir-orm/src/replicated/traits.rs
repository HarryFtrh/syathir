use async_trait::async_trait;
use crate::driver::{ConnectionTrait, DatabaseBackend, DbErr, ExecResult, QueryResult, Statement};

use crate::replicated::db::ReplicatedDb;
use crate::replicated::router::{classify_statement, QueryIntent};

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

macro_rules! route_replicated {
    ($self:expr, $sql:expr, $method:ident, $arg:expr) => {{
        let intent = classify_statement($sql);
        if intent == QueryIntent::Write || $self.is_sticky() {
            if intent == QueryIntent::Write {
                $self.mark_written();
            }
            $self.primary.conn.$method($arg).await
        } else if $self.has_replica() {
            let replica = $self.read();
            match replica.conn.$method($arg.clone()).await {
                Ok(res) => Ok(res),
                Err(err) if is_replica_connectivity_error(&err) => {
                    tracing::warn!(error = %err, "Read replica connection error; falling back to primary");
                    $self.primary.conn.$method($arg).await
                }
                Err(err) => Err(err),
            }
        } else {
            $self.primary.conn.$method($arg).await
        }
    }};
}

#[async_trait]
impl ConnectionTrait for ReplicatedDb {
    fn get_database_backend(&self) -> DatabaseBackend {
        self.primary.conn.get_database_backend()
    }

    async fn execute(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr> {
        let sql = stmt.sql.clone();
        route_replicated!(self, &sql, execute, stmt)
    }

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr> {
        route_replicated!(self, sql, execute_unprepared, sql)
    }

    async fn query_one(&self, stmt: Statement) -> std::result::Result<Option<QueryResult>, DbErr> {
        let sql = stmt.sql.clone();
        route_replicated!(self, &sql, query_one, stmt)
    }

    async fn query_all(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr> {
        let sql = stmt.sql.clone();
        route_replicated!(self, &sql, query_all, stmt)
    }
}
