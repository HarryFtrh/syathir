//! SeaORM entity definition for the `products` table.
//!
//! This is the internal persistence model for the Catalog bounded context.
//! External modules MUST NOT import from here — use [`super::contract::CatalogContract`] instead.

use sea_orm::entity::prelude::*;

/// SeaORM model for the `products` table.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "products")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub name: String,
    pub price: i64,
    pub stock: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
