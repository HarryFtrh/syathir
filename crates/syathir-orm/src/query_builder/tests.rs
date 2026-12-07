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
                    ("sku", "LKB-48".into_param()),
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
                    ("sku", "PEF-05".into_param()),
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
                    ("sku", "BBL-12".into_param()),
                    ("price", 150000_i64.into_param()),
                    ("active", true.into_param()),
                ],
                "id",
            )
            .await
            .unwrap();
        assert_eq!(id3, 3);

        // where_in & where_between
        let in_items: Vec<Prod> = db
            .table("products")
            .where_in("sku", ["LKB-48", "BBL-12"])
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

        // empty where_in returns 0 rows safely
        let empty: Vec<Prod> = db
            .table("products")
            .where_in::<_, &str>("sku", [])
            .get()
            .await
            .unwrap();
        assert!(empty.is_empty());

        // paginate
        let page1: Page<Prod> = db
            .table("products")
            .order_asc("id")
            .paginate(1, 2)
            .await
            .unwrap();
        assert_eq!(page1.total, 3);
        assert_eq!(page1.items.len(), 2);
        assert_eq!(page1.last_page, 2);

        // or_where_eq
        let or_rows: Vec<Prod> = db
            .table("products")
            .where_eq("sku", "LKB-48")
            .or_where_eq("sku", "PEF-05")
            .get()
            .await
            .unwrap();
        assert_eq!(or_rows.len(), 2);

        // soft_delete
        let sd = db
            .table("products")
            .where_eq("sku", "PEF-05")
            .soft_delete("deleted_at")
            .await
            .unwrap();
        assert_eq!(sd, 1);
        assert_eq!(
            db.table("products").where_null("deleted_at").count().await.unwrap(),
            2
        );

        // update & find_or_fail
        let updated = db
            .table("products")
            .where_eq("sku", "LKB-48")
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
            .insert_returning_id(&[("name", "Packaging".into_param())], "id")
            .await
            .unwrap();
        db.table("items")
            .insert(&[
                ("sku", "LKB-48".into_param()),
                ("category_id", cat_id.into_param()),
            ])
            .await
            .unwrap();

        let joined: Vec<ProdWithCat> = db
            .table("items AS i")
            .select(&["i.sku", "c.name AS cat_name"])
            .join("categories AS c", "i.category_id", "c.id")
            .where_eq("c.name", "Packaging")
            .get()
            .await
            .unwrap();
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].sku, "LKB-48");
        assert_eq!(joined[0].cat_name, "Packaging");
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
