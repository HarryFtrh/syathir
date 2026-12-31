use super::*;

#[cfg(test)]
mod opensearch_tests {
    use super::*;

    #[test]
    fn test_opensearch_engine_name_and_from_config() {
        let cfg = syathir_core::config::SearchConfig {
            driver: "opensearch".into(),
            opensearch_url: "https://localhost:9200".into(),
            opensearch_user: Some("admin".into()),
            opensearch_password: Some("StrongPass#123".into()),
            opensearch_tls_insecure: true,
            ..Default::default()
        };

        let engine = OpenSearchEngine::from_config(&cfg);
        assert_eq!(engine.name(), "opensearch");
        assert!(engine.tls_insecure);
    }

    #[test]
    fn test_opensearch_knn_dsl_builder_with_filter() {
        let dsl = OpenSearchEngine::build_knn_dsl(
            "embedding",
            &[0.1, 0.2, 0.3],
            5,
            Some(json!({ "term": { "_scopes.tenant.keyword": "t1" } })),
        )
        .expect("valid knn dsl");
        assert_eq!(dsl["size"], 5);
        assert_eq!(dsl["query"]["knn"]["embedding"]["k"], 5);
        assert_eq!(
            dsl["query"]["knn"]["embedding"]["filter"]["term"]["_scopes.tenant.keyword"],
            "t1"
        );
    }

    #[test]
    fn test_opensearch_knn_dsl_rejects_empty_vector_and_bad_field() {
        assert!(OpenSearchEngine::build_knn_dsl("embedding", &[], 5, None).is_err());
        assert!(OpenSearchEngine::build_knn_dsl("_invalid", &[0.1], 5, None).is_err());
    }

    #[test]
    fn test_opensearch_hybrid_and_suggest_dsl_builders() {
        let hybrid_bool = OpenSearchEngine::build_hybrid_dsl(
            &["title", "description"],
            "packing tape",
            "embedding",
            &[0.5, 0.5, 0.0],
            10,
            Some(json!({ "term": { "_scopes.tenant.keyword": "t1" } })),
            false,
        )
        .expect("bool hybrid dsl");
        assert_eq!(hybrid_bool["size"], 10);
        assert_eq!(
            hybrid_bool["query"]["bool"]["should"]
                .as_array()
                .unwrap()
                .len(),
            2
        );

        let hybrid_pipe = OpenSearchEngine::build_hybrid_dsl(
            &["title"],
            "tape",
            "embedding",
            &[0.5, 0.5, 0.0],
            5,
            None,
            true,
        )
        .expect("pipeline hybrid dsl");
        assert_eq!(
            hybrid_pipe["query"]["hybrid"]["queries"]
                .as_array()
                .unwrap()
                .len(),
            2
        );

        let suggest =
            OpenSearchEngine::build_suggest_dsl("title", "Pack", 5, None).expect("suggest dsl");
        assert_eq!(suggest["size"], 5);
        assert_eq!(
            suggest["query"]["bool"]["must"][0]["match_phrase_prefix"]["title"]["query"],
            "Pack"
        );
    }

    #[test]
    fn test_aws_sigv4_signing_produces_valid_authorization_header() {
        // 2024-01-15T12:00:00Z = 1705320000
        let headers = sign_aws_sigv4(SigV4SignInput {
            method: "POST",
            host_header: "search-demo.ap-southeast-1.es.amazonaws.com",
            path_and_query: "/products/_search?size=10",
            payload: b"{\"query\":{\"match_all\":{}}}",
            access_key: "AKIAIOSFODNN7EXAMPLE",
            secret_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            session_token: Some("FwoGZXIvYXdzEXAMPLE"),
            region: "ap-southeast-1",
            service: "es",
            unix_secs: 1_705_320_000,
        })
        .expect("sigv4 headers");

        let map: std::collections::HashMap<String, String> = headers.into_iter().collect();
        assert_eq!(
            map.get("x-amz-date").map(String::as_str),
            Some("20240115T120000Z")
        );
        assert!(map.contains_key("x-amz-content-sha256"));
        assert_eq!(
            map.get("x-amz-security-token").map(String::as_str),
            Some("FwoGZXIvYXdzEXAMPLE")
        );
        let auth = map.get("Authorization").unwrap();
        assert!(auth.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20240115/ap-southeast-1/es/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date;x-amz-security-token, Signature="
        ));
        assert_eq!(auth.split("Signature=").nth(1).unwrap().len(), 64);
    }
}
