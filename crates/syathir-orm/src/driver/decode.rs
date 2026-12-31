#![cfg_attr(
    not(any(feature = "sqlite", feature = "postgres", feature = "mysql")),
    allow(unused_imports, unused_variables)
)]
use super::*;

#[cfg(any(feature = "postgres", test))]
pub(super) fn decode_pg_uuid_bytes(bytes: &[u8]) -> std::result::Result<String, DbErr> {
    if bytes.len() != 16 {
        return Err(DbErr::custom(format!(
            "Invalid PostgreSQL UUID binary length: {}",
            bytes.len()
        )));
    }
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3],
        bytes[4], bytes[5],
        bytes[6], bytes[7],
        bytes[8], bytes[9],
        bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    ))
}

#[cfg(any(feature = "postgres", test))]
pub(super) fn decode_pg_numeric_bytes(bytes: &[u8]) -> std::result::Result<String, DbErr> {
    if bytes.len() < 8 {
        return Err(DbErr::custom("Truncated PostgreSQL NUMERIC header"));
    }
    let ndigits = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
    let weight = i16::from_be_bytes([bytes[2], bytes[3]]) as i32;
    let sign = u16::from_be_bytes([bytes[4], bytes[5]]);
    let dscale = u16::from_be_bytes([bytes[6], bytes[7]]) as usize;

    match sign {
        0xC000 => return Ok("NaN".to_string()),
        0xD000 => return Ok("Infinity".to_string()),
        0xF000 => return Ok("-Infinity".to_string()),
        0x0000 | 0x4000 => {}
        other => {
            return Err(DbErr::custom(format!(
                "Unknown PostgreSQL NUMERIC sign flag: 0x{other:04x}"
            )));
        }
    }

    if bytes.len() < 8 + ndigits * 2 {
        return Err(DbErr::custom("Truncated PostgreSQL NUMERIC digits"));
    }

    let mut digits = Vec::with_capacity(ndigits);
    for i in 0..ndigits {
        let off = 8 + i * 2;
        digits.push(u16::from_be_bytes([bytes[off], bytes[off + 1]]));
    }

    let mut out = String::new();
    if sign == 0x4000 {
        out.push('-');
    }

    if ndigits == 0 || weight < 0 {
        out.push('0');
    } else {
        for idx in 0..=(weight as usize) {
            let group = digits.get(idx).copied().unwrap_or(0);
            if idx == 0 {
                out.push_str(&group.to_string());
            } else {
                out.push_str(&format!("{group:04}"));
            }
        }
    }

    if dscale > 0 {
        out.push('.');
        let mut frac = String::new();
        if weight < -1 {
            let leading_zero_groups = (-weight - 1) as usize;
            for _ in 0..leading_zero_groups {
                if frac.len() >= dscale {
                    break;
                }
                frac.push_str("0000");
            }
        }
        let frac_start = if weight < 0 { 0 } else { (weight + 1) as usize };
        for &digit in digits.iter().take(ndigits).skip(frac_start) {
            if frac.len() >= dscale {
                break;
            }
            frac.push_str(&format!("{digit:04}"));
        }
        while frac.len() < dscale {
            frac.push('0');
        }
        frac.truncate(dscale);
        out.push_str(&frac);
    }

    Ok(out)
}

#[cfg(feature = "postgres")]
pub(super) fn pg_try_get_string<I>(
    r: &sqlx::postgres::PgRow,
    idx: I,
) -> std::result::Result<String, DbErr>
where
    I: sqlx::ColumnIndex<sqlx::postgres::PgRow> + Copy,
{
    use sqlx::{TypeInfo, ValueRef};
    if let Ok(s) = r.try_get::<String, I>(idx) {
        return Ok(s);
    }
    let raw = r.try_get_raw(idx).map_err(DbErr::from)?;
    if raw.is_null() {
        return Err(DbErr::from(sqlx::Error::ColumnDecode {
            index: format!("{:?}", raw.type_info()),
            source: Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "NULL value cannot be decoded as String",
            )),
        }));
    }
    let ty = raw.type_info().name().to_ascii_uppercase();
    match ty.as_str() {
        "UUID" => match raw.format() {
            sqlx::postgres::PgValueFormat::Text => raw
                .as_str()
                .map(std::string::ToString::to_string)
                .map_err(|e| DbErr::custom(e.to_string())),
            sqlx::postgres::PgValueFormat::Binary => {
                let bytes = raw.as_bytes().map_err(|e| DbErr::custom(e.to_string()))?;
                decode_pg_uuid_bytes(bytes)
            }
        },
        "NUMERIC" => match raw.format() {
            sqlx::postgres::PgValueFormat::Text => raw
                .as_str()
                .map(std::string::ToString::to_string)
                .map_err(|e| DbErr::custom(e.to_string())),
            sqlx::postgres::PgValueFormat::Binary => {
                let bytes = raw.as_bytes().map_err(|e| DbErr::custom(e.to_string()))?;
                decode_pg_numeric_bytes(bytes)
            }
        },
        "TIMESTAMPTZ" => r
            .try_get::<chrono::DateTime<chrono::Utc>, I>(idx)
            .map(|dt| dt.to_rfc3339())
            .map_err(DbErr::from),
        "TIMESTAMP" => r
            .try_get::<chrono::NaiveDateTime, I>(idx)
            .map(|dt| dt.to_string())
            .map_err(DbErr::from),
        "DATE" => r
            .try_get::<chrono::NaiveDate, I>(idx)
            .map(|d| d.to_string())
            .map_err(DbErr::from),
        "JSON" | "JSONB" => r
            .try_get::<serde_json::Value, I>(idx)
            .map(|v| v.to_string())
            .map_err(DbErr::from),
        "INT8" => r
            .try_get::<i64, I>(idx)
            .map(|n| n.to_string())
            .map_err(DbErr::from),
        "INT4" => r
            .try_get::<i32, I>(idx)
            .map(|n| n.to_string())
            .map_err(DbErr::from),
        "INT2" => r
            .try_get::<i16, I>(idx)
            .map(|n| n.to_string())
            .map_err(DbErr::from),
        "BOOL" => r
            .try_get::<bool, I>(idx)
            .map(|b| b.to_string())
            .map_err(DbErr::from),
        _ => match raw.format() {
            sqlx::postgres::PgValueFormat::Text => raw
                .as_str()
                .map(std::string::ToString::to_string)
                .map_err(|e| DbErr::custom(e.to_string())),
            sqlx::postgres::PgValueFormat::Binary => {
                r.try_get::<String, I>(idx).map_err(DbErr::from)
            }
        },
    }
}

impl TryGetable for String {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r.try_get::<Self, _>(col).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => pg_try_get_string(r, col),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r.try_get::<Self, _>(col).map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r.try_get::<Self, _>(idx).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => pg_try_get_string(r, idx),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r.try_get::<Self, _>(idx).map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }
}
impl_try_get_direct!(chrono::DateTime<chrono::Utc>);

impl TryGetable for i64 {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r.try_get::<Self, _>(col).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<Self, _>(col)
                .or_else(|_| r.try_get::<i32, _>(col).map(Self::from))
                .or_else(|_| r.try_get::<i16, _>(col).map(Self::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    pg_try_get_string(r, col)?
                        .trim()
                        .parse::<Self>()
                        .map_err(|e| DbErr::custom(e.to_string()))
                }),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<Self, _>(col)
                .or_else(|_| r.try_get::<i32, _>(col).map(Self::from))
                .map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r.try_get::<Self, _>(idx).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<Self, _>(idx)
                .or_else(|_| r.try_get::<i32, _>(idx).map(Self::from))
                .or_else(|_| r.try_get::<i16, _>(idx).map(Self::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    pg_try_get_string(r, idx)?
                        .trim()
                        .parse::<Self>()
                        .map_err(|e| DbErr::custom(e.to_string()))
                }),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<Self, _>(idx)
                .or_else(|_| r.try_get::<i32, _>(idx).map(Self::from))
                .map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }
}

impl TryGetable for f64 {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r
                .try_get::<Self, _>(col)
                .or_else(|_| r.try_get::<i64, _>(col).map(|v| v as Self))
                .map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<Self, _>(col)
                .or_else(|_| r.try_get::<f32, _>(col).map(Self::from))
                .or_else(|_| r.try_get::<i64, _>(col).map(|v| v as Self))
                .or_else(|_| r.try_get::<i32, _>(col).map(Self::from))
                .or_else(|_| r.try_get::<i16, _>(col).map(Self::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    pg_try_get_string(r, col)?
                        .trim()
                        .parse::<Self>()
                        .map_err(|e| DbErr::custom(e.to_string()))
                }),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<Self, _>(col)
                .or_else(|_| r.try_get::<f32, _>(col).map(Self::from))
                .or_else(|_| r.try_get::<i64, _>(col).map(|v| v as Self))
                .or_else(|_| r.try_get::<i32, _>(col).map(Self::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    r.try_get::<String, _>(col)
                        .map_err(DbErr::from)?
                        .trim()
                        .parse::<Self>()
                        .map_err(|e| DbErr::custom(e.to_string()))
                }),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r
                .try_get::<Self, _>(idx)
                .or_else(|_| r.try_get::<i64, _>(idx).map(|v| v as Self))
                .map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<Self, _>(idx)
                .or_else(|_| r.try_get::<f32, _>(idx).map(Self::from))
                .or_else(|_| r.try_get::<i64, _>(idx).map(|v| v as Self))
                .or_else(|_| r.try_get::<i32, _>(idx).map(Self::from))
                .or_else(|_| r.try_get::<i16, _>(idx).map(Self::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    pg_try_get_string(r, idx)?
                        .trim()
                        .parse::<Self>()
                        .map_err(|e| DbErr::custom(e.to_string()))
                }),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<Self, _>(idx)
                .or_else(|_| r.try_get::<f32, _>(idx).map(Self::from))
                .or_else(|_| r.try_get::<i64, _>(idx).map(|v| v as Self))
                .or_else(|_| r.try_get::<i32, _>(idx).map(Self::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    r.try_get::<String, _>(idx)
                        .map_err(DbErr::from)?
                        .trim()
                        .parse::<Self>()
                        .map_err(|e| DbErr::custom(e.to_string()))
                }),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }
}

impl TryGetable for uuid::Uuid {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        let s = String::try_get_by_name(row, col)?;
        Self::parse_str(s.trim()).map_err(|e| DbErr::custom(format!("Invalid UUID '{s}': {e}")))
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        let s = String::try_get_by_idx(row, idx)?;
        Self::parse_str(s.trim()).map_err(|e| DbErr::custom(format!("Invalid UUID '{s}': {e}")))
    }
}

impl TryGetable for serde_json::Value {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => {
                if let Ok(v) = r.try_get::<Self, _>(col) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(col).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => {
                if let Ok(v) = r.try_get::<Self, _>(col) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(col).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => {
                if let Ok(v) = r.try_get::<Self, _>(col) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(col).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => {
                if let Ok(v) = r.try_get::<Self, _>(idx) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(idx).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => {
                if let Ok(v) = r.try_get::<Self, _>(idx) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(idx).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => {
                if let Ok(v) = r.try_get::<Self, _>(idx) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(idx).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }
}

pub(super) fn is_col_null_by_name(row: &QueryResult, col: &str) -> bool {
    use sqlx::ValueRef;
    match &row.inner {
        #[cfg(feature = "sqlite")]
        RowInner::Sqlite(r) => r.try_get_raw(col).is_ok_and(|v| v.is_null()),
        #[cfg(feature = "postgres")]
        RowInner::Postgres(r) => r.try_get_raw(col).is_ok_and(|v| v.is_null()),
        #[cfg(feature = "mysql")]
        RowInner::MySql(r) => r.try_get_raw(col).is_ok_and(|v| v.is_null()),
        #[allow(unreachable_patterns)]
        _ => false,
    }
}

fn is_col_null_by_idx(row: &QueryResult, idx: usize) -> bool {
    use sqlx::ValueRef;
    match &row.inner {
        #[cfg(feature = "sqlite")]
        RowInner::Sqlite(r) => r.try_get_raw(idx).is_ok_and(|v| v.is_null()),
        #[cfg(feature = "postgres")]
        RowInner::Postgres(r) => r.try_get_raw(idx).is_ok_and(|v| v.is_null()),
        #[cfg(feature = "mysql")]
        RowInner::MySql(r) => r.try_get_raw(idx).is_ok_and(|v| v.is_null()),
        #[allow(unreachable_patterns)]
        _ => false,
    }
}

impl<T: TryGetable> TryGetable for Option<T> {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        if is_col_null_by_name(row, col) {
            return Ok(None);
        }
        T::try_get_by_name(row, col).map(Some)
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        if is_col_null_by_idx(row, idx) {
            return Ok(None);
        }
        T::try_get_by_idx(row, idx).map(Some)
    }
}

#[cfg(any(feature = "postgres", test))]
pub(super) fn encode_pg_numeric_bytes(s: &str) -> std::result::Result<Vec<u8>, DbErr> {
    let trimmed = s.trim();
    if trimmed.eq_ignore_ascii_case("nan") {
        return Ok(vec![0, 0, 0, 0, 0xC0, 0x00, 0, 0]);
    }
    if trimmed.eq_ignore_ascii_case("infinity") || trimmed.eq_ignore_ascii_case("+infinity") {
        return Ok(vec![0, 0, 0, 0, 0xD0, 0x00, 0, 0]);
    }
    if trimmed.eq_ignore_ascii_case("-infinity") {
        return Ok(vec![0, 0, 0, 0, 0xF0, 0x00, 0, 0]);
    }

    let (neg, body) = if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (false, rest)
    } else {
        (false, trimmed)
    };
    if body.is_empty() {
        return Err(DbErr::custom(format!("Invalid PostgreSQL NUMERIC: `{s}`")));
    }

    let (int_part, frac_part) = match body.split_once('.') {
        Some((i, f)) => {
            if f.contains('.') {
                return Err(DbErr::custom(format!("Invalid PostgreSQL NUMERIC: `{s}`")));
            }
            (i, f)
        }
        None => (body, ""),
    };
    if (int_part.is_empty() && frac_part.is_empty())
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(DbErr::custom(format!("Invalid PostgreSQL NUMERIC: `{s}`")));
    }

    let dscale = u16::try_from(frac_part.len())
        .map_err(|_| DbErr::custom(format!("PostgreSQL NUMERIC scale overflow: `{s}`")))?;

    let mut groups: Vec<u16> = Vec::new();
    let int_rem = int_part.len() % 4;
    let mut int_groups = 0usize;
    if !int_part.is_empty() {
        let mut pos = 0usize;
        if int_rem != 0 {
            let chunk = &int_part[..int_rem];
            let val: u16 = chunk
                .parse()
                .map_err(|e| DbErr::custom(format!("Invalid NUMERIC digits `{s}`: {e}")))?;
            groups.push(val);
            int_groups += 1;
            pos = int_rem;
        }
        while pos < int_part.len() {
            let chunk = &int_part[pos..pos + 4];
            let val: u16 = chunk
                .parse()
                .map_err(|e| DbErr::custom(format!("Invalid NUMERIC digits `{s}`: {e}")))?;
            groups.push(val);
            int_groups += 1;
            pos += 4;
        }
    }

    if !frac_part.is_empty() {
        let mut pos = 0usize;
        while pos < frac_part.len() {
            let end = (pos + 4).min(frac_part.len());
            let mut val: u16 = frac_part[pos..end]
                .parse()
                .map_err(|e| DbErr::custom(format!("Invalid NUMERIC digits `{s}`: {e}")))?;
            let missing = 4 - (end - pos);
            for _ in 0..missing {
                val *= 10;
            }
            groups.push(val);
            pos = end;
        }
    }

    let mut weight = (int_groups as i32) - 1;
    let mut start = 0usize;
    while start < groups.len() && groups[start] == 0 {
        start += 1;
        weight -= 1;
    }
    let mut end = groups.len();
    while end > start && groups[end - 1] == 0 {
        end -= 1;
    }
    let trimmed_digits = &groups[start..end];

    let (ndigits, final_weight, sign): (u16, i16, u16) = if trimmed_digits.is_empty() {
        (0, 0, 0x0000)
    } else {
        let n = u16::try_from(trimmed_digits.len())
            .map_err(|_| DbErr::custom(format!("PostgreSQL NUMERIC too many digits: `{s}`")))?;
        let w = i16::try_from(weight)
            .map_err(|_| DbErr::custom(format!("PostgreSQL NUMERIC weight overflow: `{s}`")))?;
        (n, w, if neg { 0x4000 } else { 0x0000 })
    };

    let mut out = Vec::with_capacity(8 + trimmed_digits.len() * 2);
    out.extend_from_slice(&ndigits.to_be_bytes());
    out.extend_from_slice(&final_weight.to_be_bytes());
    out.extend_from_slice(&sign.to_be_bytes());
    out.extend_from_slice(&dscale.to_be_bytes());
    for &d in trimmed_digits {
        out.extend_from_slice(&d.to_be_bytes());
    }
    Ok(out)
}

#[cfg(feature = "postgres")]
struct PgUuidBind(uuid::Uuid);

#[cfg(feature = "postgres")]
impl sqlx::Type<sqlx::Postgres> for PgUuidBind {
    fn type_info() -> sqlx::postgres::PgTypeInfo {
        sqlx::postgres::PgTypeInfo::with_name("uuid")
    }
}

#[cfg(feature = "postgres")]
impl sqlx::Encode<'_, sqlx::Postgres> for PgUuidBind {
    fn encode_by_ref(
        &self,
        buf: &mut sqlx::postgres::PgArgumentBuffer,
    ) -> std::result::Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
        buf.extend_from_slice(self.0.as_bytes());
        Ok(sqlx::encode::IsNull::No)
    }
}

#[cfg(feature = "postgres")]
struct PgNumericBind<'a>(&'a str);

#[cfg(feature = "postgres")]
impl sqlx::Type<sqlx::Postgres> for PgNumericBind<'_> {
    fn type_info() -> sqlx::postgres::PgTypeInfo {
        sqlx::postgres::PgTypeInfo::with_name("numeric")
    }
}

#[cfg(feature = "postgres")]
impl sqlx::Encode<'_, sqlx::Postgres> for PgNumericBind<'_> {
    fn encode_by_ref(
        &self,
        buf: &mut sqlx::postgres::PgArgumentBuffer,
    ) -> std::result::Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
        let encoded = encode_pg_numeric_bytes(self.0)?;
        buf.extend_from_slice(&encoded);
        Ok(sqlx::encode::IsNull::No)
    }
}

macro_rules! define_binder {
    ($fn_name:ident, $feat:literal, $db:ty, $args:ty, $tv:ident => $tiny:expr, $sv:ident => $small:expr, $jv:ident => $json:expr, $dv:ident => $dec:expr, $uv:ident => $uuid:expr) => {
        #[cfg(feature = $feat)]
        pub(super) fn $fn_name<'q>(
            mut q: sqlx::query::Query<'q, $db, $args>,
            values: &'q [Value],
        ) -> sqlx::query::Query<'q, $db, $args> {
            for val in values {
                q = match val {
                    Value::Bool(v) => q.bind(*v),
                    Value::TinyInt($tv) => q.bind($tiny),
                    Value::SmallInt($sv) => q.bind($small),
                    Value::Int(v) => q.bind(*v),
                    Value::BigInt(v) => q.bind(*v),
                    Value::Float(v) => q.bind(*v),
                    Value::Double(v) => q.bind(*v),
                    Value::String(v) => q.bind(v.as_deref().map(String::as_str)),
                    Value::Bytes(v) => q.bind(v.as_deref().map(Vec::as_slice)),
                    Value::Json($jv) => q.bind($json),
                    Value::DateTime(v) => q.bind(*v),
                    Value::NaiveDate(v) => q.bind(*v),
                    Value::NaiveDateTime(v) => q.bind(*v),
                    Value::Decimal($dv) => q.bind($dec),
                    Value::Uuid($uv) => q.bind($uuid),
                };
            }
            q
        }
    };
}

define_binder!(
    bind_sqlite,
    "sqlite",
    sqlx::Sqlite,
    sqlx::sqlite::SqliteArguments,
    v => v.map(i32::from),
    v => v.map(i32::from),
    v => v.as_deref().map(std::string::ToString::to_string),
    v => v.as_deref(),
    v => v.map(|u| u.to_string())
);
define_binder!(
    bind_postgres,
    "postgres",
    sqlx::Postgres,
    sqlx::postgres::PgArguments,
    v => v.map(i16::from),
    v => *v,
    v => v.as_deref(),
    v => v.as_deref().map(PgNumericBind),
    v => v.map(PgUuidBind)
);
define_binder!(
    bind_mysql,
    "mysql",
    sqlx::MySql,
    sqlx::mysql::MySqlArguments,
    v => *v,
    v => *v,
    v => v.as_deref(),
    v => v.as_deref(),
    v => v.map(|u| u.to_string())
);

#[cfg(test)]
mod pg_numeric_encode_tests {
    use super::*;

    #[test]
    fn pg_numeric_encode_decode_roundtrip() {
        for sample in [
            "0",
            "0.00",
            "123",
            "10000",
            "12345.6789",
            "-0.0005",
            "0.00005",
            "-99999999999999999999.123456789",
            "NaN",
            "Infinity",
            "-Infinity",
        ] {
            let encoded = encode_pg_numeric_bytes(sample).unwrap();
            let decoded = decode_pg_numeric_bytes(&encoded).unwrap();
            assert_eq!(decoded, sample, "roundtrip mismatch for `{sample}`");
        }
    }
}
