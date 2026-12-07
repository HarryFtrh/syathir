//! WebAuthn / FIDO2 Passkeys authentication primitives for Syathir.
//!
//! Provides zero-dependency, standards-compliant WebAuthn / FIDO2 primitives
//! for passwordless biometric authentication (TouchID, FaceID, Windows Hello, YubiKey).

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};

/// Credential algorithm parameter supported by browser WebAuthn.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredParam {
    #[serde(rename = "type")]
    pub cred_type: String,
    pub alg: i32, // -7 for ES256, -257 for RS256
}

/// Relying Party (RP) entity descriptor.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelyingParty {
    pub id: String,
    pub name: String,
}

/// User entity descriptor for credential creation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasskeyUser {
    pub id: String,
    pub name: String,
    #[serde(rename = "displayName")]
    pub display_name: String,
}

/// Authenticator selection criteria.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthenticatorSelection {
    #[serde(rename = "authenticatorAttachment", skip_serializing_if = "Option::is_none")]
    pub authenticator_attachment: Option<String>, // "platform" (TouchID/FaceID) or "cross-platform" (Security key)
    #[serde(rename = "userVerification")]
    pub user_verification: String, // "required" or "preferred"
    #[serde(rename = "residentKey")]
    pub resident_key: String, // "preferred" or "required" (passkey discoverability)
}

/// Registration challenge options sent to client `navigator.credentials.create()`.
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
    /// Create a new registration challenge for passwordless enrollment.
    pub fn new(
        rp_id: impl Into<String>,
        rp_name: impl Into<String>,
        user_id: impl Into<String>,
        user_email: impl Into<String>,
    ) -> Self {
        let mut random_bytes = [0u8; 32];
        if getrandom::fill(&mut random_bytes).is_err() {
            // Fallback only if OS CSPRNG is somehow unavailable
            let fallback = uuid::Uuid::new_v4();
            let fallback2 = uuid::Uuid::new_v4();
            random_bytes[..16].copy_from_slice(fallback.as_bytes());
            random_bytes[16..].copy_from_slice(fallback2.as_bytes());
        }
        let challenge = URL_SAFE_NO_PAD.encode(random_bytes);
        let email = user_email.into();

        Self {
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
                CredParam { cred_type: "public-key".to_string(), alg: -7 },   // ES256
                CredParam { cred_type: "public-key".to_string(), alg: -257 }, // RS256
            ],
            timeout: 60000,
            attestation: "none".to_string(),
            authenticator_selection: AuthenticatorSelection {
                authenticator_attachment: None, // Support both platform (TouchID/Windows Hello) & USB keys
                user_verification: "preferred".to_string(),
                resident_key: "preferred".to_string(),
            },
        }
    }
}

/// Allowed credential descriptor for authentication challenge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllowedCredential {
    #[serde(rename = "type")]
    pub cred_type: String,
    pub id: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub transports: Vec<String>,
}

/// Authentication challenge options sent to client `navigator.credentials.get()`.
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
    /// Create a new authentication challenge for logging in with a passkey.
    pub fn new(rp_id: impl Into<String>, allowed_credential_ids: &[String]) -> Self {
        let mut random_bytes = [0u8; 32];
        if getrandom::fill(&mut random_bytes).is_err() {
            let fallback = uuid::Uuid::new_v4();
            let fallback2 = uuid::Uuid::new_v4();
            random_bytes[..16].copy_from_slice(fallback.as_bytes());
            random_bytes[16..].copy_from_slice(fallback2.as_bytes());
        }
        let challenge = URL_SAFE_NO_PAD.encode(random_bytes);

        let allow_credentials = allowed_credential_ids
            .iter()
            .map(|id| AllowedCredential {
                cred_type: "public-key".to_string(),
                id: id.clone(),
                transports: vec!["internal".to_string(), "hybrid".to_string()],
            })
            .collect();

        Self {
            challenge,
            timeout: 60000,
            rp_id: rp_id.into(),
            allow_credentials,
            user_verification: "preferred".to_string(),
        }
    }
}

/// A registered passkey credential stored in the application database.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredPasskeyCredential {
    pub credential_id: String,
    pub public_key_spki: String,
    pub counter: u32,
    pub user_id: String,
    pub created_at_ms: u64,
}

impl StoredPasskeyCredential {
    /// Verify that the counter is strictly monotonically increasing to guard against cloned authenticators.
    pub fn verify_and_increment_counter(&mut self, incoming_counter: u32) -> Result<(), &'static str> {
        // Authenticators that don't support counters always report 0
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
        );

        assert!(!reg.challenge.is_empty());
        assert_eq!(reg.rp.id, "example.localhost");
        assert_eq!(reg.user.name, "user@example.localhost");
        assert_eq!(reg.pub_key_cred_params.len(), 2);

        let json_str = serde_json::to_string(&reg).unwrap();
        assert!(json_str.contains("pubKeyCredParams"));
        assert!(json_str.contains("authenticatorSelection"));
    }

    #[test]
    fn test_passkey_auth_challenge_and_counter_anti_clone() {
        let cred_ids = vec!["cred_abc123".to_string()];
        let auth = PasskeyAuthenticationChallenge::new("example.localhost", &cred_ids);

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

        // Advancing counter should succeed
        assert!(stored.verify_and_increment_counter(11).is_ok());
        assert_eq!(stored.counter, 11);

        // Decreasing or stale counter should be rejected as clone/replay
        assert!(stored.verify_and_increment_counter(11).is_err());
        assert!(stored.verify_and_increment_counter(9).is_err());
    }
}
