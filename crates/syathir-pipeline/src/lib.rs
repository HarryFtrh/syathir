//! Pipeline — pass a value through ordered pipes.
//!
//! Almost no Rust web kit ships this as first-class DX.

#![forbid(unsafe_code)]

use async_trait::async_trait;
use syathir_core::Result;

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

    pub async fn finish(self) -> Result<T> {
        self.then(|v| v).await
    }

    /// Alias for `finish()` to align with Laravel Pipeline `then_return`.
    pub async fn then_return(self) -> Result<T> {
        self.finish().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Add(i32);
    #[async_trait]
    impl Pipe<i32> for Add {
        async fn handle(&self, passable: i32) -> Result<i32> {
            Ok(passable + self.0)
        }
    }

    #[tokio::test]
    async fn runs_pipes_in_order() {
        let n = Pipeline::send(1)
            .through(Add(2))
            .through(Add(3))
            .finish()
            .await
            .unwrap();
        assert_eq!(n, 6);
    }

    #[tokio::test]
    async fn test_through_fn_and_then_async() {
        let n = Pipeline::send(10)
            .through_fn(|x| async move { Ok(x * 2) })
            .through(Add(5))
            .then_async(|final_val| async move { Ok(format!("result: {final_val}")) })
            .await
            .unwrap();
        assert_eq!(n, "result: 25");
    }
}
