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
    let ec_kp =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, ec_pkcs8.as_ref(), &rng).unwrap();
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
    use ring::signature::{EcdsaKeyPair, Ed25519KeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};

    let rng = SystemRandom::new();
    let auth_data = vec![0x01u8; 37];
    let client_json = br#"{"type":"webauthn.get","challenge":"xyz"}"#;
    let client_hash = Sha256::digest(client_json);
    let mut msg = auth_data.clone();
    msg.extend_from_slice(&client_hash);

    // ES256: wrap 65-byte SEC1 key in fake SPKI header and extract raw 65B key
    let ec_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
    let ec_kp =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, ec_pkcs8.as_ref(), &rng).unwrap();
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
    assert!(
        verify_webauthn_assertion(&extracted_ec, -7, &auth_data, client_json, ec_sig.as_ref())
            .is_ok()
    );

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
    assert!(
        verify_webauthn_assertion(&extracted_ed, -8, &auth_data, client_json, ed_sig.as_ref())
            .is_ok()
    );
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
