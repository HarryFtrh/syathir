use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::signature;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredParam {
    #[serde(rename = "type")]
    pub cred_type: String,
    pub alg: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelyingParty {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasskeyUser {
    pub id: String,
    pub name: String,
    #[serde(rename = "displayName")]
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthenticatorSelection {
    #[serde(
        rename = "authenticatorAttachment",
        skip_serializing_if = "Option::is_none"
    )]
    pub authenticator_attachment: Option<String>,
    #[serde(rename = "userVerification")]
    pub user_verification: String,
    #[serde(rename = "residentKey")]
    pub resident_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasskeyRegistrationChallenge {
    pub challenge: String,
    pub rp: RelyingParty,
    pub user: PasskeyUser,
    #[serde(rename = "pubKeyCredParams")]
    pub pub_key_cred_params: Vec<CredParam>,
    pub timeout: u64,
    #[serde(rename = "attestation")]
    pub attestation: String,
    #[serde(rename = "authenticatorSelection")]
    pub authenticator_selection: AuthenticatorSelection,
}

impl PasskeyRegistrationChallenge {
    pub fn new(
        rp_id: impl Into<String>,
        rp_name: impl Into<String>,
        user_id: impl Into<String>,
        user_email: impl Into<String>,
    ) -> syathir_core::Result<Self> {
        let mut random_bytes = [0u8; 32];
        getrandom::fill(&mut random_bytes).map_err(|e| {
            syathir_core::SyathirError::Internal(format!(
                "OS CSPRNG error generating passkey registration challenge: {e}"
            ))
        })?;
        let challenge = URL_SAFE_NO_PAD.encode(random_bytes);
        let email = user_email.into();

        Ok(Self {
            challenge,
            rp: RelyingParty {
                id: rp_id.into(),
                name: rp_name.into(),
            },
            user: PasskeyUser {
                id: user_id.into(),
                name: email.clone(),
                display_name: email,
            },
            pub_key_cred_params: vec![
                CredParam {
                    cred_type: "public-key".to_string(),
                    alg: -7,
                },
                CredParam {
                    cred_type: "public-key".to_string(),
                    alg: -8,
                },
                CredParam {
                    cred_type: "public-key".to_string(),
                    alg: -257,
                },
            ],
            timeout: 60000,
            attestation: "none".to_string(),
            authenticator_selection: AuthenticatorSelection {
                authenticator_attachment: None,
                user_verification: "preferred".to_string(),
                resident_key: "preferred".to_string(),
            },
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllowedCredential {
    #[serde(rename = "type")]
    pub cred_type: String,
    pub id: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub transports: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasskeyAuthenticationChallenge {
    pub challenge: String,
    pub timeout: u64,
    #[serde(rename = "rpId")]
    pub rp_id: String,
    #[serde(rename = "allowCredentials")]
    pub allow_credentials: Vec<AllowedCredential>,
    #[serde(rename = "userVerification")]
    pub user_verification: String,
}

impl PasskeyAuthenticationChallenge {
    pub fn new(
        rp_id: impl Into<String>,
        allowed_credential_ids: &[String],
    ) -> syathir_core::Result<Self> {
        let mut random_bytes = [0u8; 32];
        getrandom::fill(&mut random_bytes).map_err(|e| {
            syathir_core::SyathirError::Internal(format!(
                "OS CSPRNG error generating passkey authentication challenge: {e}"
            ))
        })?;
        let challenge = URL_SAFE_NO_PAD.encode(random_bytes);

        let allow_credentials = allowed_credential_ids
            .iter()
            .map(|id| AllowedCredential {
                cred_type: "public-key".to_string(),
                id: id.clone(),
                transports: vec!["internal".to_string(), "hybrid".to_string()],
            })
            .collect();

        Ok(Self {
            challenge,
            timeout: 60000,
            rp_id: rp_id.into(),
            allow_credentials,
            user_verification: "preferred".to_string(),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredPasskeyCredential {
    pub credential_id: String,
    pub public_key_spki: String,
    pub counter: u32,
    pub user_id: String,
    pub created_at_ms: u64,
}

impl StoredPasskeyCredential {
    pub fn verify_and_increment_counter(
        &mut self,
        incoming_counter: u32,
    ) -> Result<(), &'static str> {
        if self.counter == 0 && incoming_counter == 0 {
            return Ok(());
        }
        if incoming_counter <= self.counter {
            return Err("Replay attack detected: passkey sign counter did not advance");
        }
        self.counter = incoming_counter;
        Ok(())
    }
}

pub fn verify_webauthn_assertion(
    public_key_bytes: &[u8],
    alg: i32,
    authenticator_data: &[u8],
    client_data_json: &[u8],
    signature_bytes: &[u8],
) -> Result<(), &'static str> {
    if authenticator_data.len() < 37 {
        return Err("Authenticator data is too short");
    }
    let client_hash = Sha256::digest(client_data_json);
    let mut signed_data = Vec::with_capacity(authenticator_data.len() + 32);
    signed_data.extend_from_slice(authenticator_data);
    signed_data.extend_from_slice(&client_hash);

    let key = match alg {
        -7 => {
            signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, public_key_bytes)
        }
        -8 => signature::UnparsedPublicKey::new(&signature::ED25519, public_key_bytes),
        -257 => signature::UnparsedPublicKey::new(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            public_key_bytes,
        ),
        _ => {
            return Err(
                "Unsupported COSE WebAuthn algorithm (supported: -7 ES256, -8 EdDSA, -257 RS256)",
            );
        }
    };
    key.verify(&signed_data, signature_bytes)
        .map_err(|_| "Invalid passkey assertion signature")
}

/// Validates WebAuthn registration attestation statements (`none` or `packed` self-attestation).
pub fn verify_attestation_statement(
    fmt: &str,
    authenticator_data: &[u8],
    client_data_json: &[u8],
    alg: i32,
    public_key_bytes: &[u8],
    signature_bytes: Option<&[u8]>,
) -> Result<(), &'static str> {
    if authenticator_data.len() < 37 {
        return Err("Authenticator data is too short");
    }
    // Check User Present (UP) bit 0x01 and Attested Credential Data (AT) bit 0x40 on registration.
    let flags = authenticator_data[32];
    if (flags & 0x01) == 0 {
        return Err("Authenticator data missing User Present (UP) flag");
    }
    if (flags & 0x40) == 0 {
        return Err("Authenticator data missing Attested Credential Data (AT) flag");
    }
    match fmt {
        "none" => Ok(()),
        "packed" => {
            let sig = signature_bytes.ok_or("Packed attestation requires a signature")?;
            verify_webauthn_assertion(
                public_key_bytes,
                alg,
                authenticator_data,
                client_data_json,
                sig,
            )
        }
        _ => Err("Unsupported WebAuthn attestation format (supported: none, packed)"),
    }
}

/// Encodes a DER length field into `out`.
fn der_push_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else if len <= 0xffff {
        let b = (len as u16).to_be_bytes();
        out.push(0x82);
        out.push(b[0]);
        out.push(b[1]);
    } else {
        let b = (len as u32).to_be_bytes();
        out.push(0x84);
        out.extend_from_slice(&b);
    }
}

/// Encodes a positive unsigned big-endian integer as an ASN.1 DER `INTEGER` TLV.
fn der_push_unsigned_int(out: &mut Vec<u8>, raw: &[u8]) {
    let trimmed = strip_leading_zeros(raw);
    let body = if trimmed.is_empty() {
        &[0u8][..]
    } else {
        trimmed
    };
    let needs_pad = (body[0] & 0x80) != 0;
    let total_len = body.len() + usize::from(needs_pad);
    out.push(0x02); // INTEGER
    der_push_len(out, total_len);
    if needs_pad {
        out.push(0x00);
    }
    out.extend_from_slice(body);
}

/// Encodes RSA `(n, e)` into canonical PKCS#1 DER `RSAPublicKey ::= SEQUENCE { INTEGER n, INTEGER e }`.
fn build_rsa_pkcs1_der(n: &[u8], e: &[u8]) -> Vec<u8> {
    let mut inner = Vec::with_capacity(n.len() + e.len() + 16);
    der_push_unsigned_int(&mut inner, n);
    der_push_unsigned_int(&mut inner, e);
    let mut seq = Vec::with_capacity(inner.len() + 8);
    seq.push(0x30); // SEQUENCE
    der_push_len(&mut seq, inner.len());
    seq.extend_from_slice(&inner);
    seq
}

/// Verifies that the CBOR-encoded COSE_Key at the start of `cose_bytes` (extracted from
/// `authenticatorData[55 + cred_id_len..]`) matches the submitted `expected_alg` and
/// `pub_key_bytes` (raw key bytes or DER/SPKI ending with the raw key bytes), and returns
/// the canonical raw key bytes expected by `ring::signature::UnparsedPublicKey`:
/// - `-7` (ES256): 65-byte uncompressed SEC1 (`0x04 || x || y`)
/// - `-8` (EdDSA): 32-byte raw Ed25519 public key (`x`)
/// - `-257` (RS256): PKCS#1 DER `SEQUENCE { INTEGER n, INTEGER e }`
pub fn extract_and_verify_cose_public_key(
    cose_bytes: &[u8],
    expected_alg: i32,
    pub_key_bytes: &[u8],
) -> Result<Vec<u8>, &'static str> {
    let cose = parse_cose_key_map(cose_bytes)?;
    if cose.alg != Some(i64::from(expected_alg)) {
        return Err("COSE public key algorithm does not match submitted alg");
    }
    match expected_alg {
        -7 => {
            if cose.kty != Some(2) || cose.crv != Some(1) {
                return Err("COSE ES256 key must have kty=2 (EC2) and crv=1 (P-256)");
            }
            let x = cose
                .param_neg2_bytes
                .ok_or("COSE ES256 key missing x coordinate")?;
            let y = cose
                .param_neg3_bytes
                .ok_or("COSE ES256 key missing y coordinate")?;
            if x.len() != 32 || y.len() != 32 {
                return Err("COSE ES256 coordinates must be 32 bytes each");
            }
            let mut sec1 = [0u8; 65];
            sec1[0] = 0x04;
            sec1[1..33].copy_from_slice(x);
            sec1[33..65].copy_from_slice(y);
            if pub_key_bytes == sec1.as_slice() || pub_key_bytes.ends_with(&sec1) {
                Ok(sec1.to_vec())
            } else {
                Err("COSE ES256 public key does not match submitted public_key_b64")
            }
        }
        -8 => {
            if cose.kty != Some(1) || cose.crv != Some(6) {
                return Err("COSE EdDSA key must have kty=1 (OKP) and crv=6 (Ed25519)");
            }
            let x = cose
                .param_neg2_bytes
                .ok_or("COSE EdDSA key missing x coordinate")?;
            if x.len() != 32 {
                return Err("COSE EdDSA public key must be 32 bytes");
            }
            if pub_key_bytes == x || pub_key_bytes.ends_with(x) {
                Ok(x.to_vec())
            } else {
                Err("COSE EdDSA public key does not match submitted public_key_b64")
            }
        }
        -257 => {
            if cose.kty != Some(3) {
                return Err("COSE RS256 key must have kty=3 (RSA)");
            }
            let n = cose
                .param_neg1_bytes
                .ok_or("COSE RS256 key missing modulus n")?;
            let e = cose
                .param_neg2_bytes
                .ok_or("COSE RS256 key missing exponent e")?;
            let n_trimmed = strip_leading_zeros(n);
            let e_trimmed = strip_leading_zeros(e);
            if n_trimmed.len() < 256 || e_trimmed.is_empty() {
                return Err("COSE RS256 key parameters are invalid");
            }
            let matches_rsa = pub_key_bytes
                .windows(n_trimmed.len())
                .position(|w| w == n_trimmed)
                .is_some_and(|idx| {
                    let rest = &pub_key_bytes[idx + n_trimmed.len()..];
                    rest.windows(e_trimmed.len()).any(|w| w == e_trimmed)
                });
            if matches_rsa {
                Ok(build_rsa_pkcs1_der(n_trimmed, e_trimmed))
            } else {
                Err("COSE RS256 public key does not match submitted public_key_b64")
            }
        }
        _ => Err("Unsupported COSE WebAuthn algorithm (supported: -7 ES256, -8 EdDSA, -257 RS256)"),
    }
}

/// Verifies that the CBOR-encoded COSE_Key at the start of `cose_bytes` (extracted from
/// `authenticatorData[55 + cred_id_len..]`) matches the submitted `expected_alg` and
/// `pub_key_bytes` (raw key bytes or DER/SPKI ending with the raw key bytes).
pub fn verify_cose_public_key_binding(
    cose_bytes: &[u8],
    expected_alg: i32,
    pub_key_bytes: &[u8],
) -> Result<(), &'static str> {
    extract_and_verify_cose_public_key(cose_bytes, expected_alg, pub_key_bytes).map(|_| ())
}

struct ParsedCoseKey<'a> {
    kty: Option<i64>,
    alg: Option<i64>,
    crv: Option<i64>,
    param_neg1_bytes: Option<&'a [u8]>,
    param_neg2_bytes: Option<&'a [u8]>,
    param_neg3_bytes: Option<&'a [u8]>,
}

fn strip_leading_zeros(bytes: &[u8]) -> &[u8] {
    let first_non_zero = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len());
    &bytes[first_non_zero..]
}

fn cbor_read_arg(data: &[u8], pos: &mut usize, ai: u8) -> Result<u64, &'static str> {
    match ai {
        0..=23 => Ok(u64::from(ai)),
        24 => {
            let b = *data.get(*pos).ok_or("Truncated CBOR 1-byte argument")?;
            *pos += 1;
            Ok(u64::from(b))
        }
        25 => {
            let slice = data
                .get(*pos..*pos + 2)
                .ok_or("Truncated CBOR 2-byte argument")?;
            *pos += 2;
            Ok(u64::from(u16::from_be_bytes([slice[0], slice[1]])))
        }
        26 => {
            let slice = data
                .get(*pos..*pos + 4)
                .ok_or("Truncated CBOR 4-byte argument")?;
            *pos += 4;
            Ok(u64::from(u32::from_be_bytes([
                slice[0], slice[1], slice[2], slice[3],
            ])))
        }
        27 => {
            let slice = data
                .get(*pos..*pos + 8)
                .ok_or("Truncated CBOR 8-byte argument")?;
            *pos += 8;
            Ok(u64::from_be_bytes([
                slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
            ]))
        }
        _ => Err("Unsupported CBOR additional info in COSE_Key"),
    }
}

fn cbor_read_int(data: &[u8], pos: &mut usize) -> Result<i64, &'static str> {
    let head = *data
        .get(*pos)
        .ok_or("Unexpected EOF reading CBOR integer")?;
    *pos += 1;
    let major = head >> 5;
    let ai = head & 0x1f;
    let arg = cbor_read_arg(data, pos, ai)?;
    let val = i64::try_from(arg).map_err(|_| "CBOR integer overflow")?;
    match major {
        0 => Ok(val),
        1 => (-1i64)
            .checked_sub(val)
            .ok_or("CBOR negative integer overflow"),
        _ => Err("Expected CBOR integer"),
    }
}

fn cbor_read_bytes<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8], &'static str> {
    let head = *data
        .get(*pos)
        .ok_or("Unexpected EOF reading CBOR byte string")?;
    *pos += 1;
    let major = head >> 5;
    let ai = head & 0x1f;
    if major != 2 {
        return Err("Expected CBOR byte string");
    }
    let len = usize::try_from(cbor_read_arg(data, pos, ai)?).map_err(|_| "CBOR length overflow")?;
    let end = pos.checked_add(len).ok_or("CBOR byte string overflow")?;
    let slice = data.get(*pos..end).ok_or("Truncated CBOR byte string")?;
    *pos = end;
    Ok(slice)
}

fn cbor_skip_value(data: &[u8], pos: &mut usize, depth: usize) -> Result<(), &'static str> {
    if depth > 8 {
        return Err("CBOR nesting depth exceeded in COSE_Key");
    }
    let head = *data.get(*pos).ok_or("Unexpected EOF skipping CBOR value")?;
    *pos += 1;
    let major = head >> 5;
    let ai = head & 0x1f;
    match major {
        0 | 1 => {
            let _ = cbor_read_arg(data, pos, ai)?;
            Ok(())
        }
        2 | 3 => {
            let len = usize::try_from(cbor_read_arg(data, pos, ai)?)
                .map_err(|_| "CBOR length overflow")?;
            let end = pos.checked_add(len).ok_or("CBOR slice overflow")?;
            if end > data.len() {
                return Err("Truncated CBOR string in COSE_Key");
            }
            *pos = end;
            Ok(())
        }
        4 => {
            let count = usize::try_from(cbor_read_arg(data, pos, ai)?)
                .map_err(|_| "CBOR array length overflow")?;
            for _ in 0..count {
                cbor_skip_value(data, pos, depth + 1)?;
            }
            Ok(())
        }
        5 => {
            let count = usize::try_from(cbor_read_arg(data, pos, ai)?)
                .map_err(|_| "CBOR map length overflow")?;
            for _ in 0..count {
                cbor_skip_value(data, pos, depth + 1)?;
                cbor_skip_value(data, pos, depth + 1)?;
            }
            Ok(())
        }
        6 => {
            let _ = cbor_read_arg(data, pos, ai)?;
            cbor_skip_value(data, pos, depth + 1)
        }
        7 => {
            let extra = match ai {
                0..=23 => 0,
                24 => 1,
                25 => 2,
                26 => 4,
                27 => 8,
                _ => return Err("Unsupported CBOR simple/float value in COSE_Key"),
            };
            let end = pos.checked_add(extra).ok_or("CBOR float overflow")?;
            if end > data.len() {
                return Err("Truncated CBOR simple/float value in COSE_Key");
            }
            *pos = end;
            Ok(())
        }
        _ => Err("Invalid CBOR major type"),
    }
}

fn parse_cose_key_map(data: &[u8]) -> Result<ParsedCoseKey<'_>, &'static str> {
    let mut pos = 0usize;
    let head = *data.get(pos).ok_or("Empty COSE_Key in authenticatorData")?;
    pos += 1;
    if (head >> 5) != 5 {
        return Err("COSE_Key in authenticatorData must be a CBOR map");
    }
    let pair_count = usize::try_from(cbor_read_arg(data, &mut pos, head & 0x1f)?)
        .map_err(|_| "COSE_Key map length overflow")?;
    if pair_count == 0 || pair_count > 64 {
        return Err("COSE_Key map entry count is out of bounds");
    }

    let mut parsed = ParsedCoseKey {
        kty: None,
        alg: None,
        crv: None,
        param_neg1_bytes: None,
        param_neg2_bytes: None,
        param_neg3_bytes: None,
    };

    for _ in 0..pair_count {
        let key_head = *data.get(pos).ok_or("Truncated COSE_Key map entry")?;
        let key_major = key_head >> 5;
        if key_major == 0 || key_major == 1 {
            let key = cbor_read_int(data, &mut pos)?;
            match key {
                1 => parsed.kty = Some(cbor_read_int(data, &mut pos)?),
                3 => parsed.alg = Some(cbor_read_int(data, &mut pos)?),
                -1 => {
                    let val_head = *data.get(pos).ok_or("Truncated COSE_Key value for key -1")?;
                    let val_major = val_head >> 5;
                    if val_major == 0 || val_major == 1 {
                        parsed.crv = Some(cbor_read_int(data, &mut pos)?);
                    } else if val_major == 2 {
                        parsed.param_neg1_bytes = Some(cbor_read_bytes(data, &mut pos)?);
                    } else {
                        return Err("Unexpected CBOR type for COSE_Key parameter -1");
                    }
                }
                -2 => parsed.param_neg2_bytes = Some(cbor_read_bytes(data, &mut pos)?),
                -3 => parsed.param_neg3_bytes = Some(cbor_read_bytes(data, &mut pos)?),
                _ => cbor_skip_value(data, &mut pos, 0)?,
            }
        } else {
            cbor_skip_value(data, &mut pos, 0)?;
            cbor_skip_value(data, &mut pos, 0)?;
        }
    }

    Ok(parsed)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasskeyRecord {
    pub credential: StoredPasskeyCredential,
    pub alg: i32,
}

#[async_trait::async_trait]
pub trait PasskeyStore: Send + Sync {
    async fn store_challenge(
        &self,
        challenge: &str,
        rp_id: &str,
        ttl_secs: u64,
    ) -> syathir_core::Result<()>;
    async fn consume_challenge(&self, challenge: &str) -> syathir_core::Result<Option<String>>;
    async fn save_credential(&self, record: PasskeyRecord) -> syathir_core::Result<()>;
    async fn find_credential(
        &self,
        credential_id: &str,
    ) -> syathir_core::Result<Option<PasskeyRecord>>;
    /// Atomically advance the credential's signature counter using compare-and-swap semantics.
    /// SQL implementations MUST execute:
    /// `UPDATE <table> SET sign_count = ? WHERE credential_id = ? AND (sign_count < ? OR (? = 0 AND sign_count = 0))`
    /// and return `Err(SyathirError::Conflict(_))` if 0 rows were affected.
    async fn update_counter(
        &self,
        credential_id: &str,
        new_counter: u32,
    ) -> syathir_core::Result<()>;
}

#[derive(Clone)]
pub struct MemoryPasskeyStore {
    challenges: std::sync::Arc<
        tokio::sync::RwLock<std::collections::HashMap<String, (String, std::time::Instant)>>,
    >,
    credentials:
        std::sync::Arc<tokio::sync::RwLock<std::collections::HashMap<String, PasskeyRecord>>>,
    max_challenges: usize,
}

impl Default for MemoryPasskeyStore {
    fn default() -> Self {
        let max_challenges = syathir_core::env_parse("AUTH_PASSKEY_MAX_CHALLENGES", 10_000usize)
            .unwrap_or(10_000)
            .max(16);
        Self {
            challenges: std::sync::Arc::new(tokio::sync::RwLock::new(
                std::collections::HashMap::new(),
            )),
            credentials: std::sync::Arc::new(tokio::sync::RwLock::new(
                std::collections::HashMap::new(),
            )),
            max_challenges,
        }
    }
}

impl MemoryPasskeyStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_challenges(mut self, max_challenges: usize) -> Self {
        self.max_challenges = max_challenges.max(16);
        self
    }
}

#[async_trait::async_trait]
impl PasskeyStore for MemoryPasskeyStore {
    async fn store_challenge(
        &self,
        challenge: &str,
        rp_id: &str,
        ttl_secs: u64,
    ) -> syathir_core::Result<()> {
        let now = std::time::Instant::now();
        let mut map = self.challenges.write().await;
        map.retain(|_, (_, exp)| *exp > now);
        if map.len() >= self.max_challenges {
            let evict_count = (self.max_challenges / 10).max(1);
            let mut by_exp: Vec<(String, std::time::Instant)> =
                map.iter().map(|(k, (_, exp))| (k.clone(), *exp)).collect();
            by_exp.sort_unstable_by_key(|(_, exp)| *exp);
            for (k, _) in by_exp.into_iter().take(evict_count) {
                map.remove(&k);
            }
        }
        let expires_at = now
            .checked_add(std::time::Duration::from_secs(ttl_secs.max(30)))
            .unwrap_or(now);
        map.insert(challenge.to_string(), (rp_id.to_string(), expires_at));
        Ok(())
    }

    async fn consume_challenge(&self, challenge: &str) -> syathir_core::Result<Option<String>> {
        let now = std::time::Instant::now();
        let mut map = self.challenges.write().await;
        map.retain(|_, (_, exp)| *exp > now);
        Ok(map.remove(challenge).map(|(rp_id, _)| rp_id))
    }

    async fn save_credential(&self, record: PasskeyRecord) -> syathir_core::Result<()> {
        let mut creds = self.credentials.write().await;
        if creds.contains_key(&record.credential.credential_id) {
            return Err(syathir_core::SyathirError::Conflict(
                "Passkey credential_id is already registered".into(),
            ));
        }
        creds.insert(record.credential.credential_id.clone(), record);
        Ok(())
    }

    async fn find_credential(
        &self,
        credential_id: &str,
    ) -> syathir_core::Result<Option<PasskeyRecord>> {
        Ok(self.credentials.read().await.get(credential_id).cloned())
    }

    async fn update_counter(
        &self,
        credential_id: &str,
        new_counter: u32,
    ) -> syathir_core::Result<()> {
        let mut creds = self.credentials.write().await;
        let Some(rec) = creds.get_mut(credential_id) else {
            return Err(syathir_core::SyathirError::NotFound(
                "Passkey credential not found".into(),
            ));
        };
        let cur = rec.credential.counter;
        if !(new_counter > cur || (new_counter == 0 && cur == 0)) {
            return Err(syathir_core::SyathirError::Conflict(
                "Replay attack detected: passkey sign counter did not advance".into(),
            ));
        }
        rec.credential.counter = new_counter;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_passkey_registration_challenge_generation() {
        let reg = PasskeyRegistrationChallenge::new(
            "example.localhost",
            "Example App",
            "usr_123",
            "user@example.localhost",
        )
        .unwrap();

        assert!(!reg.challenge.is_empty());
        assert_eq!(reg.rp.id, "example.localhost");
        assert_eq!(reg.user.name, "user@example.localhost");
        assert_eq!(reg.pub_key_cred_params.len(), 3);

        let json_str = serde_json::to_string(&reg).unwrap();
        assert!(json_str.contains("pubKeyCredParams"));
        assert!(json_str.contains("authenticatorSelection"));
    }

    #[test]
    fn test_passkey_auth_challenge_and_counter_anti_clone() {
        let cred_ids = vec!["cred_abc123".to_string()];
        let auth = PasskeyAuthenticationChallenge::new("example.localhost", &cred_ids).unwrap();

        assert!(!auth.challenge.is_empty());
        assert_eq!(auth.allow_credentials.len(), 1);
        assert_eq!(auth.allow_credentials[0].id, "cred_abc123");

        let mut stored = StoredPasskeyCredential {
            credential_id: "cred_abc123".to_string(),
            public_key_spki: "base64_pub_key".to_string(),
            counter: 10,
            user_id: "usr_123".to_string(),
            created_at_ms: 1000,
        };

        assert!(stored.verify_and_increment_counter(11).is_ok());
        assert_eq!(stored.counter, 11);

        assert!(stored.verify_and_increment_counter(11).is_err());
        assert!(stored.verify_and_increment_counter(9).is_err());
    }

    #[test]
    fn test_verify_webauthn_assertion_es256_and_ed25519() {
        use ring::rand::SystemRandom;
        use ring::signature::{
            EcdsaKeyPair, Ed25519KeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING,
        };

        let rng = SystemRandom::new();
        let auth_data = vec![0x01u8; 37];
        let client_json = br#"{"type":"webauthn.get","challenge":"abc"}"#;
        let client_hash = Sha256::digest(client_json);
        let mut msg = auth_data.clone();
        msg.extend_from_slice(&client_hash);

        let ed_pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let ed_kp = Ed25519KeyPair::from_pkcs8(ed_pkcs8.as_ref()).unwrap();
        let ed_sig = ed_kp.sign(&msg);
        assert!(verify_webauthn_assertion(
            ed_kp.public_key().as_ref(),
            -8,
            &auth_data,
            client_json,
            ed_sig.as_ref()
        )
        .is_ok());
        assert!(verify_webauthn_assertion(
            ed_kp.public_key().as_ref(),
            -8,
            &auth_data,
            br#"{"tampered":true}"#,
            ed_sig.as_ref()
        )
        .is_err());

        let ec_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let ec_kp =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, ec_pkcs8.as_ref(), &rng)
                .unwrap();
        let ec_sig = ec_kp.sign(&rng, &msg).unwrap();
        assert!(verify_webauthn_assertion(
            ec_kp.public_key().as_ref(),
            -7,
            &auth_data,
            client_json,
            ec_sig.as_ref()
        )
        .is_ok());
    }

    #[test]
    fn test_verify_cose_public_key_binding_es256_and_ed25519() {
        // ES256 COSE_Key map: {1: 2, 3: -7, -1: 1, -2: x(32B), -3: y(32B)}
        let x = [0x11u8; 32];
        let y = [0x22u8; 32];
        let mut cose_es256 = vec![
            0xa5, // map(5)
            0x01, 0x02, // 1: 2 (EC2)
            0x03, 0x26, // 3: -7 (ES256)
            0x20, 0x01, // -1: 1 (P-256)
            0x21, 0x58, 0x20, // -2: bytes(32)
        ];
        cose_es256.extend_from_slice(&x);
        cose_es256.extend_from_slice(&[0x22, 0x58, 0x20]); // -3: bytes(32)
        cose_es256.extend_from_slice(&y);

        let mut sec1 = vec![0x04];
        sec1.extend_from_slice(&x);
        sec1.extend_from_slice(&y);
        assert!(verify_cose_public_key_binding(&cose_es256, -7, &sec1).is_ok());

        // SPKI-wrapped suffix match
        let mut spki_es256 = vec![0x30, 0x59, 0x30, 0x13];
        spki_es256.extend_from_slice(&sec1);
        assert!(verify_cose_public_key_binding(&cose_es256, -7, &spki_es256).is_ok());

        // Mismatched public key must be rejected
        let mut wrong_sec1 = sec1.clone();
        wrong_sec1[1] ^= 0xff;
        assert!(verify_cose_public_key_binding(&cose_es256, -7, &wrong_sec1).is_err());

        // EdDSA COSE_Key map: {1: 1, 3: -8, -1: 6, -2: x(32B)}
        let ed_pub = [0x33u8; 32];
        let mut cose_ed = vec![
            0xa4, // map(4)
            0x01, 0x01, // 1: 1 (OKP)
            0x03, 0x27, // 3: -8 (EdDSA)
            0x20, 0x06, // -1: 6 (Ed25519)
            0x21, 0x58, 0x20, // -2: bytes(32)
        ];
        cose_ed.extend_from_slice(&ed_pub);
        assert!(verify_cose_public_key_binding(&cose_ed, -8, &ed_pub).is_ok());
        assert!(verify_cose_public_key_binding(&cose_ed, -8, &[0x44u8; 32]).is_err());
        assert!(verify_cose_public_key_binding(&cose_ed, -7, &ed_pub).is_err());
    }

    #[test]
    fn test_extract_canonical_raw_keys_from_spki_and_verify_assertion() {
        use ring::rand::SystemRandom;
        use ring::signature::{
            EcdsaKeyPair, Ed25519KeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING,
        };

        let rng = SystemRandom::new();
        let auth_data = vec![0x01u8; 37];
        let client_json = br#"{"type":"webauthn.get","challenge":"xyz"}"#;
        let client_hash = Sha256::digest(client_json);
        let mut msg = auth_data.clone();
        msg.extend_from_slice(&client_hash);

        // ES256: wrap 65-byte SEC1 key in fake SPKI header and extract raw 65B key
        let ec_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let ec_kp =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, ec_pkcs8.as_ref(), &rng)
                .unwrap();
        let ec_raw = ec_kp.public_key().as_ref();
        assert_eq!(ec_raw.len(), 65);
        let mut cose_es256 = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        cose_es256.extend_from_slice(&ec_raw[1..33]);
        cose_es256.extend_from_slice(&[0x22, 0x58, 0x20]);
        cose_es256.extend_from_slice(&ec_raw[33..65]);
        let mut spki_es256 = vec![0x30, 0x59, 0x30, 0x13, 0x06, 0x07];
        spki_es256.extend_from_slice(ec_raw);

        let extracted_ec = extract_and_verify_cose_public_key(&cose_es256, -7, &spki_es256)
            .expect("ES256 raw key extraction");
        assert_eq!(extracted_ec, ec_raw);
        let ec_sig = ec_kp.sign(&rng, &msg).unwrap();
        assert!(verify_webauthn_assertion(
            &extracted_ec,
            -7,
            &auth_data,
            client_json,
            ec_sig.as_ref()
        )
        .is_ok());

        // Ed25519: wrap 32-byte raw key in fake SPKI header and extract raw 32B key
        let ed_pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let ed_kp = Ed25519KeyPair::from_pkcs8(ed_pkcs8.as_ref()).unwrap();
        let ed_raw = ed_kp.public_key().as_ref();
        assert_eq!(ed_raw.len(), 32);
        let mut cose_ed = vec![0xa4, 0x01, 0x01, 0x03, 0x27, 0x20, 0x06, 0x21, 0x58, 0x20];
        cose_ed.extend_from_slice(ed_raw);
        let mut spki_ed = vec![0x30, 0x2a, 0x30, 0x05, 0x03, 0x21, 0x00];
        spki_ed.extend_from_slice(ed_raw);

        let extracted_ed = extract_and_verify_cose_public_key(&cose_ed, -8, &spki_ed)
            .expect("Ed25519 raw key extraction");
        assert_eq!(extracted_ed, ed_raw);
        let ed_sig = ed_kp.sign(&msg);
        assert!(verify_webauthn_assertion(
            &extracted_ed,
            -8,
            &auth_data,
            client_json,
            ed_sig.as_ref()
        )
        .is_ok());
    }

    #[tokio::test]
    async fn test_memory_passkey_store_update_counter_atomic_cas() {
        let store = MemoryPasskeyStore::new();
        store
            .save_credential(PasskeyRecord {
                credential: StoredPasskeyCredential {
                    credential_id: "cred-cas".into(),
                    public_key_spki: "pk".into(),
                    counter: 5,
                    user_id: "1".into(),
                    created_at_ms: 0,
                },
                alg: -7,
            })
            .await
            .unwrap();
        assert!(store.update_counter("cred-cas", 6).await.is_ok());
        assert!(store.update_counter("cred-cas", 6).await.is_err());
        assert!(store.update_counter("cred-cas", 4).await.is_err());
        assert!(store.update_counter("missing", 1).await.is_err());
    }
}
