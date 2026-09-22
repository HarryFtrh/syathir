//! Native ClickHouse OLAP integration for zero-Kafka real-time analytics.
//!
//! Provides:
//! - [`ClickHouseDdl`]: DDL generators for `MaterializedPostgreSQL` (CDC direct from Postgres WAL) and federated engines.
//! - [`ClickHouseClient`]: In-memory async batch buffer with ClickHouse `JSONEachRow` formatter.
//! - [`ClickHouseConfig`]: Typed configuration for ClickHouse HTTP interface.

pub mod client;
pub mod config;
pub mod ddl;

pub use client::ClickHouseClient;
pub use config::ClickHouseConfig;
pub use ddl::ClickHouseDdl;
