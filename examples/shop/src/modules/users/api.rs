//! Public API of `users`.

use syathir::auth::UserProvider;
use syathir::core::{Result, SyathirError};
use syathir::prelude::User;

use crate::state::ShopState;

pub async fn find_email(state: &ShopState, user_id: i64) -> Result<String> {
    let user = state
        .users
        .find_by_id(user_id)
        .await?
        .ok_or_else(|| SyathirError::NotFound(format!("user {user_id}")))?;
    Ok(user.email)
}

pub async fn get(state: &ShopState, user_id: i64) -> Result<User> {
    state
        .users
        .find_by_id(user_id)
        .await?
        .ok_or_else(|| SyathirError::NotFound(format!("user {user_id}")))
}
