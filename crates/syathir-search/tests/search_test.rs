use serde::{Deserialize, Serialize};
use serde_json::json;
use syathir_search::{
    DeleteDocumentsJob, FlushIndexJob, IndexDocumentsJob, Search, SearchEngine, SearchQuery,
    SearchResult, Searchable,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Product {
    id: i64,
    name: String,
    sku: String,
    price: f64,
    category_id: i64,
    tenant_id: String,
}

impl Searchable for Product {
    fn index_name() -> &'static str {
        "products"
    }

    fn document_id(&self) -> String {
        self.id.to_string()
    }

    fn to_searchable_value(&self) -> serde_json::Value {
        json!({
            "name": self.name,
            "sku": self.sku,
            "price": self.price,
            "category_id": self.category_id,
            "tenant_id": self.tenant_id,
        })
    }
}

#[tokio::test]
async fn test_search_memory_engine_crud_and_search() {
    let search = Search::memory();

    let p1 = Product {
        id: 1,
        name: "Mechanical Keyboard Pro".into(),
        sku: "HW-001".into(),
        price: 15000.0,
        category_id: 10,
        tenant_id: "tenant-alpha".into(),
    };
    let p2 = Product {
        id: 2,
        name: "Wireless Mouse Ultra".into(),
        sku: "HW-002".into(),
        price: 25000.0,
        category_id: 10,
        tenant_id: "tenant-alpha".into(),
    };
    let p3 = Product {
        id: 3,
        name: "Mechanical Keyboard Compact".into(),
        sku: "HW-003".into(),
        price: 20000.0,
        category_id: 12,
        tenant_id: "tenant-beta".into(),
    };

    // Index documents with explicit tenant scopes attached
    let docs = vec![
        syathir_search::SearchDocument::from_searchable(&p1).with_scope("tenant", "tenant-alpha"),
        syathir_search::SearchDocument::from_searchable(&p2).with_scope("tenant", "tenant-alpha"),
        syathir_search::SearchDocument::from_searchable(&p3).with_scope("tenant", "tenant-beta"),
    ];

    search.index_documents("products", &docs).await.unwrap();

    // 1. Search without tenant scope: finds both Mechanical Keyboards (id 1 and 3)
    let q_all = SearchQuery::for_entity::<Product>("Mechanical Keyboard");
    let res_all = search.search(&q_all).await.unwrap();
    assert_eq!(res_all.total, 2);
    assert_eq!(res_all.ids, vec!["1", "3"]);

    // 1b. Multi-word tokenized search ("Mechanical Pro") matches "Mechanical Keyboard Pro" (id 1)
    let q_tokenized = SearchQuery::for_entity::<Product>("Mechanical Pro");
    let res_tokenized = search.search(&q_tokenized).await.unwrap();
    assert_eq!(res_tokenized.total, 1);
    assert_eq!(res_tokenized.ids, vec!["1"]);

    // 2. Strict multi-tenant scoped search: only tenant-alpha
    let q_tenant_a =
        SearchQuery::for_entity::<Product>("Mechanical Keyboard").with_scope("tenant", "tenant-alpha");
    let res_tenant_a = search.search(&q_tenant_a).await.unwrap();
    assert_eq!(res_tenant_a.total, 1);
    assert_eq!(res_tenant_a.ids, vec!["1"]);

    // Map to typed SearchResult
    let typed_res: SearchResult<Product> = SearchResult::map_from_raw(res_tenant_a, |doc| {
        let name = doc.fields.get("name")?.as_str()?.to_string();
        let sku = doc.fields.get("sku")?.as_str()?.to_string();
        let price = doc.fields.get("price")?.as_f64()?;
        let cat = doc.fields.get("category_id")?.as_i64()?;
        Some(Product {
            id: doc.id.parse().ok()?,
            name,
            sku,
            price,
            category_id: cat,
            tenant_id: "tenant-alpha".into(),
        })
    });
    assert_eq!(typed_res.hits.len(), 1);
    assert_eq!(typed_res.hits[0].document.name, "Mechanical Keyboard Pro");

    // 3. Filter check (category_id = 12)
    let q_filter = SearchQuery::for_entity::<Product>("").filter("category_id", 12);
    let res_filter = search.search(&q_filter).await.unwrap();
    assert_eq!(res_filter.total, 1);
    assert_eq!(res_filter.ids, vec!["3"]);

    // 4. Sorting and pagination
    let q_sort = SearchQuery::for_entity::<Product>("")
        .with_scope("tenant", "tenant-alpha")
        .sort_asc("price")
        .paginate(1, 1);
    let res_sort = search.search(&q_sort).await.unwrap();
    assert_eq!(res_sort.total, 2);
    assert_eq!(res_sort.documents.len(), 1);
    assert_eq!(res_sort.ids, vec!["1"]); // 15000 is cheaper than 25000

    // Page 2
    let q_sort_p2 = SearchQuery::for_entity::<Product>("")
        .with_scope("tenant", "tenant-alpha")
        .sort_asc("price")
        .paginate(2, 1);
    let res_sort_p2 = search.search(&q_sort_p2).await.unwrap();
    assert_eq!(res_sort_p2.documents.len(), 1);
    assert_eq!(res_sort_p2.ids, vec!["2"]);

    // 5. Delete document
    search.delete::<Product>(&["1".to_string()]).await.unwrap();
    let res_after_del = search.search(&q_tenant_a).await.unwrap();
    assert_eq!(res_after_del.total, 0);

    // 6. Flush index
    search.flush::<Product>().await.unwrap();
    let res_after_flush = search.search(&q_all).await.unwrap();
    assert_eq!(res_after_flush.total, 0);
}

#[tokio::test]
async fn test_search_background_jobs_serialization() {
    let p = Product {
        id: 101,
        name: "Ibuprofen 400mg".into(),
        sku: "MED-101".into(),
        price: 18000.0,
        category_id: 10,
        tenant_id: "tenant-alpha".into(),
    };
    let doc =
        syathir_search::SearchDocument::from_searchable(&p).with_scope("tenant", "tenant-alpha");

    let job = IndexDocumentsJob::new("products", vec![doc]);
    let json_bytes = serde_json::to_string(&job).unwrap();
    assert!(json_bytes.contains("Ibuprofen 400mg"));

    let deserialized: IndexDocumentsJob = serde_json::from_str(&json_bytes).unwrap();
    assert_eq!(deserialized.index, "products");
    assert_eq!(deserialized.documents.len(), 1);

    let search = Search::memory();
    deserialized.handle(&search).await.unwrap();

    let res = search
        .search(&SearchQuery::new("products", "Ibuprofen"))
        .await
        .unwrap();
    assert_eq!(res.total, 1);

    // Delete job
    let del_job = DeleteDocumentsJob::new("products", vec!["101".to_string()]);
    del_job.handle(&search).await.unwrap();
    let res2 = search
        .search(&SearchQuery::new("products", "Ibuprofen"))
        .await
        .unwrap();
    assert_eq!(res2.total, 0);

    // Flush job
    let flush_job = FlushIndexJob::new("products");
    flush_job.handle(&search).await.unwrap();
}

#[cfg(feature = "database")]
#[tokio::test]
async fn test_search_database_engine_sqlite() {
    use sea_orm::{ConnectOptions, Database};

    let mut opts = ConnectOptions::new("sqlite::memory:");
    opts.max_connections(1).min_connections(1).sqlx_logging(false);
    let db = Database::connect(opts).await.unwrap();
    let engine = syathir_search::DatabaseEngine::new(db);
    engine.ensure_table().await.unwrap();

    let doc = syathir_search::SearchDocument::new(
        "10",
        json!({
            "name": "Vitamin C 1000mg",
            "description": "Suplemen daya tahan tubuh",
        })
        .as_object()
        .unwrap()
        .clone(),
    )
    .with_scope("tenant", "tenant-alpha");

    engine.index_documents("supplements", &[doc]).await.unwrap();

    // 1. Scoped search finds the item
    let q = SearchQuery::new("supplements", "Vitamin").with_scope("tenant", "tenant-alpha");
    let res = engine.search(&q).await.unwrap();
    assert_eq!(res.total, 1);
    assert_eq!(res.ids, vec!["10"]);

    // 2. Different tenant does NOT see it (fail-closed)
    let q_other = SearchQuery::new("supplements", "Vitamin").with_scope("tenant", "tenant-beta");
    let res_other = engine.search(&q_other).await.unwrap();
    assert_eq!(res_other.total, 0);

    // 3. Delete & Flush
    engine
        .delete_documents("supplements", &["10".to_string()])
        .await
        .unwrap();
    let res_after_del = engine.search(&q).await.unwrap();
    assert_eq!(res_after_del.total, 0);
}

#[tokio::test]
async fn test_search_query_offset_underflow_overflow_safety() {
    // 1. page = 0 must not panic from underflow
    let q_zero = SearchQuery {
        index: "items".into(),
        term: "test".into(),
        scopes: std::collections::HashMap::new(),
        filters: std::collections::HashMap::new(),
        sort_field: None,
        sort_ascending: true,
        page: 0,
        per_page: 20,
    };
    assert_eq!(q_zero.offset(), 0);

    // 2. page = u64::MAX must not panic from arithmetic overflow
    let q_max = SearchQuery {
        index: "items".into(),
        term: "test".into(),
        scopes: std::collections::HashMap::new(),
        filters: std::collections::HashMap::new(),
        sort_field: None,
        sort_ascending: true,
        page: u64::MAX,
        per_page: 20,
    };
    assert_eq!(q_max.offset(), u64::MAX);

    // 3. Normal pagination
    let q_normal = SearchQuery::new("items", "test").paginate(3, 15);
    assert_eq!(q_normal.offset(), 30);
}
