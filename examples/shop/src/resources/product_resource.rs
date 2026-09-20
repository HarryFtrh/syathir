//! `ProductResource` API response transformer generated from `schema.syathir`.

use serde::Serialize;
use syathir::resource::Resource;
use crate::models::product::Product;

#[derive(Debug, Clone, Serialize)]
pub struct ProductResource {
    pub data: Product,
}

impl Resource for ProductResource {
    type Model = Product;

    fn make(model: Self::Model) -> Self {
        Self { data: model }
    }
}
