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

    pub async fn then<R>(self, f: impl FnOnce(T) -> R) -> Result<R> {
        let mut value = self.passable;
        for pipe in self.pipes {
            value = pipe.handle(value).await?;
        }
        Ok(f(value))
    }

    pub async fn finish(self) -> Result<T> {
        self.then(|v| v).await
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
}
