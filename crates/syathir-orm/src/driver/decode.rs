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
                .map(|s| s.to_string())
                .map_err(|e| DbErr::custom(e.to_string())),
            sqlx::postgres::PgValueFormat::Binary => {
                let bytes = raw.as_bytes().map_err(|e| DbErr::custom(e.to_string()))?;
                decode_pg_uuid_bytes(bytes)
            }
        },
        "NUMERIC" => match raw.format() {
            sqlx::postgres::PgValueFormat::Text => raw
                .as_str()
                .map(|s| s.to_string())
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
                .map(|s| s.to_string())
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
            RowInner::Sqlite(r) => r.try_get::<String, _>(col).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => pg_try_get_string(r, col),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r.try_get::<String, _>(col).map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r.try_get::<String, _>(idx).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => pg_try_get_string(r, idx),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r.try_get::<String, _>(idx).map_err(DbErr::from),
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
            RowInner::Sqlite(r) => r.try_get::<i64, _>(col).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<i64, _>(col)
                .or_else(|_| r.try_get::<i32, _>(col).map(i64::from))
                .or_else(|_| r.try_get::<i16, _>(col).map(i64::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    pg_try_get_string(r, col)?
                        .trim()
                        .parse::<i64>()
                        .map_err(|e| DbErr::custom(e.to_string()))
                }),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<i64, _>(col)
                .or_else(|_| r.try_get::<i32, _>(col).map(i64::from))
                .map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r.try_get::<i64, _>(idx).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<i64, _>(idx)
                .or_else(|_| r.try_get::<i32, _>(idx).map(i64::from))
                .or_else(|_| r.try_get::<i16, _>(idx).map(i64::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    pg_try_get_string(r, idx)?
                        .trim()
                        .parse::<i64>()
                        .map_err(|e| DbErr::custom(e.to_string()))
                }),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<i64, _>(idx)
                .or_else(|_| r.try_get::<i32, _>(idx).map(i64::from))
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
                .try_get::<f64, _>(col)
                .or_else(|_| r.try_get::<i64, _>(col).map(|v| v as f64))
                .map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<f64, _>(col)
                .or_else(|_| r.try_get::<f32, _>(col).map(f64::from))
                .or_else(|_| r.try_get::<i64, _>(col).map(|v| v as f64))
                .or_else(|_| r.try_get::<i32, _>(col).map(f64::from))
                .or_else(|_| r.try_get::<i16, _>(col).map(f64::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    pg_try_get_string(r, col)?
                        .trim()
                        .parse::<f64>()
                        .map_err(|e| DbErr::custom(e.to_string()))
                }),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<f64, _>(col)
                .or_else(|_| r.try_get::<f32, _>(col).map(f64::from))
                .or_else(|_| r.try_get::<i64, _>(col).map(|v| v as f64))
                .or_else(|_| r.try_get::<i32, _>(col).map(f64::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    r.try_get::<String, _>(col)
                        .map_err(DbErr::from)?
                        .trim()
                        .parse::<f64>()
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
                .try_get::<f64, _>(idx)
                .or_else(|_| r.try_get::<i64, _>(idx).map(|v| v as f64))
                .map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<f64, _>(idx)
                .or_else(|_| r.try_get::<f32, _>(idx).map(f64::from))
                .or_else(|_| r.try_get::<i64, _>(idx).map(|v| v as f64))
                .or_else(|_| r.try_get::<i32, _>(idx).map(f64::from))
                .or_else(|_| r.try_get::<i16, _>(idx).map(f64::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    pg_try_get_string(r, idx)?
                        .trim()
                        .parse::<f64>()
                        .map_err(|e| DbErr::custom(e.to_string()))
                }),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<f64, _>(idx)
                .or_else(|_| r.try_get::<f32, _>(idx).map(f64::from))
                .or_else(|_| r.try_get::<i64, _>(idx).map(|v| v as f64))
                .or_else(|_| r.try_get::<i32, _>(idx).map(f64::from))
                .map_err(DbErr::from)
                .or_else(|_| {
                    r.try_get::<String, _>(idx)
                        .map_err(DbErr::from)?
                        .trim()
                        .parse::<f64>()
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
        uuid::Uuid::parse_str(s.trim())
            .map_err(|e| DbErr::custom(format!("Invalid UUID '{s}': {e}")))
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        let s = String::try_get_by_idx(row, idx)?;
        uuid::Uuid::parse_str(s.trim())
            .map_err(|e| DbErr::custom(format!("Invalid UUID '{s}': {e}")))
    }
}

impl TryGetable for serde_json::Value {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => {
                if let Ok(v) = r.try_get::<serde_json::Value, _>(col) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(col).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => {
                if let Ok(v) = r.try_get::<serde_json::Value, _>(col) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(col).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => {
                if let Ok(v) = r.try_get::<serde_json::Value, _>(col) {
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
                if let Ok(v) = r.try_get::<serde_json::Value, _>(idx) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(idx).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => {
                if let Ok(v) = r.try_get::<serde_json::Value, _>(idx) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(idx).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => {
                if let Ok(v) = r.try_get::<serde_json::Value, _>(idx) {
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
        RowInner::Sqlite(r) => r.try_get_raw(col).map(|v| v.is_null()).unwrap_or(false),
        #[cfg(feature = "postgres")]
        RowInner::Postgres(r) => r.try_get_raw(col).map(|v| v.is_null()).unwrap_or(false),
        #[cfg(feature = "mysql")]
        RowInner::MySql(r) => r.try_get_raw(col).map(|v| v.is_null()).unwrap_or(false),
        #[allow(unreachable_patterns)]
        _ => false,
    }
}

fn is_col_null_by_idx(row: &QueryResult, idx: usize) -> bool {
    use sqlx::ValueRef;
    match &row.inner {
        #[cfg(feature = "sqlite")]
        RowInner::Sqlite(r) => r.try_get_raw(idx).map(|v| v.is_null()).unwrap_or(false),
        #[cfg(feature = "postgres")]
        RowInner::Postgres(r) => r.try_get_raw(idx).map(|v| v.is_null()).unwrap_or(false),
        #[cfg(feature = "mysql")]
        RowInner::MySql(r) => r.try_get_raw(idx).map(|v| v.is_null()).unwrap_or(false),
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

macro_rules! define_binder {
    ($fn_name:ident, $feat:literal, $db:ty, $args:ty, $tv:ident => $tiny:expr, $sv:ident => $small:expr, $jv:ident => $json:expr) => {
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
    v => v.as_deref().map(|j| j.to_string())
);
define_binder!(
    bind_postgres,
    "postgres",
    sqlx::Postgres,
    sqlx::postgres::PgArguments,
    v => v.map(i16::from),
    v => *v,
    v => v.as_deref()
);
define_binder!(
    bind_mysql,
    "mysql",
    sqlx::MySql,
    sqlx::mysql::MySqlArguments,
    v => *v,
    v => *v,
    v => v.as_deref()
);
