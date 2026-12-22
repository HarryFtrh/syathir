use super::connection::redact_url_credentials;
use super::decode::*;
use super::*;

mod pg_decode_tests {
    use super::*;

    fn pg_num(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(digits.len() as u16).to_be_bytes());
        buf.extend_from_slice(&weight.to_be_bytes());
        buf.extend_from_slice(&sign.to_be_bytes());
        buf.extend_from_slice(&dscale.to_be_bytes());
        for d in digits {
            buf.extend_from_slice(&d.to_be_bytes());
        }
        buf
    }

    #[test]
    fn decodes_pg_uuid_binary_correctly() {
        let raw = [
            0x20, 0x00, 0x00, 0x01, 0x00, 0x00, 0x40, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x2a,
        ];
        assert_eq!(
            decode_pg_uuid_bytes(&raw).unwrap(),
            "20000001-0000-4000-8000-00000000002a"
        );
    }

    #[test]
    fn decodes_pg_numeric_binary_exact_precision() {
        assert_eq!(
            decode_pg_numeric_bytes(&pg_num(0, 0x0000, 2, &[])).unwrap(),
            "0.00"
        );

        assert_eq!(
            decode_pg_numeric_bytes(&pg_num(1, 0x0000, 2, &[1, 2500])).unwrap(),
            "12500.00"
        );

        assert_eq!(
            decode_pg_numeric_bytes(&pg_num(0, 0x4000, 2, &[42, 7500])).unwrap(),
            "-42.75"
        );

        assert_eq!(
            decode_pg_numeric_bytes(&pg_num(-1, 0x0000, 4, &[5])).unwrap(),
            "0.0005"
        );

        assert_eq!(
            decode_pg_numeric_bytes(&pg_num(3, 0x0000, 2, &[9999, 9999, 9999, 9999, 9900]))
                .unwrap(),
            "9999999999999999.99"
        );

        assert_eq!(
            decode_pg_numeric_bytes(&pg_num(0, 0xC000, 0, &[])).unwrap(),
            "NaN"
        );
    }

    #[test]
    fn redacts_credentials_in_unsupported_url_error() {
        assert_eq!(
            redact_url_credentials("  oracle://admin:s3cr3t@db.example.com:1521/orcl  "),
            "oracle://***@db.example.com:1521/orcl"
        );
        assert_eq!(
            redact_url_credentials("custom://user:p@ss@host/db?ssl=1"),
            "custom://***@host/db?ssl=1"
        );
        assert_eq!(
            redact_url_credentials("invalid-scheme:no-creds"),
            "invalid-scheme:no-creds"
        );
    }

    #[tokio::test]
    async fn connect_sqlx_case_insensitive_and_redacts_unsupported() {
        let err = DatabaseConnection::connect_sqlx(
            "  ORACLE://secret_user:top_secret@db.internal/prod ",
            &DbOptions::default(),
        )
        .await
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Unsupported DATABASE_URL scheme"), "{msg}");
        assert!(!msg.contains("secret_user"), "{msg}");
        assert!(!msg.contains("top_secret"), "{msg}");
        assert!(msg.contains("ORACLE://***@db.internal/prod"), "{msg}");

        #[cfg(feature = "sqlite")]
        {
            let conn = DatabaseConnection::connect_sqlx(
                "  SQLITE::memory:  ",
                &DbOptions::default().max_connections(1).min_connections(1),
            )
            .await
            .unwrap();
            let fk = conn
                .query_one(Statement::from_string(
                    DatabaseBackend::Sqlite,
                    "PRAGMA foreign_keys",
                ))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(fk.try_get_by_index::<i64>(0).unwrap(), 1);
            let bt = conn
                .query_one(Statement::from_string(
                    DatabaseBackend::Sqlite,
                    "PRAGMA busy_timeout",
                ))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(bt.try_get_by_index::<i64>(0).unwrap(), 5000);
        }
    }
}
