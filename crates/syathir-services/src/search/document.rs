use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Trait defining `Searchable` behavior for document.
pub trait Searchable: Send + Sync + 'static {
    fn index_name() -> &'static str;

    fn document_id(&self) -> String;

    fn to_searchable_value(&self) -> serde_json::Value;
}

/// `SearchDocument` type for document.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SearchDocument {
    pub id: String,

    #[serde(default)]
    pub scopes: HashMap<String, String>,

    pub fields: serde_json::Map<String, serde_json::Value>,
}

impl SearchDocument {
    pub fn new(id: impl Into<String>, fields: serde_json::Map<String, serde_json::Value>) -> Self {
        Self {
            id: id.into(),
            scopes: HashMap::new(),
            fields,
        }
    }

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

    pub fn with_scope(
        mut self,
        scope_name: impl Into<String>,
        scope_id: impl Into<String>,
    ) -> Self {
        self.scopes.insert(scope_name.into(), scope_id.into());
        self
    }

    pub fn with_scopes(mut self, scopes: HashMap<String, String>) -> Self {
        self.scopes.extend(scopes);
        self
    }
}
