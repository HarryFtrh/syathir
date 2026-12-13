use std::marker::PhantomData;

use crate::sql::IntoParam;

/// Marker trait linking a typed [`Column<M, T>`] to compatible parameter values.
pub trait CompatibleParam<Field>: IntoParam {}

impl<T: IntoParam> CompatibleParam<T> for T {}
impl CompatibleParam<String> for &str {}
impl CompatibleParam<String> for &String {}
impl<T: IntoParam> CompatibleParam<Option<T>> for T {}
impl CompatibleParam<Option<String>> for &str {}
impl CompatibleParam<Option<String>> for &String {}

/// Compile-time typed column descriptor bound to model `M` and Rust field type `T`.
pub struct Column<M, T> {
    pub name: &'static str,
    _marker: PhantomData<fn() -> (M, T)>,
}

impl<M, T> Clone for Column<M, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M, T> Copy for Column<M, T> {}

impl<M, T> std::fmt::Debug for Column<M, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Column").field(&self.name).finish()
    }
}

impl<M, T> Column<M, T> {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            _marker: PhantomData,
        }
    }
}
