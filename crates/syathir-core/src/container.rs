//! Typed service registry — thin DI without a heavy container.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

/// Process-wide typed services (`Db`, custom clients, …).
///
/// Prefer Axum `Extension` for request-scoped HTTP deps. Use this for
/// non-HTTP boot wiring and for modules that need each other at register time.
#[derive(Clone, Default)]
pub struct ServiceContainer {
    map: Arc<RwLock<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>>,
}

impl ServiceContainer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register (or replace) a service by concrete type.
    pub fn set<T>(&self, value: T)
    where
        T: Send + Sync + 'static,
    {
        self.map
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(TypeId::of::<T>(), Arc::new(value));
    }

    /// Register (or replace) a service that is already wrapped in an `Arc<T>`.
    /// This prevents double wrapping into `Arc<Arc<T>>`.
    pub fn set_arc<T>(&self, value: Arc<T>)
    where
        T: Send + Sync + 'static,
    {
        self.map
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(TypeId::of::<T>(), value);
    }

    /// Fetch a previously registered service.
    pub fn get<T>(&self) -> Option<Arc<T>>
    where
        T: Send + Sync + 'static,
    {
        self.map
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&TypeId::of::<T>())
            .and_then(|arc| arc.clone().downcast::<T>().ok())
    }

    pub fn contains<T>(&self) -> bool
    where
        T: Send + Sync + 'static,
    {
        self.map
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&TypeId::of::<T>())
    }

    /// Fetch a registered service by its raw TypeId as an `Arc<dyn Any + Send + Sync>`.
    pub fn get_by_type_id(&self, type_id: &TypeId) -> Option<Arc<dyn Any + Send + Sync>> {
        self.map
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(type_id)
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_roundtrip() {
        let c = ServiceContainer::new();
        c.set(String::from("syathir"));
        assert_eq!(c.get::<String>().unwrap().as_str(), "syathir");
        assert!(c.contains::<String>());
        assert!(!c.contains::<i32>());
    }
}
