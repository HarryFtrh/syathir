//! Template layer scaffold (Blade-like DX).
//!
//! Planned: Askama (type-safe) as default engine.

#![forbid(unsafe_code)]

use serde::Serialize;
use syathir_core::{Result, SyathirError};

pub mod inertia;

pub use inertia::{Inertia, InertiaPage, InertiaResponse};

/// Render a named view with serializable data.
pub fn render<T: Serialize>(_name: &str, _data: &T) -> Result<String> {
    Err(SyathirError::Config(
        "syathir-view: template engine not wired yet (Askama coming next)".into(),
    ))
}

