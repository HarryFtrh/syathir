//! Model Factory system for generating mock records.

use std::marker::PhantomData;

use async_trait::async_trait;
use syathir_core::Result;

use crate::query_builder::DbExec;
use crate::record::Record;

/// Factory for generating model instances or inserting mock rows into the database.
pub trait Factory<M>: Send + Sync + 'static
where
    M: Record,
{
    /// Define the default attributes for the model.
    fn definition(&self) -> M;

    /// Generate an in-memory instance without inserting into database.
    fn make(&self) -> M {
        self.definition()
    }

    /// Generate multiple in-memory instances.
    fn make_many(&self, count: usize) -> Vec<M> {
        (0..count).map(|_| self.definition()).collect()
    }

    /// Create a fluent bulk builder for creating or persisting multiple model instances.
    fn count(&self, count: usize) -> FactoryBuilder<'_, Self, M>
    where
        Self: Sized,
    {
        FactoryBuilder::new(self, count)
    }
}

/// Fluent builder for generating or persisting a bulk batch of models.
pub struct FactoryBuilder<'a, F, M> {
    factory: &'a F,
    count: usize,
    _marker: PhantomData<M>,
}

impl<'a, F, M> FactoryBuilder<'a, F, M>
where
    F: Factory<M>,
    M: Record,
{
    pub fn new(factory: &'a F, count: usize) -> Self {
        Self {
            factory,
            count,
            _marker: PhantomData,
        }
    }

    /// Generate `count` in-memory instances without inserting into the database.
    pub fn make(&self) -> Vec<M> {
        self.factory.make_many(self.count)
    }

    /// Insert `count` generated records into the database and return their inserted IDs.
    pub async fn create<E: DbExec>(&self, exec: &E) -> Result<Vec<i64>> {
        self.factory.create_many(self.count, exec).await
    }
}

/// Helper extension trait for executing factory insertions.
#[async_trait]
pub trait FactoryInsert<M>: Factory<M>
where
    M: Record,
{
    /// Insert a single generated record into the database and return its inserted ID.
    async fn create<E: DbExec>(&self, exec: &E) -> Result<i64> {
        let model = self.definition();
        model.insert(exec).await
    }

    /// Insert multiple generated records into the database and return their inserted IDs.
    async fn create_many<E: DbExec>(&self, count: usize, exec: &E) -> Result<Vec<i64>> {
        let mut results = Vec::with_capacity(count);
        for _ in 0..count {
            results.push(self.create(exec).await?);
        }
        Ok(results)
    }
}

impl<F, M> FactoryInsert<M> for F
where
    F: Factory<M>,
    M: Record,
{
}
