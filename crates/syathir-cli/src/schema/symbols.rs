//! Symbol table and indexed identifiers for `.syathir` Schema DSL.

use super::ast::{FieldType, Span};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct ModelId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct FieldId(pub usize);

#[derive(Debug, Clone, PartialEq)]
pub struct FieldSymbol {
    pub id: FieldId,
    pub name: String,
    pub field_type: FieldType,
    pub is_primary: bool,
    pub is_unique: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EnumSymbol {
    pub name: String,
    pub variants: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelSymbol {
    pub id: ModelId,
    pub name: String,
    pub fields: HashMap<String, FieldSymbol>,
    pub field_order: Vec<FieldId>,
    pub primary_key: Option<FieldId>,
    pub span: Span,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SymbolTable {
    pub enums: HashMap<String, EnumSymbol>,
    pub enums_list: Vec<EnumSymbol>,
    pub models: HashMap<String, ModelSymbol>,
    pub models_by_id: Vec<ModelSymbol>,
}

impl SymbolTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_enum(&mut self, symbol: EnumSymbol) {
        self.enums.insert(symbol.name.clone(), symbol.clone());
        self.enums_list.push(symbol);
    }

    pub fn resolve_enum(&self, name: &str) -> Option<&EnumSymbol> {
        self.enums.get(name)
    }

    pub fn insert_model(&mut self, symbol: ModelSymbol) {
        self.models.insert(symbol.name.clone(), symbol.clone());
        self.models_by_id.push(symbol);
    }

    #[allow(dead_code)]
    pub fn contains_model(&self, name: &str) -> bool {
        self.models.contains_key(name)
    }

    pub fn resolve_model(&self, name: &str) -> Option<&ModelSymbol> {
        self.models.get(name)
    }

    #[allow(dead_code)]
    pub fn resolve_model_by_id(&self, id: ModelId) -> Option<&ModelSymbol> {
        self.models_by_id.get(id.0)
    }

    pub fn resolve_field<'a>(&'a self, model: &'a ModelSymbol, field_name: &str) -> Option<&'a FieldSymbol> {
        model.fields.get(field_name)
    }

    #[allow(dead_code)]
    pub fn resolve_field_by_name(&self, model_name: &str, field_name: &str) -> Option<&FieldSymbol> {
        self.resolve_model(model_name)
            .and_then(|m| self.resolve_field(m, field_name))
    }

    // Compatibility aliases for find_*
    #[allow(dead_code)]
    pub fn find_model(&self, name: &str) -> Option<&ModelSymbol> {
        self.resolve_model(name)
    }

    #[allow(dead_code)]
    pub fn find_model_by_id(&self, id: ModelId) -> Option<&ModelSymbol> {
        self.resolve_model_by_id(id)
    }

    #[allow(dead_code)]
    pub fn find_field(&self, model_name: &str, field_name: &str) -> Option<&FieldSymbol> {
        self.resolve_field_by_name(model_name, field_name)
    }
}
