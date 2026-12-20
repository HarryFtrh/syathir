use axum::http::HeaderName;

pub static X_INERTIA: HeaderName = HeaderName::from_static("x-inertia");

pub static X_INERTIA_VERSION: HeaderName = HeaderName::from_static("x-inertia-version");

pub static X_INERTIA_LOCATION: HeaderName = HeaderName::from_static("x-inertia-location");

pub static X_INERTIA_PARTIAL_DATA: HeaderName = HeaderName::from_static("x-inertia-partial-data");

pub static X_INERTIA_PARTIAL_COMPONENT: HeaderName =
    HeaderName::from_static("x-inertia-partial-component");

pub static X_INERTIA_PARTIAL_EXCEPT: HeaderName =
    HeaderName::from_static("x-inertia-partial-except");

pub static X_INERTIA_RESET: HeaderName = HeaderName::from_static("x-inertia-reset");
