use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("orders")]
pub struct Order {
    #[pk]
    pub id: i64,
    #[scope("tenant")]
    pub tenant_id: i64,
    pub sku: String,
    pub qty: i64,
    pub status: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct CreateOrderInput {
    #[validate(length(min = 1, max = 64))]
    pub sku: String,
    #[validate(range(min = 1))]
    pub qty: i64,
}

#[derive(Debug, Serialize)]
pub struct OrderPlacedResponse {
    pub order: Order,
    pub remaining_on_hand: i64,
    pub stock_event_id: String,
}
