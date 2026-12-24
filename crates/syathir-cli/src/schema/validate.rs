use super::ast::{self, Attribute, DefaultValue, FieldDef, FieldType, ModelDef};
use super::error::Diagnostic;
use super::ir::{self, ResolvedDefault, ResolvedForeignKey, ResolvedType};
use super::symbols::{EnumSymbol, FieldId, FieldSymbol, ModelId, ModelSymbol, SymbolTable};
use std::collections::HashMap;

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
            } else {
                seen_scopes.insert(scope_def.name.clone(), scope_def.span);
            }

            if let Some(ref parent) = scope_def.parent {
                if parent == &scope_def.name {
                    self.diagnostics.push(Diagnostic::error(
                        "E0106",
                        format!("scope `{}` cannot have itself as parent", scope_def.name),
                        scope_def.span,
                    ));
                }
            }
        }

        let mut parent_map: HashMap<&str, &str> = HashMap::new();
        for scope_def in &self.ast.scopes {
            if let Some(ref parent) = scope_def.parent {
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
        }

        for scope_def in &self.ast.scopes {
            let mut visited = std::collections::HashSet::new();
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
            } else {
                seen_enums.insert(enum_def.name.clone(), enum_def.span);
            }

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

        let mut seen_models: HashMap<String, ast::Span> = HashMap::new();

        for (m_idx, model) in self.ast.models.iter().enumerate() {
            let model_id = ModelId(m_idx);

            if let Some(prev_span) = seen_models.get(&model.name) {
                let diag = Diagnostic::error(
                    "E0101",
                    format!("duplicate model definition `{}`", model.name),
                    model.span,
                )
                .with_note(format!(
                    "model `{}` previously defined at line {}:{}",
                    model.name, prev_span.start.line, prev_span.start.column
                ));
                self.diagnostics.push(diag);
                continue;
            } else {
                seen_models.insert(model.name.clone(), model.span);
            }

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

                let field_sym = FieldSymbol {
                    id: field_id,
                    name: field.name.clone(),
                    field_type: field.field_type.clone(),
                    is_primary,
                    is_unique,
                    span: field.span,
                };

                fields.insert(field.name.clone(), field_sym);
                field_order.push(field_id);
            }

            let model_sym = ModelSymbol {
                id: model_id,
                name: model.name.clone(),
                fields,
                field_order,
                primary_key,
                span: model.span,
            };

            self.symbols.insert_model(model_sym);
        }
    }

    fn verify_model_semantics(&mut self) {
        for model in &self.ast.models {
            let mut primary_count = 0;

            for u_cols in &model.composite_uniques {
                if u_cols.len() < 2 {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        format!(
                            "composite @unique in model `{}` must specify at least 2 fields",
                            model.name
                        ),
                        model.span,
                    ));
                }
                for col in u_cols {
                    if !model.fields.iter().any(|f| &f.name == col) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0204",
                                format!("field `{col}` in composite @unique does not exist in model `{}`", model.name),
                                model.span,
                            )
                            .with_help(format!("ensure `{col}` is defined in model `{}`", model.name)),
                        );
                    }
                }
            }

            for idx_cols in &model.composite_indexes {
                if idx_cols.len() < 2 {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        format!(
                            "composite @index in model `{}` must specify at least 2 fields",
                            model.name
                        ),
                        model.span,
                    ));
                }
                for col in idx_cols {
                    if !model.fields.iter().any(|f| &f.name == col) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0204",
                                format!("field `{col}` in composite @index does not exist in model `{}`", model.name),
                                model.span,
                            )
                            .with_help(format!("ensure `{col}` is defined in model `{}`", model.name)),
                        );
                    }
                }
            }

            for m2m in &model.many_to_many {
                if self.symbols.resolve_model(&m2m.target_model).is_none() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            format!(
                                "cannot find model `{}` referenced in @manyToMany on model `{}`",
                                m2m.target_model, model.name
                            ),
                            model.span,
                        )
                        .with_help(
                            "ensure the target model in @manyToMany is declared in schema.syathir",
                        ),
                    );
                }
            }

            for field in &model.fields {
                if field.is_primary() {
                    primary_count += 1;
                }

                if let FieldType::Custom(ref custom_name) = field.field_type {
                    if self.symbols.resolve_enum(custom_name).is_none() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0205",
                                format!("unknown type or enum `{custom_name}` in field `{}.{}`", model.name, field.name),
                                field.span,
                            )
                            .with_help(format!("declare `enum {custom_name} {{ ... }}` before using it as a field type")),
                        );
                    }
                }

                if field.is_autoincrement()
                    && (!field.is_primary()
                        || !matches!(field.field_type, FieldType::Id | FieldType::Int))
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0302",
                            format!(
                                "field `{}.{}` has `@autoincrement` but is not a primary key of type `id` or `int`",
                                model.name, field.name
                            ),
                            field.span,
                        )
                        .with_help("`@autoincrement` can only be applied to `@primary` fields with type `id` or `int`"),
                    );
                }

                self.verify_field_attributes(model, field);
            }

            for pk_col in &model.primary_keys {
                if !model.fields.iter().any(|f| &f.name == pk_col) {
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
                    .with_help("ensure each model has at most one inline `@primary` field, or declare composite primary keys using `@primary(...)`"),
                );
            } else if model.primary_keys.is_empty() && primary_count == 0 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0305",
                        format!("model `{}` has no `@primary` key defined", model.name),
                        model.span,
                    )
                    .with_help("every model must define at least one `@primary` field or `@primary(col1, col2)`"),
                );
            }
        }
    }

    fn verify_field_attributes(&mut self, model: &ModelDef, field: &FieldDef) {
        for attr in &field.attributes {
            match &attr.node {
                Attribute::Default(def) => match def {
                    DefaultValue::Now => {
                        if !matches!(field.field_type, FieldType::DateTime) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0301",
                                    format!(
                                        "field `{}.{}` has `@default(now)` but its type is not `datetime`",
                                        model.name, field.name
                                    ),
                                    attr.span,
                                )
                                .with_help("`@default(now)` is only valid on `datetime` fields"),
                            );
                        }
                    }
                    DefaultValue::Boolean(_) => {
                        if !matches!(field.field_type, FieldType::Boolean) {
                            self.diagnostics.push(Diagnostic::error(
                                "E0301",
                                format!(
                                    "field `{}.{}` has boolean default but its type is not `bool`",
                                    model.name, field.name
                                ),
                                attr.span,
                            ));
                        }
                    }
                    DefaultValue::Integer(_) => {
                        if !matches!(
                            field.field_type,
                            FieldType::Int
                                | FieldType::Id
                                | FieldType::BigInt
                                | FieldType::Decimal(_)
                        ) {
                            self.diagnostics.push(Diagnostic::error(
                                "E0301",
                                format!(
                                    "field `{}.{}` has integer default but its type is not numeric",
                                    model.name, field.name
                                ),
                                attr.span,
                            ));
                        }
                    }
                    DefaultValue::Float(_) => {
                        if !matches!(field.field_type, FieldType::Decimal(_) | FieldType::Double) {
                            self.diagnostics.push(Diagnostic::error(
                                "E0301",
                                format!(
                                    "field `{}.{}` has float default but its type is not `decimal` or `double`",
                                    model.name, field.name
                                ),
                                attr.span,
                            ));
                        }
                    }
                    DefaultValue::Uuid => {
                        if !matches!(field.field_type, FieldType::Uuid | FieldType::String(_)) {
                            self.diagnostics.push(Diagnostic::error(
                                "E0301",
                                format!(
                                    "field `{}.{}` has uuid default but its type is not `uuid` or `string`",
                                    model.name, field.name
                                ),
                                attr.span,
                            ));
                        }
                    }
                    DefaultValue::String(s) => {
                        if let FieldType::Custom(ref custom_name) = field.field_type {
                            if let Some(enum_sym) = self.symbols.resolve_enum(custom_name) {
                                if !enum_sym.variants.iter().any(|v| v == s) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E0301",
                                            format!("default value `{s}` is not a valid variant of enum `{custom_name}`"),
                                            attr.span,
                                        )
                                        .with_help(format!("allowed variants: {}", enum_sym.variants.join(", "))),
                                    );
                                }
                            }
                        } else if !matches!(
                            field.field_type,
                            FieldType::String(_)
                                | FieldType::Text
                                | FieldType::Uuid
                                | FieldType::Json
                        ) {
                            self.diagnostics.push(Diagnostic::error(
                                "E0301",
                                format!(
                                    "field `{}.{}` has string default but its type is not `string`, `text`, or `enum`",
                                    model.name, field.name
                                ),
                                attr.span,
                            ));
                        }
                    }
                    DefaultValue::Null => {
                        if !field.optional {
                            self.diagnostics.push(Diagnostic::error(
                                "E0301",
                                format!(
                                    "field `{}.{}` is not optional but has `@default(null)`",
                                    model.name, field.name
                                ),
                                attr.span,
                            ));
                        }
                    }
                },
                Attribute::Min(min_val) => {
                    if !matches!(
                        field.field_type,
                        FieldType::Int
                            | FieldType::BigInt
                            | FieldType::Decimal(_)
                            | FieldType::Double
                            | FieldType::String(_)
                            | FieldType::Text
                    ) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0304",
                                format!(
                                    "field `{}.{}` has `@min` constraint on incompatible type",
                                    model.name, field.name
                                ),
                                attr.span,
                            )
                            .with_help(
                                "`@min` constraint can only be used on numeric or string/text fields",
                            ),
                        );
                    } else if matches!(field.field_type, FieldType::String(_) | FieldType::Text)
                        && *min_val < 0
                    {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0304",
                                format!(
                                    "field `{}.{}` has negative `@min({})` on string/text type",
                                    model.name, field.name, min_val
                                ),
                                attr.span,
                            )
                            .with_help("string/text length `@min` must be non-negative"),
                        );
                    }
                }
                Attribute::Max(_) => {
                    if !matches!(
                        field.field_type,
                        FieldType::String(_)
                            | FieldType::Text
                            | FieldType::Int
                            | FieldType::BigInt
                            | FieldType::Decimal(_)
                            | FieldType::Double
                    ) {
                        self.diagnostics.push(Diagnostic::error(
                            "E0304",
                            format!(
                                "field `{}.{}` has `@max` constraint on incompatible type",
                                model.name, field.name
                            ),
                            attr.span,
                        ));
                    }
                }
                Attribute::Regex(_)
                    if !matches!(field.field_type, FieldType::String(_) | FieldType::Text) =>
                {
                    self.diagnostics.push(Diagnostic::error(
                        "E0304",
                        format!(
                            "field `{}.{}` has `@regex` validation on non-string type",
                            model.name, field.name
                        ),
                        attr.span,
                    ));
                }
                Attribute::Email
                    if !matches!(field.field_type, FieldType::String(_) | FieldType::Text) =>
                {
                    self.diagnostics.push(Diagnostic::error(
                        "E0304",
                        format!(
                            "field `{}.{}` has `@email` validation on non-string type",
                            model.name, field.name
                        ),
                        attr.span,
                    ));
                }
                Attribute::Scope(scope_name) => {
                    let scope_exists = self.ast.scopes.iter().any(|s| &s.name == scope_name);
                    if !scope_exists {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0306",
                                format!(
                                    "field `{}.{}` references undefined scope `{scope_name}`",
                                    model.name, field.name
                                ),
                                attr.span,
                            )
                            .with_help(format!(
                                "declare `scope {scope_name}` at the top of your schema"
                            )),
                        );
                    }
                }
                _ => {}
            }
        }
    }

    fn resolve_foreign_keys(&mut self) {
        for model in &self.ast.models {
            for field in &model.fields {
                for attr in &field.attributes {
                    if let Attribute::References(fk) = &attr.node {
                        let Some(target_model_sym) = self.symbols.resolve_model(&fk.target_model)
                        else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0201",
                                    format!(
                                        "cannot find model `{}` in this schema",
                                        fk.target_model
                                    ),
                                    attr.span,
                                )
                                .with_label(
                                    attr.span,
                                    format!("model `{}` does not exist", fk.target_model),
                                )
                                .with_note(format!("referenced by `{}.{}`", model.name, field.name))
                                .with_help(
                                    "ensure the referenced model is declared in schema.syathir",
                                ),
                            );
                            continue;
                        };

                        let Some(target_field_sym) = self
                            .symbols
                            .resolve_field(target_model_sym, &fk.target_field)
                        else {
                            let available: Vec<&str> =
                                target_model_sym.fields.keys().map(|s| s.as_str()).collect();
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0202",
                                    format!(
                                        "field `{}` does not exist in model `{}`",
                                        fk.target_field, fk.target_model
                                    ),
                                    attr.span,
                                )
                                .with_label(
                                    attr.span,
                                    format!(
                                        "field `{}` not found in model `{}`",
                                        fk.target_field, fk.target_model
                                    ),
                                )
                                .with_note(format!("referenced by `{}.{}`", model.name, field.name))
                                .with_help(format!(
                                    "available fields in `{}`: {}",
                                    fk.target_model,
                                    available.join(", ")
                                )),
                            );
                            continue;
                        };

                        if !are_types_compatible(&field.field_type, &target_field_sym.field_type) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0203",
                                    "incompatible foreign key type",
                                    attr.span,
                                )
                                .with_label(attr.span, format!("incompatible foreign key type (local: `{:?}`)", field.field_type))
                                .with_label(target_field_sym.span, format!("target `{}.{}` defined here with type `{:?}`", fk.target_model, fk.target_field, target_field_sym.field_type))
                                .with_note(format!(
                                    "local field `{}.{}` has type `{:?}`, but target `{}.{}` has type `{:?}`",
                                    model.name, field.name, field.field_type,
                                    fk.target_model, fk.target_field, target_field_sym.field_type
                                ))
                                .with_help(format!(
                                    "change `{}` type to match `{}.{}`",
                                    field.name, fk.target_model, fk.target_field
                                )),
                            );
                        }

                        if !target_field_sym.is_primary && !target_field_sym.is_unique {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0206",
                                    "target of foreign key reference must be a primary key or unique column",
                                    attr.span,
                                )
                                .with_label(
                                    attr.span,
                                    format!(
                                        "field `{}.{}` references non-unique column `{}.{}`",
                                        model.name, field.name, fk.target_model, fk.target_field
                                    ),
                                )
                                .with_label(
                                    target_field_sym.span,
                                    format!("target field `{}.{}` is not marked @id or @unique", fk.target_model, fk.target_field),
                                )
                                .with_help(format!(
                                    "add `@unique` to `{}.{}` or reference the primary key instead",
                                    fk.target_model, fk.target_field
                                )),
                            );
                        }
                    }
                }
            }
        }
    }

    fn build_ir(&self) -> ir::Schema {
        let ir_scopes = self
            .ast
            .scopes
            .iter()
            .map(|s| ir::Scope {
                name: s.name.clone(),
                parent: s.parent.clone(),
                span: s.span,
            })
            .collect();

        let ir_enums = self
            .ast
            .enums
            .iter()
            .map(|e| ir::Enum {
                name: e.name.clone(),
                variants: e.variants.clone(),
                span: e.span,
            })
            .collect();

        let mut ir_models = Vec::new();

        for (m_idx, ast_model) in self.ast.models.iter().enumerate() {
            let model_id = ModelId(m_idx);
            let mut ir_fields = Vec::new();
            let mut primary_key = None;

            let has_explicit_scope = ast_model.fields.iter().any(|f| f.scope().is_some());
            let auto_tenant_field: Option<&str> =
                if ast_model.is_tenant_scoped && !has_explicit_scope {
                    ["tenant_id", "org_id", "account_id"]
                        .into_iter()
                        .find(|&candidate| ast_model.fields.iter().any(|f| f.name == candidate))
                } else {
                    None
                };

            for (f_idx, ast_field) in ast_model.fields.iter().enumerate() {
                let field_id = FieldId(f_idx);
                let is_primary = ast_field.is_primary();
                if is_primary && primary_key.is_none() {
                    primary_key = Some(field_id);
                }

                let mut resolved_default = None;
                let mut resolved_fk = None;

                for attr in &ast_field.attributes {
                    match &attr.node {
                        Attribute::Default(def) => {
                            resolved_default = Some(match def {
                                DefaultValue::Integer(i) => ResolvedDefault::Integer(*i),
                                DefaultValue::Float(f) => ResolvedDefault::Float(*f),
                                DefaultValue::String(s) => ResolvedDefault::String(s.clone()),
                                DefaultValue::Boolean(b) => ResolvedDefault::Boolean(*b),
                                DefaultValue::Null => ResolvedDefault::Null,
                                DefaultValue::Now => ResolvedDefault::Now,
                                DefaultValue::Uuid => ResolvedDefault::Uuid,
                            });
                        }
                        Attribute::References(fk) => {
                            if let Some(target_model_sym) =
                                self.symbols.resolve_model(&fk.target_model)
                            {
                                if let Some(target_field_sym) = self
                                    .symbols
                                    .resolve_field(target_model_sym, &fk.target_field)
                                {
                                    resolved_fk = Some(ResolvedForeignKey {
                                        source_field_id: field_id,
                                        target_model_id: target_model_sym.id,
                                        target_model_name: target_model_sym.name.clone(),
                                        target_field_id: target_field_sym.id,
                                        target_field_name: target_field_sym.name.clone(),
                                        on_delete: fk.on_delete.clone(),
                                        span: attr.span,
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }

                let scope = ast_field.scope().map(|s| s.to_string()).or_else(|| {
                    if auto_tenant_field == Some(ast_field.name.as_str()) {
                        Some("tenant".to_string())
                    } else {
                        None
                    }
                });

                let ir_field = ir::Field {
                    id: field_id,
                    name: ast_field.name.clone(),
                    field_type: resolve_type(&ast_field.field_type, &self.symbols),
                    optional: ast_field.optional,
                    is_primary,
                    is_autoincrement: ast_field.is_autoincrement(),
                    is_unique: ast_field.is_unique(),
                    is_indexed: ast_field.is_indexed(),
                    scope,
                    min_val: ast_field.min_val(),
                    max_len: ast_field.max_length(),
                    is_email: ast_field
                        .attributes
                        .iter()
                        .any(|a| matches!(a.node, Attribute::Email)),
                    default_value: resolved_default,
                    foreign_key: resolved_fk,
                    check_expr: ast_field.check_expression().map(|s| s.to_string()),
                    regex_pattern: ast_field.regex_pattern().map(|s| s.to_string()),
                    span: ast_field.span,
                };

                ir_fields.push(ir_field);
            }

            ir_models.push(ir::Model {
                id: model_id,
                name: ast_model.name.clone(),
                fields: ir_fields,
                primary_key,
                primary_keys: ast_model.primary_keys.clone(),
                composite_uniques: ast_model.composite_uniques.clone(),
                composite_indexes: ast_model.composite_indexes.clone(),
                many_to_many: ast_model.many_to_many.clone(),
                is_tenant_scoped: ast_model.is_tenant_scoped,
                is_soft_deletes: ast_model.is_soft_deletes,
                has_timestamps: ast_model.has_timestamps,
                span: ast_model.span,
            });
        }

        ir::Schema {
            scopes: ir_scopes,
            enums: ir_enums,
            models: ir_models,
        }
    }
}

fn resolve_type(ast_type: &FieldType, symbols: &SymbolTable) -> ResolvedType {
    match ast_type {
        FieldType::Id => ResolvedType::Id,
        FieldType::String(len) => ResolvedType::String(*len),
        FieldType::Text => ResolvedType::Text,
        FieldType::Int => ResolvedType::Int,
        FieldType::BigInt => ResolvedType::BigInt,
        FieldType::Decimal(prec) => ResolvedType::Decimal(*prec),
        FieldType::Double => ResolvedType::Double,
        FieldType::Boolean => ResolvedType::Boolean,
        FieldType::DateTime => ResolvedType::DateTime,
        FieldType::Uuid => ResolvedType::Uuid,
        FieldType::Json => ResolvedType::Json,
        FieldType::Bytes => ResolvedType::Bytes,
        FieldType::Custom(name) => {
            let variants = symbols
                .resolve_enum(name)
                .map(|e| e.variants.clone())
                .unwrap_or_default();
            ResolvedType::Enum {
                name: name.clone(),
                variants,
            }
        }
    }
}

fn are_types_compatible(a: &FieldType, b: &FieldType) -> bool {
    match (a, b) {
        (FieldType::Id, FieldType::Id)
        | (FieldType::Id, FieldType::Int)
        | (FieldType::Int, FieldType::Id)
        | (FieldType::Int, FieldType::Int)
        | (FieldType::BigInt, FieldType::BigInt)
        | (FieldType::BigInt, FieldType::Int)
        | (FieldType::Int, FieldType::BigInt)
        | (FieldType::String(_), FieldType::String(_))
        | (FieldType::Text, FieldType::Text)
        | (FieldType::Text, FieldType::String(_))
        | (FieldType::String(_), FieldType::Text)
        | (FieldType::Decimal(_), FieldType::Decimal(_))
        | (FieldType::Double, FieldType::Double)
        | (FieldType::Boolean, FieldType::Boolean)
        | (FieldType::DateTime, FieldType::DateTime)
        | (FieldType::Uuid, FieldType::Uuid)
        | (FieldType::Json, FieldType::Json)
        | (FieldType::Bytes, FieldType::Bytes) => true,
        (FieldType::Custom(a_name), FieldType::Custom(b_name)) => a_name == b_name,
        _ => false,
    }
}

pub fn validate_schema(ast: &ast::Schema) -> Result<ir::Schema, Vec<Diagnostic>> {
    let resolver = SemanticResolver::new(ast);
    resolver.resolve_and_validate()
}
