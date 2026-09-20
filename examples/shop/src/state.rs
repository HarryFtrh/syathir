//! Shared process state for the shop API.

use std::sync::Arc;

use syathir::orm::Db;
use syathir::prelude::*;

#[derive(Clone)]
pub struct ShopState {
    pub db: Db,
    pub auth: Auth,
    pub users: Arc<MemoryUserProvider>,
    pub events: Arc<EventBus>,
    pub queue: Arc<MemoryQueue>,
    pub notify: Arc<Notifier>,
}

impl ShopState {
    pub fn new(
        db: Db,
        users: Arc<MemoryUserProvider>,
        auth: Auth,
        events: Arc<EventBus>,
        queue: Arc<MemoryQueue>,
        notify: Arc<Notifier>,
    ) -> Self {
        Self {
            db,
            auth,
            users,
            events,
            queue,
            notify,
        }
    }
}

