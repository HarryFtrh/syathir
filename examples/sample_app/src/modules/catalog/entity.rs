//! Syathir Native Record definition for the `products` table.
//!
//! This is the internal persistence model for the Catalog bounded context.
//! External modules MUST NOT import from here — use [`super::contract::CatalogContract`] instead.

use syathir::prelude::*;

/// Syathir ActiveRecord model for the `products` table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Record)]
#[table("products")]
pub struct Model {
    #[pk]
    pub id: i64,
    pub name: String,
    pub price: i64,
    pub stock: i64,
}
