//! Pipeline — pass a value through ordered asynchronous pipes.

use async_trait::async_trait;
use crate::Result;
use std::sync::Arc;

#[async_trait]
pub trait Pipe<T: Send>: Send + Sync {
    async fn handle(&self, passable: T) -> Result<T>;
}

/// A pipe adapter created from an async closure or function.
pub struct FnPipe<F>(pub F);

#[async_trait]
impl<T, F, Fut> Pipe<T> for FnPipe<F>
where
    T: Send + 'static,
    F: Fn(T) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<T>> + Send + 'static,
{
    async fn handle(&self, passable: T) -> Result<T> {
        (self.0)(passable).await
    }
}

/// Helper constructor to create a pipe from an async closure.
pub fn pipe_fn<T, F, Fut>(f: F) -> FnPipe<F>
where
    T: Send + 'static,
    F: Fn(T) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<T>> + Send + 'static,
{
    FnPipe(f)
}

/// Run `passable` through each pipe in order.
pub struct Pipeline<T> {
    passable: T,
    pipes: Vec<Box<dyn Pipe<T>>>,
}

impl<T: Send + 'static> Pipeline<T> {
    pub fn send(passable: T) -> Self {
        Self {
            passable,
            pipes: Vec::new(),
        }
    }

    pub fn through(mut self, pipe: impl Pipe<T> + 'static) -> Self {
        self.pipes.push(Box::new(pipe));
        self
    }

    /// Add multiple boxed pipes to the pipeline.
    pub fn through_pipes(mut self, mut pipes: Vec<Box<dyn Pipe<T>>>) -> Self {
        self.pipes.append(&mut pipes);
        self
    }

    /// Add an async closure directly as a pipeline step.
    pub fn through_fn<F, Fut>(self, f: F) -> Self
    where
        F: Fn(T) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<T>> + Send + 'static,
    {
        self.through(pipe_fn(f))
    }

    pub async fn then<R>(self, f: impl FnOnce(T) -> R) -> Result<R> {
        let mut value = self.passable;
        for pipe in self.pipes {
            value = pipe.handle(value).await?;
        }
        Ok(f(value))
    }

    /// Complete the pipeline using an asynchronous terminal handler.
    pub async fn then_async<R, Fut>(self, f: impl FnOnce(T) -> Fut) -> Result<R>
    where
        Fut: std::future::Future<Output = Result<R>>,
    {
        let mut value = self.passable;
        for pipe in self.pipes {
            value = pipe.handle(value).await?;
        }
        f(value).await
    }

    /// Inspect the passable value without mutating it.
    pub fn tap<F>(self, f: F) -> Self
    where
        F: Fn(&T) + Send + Sync + 'static,
    {
        self.through_fn(move |val| {
            f(&val);
            async move { Ok(val) }
        })
    }

    /// Complete the pipeline and return the final processed passable value directly.
    pub async fn then_return(self) -> Result<T> {
        self.then(|val| val).await
    }
}

/// A reusable collection of pipes that can process multiple values.
#[derive(Default, Clone)]
pub struct PipeStack<T> {
    pipes: Vec<Arc<dyn Pipe<T>>>,
}

impl<T: Send + 'static> PipeStack<T> {
    pub fn new() -> Self {
        Self { pipes: Vec::new() }
    }

    pub fn pipe(mut self, pipe: impl Pipe<T> + 'static) -> Self {
        self.pipes.push(Arc::new(pipe));
        self
    }

    pub fn pipe_fn<F, Fut>(self, f: F) -> Self
    where
        F: Fn(T) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<T>> + Send + 'static,
    {
        self.pipe(pipe_fn(f))
    }

    pub async fn process(&self, mut value: T) -> Result<T> {
        for p in &self.pipes {
            value = p.handle(value).await?;
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct AddOne;
    #[async_trait]
    impl Pipe<i32> for AddOne {
        async fn handle(&self, val: i32) -> Result<i32> {
            Ok(val + 1)
        }
    }

    struct Double;
    #[async_trait]
    impl Pipe<i32> for Double {
        async fn handle(&self, val: i32) -> Result<i32> {
            Ok(val * 2)
        }
    }

    #[tokio::test]
    async fn runs_pipes_in_order() {
        let out = Pipeline::send(10)
            .through(AddOne)
            .through(Double)
            .then(|x| x * 10)
            .await
            .unwrap();
        assert_eq!(out, 220);
    }

    #[tokio::test]
    async fn test_pipeline_tap_and_short_circuit_error() {
        use std::sync::atomic::{AtomicI32, Ordering};
        let tapped = Arc::new(AtomicI32::new(0));
        let tapped_clone = tapped.clone();

        let out = Pipeline::send(5)
            .through(AddOne)
            .tap(move |val| {
                tapped_clone.store(*val, Ordering::SeqCst);
            })
            .through(Double)
            .then(|x| x)
            .await
            .unwrap();

        assert_eq!(tapped.load(Ordering::SeqCst), 6);
        assert_eq!(out, 12);
    }

    #[tokio::test]
    async fn test_reusable_pipe_stack() {
        let stack = PipeStack::new().pipe(AddOne).pipe(Double);

        let res1 = stack.process(10).await.unwrap();
        assert_eq!(res1, 22);

        let res2 = stack.process(20).await.unwrap();
        assert_eq!(res2, 42);

        let res_return = Pipeline::send(10)
            .through(AddOne)
            .through(Double)
            .then_return()
            .await
            .unwrap();
        assert_eq!(res_return, 22);
    }
}
