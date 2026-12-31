use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};

use crate::user::User;

/// Trait defining `Guard` behavior for gate.
#[async_trait]
pub trait Guard: Send + Sync {
    async fn user(&self) -> Result<Option<User>>;
    async fn check(&self) -> Result<bool> {
        Ok(self.user().await?.is_some())
    }
}

/// Middleware or guard type `GuestGuard` for gate.
pub struct GuestGuard;

#[async_trait]
impl Guard for GuestGuard {
    async fn user(&self) -> Result<Option<User>> {
        Ok(None)
    }
}

pub type Ability = Arc<dyn Fn(Option<&User>) -> bool + Send + Sync>;

pub type BeforeHook = Arc<dyn Fn(Option<&User>, &str) -> Option<bool> + Send + Sync>;

/// `Gate` type for gate.
#[derive(Clone)]
pub struct Gate {
    abilities: Arc<RwLock<HashMap<String, Ability>>>,
    before_hooks: Arc<RwLock<Arc<[BeforeHook]>>>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            abilities: Arc::new(RwLock::new(HashMap::new())),
            before_hooks: Arc::new(RwLock::new(Arc::from([]))),
        }
    }
}

impl Gate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn before(&self, hook: BeforeHook) {
        let mut guard = self.before_hooks.write().unwrap_or_else(|e| e.into_inner());
        let mut next: Vec<BeforeHook> = guard.iter().cloned().collect();
        next.push(hook);
        *guard = Arc::from(next);
    }

    pub fn define(&self, ability: impl Into<String>, check: Ability) {
        self.abilities
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(ability.into(), check);
    }

    pub fn allows(&self, ability: &str, user: Option<&User>) -> bool {
        let hooks = Arc::clone(&self.before_hooks.read().unwrap_or_else(|e| e.into_inner()));
        for hook in hooks.iter() {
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
        handler.is_some_and(|f| f(user))
    }

    pub fn denies(&self, ability: &str, user: Option<&User>) -> bool {
        !self.allows(ability, user)
    }

    pub fn authorize(&self, ability: &str, user: Option<&User>) -> Result<()> {
        if self.allows(ability, user) {
            Ok(())
        } else if user.is_some() {
            Err(SyathirError::Forbidden)
        } else {
            Err(SyathirError::Unauthorized)
        }
    }
}

/// Trait defining `Policy` behavior for gate.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::user::Authorizable;

    #[test]
    fn before_hooks_append_and_evaluate_in_order() {
        let gate = Gate::new();
        gate.before(Arc::new(|user, ability| {
            if ability == "blocked" {
                return Some(false);
            }
            user.filter(|u| u.has_role("root")).map(|_| true)
        }));
        gate.before(Arc::new(|user, ability| {
            if ability == "audit.read" {
                return user.map(|u| u.has_role("auditor"));
            }
            None
        }));

        let root = User::new(1, "root@example.com", "Root").with_role("root");
        let auditor = User::new(2, "aud@example.com", "Auditor").with_role("auditor");

        assert!(gate.allows("anything", Some(&root)));
        assert!(gate.allows("audit.read", Some(&auditor)));
        assert!(!gate.allows("blocked", Some(&root)));
        assert!(!gate.allows("other", Some(&auditor)));
    }

    #[test]
    fn authorize_returns_forbidden_for_authenticated_and_unauthorized_for_guest() {
        let gate = Gate::new();
        let user = User::new(1, "u@example.com", "User");

        assert!(matches!(
            gate.authorize("admin.panel", Some(&user)),
            Err(SyathirError::Forbidden)
        ));
        assert!(matches!(
            gate.authorize("admin.panel", None),
            Err(SyathirError::Unauthorized)
        ));
    }
}
