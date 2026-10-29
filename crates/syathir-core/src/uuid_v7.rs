//! IETF RFC 9562 Time-Ordered UUIDv7 Implementation.
//!
//! Complies with the official [RFC 9562 Section 5.7](https://www.rfc-editor.org/rfc/rfc9562.html#name-uuid-version-7)
//! specification (superseding RFC 4122). UUIDv7 features a 48-bit big-endian millisecond Unix timestamp
//! followed by 74 bits of cryptographically secure random entropy.
//!
//! Because UUIDv7 values are monotonically time-ordered, inserting them as primary keys preserves
//! B-Tree locality in PostgreSQL, MySQL, and SQLite, eliminating index fragmentation.

use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Utilities for generating and parsing RFC 9562 UUIDv7 values.
pub struct UuidV7;

impl UuidV7 {
    /// Generate a new time-ordered RFC 9562 UUIDv7 based on current system time.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Uuid {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        Self::from_timestamp_ms(ts)
    }

    /// Generate a UUIDv7 from an explicit timestamp in milliseconds.
    pub fn from_timestamp_ms(ts_ms: u64) -> Uuid {
        // Obtain cryptographically secure random bytes from OS CSPRNG
        let mut bytes = *Uuid::new_v4().as_bytes();

        // 48-bit big-endian timestamp (bytes 0..6)
        bytes[0] = (ts_ms >> 40) as u8;
        bytes[1] = (ts_ms >> 32) as u8;
        bytes[2] = (ts_ms >> 24) as u8;
        bytes[3] = (ts_ms >> 16) as u8;
        bytes[4] = (ts_ms >> 8) as u8;
        bytes[5] = ts_ms as u8;

        // Version 7: 0b0111 in top 4 bits of byte 6
        bytes[6] = (bytes[6] & 0x0f) | 0x70;

        // Variant 1: 0b10 in top 2 bits of byte 8 (RFC 4122 / RFC 9562 standard)
        bytes[8] = (bytes[8] & 0x3f) | 0x80;

        Uuid::from_bytes(bytes)
    }

    /// Extract the 48-bit Unix timestamp in milliseconds from a UUIDv7.
    pub fn extract_timestamp_ms(uuid: &Uuid) -> u64 {
        let b = uuid.as_bytes();
        ((b[0] as u64) << 40)
            | ((b[1] as u64) << 32)
            | ((b[2] as u64) << 24)
            | ((b[3] as u64) << 16)
            | ((b[4] as u64) << 8)
            | (b[5] as u64)
    }

    /// Check if the given UUID is an RFC 9562 Version 7 UUID.
    pub fn is_v7(uuid: &Uuid) -> bool {
        let b = uuid.as_bytes();
        let ver = b[6] >> 4;
        let var = b[8] >> 6;
        ver == 7 && var == 0b10
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_uuid_v7_generation_and_properties() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;

        let u1 = UuidV7::new();
        assert!(UuidV7::is_v7(&u1));

        let extracted = UuidV7::extract_timestamp_ms(&u1);
        assert!(extracted >= now && extracted <= now + 1000);

        // Verify string representation conforms to standard UUID 8-4-4-4-12 hex format
        let s = u1.to_string();
        assert_eq!(s.len(), 36);
        assert_eq!(&s[14..15], "7"); // Version character is 7
    }

    #[test]
    fn test_uuid_v7_monotonic_time_ordering() {
        let t1 = 1_700_000_000_000u64;
        let t2 = 1_700_000_001_000u64;

        let u1 = UuidV7::from_timestamp_ms(t1);
        let u2 = UuidV7::from_timestamp_ms(t2);

        assert!(u1 < u2, "Earlier UUIDv7 must be strictly less than later UUIDv7");
        assert_eq!(UuidV7::extract_timestamp_ms(&u1), t1);
        assert_eq!(UuidV7::extract_timestamp_ms(&u2), t2);
    }
}
