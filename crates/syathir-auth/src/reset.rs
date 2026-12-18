use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

fn derive_signing_key(secret: &str, binding: &str) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    hasher.update(b":password_binding:");
    hasher.update(binding.as_bytes());
    hasher.finalize().to_vec()
}

pub fn generate_reset_token_bound(
    email: &str,
    password_binding: &str,
    secret: &str,
    expires_in_secs: u64,
) -> Result<String> {
    if secret.len() < 16 {
        return Err(SyathirError::Config(
            "Reset token secret must be at least 16 bytes".into(),
        ));
    }
    let exp = (chrono::Utc::now().timestamp().max(0) as u64).saturating_add(expires_in_secs);
    let email_hex = hex::encode(email);
    let payload = format!("{email_hex}.{exp}");

    let key = derive_signing_key(secret, password_binding);
    let mut mac = HmacSha256::new_from_slice(&key)
        .map_err(|e| SyathirError::Config(format!("Invalid HMAC secret: {e}")))?;
    mac.update(payload.as_bytes());
    let signature = hex::encode(mac.finalize().into_bytes());

    Ok(format!("{payload}.{signature}"))
}

pub fn verify_reset_token_bound(
    token: &str,
    password_binding: &str,
    secret: &str,
) -> Result<String> {
    if secret.len() < 16 {
        return Err(SyathirError::Config(
            "Reset token secret must be at least 16 bytes".into(),
        ));
    }
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err(SyathirError::Unauthorized);
    }
    let email_hex = parts[0];
    let exp_str = parts[1];
    let sig_hex = parts[2];

    let exp: u64 = exp_str.parse().map_err(|_| SyathirError::Unauthorized)?;
    if exp_str != exp.to_string() {
        return Err(SyathirError::Unauthorized);
    }
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    if now > exp {
        return Err(SyathirError::Unauthorized);
    }

    let payload = format!("{email_hex}.{exp}");
    let key = derive_signing_key(secret, password_binding);
    let mut mac = HmacSha256::new_from_slice(&key)
        .map_err(|e| SyathirError::Config(format!("Invalid HMAC secret: {e}")))?;
    mac.update(payload.as_bytes());
    let provided_sig = hex::decode(sig_hex).map_err(|_| SyathirError::Unauthorized)?;

    mac.verify_slice(&provided_sig)
        .map_err(|_| SyathirError::Unauthorized)?;

    let email_bytes = hex::decode(email_hex).map_err(|_| SyathirError::Unauthorized)?;
    let email = String::from_utf8(email_bytes).map_err(|_| SyathirError::Unauthorized)?;

    Ok(email)
}

pub fn extract_token_email(token: &str) -> Result<String> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err(SyathirError::Unauthorized);
    }
    let email_hex = parts[0];
    let exp_str = parts[1];
    let exp: u64 = exp_str.parse().map_err(|_| SyathirError::Unauthorized)?;
    if exp_str != exp.to_string() {
        return Err(SyathirError::Unauthorized);
    }
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    if now > exp {
        return Err(SyathirError::Unauthorized);
    }
    let email_bytes = hex::decode(email_hex).map_err(|_| SyathirError::Unauthorized)?;
    String::from_utf8(email_bytes).map_err(|_| SyathirError::Unauthorized)
}

pub fn generate_reset_token(email: &str, secret: &str, expires_in_secs: u64) -> Result<String> {
    generate_reset_token_bound(email, "", secret, expires_in_secs)
}

pub fn verify_reset_token(token: &str, secret: &str) -> Result<String> {
    verify_reset_token_bound(token, "", secret)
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

        assert!(verify_reset_token(&token, "wrong-secret").is_err());

        let tampered = format!("tampered{}", &token[8..]);
        assert!(verify_reset_token(&tampered, secret).is_err());

        let expired_token = generate_reset_token(email, secret, 0).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert!(verify_reset_token(&expired_token, secret).is_err());
    }

    #[test]
    fn reset_token_password_binding_prevents_replay() {
        let secret = "super-secret-key-12345";
        let email = "user@example.com";
        let old_pwd_hash = "$argon2id$v=19$m=19456,t=2,p=1$oldhash123";
        let new_pwd_hash = "$argon2id$v=19$m=19456,t=2,p=1$newhash456";

        let token = generate_reset_token_bound(email, old_pwd_hash, secret, 3600).unwrap();

        let verified = verify_reset_token_bound(&token, old_pwd_hash, secret).unwrap();
        assert_eq!(verified, email);

        assert!(verify_reset_token_bound(&token, new_pwd_hash, secret).is_err());
    }
}
