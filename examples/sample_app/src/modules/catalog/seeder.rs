//! Database seeder for Catalog domain products.

use async_trait::async_trait;
use sea_orm::ActiveValue::Set;
use sea_orm::{ActiveModelTrait, DatabaseConnection};
use syathir::prelude::*;
use syathir::seeder::Seeder;

use super::entity;

/// Seeds initial dummy catalog inventory for development and testing.
#[derive(Default)]
pub struct ProductSeeder;

#[async_trait]
impl Seeder for ProductSeeder {
    async fn run(&self, db: &DatabaseConnection) -> Result<()> {
        let sample_products = [
            ("Mechanical Keyboard Pro", 1499000, 25),
            ("Wireless Ergonomic Mouse", 699000, 40),
            ("Ultra-Wide IPS Monitor 34\"", 6500000, 10),
            ("Noise-Cancelling Studio Headset", 1850000, 18),
            ("Aluminum Monitor Arm Dual", 890000, 30),
        ];

        for (name, price, stock) in sample_products {
            let item = entity::ActiveModel {
                id: sea_orm::ActiveValue::NotSet,
                name: Set(name.to_string()),
                price: Set(price),
                stock: Set(stock),
            };
            item.insert(db)
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
        }

        Ok(())
    }

    fn seeder_name(&self) -> &'static str {
        "ProductSeeder"
    }
}
