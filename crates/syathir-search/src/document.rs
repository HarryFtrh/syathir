//! Searchable model contract and document representations.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Trait implemented by models or entities that can be indexed and searched by Search.
pub trait Searchable: Send + Sync + 'static {
    /// The unique index or collection name for this searchable entity (e.g. `"products"`).
    fn index_name() -> &'static str;

    /// The unique document identifier (e.g. string representation of primary key).
    fn document_id(&self) -> String;

    /// Serialize the entity into a JSON object representing searchable attributes.
    fn to_searchable_value(&self) -> serde_json::Value;
}

/// A serialized document prepared for search engine indexing.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SearchDocument {
    /// Document primary identifier.
    pub id: String,
    /// Multi-tenant / multi-branch isolation scopes (e.g. `"tenant" => "acme"`, `"location" => "loc-1"`).
    #[serde(default)]
    pub scopes: HashMap<String, String>,
    /// Searchable attributes and fields.
    pub fields: serde_json::Map<String, serde_json::Value>,
}

impl SearchDocument {
    /// Create a new document with an identifier and JSON fields.
    pub fn new(id: impl Into<String>, fields: serde_json::Map<String, serde_json::Value>) -> Self {
        Self {
            id: id.into(),
            scopes: HashMap::new(),
            fields,
        }
    }

    /// Construct a `SearchDocument` directly from a [`Searchable`] entity.
    pub fn from_searchable<T: Searchable>(model: &T) -> Self {
        let val = model.to_searchable_value();
        let fields = match val {
            serde_json::Value::Object(map) => map,
            other => {
                let mut map = serde_json::Map::new();
                map.insert("value".to_string(), other);
                map
            }
        };

        Self::new(model.document_id(), fields)
    }

    /// Attach an isolation scope to the document (e.g. `"tenant"`, `"location"`).
    pub fn with_scope(
        mut self,
        scope_name: impl Into<String>,
        scope_id: impl Into<String>,
    ) -> Self {
        self.scopes.insert(scope_name.into(), scope_id.into());
        self
    }

    /// Attach multiple isolation scopes.
    pub fn with_scopes(mut self, scopes: HashMap<String, String>) -> Self {
        self.scopes.extend(scopes);
        self
    }
}
