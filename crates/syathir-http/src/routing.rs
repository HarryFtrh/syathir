//! Route helpers re-exported from Axum for a stable syathir API surface.

pub use axum::routing::{
    any, delete, get, head, options, patch, post, put, trace, MethodFilter, MethodRouter, Route,
};
