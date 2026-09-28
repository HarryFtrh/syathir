//! Public API contract surface for the Catalog bounded context.
//!
//! Other modules MUST use this trait to interact with Catalog.
//! Direct imports of Catalog internals (`entity`, `service`) are forbidden.
//!
//! # Usage from another module
//! ```rust,ignore
//! use crate::modules::catalog::contract::{CatalogContract, ProductSummary};
//!
//! async fn handler(Contract(catalog): Contract<dyn CatalogContract>) -> impl IntoResponse {
//!     let product = catalog.get_product(1).await;
//!     Json(product)
//! }
//! ```

/// A trimmed-down product view safe to share across module boundaries.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProductSummary {
    pub id: i64,
    pub name: String,
    pub price: i64,
    pub in_stock: bool,
}

/// The Catalog module's public contract — the only thing other modules are allowed to call.
#[async_trait::async_trait]
pub trait CatalogContract: Send + Sync {
    /// Fetch a single product by ID. Returns `None` if not found.
    async fn get_product(&self, id: i64) -> Option<ProductSummary>;

    /// Check available stock for a product. Returns 0 if the product does not exist.
    async fn check_stock(&self, product_id: i64) -> i64;
}
