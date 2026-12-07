use std::marker::PhantomData;

use async_trait::async_trait;
use syathir_core::Result;

use crate::query_builder::DbExec;
use crate::record::Record;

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
}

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

    pub fn make(&self) -> Vec<M> {
        self.factory.make_many(self.count)
    }

    pub async fn create<E: DbExec>(&self, exec: &E) -> Result<Vec<i64>> {
        self.factory.create_many(self.count, exec).await
    }
}

#[async_trait]
pub trait FactoryInsert<M>: Factory<M>
where
    M: Record,
{

    async fn create<E: DbExec>(&self, exec: &E) -> Result<i64> {
        let model = self.definition();
        model.insert(exec).await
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
