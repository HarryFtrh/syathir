//! `InventoryItemResource` API response transformer generated from `schema.syathir`.

use super::models::InventoryItem;
use syathir::resource::{Resource, ResourceObject};

pub struct InventoryItemResource;

impl Resource for InventoryItemResource {
    type Model = InventoryItem;

    fn to_object(model: &Self::Model) -> ResourceObject {
        ResourceObject::new()
            .put("id", model.id)
            .put("tenant_id", model.tenant_id)
            .put("sku", &model.sku)
            .put("name", &model.name)
            .put("on_hand", model.on_hand)
    }
}
