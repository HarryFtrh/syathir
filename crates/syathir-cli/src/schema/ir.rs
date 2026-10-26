//! Semantic Intermediate Representation (IR) for `.syathir` Schema DSL.
//!
//! Unlike syntax AST, Semantic IR contains fully resolved identifiers,
//! cross-model foreign key links, typed default values, and validated metadata.

use super::ast::Span;
use super::symbols::{FieldId, ModelId};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Scope {
    pub name: String,
    pub parent: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Enum {
    pub name: String,
    pub variants: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Schema {
    #[serde(default)]
    pub scopes: Vec<Scope>,
    #[serde(default)]
    pub enums: Vec<Enum>,
    pub models: Vec<Model>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Model {
    pub id: ModelId,
    pub name: String,
    pub fields: Vec<Field>,
    pub primary_key: Option<FieldId>,
    #[serde(default)]
    pub primary_keys: Vec<String>,
    #[serde(default)]
    pub composite_uniques: Vec<Vec<String>>,
    #[serde(default)]
    pub composite_indexes: Vec<Vec<String>>,
    #[serde(default)]
    pub many_to_many: Vec<super::ast::ManyToManyDef>,
    #[serde(default)]
    pub is_tenant_scoped: bool,
    #[serde(default)]
    pub is_soft_deletes: bool,
    #[serde(default)]
    pub has_timestamps: bool,
    pub span: Span,
}

impl Model {
    pub fn primary_field(&self) -> Option<&Field> {
        self.fields.iter().find(|f| f.is_primary)
    }

    pub fn is_scoped(&self) -> bool {
        self.is_tenant_scoped || self.fields.iter().any(|f| f.scope.is_some())
    }

    pub fn scoped_fields(&self) -> Vec<&Field> {
        self.fields.iter().filter(|f| f.scope.is_some()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Field {
    pub id: FieldId,
    pub name: String,
    pub field_type: ResolvedType,
    pub optional: bool,
    pub is_primary: bool,
    pub is_autoincrement: bool,
    pub is_unique: bool,
    pub is_indexed: bool,
    #[serde(default)]
    pub scope: Option<String>,
    pub min_val: Option<i64>,
    pub max_len: Option<usize>,
    pub is_email: bool,
    pub default_value: Option<ResolvedDefault>,
    pub foreign_key: Option<ResolvedForeignKey>,
    #[serde(default)]
    pub check_expr: Option<String>,
    #[serde(default)]
    pub regex_pattern: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ResolvedType {
    Id,
    String(Option<usize>),
    Text,
    Int,
    BigInt,
    Decimal(Option<(u8, u8)>),
    Double,
    Boolean,
    DateTime,
    Uuid,
    Json,
    Bytes,
    Enum { name: String, variants: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ResolvedDefault {
    Integer(i64),
    Float(f64),
    String(String),
    Boolean(bool),
    Null,
    Now,
    Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResolvedForeignKey {
    pub source_field_id: FieldId,
    pub target_model_id: ModelId,
    pub target_model_name: String,
    pub target_field_id: FieldId,
    pub target_field_name: String,
    pub on_delete: Option<String>,
    pub span: Span,
}
