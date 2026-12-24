use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use syathir_core::{Result, SyathirError};

use crate::provider::constant_time_compare;

type HmacSha1 = Hmac<Sha1>;

pub const DEFAULT_TOTP_STEP_SECS: u64 = 30;

pub const DEFAULT_TOTP_DIGITS: u32 = 6;

pub const DEFAULT_TOTP_TOLERANCE_STEPS: u64 = 1;

pub const MAX_TOTP_TOLERANCE_STEPS: u64 = 10;

pub const MAX_GLOBAL_TOTP_CACHE_SIZE: usize = 10_000;

static GLOBAL_TOTP_STEPS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, (u64, u64)>>,
> = std::sync::OnceLock::new();

fn global_totp_steps() -> &'static std::sync::Mutex<std::collections::HashMap<String, (u64, u64)>> {
    GLOBAL_TOTP_STEPS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn secret_cache_key(secret_base32: &str, step_secs: u64, digits: u32) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(secret_base32.as_bytes());
    hasher.update(b":");
    hasher.update(step_secs.to_le_bytes());
    hasher.update(b":");
    hasher.update(digits.to_le_bytes());
    hex::encode(hasher.finalize())
}

#[derive(Clone)]
pub struct Totp {
    secret_base32: String,
    secret_bytes: Vec<u8>,
    step_secs: u64,
    digits: u32,
    last_verified_step: std::sync::Arc<std::sync::Mutex<Option<u64>>>,
}

impl std::fmt::Debug for Totp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Totp")
            .field("secret_base32", &"[REDACTED]")
            .field("step_secs", &self.step_secs)
            .field("digits", &self.digits)
            .finish()
    }
}

impl Totp {
    pub fn new(secret_base32: impl Into<String>) -> Result<Self> {
        let raw_secret = secret_base32.into();
        let cleaned = raw_secret.replace([' ', '-'], "").to_ascii_uppercase();
        let secret_bytes = base32_decode(&cleaned).ok_or_else(|| {
            SyathirError::Validation("Invalid Base32 secret string for TOTP".to_string())
        })?;

        if secret_bytes.len() < 10 {
            return Err(SyathirError::Validation(
                "TOTP secret key must be at least 80 bits (10 bytes)".to_string(),
            ));
        }

        Ok(Self {
            secret_base32: cleaned,
            secret_bytes,
            step_secs: DEFAULT_TOTP_STEP_SECS,
            digits: DEFAULT_TOTP_DIGITS,
            last_verified_step: std::sync::Arc::new(std::sync::Mutex::new(None)),
        })
    }

    pub fn try_generate_secret() -> Result<String> {
        Self::try_generate_secret_with_bytes(20)
    }

    pub fn try_generate_secret_with_bytes(num_bytes: usize) -> Result<String> {
        let target_len = num_bytes.max(20);
        let mut bytes = vec![0u8; target_len];
        getrandom::fill(&mut bytes).map_err(|e| {
            SyathirError::Internal(format!(
                "Failed to sample OS CSPRNG entropy for TOTP secret: {e}"
            ))
        })?;
        Ok(base32_encode(&bytes))
    }

    /// Panicking convenience wrapper around [`Self::try_generate_secret`].
    /// Prefer [`Self::try_generate_secret`] in production code so CSPRNG failures return `Err`.
    pub fn generate_secret() -> String {
        Self::try_generate_secret().expect("Failed to sample OS CSPRNG entropy for TOTP secret")
    }

    /// Panicking convenience wrapper around [`Self::try_generate_secret_with_bytes`].
    /// Prefer [`Self::try_generate_secret_with_bytes`] in production code so CSPRNG failures return `Err`.
    pub fn generate_secret_with_bytes(num_bytes: usize) -> String {
        Self::try_generate_secret_with_bytes(num_bytes)
            .expect("Failed to sample OS CSPRNG entropy for TOTP secret")
    }

    pub fn with_step(mut self, step_secs: u64) -> Self {
        self.step_secs = step_secs.max(5);
        self
    }

    pub fn with_digits(mut self, digits: u32) -> Self {
        self.digits = digits.clamp(6, 8);
        self
    }

    pub fn secret(&self) -> &str {
        &self.secret_base32
    }

    fn now_secs() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }

    pub fn generate_code_at_step(&self, step: u64) -> Result<String> {
        let counter_bytes = step.to_be_bytes();
        let mut mac = HmacSha1::new_from_slice(&self.secret_bytes)
            .map_err(|e| SyathirError::Config(format!("HMAC init failed: {e}")))?;
        mac.update(&counter_bytes);
        let result = mac.finalize().into_bytes();

        let offset = (result[19] & 0x0f) as usize;
        let binary_code = ((u32::from(result[offset] & 0x7f)) << 24)
            | ((u32::from(result[offset + 1])) << 16)
            | ((u32::from(result[offset + 2])) << 8)
            | (u32::from(result[offset + 3]));

        let modulo = 10u32.pow(self.digits);
        let code = binary_code % modulo;

        Ok(format!("{:0width$}", code, width = self.digits as usize))
    }

    pub fn generate_current_code(&self) -> Result<String> {
        let now = Self::now_secs();
        let step = now / self.step_secs;
        self.generate_code_at_step(step)
    }

    pub fn verify(&self, code: &str) -> bool {
        self.verify_at(code, Self::now_secs(), DEFAULT_TOTP_TOLERANCE_STEPS)
    }

    /// Verifies `code` against an external/distributed `last_verified_step` (e.g. from DB/Redis)
    /// and returns `Some(matched_step)` when valid and strictly newer than `last_verified_step`.
    pub fn verify_with_external_step(
        &self,
        code: &str,
        last_verified_step: Option<u64>,
    ) -> Option<u64> {
        let mut tracker = last_verified_step;
        if self.verify_with_step_tracker(
            code,
            Self::now_secs(),
            DEFAULT_TOTP_TOLERANCE_STEPS,
            &mut tracker,
        ) {
            tracker
        } else {
            None
        }
    }

    pub fn verify_at(&self, code: &str, timestamp: u64, tolerance_steps: u64) -> bool {
        let mut instance_guard = self
            .last_verified_step
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut global_guard = global_totp_steps()
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let cache_key = secret_cache_key(&self.secret_base32, self.step_secs, self.digits);
        let combined_prev = match (
            *instance_guard,
            global_guard.get(&cache_key).map(|&(step, _)| step),
        ) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let mut tracker = combined_prev;
        let ok = self.verify_with_step_tracker(code, timestamp, tolerance_steps, &mut tracker);
        if ok {
            if let Some(step) = tracker {
                *instance_guard = Some(step);
                let window_secs = self
                    .step_secs
                    .saturating_mul(MAX_TOTP_TOLERANCE_STEPS.saturating_mul(2).saturating_add(1));
                let expires_at = step
                    .saturating_mul(self.step_secs)
                    .saturating_add(window_secs)
                    .max(timestamp.saturating_add(window_secs));
                if global_guard.len() >= MAX_GLOBAL_TOTP_CACHE_SIZE
                    && !global_guard.contains_key(&cache_key)
                {
                    let now_ts = timestamp.max(Self::now_secs());
                    global_guard.retain(|_, &mut (_, exp)| exp >= now_ts);
                    if global_guard.len() >= MAX_GLOBAL_TOTP_CACHE_SIZE {
                        if let Some(min_key) = global_guard
                            .iter()
                            .min_by_key(|(_, &(_, exp))| exp)
                            .map(|(k, _)| k.clone())
                        {
                            global_guard.remove(&min_key);
                        }
                    }
                }
                global_guard.insert(cache_key, (step, expires_at));
            }
        }
        ok
    }

    pub fn verify_with_step_tracker(
        &self,
        code: &str,
        timestamp: u64,
        tolerance_steps: u64,
        last_used_step: &mut Option<u64>,
    ) -> bool {
        let clean_code = code.trim();
        if clean_code.len() != self.digits as usize {
            return false;
        }

        let clamped_tolerance = tolerance_steps.min(MAX_TOTP_TOLERANCE_STEPS);
        let current_step = timestamp / self.step_secs;
        let min_step = current_step.saturating_sub(clamped_tolerance);
        let max_step = current_step.saturating_add(clamped_tolerance);

        let mut matched_step = None;
        for step in min_step..=max_step {
            if let Ok(expected) = self.generate_code_at_step(step) {
                if constant_time_compare(clean_code, &expected) {
                    matched_step = Some(step);
                }
            }
        }

        if let Some(step) = matched_step {
            if let Some(prev_step) = *last_used_step {
                if step <= prev_step {
                    return false;
                }
            }
            *last_used_step = Some(step);
            true
        } else {
            false
        }
    }

    pub fn provisioning_uri(&self, issuer: &str, account_name: &str) -> String {
        let label = format!("{issuer}:{account_name}");
        format!(
            "otpauth://totp/{}?secret={}&issuer={}&algorithm=SHA1&digits={}&period={}",
            urlencoding::encode(&label),
            urlencoding::encode(&self.secret_base32),
            urlencoding::encode(issuer),
            self.digits,
            self.step_secs
        )
    }
}

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn base32_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 8).div_ceil(5));
    let mut buffer = 0u64;
    let mut bits_left = 0;

    for &byte in data {
        buffer = (buffer << 8) | (byte as u64);
        bits_left += 8;
        while bits_left >= 5 {
            bits_left -= 5;
            let index = ((buffer >> bits_left) & 0x1F) as usize;
            out.push(BASE32_ALPHABET[index] as char);
        }
    }

    if bits_left > 0 {
        let index = ((buffer << (5 - bits_left)) & 0x1F) as usize;
        out.push(BASE32_ALPHABET[index] as char);
    }

    out
}

fn fill_csprng(buf: &mut [u8], context: &str) -> Result<()> {
    getrandom::fill(buf).map_err(|err| {
        SyathirError::Internal(format!(
            "Failed to sample OS CSPRNG entropy for {context}: {err}"
        ))
    })
}

pub struct RecoveryCodeSet;

impl RecoveryCodeSet {
    pub fn generate(count: usize) -> Result<(Vec<String>, Vec<String>)> {
        let n = count.clamp(1, 32);
        let mut plain = Vec::with_capacity(n);
        let mut hashed = Vec::with_capacity(n);
        for _ in 0..n {
            let mut raw = [0u8; 6];
            fill_csprng(&mut raw, "recovery code")?;
            let code_hex = hex::encode_upper(raw);
            let formatted = format!(
                "{}-{}-{}",
                &code_hex[0..4],
                &code_hex[4..8],
                &code_hex[8..12]
            );
            let hash_entry = Self::hash_code(&formatted)?;
            plain.push(formatted);
            hashed.push(hash_entry);
        }
        Ok((plain, hashed))
    }

    pub fn hash_code(code: &str) -> Result<String> {
        let mut salt = [0u8; 8];
        fill_csprng(&mut salt, "recovery code salt")?;
        let salt_hex = hex::encode(salt);
        let digest = Self::digest_with_salt(&salt_hex, code);
        Ok(format!("sha256${salt_hex}${digest}"))
    }

    fn digest_with_salt(salt_hex: &str, code: &str) -> String {
        use sha2::Digest;
        let normalized: String = code
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let mut hasher = sha2::Sha256::new();
        hasher.update(salt_hex.as_bytes());
        hasher.update(b":");
        hasher.update(normalized.as_bytes());
        hex::encode(hasher.finalize())
    }

    pub fn verify_and_consume(hashed_codes: &mut Vec<String>, candidate: &str) -> bool {
        let mut matched_idx = None;
        for (idx, stored) in hashed_codes.iter().enumerate() {
            let Some(rest) = stored.strip_prefix("sha256$") else {
                continue;
            };
            let Some((salt, expected)) = rest.split_once('$') else {
                continue;
            };
            let actual = Self::digest_with_salt(salt, candidate);
            if constant_time_compare(&actual, expected) {
                matched_idx = Some(idx);
                break;
            }
        }
        if let Some(idx) = matched_idx {
            hashed_codes.remove(idx);
            true
        } else {
            false
        }
    }
}

fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 5 / 8);
    let mut buffer = 0u64;
    let mut bits_left = 0;

    for c in s.chars() {
        if c == '=' {
            break;
        }
        let upper = c.to_ascii_uppercase();
        let val = match upper {
            'A'..='Z' => (upper as u8 - b'A') as u64,
            '2'..='7' => (upper as u8 - b'2' + 26) as u64,
            _ => return None,
        };

        buffer = (buffer << 5) | val;
        bits_left += 5;

        if bits_left >= 8 {
            bits_left -= 8;
            out.push(((buffer >> bits_left) & 0xFF) as u8);
        }
    }

    Some(out)
}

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

#[derive(Clone, Default)]
pub struct MemoryTotpStore {
    entries: std::sync::Arc<tokio::sync::RwLock<std::collections::HashMap<i64, UserTotpState>>>,
    last_steps: std::sync::Arc<tokio::sync::RwLock<std::collections::HashMap<i64, u64>>>,
}

impl MemoryTotpStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait::async_trait]
impl TotpStore for MemoryTotpStore {
    async fn save(&self, user_id: i64, state: UserTotpState) -> Result<()> {
        let mut entries = self.entries.write().await;
        let secret_changed = entries
            .get(&user_id)
            .is_some_and(|prev| prev.secret_base32 != state.secret_base32);
        entries.insert(user_id, state);
        drop(entries);
        if secret_changed {
            self.last_steps.write().await.remove(&user_id);
        }
        Ok(())
    }

    async fn load(&self, user_id: i64) -> Result<Option<UserTotpState>> {
        Ok(self.entries.read().await.get(&user_id).cloned())
    }

    async fn delete(&self, user_id: i64) -> Result<bool> {
        self.last_steps.write().await.remove(&user_id);
        Ok(self.entries.write().await.remove(&user_id).is_some())
    }

    async fn verify_and_record_totp(&self, user_id: i64, code: &str) -> Result<bool> {
        let entries = self.entries.read().await;
        let Some(state) = entries.get(&user_id) else {
            return Ok(false);
        };
        let totp = Totp::new(&state.secret_base32)?;
        let mut steps = self.last_steps.write().await;
        let prev = steps.get(&user_id).copied();
        if let Some(matched) = totp.verify_with_external_step(code, prev) {
            steps.insert(user_id, matched);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn consume_recovery_code(&self, user_id: i64, code: &str) -> Result<bool> {
        let mut guard = self.entries.write().await;
        let Some(state) = guard.get_mut(&user_id) else {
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
const TOTP_ENC_PREFIX_V1: &str = "enc:v1:";
#[cfg(feature = "database")]
const TOTP_ENC_PREFIX_V2: &str = "enc:v2:";

#[cfg(feature = "database")]
fn totp_aad(user_id: i64) -> String {
    format!("syathir:totp:v2:user:{user_id}")
}

#[cfg(feature = "database")]
fn encrypt_totp_secret(user_id: i64, secret_base32: &str) -> Result<String> {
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
fn decrypt_totp_secret(user_id: i64, stored: &str) -> Result<String> {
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
        let sel_sql = if backend == DatabaseBackend::Postgres {
            format!("SELECT secret_base32 FROM {table} WHERE user_id = $1 LIMIT 1")
        } else {
            format!("SELECT secret_base32 FROM {table} WHERE user_id = ? LIMIT 1")
        };
        let existing_unchanged = match self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                &sel_sql,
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
            (if state.enabled { 1_i64 } else { 0_i64 }).into()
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
        use syathir_orm::{ConnectionTrait, DatabaseBackend, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let backend = self.db.get_database_backend();
        let sql = if backend == DatabaseBackend::Postgres {
            format!("SELECT secret_base32, enabled, recovery_codes FROM {table} WHERE user_id = $1 LIMIT 1")
        } else {
            format!("SELECT secret_base32, enabled, recovery_codes FROM {table} WHERE user_id = ? LIMIT 1")
        };
        let Some(row) = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                &sql,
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
            .unwrap_or(false);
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
        use syathir_orm::{ConnectionTrait, DatabaseBackend, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let backend = self.db.get_database_backend();
        let sql = if backend == DatabaseBackend::Postgres {
            format!("DELETE FROM {table} WHERE user_id = $1")
        } else {
            format!("DELETE FROM {table} WHERE user_id = ?")
        };
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [user_id.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("DatabaseTotpStore delete error: {e}")))?;
        Ok(res.rows_affected() > 0)
    }

    async fn verify_and_record_totp(&self, user_id: i64, code: &str) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, DatabaseBackend, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let backend = self.db.get_database_backend();
        let (sel_sql, upd_sql) = if backend == DatabaseBackend::Postgres {
            (
                format!("SELECT secret_base32, last_verified_step FROM {table} WHERE user_id = $1 LIMIT 1"),
                format!("UPDATE {table} SET last_verified_step = $1 WHERE user_id = $2 AND (last_verified_step IS NULL OR last_verified_step < $1)"),
            )
        } else {
            (
                format!("SELECT secret_base32, last_verified_step FROM {table} WHERE user_id = ? LIMIT 1"),
                format!("UPDATE {table} SET last_verified_step = ? WHERE user_id = ? AND (last_verified_step IS NULL OR last_verified_step < ?)"),
            )
        };
        let Some(row) = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                &sel_sql,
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
        let params: Vec<syathir_orm::Value> = if backend == DatabaseBackend::Postgres {
            vec![step_i64.into(), user_id.into()]
        } else {
            vec![step_i64.into(), user_id.into(), step_i64.into()]
        };
        let res = self
            .db
            .execute(Statement::from_sql_and_values(backend, &upd_sql, params))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("DatabaseTotpStore step update error: {e}"))
            })?;
        Ok(res.rows_affected() > 0)
    }

    async fn consume_recovery_code(&self, user_id: i64, code: &str) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, DatabaseBackend, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let backend = self.db.get_database_backend();
        let (sel_sql, upd_sql) = if backend == DatabaseBackend::Postgres {
            (
                format!("SELECT enabled, recovery_codes FROM {table} WHERE user_id = $1 LIMIT 1"),
                format!("UPDATE {table} SET recovery_codes = $1 WHERE user_id = $2 AND recovery_codes = $3"),
            )
        } else {
            (
                format!("SELECT enabled, recovery_codes FROM {table} WHERE user_id = ? LIMIT 1"),
                format!("UPDATE {table} SET recovery_codes = ? WHERE user_id = ? AND recovery_codes = ?"),
            )
        };
        for _ in 0..4 {
            let Some(row) = self
                .db
                .query_one(Statement::from_sql_and_values(
                    backend,
                    &sel_sql,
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
                .unwrap_or(false);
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
                    &upd_sql,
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

    #[test]
    fn test_base32_roundtrip() {
        let data = b"Hello, Syathir 2FA Security!";
        let encoded = base32_encode(data);
        let decoded = base32_decode(&encoded).unwrap();
        assert_eq!(decoded, data);
    }

    #[test]
    fn test_totp_generate_secret_and_verify() {
        let secret = Totp::generate_secret();
        assert!(secret.len() >= 26);

        let totp = Totp::new(secret).unwrap();
        let code = totp.generate_current_code().unwrap();
        assert_eq!(code.len(), 6);
        assert!(totp.verify(&code));
        assert!(!totp.verify("000000"));
    }

    #[test]
    fn test_totp_rfc6238_reference_vector() {
        let rfc_secret_base32 = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        let totp = Totp::new(rfc_secret_base32).unwrap();

        let code_t59 = totp.generate_code_at_step(59 / 30).unwrap();
        assert_eq!(code_t59, "287082");

        let code_long = totp.generate_code_at_step(1111111109 / 30).unwrap();
        assert_eq!(code_long, "081804");
    }

    #[test]
    fn test_totp_provisioning_uri() {
        let secret = "JBSWY3DPEHPK3PXP";
        let totp = Totp::new(secret).unwrap();
        let uri = totp.provisioning_uri("Syathir Corp", "alice@example.com");

        assert!(uri.starts_with("otpauth://totp/Syathir%20Corp%3Aalice%40example.com?"));
        assert!(uri.contains("secret=JBSWY3DPEHPK3PXP"));
        assert!(uri.contains("issuer=Syathir%20Corp"));
        assert!(uri.contains("algorithm=SHA1"));
        assert!(uri.contains("digits=6"));
        assert!(uri.contains("period=30"));
    }

    #[test]
    fn test_totp_replay_protection_rfc6238() {
        let totp = Totp::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ").unwrap();
        let code_step1 = totp.generate_code_at_step(1).unwrap();
        let code_step2 = totp.generate_code_at_step(2).unwrap();

        assert!(totp.verify_at(&code_step1, 45, 1));

        assert!(!totp.verify_at(&code_step1, 50, 1));
        assert!(!totp.verify_at(&code_step1, 70, 1));

        assert!(totp.verify_at(&code_step2, 70, 1));
        assert!(!totp.verify_at(&code_step2, 75, 1));
    }

    #[test]
    fn test_totp_replay_rejected_across_separate_instances() {
        let secret = Totp::generate_secret();
        let totp_req_1 = Totp::new(&secret).unwrap();
        let code = totp_req_1.generate_code_at_step(100).unwrap();

        assert!(totp_req_1.verify_at(&code, 3000, 1));

        let totp_req_2 = Totp::new(&secret).unwrap();
        assert!(
            !totp_req_2.verify_at(&code, 3005, 1),
            "Replayed OTP must be rejected even when a new Totp struct is instantiated per request"
        );
        let guard = global_totp_steps().lock().unwrap();
        assert!(
            !guard.contains_key(&secret),
            "GLOBAL_TOTP_STEPS must not store plaintext TOTP secrets as keys"
        );
        assert!(guard.contains_key(&secret_cache_key(
            &secret,
            DEFAULT_TOTP_STEP_SECS,
            DEFAULT_TOTP_DIGITS
        )));
    }

    #[test]
    fn test_totp_recovery_codes_single_use_and_constant_time() {
        let (plain, mut hashed) = RecoveryCodeSet::generate(8).unwrap();
        assert_eq!(plain.len(), 8);
        assert_eq!(hashed.len(), 8);
        assert!(hashed[0].starts_with("sha256$"));

        let h1 = RecoveryCodeSet::hash_code("ABCD-1234-EF56").unwrap();
        let h2 = RecoveryCodeSet::hash_code("ABCD-1234-EF56").unwrap();
        assert_ne!(
            h1, h2,
            "per-code random CSPRNG salt must differ across hashes"
        );

        let code = plain[0].replace('-', "").to_ascii_lowercase();
        assert!(RecoveryCodeSet::verify_and_consume(&mut hashed, &code));
        assert_eq!(hashed.len(), 7);
        assert!(!RecoveryCodeSet::verify_and_consume(&mut hashed, &plain[0]));
        assert!(!RecoveryCodeSet::verify_and_consume(
            &mut hashed,
            "INVALID-CODE-0000"
        ));
    }

    #[test]
    fn test_totp_try_generate_secret_variants() {
        let s1 = Totp::try_generate_secret().unwrap();
        let s2 = Totp::try_generate_secret_with_bytes(32).unwrap();
        assert!(s1.len() >= 32);
        assert!(s2.len() >= 52);
        assert!(Totp::new(s1).is_ok());
        assert!(Totp::new(s2).is_ok());
    }

    #[cfg(feature = "database")]
    #[test]
    fn test_totp_secret_v2_aad_binds_user_id_and_preserves_v1_read() {
        let secret = "JBSWY3DPEHPK3PXP";
        let encrypted = encrypt_totp_secret(42, secret).unwrap();
        assert!(encrypted.starts_with(TOTP_ENC_PREFIX_V2));
        assert_eq!(decrypt_totp_secret(42, &encrypted).unwrap(), secret);
        assert!(
            decrypt_totp_secret(99, &encrypted).is_err(),
            "enc:v2 TOTP secret must not decrypt under a different user_id"
        );

        // Verify enc:v1 legacy row (no AAD) still decrypts cleanly
        use aes_gcm::{
            aead::{Aead, KeyInit},
            Aes256Gcm, Nonce,
        };
        use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
        let ring = syathir_core::DomainKeyRing::resolve(
            syathir_core::KeyDomain::Auth,
            "syathir-dev-totp-secret-key",
        )
        .unwrap();
        let cipher = Aes256Gcm::new_from_slice(ring.primary_bytes()).unwrap();
        let nonce_bytes = [7u8; 12];
        let ct = cipher
            .encrypt(&Nonce::from(nonce_bytes), secret.as_bytes())
            .unwrap();
        let mut raw = Vec::with_capacity(12 + ct.len());
        raw.extend_from_slice(&nonce_bytes);
        raw.extend_from_slice(&ct);
        let legacy_v1 = format!("{TOTP_ENC_PREFIX_V1}{}", BASE64.encode(raw));
        assert_eq!(decrypt_totp_secret(42, &legacy_v1).unwrap(), secret);
    }
}
