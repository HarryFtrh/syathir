use super::*;

#[async_trait]
impl SearchEngine for OpenSearchEngine {
    fn name(&self) -> &'static str {
        "opensearch"
    }

    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult> {
        let idx = validate_es_index(&query.index)?;

        let mut must = Vec::new();
        let term = query.term.trim();
        if !term.is_empty() {
            must.push(json!({
                "simple_query_string": {
                    "query": term,
                    "default_operator": "AND",
                    "flags": "AND|OR|PHRASE|PREFIX",
                    "lenient": true
                }
            }));
        }

        let mut filter = Vec::new();
        for (scope_k, scope_v) in &query.scopes {
            let safe_k = validate_es_scope_key(scope_k)?;
            filter.push(json!({
                "term": { format!("_scopes.{safe_k}.keyword"): scope_v }
            }));
        }
        for (k, v) in &query.filters {
            let safe_k = validate_es_field(k)?;
            let field_key = if v.is_string() {
                format!("{safe_k}.keyword")
            } else {
                safe_k.to_string()
            };
            filter.push(json!({ "term": { field_key: v } }));
        }

        let os_query = if must.is_empty() && filter.is_empty() {
            json!({ "match_all": {} })
        } else {
            json!({ "bool": { "must": must, "filter": filter } })
        };

        let mut body = serde_json::Map::new();
        body.insert("query".into(), os_query);
        body.insert("from".into(), json!(query.offset()));
        body.insert("size".into(), json!(query.per_page));
        body.insert("track_total_hits".into(), json!(true));
        if let Some(ref sort_field) = query.sort_field {
            let safe_sort = validate_es_field(sort_field)?;
            let order = if query.sort_ascending { "asc" } else { "desc" };
            body.insert("sort".into(), json!([{ safe_sort: { "order": order } }]));
        }

        let encoded = serde_json::to_vec(&Value::Object(body))
            .map_err(|e| SyathirError::Validation(format!("OpenSearch search encode: {e}")))?;
        let (status, text) = self
            .send_with_retry(
                reqwest::Method::POST,
                &format!("/{idx}/_search"),
                Some(&encoded),
                Some("application/json"),
                "search",
            )
            .await?;
        if status.as_u16() == 404 {
            return Ok(RawSearchResult::new(
                Vec::new(),
                0,
                query.page,
                query.per_page,
            ));
        }
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch search HTTP {}: {text}",
                status.as_u16()
            )));
        }
        let payload: Value = serde_json::from_str(&text)
            .map_err(|e| SyathirError::Internal(format!("OpenSearch search decode error: {e}")))?;

        let total = payload
            .pointer("/hits/total/value")
            .and_then(|v| v.as_u64())
            .or_else(|| payload.pointer("/hits/total").and_then(|v| v.as_u64()))
            .unwrap_or(0);

        let mut docs = Vec::new();
        if let Some(hits) = payload.pointer("/hits/hits").and_then(|v| v.as_array()) {
            for hit in hits {
                let id = hit
                    .get("_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let mut fields = hit
                    .get("_source")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                let mut scopes = std::collections::HashMap::new();
                if let Some(Value::Object(raw_scopes)) = fields.remove("_scopes") {
                    for (sk, sv) in raw_scopes {
                        if let Some(s) = sv.as_str() {
                            scopes.insert(sk, s.to_string());
                        }
                    }
                }
                docs.push(SearchDocument { id, fields, scopes });
            }
        }
        Ok(RawSearchResult::new(
            docs,
            total,
            query.page,
            query.per_page,
        ))
    }

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        if docs.is_empty() {
            return Ok(());
        }
        let idx = validate_es_index(index)?;
        let mut ndjson = String::new();
        for doc in docs {
            let meta = json!({ "index": { "_index": idx, "_id": doc.id } });
            let mut src = doc.fields.clone();
            if !doc.scopes.is_empty() {
                let mut sc = serde_json::Map::new();
                for (k, v) in &doc.scopes {
                    let safe_k = validate_es_scope_key(k)?;
                    sc.insert(safe_k.to_string(), Value::String(v.clone()));
                }
                src.insert("_scopes".into(), Value::Object(sc));
            }
            ndjson.push_str(&meta.to_string());
            ndjson.push('\n');
            ndjson.push_str(&Value::Object(src).to_string());
            ndjson.push('\n');
        }
        let body = self.bulk_raw(ndjson).await?;
        if body.get("errors").and_then(|v| v.as_bool()) == Some(true) {
            return Err(SyathirError::Internal(format!(
                "OpenSearch bulk index reported item errors: {body}"
            )));
        }
        Ok(())
    }

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let idx = validate_es_index(index)?;
        let mut ndjson = String::new();
        for id in ids {
            let meta = json!({ "delete": { "_index": idx, "_id": id } });
            ndjson.push_str(&meta.to_string());
            ndjson.push('\n');
        }
        let _ = self.bulk_raw(ndjson).await?;
        Ok(())
    }

    async fn delete_documents_scoped(
        &self,
        index: &str,
        ids: &[String],
        tenant_id: Option<&str>,
    ) -> Result<()> {
        let Some(tid) = tenant_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return self.delete_documents(index, ids).await;
        };
        if ids.is_empty() {
            return Ok(());
        }
        let idx = validate_es_index(index)?;
        let payload = json!({
            "query": {
                "bool": {
                    "filter": [
                        { "ids": { "values": ids } },
                        {
                            "bool": {
                                "should": [
                                    { "term": { "_scopes.tenant.keyword": tid } },
                                    { "term": { "_scopes.tenant_id.keyword": tid } }
                                ],
                                "minimum_should_match": 1
                            }
                        }
                    ]
                }
            }
        });
        let encoded = serde_json::to_vec(&payload).map_err(|e| {
            SyathirError::Validation(format!("OpenSearch delete_scoped encode: {e}"))
        })?;
        let (status, text) = self
            .send_with_retry(
                reqwest::Method::POST,
                &format!("/{idx}/_delete_by_query?refresh=true&conflicts=proceed"),
                Some(&encoded),
                Some("application/json"),
                "delete_documents_scoped",
            )
            .await?;
        if status.is_success() || status.as_u16() == 404 {
            Ok(())
        } else {
            Err(SyathirError::Internal(format!(
                "OpenSearch delete_documents_scoped HTTP {}: {text}",
                status.as_u16()
            )))
        }
    }

    async fn flush_index(&self, index: &str) -> Result<()> {
        let idx = validate_es_index(index)?;
        let payload = json!({ "query": { "match_all": {} } });
        let encoded = serde_json::to_vec(&payload)
            .map_err(|e| SyathirError::Validation(format!("OpenSearch flush encode: {e}")))?;
        let (status, text) = self
            .send_with_retry(
                reqwest::Method::POST,
                &format!("/{idx}/_delete_by_query?refresh=true&conflicts=proceed"),
                Some(&encoded),
                Some("application/json"),
                "flush_index",
            )
            .await?;
        if status.is_success() || status.as_u16() == 404 {
            Ok(())
        } else {
            Err(SyathirError::Internal(format!(
                "OpenSearch flush_index HTTP {}: {text}",
                status.as_u16()
            )))
        }
    }
}
