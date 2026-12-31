#[cfg(feature = "opensearch")]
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
        .is_ok_and(|v| matches!(v.as_str(), "1" | "true" | "yes"))
    {
        os = os.with_insecure_tls(true);
    }

    os.ping().await.expect("opensearch ping");
    let health = os
        .cluster_health()
        .await
        .expect("opensearch cluster_health");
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
    let knn_id = knn_hits[0]["_id"].as_str().unwrap_or_default();
    assert!(
        knn_id == "p-1" || knn_id.ends_with("__r_p-1"),
        "unexpected knn _id: {knn_id}"
    );
    assert_eq!(knn_hits[0]["_source"]["sku"], "LKB-001");

    os.set_alias(idx, alias)
        .await
        .expect("opensearch set_alias");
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

    os.swap_alias(idx, idx_v2, alias)
        .await
        .expect("opensearch atomic swap_alias");
    let swapped_count = os.count(alias, None).await.expect("count after swap_alias");
    assert_eq!(swapped_count, 2);

    let pit_id = os
        .create_pit(idx, "1m")
        .await
        .expect("opensearch create_pit");
    let page1 = os
        .search_after(
            &pit_id,
            "1m",
            json!({ "match_all": {} }),
            json!([{ "sku": "asc" }]),
            None,
            1,
        )
        .await
        .expect("pit search_after page 1");
    let hits1 = page1
        .pointer("/hits/hits")
        .and_then(|v| v.as_array())
        .unwrap();
    assert_eq!(hits1.len(), 1);
    let cursor = hits1[0]["sort"].as_array().cloned().unwrap();
    let page2 = os
        .search_after(
            &pit_id,
            "1m",
            json!({ "match_all": {} }),
            json!([{ "sku": "asc" }]),
            Some(cursor),
            1,
        )
        .await
        .expect("pit search_after page 2");
    let hits2 = page2
        .pointer("/hits/hits")
        .and_then(|v| v.as_array())
        .unwrap();
    assert_eq!(hits2.len(), 1);
    assert_ne!(hits1[0]["_id"], hits2[0]["_id"]);
    os.delete_pit(&pit_id).await.expect("opensearch delete_pit");

    let hybrid = os
        .hybrid_search(
            idx,
            &["title"],
            "Lakban Bening",
            "embedding",
            &[0.9, 0.1, 0.0],
            5,
            Some(json!({ "term": { "_scopes.tenant.keyword": "t1" } })),
            None,
        )
        .await
        .expect("opensearch hybrid_search");
    let hybrid_hits = hybrid
        .pointer("/hits/hits")
        .and_then(|v| v.as_array())
        .unwrap();
    assert_eq!(hybrid_hits.len(), 1);
    let hybrid_id = hybrid_hits[0]["_id"].as_str().unwrap_or_default();
    assert!(
        hybrid_id == "p-1" || hybrid_id.ends_with("__r_p-1"),
        "unexpected hybrid _id: {hybrid_id}"
    );
    assert_eq!(hybrid_hits[0]["_source"]["sku"], "LKB-001");

    let suggestions = os
        .suggest(
            idx,
            "title",
            "Lakban Ben",
            5,
            Some(json!({ "term": { "_scopes.tenant.keyword": "t1" } })),
        )
        .await
        .expect("opensearch suggest");
    assert_eq!(suggestions, vec!["Lakban Bening 48mm".to_string()]);

    os.delete_documents_scoped(idx, &["p-1".to_string()], Some("t2"))
        .await
        .expect("cross-tenant delete ignored");
    assert_eq!(
        os.count(idx, None).await.expect("count after cross-tenant"),
        2
    );

    os.delete_index(idx).await.expect("cleanup idx");
    os.delete_index(idx_v2).await.expect("cleanup idx_v2");
}
