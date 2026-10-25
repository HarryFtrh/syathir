//! Database Seeders and Model Factories for Syathir Framework.
//!
//! Provides:
//! - `Seeder` trait for declarative database population
//! - `DatabaseSeeder` orchestrator for running seeder batches
//! - `Factory` trait for generating mock model records

#![forbid(unsafe_code)]

pub mod factory;
pub mod faker;
pub mod registry;
pub mod seeder;

pub use factory::{Factory, FactoryInsert};
pub use faker::Faker;
pub use registry::DatabaseSeeder;
pub use seeder::Seeder;
