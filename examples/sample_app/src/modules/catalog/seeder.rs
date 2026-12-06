//! Database seeder for Catalog domain products.

use async_trait::async_trait;
use syathir::prelude::*;
use syathir::seeder::Seeder;

use super::entity;

/// Seeds initial dummy catalog inventory for development and testing.
#[derive(Default)]
pub struct ProductSeeder;

#[async_trait]
impl Seeder for ProductSeeder {
    async fn run(&self, conn: &DatabaseConnection) -> Result<()> {
        let db = Db { conn: conn.clone() };
        let sample_products = [
            entity::Model {
                id: 0,
                name: "Mechanical Keyboard Pro".into(),
                price: 1499000,
                stock: 25,
            },
            entity::Model {
                id: 0,
                name: "Wireless Ergonomic Mouse".into(),
                price: 699000,
                stock: 40,
            },
            entity::Model {
                id: 0,
                name: "Ultra-Wide IPS Monitor 34\"".into(),
                price: 6500000,
                stock: 10,
            },
            entity::Model {
                id: 0,
                name: "Noise-Cancelling Studio Headset".into(),
                price: 1850000,
                stock: 18,
            },
            entity::Model {
                id: 0,
                name: "Aluminum Monitor Arm Dual".into(),
                price: 890000,
                stock: 30,
            },
        ];

        entity::Model::insert_many(&db, &sample_products).await?;
        Ok(())
    }

    fn seeder_name(&self) -> &'static str {
        "ProductSeeder"
    }
}
