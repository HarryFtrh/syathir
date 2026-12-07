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

    // N+1-free batch preload_many_to_many
    let preloaded = preload_many_to_many::<AppRole, i64, _>(&db, [uid], "user_roles", "user_id", "role_id")
        .await
        .unwrap();
    assert_eq!(preloaded.get(&uid).map(Vec::len), Some(2));
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("uuid_customers")]
#[soft_delete]
#[timestamps]
struct UuidCustomer {
    #[pk(manual)]
    id: String,
    name: String,
    tier: String,
    created_at: String,
    updated_at: String,
    deleted_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("uuid_invoices")]
struct UuidInvoice {
    #[pk(manual)]
    id: String,
    customer_id: String,
    total_amount: i64,
    paid_amount: i64,
    status: String,
}

#[derive(Debug, Clone, PartialEq, FromRow)]
struct CustomerInvoiceSummary {
    id: String,
    name: String,
    orders_count: i64,
}

#[derive(Debug, Clone, PartialEq, FromRow)]
struct TierRevenueDto {
    tier: String,
    total_revenue: i64,
    #[col("inv_count")]
    invoice_count: i64,
}

#[tokio::test]
async fn complete_orm_v2_4_all_tiers_crud_from_row_soft_delete_timestamps_chunk_and_relations() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE uuid_customers (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            tier TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            deleted_at TEXT NULL
        )",
        (),
    )
    .await
    .unwrap();
    db.exec(
        "CREATE TABLE uuid_invoices (
            id TEXT PRIMARY KEY,
            customer_id TEXT NOT NULL,
            total_amount INTEGER NOT NULL,
            paid_amount INTEGER NOT NULL,
            status TEXT NOT NULL
        )",
        (),
    )
    .await
    .unwrap();

    // 1. Type-safe COL_* constants + UUID Record::create with auto #[timestamps]
    assert_eq!(UuidCustomer::COL_ID, "id");
    assert_eq!(UuidCustomer::COL_NAME, "name");
    assert_eq!(UuidCustomer::COL_DELETED_AT, "deleted_at");

    let c1 = UuidCustomer::create(
        &db,
        &[
            (UuidCustomer::COL_ID, "cust-001".into_param()),
            (UuidCustomer::COL_NAME, "PT Lakban Jaya".into_param()),
            (UuidCustomer::COL_TIER, "VIP".into_param()),
        ],
    )
    .await
    .unwrap();
    assert_eq!(c1.id, "cust-001");
    assert!(!c1.created_at.is_empty());
    assert!(!c1.updated_at.is_empty());
    assert!(c1.deleted_at.is_none());

    // 2. insert_returning + save (upsert returning) on UUID PK
    let mut c2 = UuidCustomer {
        id: "cust-002".into(),
        name: "CV Kardus Makmur".into(),
        tier: "STANDARD".into(),
        created_at: String::new(),
        updated_at: String::new(),
        deleted_at: None,
    };
    let c2_saved = c2.insert_returning(&db).await.unwrap();
    assert_eq!(c2_saved.id, "cust-002");

    c2.name = "CV Kardus Makmur Tbk".into();
    let c2_upserted = c2.save(&db).await.unwrap();
    assert_eq!(c2_upserted.name, "CV Kardus Makmur Tbk");

    // 3. first_or_create & update_or_create
    let c3 = UuidCustomer::first_or_create(
        &db,
        &[(UuidCustomer::COL_ID, "cust-003".into_param())],
        &[
            (UuidCustomer::COL_NAME, "Toko Online C".into_param()),
            (UuidCustomer::COL_TIER, "VIP".into_param()),
        ],
    )
    .await
    .unwrap();
    assert_eq!(c3.name, "Toko Online C");

    let c3_again = UuidCustomer::first_or_create(
        &db,
        &[(UuidCustomer::COL_ID, "cust-003".into_param())],
        &[(UuidCustomer::COL_NAME, "Should Not Overwrite".into_param())],
    )
    .await
    .unwrap();
    assert_eq!(c3_again.name, "Toko Online C");

    let c3_updated = UuidCustomer::update_or_create(
        &db,
        &[(UuidCustomer::COL_ID, "cust-003".into_param())],
        &[(UuidCustomer::COL_NAME, "Toko Online C Updated".into_param())],
    )
    .await
    .unwrap();
    assert_eq!(c3_updated.name, "Toko Online C Updated");

    // 4. ModelQuery::update & update_returning
    let updated_rows = UuidCustomer::query(&db)
        .where_eq(UuidCustomer::COL_ID, "cust-001")
        .update_returning(&[(UuidCustomer::COL_NAME, "PT Lakban Jaya Utama".into_param())])
        .await
        .unwrap();
    assert_eq!(updated_rows.len(), 1);
    assert_eq!(updated_rows[0].name, "PT Lakban Jaya Utama");

    // 5. Auto #[soft_delete]: delete() hides from query(), visible in query_with_trashed/only_trashed, restore() brings back
    c3_updated.delete(&db).await.unwrap();
    assert_eq!(UuidCustomer::count(&db).await.unwrap(), 2);
    assert_eq!(UuidCustomer::query_with_trashed(&db).count().await.unwrap(), 3);
    assert_eq!(UuidCustomer::query_only_trashed(&db).count().await.unwrap(), 1);

    c3_updated.restore(&db).await.unwrap();
    assert_eq!(UuidCustomer::count(&db).await.unwrap(), 3);

    c3_updated.force_delete(&db).await.unwrap();
    assert_eq!(UuidCustomer::query_with_trashed(&db).count().await.unwrap(), 2);

    // 6. Invoices for where_column, where_has, where_doesnt_have, with_count, FromRow JOIN/GROUP BY
    UuidInvoice::create(
        &db,
        &[
            (UuidInvoice::COL_ID, "inv-1".into_param()),
            (UuidInvoice::COL_CUSTOMER_ID, "cust-001".into_param()),
            (UuidInvoice::COL_TOTAL_AMOUNT, 100_000_i64.into_param()),
            (UuidInvoice::COL_PAID_AMOUNT, 40_000_i64.into_param()),
            (UuidInvoice::COL_STATUS, "PARTIAL".into_param()),
        ],
    )
    .await
    .unwrap();
    UuidInvoice::create(
        &db,
        &[
            (UuidInvoice::COL_ID, "inv-2".into_param()),
            (UuidInvoice::COL_CUSTOMER_ID, "cust-001".into_param()),
            (UuidInvoice::COL_TOTAL_AMOUNT, 250_000_i64.into_param()),
            (UuidInvoice::COL_PAID_AMOUNT, 250_000_i64.into_param()),
            (UuidInvoice::COL_STATUS, "PAID".into_param()),
        ],
    )
    .await
    .unwrap();

    // 7. where_column + when + when_some + for_update_skip_locked + where_raw + order_raw
    let filter_status: Option<&str> = Some("PARTIAL");
    let unpaid = UuidInvoice::query(&db)
        .where_column(UuidInvoice::COL_PAID_AMOUNT, "<", UuidInvoice::COL_TOTAL_AMOUNT)
        .when(true, |q| q.where_raw("total_amount >= ?", vec![50_000_i64.into_param()]))
        .when_some(filter_status, |q, st| q.where_eq(UuidInvoice::COL_STATUS, st))
        .order_raw("total_amount DESC")
        .for_update_skip_locked()
        .get()
        .await
        .unwrap();
    assert_eq!(unpaid.len(), 1);
    assert_eq!(unpaid[0].id, "inv-1");

    // 8. pluck & value
    let ids: Vec<String> = UuidInvoice::query(&db)
        .order_asc(UuidInvoice::COL_ID)
        .pluck(UuidInvoice::COL_ID)
        .await
        .unwrap();
    assert_eq!(ids, vec!["inv-1".to_string(), "inv-2".to_string()]);

    let top_status: Option<String> = UuidInvoice::query(&db)
        .order_desc(UuidInvoice::COL_TOTAL_AMOUNT)
        .value(UuidInvoice::COL_STATUS)
        .await
        .unwrap();
    assert_eq!(top_status.as_deref(), Some("PAID"));

    // 9. where_has & where_doesnt_have
    let with_inv = UuidCustomer::query(&db)
        .where_has(UuidInvoice::TABLE, UuidInvoice::COL_CUSTOMER_ID)
        .get()
        .await
        .unwrap();
    assert_eq!(with_inv.len(), 1);
    assert_eq!(with_inv[0].id, "cust-001");

    let without_inv = UuidCustomer::query(&db)
        .where_doesnt_have(UuidInvoice::TABLE, UuidInvoice::COL_CUSTOMER_ID)
        .get()
        .await
        .unwrap();
    assert_eq!(without_inv.len(), 1);
    assert_eq!(without_inv[0].id, "cust-002");

    // 10. with_count + #[derive(FromRow)] get_as
    let summaries: Vec<CustomerInvoiceSummary> = UuidCustomer::query(&db)
        .with_count(UuidInvoice::TABLE, UuidInvoice::COL_CUSTOMER_ID, "orders_count")
        .order_asc(UuidCustomer::COL_ID)
        .get_as()
        .await
        .unwrap();
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0].orders_count, 2);
    assert_eq!(summaries[1].orders_count, 0);

    // 11. JOIN + GROUP BY + select_raw + #[derive(FromRow)] with #[col("alias")]
    let tier_rev: Vec<TierRevenueDto> = db
        .table("uuid_customers")
        .select(&["uuid_customers.tier"])
        .select_raw("SUM(uuid_invoices.total_amount) AS total_revenue")
        .select_raw("COUNT(uuid_invoices.id) AS inv_count")
        .join("uuid_invoices", "uuid_invoices.customer_id", "uuid_customers.id")
        .group_by(&["uuid_customers.tier"])
        .get_as()
        .await
        .unwrap();
    assert_eq!(tier_rev.len(), 1);
    assert_eq!(tier_rev[0].tier, "VIP");
    assert_eq!(tier_rev[0].total_revenue, 350_000);
    assert_eq!(tier_rev[0].invoice_count, 2);

    // 12. Memory-safe chunk() batching (with local variable capture!)
    let mut seen_batches = Vec::new();
    let processed = UuidInvoice::query(&db)
        .order_asc(UuidInvoice::COL_ID)
        .chunk(1, |batch| {
            let ids: Vec<String> = batch.into_iter().map(|i| i.id).collect();
            seen_batches.push(ids);
            async { Ok(true) }
        })
        .await
        .unwrap();
    assert_eq!(processed, 2);
    assert_eq!(seen_batches, vec![vec!["inv-1"], vec!["inv-2"]]);
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Record)]
#[table("versioned_docs")]
struct VersionedDoc {
    #[pk(manual)]
    id: Uuid,
    title: String,
    metadata: serde_json::Value,
    #[version]
    version: i64,
}

#[tokio::test]
async fn complete_orm_v2_5_jsonb_optimistic_locking_native_uuid_cte_and_union() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE versioned_docs (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            metadata TEXT NOT NULL,
            version INTEGER NOT NULL
        )",
        (),
    )
    .await
    .unwrap();

    // 1. Native uuid::Uuid PK + JSON metadata
    let id1 = Uuid::new_v4();
    let id2 = Uuid::new_v4();
    let mut doc1 = VersionedDoc {
        id: id1,
        title: "PO #001".into(),
        metadata: json!({
            "source": "shopee",
            "priority": 1,
            "coupon": "PROMO10",
            "shipping": { "city": "Jakarta" }
        }),
        version: 1,
    };
    let created1 = doc1.insert_returning(&db).await.unwrap();
    assert_eq!(created1.id, id1);
    assert_eq!(created1.version, 1);

    let mut doc2 = VersionedDoc {
        id: id2,
        title: "PO #002".into(),
        metadata: json!({
            "source": "tokopedia",
            "priority": 2,
            "shipping": { "city": "Surabaya" }
        }),
        version: 1,
    };
    doc2.insert_returning(&db).await.unwrap();

    // 2. Optimistic Locking (#[version]): concurrent stale update returns Conflict (HTTP 409)
    let mut user_a = VersionedDoc::find_or_fail(&db, id1).await.unwrap();
    let mut user_b = VersionedDoc::find_or_fail(&db, id1).await.unwrap();

    user_a.title = "PO #001 (Edited by A)".into();
    user_a.update(&db).await.unwrap(); // version 1 -> 2 OK

    let reloaded = VersionedDoc::find_or_fail(&db, id1).await.unwrap();
    assert_eq!(reloaded.version, 2);
    assert_eq!(reloaded.title, "PO #001 (Edited by A)");

    user_b.title = "PO #001 (Stale overwrite by B)".into();
    let conflict = user_b.update(&db).await.unwrap_err();
    assert!(
        matches!(conflict, SyathirError::Conflict(_)),
        "expected Conflict error, got: {conflict:?}"
    );

    // 3. JSON / JSONB query helpers (eq, nested path, contains, has_key)
    let shopee = VersionedDoc::query(&db)
        .where_json_eq(VersionedDoc::COL_METADATA, "source", "shopee")
        .get()
        .await
        .unwrap();
    assert_eq!(shopee.len(), 1);
    assert_eq!(shopee[0].id, id1);

    let jakarta = VersionedDoc::query(&db)
        .where_json_eq(VersionedDoc::COL_METADATA, "shipping.city", "Jakarta")
        .get()
        .await
        .unwrap();
    assert_eq!(jakarta.len(), 1);
    assert_eq!(jakarta[0].id, id1);

    let prio1 = VersionedDoc::query(&db)
        .where_json_contains(VersionedDoc::COL_METADATA, json!({"priority": 1}))
        .get()
        .await
        .unwrap();
    assert_eq!(prio1.len(), 1);
    assert_eq!(prio1[0].id, id1);

    let with_coupon = VersionedDoc::query(&db)
        .where_json_has_key(VersionedDoc::COL_METADATA, "coupon")
        .get()
        .await
        .unwrap();
    assert_eq!(with_coupon.len(), 1);
    assert_eq!(with_coupon[0].id, id1);

    // 4. CTE (WITH ... AS)
    let cte_titles: Vec<String> = db
        .table("high_ver")
        .with_cte(
            "high_ver",
            "SELECT title FROM versioned_docs WHERE version >= ?",
            vec![2_i64.into_param()],
        )
        .pluck("title")
        .await
        .unwrap();
    assert_eq!(cte_titles, vec!["PO #001 (Edited by A)".to_string()]);

    // 5. UNION ALL
    let combined_titles: Vec<String> = db
        .table("versioned_docs")
        .select(&["title"])
        .where_eq("version", 2_i64)
        .union_all(
            "SELECT title FROM versioned_docs WHERE version = ?",
            vec![1_i64.into_param()],
        )
        .rows()
        .await
        .unwrap()
        .into_iter()
        .filter_map(|r| r.str("title"))
        .collect();
    assert_eq!(combined_titles.len(), 2);
}
