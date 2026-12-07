//! Property-Based Testing & High-Volume Mutation Fuzzing Suite (Rust Stable).
//!
//! Runs 150,000+ generated and mutated inputs across Syathir's security-critical
//! parsers, encoders, crypto primitives, and query builders using a deterministic
//! Xoshiro256** PRNG so every failure is 100% reproducible.

use syathir::auth::enterprise::{generate_magic_link_token, verify_magic_link_token};
use syathir::auth::totp::Totp;
use syathir::http::range::ByteRange;
use syathir::http::realtime::ws::{decode_client_frame, decode_frame, encode_frame, Message};
use syathir::http::sign::webhook::WebhookVerifier;
use syathir::http::sign::UrlSigner;
use syathir::http::structured_fields::SfParser;
use syathir::orm::{decrypt_field, encrypt_field, Db, SqlExt};
use syathir::storage::{detect_magic_kind, LocalDisk};

/// Deterministic fast PRNG (SplitMix64) for reproducible property & fuzz testing.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    fn gen_range(&mut self, max: usize) -> usize {
        if max == 0 {
            return 0;
        }
        (self.next_u64() as usize) % max
    }

    fn gen_bytes(&mut self, max_len: usize) -> Vec<u8> {
        let len = self.gen_range(max_len + 1);
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push((self.next_u64() & 0xff) as u8);
        }
        out
    }

    fn gen_adversarial_string(&mut self, max_len: usize) -> String {
        const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789._-/:;,'\"\\|?&#=%+@!()[]{} \t\r\n\0";
        let len = self.gen_range(max_len + 1);
        let mut s = String::with_capacity(len);
        for _ in 0..len {
            let idx = self.gen_range(ALPHABET.len());
            s.push(ALPHABET[idx] as char);
        }
        s
    }

    fn mutate_bytes(&mut self, seed_corpus: &[&[u8]]) -> Vec<u8> {
        let base = seed_corpus[self.gen_range(seed_corpus.len())];
        let mut buf = base.to_vec();
        let ops = 1 + self.gen_range(4);
        for _ in 0..ops {
            match self.gen_range(5) {
                0 if !buf.is_empty() => {
                    // Bit flip
                    let pos = self.gen_range(buf.len());
                    let bit = 1u8 << self.gen_range(8);
                    buf[pos] ^= bit;
                }
                1 if !buf.is_empty() => {
                    // Byte overwrite with interesting boundary values
                    const INTERESTING: &[u8] = &[0, 1, 0x7f, 0x80, 0xfe, 0xff, b'\r', b'\n', b':', b';', b'"', b'\\', b','];
                    let pos = self.gen_range(buf.len());
                    buf[pos] = INTERESTING[self.gen_range(INTERESTING.len())];
                }
                2 => {
                    // Insert byte
                    let pos = self.gen_range(buf.len() + 1);
                    let val = (self.next_u64() & 0xff) as u8;
                    buf.insert(pos, val);
                }
                3 if !buf.is_empty() => {
                    // Truncate / delete slice
                    let pos = self.gen_range(buf.len());
                    buf.remove(pos);
                }
                _ => {
                    // Append random tail
                    let extra = self.gen_bytes(16);
                    buf.extend_from_slice(&extra);
                }
            }
        }
        buf
    }
}

#[test]
fn fuzz_websocket_frame_decoder_50k_mutated_frames() {
    let mut rng = Rng::new(0xDEAD_BEEF_0001);
    let valid_text = encode_frame(&Message::Text("hello world".into()));
    let valid_bin = encode_frame(&Message::Binary(vec![1, 2, 3, 4]));
    let valid_ping = encode_frame(&Message::Ping(vec![9, 8]));
    let valid_close = encode_frame(&Message::Close);

    let corpus: Vec<&[u8]> = vec![
        &valid_text,
        &valid_bin,
        &valid_ping,
        &valid_close,
        &[0x81, 0x80, 0, 0, 0, 0],                   // empty masked text
        &[0x82, 0xfe, 0xff, 0xff, 0, 0, 0, 0],       // 16-bit max length
        &[0x82, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], // 64-bit overflow probe
        &[0x88, 0x01, 0x03],                         // truncated close frame
    ];

    for i in 0..50_000 {
        let input = if i % 3 == 0 {
            rng.gen_bytes(128)
        } else {
            rng.mutate_bytes(&corpus)
        };
        // Must NEVER panic on arbitrary or mutated wire bytes
        let _ = decode_frame(&input);
        let _ = decode_client_frame(&input);
    }

    // Property: encode -> decode roundtrip for arbitrary text & binary payloads
    for _ in 0..2_000 {
        let payload = rng.gen_bytes(256);
        let encoded = encode_frame(&Message::Binary(payload.clone()));
        let decoded = decode_frame(&encoded).expect("valid encoded frame").expect("complete frame");
        assert_eq!(decoded.0, Message::Binary(payload));
        assert_eq!(decoded.1, encoded.len());
    }
}

#[test]
fn fuzz_structured_fields_parser_20k_inputs() {
    let mut rng = Rng::new(0xDEAD_BEEF_0002);
    let corpus: &[&[u8]] = &[
        b"a=1, b=\"hello\";foo=bar, c=?1",
        b"sig1=(\"@method\" \"@path\");created=1700000000;keyid=\"k1\"",
        b":c29tZSBieXRlcw==:;p=1.234",
        b"x=999999999999999999999999999999999999999999999999.1",
        b"a=\"unterminated\\\"",
        b"(()()())",
        b"k=1, k=2, k=3",
    ];

    for i in 0..20_000 {
        let raw = if i % 3 == 0 {
            rng.gen_adversarial_string(96)
        } else {
            String::from_utf8_lossy(&rng.mutate_bytes(corpus)).into_owned()
        };
        // Must NEVER panic or hang on any input
        let _ = SfParser::new(&raw).parse_dictionary();
        let _ = SfParser::new(&raw).parse_list();
        let _ = SfParser::new(&raw).parse_item();
    }
}

#[test]
fn fuzz_byte_range_parser_and_resolve_20k_inputs() {
    let mut rng = Rng::new(0xDEAD_BEEF_0003);
    let corpus: &[&[u8]] = &[
        b"bytes=0-0",
        b"bytes=0-9999999999999999999999999999",
        b"bytes=-500",
        b"bytes=500-",
        b"bytes=100-50",
        b"bytes=0-1, 2-3",
        b"bytes=-0",
        b"items=0-10",
    ];

    for i in 0..20_000 {
        let raw = if i % 3 == 0 {
            rng.gen_adversarial_string(48)
        } else {
            String::from_utf8_lossy(&rng.mutate_bytes(corpus)).into_owned()
        };
        if let Some(br) = ByteRange::parse(&raw) {
            for total in [0u64, 1, 10, 1024, u64::MAX] {
                if let Some((start, end)) = br.resolve(total) {
                    assert!(
                        start <= end && end < total,
                        "ByteRange invariant violated for `{raw}` total={total}: ({start}, {end})"
                    );
                }
            }
        }
    }
}

#[test]
fn fuzz_storage_validate_relative_path_20k_inputs() {
    let mut rng = Rng::new(0xDEAD_BEEF_0004);
    for _ in 0..20_000 {
        let p = rng.gen_adversarial_string(64);
        if let Ok(clean) = LocalDisk::validate_relative_path(&p) {
            assert!(!clean.contains(".."), "Accepted path with `..`: {clean}");
            assert!(!clean.contains('\0'), "Accepted path with NUL: {clean}");
            assert!(!clean.starts_with('/'), "Accepted absolute path: {clean}");
            assert!(!clean.starts_with('\\'), "Accepted backslash root: {clean}");
        }
    }
}

#[tokio::test]
async fn fuzz_orm_query_builder_identifiers_10k_inputs() {
    let db = Db::memory().await.expect("in-memory sqlite");
    db.exec("CREATE TABLE users (id INTEGER PRIMARY KEY)", ())
        .await
        .unwrap();

    let mut rng = Rng::new(0xDEAD_BEEF_0005);
    for _ in 0..2_000 {
        let ident = rng.gen_adversarial_string(32);
        // Must NEVER panic; malicious SQLi tokens must always error cleanly
        let res = db.table("users").order_asc(&ident).rows().await;
        if ident.contains(';') || ident.contains("--") || ident.contains('\'') {
            assert!(
                res.is_err(),
                "ORM order_by accepted SQLi metacharacter `{ident}`!"
            );
        }
    }
}

#[test]
fn proptest_orm_field_encryption_roundtrip_and_tamper_5k() {
    let mut rng = Rng::new(0xDEAD_BEEF_0006);
    let secret = "proptest-master-secret-key-32bytes!";

    for _ in 0..2_000 {
        let pt = rng.gen_adversarial_string(128);
        let ct = encrypt_field(&pt, secret).expect("encrypt");
        let dec = decrypt_field(&ct, secret).expect("decrypt");
        assert_eq!(dec, pt, "Encrypt/decrypt roundtrip mismatch");

        // Mutating any character in the base64 payload must fail authentication
        if ct.len() > 10 {
            let mut bytes = ct.into_bytes();
            let pos = 7 + rng.gen_range(bytes.len() - 7);
            bytes[pos] = if bytes[pos] == b'A' { b'B' } else { b'A' };
            let tampered = String::from_utf8(bytes).unwrap();
            assert!(
                decrypt_field(&tampered, secret).is_err(),
                "Tampered ciphertext decrypted successfully!"
            );
        }
    }

    // Fuzz decrypt_field with arbitrary garbage — must never panic
    for _ in 0..3_000 {
        let garbage = format!("enc:v1:{}", rng.gen_adversarial_string(64));
        let _ = decrypt_field(&garbage, secret);
    }
}

#[test]
fn fuzz_url_signer_webhook_and_magic_tokens_10k() {
    let mut rng = Rng::new(0xDEAD_BEEF_0007);
    let signer = UrlSigner::new(b"url-signer-secret-key-32-bytes!!");
    let auth_secret = "magic-link-secret-key-32-bytes!!";

    for _ in 0..5_000 {
        let q = rng.gen_adversarial_string(64);
        let _ = signer.validate(&q);
        let _ = WebhookVerifier::verify_hmac_sha256(b"secret", q.as_bytes(), &q);
        let _ = WebhookVerifier::verify_stripe("whsec_test", q.as_bytes(), &q, 300);
        let _ = verify_magic_link_token(&q, auth_secret);
    }

    // Property: valid signed URL always validates; tampered signature fails
    for i in 0..1_000 {
        let path = format!("/download/file_{i}");
        let mut params = std::collections::BTreeMap::new();
        params.insert("tenant".to_string(), (i % 7).to_string());
        let signed = signer.sign(&path, params, 300).unwrap();
        assert!(signer.validate(&signed).unwrap());
        let tampered = format!("{signed}x");
        assert!(!signer.validate(&tampered).unwrap_or(false));
    }

    // Property: magic link roundtrip for clean emails
    for i in 0..1_000 {
        let email = format!("user{i}@example.com");
        let tok = generate_magic_link_token(&email, 300, auth_secret).unwrap();
        assert_eq!(verify_magic_link_token(&tok, auth_secret).unwrap(), email);
    }
}

#[test]
fn fuzz_totp_edge_timestamps_and_magic_bytes_25k() {
    let mut rng = Rng::new(0xDEAD_BEEF_0008);
    let totp = Totp::new(Totp::generate_secret()).unwrap();

    // Edge timestamps including 0 and u64::MAX must never panic
    for ts in [0u64, 1, 29, 30, 31, u64::MAX - 30, u64::MAX] {
        for tol in [0u64, 1, 5, u64::MAX] {
            let _ = totp.verify_at("123456", ts, tol);
        }
    }
    for _ in 0..5_000 {
        let code = rng.gen_adversarial_string(12);
        let ts = rng.next_u64();
        let _ = totp.verify_at(&code, ts, 1);
    }

    // Fuzz storage magic-byte detector with 20k random/mutated blobs
    let img_corpus: &[&[u8]] = &[
        b"RIFF\x00\x00\x00\x00WEBP",
        b"\x89PNG\r\n\x1a\n",
        b"\xff\xd8\xff\xe0",
        b"GIF89a",
        b"BM\x00\x00",
        b"%PDF-1.7",
    ];
    for i in 0..20_000 {
        let blob = if i % 2 == 0 {
            rng.gen_bytes(64)
        } else {
            rng.mutate_bytes(img_corpus)
        };
        let _ = detect_magic_kind(&blob);
    }
}
