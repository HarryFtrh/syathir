//! Soft delete extensions for SeaORM models and queries.
//!
//! Provides Laravel-style soft delete conventions and query scopes:
//! - `filter_active()`: Filters out soft-deleted records (`deleted_at IS NULL`)
//! - `filter_trashed()`: Returns only soft-deleted records (`deleted_at IS NOT NULL`)
//! - Helper methods for checking soft-deleted status and restoring models

use chrono::{DateTime, Utc};
use sea_orm::{
    sea_query::{Expr, IntoIden},
    ColumnTrait, EntityTrait, QueryFilter, Select,
};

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

/// Extension trait for [`sea_orm::Select`] providing soft-delete filtering scopes.
pub trait SoftDeleteQuery<E: EntityTrait> {
    /// Filter out soft-deleted records (`deleted_at IS NULL`).
    fn filter_active<C: ColumnTrait + IntoIden>(self, deleted_at_col: C) -> Self;

    /// Filter to include ONLY soft-deleted records (`deleted_at IS NOT NULL`).
    fn filter_trashed<C: ColumnTrait + IntoIden>(self, deleted_at_col: C) -> Self;

    /// Alias for `filter_active`, matching Laravel ActiveRecord `withoutTrashed()`.
    fn without_trashed<C: ColumnTrait + IntoIden>(self, deleted_at_col: C) -> Self
    where
        Self: Sized,
    {
        self.filter_active(deleted_at_col)
    }

    /// Alias for `filter_trashed`, matching Laravel ActiveRecord `onlyTrashed()`.
    fn only_trashed<C: ColumnTrait + IntoIden>(self, deleted_at_col: C) -> Self
    where
        Self: Sized,
    {
        self.filter_trashed(deleted_at_col)
    }

    /// Include both active and trashed records without additional filtering, matching Laravel ActiveRecord `withTrashed()`.
    fn with_trashed(self) -> Self
    where
        Self: Sized,
    {
        self
    }
}

impl<E: EntityTrait> SoftDeleteQuery<E> for Select<E> {
    fn filter_active<C: ColumnTrait + IntoIden>(self, deleted_at_col: C) -> Self {
        self.filter(Expr::col(deleted_at_col.into_iden()).is_null())
    }

    fn filter_trashed<C: ColumnTrait + IntoIden>(self, deleted_at_col: C) -> Self {
        self.filter(Expr::col(deleted_at_col.into_iden()).is_not_null())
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
