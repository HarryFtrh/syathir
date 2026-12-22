use syathir::auth::totp::Totp;
use syathir::http::{HealthCheckRegistry, HealthStatus, WebSocketHub, WsMessage};
use syathir::orm::AuditLogger;
use syathir::prelude::*;
use syathir::queue::DatabaseQueue;
use syathir::seeder::faker::{self, Faker};
use syathir::sign::WebhookVerifier;
use syathir::{OpenApiBuilder, OpenApiOperation};

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("products")]
struct Product {
    #[pk]
    #[serde(default)]
    id: i64,
    sku: String,
    name: String,
    price: i64,
}

struct ProductController;

#[syathir::controller("/products")]
impl ProductController {
    #[get("/")]
    async fn index(db: Db, Query(q): Query<PaginationParams>) -> ApiResult<Page<Product>> {
        ok(Product::query(&db)
            .order_desc("id")
            .paginate(q.page, q.per_page)
            .await?)
    }

    #[post("/")]
    async fn store(db: Db, Json(p): Json<Product>) -> CreatedResult {
        created(json!({ "id": p.insert(&db).await? }))
    }
}

define_policy!(CanApproveOrder, |u| u.role == "admin");

define_routes! {
    pub mod doc_routes {
        HEALTH / health => "/healthz";
        ORDER_SHOW / order_show => "/api/v1/orders/{id}" (id: i64);
    }
}

async fn approve_order(auth: Authorized<CanApproveOrder>) -> ApiResult {
    ok(json!({ "approved_by": auth.user().email }))
}

define_module!(
    DocSampleModule,
    "doc_sample",
    "/api/v1/doc-sample",
    Router::new().route("/approve", post(approve_order))
);

#[tokio::test]
async fn documented_examples_compile_and_run() {
    let _routes = RouteGroup::prefix("/api/v1")
        .merge(ProductController::routes())
        .auto_crud_searchable::<Product>("/catalog", &["sku", "name"]);

    assert_eq!(doc_routes::HEALTH, "/healthz");
    assert_eq!(doc_routes::health(), "/healthz");
    assert_eq!(doc_routes::ORDER_SHOW, "/api/v1/orders/{id}");
    assert_eq!(doc_routes::order_show(42), "/api/v1/orders/42");

    let _module = DocSampleModule;
    assert_eq!(_module.name(), "doc_sample");

    let secret = Totp::generate_secret();
    let totp = Totp::new(secret).unwrap();
    assert!(!totp.provisioning_uri("Syathir", "u@example.com").is_empty());

    let _logger = AuditLogger::new();

    let db = Db::sqlite("sqlite::memory:").await.unwrap();
    let _queue = DatabaseQueue::from_db(&db);

    let registry = HealthCheckRegistry::new();
    registry.register("database", || async { Ok(None) }).await;
    let report = registry.evaluate().await;
    assert_eq!(report.status, HealthStatus::Up);

    let hub = WebSocketHub::new();
    hub.join("orders_room", "client_42").await;
    hub.broadcast("orders_room", WsMessage::Text("ok".into()))
        .await;

    assert!(!faker::email().is_empty());
    assert_eq!(Faker::with_seed(42).name(), Faker::with_seed(42).name());

    let _openapi = OpenApiBuilder::new("Commerce API", "1.0.0")
        .bearer_auth()
        .post(
            "/api/orders/{id}/checkout",
            OpenApiOperation::new("Checkout an order")
                .tag("Orders")
                .bearer_secured()
                .path_param("id", "string", "Order UUID")
                .response(200, "Order checked out", None),
        )
        .into_router("/docs", "/openapi.json");

    let runner = WorkflowRunner::memory();
    let first = runner
        .run("po-doc-1", "approval", |ctx| async move {
            let draft: String = ctx.step("draft", || async { Ok("D1".into()) }).await?;
            let Some(sig) = ctx.wait_for_signal::<serde_json::Value>("approved").await? else {
                return Ok(ctx.suspended("approved").await);
            };
            Ok(WorkflowOutcome::Completed(format!("{draft}:{}", sig["by"])))
        })
        .await
        .unwrap();
    assert_eq!(
        first,
        WorkflowOutcome::Suspended {
            workflow_id: "po-doc-1".into(),
            signal: "approved".into(),
        }
    );

    assert!(!WebhookVerifier::verify_sha512_parts(
        &[b"a", b"b"],
        "deadbeef"
    ));
}
