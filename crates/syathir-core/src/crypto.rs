use std::env;

use crate::{Result, SyathirError};

const HKDF_SALT: &[u8] = b"syathir-hkdf-v1";

/// Cryptographic key domains derived from `APP_KEY` via HKDF-SHA256
/// (or overridden per subsystem via dedicated environment variables).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyDomain {
    Auth,
    Orm,
    Storage,
    Queue,
    Sign,
    Broadcast,
    Custom(&'static str),
}

impl KeyDomain {
    /// Domain-separation info string fed into HKDF-Expand.
    pub fn info(&self) -> &'static str {
        match self {
            Self::Auth => "syathir:hkdf:v1:auth",
            Self::Orm => "syathir:hkdf:v1:orm",
            Self::Storage => "syathir:hkdf:v1:storage",
            Self::Queue => "syathir:hkdf:v1:queue",
            Self::Sign => "syathir:hkdf:v1:sign",
            Self::Broadcast => "syathir:hkdf:v1:broadcast",
            Self::Custom(label) => label,
        }
    }

    /// Optional per-subsystem override environment variable name.
    pub fn override_env(&self) -> Option<&'static str> {
        match self {
            Self::Auth => Some("AUTH_SECRET"),
            Self::Orm => Some("DB_ENCRYPTION_KEY"),
            Self::Storage => Some("STORAGE_KEY"),
            Self::Queue => Some("QUEUE_ENCRYPTION_KEY"),
            Self::Sign => Some("SIGN_SECRET"),
            Self::Broadcast => Some("BROADCAST_SECRET"),
            Self::Custom(_) => None,
        }
    }

    /// Optional per-subsystem previous-keys environment variable name for rotation.
    pub fn previous_override_env(&self) -> Option<&'static str> {
        match self {
            Self::Auth => Some("AUTH_PREVIOUS_SECRETS"),
            Self::Orm => Some("DB_PREVIOUS_ENCRYPTION_KEYS"),
            Self::Storage => Some("STORAGE_PREVIOUS_KEYS"),
            Self::Queue => Some("QUEUE_PREVIOUS_ENCRYPTION_KEYS"),
            Self::Sign => Some("SIGN_PREVIOUS_SECRETS"),
            Self::Broadcast => Some("BROADCAST_PREVIOUS_SECRETS"),
            Self::Custom(_) => None,
        }
    }

    /// Human-readable purpose description used in configuration error messages.
    pub fn purpose(&self) -> &'static str {
        match self {
            Self::Auth => "authentication signing",
            Self::Orm => "database column encryption",
            Self::Storage => "storage encryption and signed URLs",
            Self::Queue => "queue payload encryption",
            Self::Sign => "URL signing",
            Self::Broadcast => "broadcast channel authentication",
            Self::Custom(label) => label,
        }
    }
}

/// Decodes raw key material from an environment secret.
/// If the value starts with `base64:` and decodes cleanly, the decoded raw bytes
/// are returned so full key entropy is used as HKDF IKM; otherwise UTF-8 bytes are used.
pub fn decode_key_material(raw: &str) -> Vec<u8> {
    let trimmed = raw.trim();
    if let Some(b64) = trimmed.strip_prefix("base64:") {
        if let Some(decoded) = decode_standard_base64(b64.trim()) {
            if !decoded.is_empty() {
                return decoded;
            }
        }
    }
    trimmed.as_bytes().to_vec()
}

/// Derives a 32-byte domain-separated subkey using RFC 5869 HKDF-SHA256.
pub fn derive_domain_key(master_secret: &str, domain: KeyDomain) -> [u8; 32] {
    use zeroize::Zeroize;
    let mut ikm = decode_key_material(master_secret);
    let mut prk = hkdf_sha256_extract(HKDF_SALT, &ikm);
    ikm.zeroize();
    let mut okm = [0u8; 32];
    match domain {
        KeyDomain::Custom(label) => {
            let scoped = format!("syathir:hkdf:v1:custom:{label}");
            hkdf_sha256_expand(&prk, scoped.as_bytes(), &mut okm);
        }
        _ => {
            hkdf_sha256_expand(&prk, domain.info().as_bytes(), &mut okm);
        }
    }
    prk.zeroize();
    okm
}

/// Derives a 32-byte domain-separated subkey and encodes it as lowercase hex (64 chars).
pub fn derive_domain_key_hex(master_secret: &str, domain: KeyDomain) -> String {
    use zeroize::Zeroize;
    let mut key = derive_domain_key(master_secret, domain);
    let hex = encode_hex(&key);
    key.zeroize();
    hex
}

/// Resolved primary and rotated previous keys for a specific [`KeyDomain`].
///
/// Always signs/encrypts with [`Self::primary_bytes`] / [`Self::primary_hex`], and
/// verifies/decrypts against [`Self::all_keys`] (and optionally [`Self::legacy_raw_secrets`]
/// for backward compatibility with data created before HKDF migration).
#[derive(Clone)]
pub struct DomainKeyRing {
    domain: KeyDomain,
    primary: [u8; 32],
    previous: Vec<[u8; 32]>,
    raw_primary: String,
    raw_previous: Vec<String>,
}

impl Drop for DomainKeyRing {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.primary.zeroize();
        for key in &mut self.previous {
            key.zeroize();
        }
        self.raw_primary.zeroize();
        for raw in &mut self.raw_previous {
            raw.zeroize();
        }
    }
}

impl std::fmt::Debug for DomainKeyRing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DomainKeyRing")
            .field("domain", &self.domain)
            .field("primary", &"[REDACTED]")
            .field("previous_count", &self.previous.len())
            .finish()
    }
}

impl DomainKeyRing {
    /// Builds a keyring directly from a primary secret and optional previous secrets.
    pub fn from_secrets(
        primary_secret: impl Into<String>,
        previous_secrets: &[String],
        domain: KeyDomain,
    ) -> Self {
        let raw_primary = primary_secret.into().trim().to_string();
        let primary = derive_domain_key(&raw_primary, domain);
        let mut previous = Vec::new();
        let mut raw_previous = Vec::new();
        for item in previous_secrets {
            let trimmed = item.trim();
            if !trimmed.is_empty() {
                previous.push(derive_domain_key(trimmed, domain));
                raw_previous.push(trimmed.to_string());
            }
        }
        Self {
            domain,
            primary,
            previous,
            raw_primary,
            raw_previous,
        }
    }

    /// Resolves keys for `domain` from the environment:
    /// 1. If the subsystem override env var (e.g. `AUTH_SECRET`, `STORAGE_KEY`,
    ///    `DB_ENCRYPTION_KEY`) is set and non-empty, uses it as the master secret and
    ///    reads `<SUBSYSTEM>_PREVIOUS_*` for rotation.
    /// 2. Otherwise falls back to `APP_KEY` (failing closed in production if missing)
    ///    and reads `APP_PREVIOUS_KEYS` (comma-separated) for rotation.
    pub fn resolve(domain: KeyDomain, dev_fallback: &str) -> Result<Self> {
        Self::resolve_with(domain, || dev_fallback.to_string())
    }

    /// Same as [`Self::resolve`], but invokes `dev_fallback` lazily in non-production.
    pub fn resolve_with<F>(domain: KeyDomain, dev_fallback: F) -> Result<Self>
    where
        F: FnOnce() -> String,
    {
        if let Some(override_var) = domain.override_env() {
            if let Ok(val) = env::var(override_var) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    let prev = domain
                        .previous_override_env()
                        .and_then(|var| env::var(var).ok())
                        .map(|s| parse_csv_secrets(&s))
                        .unwrap_or_default();
                    return Ok(Self::from_secrets(trimmed, &prev, domain));
                }
            }
        }

        let master = crate::resolve_app_secret_with(domain.purpose(), dev_fallback)?;
        let prev = env::var("APP_PREVIOUS_KEYS")
            .ok()
            .map(|s| parse_csv_secrets(&s))
            .unwrap_or_default();
        Ok(Self::from_secrets(master, &prev, domain))
    }

    /// Resolves keys strictly requiring either the subsystem override env var or `APP_KEY`
    /// to be set (even outside production).
    pub fn resolve_required(domain: KeyDomain) -> Result<Self> {
        if let Some(override_var) = domain.override_env() {
            if let Ok(val) = env::var(override_var) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    let prev = domain
                        .previous_override_env()
                        .and_then(|var| env::var(var).ok())
                        .map(|s| parse_csv_secrets(&s))
                        .unwrap_or_default();
                    return Ok(Self::from_secrets(trimmed, &prev, domain));
                }
            }
        }

        let master = env::var("APP_KEY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                let hint = domain
                    .override_env()
                    .map_or_else(|| "APP_KEY".to_string(), |e| format!("{e} or APP_KEY"));
                SyathirError::Config(format!(
                    "{hint} must be set and non-empty for {}",
                    domain.purpose()
                ))
            })?;
        let prev = env::var("APP_PREVIOUS_KEYS")
            .ok()
            .map(|s| parse_csv_secrets(&s))
            .unwrap_or_default();
        Ok(Self::from_secrets(master, &prev, domain))
    }

    pub fn domain(&self) -> KeyDomain {
        self.domain
    }

    /// Primary 32-byte HKDF-derived subkey used for all new encrypt/sign operations.
    pub fn primary_bytes(&self) -> &[u8; 32] {
        &self.primary
    }

    /// Primary 32-byte HKDF-derived subkey as a 64-character hex string.
    pub fn primary_hex(&self) -> String {
        encode_hex(&self.primary)
    }

    /// All 32-byte HKDF-derived keys (primary first, followed by rotated previous keys).
    pub fn all_keys(&self) -> impl Iterator<Item = &[u8; 32]> {
        std::iter::once(&self.primary).chain(self.previous.iter())
    }

    /// All hex-encoded HKDF-derived keys (primary first, followed by rotated previous keys).
    pub fn all_hex_keys(&self) -> Vec<String> {
        self.all_keys().map(|k| encode_hex(k)).collect()
    }

    /// Raw un-derived secrets (primary first, followed by previous) for backward-compatible
    /// verification/decryption of tokens or ciphertexts created prior to HKDF derivation.
    pub fn legacy_raw_secrets(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.raw_primary.as_str())
            .chain(self.raw_previous.iter().map(String::as_str))
    }

    /// Raw primary secret string (e.g. for minimum-length validation).
    pub fn raw_primary(&self) -> &str {
        &self.raw_primary
    }
}

/// Resolves the primary hex-encoded HKDF-derived secret for `domain`.
pub fn resolve_domain_secret_hex(domain: KeyDomain, dev_fallback: &str) -> Result<String> {
    Ok(DomainKeyRing::resolve(domain, dev_fallback)?.primary_hex())
}

fn parse_csv_secrets(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

// ---------------------------------------------------------------------------
// Minimal, zero-dependency, `#![forbid(unsafe_code)]` RFC 5869 HKDF-SHA256
// built over RFC 6234 SHA-256 and RFC 2104 HMAC-SHA256.
// ---------------------------------------------------------------------------

/// RFC 5869 HKDF-Extract using SHA-256.
pub fn hkdf_sha256_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32] {
    let actual_salt = if salt.is_empty() {
        &[0u8; 32][..]
    } else {
        salt
    };
    hmac_sha256(actual_salt, ikm)
}

/// RFC 5869 HKDF-Expand using SHA-256.
/// Panics if `out.len() > 255 * 32` (8160 bytes), per RFC 5869 Section 2.3.
pub fn hkdf_sha256_expand(prk: &[u8; 32], info: &[u8], out: &mut [u8]) {
    use zeroize::Zeroize;
    assert!(
        out.len() <= 255 * 32,
        "HKDF-SHA256 output length cannot exceed 8160 bytes"
    );
    let mut prev_block = [0u8; 32];
    let mut has_prev = false;
    let mut offset = 0usize;
    let mut counter: u8 = 1;
    while offset < out.len() {
        let prev_len = if has_prev { 32 } else { 0 };
        let mut msg = Vec::with_capacity(prev_len + info.len() + 1);
        if has_prev {
            msg.extend_from_slice(&prev_block);
        }
        msg.extend_from_slice(info);
        msg.push(counter);
        prev_block = hmac_sha256(prk, &msg);
        msg.zeroize();
        let take = (out.len() - offset).min(32);
        out[offset..offset + take].copy_from_slice(&prev_block[..take]);
        has_prev = true;
        offset += take;
        counter = counter.wrapping_add(1);
    }
    prev_block.zeroize();
}

/// Compute HMAC-SHA256 with automatic zeroization of intermediate key material.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    use zeroize::Zeroize;
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let mut hashed = sha256(key);
        k_block[..32].copy_from_slice(&hashed);
        hashed.zeroize();
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0u8; 64];
    let mut opad = [0u8; 64];
    for i in 0..64 {
        ipad[i] = k_block[i] ^ 0x36;
        opad[i] = k_block[i] ^ 0x5c;
    }

    let mut inner = Vec::with_capacity(64 + message.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(message);
    let mut inner_hash = sha256(&inner);

    let mut outer = [0u8; 96];
    outer[..64].copy_from_slice(&opad);
    outer[64..].copy_from_slice(&inner_hash);
    let result = sha256(&outer);

    k_block.zeroize();
    ipad.zeroize();
    opad.zeroize();
    inner.zeroize();
    inner_hash.zeroize();
    outer.zeroize();
    result
}

fn sha256(data: &[u8]) -> [u8; 32] {
    use zeroize::Zeroize;
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
        w.zeroize();
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    padded.zeroize();
    h.zeroize();
    out
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn decode_standard_base64(input: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() || !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    let total_chunks = clean.len() / 4;
    for (idx, chunk) in clean.as_chunks::<4>().0.iter().enumerate() {
        let is_last = idx + 1 == total_chunks;
        if (chunk[2] == b'=' || chunk[3] == b'=') && !is_last {
            return None;
        }
        let v0 = b64_val(chunk[0])?;
        let v1 = b64_val(chunk[1])?;
        out.push((v0 << 2) | (v1 >> 4));
        if chunk[2] != b'=' {
            let v2 = b64_val(chunk[2])?;
            out.push((v1 << 4) | (v2 >> 2));
            if chunk[3] != b'=' {
                let v3 = b64_val(chunk[3])?;
                out.push((v2 << 6) | v3);
            }
        } else if chunk[3] != b'=' {
            return None;
        }
    }
    Some(out)
}

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc5869_hkdf_sha256_test_case_1() {
        // Official RFC 5869 Appendix A.1 test vector
        let ikm = [0x0bu8; 22];
        let salt = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c,
        ];
        let info = [0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9];

        let prk = hkdf_sha256_extract(&salt, &ikm);
        assert_eq!(
            encode_hex(&prk),
            "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5"
        );

        let mut okm = [0u8; 42];
        hkdf_sha256_expand(&prk, &info, &mut okm);
        assert_eq!(
            encode_hex(&okm),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
    }

    #[test]
    fn domain_separation_produces_distinct_subkeys() {
        let master = "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        let auth = derive_domain_key(master, KeyDomain::Auth);
        let orm = derive_domain_key(master, KeyDomain::Orm);
        let storage = derive_domain_key(master, KeyDomain::Storage);
        let queue = derive_domain_key(master, KeyDomain::Queue);
        let sign = derive_domain_key(master, KeyDomain::Sign);
        let broadcast = derive_domain_key(master, KeyDomain::Broadcast);

        let all = [auth, orm, storage, queue, sign, broadcast];
        for i in 0..all.len() {
            for j in (i + 1)..all.len() {
                assert_ne!(all[i], all[j], "domains {i} and {j} must not collide");
            }
        }
    }

    #[test]
    fn base64_decoder_rejects_mid_string_padding() {
        assert!(decode_standard_base64("AA==AA==").is_none());
        assert!(decode_standard_base64("AAA=AAAA").is_none());
        assert_eq!(
            decode_standard_base64("AAAA").as_deref(),
            Some(&[0, 0, 0][..])
        );
    }

    #[test]
    fn base64_prefix_decodes_to_raw_ikm_bytes() {
        // "hello world" in base64 is "aGVsbG8gd29ybGQ="
        assert_eq!(
            decode_key_material("base64:aGVsbG8gd29ybGQ="),
            b"hello world"
        );
        assert_eq!(decode_key_material("plain-secret"), b"plain-secret");
    }

    #[test]
    fn keyring_preserves_primary_and_previous_keys() {
        let ring = DomainKeyRing::from_secrets(
            "new-master-key-1234567890123456",
            &["old-master-key-1234567890123456".to_string()],
            KeyDomain::Storage,
        );
        let keys: Vec<[u8; 32]> = ring.all_keys().copied().collect();
        assert_eq!(keys.len(), 2);
        assert_eq!(
            keys[0],
            derive_domain_key("new-master-key-1234567890123456", KeyDomain::Storage)
        );
        assert_eq!(
            keys[1],
            derive_domain_key("old-master-key-1234567890123456", KeyDomain::Storage)
        );
    }
}
