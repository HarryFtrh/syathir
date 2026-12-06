//! End-to-end integration test for Syathir Native ORM (`#[derive(Record)]` + `ModelQuery` + `Page`).
//!
//! Notice: ZERO `sea_orm` imports anywhere in this file!

use syathir::prelude::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("products")]
struct Product {
    #[pk]
    id: i64,
    sku: String,
    name: String,
    price: i64,
    notes: Option<String>,
    active: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
struct Category {
    id: i64,
    #[col("title")]
    name: String,
}

#[tokio::test]
async fn native_record_crud_query_and_pagination_without_sea_orm() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE products (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            sku TEXT NOT NULL,
            name TEXT NOT NULL,
            price INTEGER NOT NULL,
            notes TEXT,
            active BOOLEAN NOT NULL
        )",
        (),
    )
    .await
    .unwrap();

    db.exec(
        "CREATE TABLE categories (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL
        )",
        (),
    )
    .await
    .unwrap();

    // Auto-pluralized table name + #[col("title")]
    assert_eq!(Category::TABLE, "categories");
    let cat = Category {
        id: 0,
        name: "Packaging".into(),
    };
    let cat_id = cat.insert(&db).await.unwrap();
    let loaded_cat = Category::find_or_fail(&db, cat_id).await.unwrap();
    assert_eq!(loaded_cat.name, "Packaging");

    // Insert multiple products
    let p1 = Product {
        id: 0,
        sku: "LKB-48".into(),
        name: "Lakban Bening 48mm".into(),
        price: 7000,
        notes: Some("Best seller".into()),
        active: true,
    };
    let id1 = p1.insert(&db).await.unwrap();
    assert_eq!(id1, 1);

    let p2 = Product {
        id: 0,
        sku: "PEF-05".into(),
        name: "PE Foam 5mm".into(),
        price: 690000,
        notes: None,
        active: false,
    };
    let id2 = p2.insert(&db).await.unwrap();
    assert_eq!(id2, 2);

    let p3 = Product {
        id: 0,
        sku: "BBL-12".into(),
        name: "Bubble Wrap 125cm".into(),
        price: 150000,
        notes: Some("Roll 50m".into()),
        active: true,
    };
    let id3 = p3.insert(&db).await.unwrap();
    assert_eq!(id3, 3);

    // Count & find
    assert_eq!(Product::count(&db).await.unwrap(), 3);
    let mut found = Product::find_or_fail(&db, id1).await.unwrap();
    assert_eq!(found.sku, "LKB-48");
    assert_eq!(found.notes.as_deref(), Some("Best seller"));

    // Option<String> None decoding
    let found_none = Product::find_or_fail(&db, id2).await.unwrap();
    assert_eq!(found_none.notes, None);

    // Update
    found.price = 7500;
    found.notes = None;
    let updated = found.update(&db).await.unwrap();
    assert_eq!(updated, 1);

    let reloaded = Product::find_or_fail(&db, id1).await.unwrap();
    assert_eq!(reloaded.price, 7500);
    assert_eq!(reloaded.notes, None);

    // Typed ModelQuery with filter, order, and pagination
    let active_page: Page<Product> = Product::query(&db)
        .where_eq("active", true)
        .order_asc("price")
        .paginate(1, 1)
        .await
        .unwrap();
    assert_eq!(active_page.total, 2);
    assert_eq!(active_page.last_page, 2);
    assert_eq!(active_page.items.len(), 1);
    assert_eq!(active_page.items[0].sku, "LKB-48");

    // where_in + where_like
    let matched = Product::query(&db)
        .where_in("sku", ["LKB-48", "BBL-12"])
        .where_like("name", "%Bubble%")
        .get()
        .await
        .unwrap();
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, id3);

    // Delete instance & delete_by_id
    assert_eq!(reloaded.delete(&db).await.unwrap(), 1);
    assert_eq!(Product::delete_by_id(&db, id2).await.unwrap(), 1);
    assert_eq!(Product::all(&db).await.unwrap().len(), 1);
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("orders")]
struct Order {
    #[pk]
    id: i64,
    code: String,
    customer_id: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("order_items")]
struct OrderItem {
    #[pk]
    id: i64,
    order_id: i64,
    sku: String,
    qty: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("customers")]
struct Customer {
    #[pk]
    id: i64,
    name: String,
}

#[tokio::test]
async fn record_transactions_relations_and_batch_preload_without_sea_orm() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE customers (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();
    db.exec(
        "CREATE TABLE orders (id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT NOT NULL, customer_id INTEGER NOT NULL)",
        (),
    )
    .await
    .unwrap();
    db.exec(
        "CREATE TABLE order_items (id INTEGER PRIMARY KEY AUTOINCREMENT, order_id INTEGER NOT NULL, sku TEXT NOT NULL, qty INTEGER NOT NULL)",
        (),
    )
    .await
    .unwrap();

    // 1. Atomic transaction commit using Record + tx.table()
    let tx = db.begin().await.unwrap();
    let cust_id = Customer {
        id: 0,
        name: "PT Lakban Jaya".into(),
    }
    .insert(&tx)
    .await
    .unwrap();

    let order1_id = Order {
        id: 0,
        code: "SO-001".into(),
        customer_id: cust_id,
    }
    .insert(&tx)
    .await
    .unwrap();

    let order2_id = Order {
        id: 0,
        code: "SO-002".into(),
        customer_id: cust_id,
    }
    .insert(&tx)
    .await
    .unwrap();

    OrderItem {
        id: 0,
        order_id: order1_id,
        sku: "LKB-48".into(),
        qty: 10,
    }
    .insert(&tx)
    .await
    .unwrap();

    OrderItem {
        id: 0,
        order_id: order1_id,
        sku: "PEF-05".into(),
        qty: 2,
    }
    .insert(&tx)
    .await
    .unwrap();

    tx.table("order_items")
        .insert(&[
            ("order_id", order2_id.into_param()),
            ("sku", "BBL-12".into_param()),
            ("qty", 5_i64.into_param()),
        ])
        .await
        .unwrap();

    // Query inside active transaction before commit
    assert_eq!(Order::count(&tx).await.unwrap(), 2);
    tx.commit().await.unwrap();

    // 2. Rolled-back transaction leaves DB untouched
    {
        let bad_tx = db.begin().await.unwrap();
        Customer {
            id: 0,
            name: "Ghost Customer".into(),
        }
        .insert(&bad_tx)
        .await
        .unwrap();
        assert_eq!(Customer::count(&bad_tx).await.unwrap(), 2);
        bad_tx.rollback().await.unwrap();
    }
    assert_eq!(Customer::count(&db).await.unwrap(), 1);

    // 3. Instance relations: has_many, has_one, belongs_to
    let order1 = Order::find_or_fail(&db, order1_id).await.unwrap();
    let items: Vec<OrderItem> = order1.has_many(&db, "order_id").await.unwrap();
    assert_eq!(items.len(), 2);

    let first_item: Option<OrderItem> = order1.has_one(&db, "order_id").await.unwrap();
    assert!(first_item.is_some());

    let parent_cust: Option<Customer> = order1
        .belongs_to(&db, order1.customer_id)
        .await
        .unwrap();
    assert_eq!(parent_cust.unwrap().name, "PT Lakban Jaya");

    // 4. N+1-free batch preloaders (single IN (...) query)
    let orders = Order::all(&db).await.unwrap();
    let items_by_order = preload_has_many::<OrderItem, _, _, _>(
        &db,
        orders.iter().map(|o| o.id),
        "order_id",
        |it| it.order_id,
    )
    .await
    .unwrap();
    assert_eq!(items_by_order.get(&order1_id).unwrap().len(), 2);
    assert_eq!(items_by_order.get(&order2_id).unwrap().len(), 1);

    let cust_by_id = preload_belongs_to::<Customer, _, _, _>(
        &db,
        orders.iter().map(|o| o.customer_id),
        |c| c.id,
    )
    .await
    .unwrap();
    assert_eq!(cust_by_id.len(), 1);
    assert_eq!(cust_by_id.get(&cust_id).unwrap().name, "PT Lakban Jaya");
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("inventory_items")]
struct InventoryItem {
    #[pk]
    id: i64,
    tenant_id: i64,
    sku: String,
    name: String,
    price: i64,
    stock: i64,
    received_on: chrono::NaiveDate,
    updated_at: chrono::DateTime<chrono::Utc>,
    checksum: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("app_users")]
struct AppUser {
    #[pk]
    id: i64,
    email: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("app_roles")]
struct AppRole {
    #[pk]
    id: i64,
    code: String,
}

#[tokio::test]
async fn complete_orm_v2_1_grouped_where_bulk_upsert_aggregates_locks_chrono_and_m2m() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE inventory_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            tenant_id INTEGER NOT NULL,
            sku TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            price INTEGER NOT NULL,
            stock INTEGER NOT NULL,
            received_on TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            checksum BLOB NOT NULL
        )",
        (),
    )
    .await
    .unwrap();

    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
    let now = chrono::Utc::now();

    // 1. Bulk insert_many + chrono NaiveDate / DateTime<Utc> + Vec<u8>
    let batch = vec![
        InventoryItem {
            id: 0,
            tenant_id: 1,
            sku: "LKB-48".into(),
            name: "Lakban Bening".into(),
            price: 7000,
            stock: 20,
            received_on: today,
            updated_at: now,
            checksum: vec![1, 2, 3, 4],
        },
        InventoryItem {
            id: 0,
            tenant_id: 1,
            sku: "BBL-12".into(),
            name: "Bubble Wrap".into(),
            price: 150000,
            stock: 10,
            received_on: today,
            updated_at: now,
            checksum: vec![5, 6, 7, 8],
        },
        InventoryItem {
            id: 0,
            tenant_id: 2,
            sku: "LKB-99".into(),
            name: "Lakban Tenant Lain".into(),
            price: 9000,
            stock: 50,
            received_on: today,
            updated_at: now,
            checksum: vec![9, 10],
        },
    ];
    let inserted = InventoryItem::insert_many(&db, &batch).await.unwrap();
    assert_eq!(inserted, 3);

    // 2. Grouped WHERE prevents cross-tenant leak!
    let t1_search = InventoryItem::query(&db)
        .where_eq("tenant_id", 1_i64)
        .where_group(|g| g.where_like("sku", "%LKB%").or_where_like("name", "%Bubble%"))
        .order_asc("price")
        .get()
        .await
        .unwrap();
    assert_eq!(t1_search.len(), 2);
    assert!(t1_search.iter().all(|it| it.tenant_id == 1));
    assert_eq!(t1_search[0].received_on, today);
    assert_eq!(t1_search[0].checksum, vec![1, 2, 3, 4]);

    // 3. Atomic increment & decrement + for_update inside transaction
    let tx = db.begin().await.unwrap();
    let locked = InventoryItem::query(&tx)
        .where_eq("sku", "LKB-48")
        .for_update()
        .first_or_fail()
        .await
        .unwrap();
    assert_eq!(locked.stock, 20);
    InventoryItem::query(&tx)
        .where_eq("id", locked.id)
        .increment("stock", 15)
        .await
        .unwrap();
    InventoryItem::query(&tx)
        .where_eq("id", locked.id)
        .decrement("stock", 5)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let after_stock = InventoryItem::find_or_fail(&db, locked.id).await.unwrap();
    assert_eq!(after_stock.stock, 30);

    // 4. Upsert (ON CONFLICT DO UPDATE)
    db.table("inventory_items")
        .upsert(
            &[
                ("tenant_id", 1_i64.into_param()),
                ("sku", "LKB-48".into_param()),
                ("name", "Lakban Bening Premium".into_param()),
                ("price", 8000_i64.into_param()),
                ("stock", 40_i64.into_param()),
                ("received_on", today.into_param()),
                ("updated_at", now.into_param()),
                ("checksum", vec![1_u8, 2].into_param()),
            ],
            &["sku"],
            &["name", "price", "stock"],
        )
        .await
        .unwrap();
    let upserted = InventoryItem::query(&db)
        .where_eq("sku", "LKB-48")
        .first_or_fail()
        .await
        .unwrap();
    assert_eq!(upserted.price, 8000);
    assert_eq!(upserted.stock, 40);

    // 5. Aggregates (sum, avg, min, max) & group_by + having
    let t1_stock_sum = InventoryItem::query(&db)
        .where_eq("tenant_id", 1_i64)
        .sum("stock")
        .await
        .unwrap();
    assert_eq!(t1_stock_sum, 50.0);
    let min_price: Option<i64> = InventoryItem::query(&db).min("price").await.unwrap();
    let max_price: Option<i64> = InventoryItem::query(&db).max("price").await.unwrap();
    assert_eq!(min_price, Some(8000));
    assert_eq!(max_price, Some(150000));
    let avg_t1 = InventoryItem::query(&db)
        .where_eq("tenant_id", 1_i64)
        .avg("price")
        .await
        .unwrap();
    assert_eq!(avg_t1, Some(79000.0));

    let big_tenants = db
        .table("inventory_items")
        .select(&["tenant_id"])
        .group_by(&["tenant_id"])
        .having("SUM", "stock", ">=", 50_i64)
        .rows()
        .await
        .unwrap();
    assert_eq!(big_tenants.len(), 2);

    // 6. Many-to-Many (belongs_to_many via pivot table)
    db.exec(
        "CREATE TABLE app_users (id INTEGER PRIMARY KEY AUTOINCREMENT, email TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();
    db.exec(
        "CREATE TABLE app_roles (id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();
    db.exec(
        "CREATE TABLE user_roles (user_id INTEGER NOT NULL, role_id INTEGER NOT NULL)",
        (),
    )
    .await
    .unwrap();

    let uid = AppUser {
        id: 0,
        email: "boss@lakban.id".into(),
    }
    .insert(&db)
    .await
    .unwrap();
    let r1 = AppRole {
        id: 0,
        code: "DIRECTOR".into(),
    }
    .insert(&db)
    .await
    .unwrap();
    let r2 = AppRole {
        id: 0,
        code: "FINANCE".into(),
    }
    .insert(&db)
    .await
    .unwrap();
    db.table("user_roles")
        .insert_many(
            &["user_id", "role_id"],
            &[
                vec![uid.into_param(), r1.into_param()],
                vec![uid.into_param(), r2.into_param()],
            ],
        )
        .await
        .unwrap();

    let user = AppUser::find_or_fail(&db, uid).await.unwrap();
    let roles: Vec<AppRole> = user
        .belongs_to_many(&db, "user_roles", "user_id", "role_id")
        .await
        .unwrap();
    assert_eq!(roles.len(), 2);
}
