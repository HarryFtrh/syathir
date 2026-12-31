//! `OrderResource` API response transformer generated from `schema.syathir`.

use super::models::Order;
use syathir::resource::{Resource, ResourceObject};

pub struct OrderResource;

impl Resource for OrderResource {
    type Model = Order;

    fn to_object(model: &Self::Model) -> ResourceObject {
        ResourceObject::new()
            .put("id", model.id)
            .put("tenant_id", model.tenant_id)
            .put("item_id", model.item_id)
            .put("quantity", model.quantity)
            .put("created_at", model.created_at)
            .put("updated_at", model.updated_at)
    }
}
