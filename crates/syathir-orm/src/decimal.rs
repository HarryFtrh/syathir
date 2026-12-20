use std::cmp::Ordering;
use std::fmt;
use std::ops::{Add, Mul, Neg, Sub};
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::driver::{DbErr, QueryResult, TryGetable, Value};
use crate::sql::IntoParam;

#[derive(Clone, Copy, Eq)]
pub struct Decimal {
    mantissa: i128,
    scale: u8,
}

const MAX_SCALE: u8 = 28;

fn pow10(exp: u8) -> Option<i128> {
    10_i128.checked_pow(u32::from(exp))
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

    pub const fn abs(&self) -> Self {
        Self {
            mantissa: self.mantissa.saturating_abs(),
            scale: self.scale,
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
        if target_scale >= self.scale {
            return self;
        }
        let diff = self.scale - target_scale;
        let Some(factor) = pow10(diff) else {
            return Self::zero();
        };
        let half = factor / 2;
        let q = self.mantissa / factor;
        let r = (self.mantissa % factor).abs();
        let adjusted = if r >= half {
            if self.mantissa >= 0 {
                q + 1
            } else {
                q - 1
            }
        } else {
            q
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
        if r.unsigned_abs().saturating_mul(2) >= den.unsigned_abs() {
            let negative = (num < 0) ^ (den < 0);
            q = if negative {
                q.checked_sub(1)?
            } else {
                q.checked_add(1)?
            };
        }
        Some(Self { mantissa: q, scale })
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
                (a_norm.mantissa.saturating_mul(f), b_adj.mantissa, b_adj.scale)
            } else {
                let d = a_norm.scale - b_norm.scale;
                let f = pow10(d).unwrap_or(1);
                (a_norm.mantissa, b_norm.mantissa.saturating_mul(f), a_norm.scale)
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
        let (a, b, _) = Self::align(*self, *other);
        a.cmp(&b)
    }
}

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

impl Neg for Decimal {
    type Output = Self;

    fn neg(self) -> Self::Output {
        Self {
            mantissa: self.mantissa.saturating_neg(),
            scale: self.scale,
        }
    }
}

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

        let combined = format!("{int_part}{frac_part}");
        let mut mantissa: i128 = combined
            .parse()
            .map_err(|e| format!("decimal overflow `{s}`: {e}"))?;
        if neg {
            mantissa = -mantissa;
        }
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
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum RawDecimal {
            Str(String),
            Int(i64),
            Float(f64),
        }
        match RawDecimal::deserialize(deserializer)? {
            RawDecimal::Str(s) => s.parse().map_err(serde::de::Error::custom),
            RawDecimal::Int(i) => Ok(Self::from_i64(i)),
            RawDecimal::Float(v) => v.to_string().parse().map_err(serde::de::Error::custom),
        }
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
        assert_eq!((neg + "0.10".parse::<Decimal>().unwrap()).to_string(), "0.05");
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
}
