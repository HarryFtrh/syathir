use chrono::{DateTime, Utc};

use crate::query_builder::QueryBuilder;
use crate::record::{ModelQuery, Record};

/// Trait defining `SoftDeletable` behavior for soft delete.
pub trait SoftDeletable {
    fn deleted_at(&self) -> Option<DateTime<Utc>>;

    fn is_trashed(&self) -> bool {
        self.deleted_at().is_some()
    }

    fn is_active(&self) -> bool {
        self.deleted_at().is_none()
    }
}

/// Trait defining `SoftDeleteQuery` behavior for soft delete.
pub trait SoftDeleteQuery: Sized {
    fn filter_active(self, deleted_at_col: &str) -> Self;

    fn filter_trashed(self, deleted_at_col: &str) -> Self;

    fn without_trashed(self, deleted_at_col: &str) -> Self {
        self.filter_active(deleted_at_col)
    }

    fn only_trashed(self, deleted_at_col: &str) -> Self {
        self.filter_trashed(deleted_at_col)
    }

    fn with_trashed(self) -> Self;

    fn with_trashed_col(self, deleted_at_col: &str) -> Self;
}

impl SoftDeleteQuery for QueryBuilder<'_> {
    fn filter_active(self, deleted_at_col: &str) -> Self {
        self.with_global_scope_null(deleted_at_col)
    }

    fn filter_trashed(self, deleted_at_col: &str) -> Self {
        self.with_global_scope_not_null(deleted_at_col)
    }

    fn with_trashed(self) -> Self {
        self.without_global_scope("deleted_at")
    }

    fn with_trashed_col(self, deleted_at_col: &str) -> Self {
        self.without_global_scope(deleted_at_col)
    }
}

impl<M: Record> SoftDeleteQuery for ModelQuery<'_, M> {
    fn filter_active(self, deleted_at_col: &str) -> Self {
        self.with_global_scope_null(deleted_at_col)
    }

    fn filter_trashed(self, deleted_at_col: &str) -> Self {
        self.with_global_scope_not_null(deleted_at_col)
    }

    fn with_trashed(self) -> Self {
        let col = M::SOFT_DELETE_COL.unwrap_or("deleted_at");
        self.without_global_scope(col)
    }

    fn with_trashed_col(self, deleted_at_col: &str) -> Self {
        self.without_global_scope(deleted_at_col)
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
