use super::*;

impl SemanticResolver<'_> {
    pub(super) fn resolve_foreign_keys(&mut self) {
        for model in &self.ast.models {
            for field in &model.fields {
                self.resolve_field_foreign_keys(model, field);
            }
        }
    }

    fn resolve_field_foreign_keys(&mut self, model: &ModelDef, field: &FieldDef) {
        for attr in &field.attributes {
            let Attribute::References(fk) = &attr.node else {
                continue;
            };

            if let Some(ref action) = fk.on_delete {
                let norm = action.trim().to_ascii_uppercase();
                const VALID_ON_DELETE: &[&str] = &[
                    "CASCADE",
                    "SET NULL",
                    "SET DEFAULT",
                    "RESTRICT",
                    "NO ACTION",
                ];
                if !VALID_ON_DELETE.contains(&norm.as_str()) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0204",
                            format!(
                                "invalid `on_delete` action `{action}` on `{}.{}`",
                                model.name, field.name
                            ),
                            attr.span,
                        )
                        .with_label(attr.span, "unsupported SQL referential action")
                        .with_help(
                            "use one of: CASCADE, SET NULL, SET DEFAULT, RESTRICT, NO ACTION",
                        ),
                    );
                }
            }

            let Some(target_model_sym) = self.symbols.resolve_model(&fk.target_model) else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0201",
                        format!("cannot find model `{}` in this schema", fk.target_model),
                        attr.span,
                    )
                    .with_label(
                        attr.span,
                        format!("model `{}` does not exist", fk.target_model),
                    )
                    .with_note(format!("referenced by `{}.{}`", model.name, field.name))
                    .with_help("ensure the referenced model is declared in schema.syathir"),
                );
                continue;
            };

            let Some(target_field_sym) = self
                .symbols
                .resolve_field(target_model_sym, &fk.target_field)
            else {
                let available: Vec<&str> = target_model_sym
                    .fields
                    .keys()
                    .map(std::string::String::as_str)
                    .collect();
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
                    Diagnostic::error("E0203", "incompatible foreign key type", attr.span)
                        .with_label(
                            attr.span,
                            format!(
                                "incompatible foreign key type (local: `{:?}`)",
                                field.field_type
                            ),
                        )
                        .with_label(
                            target_field_sym.span,
                            format!(
                                "target `{}.{}` defined here with type `{:?}`",
                                fk.target_model, fk.target_field, target_field_sym.field_type
                            ),
                        )
                        .with_note(format!(
                            "local field `{}.{}` has type `{:?}`, but target `{}.{}` has type `{:?}`",
                            model.name,
                            field.name,
                            field.field_type,
                            fk.target_model,
                            fk.target_field,
                            target_field_sym.field_type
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
                        format!(
                            "target field `{}.{}` is not marked @id or @unique",
                            fk.target_model, fk.target_field
                        ),
                    )
                    .with_help(format!(
                        "add `@unique` to `{}.{}` or reference the primary key instead",
                        fk.target_model, fk.target_field
                    )),
                );
            }
        }
    }

    pub(super) fn build_ir(&self) -> ir::Schema {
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

        let ir_models = self
            .ast
            .models
            .iter()
            .enumerate()
            .map(|(m_idx, ast_model)| self.build_ir_model(m_idx, ast_model))
            .collect();

        ir::Schema {
            scopes: ir_scopes,
            enums: ir_enums,
            models: ir_models,
        }
    }

    fn build_ir_model(&self, m_idx: usize, ast_model: &ModelDef) -> ir::Model {
        let has_explicit_scope = ast_model.fields.iter().any(|f| f.scope().is_some());
        let auto_tenant_field = if ast_model.is_tenant_scoped && !has_explicit_scope {
            ["tenant_id", "org_id", "account_id"]
                .into_iter()
                .find(|&candidate| ast_model.fields.iter().any(|f| f.name == candidate))
        } else {
            None
        };

        let mut ir_fields = Vec::with_capacity(ast_model.fields.len());
        let mut primary_key = None;

        for (f_idx, ast_field) in ast_model.fields.iter().enumerate() {
            let ir_field = self.build_ir_field(f_idx, ast_field, auto_tenant_field);
            if ir_field.is_primary && primary_key.is_none() {
                primary_key = Some(ir_field.id);
            }
            ir_fields.push(ir_field);
        }

        ir::Model {
            id: ModelId(m_idx),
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
        }
    }

    fn build_ir_field(
        &self,
        f_idx: usize,
        ast_field: &FieldDef,
        auto_tenant_field: Option<&str>,
    ) -> ir::Field {
        let field_id = FieldId(f_idx);
        let (default_value, foreign_key) = self.resolve_field_default_and_fk(field_id, ast_field);
        let scope = ast_field
            .scope()
            .map(std::string::ToString::to_string)
            .or_else(|| {
                if auto_tenant_field == Some(ast_field.name.as_str()) {
                    Some("tenant".to_string())
                } else {
                    None
                }
            });

        ir::Field {
            id: field_id,
            name: ast_field.name.clone(),
            field_type: resolve_type(&ast_field.field_type, &self.symbols),
            optional: ast_field.optional,
            is_primary: ast_field.is_primary(),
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
            default_value,
            foreign_key,
            check_expr: ast_field
                .check_expression()
                .map(std::string::ToString::to_string),
            regex_pattern: ast_field
                .regex_pattern()
                .map(std::string::ToString::to_string),
            span: ast_field.span,
        }
    }

    fn resolve_field_default_and_fk(
        &self,
        field_id: FieldId,
        ast_field: &FieldDef,
    ) -> (Option<ResolvedDefault>, Option<ResolvedForeignKey>) {
        let mut resolved_default = None;
        let mut resolved_fk = None;

        for attr in &ast_field.attributes {
            match &attr.node {
                Attribute::Default(def) => {
                    resolved_default = Some(resolve_default_value(def));
                }
                Attribute::References(fk) => {
                    let Some(target_model_sym) = self.symbols.resolve_model(&fk.target_model)
                    else {
                        continue;
                    };
                    let Some(target_field_sym) = self
                        .symbols
                        .resolve_field(target_model_sym, &fk.target_field)
                    else {
                        continue;
                    };
                    let validated_on_delete = fk.on_delete.as_deref().and_then(|raw| {
                        let norm = raw.trim().to_ascii_uppercase();
                        matches!(
                            norm.as_str(),
                            "CASCADE" | "SET NULL" | "SET DEFAULT" | "RESTRICT" | "NO ACTION"
                        )
                        .then_some(norm)
                    });
                    resolved_fk = Some(ResolvedForeignKey {
                        source_field_id: field_id,
                        target_model_id: target_model_sym.id,
                        target_model_name: target_model_sym.name.clone(),
                        target_field_id: target_field_sym.id,
                        target_field_name: target_field_sym.name.clone(),
                        on_delete: validated_on_delete,
                        span: attr.span,
                    });
                }
                _ => {}
            }
        }

        (resolved_default, resolved_fk)
    }
}

fn resolve_default_value(def: &DefaultValue) -> ResolvedDefault {
    match def {
        DefaultValue::Integer(i) => ResolvedDefault::Integer(*i),
        DefaultValue::Float(f) => ResolvedDefault::Float(*f),
        DefaultValue::String(s) => ResolvedDefault::String(s.clone()),
        DefaultValue::Boolean(b) => ResolvedDefault::Boolean(*b),
        DefaultValue::Null => ResolvedDefault::Null,
        DefaultValue::Now => ResolvedDefault::Now,
        DefaultValue::Uuid => ResolvedDefault::Uuid,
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
        (
            FieldType::Id | FieldType::Int | FieldType::BigInt,
            FieldType::Id | FieldType::Int | FieldType::BigInt,
        )
        | (FieldType::String(_) | FieldType::Text, FieldType::String(_) | FieldType::Text)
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
