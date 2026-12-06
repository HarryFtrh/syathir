//! Read/Write replica splitting connection manager with automatic statement routing.

pub mod db;
pub mod router;
pub mod traits;

pub use db::ReplicatedDb;
pub use router::{classify_statement, QueryIntent};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::driver::{ConnectionTrait, DatabaseBackend, Statement};

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn test_replicated_db_fallback_to_primary() {
        let primary = Db::memory().await.unwrap();
        let replicated = ReplicatedDb::new(primary.clone(), None);

        assert!(!replicated.has_replica());
        assert!(!replicated.is_sticky());
        assert_eq!(replicated.read().backend(), replicated.write().backend());
        replicated.ping().await.unwrap();
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn test_replicated_db_with_separate_replica() {
        let primary = Db::memory().await.unwrap();
        let replica = Db::memory().await.unwrap();
        let replicated = ReplicatedDb::new(primary, Some(replica));

        assert!(replicated.has_replica());
        assert!(!replicated.is_sticky());
        replicated.ping().await.unwrap();
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn test_automatic_sticky_read_after_write() {
        let primary = Db::memory().await.unwrap();
        let replica = Db::memory().await.unwrap();
        let replicated = ReplicatedDb::new(primary, Some(replica));

        // Initial state: not sticky
        assert!(!replicated.is_sticky());

        // 1. Read query via ConnectionTrait does not trigger sticky
        let select_stmt =
            Statement::from_string(DatabaseBackend::Sqlite, "SELECT 1".to_string());
        let _ = replicated.query_all(select_stmt).await;
        assert!(!replicated.is_sticky());

        // 2. Write query via ConnectionTrait automatically triggers sticky!
        let insert_stmt = Statement::from_string(
            DatabaseBackend::Sqlite,
            "CREATE TABLE dummy (id INTEGER PRIMARY KEY)".to_string(),
        );
        let _ = replicated.execute(insert_stmt).await;
        assert!(replicated.is_sticky());

        // 3. Reset sticky flag
        replicated.reset_sticky();
        assert!(!replicated.is_sticky());

        // 4. Request-scoped instance maintains independent sticky isolation
        let req_a = replicated.scoped();
        let req_b = replicated.scoped();
        assert!(!req_a.is_sticky());
        assert!(!req_b.is_sticky());

        req_a.mark_written();
        assert!(req_a.is_sticky());
        assert!(!req_b.is_sticky()); // req_b remains untouched!
    }
}
