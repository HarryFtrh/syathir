#[cfg(all(feature = "search", feature = "opensearch"))]
#[tokio::test]
async fn live_opensearch_full_lifecycle_knn_alias_reindex_and_scope_isolation() {
    let Ok(url) = std::env::var("TEST_OPENSEARCH_URL") else {
        return;
    };
    if url.trim().is_empty() {
        return;
    }

    use serde_json::{json, Map};
    use syathir::search::{
        OpenSearchAuth, OpenSearchEngine, SearchDocument, SearchEngine, SearchQuery,
    };

    let auth = match std::env::var("TEST_OPENSEARCH_PASSWORD") {
        Ok(pass) if !pass.trim().is_empty() => OpenSearchAuth::Basic {
            user: std::env::var("TEST_OPENSEARCH_USER").unwrap_or_else(|_| "admin".into()),
            password: pass,
        },
        _ => OpenSearchAuth::None,
    };

    let mut os = OpenSearchEngine::new(url, auth);
    if std::env::var("TEST_OPENSEARCH_TLS_INSECURE")
        .map(|v| matches!(v.as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
    {
        os = os.with_insecure_tls(true);
    }

    os.ping().await.expect("opensearch ping");
    let health = os.cluster_health().await.expect("opensearch cluster_health");
    assert!(health.get("status").is_some());

    let idx = "syathir_ci_os_products";
    let idx_v2 = "syathir_ci_os_products_v2";
    let alias = "syathir_ci_os_products_live";
    let _ = os.delete_index(idx).await;
    let _ = os.delete_index(idx_v2).await;

    os.create_index(
        idx,
        json!({
            "settings": {
                "index": {
                    "number_of_shards": 1,
                    "number_of_replicas": 0,
                    "knn": true
                }
            },
            "mappings": {
                "properties": {
                    "title": { "type": "text" },
                    "sku": { "type": "keyword" },
                    "embedding": {
                        "type": "knn_vector",
                        "dimension": 3
                    }
                }
            }
        }),
    )
    .await
    .expect("opensearch create_index");

    let mapping = os.get_mapping(idx).await.expect("opensearch get_mapping");
    assert!(mapping.get(idx).is_some());

    let mut f1 = Map::new();
    f1.insert("title".into(), json!("Lakban Bening 48mm"));
    f1.insert("sku".into(), json!("LKB-001"));
    f1.insert("embedding".into(), json!([0.9, 0.1, 0.0]));
    let d1 = SearchDocument::new("p-1", f1).with_scope("tenant", "t1");

    let mut f2 = Map::new();
    f2.insert("title".into(), json!("Lakban Bening Tenant Dua"));
    f2.insert("sku".into(), json!("LKB-002"));
    f2.insert("embedding".into(), json!([0.85, 0.15, 0.0]));
    let d2 = SearchDocument::new("p-2", f2).with_scope("tenant", "t2");

    os.index_documents(idx, &[d1, d2])
        .await
        .expect("opensearch index_documents");

    let total = os.count(idx, None).await.expect("opensearch count");
    assert_eq!(total, 2);

    let q_t1 = SearchQuery::new(idx, "Lakban").with_scope("tenant", "t1");
    let res_t1 = os.search(&q_t1).await.expect("opensearch scoped search");
    assert_eq!(res_t1.total, 1);
    assert_eq!(res_t1.ids[0], "p-1");

    let knn_res = os
        .knn_search(
            idx,
            "embedding",
            &[0.9, 0.1, 0.0],
            5,
            Some(json!({ "term": { "_scopes.tenant.keyword": "t1" } })),
        )
        .await
        .expect("opensearch knn_search");
    let knn_hits = knn_res
        .pointer("/hits/hits")
        .and_then(|v| v.as_array())
        .expect("knn hits array");
    assert_eq!(knn_hits.len(), 1);
    assert_eq!(knn_hits[0]["_id"], "p-1");

    os.set_alias(idx, alias).await.expect("opensearch set_alias");
    let alias_count = os.count(alias, None).await.expect("count via alias");
    assert_eq!(alias_count, 2);

    os.create_index(
        idx_v2,
        json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } }),
    )
    .await
    .expect("create idx_v2");
    os.reindex(idx, idx_v2).await.expect("opensearch reindex");
    let v2_count = os.count(idx_v2, None).await.expect("count v2");
    assert_eq!(v2_count, 2);

    os.delete_documents_scoped(idx, &["p-1".to_string()], Some("t2"))
        .await
        .expect("cross-tenant delete ignored");
    assert_eq!(os.count(idx, None).await.expect("count after cross-tenant"), 2);

    os.delete_index(idx).await.expect("cleanup idx");
    os.delete_index(idx_v2).await.expect("cleanup idx_v2");
}
