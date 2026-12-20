#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProductSummary {
    pub id: i64,
    pub name: String,
    pub price: i64,
    pub in_stock: bool,
}

#[async_trait::async_trait]
pub trait CatalogContract: Send + Sync {

    async fn get_product(&self, id: i64) -> Option<ProductSummary>;

    async fn check_stock(&self, product_id: i64) -> i64;
}
