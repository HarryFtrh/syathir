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

/// `Totp` type for totp.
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
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut global_guard = global_totp_steps()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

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

/// `RecoveryCodeSet` type for totp.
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
            .filter(char::is_ascii_alphanumeric)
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

mod store;
#[cfg(test)]
mod tests;

#[cfg(feature = "database")]
pub use store::DatabaseTotpStore;
pub use store::{MemoryTotpStore, TotpStore, UserTotpState};
