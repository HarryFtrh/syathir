use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};

use crate::user::User;

#[async_trait]
pub trait Guard: Send + Sync {
    async fn user(&self) -> Result<Option<User>>;
    async fn check(&self) -> Result<bool> {
        Ok(self.user().await?.is_some())
    }
}

pub struct GuestGuard;

#[async_trait]
impl Guard for GuestGuard {
    async fn user(&self) -> Result<Option<User>> {
        Ok(None)
    }
}

pub type Ability = Arc<dyn Fn(Option<&User>) -> bool + Send + Sync>;

pub type BeforeHook = Arc<dyn Fn(Option<&User>, &str) -> Option<bool> + Send + Sync>;

#[derive(Clone, Default)]
pub struct Gate {
    abilities: Arc<RwLock<HashMap<String, Ability>>>,
    before_hook: Arc<RwLock<Option<BeforeHook>>>,
}

pub type Authorizer = Gate;

impl Gate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn before(&self, hook: BeforeHook) {
        *self.before_hook.write().unwrap_or_else(|e| e.into_inner()) = Some(hook);
    }

    pub fn define(&self, ability: impl Into<String>, check: Ability) {
        self.abilities
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(ability.into(), check);
    }

    pub fn allows(&self, ability: &str, user: Option<&User>) -> bool {

        let hook = self
            .before_hook
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(hook) = hook {
            if let Some(granted) = hook(user, ability) {
                return granted;
            }
        }

        let handler = self
            .abilities
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(ability)
            .cloned();
        handler.map(|f| f(user)).unwrap_or(false)
    }

    pub fn denies(&self, ability: &str, user: Option<&User>) -> bool {
        !self.allows(ability, user)
    }

    pub fn authorize(&self, ability: &str, user: Option<&User>) -> Result<()> {
        if self.allows(ability, user) {
            Ok(())
        } else {
            Err(SyathirError::Unauthorized)
        }
    }
}

#[async_trait]
pub trait Policy<T: Send + Sync>: Send + Sync {
    async fn view_any(&self, user: Option<&User>) -> bool {
        let _ = user;
        false
    }

    async fn view(&self, user: Option<&User>, resource: &T) -> bool {
        let _ = (user, resource);
        false
    }

    async fn create(&self, user: Option<&User>) -> bool {
        let _ = user;
        false
    }

    async fn update(&self, user: Option<&User>, resource: &T) -> bool {
        let _ = (user, resource);
        false
    }

    async fn delete(&self, user: Option<&User>, resource: &T) -> bool {
        let _ = (user, resource);
        false
    }
}

pub use Policy as AccessPolicy;
