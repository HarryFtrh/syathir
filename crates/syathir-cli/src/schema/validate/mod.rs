mod ir_builder;

use super::ast::{self, Attribute, DefaultValue, FieldDef, FieldType, ModelDef};
use super::error::Diagnostic;
use super::ir::{self, ResolvedDefault, ResolvedForeignKey, ResolvedType};
use super::symbols::{EnumSymbol, FieldId, FieldSymbol, ModelId, ModelSymbol, SymbolTable};
use std::collections::{HashMap, HashSet};

pub struct SemanticResolver<'a> {
    ast: &'a ast::Schema,
    symbols: SymbolTable,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> SemanticResolver<'a> {
    pub fn new(ast: &'a ast::Schema) -> Self {
        Self {
            ast,
            symbols: SymbolTable::new(),
            diagnostics: Vec::new(),
        }
    }

    pub fn resolve_and_validate(mut self) -> Result<ir::Schema, Vec<Diagnostic>> {
        self.verify_scopes();
        self.build_symbol_table();
        self.verify_model_semantics();
        self.resolve_foreign_keys();

        if !self.diagnostics.is_empty() {
            return Err(self.diagnostics);
        }

        Ok(self.build_ir())
    }

    fn verify_scopes(&mut self) {
        let seen_scopes = self.collect_unique_scopes();
        let parent_map = self.build_scope_parent_map(&seen_scopes);
        self.detect_scope_cycles(&parent_map);
    }

    fn collect_unique_scopes(&mut self) -> HashMap<String, ast::Span> {
        let mut seen_scopes: HashMap<String, ast::Span> = HashMap::new();
        for scope_def in &self.ast.scopes {
            if let Some(prev_span) = seen_scopes.get(&scope_def.name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0105",
                        format!("duplicate scope definition `{}`", scope_def.name),
                        scope_def.span,
                    )
                    .with_note(format!(
                        "scope `{}` previously defined at line {}:{}",
                        scope_def.name, prev_span.start.line, prev_span.start.column
                    )),
                );
                continue;
            }
            seen_scopes.insert(scope_def.name.clone(), scope_def.span);

            if scope_def.parent.as_deref() == Some(scope_def.name.as_str()) {
                self.diagnostics.push(Diagnostic::error(
                    "E0106",
                    format!("scope `{}` cannot have itself as parent", scope_def.name),
                    scope_def.span,
                ));
            }
        }
        seen_scopes
    }

    fn build_scope_parent_map(
        &mut self,
        seen_scopes: &HashMap<String, ast::Span>,
    ) -> HashMap<&'a str, &'a str> {
        let mut parent_map: HashMap<&'a str, &'a str> = HashMap::new();
        for scope_def in &self.ast.scopes {
            let Some(ref parent) = scope_def.parent else {
                continue;
            };
            if !seen_scopes.contains_key(parent) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0107",
                        format!(
                            "scope `{}` references unknown parent scope `{}`",
                            scope_def.name, parent
                        ),
                        scope_def.span,
                    )
                    .with_help(format!(
                        "define `scope {parent}` before referencing it as a parent"
                    )),
                );
            } else if parent != &scope_def.name {
                parent_map.insert(scope_def.name.as_str(), parent.as_str());
            }
        }
        parent_map
    }

    fn detect_scope_cycles(&mut self, parent_map: &HashMap<&str, &str>) {
        for scope_def in &self.ast.scopes {
            let mut visited = HashSet::new();
            visited.insert(scope_def.name.as_str());
            let mut cur = parent_map.get(scope_def.name.as_str()).copied();
            while let Some(parent_name) = cur {
                if !visited.insert(parent_name) {
                    if parent_name == scope_def.name.as_str() {
                        self.diagnostics.push(Diagnostic::error(
                            "E0106",
                            format!(
                                "cyclic scope hierarchy detected involving `{}`",
                                scope_def.name
                            ),
                            scope_def.span,
                        ));
                    }
                    break;
                }
                cur = parent_map.get(parent_name).copied();
            }
        }
    }

    fn build_symbol_table(&mut self) {
        self.register_enums();
        self.register_models();
    }

    fn register_enums(&mut self) {
        let mut seen_enums: HashMap<String, ast::Span> = HashMap::new();
        for enum_def in &self.ast.enums {
            if let Some(prev_span) = seen_enums.get(&enum_def.name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0103",
                        format!("duplicate enum definition `{}`", enum_def.name),
                        enum_def.span,
                    )
                    .with_note(format!(
                        "enum `{}` previously defined at line {}:{}",
                        enum_def.name, prev_span.start.line, prev_span.start.column
                    )),
                );
                continue;
            }
            seen_enums.insert(enum_def.name.clone(), enum_def.span);

            if enum_def.variants.is_empty() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0104",
                        format!("enum `{}` must define at least one variant", enum_def.name),
                        enum_def.span,
                    )
                    .with_help(
                        "add variants to the enum definition, e.g. `enum Role { Admin, User }`",
                    ),
                );
                continue;
            }

            self.symbols.insert_enum(EnumSymbol {
                name: enum_def.name.clone(),
                variants: enum_def.variants.clone(),
                span: enum_def.span,
            });
        }
    }

    fn register_models(&mut self) {
        let mut seen_models: HashMap<String, ast::Span> = HashMap::new();
        for (m_idx, model) in self.ast.models.iter().enumerate() {
            if let Some(prev_span) = seen_models.get(&model.name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0101",
                        format!("duplicate model definition `{}`", model.name),
                        model.span,
                    )
                    .with_note(format!(
                        "model `{}` previously defined at line {}:{}",
                        model.name, prev_span.start.line, prev_span.start.column
                    )),
                );
                continue;
            }
            seen_models.insert(model.name.clone(), model.span);

            let (fields, field_order, primary_key) = self.register_model_fields(model);
            self.symbols.insert_model(ModelSymbol {
                id: ModelId(m_idx),
                name: model.name.clone(),
                fields,
                field_order,
                primary_key,
                span: model.span,
            });
        }
    }

    fn register_model_fields(
        &mut self,
        model: &ModelDef,
    ) -> (HashMap<String, FieldSymbol>, Vec<FieldId>, Option<FieldId>) {
        let mut fields = HashMap::new();
        let mut field_order = Vec::new();
        let mut primary_key = None;

        for (f_idx, field) in model.fields.iter().enumerate() {
            let field_id = FieldId(f_idx);
            let is_primary = field.is_primary();
            let is_unique = field.is_unique();

            if is_primary && primary_key.is_none() {
                primary_key = Some(field_id);
            }

            if fields.contains_key(&field.name) {
                self.diagnostics.push(Diagnostic::error(
                    "E0102",
                    format!("duplicate field `{}` in model `{}`", field.name, model.name),
                    field.span,
                ));
                continue;
            }

            fields.insert(
                field.name.clone(),
                FieldSymbol {
                    id: field_id,
                    name: field.name.clone(),
                    field_type: field.field_type.clone(),
                    is_primary,
                    is_unique,
                    span: field.span,
                },
            );
            field_order.push(field_id);
        }

        (fields, field_order, primary_key)
    }

    fn verify_model_semantics(&mut self) {
        for model in &self.ast.models {
            self.verify_composite_constraints(model, &model.composite_uniques, "unique");
            self.verify_composite_constraints(model, &model.composite_indexes, "index");
            self.verify_many_to_many(model);
            let primary_count = self.verify_model_fields(model);
            self.verify_model_primary_keys(model, primary_count);
        }
    }

    fn verify_composite_constraints(
        &mut self,
        model: &ModelDef,
        constraints: &[Vec<String>],
        kind: &str,
    ) {
        for cols in constraints {
            if cols.len() < 2 {
                self.diagnostics.push(Diagnostic::error(
                    "E0204",
                    format!(
                        "composite @{kind} in model `{}` must specify at least 2 fields",
                        model.name
                    ),
                    model.span,
                ));
            }
            for col in cols {
                if model.fields.iter().any(|f| &f.name == col) {
                    continue;
                }
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0204",
                        format!(
                            "field `{col}` in composite @{kind} does not exist in model `{}`",
                            model.name
                        ),
                        model.span,
                    )
                    .with_help(format!(
                        "ensure `{col}` is defined in model `{}`",
                        model.name
                    )),
                );
            }
        }
    }

    fn verify_many_to_many(&mut self, model: &ModelDef) {
        for m2m in &model.many_to_many {
            if self.symbols.resolve_model(&m2m.target_model).is_some() {
                continue;
            }
            self.diagnostics.push(
                Diagnostic::error(
                    "E0201",
                    format!(
                        "cannot find model `{}` referenced in @manyToMany on model `{}`",
                        m2m.target_model, model.name
                    ),
                    model.span,
                )
                .with_help("ensure the target model in @manyToMany is declared in schema.syathir"),
            );
        }
    }

    fn verify_model_fields(&mut self, model: &ModelDef) -> usize {
        let mut primary_count = 0;
        for field in &model.fields {
            if field.is_primary() {
                primary_count += 1;
            }
            self.verify_field_type(model, field);
            self.verify_field_autoincrement(model, field);
            self.verify_field_attributes(model, field);
        }
        primary_count
    }

    fn verify_field_type(&mut self, model: &ModelDef, field: &FieldDef) {
        let FieldType::Custom(ref custom_name) = field.field_type else {
            return;
        };
        if self.symbols.resolve_enum(custom_name).is_some() {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E0205",
                format!(
                    "unknown type or enum `{custom_name}` in field `{}.{}`",
                    model.name, field.name
                ),
                field.span,
            )
            .with_help(format!(
                "declare `enum {custom_name} {{ ... }}` before using it as a field type"
            )),
        );
    }

    fn verify_field_autoincrement(&mut self, model: &ModelDef, field: &FieldDef) {
        if !field.is_autoincrement() {
            return;
        }
        if field.is_primary() && matches!(field.field_type, FieldType::Id | FieldType::Int) {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E0302",
                format!(
                    "field `{}.{}` has `@autoincrement` but is not a primary key of type `id` or `int`",
                    model.name, field.name
                ),
                field.span,
            )
            .with_help(
                "`@autoincrement` can only be applied to `@primary` fields with type `id` or `int`",
            ),
        );
    }

    fn verify_model_primary_keys(&mut self, model: &ModelDef, primary_count: usize) {
        for pk_col in &model.primary_keys {
            if model.fields.iter().any(|f| &f.name == pk_col) {
                continue;
            }
            self.diagnostics.push(
                Diagnostic::error(
                    "E0306",
                    format!(
                        "field `{pk_col}` referenced in primary key does not exist on model `{}`",
                        model.name
                    ),
                    model.span,
                )
                .with_help("ensure all primary key columns are declared as fields"),
            );
        }

        if primary_count > 1 {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0303",
                    format!(
                        "model `{}` has {} primary keys (use model-level `@primary(col1, col2)` for composite keys)",
                        model.name, primary_count
                    ),
                    model.span,
                )
                .with_help(
                    "ensure each model has at most one inline `@primary` field, or declare composite primary keys using `@primary(...)`",
                ),
            );
        } else if model.primary_keys.is_empty() && primary_count == 0 {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0305",
                    format!("model `{}` has no `@primary` key defined", model.name),
                    model.span,
                )
                .with_help(
                    "every model must define at least one `@primary` field or `@primary(col1, col2)`",
                ),
            );
        }
    }

    fn verify_field_attributes(&mut self, model: &ModelDef, field: &FieldDef) {
        for attr in &field.attributes {
            match &attr.node {
                Attribute::Default(def) => {
                    self.verify_default_attribute(model, field, def, attr.span);
                }
                Attribute::Min(min_val) => {
                    self.verify_min_attribute(model, field, *min_val, attr.span);
                }
                Attribute::Max(_) => {
                    self.verify_max_attribute(model, field, attr.span);
                }
                Attribute::Regex(_) => {
                    self.verify_string_only_attribute(model, field, "@regex", attr.span);
                }
                Attribute::Email => {
                    self.verify_string_only_attribute(model, field, "@email", attr.span);
                }
                Attribute::Scope(scope_name) => {
                    self.verify_scope_attribute(model, field, scope_name, attr.span);
                }
                _ => {}
            }
        }
    }

    fn verify_default_attribute(
        &mut self,
        model: &ModelDef,
        field: &FieldDef,
        def: &DefaultValue,
        span: ast::Span,
    ) {
        match def {
            DefaultValue::Now if !matches!(field.field_type, FieldType::DateTime) => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0301",
                        format!(
                            "field `{}.{}` has `@default(now)` but its type is not `datetime`",
                            model.name, field.name
                        ),
                        span,
                    )
                    .with_help("`@default(now)` is only valid on `datetime` fields"),
                );
            }
            DefaultValue::Boolean(_) if !matches!(field.field_type, FieldType::Boolean) => {
                self.diagnostics.push(Diagnostic::error(
                    "E0301",
                    format!(
                        "field `{}.{}` has boolean default but its type is not `bool`",
                        model.name, field.name
                    ),
                    span,
                ));
            }
            DefaultValue::Integer(_)
                if !matches!(
                    field.field_type,
                    FieldType::Int | FieldType::Id | FieldType::BigInt | FieldType::Decimal(_)
                ) =>
            {
                self.diagnostics.push(Diagnostic::error(
                    "E0301",
                    format!(
                        "field `{}.{}` has integer default but its type is not numeric",
                        model.name, field.name
                    ),
                    span,
                ));
            }
            DefaultValue::Float(_)
                if !matches!(field.field_type, FieldType::Decimal(_) | FieldType::Double) =>
            {
                self.diagnostics.push(Diagnostic::error(
                    "E0301",
                    format!(
                        "field `{}.{}` has float default but its type is not `decimal` or `double`",
                        model.name, field.name
                    ),
                    span,
                ));
            }
            DefaultValue::Uuid
                if !matches!(field.field_type, FieldType::Uuid | FieldType::String(_)) =>
            {
                self.diagnostics.push(Diagnostic::error(
                    "E0301",
                    format!(
                        "field `{}.{}` has uuid default but its type is not `uuid` or `string`",
                        model.name, field.name
                    ),
                    span,
                ));
            }
            DefaultValue::String(s) => self.verify_string_default(model, field, s, span),
            DefaultValue::Null if !field.optional => {
                self.diagnostics.push(Diagnostic::error(
                    "E0301",
                    format!(
                        "field `{}.{}` is not optional but has `@default(null)`",
                        model.name, field.name
                    ),
                    span,
                ));
            }
            _ => {}
        }
    }

    fn verify_string_default(
        &mut self,
        model: &ModelDef,
        field: &FieldDef,
        default_str: &str,
        span: ast::Span,
    ) {
        if let FieldType::Custom(ref custom_name) = field.field_type {
            let Some(enum_sym) = self.symbols.resolve_enum(custom_name) else {
                return;
            };
            if enum_sym.variants.iter().any(|v| v == default_str) {
                return;
            }
            self.diagnostics.push(
                Diagnostic::error(
                    "E0301",
                    format!(
                        "default value `{default_str}` is not a valid variant of enum `{custom_name}`"
                    ),
                    span,
                )
                .with_help(format!("allowed variants: {}", enum_sym.variants.join(", "))),
            );
            return;
        }

        if matches!(
            field.field_type,
            FieldType::String(_) | FieldType::Text | FieldType::Uuid | FieldType::Json
        ) {
            return;
        }

        self.diagnostics.push(Diagnostic::error(
            "E0301",
            format!(
                "field `{}.{}` has string default but its type is not `string`, `text`, or `enum`",
                model.name, field.name
            ),
            span,
        ));
    }

    fn verify_min_attribute(
        &mut self,
        model: &ModelDef,
        field: &FieldDef,
        min_val: i64,
        span: ast::Span,
    ) {
        let is_valid_type = matches!(
            field.field_type,
            FieldType::Int
                | FieldType::BigInt
                | FieldType::Decimal(_)
                | FieldType::Double
                | FieldType::String(_)
                | FieldType::Text
        );
        if !is_valid_type {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0304",
                    format!(
                        "field `{}.{}` has `@min` constraint on incompatible type",
                        model.name, field.name
                    ),
                    span,
                )
                .with_help("`@min` constraint can only be used on numeric or string/text fields"),
            );
            return;
        }

        if matches!(field.field_type, FieldType::String(_) | FieldType::Text) && min_val < 0 {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0304",
                    format!(
                        "field `{}.{}` has negative `@min({})` on string/text type",
                        model.name, field.name, min_val
                    ),
                    span,
                )
                .with_help("string/text length `@min` must be non-negative"),
            );
        }
    }

    fn verify_max_attribute(&mut self, model: &ModelDef, field: &FieldDef, span: ast::Span) {
        let is_valid_type = matches!(
            field.field_type,
            FieldType::String(_)
                | FieldType::Text
                | FieldType::Int
                | FieldType::BigInt
                | FieldType::Decimal(_)
                | FieldType::Double
        );
        if is_valid_type {
            return;
        }
        self.diagnostics.push(Diagnostic::error(
            "E0304",
            format!(
                "field `{}.{}` has `@max` constraint on incompatible type",
                model.name, field.name
            ),
            span,
        ));
    }

    fn verify_string_only_attribute(
        &mut self,
        model: &ModelDef,
        field: &FieldDef,
        attr_name: &str,
        span: ast::Span,
    ) {
        if matches!(field.field_type, FieldType::String(_) | FieldType::Text) {
            return;
        }
        self.diagnostics.push(Diagnostic::error(
            "E0304",
            format!(
                "field `{}.{}` has `{attr_name}` validation on non-string type",
                model.name, field.name
            ),
            span,
        ));
    }

    fn verify_scope_attribute(
        &mut self,
        model: &ModelDef,
        field: &FieldDef,
        scope_name: &str,
        span: ast::Span,
    ) {
        if self.ast.scopes.iter().any(|s| s.name == scope_name) {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E0306",
                format!(
                    "field `{}.{}` references undefined scope `{scope_name}`",
                    model.name, field.name
                ),
                span,
            )
            .with_help(format!(
                "declare `scope {scope_name}` at the top of your schema"
            )),
        );
    }
}

pub fn validate_schema(ast: &ast::Schema) -> Result<ir::Schema, Vec<Diagnostic>> {
    let resolver = SemanticResolver::new(ast);
    resolver.resolve_and_validate()
}
