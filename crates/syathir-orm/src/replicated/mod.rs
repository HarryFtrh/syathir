pub mod db;
pub mod router;
pub mod traits;

pub use db::ReplicatedDb;
pub use router::{classify_statement, QueryIntent};

#[cfg(all(test, feature = "sqlite"))]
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

        assert!(!replicated.is_sticky());

        let select_stmt = Statement::from_string(DatabaseBackend::Sqlite, "SELECT 1".to_string());
        let _ = replicated.query_all(select_stmt).await;
        assert!(!replicated.is_sticky());

        let insert_stmt = Statement::from_string(
            DatabaseBackend::Sqlite,
            "CREATE TABLE dummy (id INTEGER PRIMARY KEY)".to_string(),
        );
        let _ = replicated.execute(insert_stmt).await;
        assert!(replicated.is_sticky());

        replicated.reset_sticky();
        assert!(!replicated.is_sticky());

        let req_a = replicated.scoped();
        let req_b = replicated.scoped();
        assert!(!req_a.is_sticky());
        assert!(!req_b.is_sticky());

        req_a.mark_written();
        assert!(req_a.is_sticky());
        assert!(!req_b.is_sticky());
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn test_clone_shares_sticky_primary_read_after_write() {
        let primary = Db::memory().await.unwrap();
        let replica = Db::memory().await.unwrap();

        primary
            .conn
            .execute_unprepared("CREATE TABLE items (id INTEGER PRIMARY KEY, val TEXT NOT NULL)")
            .await
            .unwrap();
        replica
            .conn
            .execute_unprepared("CREATE TABLE items (id INTEGER PRIMARY KEY, val TEXT NOT NULL)")
            .await
            .unwrap();

        let replicated = ReplicatedDb::new(primary, Some(replica));
        let cloned = replicated.clone();
        assert!(!replicated.is_sticky());
        assert!(!cloned.is_sticky());

        replicated
            .execute(Statement::from_string(
                DatabaseBackend::Sqlite,
                "INSERT INTO items (id, val) VALUES (1, 'fresh-on-primary')".to_string(),
            ))
            .await
            .unwrap();

        assert!(replicated.is_sticky());
        assert!(
            cloned.is_sticky(),
            "Clone must share sticky_primary for read-after-write consistency"
        );

        let row = cloned
            .query_one(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT val FROM items WHERE id = 1".to_string(),
            ))
            .await
            .unwrap()
            .expect("row written via original handle must be visible via clone");
        assert_eq!(
            row.try_get::<String>("", "val").unwrap(),
            "fresh-on-primary"
        );

        // scoped() remains isolated with a fresh sticky flag.
        let isolated = replicated.scoped();
        assert!(!isolated.is_sticky());
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn test_query_with_fallback_only_retries_transient_errors() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use syathir_core::SyathirError;

        let primary = Db::memory().await.unwrap();
        let replica = Db::memory().await.unwrap();
        let replicated = ReplicatedDb::new(primary, Some(replica));

        // Transient connection error fails over from replica to primary.
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();
        let ok = replicated
            .query_with_fallback(move |_db| {
                let c = calls_c.clone();
                async move {
                    if c.fetch_add(1, Ordering::SeqCst) == 0 {
                        Err(SyathirError::Database("connection refused".into()))
                    } else {
                        Ok("from-primary")
                    }
                }
            })
            .await
            .unwrap();
        assert_eq!(ok, "from-primary");
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // Non-transient SQL / Internal / Validation errors must NOT fail over.
        let non_transient: [fn() -> SyathirError; 3] = [
            || SyathirError::Database("syntax error near FROM".into()),
            || SyathirError::Internal("bug".into()),
            || SyathirError::Validation("bad input".into()),
        ];
        for err_fn in non_transient {
            let tries = Arc::new(AtomicUsize::new(0));
            let tries_c = tries.clone();
            let res: syathir_core::Result<()> = replicated
                .query_with_fallback(move |_db| {
                    let t = tries_c.clone();
                    async move {
                        t.fetch_add(1, Ordering::SeqCst);
                        Err(err_fn())
                    }
                })
                .await;
            assert!(res.is_err());
            assert_eq!(tries.load(Ordering::SeqCst), 1);
        }
    }
}
