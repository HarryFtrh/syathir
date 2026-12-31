use syathir_core::Result;
#[cfg(feature = "mysql")]
use syathir_core::SyathirError;

#[cfg(any(feature = "postgres", feature = "mysql"))]
use super::db_err;
use crate::db::Db;

pub(super) async fn migrator_lock_key_async(table_name: &str) -> i64 {
    let key = format!("syathir_migrate:{table_name}");
    crate::fnv1a_i64(&key)
}

enum MigrationLockInner {
    #[cfg(feature = "postgres")]
    Postgres(sqlx::pool::PoolConnection<sqlx::Postgres>, i64),
    #[cfg(feature = "mysql")]
    MySql(sqlx::pool::PoolConnection<sqlx::MySql>, String),
    None,
}

/// Cancel-safe RAII guard for a database migration advisory lock.
///
/// On normal completion, call [`Self::release`] to unlock explicitly before
/// returning the connection to the pool. If dropped early (future cancellation
/// or panic), `Drop` spawns an async unlock task on the current Tokio runtime
/// (or detaches the connection if no runtime is active) so the session lock is
/// never leaked back into the connection pool.
pub(crate) struct MigrationLock {
    inner: Option<MigrationLockInner>,
}

impl MigrationLock {
    pub(crate) async fn release(mut self) {
        match self.inner.as_mut() {
            #[cfg(feature = "postgres")]
            Some(MigrationLockInner::Postgres(c, key)) => {
                let key = *key;
                let res = sqlx::query("SELECT pg_advisory_unlock($1)")
                    .bind(key)
                    .execute(&mut **c)
                    .await;
                if let Some(MigrationLockInner::Postgres(c, _)) = self.inner.take() {
                    if let Err(err) = res {
                        tracing::warn!(
                            key,
                            error = %err,
                            "Failed to release PostgreSQL migration advisory lock; detaching and closing connection"
                        );
                        let raw = c.detach();
                        let _ = sqlx::Connection::close(raw).await;
                    }
                }
            }
            #[cfg(feature = "mysql")]
            Some(MigrationLockInner::MySql(c, lock_name)) => {
                let lock_name = lock_name.clone();
                let res = sqlx::query("SELECT RELEASE_LOCK(?)")
                    .bind(&lock_name)
                    .execute(&mut **c)
                    .await;
                if let Some(MigrationLockInner::MySql(c, _)) = self.inner.take() {
                    if let Err(err) = res {
                        tracing::warn!(
                            error = %err,
                            lock_name = %lock_name,
                            "Failed to release MySQL migration advisory lock; detaching and closing connection"
                        );
                        let raw = c.detach();
                        let _ = sqlx::Connection::close(raw).await;
                    }
                }
            }
            Some(MigrationLockInner::None) | None => {
                let _ = self.inner.take();
            }
        }
    }
}

impl Drop for MigrationLock {
    fn drop(&mut self) {
        let Some(inner) = self.inner.take() else {
            return;
        };
        match inner {
            #[cfg(feature = "postgres")]
            MigrationLockInner::Postgres(mut c, key) => {
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        if let Err(err) = sqlx::query("SELECT pg_advisory_unlock($1)")
                            .bind(key)
                            .execute(&mut *c)
                            .await
                        {
                            tracing::warn!(
                                key,
                                error = %err,
                                "Failed to release PostgreSQL migration advisory lock during drop cleanup; detaching and closing connection"
                            );
                            let raw = c.detach();
                            let _ = sqlx::Connection::close(raw).await;
                        }
                    });
                } else {
                    let _ = c.detach();
                }
            }
            #[cfg(feature = "mysql")]
            MigrationLockInner::MySql(mut c, lock_name) => {
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        if let Err(err) = sqlx::query("SELECT RELEASE_LOCK(?)")
                            .bind(&lock_name)
                            .execute(&mut *c)
                            .await
                        {
                            tracing::warn!(
                                error = %err,
                                lock_name = %lock_name,
                                "Failed to release MySQL migration advisory lock during drop cleanup; detaching and closing connection"
                            );
                            let raw = c.detach();
                            let _ = sqlx::Connection::close(raw).await;
                        }
                    });
                } else {
                    let _ = c.detach();
                }
            }
            MigrationLockInner::None => {}
        }
    }
}

pub(crate) async fn acquire_migration_lock(db: &Db, key: i64) -> Result<MigrationLock> {
    #[cfg(feature = "postgres")]
    if let Some(pool) = db.conn.as_pg_pool() {
        if pool.options().get_max_connections() <= 1 {
            tracing::warn!(
                max_connections = pool.options().get_max_connections(),
                "Skipping dedicated PostgreSQL migration advisory-lock connection because pool max_connections <= 1 would deadlock; configure max_connections >= 2 for concurrent migration locking"
            );
            return Ok(MigrationLock {
                inner: Some(MigrationLockInner::None),
            });
        }
        let conn = pool.acquire().await.map_err(db_err)?;
        let mut guard = MigrationLock {
            inner: Some(MigrationLockInner::Postgres(conn, key)),
        };
        if let Some(MigrationLockInner::Postgres(ref mut conn, key)) = guard.inner {
            sqlx::query("SELECT pg_advisory_lock($1)")
                .bind(key)
                .execute(&mut **conn)
                .await
                .map_err(db_err)?;
        }
        return Ok(guard);
    }

    #[cfg(feature = "mysql")]
    if let Some(pool) = db.conn.as_mysql_pool() {
        if pool.options().get_max_connections() <= 1 {
            tracing::warn!(
                max_connections = pool.options().get_max_connections(),
                "Skipping dedicated MySQL migration advisory-lock connection because pool max_connections <= 1 would deadlock; configure max_connections >= 2 for concurrent migration locking"
            );
            return Ok(MigrationLock {
                inner: Some(MigrationLockInner::None),
            });
        }
        let conn = pool.acquire().await.map_err(db_err)?;
        let lock_name = format!("syathir_migrate_{:016x}", key as u64);
        let mut guard = MigrationLock {
            inner: Some(MigrationLockInner::MySql(conn, lock_name.clone())),
        };
        let acquired: Option<i32> =
            if let Some(MigrationLockInner::MySql(ref mut conn, ref name)) = guard.inner {
                sqlx::query_scalar("SELECT GET_LOCK(?, 30)")
                    .bind(name)
                    .fetch_one(&mut **conn)
                    .await
                    .map_err(db_err)?
            } else {
                None
            };
        if acquired != Some(1) {
            let _ = guard.inner.take();
            return Err(SyathirError::Database(format!(
                "Failed to acquire MySQL migration advisory lock `{lock_name}` within timeout"
            )));
        }
        return Ok(guard);
    }

    let _ = (db, key);
    Ok(MigrationLock {
        inner: Some(MigrationLockInner::None),
    })
}
