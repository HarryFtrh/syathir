//! Ergonomic typed column extraction for SeaORM [`QueryResult`] rows.
//!
//! Eliminates repetitive per-module `fn s(r, col) / fn i(r, col) / fn b(r, col)` helpers.

use crate::driver::QueryResult;

/// Ergonomic column getters on [`sea_orm::QueryResult`].
pub trait RowExt {
    fn str(&self, col: &str) -> Option<String>;
    fn str_or(&self, col: &str, default: &str) -> String;
    fn i64(&self, col: &str) -> Option<i64>;
    fn i64_or(&self, col: &str, default: i64) -> i64;
    fn i32(&self, col: &str) -> Option<i32>;
    fn bool(&self, col: &str) -> Option<bool>;
    fn bool_or(&self, col: &str, default: bool) -> bool;
    fn f64(&self, col: &str) -> Option<f64>;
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
            .or_else(|| self.try_get::<Option<i32>>("", col).ok().flatten().map(i64::from))
            .or_else(|| self.try_get::<Option<i16>>("", col).ok().flatten().map(i64::from))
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
}
