use super::*;

/// `UserTotpState` type for store.
#[derive(Clone)]
pub struct UserTotpState {
    pub secret_base32: String,
    pub enabled: bool,
    pub recovery_codes: Vec<String>,
}

impl std::fmt::Debug for UserTotpState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserTotpState")
            .field("secret_base32", &"[REDACTED]")
            .field("enabled", &self.enabled)
            .field("recovery_codes_count", &self.recovery_codes.len())
            .finish()
    }
}

/// Trait defining `TotpStore` behavior for store.
#[async_trait::async_trait]
pub trait TotpStore: Send + Sync {
    async fn save(&self, user_id: i64, state: UserTotpState) -> Result<()>;
    async fn load(&self, user_id: i64) -> Result<Option<UserTotpState>>;
    async fn delete(&self, user_id: i64) -> Result<bool>;

    /// Atomically verify a TOTP code and record its matched time-step in the store so
    /// replay protection works across multi-node / multi-pod deployments and restarts.
    async fn verify_and_record_totp(&self, user_id: i64, code: &str) -> Result<bool> {
        let Some(state) = self.load(user_id).await? else {
            return Ok(false);
        };
        let totp = Totp::new(&state.secret_base32)?;
        Ok(totp.verify(code))
    }

    /// Atomically verify and consume a single-use recovery code.
    /// Returns `Ok(true)` if the code matched and was atomically removed, `Ok(false)` otherwise.
    async fn consume_recovery_code(&self, user_id: i64, code: &str) -> Result<bool> {
        let Some(mut state) = self.load(user_id).await? else {
            return Ok(false);
        };
        if !state.enabled {
            return Ok(false);
        }
        if RecoveryCodeSet::verify_and_consume(&mut state.recovery_codes, code) {
            self.save(user_id, state).await?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

#[derive(Default)]
struct MemoryTotpInner {
    entries: std::collections::HashMap<i64, UserTotpState>,
    last_steps: std::collections::HashMap<i64, u64>,
}

/// Storage or driver implementation `MemoryTotpStore` for store.
#[derive(Clone, Default)]
pub struct MemoryTotpStore {
    inner: std::sync::Arc<tokio::sync::RwLock<MemoryTotpInner>>,
}

impl MemoryTotpStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait::async_trait]
impl TotpStore for MemoryTotpStore {
    async fn save(&self, user_id: i64, state: UserTotpState) -> Result<()> {
        let mut inner = self.inner.write().await;
        let secret_changed = inner
            .entries
            .get(&user_id)
            .is_some_and(|prev| prev.secret_base32 != state.secret_base32);
        inner.entries.insert(user_id, state);
        if secret_changed {
            inner.last_steps.remove(&user_id);
        }
        Ok(())
    }

    async fn load(&self, user_id: i64) -> Result<Option<UserTotpState>> {
        Ok(self.inner.read().await.entries.get(&user_id).cloned())
    }

    async fn delete(&self, user_id: i64) -> Result<bool> {
        let mut inner = self.inner.write().await;
        inner.last_steps.remove(&user_id);
        Ok(inner.entries.remove(&user_id).is_some())
    }

    async fn verify_and_record_totp(&self, user_id: i64, code: &str) -> Result<bool> {
        let mut inner = self.inner.write().await;
        let Some(state) = inner.entries.get(&user_id) else {
            return Ok(false);
        };
        let totp = Totp::new(&state.secret_base32)?;
        let prev = inner.last_steps.get(&user_id).copied();
        if let Some(matched) = totp.verify_with_external_step(code, prev) {
            inner.last_steps.insert(user_id, matched);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn consume_recovery_code(&self, user_id: i64, code: &str) -> Result<bool> {
        let mut inner = self.inner.write().await;
        let Some(state) = inner.entries.get_mut(&user_id) else {
            return Ok(false);
        };
        if !state.enabled {
            return Ok(false);
        }
        Ok(RecoveryCodeSet::verify_and_consume(
            &mut state.recovery_codes,
            code,
        ))
    }
}

/// Persistent SQL-backed `TotpStore` (PostgreSQL, MySQL, SQLite) so 2FA secrets and recovery
/// codes survive restarts and work across multi-pod deployments.
#[cfg(feature = "database")]
#[derive(Clone)]
pub struct DatabaseTotpStore {
    db: syathir_orm::DatabaseConnection,
    table: String,
}

#[cfg(feature = "database")]
impl DatabaseTotpStore {
    pub const DEFAULT_TABLE: &'static str = "user_totp";

    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db,
            table: Self::DEFAULT_TABLE.to_string(),
        }
    }

    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table = table.into();
        self
    }

    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::{ConnectionTrait, DatabaseBackend, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let backend = self.db.get_database_backend();
        let sql = match backend {
            DatabaseBackend::Postgres => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    user_id BIGINT PRIMARY KEY,
                    secret_base32 TEXT NOT NULL,
                    enabled BOOLEAN NOT NULL DEFAULT FALSE,
                    recovery_codes TEXT NOT NULL DEFAULT '[]',
                    last_verified_step BIGINT
                )"
            ),
            DatabaseBackend::MySql => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    user_id BIGINT PRIMARY KEY,
                    secret_base32 VARCHAR(255) NOT NULL,
                    enabled BOOLEAN NOT NULL DEFAULT FALSE,
                    recovery_codes TEXT NOT NULL,
                    last_verified_step BIGINT
                )"
            ),
            DatabaseBackend::Sqlite => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    user_id INTEGER PRIMARY KEY,
                    secret_base32 TEXT NOT NULL,
                    enabled INTEGER NOT NULL DEFAULT 0,
                    recovery_codes TEXT NOT NULL DEFAULT '[]',
                    last_verified_step INTEGER
                )"
            ),
        };
        self.db
            .execute(Statement::from_string(backend, sql))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to create {table} table: {e}")))?;
        // Best-effort migration for pre-existing tables missing `last_verified_step`.
        let alter_sql = format!("ALTER TABLE {table} ADD COLUMN last_verified_step BIGINT");
        let _ = self
            .db
            .execute(Statement::from_string(backend, alter_sql))
            .await;
        Ok(())
    }
}

#[cfg(feature = "database")]
pub(super) const TOTP_ENC_PREFIX_V1: &str = "enc:v1:";
#[cfg(feature = "database")]
pub(super) const TOTP_ENC_PREFIX_V2: &str = "enc:v2:";

#[cfg(feature = "database")]
fn totp_aad(user_id: i64) -> String {
    format!("syathir:totp:v2:user:{user_id}")
}

#[cfg(feature = "database")]
pub(super) fn encrypt_totp_secret(user_id: i64, secret_base32: &str) -> Result<String> {
    use aes_gcm::{
        aead::{Aead, KeyInit, Payload},
        Aes256Gcm, Nonce,
    };
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine};

    let ring = syathir_core::DomainKeyRing::resolve(
        syathir_core::KeyDomain::Auth,
        "syathir-dev-totp-secret-key",
    )?;
    let cipher = Aes256Gcm::new_from_slice(ring.primary_bytes())
        .map_err(|e| SyathirError::Internal(format!("TOTP cipher init failed: {e}")))?;
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| SyathirError::Internal(format!("TOTP nonce CSPRNG failed: {e}")))?;
    let nonce = Nonce::from(nonce_bytes);
    let aad = totp_aad(user_id);
    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: secret_base32.as_bytes(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|e| SyathirError::Internal(format!("TOTP secret encryption failed: {e}")))?;
    let mut payload = Vec::with_capacity(12 + ciphertext.len());
    payload.extend_from_slice(&nonce_bytes);
    payload.extend_from_slice(&ciphertext);
    Ok(format!("{TOTP_ENC_PREFIX_V2}{}", BASE64.encode(payload)))
}

#[cfg(feature = "database")]
pub(super) fn decrypt_totp_secret(user_id: i64, stored: &str) -> Result<String> {
    let (encoded, use_aad) = if let Some(enc) = stored.strip_prefix(TOTP_ENC_PREFIX_V2) {
        (enc, true)
    } else if let Some(enc) = stored.strip_prefix(TOTP_ENC_PREFIX_V1) {
        (enc, false)
    } else {
        // Legacy plaintext row compatibility.
        return Ok(stored.to_string());
    };
    use aes_gcm::{
        aead::{Aead, KeyInit, Payload},
        Aes256Gcm, Nonce,
    };
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine};

    let raw = BASE64
        .decode(encoded.trim())
        .map_err(|_| SyathirError::Internal("Corrupted encrypted TOTP secret".into()))?;
    if raw.len() < 12 + 16 {
        return Err(SyathirError::Internal(
            "Truncated encrypted TOTP secret".into(),
        ));
    }
    let (nonce_bytes, ciphertext) = raw.split_at(12);
    let nonce = Nonce::try_from(nonce_bytes)
        .map_err(|_| SyathirError::Internal("Invalid TOTP secret nonce".into()))?;
    let ring = syathir_core::DomainKeyRing::resolve(
        syathir_core::KeyDomain::Auth,
        "syathir-dev-totp-secret-key",
    )?;
    let aad = totp_aad(user_id);
    for key in ring.all_keys() {
        if let Ok(cipher) = Aes256Gcm::new_from_slice(key) {
            let decrypted = if use_aad {
                cipher.decrypt(
                    &nonce,
                    Payload {
                        msg: ciphertext,
                        aad: aad.as_bytes(),
                    },
                )
            } else {
                cipher.decrypt(&nonce, ciphertext)
            };
            if let Ok(plain) = decrypted {
                return String::from_utf8(plain).map_err(|_| {
                    SyathirError::Internal("Decrypted TOTP secret is not valid UTF-8".into())
                });
            }
        }
    }
    Err(SyathirError::Internal(
        "Failed to decrypt TOTP secret with current or previous auth keys".into(),
    ))
}

#[cfg(feature = "database")]
#[async_trait::async_trait]
impl TotpStore for DatabaseTotpStore {
    async fn save(&self, user_id: i64, state: UserTotpState) -> Result<()> {
        use syathir_orm::{ConnectionTrait, DatabaseBackend, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let backend = self.db.get_database_backend();
        let sel_raw = format!("SELECT secret_base32 FROM {table} WHERE user_id = ? LIMIT 1");
        let sel_sql = syathir_orm::rewrite_placeholders(backend, &sel_raw);
        let existing_unchanged = match self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                sel_sql.as_ref(),
                [user_id.into()],
            ))
            .await
        {
            Ok(Some(row)) => row.try_get::<String>("", "secret_base32").ok().filter(|s| {
                s.starts_with(TOTP_ENC_PREFIX_V2)
                    && decrypt_totp_secret(user_id, s).ok().as_deref()
                        == Some(state.secret_base32.as_str())
            }),
            _ => None,
        };
        let encrypted_secret = match existing_unchanged {
            Some(existing) => existing,
            None => encrypt_totp_secret(user_id, &state.secret_base32)?,
        };
        let codes_json = serde_json::to_string(&state.recovery_codes)
            .map_err(|e| SyathirError::Internal(format!("TOTP recovery_codes encode: {e}")))?;
        let sql = match backend {
            DatabaseBackend::Postgres => format!(
                "INSERT INTO {table} (user_id, secret_base32, enabled, recovery_codes) VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (user_id) DO UPDATE SET \
                 last_verified_step = CASE WHEN {table}.secret_base32 <> EXCLUDED.secret_base32 THEN NULL ELSE {table}.last_verified_step END, \
                 secret_base32 = EXCLUDED.secret_base32, enabled = EXCLUDED.enabled, recovery_codes = EXCLUDED.recovery_codes"
            ),
            DatabaseBackend::MySql => format!(
                "INSERT INTO {table} (user_id, secret_base32, enabled, recovery_codes) VALUES (?, ?, ?, ?) \
                 ON DUPLICATE KEY UPDATE \
                 last_verified_step = CASE WHEN secret_base32 <> VALUES(secret_base32) THEN NULL ELSE last_verified_step END, \
                 secret_base32 = VALUES(secret_base32), enabled = VALUES(enabled), recovery_codes = VALUES(recovery_codes)"
            ),
            DatabaseBackend::Sqlite => format!(
                "INSERT INTO {table} (user_id, secret_base32, enabled, recovery_codes) VALUES (?, ?, ?, ?) \
                 ON CONFLICT (user_id) DO UPDATE SET \
                 last_verified_step = CASE WHEN {table}.secret_base32 <> excluded.secret_base32 THEN NULL ELSE {table}.last_verified_step END, \
                 secret_base32 = excluded.secret_base32, enabled = excluded.enabled, recovery_codes = excluded.recovery_codes"
            ),
        };
        let enabled_val: syathir_orm::Value = if backend == DatabaseBackend::Sqlite {
            i64::from(state.enabled).into()
        } else {
            state.enabled.into()
        };
        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [
                    user_id.into(),
                    encrypted_secret.into(),
                    enabled_val,
                    codes_json.into(),
                ],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("DatabaseTotpStore save error: {e}")))?;
        Ok(())
    }

    async fn load(&self, user_id: i64) -> Result<Option<UserTotpState>> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let backend = self.db.get_database_backend();
        let raw = format!(
            "SELECT secret_base32, enabled, recovery_codes FROM {table} WHERE user_id = ? LIMIT 1"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);
        let Some(row) = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [user_id.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("DatabaseTotpStore load error: {e}")))?
        else {
            return Ok(None);
        };
        let stored_secret: String = row
            .try_get("", "secret_base32")
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let secret_base32 = decrypt_totp_secret(user_id, &stored_secret)?;
        let enabled = row
            .try_get::<bool>("", "enabled")
            .or_else(|_| row.try_get::<i64>("", "enabled").map(|v| v != 0))
            .or_else(|_| row.try_get::<i32>("", "enabled").map(|v| v != 0))
            .or_else(|_| row.try_get::<i16>("", "enabled").map(|v| v != 0))
            .or_else(|_| row.try_get::<i8>("", "enabled").map(|v| v != 0))
            .map_err(|e| {
                SyathirError::Database(format!("DatabaseTotpStore load enabled decode error: {e}"))
            })?;
        let codes_raw: String = row
            .try_get("", "recovery_codes")
            .unwrap_or_else(|_| "[]".into());
        let recovery_codes: Vec<String> = serde_json::from_str(&codes_raw).unwrap_or_default();
        Ok(Some(UserTotpState {
            secret_base32,
            enabled,
            recovery_codes,
        }))
    }

    async fn delete(&self, user_id: i64) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let backend = self.db.get_database_backend();
        let raw = format!("DELETE FROM {table} WHERE user_id = ?");
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [user_id.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("DatabaseTotpStore delete error: {e}")))?;
        Ok(res.rows_affected() > 0)
    }

    async fn verify_and_record_totp(&self, user_id: i64, code: &str) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let backend = self.db.get_database_backend();
        let sel_raw = format!(
            "SELECT secret_base32, last_verified_step FROM {table} WHERE user_id = ? LIMIT 1"
        );
        let upd_raw = format!(
            "UPDATE {table} SET last_verified_step = ? WHERE user_id = ? AND (last_verified_step IS NULL OR last_verified_step < ?)"
        );
        let sel_sql = syathir_orm::rewrite_placeholders(backend, &sel_raw);
        let upd_sql = syathir_orm::rewrite_placeholders(backend, &upd_raw);
        let Some(row) = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                sel_sql.as_ref(),
                [user_id.into()],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("DatabaseTotpStore verify load error: {e}"))
            })?
        else {
            return Ok(false);
        };
        let stored_secret: String = row
            .try_get("", "secret_base32")
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let secret_base32 = decrypt_totp_secret(user_id, &stored_secret)?;
        let prev_step: Option<u64> = row
            .try_get::<Option<i64>>("", "last_verified_step")
            .ok()
            .flatten()
            .and_then(|v| u64::try_from(v).ok());
        let totp = Totp::new(&secret_base32)?;
        let Some(matched_step) = totp.verify_with_external_step(code, prev_step) else {
            return Ok(false);
        };
        let step_i64 = i64::try_from(matched_step).unwrap_or(i64::MAX);
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                upd_sql.as_ref(),
                [step_i64.into(), user_id.into(), step_i64.into()],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("DatabaseTotpStore step update error: {e}"))
            })?;
        Ok(res.rows_affected() > 0)
    }

    async fn consume_recovery_code(&self, user_id: i64, code: &str) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let backend = self.db.get_database_backend();
        let sel_raw =
            format!("SELECT enabled, recovery_codes FROM {table} WHERE user_id = ? LIMIT 1");
        let upd_raw = format!(
            "UPDATE {table} SET recovery_codes = ? WHERE user_id = ? AND recovery_codes = ?"
        );
        let sel_sql = syathir_orm::rewrite_placeholders(backend, &sel_raw);
        let upd_sql = syathir_orm::rewrite_placeholders(backend, &upd_raw);
        for _ in 0..4 {
            let Some(row) = self
                .db
                .query_one(Statement::from_sql_and_values(
                    backend,
                    sel_sql.as_ref(),
                    [user_id.into()],
                ))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("DatabaseTotpStore consume load error: {e}"))
                })?
            else {
                return Ok(false);
            };
            let enabled = row
                .try_get::<bool>("", "enabled")
                .or_else(|_| row.try_get::<i64>("", "enabled").map(|v| v != 0))
                .or_else(|_| row.try_get::<i32>("", "enabled").map(|v| v != 0))
                .or_else(|_| row.try_get::<i16>("", "enabled").map(|v| v != 0))
                .or_else(|_| row.try_get::<i8>("", "enabled").map(|v| v != 0))
                .map_err(|e| {
                    SyathirError::Database(format!(
                        "DatabaseTotpStore consume enabled decode error: {e}"
                    ))
                })?;
            if !enabled {
                return Ok(false);
            }
            let prev_json: String = row
                .try_get("", "recovery_codes")
                .unwrap_or_else(|_| "[]".into());
            let mut codes: Vec<String> = serde_json::from_str(&prev_json).unwrap_or_default();
            if !RecoveryCodeSet::verify_and_consume(&mut codes, code) {
                return Ok(false);
            }
            let next_json = serde_json::to_string(&codes)
                .map_err(|e| SyathirError::Internal(format!("TOTP recovery_codes encode: {e}")))?;
            let res = self
                .db
                .execute(Statement::from_sql_and_values(
                    backend,
                    upd_sql.as_ref(),
                    [next_json.into(), user_id.into(), prev_json.into()],
                ))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("DatabaseTotpStore consume CAS error: {e}"))
                })?;
            if res.rows_affected() == 1 {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_totp_store_prevents_replay_and_consumes_recovery_codes_once() {
        let store = MemoryTotpStore::new();
        let secret = Totp::generate_secret();
        let totp = Totp::new(&secret).unwrap();
        let (plain_codes, hashed_codes) = RecoveryCodeSet::generate(4).unwrap();

        store
            .save(
                42,
                UserTotpState {
                    secret_base32: secret.clone(),
                    enabled: true,
                    recovery_codes: hashed_codes,
                },
            )
            .await
            .unwrap();

        let code = totp.generate_current_code().unwrap();
        assert!(store.verify_and_record_totp(42, &code).await.unwrap());
        // Replaying the same TOTP code in the same time-step must be rejected.
        assert!(!store.verify_and_record_totp(42, &code).await.unwrap());

        // Recovery code is single-use.
        assert!(store
            .consume_recovery_code(42, &plain_codes[0])
            .await
            .unwrap());
        assert!(!store
            .consume_recovery_code(42, &plain_codes[0])
            .await
            .unwrap());

        assert!(store.delete(42).await.unwrap());
        assert!(store.load(42).await.unwrap().is_none());
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn database_totp_store_enforces_replay_guard_and_cas_recovery_consumption() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let store = DatabaseTotpStore::new(db.conn.clone());
        store.ensure_table().await.unwrap();

        let secret = Totp::generate_secret();
        let totp = Totp::new(&secret).unwrap();
        let (plain_codes, hashed_codes) = RecoveryCodeSet::generate(3).unwrap();

        store
            .save(
                7,
                UserTotpState {
                    secret_base32: secret.clone(),
                    enabled: true,
                    recovery_codes: hashed_codes,
                },
            )
            .await
            .unwrap();

        let code = totp.generate_current_code().unwrap();
        assert!(store.verify_and_record_totp(7, &code).await.unwrap());
        assert!(!store.verify_and_record_totp(7, &code).await.unwrap());

        assert!(store
            .consume_recovery_code(7, &plain_codes[1])
            .await
            .unwrap());
        assert!(!store
            .consume_recovery_code(7, &plain_codes[1])
            .await
            .unwrap());
    }
}
