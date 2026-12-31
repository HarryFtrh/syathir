use std::marker::PhantomData;

use async_trait::async_trait;
use syathir_core::Result;

use crate::query_builder::DbExec;
use crate::record::Record;

/// Trait defining `Factory` behavior for factory.
pub trait Factory<M>: Send + Sync + 'static
where
    M: Record,
{
    fn definition(&self) -> M;

    fn make(&self) -> M {
        self.definition()
    }

    fn make_many(&self, count: usize) -> Vec<M> {
        (0..count).map(|_| self.definition()).collect()
    }

    fn count(&self, count: usize) -> FactoryBuilder<'_, Self, M>
    where
        Self: Sized,
    {
        FactoryBuilder::new(self, count)
    }

    /// Creates a builder with a state override closure applied to every generated model.
    fn state<Mod>(&self, modifier: Mod) -> FactoryBuilder<'_, Self, M>
    where
        Self: Sized,
        Mod: Fn(&mut M) + Send + Sync + 'static,
    {
        FactoryBuilder::new(self, 1).state(modifier)
    }
}

type StateModifier<M> = Box<dyn Fn(&mut M) + Send + Sync>;

/// Builder for constructing `FactoryBuilder` in factory.
pub struct FactoryBuilder<'a, F, M> {
    factory: &'a F,
    count: usize,
    modifiers: Vec<StateModifier<M>>,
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
            modifiers: Vec::new(),
            _marker: PhantomData,
        }
    }

    /// Sets how many models to build or insert.
    pub fn count(mut self, count: usize) -> Self {
        self.count = count;
        self
    }

    /// Appends a state modifier applied in order to every generated model.
    pub fn state<Mod>(mut self, modifier: Mod) -> Self
    where
        Mod: Fn(&mut M) + Send + Sync + 'static,
    {
        self.modifiers.push(Box::new(modifier));
        self
    }

    fn build_one(&self) -> M {
        let mut model = self.factory.definition();
        for modifier in &self.modifiers {
            modifier(&mut model);
        }
        model
    }

    pub fn make_one(&self) -> M {
        self.build_one()
    }

    pub fn make(&self) -> Vec<M> {
        (0..self.count).map(|_| self.build_one()).collect()
    }

    pub async fn create<E: DbExec>(&self, exec: &E) -> Result<Vec<i64>> {
        let mut results = Vec::with_capacity(self.count);
        for _ in 0..self.count {
            let model = self.build_one();
            results.push(model.insert(exec).await?);
        }
        Ok(results)
    }

    /// Inserts all generated models and returns each `(inserted_id, model)` pair.
    pub async fn create_models<E: DbExec>(&self, exec: &E) -> Result<Vec<(i64, M)>> {
        let mut results = Vec::with_capacity(self.count);
        for _ in 0..self.count {
            let model = self.build_one();
            let id = model.insert(exec).await?;
            results.push((id, model));
        }
        Ok(results)
    }
}

/// Trait defining `FactoryInsert` behavior for factory.
#[async_trait]
pub trait FactoryInsert<M>: Factory<M>
where
    M: Record,
{
    async fn create<E: DbExec>(&self, exec: &E) -> Result<i64> {
        let model = self.definition();
        model.insert(exec).await
    }

    /// Inserts a single generated model and returns `(inserted_id, model)`.
    async fn create_model<E: DbExec>(&self, exec: &E) -> Result<(i64, M)> {
        let model = self.definition();
        let id = model.insert(exec).await?;
        Ok((id, model))
    }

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
