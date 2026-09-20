//! `OrderResource` API response transformer generated from `schema.syathir`.

use serde::Serialize;
use syathir::resource::Resource;
use crate::models::order::Order;

#[derive(Debug, Clone, Serialize)]
pub struct OrderResource {
    pub data: Order,
}

impl Resource for OrderResource {
    type Model = Order;

    fn make(model: Self::Model) -> Self {
        Self { data: model }
    }
}
