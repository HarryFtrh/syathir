//! Multi-Factor Authentication (MFA / 2FA) via RFC 6238 TOTP (Time-based One-Time Password).
//!
//! RFC 6238 Time-based One-Time Password (TOTP) two-factor authentication compatible with Google Authenticator,
//! Microsoft Authenticator, Authy, 1Password, and Bitwarden.
//!
//! # Standard Compliance
//! - RFC 6238 (TOTP: Time-Based One-Time Password Algorithm)
//! - RFC 4226 (HOTP: An HMAC-Based One-Time Password Algorithm)
//! - RFC 4648 (Base32 Alphabet)

use hmac::{Hmac, Mac};
use sha1::Sha1;
use syathir_core::{Result, SyathirError};

use crate::provider::constant_time_compare;

type HmacSha1 = Hmac<Sha1>;

/// Default time step in seconds (30s per RFC 6238).
pub const DEFAULT_TOTP_STEP_SECS: u64 = 30;
/// Default code digits (6 digits).
pub const DEFAULT_TOTP_DIGITS: u32 = 6;
/// Default step tolerance (+/- 1 step for clock drift mitigation).
pub const DEFAULT_TOTP_TOLERANCE_STEPS: u64 = 1;
/// Maximum allowed step tolerance to prevent CPU DoS via huge step ranges.
pub const MAX_TOTP_TOLERANCE_STEPS: u64 = 10;
/// Maximum number of tracked secrets in the process-wide TOTP replay cache.
pub const MAX_GLOBAL_TOTP_CACHE_SIZE: usize = 10_000;

/// Process-wide replay tracker keyed by Base32 secret so that even when an application
/// instantiates `Totp::new(secret)` per HTTP request, replayed time-steps within the same
/// process are automatically rejected (RFC 6238 §5.2).
///
/// For multi-node queue_monitortal deployments, use [`Totp::verify_with_step_tracker`] backed by
/// your database or Redis cache.
static GLOBAL_TOTP_STEPS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, u64>>,
> = std::sync::OnceLock::new();

fn global_totp_steps() -> &'static std::sync::Mutex<std::collections::HashMap<String, u64>> {
    GLOBAL_TOTP_STEPS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// RFC 6238 Time-based One-Time Password (TOTP) authenticator.
///
/// ```
/// use syathir_auth::totp::Totp;
///
/// let secret = Totp::generate_secret();            // store per user (encrypted at rest)
/// let totp = Totp::new(secret.clone()).unwrap();
/// let uri = totp.provisioning_uri("Syathir", "user@company.com"); // render as QR code
/// assert!(uri.starts_with("otpauth://totp/"));
///
/// let code = totp.generate_current_code().unwrap();
/// assert!(totp.verify(&code));                      // ±1 step drift, constant-time compare
/// ```
#[derive(Clone, Debug)]
pub struct Totp {
    secret_base32: String,
    secret_bytes: Vec<u8>,
    step_secs: u64,
    digits: u32,
    last_verified_step: std::sync::Arc<std::sync::Mutex<Option<u64>>>,
}

impl Totp {
    /// Create a new TOTP instance from a Base32 encoded secret.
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

    /// Generate a cryptographically secure random Base32 secret (default: 20 bytes / 160 bits).
    pub fn generate_secret() -> String {
        Self::generate_secret_with_bytes(20)
    }

    /// Generate a cryptographically secure random Base32 secret with explicit byte size.
    pub fn generate_secret_with_bytes(num_bytes: usize) -> String {
        let target_len = num_bytes.max(20);
        let mut bytes = vec![0u8; target_len];
        getrandom::fill(&mut bytes)
            .expect("Failed to sample OS CSPRNG entropy for TOTP secret");
        base32_encode(&bytes)
    }

    /// Override the time step in seconds (default: 30s).
    pub fn with_step(mut self, step_secs: u64) -> Self {
        self.step_secs = step_secs.max(5);
        self
    }

    /// Override the number of digits (default: 6, max: 8).
    pub fn with_digits(mut self, digits: u32) -> Self {
        self.digits = digits.clamp(6, 8);
        self
    }

    /// Returns the raw Base32 secret string.
    pub fn secret(&self) -> &str {
        &self.secret_base32
    }

    /// Current Unix timestamp in seconds.
    fn now_secs() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }

    /// Generate the TOTP code for a specific counter step.
    pub fn generate_code_at_step(&self, step: u64) -> Result<String> {
        let counter_bytes = step.to_be_bytes();
        let mut mac = HmacSha1::new_from_slice(&self.secret_bytes)
            .map_err(|e| SyathirError::Config(format!("HMAC init failed: {e}")))?;
        mac.update(&counter_bytes);
        let result = mac.finalize().into_bytes();

        // Dynamic Truncation (RFC 4226 section 5.4)
        let offset = (result[19] & 0x0f) as usize;
        let binary_code = ((u32::from(result[offset] & 0x7f)) << 24)
            | ((u32::from(result[offset + 1])) << 16)
            | ((u32::from(result[offset + 2])) << 8)
            | (u32::from(result[offset + 3]));

        let modulo = 10u32.pow(self.digits);
        let code = binary_code % modulo;

        Ok(format!("{:0width$}", code, width = self.digits as usize))
    }

    /// Generate the current 6-digit TOTP code for the current time.
    pub fn generate_current_code(&self) -> Result<String> {
        let now = Self::now_secs();
        let step = now / self.step_secs;
        self.generate_code_at_step(step)
    }

    /// Verify a user-submitted code against the current time using default tolerance (+/- 1 step).
    pub fn verify(&self, code: &str) -> bool {
        self.verify_at(code, Self::now_secs(), DEFAULT_TOTP_TOLERANCE_STEPS)
    }

    /// Verify a user-submitted code with explicit timestamp and step tolerance.
    /// Uses constant-time comparison to prevent timing side-channel attacks and
    /// tracks `last_verified_step` both per-instance and in a process-wide tracker keyed by
    /// secret to prevent TOTP replay attacks even across fresh `Totp::new` calls (RFC 6238 §5.2).
    ///
    /// For multi-node cluster deployments, use [`Totp::verify_with_step_tracker`] to persist
    /// the last verified step in PostgreSQL or Redis.
    pub fn verify_at(&self, code: &str, timestamp: u64, tolerance_steps: u64) -> bool {
        let mut instance_guard = self
            .last_verified_step
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut global_guard = global_totp_steps()
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let combined_prev = match (*instance_guard, global_guard.get(&self.secret_base32).copied())
        {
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
                if global_guard.len() >= MAX_GLOBAL_TOTP_CACHE_SIZE
                    && !global_guard.contains_key(&self.secret_base32)
                {
                    let cutoff = step.saturating_sub(MAX_TOTP_TOLERANCE_STEPS * 2);
                    global_guard.retain(|_, &mut s| s >= cutoff);
                    if global_guard.len() >= MAX_GLOBAL_TOTP_CACHE_SIZE {
                        if let Some(min_key) = global_guard
                            .iter()
                            .min_by_key(|(_, &s)| s)
                            .map(|(k, _)| k.clone())
                        {
                            global_guard.remove(&min_key);
                        }
                    }
                }
                global_guard.insert(self.secret_base32.clone(), step);
            }
        }
        ok
    }

    /// Verify a user-submitted code against an external/database-persisted `last_used_step`.
    /// Rejects any code whose time-step `step <= last_used_step` per RFC 6238 §5.2.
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

    /// Generate standard `otpauth://` URI for rendering into QR codes.
    ///
    /// Compatible with Google Authenticator, Authy, and password managers.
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

// ─── Pure Safe RFC 4648 Base32 Encoder & Decoder ──────────────────────────────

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
        // RFC 6238 test key: "12345678901234567890" in ASCII -> Base32: GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ
        let rfc_secret_base32 = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        let totp = Totp::new(rfc_secret_base32).unwrap();

        // At T = 59 seconds -> step = 1 -> RFC code: 287082
        let code_t59 = totp.generate_code_at_step(59 / 30).unwrap();
        assert_eq!(code_t59, "287082");

        // At T = 1111111109 seconds -> step = 37037036 -> RFC code: 081804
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

        // First verification at step 1 (T = 45s) succeeds
        assert!(totp.verify_at(&code_step1, 45, 1));

        // Replaying the exact same OTP within the tolerance window (e.g. T = 50s or T = 70s) MUST fail
        assert!(!totp.verify_at(&code_step1, 50, 1));
        assert!(!totp.verify_at(&code_step1, 70, 1));

        // Next time-step OTP (step 2 at T = 70s) succeeds once, then rejects replay
        assert!(totp.verify_at(&code_step2, 70, 1));
        assert!(!totp.verify_at(&code_step2, 75, 1));
    }

    #[test]
    fn test_totp_replay_rejected_across_separate_instances() {
        let secret = Totp::generate_secret();
        let totp_req_1 = Totp::new(&secret).unwrap();
        let code = totp_req_1.generate_code_at_step(100).unwrap();

        // Request 1 verifies the code at step 100 (T = 3000s)
        assert!(totp_req_1.verify_at(&code, 3000, 1));

        // Request 2 instantiates a brand-new `Totp::new(&secret)` and replays the same code
        let totp_req_2 = Totp::new(&secret).unwrap();
        assert!(
            !totp_req_2.verify_at(&code, 3005, 1),
            "Replayed OTP must be rejected even when a new Totp struct is instantiated per request"
        );
    }
}
