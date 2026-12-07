use crate::driver::{DatabaseBackend, Value};
use crate::sql::IntoParam;

use super::types::WhereClause;

/// Nested `WHERE (...)` condition group builder passed to [`QueryBuilder::where_group`]
/// and [`crate::ModelQuery::where_group`].
pub struct WhereGroup {
    backend: DatabaseBackend,
    pub(super) clauses: Vec<WhereClause>,
}

impl WhereGroup {
    pub(crate) fn new(backend: DatabaseBackend) -> Self {
        Self {
            backend,
            clauses: Vec::new(),
        }
    }

    pub fn where_eq(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "=",
            val: val.into_param(),
        });
        self
    }

    pub fn or_where_eq(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: true,
            col: col.to_string(),
            op: "=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_ne(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "!=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_gt(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: ">",
            val: val.into_param(),
        });
        self
    }

    pub fn where_gte(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: ">=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_lt(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "<",
            val: val.into_param(),
        });
        self
    }

    pub fn where_lte(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "<=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_like(mut self, col: &str, pattern: impl Into<String>) -> Self {
        let op = match self.backend {
            DatabaseBackend::Postgres => "ILIKE",
            _ => "LIKE",
        };
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op,
            val: pattern.into().into_param(),
        });
        self
    }

    pub fn or_where_like(mut self, col: &str, pattern: impl Into<String>) -> Self {
        let op = match self.backend {
            DatabaseBackend::Postgres => "ILIKE",
            _ => "LIKE",
        };
        self.clauses.push(WhereClause::Op {
            or: true,
            col: col.to_string(),
            op,
            val: pattern.into().into_param(),
        });
        self
    }

    pub fn where_null(mut self, col: &str) -> Self {
        self.clauses.push(WhereClause::IsNull {
            or: false,
            col: col.to_string(),
            negated: false,
        });
        self
    }

    pub fn where_not_null(mut self, col: &str) -> Self {
        self.clauses.push(WhereClause::IsNull {
            or: false,
            col: col.to_string(),
            negated: true,
        });
        self
    }

    pub fn where_in<I, V>(mut self, col: &str, vals: I) -> Self
    where
        I: IntoIterator<Item = V>,
        V: IntoParam,
    {
        self.clauses.push(WhereClause::InList {
            or: false,
            col: col.to_string(),
            negated: false,
            vals: vals.into_iter().map(IntoParam::into_param).collect(),
        });
        self
    }

    pub fn where_between(mut self, col: &str, min: impl IntoParam, max: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Between {
            or: false,
            col: col.to_string(),
            min: min.into_param(),
            max: max.into_param(),
        });
        self
    }

    pub fn where_group<F>(mut self, f: F) -> Self
    where
        F: FnOnce(WhereGroup) -> WhereGroup,
    {
        let sub = f(WhereGroup::new(self.backend));
        if !sub.clauses.is_empty() {
            self.clauses.push(WhereClause::Group {
                or: false,
                clauses: sub.clauses,
            });
        }
        self
    }

    pub fn or_where_group<F>(mut self, f: F) -> Self
    where
        F: FnOnce(WhereGroup) -> WhereGroup,
    {
        let sub = f(WhereGroup::new(self.backend));
        if !sub.clauses.is_empty() {
            self.clauses.push(WhereClause::Group {
                or: true,
                clauses: sub.clauses,
            });
        }
        self
    }

    /// Compare two columns (`AND left <op> right`).
    pub fn where_column(mut self, left: &str, op: &str, right: &str) -> Self {
        self.clauses.push(WhereClause::ColOp {
            or: false,
            left: left.to_string(),
            op: op.to_string(),
            right: right.to_string(),
        });
        self
    }

    /// Compare two columns (`OR left <op> right`).
    pub fn or_where_column(mut self, left: &str, op: &str, right: &str) -> Self {
        self.clauses.push(WhereClause::ColOp {
            or: true,
            left: left.to_string(),
            op: op.to_string(),
            right: right.to_string(),
        });
        self
    }

    /// Add a parameterized raw SQL predicate (`?` placeholders auto-adapt to `$N` on PostgreSQL).
    pub fn where_raw(mut self, sql: &str, params: Vec<Value>) -> Self {
        self.clauses.push(WhereClause::Raw {
            or: false,
            sql: sql.to_string(),
            params,
        });
        self
    }

    /// Add an `OR` parameterized raw SQL predicate (`?` placeholders auto-adapt to `$N` on PostgreSQL).
    pub fn or_where_raw(mut self, sql: &str, params: Vec<Value>) -> Self {
        self.clauses.push(WhereClause::Raw {
            or: true,
            sql: sql.to_string(),
            params,
        });
        self
    }
}

