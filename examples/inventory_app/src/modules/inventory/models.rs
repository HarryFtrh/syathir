use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("inventory_items")]
pub struct InventoryItem {
    #[pk]
    pub id: i64,
    #[scope("tenant")]
    pub tenant_id: i64,
    pub sku: String,
    pub name: String,
    pub on_hand: i64,
}

#[derive(Debug, Deserialize, Validate)]
pub struct CreateItemInput {
    #[validate(length(min = 1, max = 64))]
    pub sku: String,
    #[validate(length(min = 1, max = 160))]
    pub name: String,
    #[validate(range(min = 0))]
    pub initial_stock: i64,
}

#[derive(Debug, Deserialize, Validate)]
pub struct AdjustStockInput {
    #[validate(length(min = 1, max = 64))]
    pub sku: String,
    pub delta: i64,
    #[validate(length(min = 1, max = 160))]
    pub reason: String,
    #[serde(default)]
    pub approvers: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct StockAdjustmentReceipt {
    pub sku: String,
    pub new_on_hand: i64,
    pub outbox_event_id: String,
    pub approval_status: String,
}
