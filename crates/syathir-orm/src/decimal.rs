use std::cmp::Ordering;
use std::fmt;
use std::ops::{Add, Mul, Neg, Sub};
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::driver::{DbErr, QueryResult, TryGetable, Value};
use crate::sql::IntoParam;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundingMode {
    /// Round ties away from zero (commercial rounding: `2.5 -> 3`, `-2.5 -> -3`).
    HalfUp,
    /// Round ties to the nearest even digit (Banker's rounding: `2.5 -> 2`, `3.5 -> 4`).
    HalfEven,
    /// Round toward negative infinity (`2.1 -> 2`, `-2.1 -> -3`).
    Floor,
    /// Round toward positive infinity (`2.1 -> 3`, `-2.1 -> -2`).
    Ceil,
}

#[derive(Clone, Copy, Eq)]
pub struct Decimal {
    mantissa: i128,
    scale: u8,
}

const MAX_SCALE: u8 = 28;

fn pow10(exp: u8) -> Option<i128> {
    10_i128.checked_pow(u32::from(exp))
}

/// Format `n` into base-10 ASCII digits in `buf[start..39]`, with trailing zeros
/// trimmed at `end` (`buf[start..end]`). Original digit count is `39 - start`.
fn format_u128_digits(mut n: u128) -> ([u8; 39], usize, usize) {
    let mut buf = [0u8; 39];
    if n == 0 {
        buf[38] = b'0';
        return (buf, 38, 39);
    }
    let mut start = 39;
    while n > 0 {
        start -= 1;
        buf[start] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    let mut end = 39;
    while end > start && buf[end - 1] == b'0' {
        end -= 1;
    }
    (buf, start, end)
}

impl Decimal {
    pub const fn new(mantissa: i128, scale: u8) -> Self {
        Self { mantissa, scale }
    }

    pub const fn zero() -> Self {
        Self {
            mantissa: 0,
            scale: 0,
        }
    }

    pub const fn from_i64(v: i64) -> Self {
        Self {
            mantissa: v as i128,
            scale: 0,
        }
    }

    pub const fn mantissa(&self) -> i128 {
        self.mantissa
    }

    pub const fn scale(&self) -> u8 {
        self.scale
    }

    pub const fn is_zero(&self) -> bool {
        self.mantissa == 0
    }

    pub const fn is_negative(&self) -> bool {
        self.mantissa < 0
    }

    pub const fn is_positive(&self) -> bool {
        self.mantissa > 0
    }

    /// Returns the absolute value, saturating at `i128::MAX` if `mantissa == i128::MIN`.
    /// Use [`Self::checked_abs`] to detect overflow.
    pub const fn abs(&self) -> Self {
        Self {
            mantissa: self.mantissa.saturating_abs(),
            scale: self.scale,
        }
    }

    /// Checked absolute value returning `None` if `mantissa == i128::MIN`.
    pub const fn checked_abs(self) -> Option<Self> {
        match self.mantissa.checked_abs() {
            Some(m) => Some(Self {
                mantissa: m,
                scale: self.scale,
            }),
            None => None,
        }
    }

    /// Checked negation returning `None` if `mantissa == i128::MIN`.
    pub const fn checked_neg(self) -> Option<Self> {
        match self.mantissa.checked_neg() {
            Some(m) => Some(Self {
                mantissa: m,
                scale: self.scale,
            }),
            None => None,
        }
    }

    pub fn normalize(mut self) -> Self {
        if self.mantissa == 0 {
            return Self::zero();
        }
        while self.scale > 0 && self.mantissa % 10 == 0 {
            self.mantissa /= 10;
            self.scale -= 1;
        }
        self
    }

    pub fn round(self, target_scale: u8) -> Self {
        self.round_with(target_scale, RoundingMode::HalfUp)
    }

    /// Round this [`Decimal`] to `target_scale` fractional digits using the specified [`RoundingMode`].
    pub fn round_with(self, target_scale: u8, mode: RoundingMode) -> Self {
        if target_scale >= self.scale {
            return self;
        }
        let diff = self.scale - target_scale;
        let Some(factor) = pow10(diff) else {
            let mantissa = match mode {
                RoundingMode::Floor if self.mantissa < 0 => -1,
                RoundingMode::Ceil if self.mantissa > 0 => 1,
                _ => 0,
            };
            return Self {
                mantissa,
                scale: target_scale,
            };
        };
        let half = factor / 2;
        let q = self.mantissa / factor;
        let rem = self.mantissa % factor;
        let r = rem.abs();
        let adjusted = match mode {
            RoundingMode::HalfUp => {
                if r >= half {
                    if self.mantissa >= 0 {
                        q + 1
                    } else {
                        q - 1
                    }
                } else {
                    q
                }
            }
            RoundingMode::HalfEven => {
                if r > half || (r == half && q % 2 != 0) {
                    if self.mantissa >= 0 {
                        q + 1
                    } else {
                        q - 1
                    }
                } else {
                    q
                }
            }
            RoundingMode::Floor => {
                if rem < 0 {
                    q - 1
                } else {
                    q
                }
            }
            RoundingMode::Ceil => {
                if rem > 0 {
                    q + 1
                } else {
                    q
                }
            }
        };
        Self {
            mantissa: adjusted,
            scale: target_scale,
        }
    }

    /// Exact decimal division rounded half-away-from-zero to `scale` decimal places.
    /// Returns `None` if `rhs` is zero, `scale > MAX_SCALE`, or intermediate arithmetic overflows.
    pub fn checked_div(self, rhs: Self, scale: u8) -> Option<Self> {
        if rhs.is_zero() || scale > MAX_SCALE {
            return None;
        }
        if self.is_zero() {
            return Some(Self { mantissa: 0, scale });
        }
        let a = self.normalize();
        let b = rhs.normalize();
        let exp = i32::from(scale) + i32::from(b.scale) - i32::from(a.scale);
        let (num, den) = if exp >= 0 {
            let factor = pow10(u8::try_from(exp).ok()?)?;
            (a.mantissa.checked_mul(factor)?, b.mantissa)
        } else {
            let factor = pow10(u8::try_from(-exp).ok()?)?;
            (a.mantissa, b.mantissa.checked_mul(factor)?)
        };
        let mut q = num.checked_div(den)?;
        let r = num.checked_rem(den)?;
        let r_abs = r.unsigned_abs();
        let d_abs = den.unsigned_abs();
        // Compare 2 * r_abs >= d_abs without overflow (0 <= r_abs < d_abs).
        if r_abs >= d_abs - r_abs {
            let negative = (num < 0) ^ (den < 0);
            q = if negative {
                q.checked_sub(1)?
            } else {
                q.checked_add(1)?
            };
        }
        Some(Self { mantissa: q, scale })
    }

    fn try_align(a: Self, b: Self) -> Option<(i128, i128, u8)> {
        if a.scale == b.scale {
            return Some((a.mantissa, b.mantissa, a.scale));
        }
        let a_norm = a.normalize();
        let b_norm = b.normalize();
        if a_norm.scale == b_norm.scale {
            return Some((a_norm.mantissa, b_norm.mantissa, a_norm.scale));
        }
        if a_norm.scale < b_norm.scale {
            let factor = pow10(b_norm.scale - a_norm.scale)?;
            let scaled = a_norm.mantissa.checked_mul(factor)?;
            Some((scaled, b_norm.mantissa, b_norm.scale))
        } else {
            let factor = pow10(a_norm.scale - b_norm.scale)?;
            let scaled = b_norm.mantissa.checked_mul(factor)?;
            Some((a_norm.mantissa, scaled, a_norm.scale))
        }
    }

    /// Checked addition returning `None` on overflow instead of silently saturating.
    pub fn checked_add(self, rhs: Self) -> Option<Self> {
        let (a, b, scale) = Self::try_align(self, rhs)?;
        Some(Self {
            mantissa: a.checked_add(b)?,
            scale,
        })
    }

    /// Checked subtraction returning `None` on overflow instead of silently saturating.
    pub fn checked_sub(self, rhs: Self) -> Option<Self> {
        let (a, b, scale) = Self::try_align(self, rhs)?;
        Some(Self {
            mantissa: a.checked_sub(b)?,
            scale,
        })
    }

    /// Checked multiplication returning `None` on overflow instead of silently saturating.
    pub fn checked_mul(self, rhs: Self) -> Option<Self> {
        let a = self.normalize();
        let b = rhs.normalize();
        let total_scale = a.scale.checked_add(b.scale)?;
        let mantissa = a.mantissa.checked_mul(b.mantissa)?;
        let raw = Self {
            mantissa,
            scale: total_scale,
        };
        if total_scale > MAX_SCALE {
            Some(raw.round(MAX_SCALE))
        } else {
            Some(raw)
        }
    }

    fn align(a: Self, b: Self) -> (i128, i128, u8) {
        if a.scale == b.scale {
            return (a.mantissa, b.mantissa, a.scale);
        }
        if a.scale < b.scale {
            let diff = b.scale - a.scale;
            if let Some(factor) = pow10(diff) {
                if let Some(scaled) = a.mantissa.checked_mul(factor) {
                    return (scaled, b.mantissa, b.scale);
                }
            }
            let a_norm = a.normalize();
            let b_norm = b.normalize();
            if a_norm.scale < b_norm.scale {
                let target = b_norm.scale.min(a_norm.scale.saturating_add(MAX_SCALE));
                let b_adj = b_norm.round(target);
                let d = b_adj.scale.saturating_sub(a_norm.scale);
                let f = pow10(d).unwrap_or(1);
                (
                    a_norm.mantissa.saturating_mul(f),
                    b_adj.mantissa,
                    b_adj.scale,
                )
            } else {
                let target = a_norm.scale.min(b_norm.scale.saturating_add(MAX_SCALE));
                let a_adj = a_norm.round(target);
                let d = a_adj.scale.saturating_sub(b_norm.scale);
                let f = pow10(d).unwrap_or(1);
                (
                    a_adj.mantissa,
                    b_norm.mantissa.saturating_mul(f),
                    a_adj.scale,
                )
            }
        } else {
            let (b_m, a_m, s) = Self::align(b, a);
            (a_m, b_m, s)
        }
    }
}

impl Default for Decimal {
    fn default() -> Self {
        Self::zero()
    }
}

impl PartialEq for Decimal {
    fn eq(&self, other: &Self) -> bool {
        let a = self.normalize();
        let b = other.normalize();
        a.mantissa == b.mantissa && a.scale == b.scale
    }
}

impl std::hash::Hash for Decimal {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let n = self.normalize();
        n.mantissa.hash(state);
        n.scale.hash(state);
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let sign_a = self.mantissa.signum();
        let sign_b = other.mantissa.signum();
        if sign_a != sign_b {
            return sign_a.cmp(&sign_b);
        }
        if sign_a == 0 {
            return Ordering::Equal;
        }
        // Exact scientific-notation comparison works for all (i128, u8), including
        // i128::MIN and scale > 38, without overflow or saturation.
        let (buf_a, start_a, end_a) = format_u128_digits(self.mantissa.unsigned_abs());
        let (buf_b, start_b, end_b) = format_u128_digits(other.mantissa.unsigned_abs());
        let exp_a = (39 - start_a) as i32 - 1 - i32::from(self.scale);
        let exp_b = (39 - start_b) as i32 - 1 - i32::from(other.scale);
        let mag_ord = exp_a
            .cmp(&exp_b)
            .then_with(|| buf_a[start_a..end_a].cmp(&buf_b[start_b..end_b]));
        if sign_a < 0 {
            mag_ord.reverse()
        } else {
            mag_ord
        }
    }
}

/// Saturating decimal addition operator.
///
/// On `i128` overflow or extreme scale differences (> `MAX_SCALE`), values saturate/round
/// instead of panicking. Use [`Decimal::checked_add`] for exact overflow-checked arithmetic.
impl Add for Decimal {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        let (a, b, scale) = Self::align(self, rhs);
        Self {
            mantissa: a.saturating_add(b),
            scale,
        }
    }
}

/// Saturating decimal subtraction operator.
///
/// On `i128` overflow or extreme scale differences (> `MAX_SCALE`), values saturate/round
/// instead of panicking. Use [`Decimal::checked_sub`] for exact overflow-checked arithmetic.
impl Sub for Decimal {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self::Output {
        let (a, b, scale) = Self::align(self, rhs);
        Self {
            mantissa: a.saturating_sub(b),
            scale,
        }
    }
}

/// Saturating decimal negation operator (saturates `i128::MIN` to `i128::MAX`).
///
/// Use [`Decimal::checked_neg`] for exact overflow-checked negation.
impl Neg for Decimal {
    type Output = Self;

    fn neg(self) -> Self::Output {
        Self {
            mantissa: self.mantissa.saturating_neg(),
            scale: self.scale,
        }
    }
}

/// Saturating decimal multiplication operator (rounds when total scale exceeds `MAX_SCALE`).
///
/// Use [`Decimal::checked_mul`] for exact overflow-checked multiplication.
impl Mul for Decimal {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self::Output {
        let total_scale = self.scale.saturating_add(rhs.scale);
        let raw = Self {
            mantissa: self.mantissa.saturating_mul(rhs.mantissa),
            scale: total_scale,
        };
        if total_scale > MAX_SCALE {
            raw.round(MAX_SCALE)
        } else {
            raw
        }
    }
}

impl FromStr for Decimal {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err("empty decimal string".to_string());
        }
        let (neg, body) = if let Some(rest) = trimmed.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = trimmed.strip_prefix('+') {
            (false, rest)
        } else {
            (false, trimmed)
        };
        if body.is_empty() {
            return Err(format!("invalid decimal `{s}`"));
        }

        let (int_part, frac_part) = match body.split_once('.') {
            Some((i, f)) => {
                if f.contains('.') {
                    return Err(format!("multiple decimal points in `{s}`"));
                }
                (i, f)
            }
            None => (body, ""),
        };

        if int_part.is_empty() && frac_part.is_empty() {
            return Err(format!("invalid decimal `{s}`"));
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(format!("non-digit characters in decimal `{s}`"));
        }
        if frac_part.len() > usize::from(MAX_SCALE) {
            return Err(format!("decimal scale exceeds {MAX_SCALE} digits in `{s}`"));
        }

        let combined = if neg {
            format!("-{int_part}{frac_part}")
        } else {
            format!("{int_part}{frac_part}")
        };
        let mantissa: i128 = combined
            .parse()
            .map_err(|e| format!("decimal overflow `{s}`: {e}"))?;
        Ok(Self {
            mantissa,
            scale: frac_part.len() as u8,
        })
    }
}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.scale == 0 {
            return write!(f, "{}", self.mantissa);
        }
        let neg = self.mantissa < 0;
        let digits = self.mantissa.unsigned_abs().to_string();
        let scale = usize::from(self.scale);
        if neg {
            f.write_str("-")?;
        }
        if digits.len() <= scale {
            f.write_str("0.")?;
            for _ in 0..(scale - digits.len()) {
                f.write_str("0")?;
            }
            f.write_str(&digits)
        } else {
            let split = digits.len() - scale;
            write!(f, "{}.{}", &digits[..split], &digits[split..])
        }
    }
}

impl fmt::Debug for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Decimal({self})")
    }
}

impl Serialize for Decimal {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Decimal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        const RAW_VALUE_TOKEN: &str = "$serde_json::private::RawValue";
        const NUMBER_TOKEN: &str = "$serde_json::private::Number";

        struct DecimalVisitor;

        impl<'de> serde::de::Visitor<'de> for DecimalVisitor {
            type Value = Decimal;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a decimal string or number")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Decimal, E> {
                v.parse().map_err(E::custom)
            }

            fn visit_string<E: serde::de::Error>(
                self,
                v: String,
            ) -> std::result::Result<Decimal, E> {
                v.parse().map_err(E::custom)
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Decimal, E> {
                Ok(Decimal::from_i64(v))
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Decimal, E> {
                Ok(Decimal::new(i128::from(v), 0))
            }

            fn visit_i128<E: serde::de::Error>(self, v: i128) -> std::result::Result<Decimal, E> {
                Ok(Decimal::new(v, 0))
            }

            fn visit_u128<E: serde::de::Error>(self, v: u128) -> std::result::Result<Decimal, E> {
                let m =
                    i128::try_from(v).map_err(|_| E::custom(format!("decimal overflow: `{v}`")))?;
                Ok(Decimal::new(m, 0))
            }

            fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Decimal, E> {
                if !v.is_finite() {
                    return Err(E::custom("non-finite float cannot be converted to Decimal"));
                }
                v.to_string().parse().map_err(E::custom)
            }

            fn visit_newtype_struct<D2: Deserializer<'de>>(
                self,
                inner: D2,
            ) -> std::result::Result<Decimal, D2::Error> {
                inner.deserialize_any(self)
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Decimal, A::Error> {
                match map.next_key::<String>()? {
                    Some(key) if key == RAW_VALUE_TOKEN => {
                        let raw: String = map.next_value()?;
                        let trimmed = raw.trim();
                        if trimmed.starts_with('"') {
                            let s: String =
                                serde_json::from_str(trimmed).map_err(serde::de::Error::custom)?;
                            s.parse().map_err(serde::de::Error::custom)
                        } else {
                            if !trimmed
                                .bytes()
                                .next()
                                .is_some_and(|b| b.is_ascii_digit() || b == b'-')
                            {
                                return Err(serde::de::Error::custom(format!(
                                    "expected decimal string or number, got `{trimmed}`"
                                )));
                            }
                            trimmed.parse().map_err(serde::de::Error::custom)
                        }
                    }
                    Some(key) if key == NUMBER_TOKEN => {
                        let num_str: String = map.next_value()?;
                        num_str.parse().map_err(serde::de::Error::custom)
                    }
                    Some(_) | None => Err(serde::de::Error::invalid_type(
                        serde::de::Unexpected::Map,
                        &self,
                    )),
                }
            }
        }

        deserializer.deserialize_newtype_struct(RAW_VALUE_TOKEN, DecimalVisitor)
    }
}

impl From<i64> for Decimal {
    fn from(v: i64) -> Self {
        Self::from_i64(v)
    }
}

impl From<i32> for Decimal {
    fn from(v: i32) -> Self {
        Self::from_i64(i64::from(v))
    }
}

impl From<Decimal> for Value {
    fn from(v: Decimal) -> Self {
        Value::String(Some(Box::new(v.to_string())))
    }
}

impl From<Option<Decimal>> for Value {
    fn from(v: Option<Decimal>) -> Self {
        Value::String(v.map(|d| Box::new(d.to_string())))
    }
}

impl IntoParam for Decimal {
    fn into_param(self) -> Value {
        Value::from(self)
    }
}

impl TryGetable for Decimal {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        if let Ok(s) = String::try_get_by_name(row, col) {
            return s.parse().map_err(DbErr::custom);
        }
        if let Ok(i) = i64::try_get_by_name(row, col) {
            return Ok(Self::from_i64(i));
        }
        if let Ok(f) = f64::try_get_by_name(row, col) {
            return f.to_string().parse().map_err(DbErr::custom);
        }
        Err(DbErr::custom(format!(
            "Failed to decode column `{col}` as Decimal"
        )))
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        if let Ok(s) = String::try_get_by_idx(row, idx) {
            return s.parse().map_err(DbErr::custom);
        }
        if let Ok(i) = i64::try_get_by_idx(row, idx) {
            return Ok(Self::from_i64(i));
        }
        if let Ok(f) = f64::try_get_by_idx(row, idx) {
            return f.to_string().parse().map_err(DbErr::custom);
        }
        Err(DbErr::custom(format!(
            "Failed to decode column #{idx} as Decimal"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_decimal_arithmetic_and_rounding() {
        let a: Decimal = "0.1".parse().unwrap();
        let b: Decimal = "0.2".parse().unwrap();
        let c: Decimal = "0.3".parse().unwrap();
        assert_eq!(a + b, c);
        assert_eq!((a + b).to_string(), "0.3");

        let price: Decimal = "12500.50".parse().unwrap();
        let qty: Decimal = "3".parse().unwrap();
        assert_eq!((price * qty).to_string(), "37501.50");

        let tax = (price * "0.11".parse::<Decimal>().unwrap()).round(2);
        assert_eq!(tax.to_string(), "1375.06");

        let neg: Decimal = "-0.05".parse().unwrap();
        assert_eq!(neg.to_string(), "-0.05");
        assert_eq!(
            (neg + "0.10".parse::<Decimal>().unwrap()).to_string(),
            "0.05"
        );
    }

    #[test]
    fn serde_roundtrip_accepts_string_and_number() {
        let d: Decimal = "999999999999.99".parse().unwrap();
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(json, "\"999999999999.99\"");
        let parsed: Decimal = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, d);
        let from_num: Decimal = serde_json::from_str("42.5").unwrap();
        assert_eq!(from_num.to_string(), "42.5");
    }

    #[test]
    fn checked_div_and_extreme_scale_alignment() {
        let ten: Decimal = "10".parse().unwrap();
        let four: Decimal = "4".parse().unwrap();
        assert_eq!(ten.checked_div(four, 2).unwrap().to_string(), "2.50");

        let one: Decimal = "1".parse().unwrap();
        let three: Decimal = "3".parse().unwrap();
        assert_eq!(one.checked_div(three, 4).unwrap().to_string(), "0.3333");

        let two: Decimal = "2".parse().unwrap();
        assert_eq!(two.checked_div(three, 4).unwrap().to_string(), "0.6667");

        let neg_one: Decimal = "-1".parse().unwrap();
        assert_eq!(neg_one.checked_div(two, 0).unwrap().to_string(), "-1");

        assert!(ten.checked_div(Decimal::zero(), 2).is_none());
        assert!(ten.checked_div(four, MAX_SCALE + 1).is_none());

        // Extreme scale difference (> 38) should not silently drop factor to 1
        let tiny = Decimal::new(1, 45);
        let sum = one + tiny;
        assert_eq!(sum.round(0), one);
    }

    #[test]
    fn ord_is_exact_for_scale_over_38_and_extreme_values() {
        let one = Decimal::from_i64(1);
        let tiny_5 = Decimal::new(5, 45);
        let tiny_49 = Decimal::new(49, 46);
        let ten_45 = Decimal::new(10, 45);
        let one_44 = Decimal::new(1, 44);

        assert_eq!(tiny_5.cmp(&one), Ordering::Less);
        assert_eq!(one.cmp(&tiny_5), Ordering::Greater);
        assert_eq!(tiny_5.cmp(&tiny_49), Ordering::Greater);
        assert_eq!(ten_45.cmp(&one_44), Ordering::Equal);
        assert_eq!(
            Decimal::new(-1, 45).cmp(&Decimal::new(-2, 45)),
            Ordering::Greater
        );
        assert_eq!(Decimal::new(0, 80).cmp(&Decimal::zero()), Ordering::Equal);
        assert_eq!(
            Decimal::new(1, 255).cmp(&Decimal::new(2, 255)),
            Ordering::Less
        );
        assert_eq!(
            Decimal::new(i128::MIN, 0).cmp(&Decimal::new(i128::MIN + 1, 0)),
            Ordering::Less
        );
        assert_eq!(
            Decimal::new(i128::MIN, 255).cmp(&Decimal::zero()),
            Ordering::Less
        );
    }

    #[test]
    fn checked_ops_reject_overflow_and_parse_i128_min() {
        let max = Decimal::new(i128::MAX, 0);
        let min = Decimal::new(i128::MIN, 0);
        let one = Decimal::from_i64(1);

        assert!(max.checked_add(one).is_none());
        assert!(min.checked_sub(one).is_none());
        assert!(max.checked_mul(Decimal::from_i64(2)).is_none());
        assert!(min.checked_div(Decimal::from_i64(-1), 0).is_none());
        assert!(min.checked_neg().is_none());
        assert!(min.checked_abs().is_none());

        let parsed_min: Decimal = "-170141183460469231731687303715884105728".parse().unwrap();
        assert_eq!(parsed_min.mantissa(), i128::MIN);
        assert_eq!(parsed_min.scale(), 0);
        let parsed_min_scaled: Decimal =
            "-170141183460469231731687303715884105.728".parse().unwrap();
        assert_eq!(parsed_min_scaled.mantissa(), i128::MIN);
        assert_eq!(parsed_min_scaled.scale(), 3);
        assert!("170141183460469231731687303715884105728"
            .parse::<Decimal>()
            .is_err());
        assert!("-170141183460469231731687303715884105729"
            .parse::<Decimal>()
            .is_err());
    }

    #[test]
    fn serde_deserializes_json_numbers_from_raw_text() {
        // 32 significant digits would lose precision if routed through f64 (15-17 digits).
        let exact: Decimal = serde_json::from_str("12345678901234567890.123456789012").unwrap();
        assert_eq!(exact.to_string(), "12345678901234567890.123456789012");

        let min: Decimal =
            serde_json::from_str("-170141183460469231731687303715884105728").unwrap();
        assert_eq!(min.mantissa(), i128::MIN);

        let umax: Decimal = serde_json::from_str("18446744073709551615").unwrap();
        assert_eq!(umax.to_string(), "18446744073709551615");

        let from_val: Decimal = serde_json::from_value(serde_json::json!("77.05")).unwrap();
        assert_eq!(from_val.to_string(), "77.05");

        assert!(serde_json::from_str::<Decimal>("true").is_err());
        assert!(serde_json::from_str::<Decimal>("null").is_err());
        assert!(serde_json::from_str::<Decimal>("{}").is_err());
    }

    #[test]
    fn rounding_modes_handle_ties_and_signed_values() {
        let d25: Decimal = "2.5".parse().unwrap();
        let d35: Decimal = "3.5".parse().unwrap();
        let dm25: Decimal = "-2.5".parse().unwrap();
        let d21: Decimal = "2.1".parse().unwrap();
        let dm21: Decimal = "-2.1".parse().unwrap();

        assert_eq!(d25.round_with(0, RoundingMode::HalfUp).to_string(), "3");
        assert_eq!(dm25.round_with(0, RoundingMode::HalfUp).to_string(), "-3");

        assert_eq!(d25.round_with(0, RoundingMode::HalfEven).to_string(), "2");
        assert_eq!(d35.round_with(0, RoundingMode::HalfEven).to_string(), "4");
        assert_eq!(dm25.round_with(0, RoundingMode::HalfEven).to_string(), "-2");

        assert_eq!(d21.round_with(0, RoundingMode::Floor).to_string(), "2");
        assert_eq!(dm21.round_with(0, RoundingMode::Floor).to_string(), "-3");

        assert_eq!(d21.round_with(0, RoundingMode::Ceil).to_string(), "3");
        assert_eq!(dm21.round_with(0, RoundingMode::Ceil).to_string(), "-2");

        // Scale difference > 38 (where pow10(diff) overflows i128)
        let neg_tiny = Decimal::new(-1, 45);
        let pos_tiny = Decimal::new(1, 45);
        assert_eq!(
            neg_tiny.round_with(0, RoundingMode::Floor),
            Decimal::new(-1, 0)
        );
        assert_eq!(
            pos_tiny.round_with(0, RoundingMode::Ceil),
            Decimal::new(1, 0)
        );
        assert_eq!(
            pos_tiny.round_with(0, RoundingMode::Floor),
            Decimal::new(0, 0)
        );
        assert_eq!(
            neg_tiny.round_with(0, RoundingMode::Ceil),
            Decimal::new(0, 0)
        );
        assert_eq!(
            neg_tiny.round_with(2, RoundingMode::Floor),
            Decimal::new(-1, 2)
        );
        assert_eq!(
            pos_tiny.round_with(2, RoundingMode::Ceil),
            Decimal::new(1, 2)
        );
    }
}
