//! `UserRepository` — migration-aware repository backed by `Record`, `ModelQuery`, and `DbExec`.

use super::models::User;
use super::requests::CreateUserRequest;
use super::requests::UpdateUserRequest;
use syathir::orm::{DbExec, IntoParam, Record, Value};
use syathir::prelude::*;

pub struct UserRepository;

impl UserRepository {
    /// Paginate records (clamped per_page, fail-closed on active scope).
    pub async fn paginate<E: DbExec>(exec: &E, page: u64, per_page: u64) -> Result<Page<User>> {
        User::query(exec)
            .order_col_desc(User::C_ID)
            .paginate(page.max(1), per_page.clamp(1, 100))
            .await
    }

    /// Fetch a single record by primary key (respecting soft deletes & active scope).
    pub async fn find<E: DbExec>(exec: &E, id: i64) -> Result<User> {
        User::find_or_fail(exec, id).await
    }

    /// Insert a validated record (automatically enforces active scopes & timestamps).
    pub async fn create<E: DbExec>(exec: &E, payload: CreateUserRequest) -> Result<User> {
        let mut fields: Vec<(&'static str, Value)> = Vec::new();
        fields.push((User::COL_ID, payload.id.into_param()));
        fields.push((User::COL_EMAIL, payload.email.into_param()));
        fields.push((User::COL_NAME, payload.name.into_param()));
        fields.push((User::COL_IS_ACTIVE, payload.is_active.into_param()));
        User::create(exec, &fields).await
    }

    /// Partially update a record by primary key (fail-closed on active scope).
    pub async fn update<E: DbExec>(exec: &E, id: i64, payload: UpdateUserRequest) -> Result<User> {
        let mut fields: Vec<(&'static str, Value)> = Vec::new();
        if let Some(v) = payload.email {
            fields.push((User::COL_EMAIL, v.into_param()));
        }
        if let Some(v) = payload.name {
            fields.push((User::COL_NAME, v.into_param()));
        }
        if let Some(v) = payload.is_active {
            fields.push((User::COL_IS_ACTIVE, v.into_param()));
        }
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "No fields provided for update".into(),
            ));
        }
        let mut updated = User::query(exec)
            .where_col_eq(User::C_ID, id)
            .update_returning(&fields)
            .await?;
        updated
            .pop()
            .ok_or_else(|| SyathirError::NotFound(format!("{} not found", User::TABLE)))
    }

    /// Soft-delete (if `@soft_deletes`) or delete a record by primary key.
    pub async fn delete<E: DbExec>(exec: &E, id: i64) -> Result<u64> {
        User::delete_by_id(exec, id).await
    }
}
