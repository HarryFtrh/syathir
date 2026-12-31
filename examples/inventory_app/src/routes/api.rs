//! Application API routes mounted under `/api/v1`.

use syathir::prelude::*;

pub fn routes() -> RouteGroup {
    RouteGroup::prefix("/api/v1").get("/status", status)
}

async fn status() -> ApiResult {
    ok(json!({
        "framework": "Syathir",
        "version": syathir::VERSION,
        "status": "ok"
    }))
}
