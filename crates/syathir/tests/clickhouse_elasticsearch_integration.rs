#[cfg(all(feature = "orm", feature = "clickhouse"))]
#[tokio::test]
async fn live_clickhouse_ddl_migrate_insert_and_query() {
    let Ok(url) = std::env::var("TEST_CLICKHOUSE_URL") else {
        return;
    };
    if url.trim().is_empty() {
        return;
    }

    use serde::{Deserialize, Serialize};
    use syathir::orm::{
        ClickHouseClient, ClickHouseConfig, ClickHouseDdl, ClickHouseEngine, ClickHouseMigration,
        ClickHouseMigrator,
    };

    let mut cfg = ClickHouseConfig::new(url, "default");
    if let Ok(pass) = std::env::var("TEST_CLICKHOUSE_PASSWORD") {
        cfg = cfg.with_auth("default", pass);
    }
    let ch = ClickHouseClient::new(cfg);
    ch.ping().await.expect("clickhouse ping");

    let ddl = ClickHouseDdl::table("ci_events_test")
        .column("id", "UInt64")
        .column("tenant", "String")
        .column("amount", "Int64")
        .column("created_at", "DateTime")
        .engine(ClickHouseEngine::MergeTree)
        .order_by(&["tenant", "id"])
        .ttl("created_at + INTERVAL 7 DAY DELETE")
        .build();

    let migrator = ClickHouseMigrator::new().register(ClickHouseMigration::new(
        "0001_ci_events",
        "create ci_events_test",
        ddl,
    ));
    migrator.up(&ch).await.expect("clickhouse migrate up");

    #[derive(Debug, Serialize, Deserialize, PartialEq)]
    struct EventRow {
        id: u64,
        tenant: String,
        amount: i64,
        #[serde(default)]
        created_at: u64,
    }

    let now_ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let inserted = ch
        .insert_rows(
            "ci_events_test",
            &[
                EventRow {
                    id: 1,
                    tenant: "acme".into(),
                    amount: 5000,
                    created_at: now_ts,
                },
                EventRow {
                    id: 2,
                    tenant: "acme".into(),
                    amount: 7500,
                    created_at: now_ts,
                },
            ],
        )
        .await
        .expect("clickhouse insert_rows");
    assert_eq!(inserted, 2);

    let rows: Vec<EventRow> = ch
        .query(
            "SELECT id, tenant, amount FROM ci_events_test WHERE tenant = {t:String} ORDER BY id ASC",
            &[("t", "acme")],
        )
        .await
        .expect("clickhouse query");
    assert!(rows.len() >= 2);
    assert_eq!(rows[0].amount, 5000);

    let count: Option<u64> = ch
        .query_scalar(
            "SELECT count() FROM ci_events_test WHERE tenant = {t:String}",
            &[("t", "acme")],
        )
        .await
        .expect("clickhouse query_scalar");
    assert!(count.unwrap_or(0) >= 2);

    ch.execute("DROP TABLE IF EXISTS ci_events_test", &[])
        .await
        .expect("cleanup clickhouse table");
}

#[cfg(all(feature = "search", feature = "elasticsearch"))]
#[tokio::test]
async fn live_elasticsearch_index_search_and_dsl() {
    let Ok(url) = std::env::var("TEST_ELASTICSEARCH_URL") else {
        return;
    };
    if url.trim().is_empty() {
        return;
    }

    use serde_json::{json, Map};
    use syathir::search::{
        ElasticsearchAuth, ElasticsearchEngine, SearchDocument, SearchEngine, SearchQuery,
    };

    let auth = match std::env::var("TEST_ELASTICSEARCH_PASSWORD") {
        Ok(pass) if !pass.trim().is_empty() => ElasticsearchAuth::Basic {
            user: "elastic".into(),
            password: pass,
        },
        _ => ElasticsearchAuth::None,
    };

    let es = ElasticsearchEngine::new(url, auth);
    es.ping().await.expect("elasticsearch ping");

    let idx = "syathir_ci_products";
    let _ = es.delete_index(idx).await;
    es.create_index(
        idx,
        json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } }),
    )
    .await
    .expect("es create_index");

    let mut fields = Map::new();
    fields.insert("title".into(), json!("Widget Clear 48mm"));
    fields.insert("sku".into(), json!("SKU-101"));
    let doc = SearchDocument::new("prod-1", fields).with_scope("tenant", "t1");
    es.index_documents(idx, &[doc])
        .await
        .expect("es index_documents");

    let q = SearchQuery::new(idx, "Widget").with_scope("tenant", "t1");
    let res = es.search(&q).await.expect("es search");
    assert_eq!(res.total, 1);
    assert_eq!(res.ids, vec!["prod-1".to_string()]);

    let raw = es
        .search_raw(idx, json!({ "query": { "match_all": {} } }))
        .await
        .expect("es search_raw");
    assert_eq!(
        raw.pointer("/hits/total/value").and_then(|v| v.as_u64()),
        Some(1)
    );

    es.delete_index(idx).await.expect("es cleanup");
}
