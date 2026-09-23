//! Model Factory system for generating mock records.

use async_trait::async_trait;
use sea_orm::{
    ActiveModelBehavior, ActiveModelTrait, DatabaseConnection, EntityTrait, IntoActiveModel,
};
use syathir_core::Result;

/// Factory for generating model instances or inserting mock rows into the database.
pub trait Factory<A>: Send + Sync + 'static
where
    A: ActiveModelTrait + Send + Sync,
{
    /// Define the default attributes for the active model.
    fn definition(&self) -> A;

    /// Generate an in-memory instance without inserting into database.
    fn make(&self) -> A {
        self.definition()
    }

    /// Generate multiple in-memory instances.
    fn make_many(&self, count: usize) -> Vec<A> {
        (0..count).map(|_| self.definition()).collect()
    }
}

/// Helper extension trait for executing factory insertions.
#[async_trait]
pub trait FactoryInsert<A, E>: Factory<A>
where
    A: ActiveModelTrait<Entity = E> + ActiveModelBehavior + Send + Sync,
    E: EntityTrait + Send + Sync,
    E::Model: IntoActiveModel<A> + Send + Sync,
{
    /// Insert a single generated record into the database.
    async fn create(&self, db: &DatabaseConnection) -> Result<E::Model> {
        let active_model = self.definition();
        active_model
            .insert(db)
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))
    }

    /// Insert multiple generated records into the database.
    async fn create_many(&self, count: usize, db: &DatabaseConnection) -> Result<Vec<E::Model>> {
        let mut results = Vec::with_capacity(count);
        for _ in 0..count {
            results.push(self.create(db).await?);
        }
        Ok(results)
    }
}

impl<F, A, E> FactoryInsert<A, E> for F
where
    F: Factory<A>,
    A: ActiveModelTrait<Entity = E> + ActiveModelBehavior + Send + Sync,
    E: EntityTrait + Send + Sync,
    E::Model: IntoActiveModel<A> + Send + Sync,
{
}
