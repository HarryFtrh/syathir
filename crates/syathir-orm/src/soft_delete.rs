//! Soft delete conventions and query scopes for Syathir ORM.
//!
//! Provides:
//! - [`SoftDeletable`] trait for models with a `deleted_at` timestamp
//! - [`SoftDeleteQuery`] extension trait for [`QueryBuilder`] and [`ModelQuery`]:
//!   - `filter_active()` / `without_trashed()` (`deleted_at IS NULL`)
//!   - `filter_trashed()` / `only_trashed()` (`deleted_at IS NOT NULL`)
//!   - `with_trashed()` (no filter)

use chrono::{DateTime, Utc};

use crate::query_builder::QueryBuilder;
use crate::record::{ModelQuery, Record};

/// Common soft-deletable model trait.
pub trait SoftDeletable {
    /// Return the `deleted_at` timestamp if the record has been soft-deleted.
    fn deleted_at(&self) -> Option<DateTime<Utc>>;

    /// Whether this record is currently trashed/soft-deleted.
    fn is_trashed(&self) -> bool {
        self.deleted_at().is_some()
    }

    /// Whether this record is currently active (not soft-deleted).
    fn is_active(&self) -> bool {
        self.deleted_at().is_none()
    }
}

/// Extension trait for [`QueryBuilder`] and [`ModelQuery`] providing soft-delete scopes.
pub trait SoftDeleteQuery: Sized {
    /// Filter out soft-deleted records (`<col> IS NULL`).
    fn filter_active(self, deleted_at_col: &str) -> Self;

    /// Filter to include ONLY soft-deleted records (`<col> IS NOT NULL`).
    fn filter_trashed(self, deleted_at_col: &str) -> Self;

    /// Alias for `filter_active` (`<col> IS NULL`).
    fn without_trashed(self, deleted_at_col: &str) -> Self {
        self.filter_active(deleted_at_col)
    }

    /// Alias for `filter_trashed` (`<col> IS NOT NULL`).
    fn only_trashed(self, deleted_at_col: &str) -> Self {
        self.filter_trashed(deleted_at_col)
    }

    /// Include both active and trashed records without additional filtering.
    fn with_trashed(self) -> Self {
        self
    }
}

impl<'a> SoftDeleteQuery for QueryBuilder<'a> {
    fn filter_active(self, deleted_at_col: &str) -> Self {
        self.with_global_scope_null(deleted_at_col)
    }

    fn filter_trashed(self, deleted_at_col: &str) -> Self {
        self.with_global_scope_not_null(deleted_at_col)
    }
}

impl<'a, M: Record> SoftDeleteQuery for ModelQuery<'a, M> {
    fn filter_active(self, deleted_at_col: &str) -> Self {
        self.with_global_scope_null(deleted_at_col)
    }

    fn filter_trashed(self, deleted_at_col: &str) -> Self {
        self.with_global_scope_not_null(deleted_at_col)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyModel {
        deleted_at: Option<DateTime<Utc>>,
    }

    impl SoftDeletable for DummyModel {
        fn deleted_at(&self) -> Option<DateTime<Utc>> {
            self.deleted_at
        }
    }

    #[test]
    fn test_soft_deletable_methods() {
        let active = DummyModel { deleted_at: None };
        assert!(active.is_active());
        assert!(!active.is_trashed());

        let trashed = DummyModel {
            deleted_at: Some(Utc::now()),
        };
        assert!(!trashed.is_active());
        assert!(trashed.is_trashed());
    }
}
