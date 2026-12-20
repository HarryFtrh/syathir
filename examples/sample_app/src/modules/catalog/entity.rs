use syathir::prelude::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Record)]
#[table("products")]
pub struct Model {
    #[pk]
    pub id: i64,
    pub name: String,
    pub price: i64,
    pub stock: i64,
}
