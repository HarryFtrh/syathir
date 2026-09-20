//! Framework-facing helpers on [`App`] — auth + shared extensions.

use axum::Extension;
use syathir_auth::{auth_router, bearer_auth, Auth};
use syathir_http::App;

/// Wire bearer auth the framework way (middleware + `Extension<Auth>`).
pub trait AppAuth {
    /// Mount `/auth/login` + `/auth/me` + `/auth/logout`, inject [`Auth`], run [`bearer_auth`].
    fn with_auth(self, auth: Auth) -> Self;

    /// Attach any `Clone + Send + Sync` value as an Axum extension (app state, Db, …).
    fn with_extension<T>(self, value: T) -> Self
    where
        T: Clone + Send + Sync + 'static;
}

impl AppAuth for App {
    fn with_auth(self, auth: Auth) -> Self {
        self.nest("/auth", auth_router()).map_router(|r| {
            r.layer(axum::middleware::from_fn(bearer_auth))
                .layer(Extension(auth))
        })
    }

    fn with_extension<T>(self, value: T) -> Self
    where
        T: Clone + Send + Sync + 'static,
    {
        self.map_router(|r| r.layer(Extension(value)))
    }
}
