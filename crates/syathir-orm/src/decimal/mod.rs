use std::cmp::Ordering;
use std::fmt;
use std::ops::{Add, Mul, Neg, Sub};
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::driver::{DbErr, QueryResult, TryGetable, Value};
use crate::sql::IntoParam;

/// Rounding strategy applied when reducing the scale of a [`Decimal`].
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

/// Exact fixed-point decimal number backed by an `i128` mantissa and base-10 scale.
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

fn parse_signed_u128_to_i128(mag: u128, neg: bool) -> Option<i128> {
    if neg {
        let min_mag = (i128::MAX as u128) + 1;
        if mag == min_mag {
            Some(i128::MIN)
        } else if mag <= i128::MAX as u128 {
            Some(-(mag as i128))
        } else {
            None
        }
    } else {
        i128::try_from(mag).ok()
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

        let (mantissa_str, exp_opt) = match body.find(['e', 'E']) {
            Some(pos) => (&body[..pos], Some(&body[pos + 1..])),
            None => (body, None),
        };

        let exp: i64 = if let Some(exp_str) = exp_opt {
            if exp_str.is_empty() {
                return Err(format!("missing exponent in decimal `{s}`"));
            }
            let (exp_neg, exp_digits) = if let Some(rest) = exp_str.strip_prefix('-') {
                (true, rest)
            } else if let Some(rest) = exp_str.strip_prefix('+') {
                (false, rest)
            } else {
                (false, exp_str)
            };
            if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("invalid exponent in decimal `{s}`"));
            }
            match exp_digits.parse::<i64>() {
                Ok(v) => {
                    if exp_neg {
                        -v
                    } else {
                        v
                    }
                }
                Err(_) => {
                    if exp_neg {
                        i64::MIN / 2
                    } else {
                        i64::MAX / 2
                    }
                }
            }
        } else {
            0
        };

        let (int_part, frac_part) = match mantissa_str.split_once('.') {
            Some((i, f)) => {
                if f.contains('.') {
                    return Err(format!("multiple decimal points in `{s}`"));
                }
                (i, f)
            }
            None => (mantissa_str, ""),
        };

        if int_part.is_empty() && frac_part.is_empty() {
            return Err(format!("invalid decimal `{s}`"));
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(format!("non-digit characters in decimal `{s}`"));
        }

        let raw_scale: i64 = (frac_part.len() as i64).saturating_sub(exp);

        let mut digits = String::with_capacity(int_part.len() + frac_part.len());
        digits.push_str(int_part);
        digits.push_str(frac_part);
        let sig = digits.trim_start_matches('0');

        if sig.is_empty() {
            let scale = if raw_scale <= 0 {
                0
            } else {
                raw_scale.min(i64::from(MAX_SCALE)) as u8
            };
            return Ok(Self { mantissa: 0, scale });
        }

        let (mut work_digits, mut final_scale): (String, u8) = if raw_scale < 0 {
            let zeros = (-raw_scale) as u128;
            if (sig.len() as u128).saturating_add(zeros) > 39 {
                return Err(format!("decimal overflow `{s}`"));
            }
            let mut d = String::with_capacity(sig.len() + zeros as usize);
            d.push_str(sig);
            for _ in 0..zeros {
                d.push('0');
            }
            (d, 0)
        } else if raw_scale <= i64::from(MAX_SCALE) {
            (sig.to_string(), raw_scale as u8)
        } else {
            let drop = (raw_scale - i64::from(MAX_SCALE)) as u128;
            let sig_len = sig.len() as u128;
            if drop > sig_len {
                return Ok(Self {
                    mantissa: 0,
                    scale: MAX_SCALE,
                });
            }
            if drop == sig_len {
                let round_up = sig.as_bytes()[0] >= b'5';
                let mantissa = if round_up {
                    if neg {
                        -1
                    } else {
                        1
                    }
                } else {
                    0
                };
                return Ok(Self {
                    mantissa,
                    scale: MAX_SCALE,
                });
            }
            let keep_len = (sig_len - drop) as usize;
            let kept = &sig[..keep_len];
            let round_up = sig.as_bytes()[keep_len] >= b'5';
            let mut d = kept.to_string();
            if round_up {
                // Add 1 to decimal digit string
                let bytes = unsafe_free_inc_digits(&d);
                d = bytes;
            }
            (d, MAX_SCALE)
        };

        // If the scaled mantissa exceeds i128 capacity but we still have fractional
        // digits (e.g., Postgres AVG(numeric) on large values), round off excess
        // fractional digits until it fits in i128.
        loop {
            if let Ok(mag) = work_digits.parse::<u128>() {
                if let Some(mantissa) = parse_signed_u128_to_i128(mag, neg) {
                    return Ok(Self {
                        mantissa,
                        scale: final_scale,
                    });
                }
            }
            if final_scale == 0 || work_digits.len() <= 1 {
                return Err(format!("decimal overflow `{s}`"));
            }
            let last_digit = work_digits.pop().unwrap_or('0');
            final_scale -= 1;
            if last_digit >= '5' {
                work_digits = unsafe_free_inc_digits(&work_digits);
            }
        }
    }
}

fn unsafe_free_inc_digits(digits: &str) -> String {
    let mut out: Vec<u8> = digits.as_bytes().to_vec();
    let mut carry = true;
    for b in out.iter_mut().rev() {
        if !carry {
            break;
        }
        if *b == b'9' {
            *b = b'0';
        } else {
            *b += 1;
            carry = false;
        }
    }
    if carry {
        let mut res = String::with_capacity(out.len() + 1);
        res.push('1');
        res.push_str(std::str::from_utf8(&out).unwrap_or(""));
        res
    } else {
        String::from_utf8(out).unwrap_or_default()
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
        Self::Decimal(Some(v.to_string()))
    }
}

impl From<Option<Decimal>> for Value {
    fn from(v: Option<Decimal>) -> Self {
        Self::Decimal(v.map(|d| d.to_string()))
    }
}

impl IntoParam for Decimal {
    fn into_param(self) -> Value {
        Value::from(self)
    }

    fn null_param() -> Value {
        Value::Decimal(None)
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
mod tests;
