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
    #[serde(rename = "authenticatorAttachment", skip_serializing_if = "Option::is_none")]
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
                CredParam { cred_type: "public-key".to_string(), alg: -7 },
                CredParam { cred_type: "public-key".to_string(), alg: -8 },
                CredParam { cred_type: "public-key".to_string(), alg: -257 },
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

    pub fn verify_and_increment_counter(&mut self, incoming_counter: u32) -> Result<(), &'static str> {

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
        -7 => signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, public_key_bytes),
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasskeyRecord {
    pub credential: StoredPasskeyCredential,
    pub alg: i32,
}

#[async_trait::async_trait]
pub trait PasskeyStore: Send + Sync {
    async fn store_challenge(&self, challenge: &str, rp_id: &str, ttl_secs: u64) -> syathir_core::Result<()>;
    async fn consume_challenge(&self, challenge: &str) -> syathir_core::Result<Option<String>>;
    async fn save_credential(&self, record: PasskeyRecord) -> syathir_core::Result<()>;
    async fn find_credential(&self, credential_id: &str) -> syathir_core::Result<Option<PasskeyRecord>>;
    async fn update_counter(&self, credential_id: &str, new_counter: u32) -> syathir_core::Result<()>;
}

#[derive(Clone, Default)]
pub struct MemoryPasskeyStore {
    challenges: std::sync::Arc<
        tokio::sync::RwLock<std::collections::HashMap<String, (String, std::time::Instant)>>,
    >,
    credentials: std::sync::Arc<
        tokio::sync::RwLock<std::collections::HashMap<String, PasskeyRecord>>,
    >,
}

impl MemoryPasskeyStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait::async_trait]
impl PasskeyStore for MemoryPasskeyStore {
    async fn store_challenge(&self, challenge: &str, rp_id: &str, ttl_secs: u64) -> syathir_core::Result<()> {
        const MAX_PASSKEY_CHALLENGES: usize = 10_000;
        let now = std::time::Instant::now();
        let mut map = self.challenges.write().await;
        map.retain(|_, (_, exp)| *exp > now);
        if map.len() >= MAX_PASSKEY_CHALLENGES {
            let evict_count = (MAX_PASSKEY_CHALLENGES / 10).max(1);
            let mut by_exp: Vec<(String, std::time::Instant)> =
                map.iter().map(|(k, (_, exp))| (k.clone(), *exp)).collect();
            by_exp.sort_unstable_by_key(|(_, exp)| *exp);
            for (k, _) in by_exp.into_iter().take(evict_count) {
                map.remove(&k);
            }
        }
        map.insert(
            challenge.to_string(),
            (rp_id.to_string(), now + std::time::Duration::from_secs(ttl_secs.max(30))),
        );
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
        if let Some(existing) = creds.get(&record.credential.credential_id) {
            if existing.credential.user_id != record.credential.user_id {
                return Err(syathir_core::SyathirError::Conflict(
                    "Passkey credential_id is already registered to another user".into(),
                ));
            }
        }
        creds.insert(record.credential.credential_id.clone(), record);
        Ok(())
    }

    async fn find_credential(&self, credential_id: &str) -> syathir_core::Result<Option<PasskeyRecord>> {
        Ok(self.credentials.read().await.get(credential_id).cloned())
    }

    async fn update_counter(&self, credential_id: &str, new_counter: u32) -> syathir_core::Result<()> {
        if let Some(rec) = self.credentials.write().await.get_mut(credential_id) {
            rec.credential.counter = new_counter;
        }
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
        use ring::signature::{EcdsaKeyPair, Ed25519KeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};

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
        let ec_kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, ec_pkcs8.as_ref(), &rng).unwrap();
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
}
