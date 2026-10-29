//! Lightweight HTML view renderer & Inertia.js shell layer for Syathir.
//!
//! Re-exports from [`syathir_inertia`].

#![forbid(unsafe_code)]

pub use syathir_inertia as inertia;
pub use syathir_inertia::{
    escape_html, render, render_template, view, Inertia, InertiaConfig, InertiaError, InertiaPage,
    InertiaResponse, ViewEngine, X_INERTIA, X_INERTIA_LOCATION, X_INERTIA_PARTIAL_COMPONENT,
    X_INERTIA_PARTIAL_DATA, X_INERTIA_PARTIAL_EXCEPT, X_INERTIA_RESET, X_INERTIA_VERSION,
};
