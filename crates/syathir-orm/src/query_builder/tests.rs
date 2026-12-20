    use super::*;
    use crate::db::Db;
    use crate::sql::SqlExt;

    #[derive(Debug, crate::FromQueryResult, PartialEq)]
    #[from_query_result(crate_path = "crate")]
    struct Prod {
        id: i64,
        sku: String,
        price: i64,
        active: bool,
    }

    #[derive(Debug, crate::FromQueryResult, PartialEq)]
    #[from_query_result(crate_path = "crate")]
    struct ProdWithCat {
        sku: String,
        cat_name: String,
    }

    #[tokio::test]
    async fn fluent_query_builder_crud_filter_order_and_count() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE products (id INTEGER PRIMARY KEY AUTOINCREMENT, sku TEXT NOT NULL, price INTEGER NOT NULL, active BOOLEAN NOT NULL, deleted_at TEXT)",
            (),
        )
        .await
        .unwrap();

        let id1 = db
            .table("products")
            .insert_returning_id(
                &[
                    ("sku", "SKU-101".into_param()),
                    ("price", 7000_i64.into_param()),
                    ("active", true.into_param()),
                ],
                "id",
            )
            .await
            .unwrap();
        assert_eq!(id1, 1);

        let id2 = db
            .table("products")
            .insert_returning_id(
                &[
                    ("sku", "SKU-102".into_param()),
                    ("price", 690000_i64.into_param()),
                    ("active", false.into_param()),
                ],
                "id",
            )
            .await
            .unwrap();
        assert_eq!(id2, 2);

        let id3 = db
            .table("products")
            .insert_returning_id(
                &[
                    ("sku", "SKU-103".into_param()),
                    ("price", 150000_i64.into_param()),
                    ("active", true.into_param()),
                ],
                "id",
            )
            .await
            .unwrap();
        assert_eq!(id3, 3);

        let in_items: Vec<Prod> = db
            .table("products")
            .where_in("sku", ["SKU-101", "SKU-103"])
            .order_asc("id")
            .get()
            .await
            .unwrap();
        assert_eq!(in_items.len(), 2);

        let mid_price: Vec<Prod> = db
            .table("products")
            .where_between("price", 5000_i64, 200000_i64)
            .get()
            .await
            .unwrap();
        assert_eq!(mid_price.len(), 2);

        let empty: Vec<Prod> = db
            .table("products")
            .where_in::<_, &str>("sku", [])
            .get()
            .await
            .unwrap();
        assert!(empty.is_empty());

        let page1: Page<Prod> = db
            .table("products")
            .order_asc("id")
            .paginate(1, 2)
            .await
            .unwrap();
        assert_eq!(page1.total, 3);
        assert_eq!(page1.items.len(), 2);
        assert_eq!(page1.last_page, 2);

        let or_rows: Vec<Prod> = db
            .table("products")
            .where_eq("sku", "SKU-101")
            .or_where_eq("sku", "SKU-102")
            .get()
            .await
            .unwrap();
        assert_eq!(or_rows.len(), 2);

        let sd = db
            .table("products")
            .where_eq("sku", "SKU-102")
            .soft_delete("deleted_at")
            .await
            .unwrap();
        assert_eq!(sd, 1);
        assert_eq!(
            db.table("products").where_null("deleted_at").count().await.unwrap(),
            2
        );

        let updated = db
            .table("products")
            .where_eq("sku", "SKU-101")
            .update(&[("price", 7500_i64.into_param())])
            .await
            .unwrap();
        assert_eq!(updated, 1);

        let item: Prod = db.table("products").find_or_fail("id", 1_i64).await.unwrap();
        assert_eq!(item.price, 7500);

        let deleted = db
            .table("products")
            .where_eq("active", false)
            .delete()
            .await
            .unwrap();
        assert_eq!(deleted, 1);
        assert_eq!(db.table("products").count().await.unwrap(), 2);
    }

    #[tokio::test]
    async fn fluent_query_builder_joins() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE categories (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        db.exec(
            "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, sku TEXT NOT NULL, category_id INTEGER NOT NULL)",
            (),
        )
        .await
        .unwrap();

        let cat_id = db
            .table("categories")
            .insert_returning_id(&[("name", "Supplies".into_param())], "id")
            .await
            .unwrap();
        db.table("items")
            .insert(&[
                ("sku", "SKU-101".into_param()),
                ("category_id", cat_id.into_param()),
            ])
            .await
            .unwrap();

        let joined: Vec<ProdWithCat> = db
            .table("items AS i")
            .select(&["i.sku", "c.name AS cat_name"])
            .join("categories AS c", "i.category_id", "c.id")
            .where_eq("c.name", "Supplies")
            .get()
            .await
            .unwrap();
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].sku, "SKU-101");
        assert_eq!(joined[0].cat_name, "Supplies");
    }

    #[tokio::test]
    async fn quotes_reserved_sql_keywords_safely() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE \"order\" (id INTEGER PRIMARY KEY AUTOINCREMENT, \"group\" TEXT NOT NULL, \"user\" TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        db.table("order")
            .insert(&[
                ("group", "vip".into_param()),
                ("user", "alice".into_param()),
            ])
            .await
            .unwrap();
        let users: Vec<String> = db
            .table("order")
            .where_eq("group", "vip")
            .order_asc("user")
            .pluck("user")
            .await
            .unwrap();
        assert_eq!(users, vec!["alice".to_string()]);
    }

    #[tokio::test]
    async fn optimistic_locking_and_bulk_write_ops_work() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE stock (id INTEGER PRIMARY KEY AUTOINCREMENT, sku TEXT NOT NULL UNIQUE, qty INTEGER NOT NULL, version INTEGER NOT NULL DEFAULT 1)",
            (),
        )
        .await
        .unwrap();

        // insert_many_returning_rows
        let inserted = db
            .table("stock")
            .insert_many_returning_rows(
                &["sku", "qty", "version"],
                &[
                    vec!["SKU-A".into_param(), 10i64.into_param(), 1i64.into_param()],
                    vec!["SKU-B".into_param(), 20i64.into_param(), 1i64.into_param()],
                ],
            )
            .await
            .unwrap();
        assert_eq!(inserted.len(), 2);

        // upsert_many updates SKU-A and inserts SKU-C
        let upserted = db
            .table("stock")
            .upsert_many(
                &["sku", "qty", "version"],
                &[
                    vec!["SKU-A".into_param(), 15i64.into_param(), 1i64.into_param()],
                    vec!["SKU-C".into_param(), 30i64.into_param(), 1i64.into_param()],
                ],
                &["sku"],
                &["qty"],
            )
            .await
            .unwrap();
        assert_eq!(upserted, 2);

        // update_many updates SKU-A and SKU-B in 1 query
        let updated = db
            .table("stock")
            .update_many(
                "sku",
                &["qty"],
                &[
                    ("SKU-A".into_param(), vec![100i64.into_param()]),
                    ("SKU-B".into_param(), vec![200i64.into_param()]),
                ],
            )
            .await
            .unwrap();
        assert_eq!(updated, 2);
        let qty_a: Option<i64> = db.table("stock").where_eq("sku", "SKU-A").value("qty").await.unwrap();
        assert_eq!(qty_a, Some(100));

        // Optimistic locking: version 1 -> 2 succeeds
        let ok = db
            .table("stock")
            .where_eq("sku", "SKU-A")
            .update_versioned("version", 1, &[("qty", 99i64.into_param())])
            .await
            .unwrap();
        assert_eq!(ok, 1);

        // Stale version 1 now fails with Conflict (409)
        let err = db
            .table("stock")
            .where_eq("sku", "SKU-A")
            .update_versioned("version", 1, &[("qty", 88i64.into_param())])
            .await
            .unwrap_err();
        assert!(matches!(err, syathir_core::SyathirError::Conflict(_)));
    }

    #[tokio::test]
    async fn window_functions_and_lateral_join_dsl_work() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE ledger (id INTEGER PRIMARY KEY AUTOINCREMENT, acct TEXT NOT NULL, amount INTEGER NOT NULL)",
            (),
        )
        .await
        .unwrap();
        db.table("ledger")
            .insert_many(
                &["acct", "amount"],
                &[
                    vec!["cash".into_param(), 100i64.into_param()],
                    vec!["cash".into_param(), 50i64.into_param()],
                    vec!["bank".into_param(), 200i64.into_param()],
                ],
            )
            .await
            .unwrap();

        let rows = db
            .table("ledger")
            .select(&["id", "acct", "amount"])
            .select_row_number(&["acct"], &[("id", "ASC")], "rn")
            .select_running_sum("amount", &["acct"], &[("id", "ASC")], "running_balance")
            .where_eq("acct", "cash")
            .order_asc("id")
            .rows()
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].try_get::<i64>("", "rn").unwrap(), 1);
        assert_eq!(rows[0].try_get::<i64>("", "running_balance").unwrap(), 100);
        assert_eq!(rows[1].try_get::<i64>("", "rn").unwrap(), 2);
        assert_eq!(rows[1].try_get::<i64>("", "running_balance").unwrap(), 150);

        // Verify LATERAL JOIN SQL generation & placeholder numbering
        let qb = db
            .table("ledger")
            .left_join_lateral(
                "SELECT amount AS last_amt FROM ledger WHERE acct = ? LIMIT 1",
                "recent",
                vec!["cash".into_param()],
            )
            .where_eq("acct", "cash");
        let (sql, vals) = qb.build_select(None).unwrap();
        assert!(sql.contains("LEFT JOIN LATERAL (SELECT amount AS last_amt FROM ledger WHERE acct = ? LIMIT 1) AS recent ON TRUE"));
        assert_eq!(vals.len(), 2);
    }
