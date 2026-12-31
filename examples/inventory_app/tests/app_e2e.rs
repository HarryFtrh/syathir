use serde_json::json;
use syathir::prelude::*;
use syathir::testing::TestClient;

#[tokio::test]
async fn inventory_and_orders_end_to_end_flow() {
    let db = Db::connect("sqlite::memory:").await.unwrap();
    let router = inventory_app::build_router(db).await.unwrap();
    let t1 = TestClient::new(router.clone()).with_header("x-tenant-id", "1");
    let t2 = TestClient::new(router).with_header("x-tenant-id", "2");

    // 1. Tenant 1 creates SKU-100 with 150 units on hand.
    let res = t1
        .post_json(
            "/api/v1/inventory/items",
            &json!({
                "sku": "SKU-100",
                "name": "Industrial Valve",
                "initial_stock": 150
            }),
        )
        .await;
    res.assert_created();
    assert_eq!(res.json()["data"]["on_hand"], 150);

    // 2. Tenant 2 must NOT see Tenant 1's SKU.
    let t2_list = t2.get("/api/v1/inventory/items").await;
    t2_list.assert_ok();
    assert_eq!(t2_list.json()["data"].as_array().unwrap().len(), 0);

    // 3. Tenant 1 places an order (orders -> inventory::api::reserve_stock).
    let order_res = t1
        .post_json("/api/v1/orders", &json!({ "sku": "SKU-100", "qty": 20 }))
        .await;
    order_res.assert_created();
    let order_body = order_res.json();
    assert_eq!(order_body["data"]["remaining_on_hand"], 130);
    assert_eq!(order_body["data"]["order"]["status"], "confirmed");
    assert!(!order_body["data"]["stock_event_id"]
        .as_str()
        .unwrap()
        .is_empty());

    // 4. Large manual write-down (-100) with only 1 approver is rejected.
    let unapproved = t1
        .post_json(
            "/api/v1/inventory/adjustments",
            &json!({
                "sku": "SKU-100",
                "delta": -100,
                "reason": "damaged_pallet",
                "approvers": ["mgr-1"]
            }),
        )
        .await;
    unapproved.assert_forbidden();

    // 5. Same write-down with 2 distinct warehouse_mgr approvers succeeds.
    let approved = t1
        .post_json(
            "/api/v1/inventory/adjustments",
            &json!({
                "sku": "SKU-100",
                "delta": -100,
                "reason": "damaged_pallet",
                "approvers": ["mgr-1", "mgr-2"]
            }),
        )
        .await;
    approved.assert_ok();
    let adj_body = approved.json();
    assert_eq!(adj_body["data"]["new_on_hand"], 30);
    assert_eq!(adj_body["data"]["approval_status"], "approved");

    // 6. Ordering more than remaining 30 units returns 409 Conflict.
    let oversell = t1
        .post_json("/api/v1/orders", &json!({ "sku": "SKU-100", "qty": 50 }))
        .await;
    oversell.assert_status(StatusCode::CONFLICT);

    // 7. Tenant 1 order list contains exactly 1 confirmed order.
    let orders = t1.get("/api/v1/orders").await;
    orders.assert_ok();
    assert_eq!(orders.json()["data"].as_array().unwrap().len(), 1);
}
