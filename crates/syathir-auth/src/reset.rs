//! Cryptographically signed temporary password reset tokens (HMAC-SHA256).

use hmac::{Hmac, Mac};
use sha2::Sha256;
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

/// Generate an HMAC-SHA256 signed password reset token valid for `expires_in_secs` seconds.
///
/// Token format: `<hex(email)>.<unix_timestamp_exp>.<hex(hmac_signature)>`
pub fn generate_reset_token(email: &str, secret: &str, expires_in_secs: u64) -> Result<String> {
    let exp = chrono::Utc::now().timestamp() as u64 + expires_in_secs;
    let email_hex = hex::encode(email);
    let payload = format!("{email_hex}.{exp}");

    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|e| SyathirError::Config(format!("Invalid HMAC secret: {e}")))?;
    mac.update(payload.as_bytes());
    let signature = hex::encode(mac.finalize().into_bytes());

    Ok(format!("{payload}.{signature}"))
}

/// Verify an HMAC-SHA256 signed password reset token and return the associated email.
///
/// Returns `Err(SyathirError::Unauthorized)` if expired, malformed, or signature does not match.
pub fn verify_reset_token(token: &str, secret: &str) -> Result<String> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err(SyathirError::Unauthorized);
    }
    let email_hex = parts[0];
    let exp_str = parts[1];
    let sig_hex = parts[2];

    let exp: u64 = exp_str.parse().map_err(|_| SyathirError::Unauthorized)?;
    let now = chrono::Utc::now().timestamp() as u64;
    if now > exp {
        return Err(SyathirError::Unauthorized);
    }

    let payload = format!("{email_hex}.{exp}");
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|e| SyathirError::Config(format!("Invalid HMAC secret: {e}")))?;
    mac.update(payload.as_bytes());
    let expected_sig = mac.finalize().into_bytes();
    let provided_sig = hex::decode(sig_hex).map_err(|_| SyathirError::Unauthorized)?;

    if !crate::provider::constant_time_compare(
        &hex::encode(expected_sig),
        &hex::encode(provided_sig),
    ) {
        return Err(SyathirError::Unauthorized);
    }

    let email_bytes = hex::decode(email_hex).map_err(|_| SyathirError::Unauthorized)?;
    let email = String::from_utf8(email_bytes).map_err(|_| SyathirError::Unauthorized)?;

    Ok(email)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_token_lifecycle() {
        let secret = "super-secret-key-12345";
        let email = "admin@example.com";

        let token = generate_reset_token(email, secret, 3600).unwrap();
        let verified = verify_reset_token(&token, secret).unwrap();
        assert_eq!(verified, email);

        // Wrong secret fails
        assert!(verify_reset_token(&token, "wrong-secret").is_err());

        // Tampered token fails
        let tampered = format!("tampered{}", &token[8..]);
        assert!(verify_reset_token(&tampered, secret).is_err());

        // Expired token fails
        let expired_token = generate_reset_token(email, secret, 0).unwrap();
        // Sleep 1s to ensure expired
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert!(verify_reset_token(&expired_token, secret).is_err());
    }
}
