//! Abstract Syntax Tree (AST) for `.syathir` Schema Definition Language.

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct Position {
    pub line: usize,
    pub column: usize,
    pub offset: usize,
}

impl Position {
    pub fn new(line: usize, column: usize, offset: usize) -> Self {
        Self {
            line,
            column,
            offset,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Span {
    pub start: Position,
    pub end: Position,
}

impl Span {
    pub fn new(start: Position, end: Position) -> Self {
        Self { start, end }
    }

    pub fn dummy() -> Self {
        let p = Position::new(1, 1, 0);
        Self { start: p, end: p }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spanned<T> {
    pub node: T,
    pub span: Span,
}

impl<T> Spanned<T> {
    pub fn new(node: T, span: Span) -> Self {
        Self { node, span }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScopeDef {
    pub name: String,
    pub parent: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Schema {
    pub scopes: Vec<ScopeDef>,
    pub enums: Vec<EnumDef>,
    pub models: Vec<ModelDef>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ManyToManyDef {
    pub target_model: String,
    pub pivot_table: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelDef {
    pub name: String,
    pub fields: Vec<FieldDef>,
    pub primary_keys: Vec<String>,
    pub composite_uniques: Vec<Vec<String>>,
    pub composite_indexes: Vec<Vec<String>>,
    pub many_to_many: Vec<ManyToManyDef>,
    pub is_tenant_scoped: bool,
    pub is_soft_deletes: bool,
    pub has_timestamps: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDef {
    pub name: String,
    pub field_type: FieldType,
    pub optional: bool,
    pub attributes: Vec<Spanned<Attribute>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldType {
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
    Custom(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum DefaultValue {
    Integer(i64),
    Float(f64),
    String(String),
    Boolean(bool),
    Null,
    Now,
    Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKeyRef {
    pub target_model: String,
    pub target_field: String,
    pub on_delete: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Attribute {
    // Database Constraints
    Primary,
    Autoincrement,
    Unique,
    Index,
    References(ForeignKeyRef),
    Check(String),
    // Scope Constraints
    Scope(String),
    // Validation Constraints
    Min(i64),
    Max(usize),
    Email,
    Regex(String),
    // Value Metadata
    Default(DefaultValue),
}

impl FieldDef {
    pub fn is_primary(&self) -> bool {
        self.attributes
            .iter()
            .any(|a| matches!(a.node, Attribute::Primary))
    }

    pub fn is_autoincrement(&self) -> bool {
        self.attributes
            .iter()
            .any(|a| matches!(a.node, Attribute::Autoincrement))
    }

    pub fn is_unique(&self) -> bool {
        self.attributes
            .iter()
            .any(|a| matches!(a.node, Attribute::Unique))
    }

    pub fn is_indexed(&self) -> bool {
        self.attributes
            .iter()
            .any(|a| matches!(a.node, Attribute::Index))
    }

    pub fn scope(&self) -> Option<&str> {
        self.attributes.iter().find_map(|a| match &a.node {
            Attribute::Scope(s) => Some(s.as_str()),
            _ => None,
        })
    }

    #[cfg(test)]
    pub fn references(&self) -> Option<&ForeignKeyRef> {
        self.attributes.iter().find_map(|a| match &a.node {
            Attribute::References(fk) => Some(fk),
            _ => None,
        })
    }

    pub fn max_length(&self) -> Option<usize> {
        if let FieldType::String(Some(len)) = self.field_type {
            return Some(len);
        }
        self.attributes.iter().find_map(|a| match a.node {
            Attribute::Max(len) => Some(len),
            _ => None,
        })
    }

    pub fn min_val(&self) -> Option<i64> {
        self.attributes.iter().find_map(|a| match a.node {
            Attribute::Min(val) => Some(val),
            _ => None,
        })
    }

    pub fn check_expression(&self) -> Option<&str> {
        self.attributes.iter().find_map(|a| match &a.node {
            Attribute::Check(expr) => Some(expr.as_str()),
            _ => None,
        })
    }

    pub fn regex_pattern(&self) -> Option<&str> {
        self.attributes.iter().find_map(|a| match &a.node {
            Attribute::Regex(pat) => Some(pat.as_str()),
            _ => None,
        })
    }
}
