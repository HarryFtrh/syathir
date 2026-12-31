#[cfg(feature = "database")]
use super::store::{
    decrypt_totp_secret, encrypt_totp_secret, TOTP_ENC_PREFIX_V1, TOTP_ENC_PREFIX_V2,
};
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
