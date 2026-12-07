//! End-to-end integration tests for Syathir v2.3.0 DX:
//! - `#[syathir::controller("/prefix")]`
//! - `RouteGroup::auto_crud::<T>("/prefix")` (with hard-capped pagination)
//! - `where_date_range`, `simple_paginate`, and O(1) `cursor_paginate`

use syathir::prelude::*;
use syathir::testing::TestClient;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("tags")]
struct Tag {
    #[pk]
    #[serde(default)]
    id: i64,
    name: String,
    created_day: String,
}

struct CustomTagController;

#[syathir::controller("/custom-tags")]
impl CustomTagController {
    #[get("/")]
    async fn list(db: Db) -> ApiResult<SimplePage<Tag>> {
        let page = Tag::query(&db).simple_paginate(1, 10).await?;
        ok(page)
    }

    #[post("/")]
    async fn create(db: Db, Json(tag): Json<Tag>) -> CreatedResult {
        let id = tag.insert(&db).await?;
        created(json!({ "id": id }))
    }
}

#[tokio::test]
async fn v2_3_controller_auto_crud_and_scalable_pagination() {
    let db = Db::memory().await.unwrap();
    Schema::create("tags", |t| {
        t.id();
        t.string("name").unique();
        t.string("created_day");
    })
    .run(&db)
    .await
    .unwrap();

    // 1. Scalable pagination: where_date_range, simple_paginate, cursor_paginate, and hard cap
    let seed = vec![
        Tag { id: 0, name: "t1".into(), created_day: "2026-12-01".into() },
        Tag { id: 0, name: "t2".into(), created_day: "2026-12-02".into() },
        Tag { id: 0, name: "t3".into(), created_day: "2026-12-03".into() },
        Tag { id: 0, name: "t4".into(), created_day: "2026-12-04".into() },
        Tag { id: 0, name: "t5".into(), created_day: "2026-12-05".into() },
    ];
    Tag::insert_many(&db, &seed).await.unwrap();

    // Time-based filtering
    let ranged = Tag::query(&db)
        .where_date_range("created_day", Some("2026-12-02"), Some("2026-12-04"))
        .get()
        .await
        .unwrap();
    assert_eq!(ranged.len(), 3);

    // Simple pagination (zero COUNT(*))
    let sp = Tag::query(&db).order_asc("id").simple_paginate(1, 2).await.unwrap();
    assert_eq!(sp.items.len(), 2);
    assert!(sp.has_more);

    // O(1) Cursor pagination (zero OFFSET, zero COUNT(*))
    let c1 = Tag::query(&db).cursor_paginate("id", None, 2, |t| t.id).await.unwrap();
    assert_eq!(c1.items.len(), 2);
    assert!(c1.has_more);
    assert_eq!(c1.items[0].name, "t5");
    assert_eq!(c1.items[1].name, "t4");
    assert_eq!(c1.next_cursor, Some(4));

    let c2 = Tag::query(&db)
        .cursor_paginate("id", c1.next_cursor, 2, |t| t.id)
        .await
        .unwrap();
    assert_eq!(c2.items.len(), 2);
    assert!(c2.has_more);
    assert_eq!(c2.items[0].name, "t3");
    assert_eq!(c2.next_cursor, Some(2));

    let c3 = Tag::query(&db)
        .cursor_paginate("id", c2.next_cursor, 2, |t| t.id)
        .await
        .unwrap();
    assert_eq!(c3.items.len(), 1);
    assert!(!c3.has_more);
    assert_eq!(c3.next_cursor, None);

    // Hard cap protects against ?per_page=999999
    let capped = Tag::query(&db).paginate(1, 999_999).await.unwrap();
    assert_eq!(capped.per_page, MAX_PER_PAGE);

    // 2. Mount both #[syathir::controller] and .auto_crud::<Tag>("/tags")
    let routes = RouteGroup::prefix("/api/v1")
        .merge(CustomTagController::routes())
        .auto_crud::<Tag>("/tags");

    let client = TestClient::new(App::new().with_database(db).routes(routes).into_router());

    // Test #[syathir::controller] GET /api/v1/custom-tags
    let resp = client.get("/api/v1/custom-tags").await;
    resp.assert_ok();
    assert_eq!(resp.json()["data"]["items"].as_array().unwrap().len(), 5);

    // Test .auto_crud POST /api/v1/tags -> 201 Created
    let resp = client
        .post_json(
            "/api/v1/tags",
            &json!({ "name": "urgent", "created_day": "2026-12-06" }),
        )
        .await;
    resp.assert_status(StatusCode::CREATED);
    let created_id = resp.json()["data"]["id"].as_i64().unwrap();

    // Test .auto_crud GET /api/v1/tags?per_page=999999 -> capped at 100
    let resp = client.get("/api/v1/tags?page=1&per_page=999999").await;
    resp.assert_ok();
    let list_json = resp.json();
    assert_eq!(list_json["data"]["per_page"], 100);
    assert_eq!(list_json["data"]["total"], 6);

    // Test .auto_crud PUT /api/v1/tags/{id}
    let resp = client
        .put_json(
            &format!("/api/v1/tags/{created_id}"),
            &json!({ "name": "vip", "created_day": "2026-12-06" }),
        )
        .await;
    resp.assert_ok();

    // Test .auto_crud GET /api/v1/tags/{id}
    let resp = client.get(&format!("/api/v1/tags/{created_id}")).await;
    resp.assert_ok();
    assert_eq!(resp.json()["data"]["name"], "vip");

    // Test .auto_crud DELETE /api/v1/tags/{id} + 404 on second GET
    let resp = client.delete(&format!("/api/v1/tags/{created_id}")).await;
    resp.assert_ok();

    let resp = client.get(&format!("/api/v1/tags/{created_id}")).await;
    resp.assert_status(StatusCode::NOT_FOUND);
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("catalog_items")]
struct CatalogItem {
    #[pk]
    #[serde(default)]
    id: i64,
    tenant_id: i64,
    sku: String,
    name: String,
}

#[tokio::test]
async fn v2_3_safe_search_prefix_fulltext_escape_and_searchable_auto_crud() {
    // 1. Verify PostgreSQL GIN fulltext_index DDL generation
    let pg_ddls = Schema::create("catalog_items", |t| {
        t.id();
        t.big_integer("tenant_id");
        t.string("sku").unique();
        t.string("name");
        t.fulltext_index(&["sku", "name"]);
    })
    .to_sql(DatabaseBackend::Postgres)
    .unwrap();
    assert!(pg_ddls
        .iter()
        .any(|s| s.contains("USING gin(to_tsvector('simple', coalesce(sku, '') || ' ' || coalesce(name, '')))")));

    let db = Db::memory().await.unwrap();
    Schema::create("catalog_items", |t| {
        t.id();
        t.big_integer("tenant_id");
        t.string("sku").unique();
        t.string("name");
        t.fulltext_index(&["sku", "name"]);
    })
    .run(&db)
    .await
    .unwrap();

    CatalogItem::insert_many(
        &db,
        &[
            CatalogItem { id: 0, tenant_id: 1, sku: "LKB_48".into(), name: "Lakban Bening 50% Promo".into() },
            CatalogItem { id: 0, tenant_id: 1, sku: "LKB-90".into(), name: "Lakban Coklat 500m".into() },
            CatalogItem { id: 0, tenant_id: 2, sku: "LKB-99".into(), name: "Lakban Bening Tenant Lain".into() },
        ],
    )
    .await
    .unwrap();

    // 2. Wildcard escaping: "50%" must NOT match "500m", and "LKB_48" must NOT match "LKB-90"
    let promo = CatalogItem::query(&db)
        .where_eq("tenant_id", 1_i64)
        .search(&["sku", "name"], Some("50%"))
        .get()
        .await
        .unwrap();
    assert_eq!(promo.len(), 1);
    assert_eq!(promo[0].sku, "LKB_48");

    // 3. Multi-word tenant-safe search
    let multi = CatalogItem::query(&db)
        .where_eq("tenant_id", 1_i64)
        .search(&["sku", "name"], Some("lakban bening"))
        .get()
        .await
        .unwrap();
    assert_eq!(multi.len(), 1);
    assert_eq!(multi[0].tenant_id, 1);

    // 4. B-Tree indexable prefix autocomplete
    let prefix = CatalogItem::query(&db)
        .where_eq("tenant_id", 1_i64)
        .where_starts_with("sku", "LKB_")
        .get()
        .await
        .unwrap();
    assert_eq!(prefix.len(), 1);
    assert_eq!(prefix[0].sku, "LKB_48");

    // 5. where_fulltext (SQLite fallback + tenant isolation)
    let ft = CatalogItem::query(&db)
        .where_eq("tenant_id", 1_i64)
        .where_fulltext(&["sku", "name"], Some("lakban coklat"))
        .get()
        .await
        .unwrap();
    assert_eq!(ft.len(), 1);
    assert_eq!(ft[0].sku, "LKB-90");

    // 6. auto_crud_searchable HTTP endpoint (?q=...)
    let routes = RouteGroup::prefix("/api/v1")
        .auto_crud_searchable::<CatalogItem>("/catalog", &["sku", "name"]);
    let client = TestClient::new(App::new().with_database(db).routes(routes).into_router());

    let resp = client.get("/api/v1/catalog?q=coklat").await;
    resp.assert_ok();
    let j = resp.json();
    assert_eq!(j["data"]["total"], 1);
    assert_eq!(j["data"]["items"][0]["sku"], "LKB-90");
}
