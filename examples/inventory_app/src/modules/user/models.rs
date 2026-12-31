//! `User` domain model generated from `schema.syathir`.

use serde::{Deserialize, Serialize};
use syathir::orm::Model;
use syathir::Record;

#[derive(Clone, Debug, Serialize, Deserialize, Record)]
#[table("users")]
#[soft_delete]
#[timestamps]
pub struct User {
    #[pk(manual)]
    pub id: i64,
    #[scope("tenant")]
    pub tenant_id: i64,
    pub email: String,
    pub name: String,
    pub password: String,
    pub role: crate::modules::enums::Role,
    pub is_active: bool,
    #[skip_insert]
    #[skip_update]
    pub created_at: chrono::DateTime<chrono::Utc>,
    #[skip_insert]
    pub updated_at: chrono::DateTime<chrono::Utc>,
    #[skip_insert]
    #[skip_update]
    pub deleted_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl Model for User {
    type Key = i64;

    fn key(&self) -> Self::Key {
        self.id
    }
}
