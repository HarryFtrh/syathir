//! IETF RFC 7517: JSON Web Key Set (JWKS).
//!
//! Provides data structures and serialization for JSON Web Keys (JWK)
//! and JSON Web Key Sets (JWKS) to enable public key distribution and token verification.

use serde::{Deserialize, Serialize};

/// Cryptographic public key representation complying with RFC 7517.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JwksKey {
    /// Key Type (e.g., `"RSA"`, `"EC"`, `"OKP"`, `"oct"`).
    pub kty: String,
    /// Intended usage (`"sig"` for signature verification, `"enc"` for encryption).
    #[serde(rename = "use", skip_serializing_if = "Option::is_none")]
    pub use_: Option<String>,
    /// Permitted operations (e.g. `["verify"]`, `["sign"]`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_ops: Option<Vec<String>>,
    /// Target cryptographic algorithm (e.g. `"RS256"`, `"ES256"`, `"EdDSA"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alg: Option<String>,
    /// Unique Key ID to match JWT `kid` header parameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kid: Option<String>,

    // RSA specific parameters (Base64urlUInt-encoded)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub e: Option<String>,

    // Elliptic Curve & Edwards-curve parameters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crv: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<String>,
}

impl JwksKey {
    /// Create a public RSA JWK from modulus `n` and exponent `e`.
    pub fn rsa(
        kid: impl Into<String>,
        alg: impl Into<String>,
        n: impl Into<String>,
        e: impl Into<String>,
    ) -> Self {
        Self {
            kty: "RSA".to_string(),
            use_: Some("sig".to_string()),
            key_ops: Some(vec!["verify".to_string()]),
            alg: Some(alg.into()),
            kid: Some(kid.into()),
            n: Some(n.into()),
            e: Some(e.into()),
            crv: None,
            x: None,
            y: None,
        }
    }

    /// Create a public EC (Elliptic Curve, e.g. P-256) JWK.
    pub fn ec(
        kid: impl Into<String>,
        alg: impl Into<String>,
        crv: impl Into<String>,
        x: impl Into<String>,
        y: impl Into<String>,
    ) -> Self {
        Self {
            kty: "EC".to_string(),
            use_: Some("sig".to_string()),
            key_ops: Some(vec!["verify".to_string()]),
            alg: Some(alg.into()),
            kid: Some(kid.into()),
            n: None,
            e: None,
            crv: Some(crv.into()),
            x: Some(x.into()),
            y: Some(y.into()),
        }
    }

    /// Create an OKP (Octet Key Pair, e.g. Ed25519) JWK.
    pub fn okp(
        kid: impl Into<String>,
        alg: impl Into<String>,
        crv: impl Into<String>,
        x: impl Into<String>,
    ) -> Self {
        Self {
            kty: "OKP".to_string(),
            use_: Some("sig".to_string()),
            key_ops: Some(vec!["verify".to_string()]),
            alg: Some(alg.into()),
            kid: Some(kid.into()),
            n: None,
            e: None,
            crv: Some(crv.into()),
            x: Some(x.into()),
            y: None,
        }
    }
}

/// JSON Web Key Set (JWKS) containing a collection of public keys.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct JwksSet {
    pub keys: Vec<JwksKey>,
}

impl JwksSet {
    /// Create an empty JWKS.
    pub fn new() -> Self {
        Self { keys: Vec::new() }
    }

    /// Add a key and return `self` for builder chaining.
    pub fn with_key(mut self, key: JwksKey) -> Self {
        self.keys.push(key);
        self
    }

    /// Append a key in-place.
    pub fn add_key(&mut self, key: JwksKey) -> &mut Self {
        self.keys.push(key);
        self
    }

    /// Find a key by its Key ID (`kid`).
    pub fn find_by_kid(&self, kid: &str) -> Option<&JwksKey> {
        self.keys.iter().find(|k| k.kid.as_deref() == Some(kid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_jwks_serialization_rsa() {
        let key = JwksKey::rsa("auth-key-1", "RS256", "t6x...modulus", "AQAB");
        let set = JwksSet::new().with_key(key);

        let json = serde_json::to_string(&set).unwrap();
        assert!(json.contains("\"kty\":\"RSA\""));
        assert!(json.contains("\"kid\":\"auth-key-1\""));
        assert!(json.contains("\"alg\":\"RS256\""));
        assert!(json.contains("\"n\":\"t6x...modulus\""));
        assert!(json.contains("\"e\":\"AQAB\""));

        let deserialized: JwksSet = serde_json::from_str(&json).unwrap();
        assert_eq!(set, deserialized);
        assert!(deserialized.find_by_kid("auth-key-1").is_some());
    }

    #[test]
    fn test_jwks_serialization_ec_and_okp() {
        let ec_key = JwksKey::ec("ec-1", "ES256", "P-256", "x_coord", "y_coord");
        let okp_key = JwksKey::okp("ed-1", "EdDSA", "Ed25519", "x_coord_ed");

        let mut set = JwksSet::new();
        set.add_key(ec_key);
        set.add_key(okp_key);

        assert_eq!(set.keys.len(), 2);
        assert_eq!(set.find_by_kid("ec-1").unwrap().crv.as_deref(), Some("P-256"));
        assert_eq!(set.find_by_kid("ed-1").unwrap().kty, "OKP");
    }
}
