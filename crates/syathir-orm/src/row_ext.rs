use crate::decimal::Decimal;
use crate::driver::QueryResult;

/// Trait defining `RowExt` behavior for row ext.
pub trait RowExt {
    fn str(&self, col: &str) -> Option<String>;
    fn str_or(&self, col: &str, default: &str) -> String;
    fn s(&self, col: &str) -> String {
        self.str(col).unwrap_or_default()
    }
    fn i64(&self, col: &str) -> Option<i64>;
    fn i64_or(&self, col: &str, default: i64) -> i64;
    fn i(&self, col: &str) -> i64 {
        self.i64(col).unwrap_or(0)
    }
    fn i32(&self, col: &str) -> Option<i32>;
    fn bool(&self, col: &str) -> Option<bool>;
    fn bool_or(&self, col: &str, default: bool) -> bool;
    fn b(&self, col: &str) -> bool {
        self.bool(col).unwrap_or(false)
    }
    fn f64(&self, col: &str) -> Option<f64>;
    fn f64_or(&self, col: &str, default: f64) -> f64 {
        self.f64(col).unwrap_or(default)
    }
    fn f(&self, col: &str) -> f64 {
        self.f64(col).unwrap_or(0.0)
    }
    fn decimal(&self, col: &str) -> Option<Decimal>;
    fn dec(&self, col: &str) -> Decimal {
        self.decimal(col).unwrap_or_default()
    }
}

impl RowExt for QueryResult {
    fn str(&self, col: &str) -> Option<String> {
        self.try_get::<Option<String>>("", col).ok().flatten()
    }

    fn str_or(&self, col: &str, default: &str) -> String {
        self.str(col).unwrap_or_else(|| default.to_string())
    }

    fn i64(&self, col: &str) -> Option<i64> {
        self.try_get::<Option<i64>>("", col)
            .ok()
            .flatten()
            .or_else(|| {
                self.try_get::<Option<i32>>("", col)
                    .ok()
                    .flatten()
                    .map(i64::from)
            })
            .or_else(|| {
                self.try_get::<Option<i16>>("", col)
                    .ok()
                    .flatten()
                    .map(i64::from)
            })
    }

    fn i64_or(&self, col: &str, default: i64) -> i64 {
        self.i64(col).unwrap_or(default)
    }

    fn i32(&self, col: &str) -> Option<i32> {
        self.try_get::<Option<i32>>("", col).ok().flatten()
    }

    fn bool(&self, col: &str) -> Option<bool> {
        self.try_get::<Option<bool>>("", col).ok().flatten()
    }

    fn bool_or(&self, col: &str, default: bool) -> bool {
        self.bool(col).unwrap_or(default)
    }

    fn f64(&self, col: &str) -> Option<f64> {
        self.try_get::<Option<f64>>("", col).ok().flatten()
    }

    fn decimal(&self, col: &str) -> Option<Decimal> {
        self.try_get::<Option<Decimal>>("", col).ok().flatten()
    }
}
