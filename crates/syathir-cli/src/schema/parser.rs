use super::ast::{
    Attribute, DefaultValue, EnumDef, FieldDef, FieldType, ForeignKeyRef, ModelDef, Position,
    Schema, ScopeDef, Span, Spanned,
};
use super::error::{Diagnostic, DiagnosticResult};
use super::lexer::{Lexer, Token, TokenKind};

pub struct Parser {
    tokens: Vec<Token>,
    cursor: usize,
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, cursor: 0 }
    }

    pub fn parse(mut self) -> DiagnosticResult<Schema> {
        let mut scopes = Vec::new();
        let mut enums = Vec::new();
        let mut models = Vec::new();

        while !self.is_eof() {
            if self.check(&TokenKind::Scope) {
                scopes.push(self.parse_scope()?);
            } else if self.check(&TokenKind::Enum) {
                enums.push(self.parse_enum()?);
            } else {
                models.push(self.parse_model()?);
            }
        }

        if models.iter().any(|m| m.is_tenant_scoped) && !scopes.iter().any(|s| s.name == "tenant") {
            scopes.push(ScopeDef {
                name: "tenant".to_string(),
                parent: None,
                span: Span::dummy(),
            });
        }

        Ok(Schema {
            scopes,
            enums,
            models,
        })
    }

    fn parse_scope(&mut self) -> DiagnosticResult<ScopeDef> {
        let start_tok = self.expect_token(TokenKind::Scope)?;
        let name = self.expect_ident()?;
        let mut parent = None;
        if self.match_token(&TokenKind::Parent) {
            parent = Some(self.expect_ident()?);
        }
        let end_pos = self.previous_position();
        let span = Span::new(start_tok.span.start, end_pos);

        Ok(ScopeDef { name, parent, span })
    }

    fn parse_enum(&mut self) -> DiagnosticResult<EnumDef> {
        let start_tok = self.expect_token(TokenKind::Enum)?;
        let name = self.expect_ident()?;
        self.expect_token(TokenKind::LBrace)?;

        let mut variants = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            let variant = self.expect_ident()?;
            variants.push(variant);
            self.match_token(&TokenKind::Comma);
        }

        let end_tok = self.expect_token(TokenKind::RBrace)?;
        let span = Span::new(start_tok.span.start, end_tok.span.end);

        Ok(EnumDef {
            name,
            variants,
            span,
        })
    }

    fn parse_model(&mut self) -> DiagnosticResult<ModelDef> {
        let start_tok = self.expect_token(TokenKind::Model)?;
        let name_tok = self.expect_ident()?;
        self.expect_token(TokenKind::LBrace)?;

        let mut fields = Vec::new();
        let mut primary_keys = Vec::new();
        let mut composite_uniques = Vec::new();
        let mut composite_indexes = Vec::new();
        let mut many_to_many = Vec::new();
        let mut is_tenant_scoped = false;
        let mut is_soft_deletes = false;
        let mut has_timestamps = false;

        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            if self.check(&TokenKind::At) {
                self.expect_token(TokenKind::At)?;
                let dir_name = self.expect_ident()?;
                let dir_span = self.previous_span();

                if dir_name.eq_ignore_ascii_case("tenant") {
                    is_tenant_scoped = true;
                    fields.push(FieldDef {
                        name: "tenant_id".to_string(),
                        field_type: FieldType::Id,
                        optional: false,
                        attributes: vec![
                            Spanned::new(Attribute::Scope("tenant".to_string()), dir_span),
                            Spanned::new(Attribute::Index, dir_span),
                        ],
                        span: dir_span,
                    });
                } else if dir_name.eq_ignore_ascii_case("timestamps") {
                    has_timestamps = true;
                    fields.push(FieldDef {
                        name: "created_at".to_string(),
                        field_type: FieldType::DateTime,
                        optional: false,
                        attributes: vec![Spanned::new(
                            Attribute::Default(DefaultValue::Now),
                            dir_span,
                        )],
                        span: dir_span,
                    });
                    fields.push(FieldDef {
                        name: "updated_at".to_string(),
                        field_type: FieldType::DateTime,
                        optional: false,
                        attributes: vec![Spanned::new(
                            Attribute::Default(DefaultValue::Now),
                            dir_span,
                        )],
                        span: dir_span,
                    });
                } else if dir_name.eq_ignore_ascii_case("soft_deletes")
                    || dir_name.eq_ignore_ascii_case("softdeletes")
                {
                    is_soft_deletes = true;
                    fields.push(FieldDef {
                        name: "deleted_at".to_string(),
                        field_type: FieldType::DateTime,
                        optional: true,
                        attributes: Vec::new(),
                        span: dir_span,
                    });
                } else if dir_name.eq_ignore_ascii_case("manytomany")
                    || dir_name.eq_ignore_ascii_case("many_to_many")
                {
                    self.expect_token(TokenKind::LParen)?;
                    let target_model = self.expect_ident()?;
                    let mut pivot_table = None;
                    if self.match_token(&TokenKind::Comma) {
                        let key = self.expect_ident()?;
                        if key.eq_ignore_ascii_case("pivot") || key.eq_ignore_ascii_case("through")
                        {
                            let _ = self.match_token(&TokenKind::Colon);
                            let _ = self.match_token(&TokenKind::Eq);
                            pivot_table = Some(self.expect_ident()?);
                        }
                    }
                    self.expect_token(TokenKind::RParen)?;
                    many_to_many.push(super::ast::ManyToManyDef {
                        target_model,
                        pivot_table,
                    });
                } else if dir_name.eq_ignore_ascii_case("morph")
                    || dir_name.eq_ignore_ascii_case("morphs")
                    || dir_name.eq_ignore_ascii_case("polymorphic")
                {
                    self.expect_token(TokenKind::LParen)?;
                    let morph_name = self.expect_ident()?;
                    self.expect_token(TokenKind::RParen)?;
                    let type_col = format!("{morph_name}_type");
                    let id_col = format!("{morph_name}_id");
                    fields.push(FieldDef {
                        name: id_col.clone(),
                        field_type: FieldType::Id,
                        optional: false,
                        attributes: Vec::new(),
                        span: dir_span,
                    });
                    fields.push(FieldDef {
                        name: type_col.clone(),
                        field_type: FieldType::String(None),
                        optional: false,
                        attributes: Vec::new(),
                        span: dir_span,
                    });
                    composite_indexes.push(vec![type_col, id_col]);
                } else {
                    self.expect_token(TokenKind::LParen)?;
                    let mut cols = Vec::new();
                    while !self.check(&TokenKind::RParen) && !self.is_eof() {
                        cols.push(self.expect_ident()?);
                        if !self.match_token(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect_token(TokenKind::RParen)?;
                    if dir_name.eq_ignore_ascii_case("unique") {
                        composite_uniques.push(cols);
                    } else if dir_name.eq_ignore_ascii_case("index") {
                        composite_indexes.push(cols);
                    } else if dir_name.eq_ignore_ascii_case("primary")
                        || dir_name.eq_ignore_ascii_case("id")
                    {
                        primary_keys = cols;
                    } else {
                        return Err(Diagnostic::error(
                            "E0001",
                            format!("Unknown model-level directive `@{dir_name}`"),
                            dir_span,
                        )
                        .with_help("supported model-level directives: @tenant, @timestamps, @soft_deletes, @primary(col1, col2), @unique(col1, col2), @index(col1, col2), @manyToMany(Model, pivot: Table)")
                        .boxed());
                    }
                }
            } else {
                fields.push(self.parse_field()?);
            }
        }

        if primary_keys.is_empty() {
            for f in &fields {
                if f.is_primary() {
                    primary_keys.push(f.name.clone());
                }
            }
        }

        let end_tok = self.expect_token(TokenKind::RBrace)?;
        let span = Span::new(start_tok.span.start, end_tok.span.end);

        Ok(ModelDef {
            name: name_tok,
            fields,
            primary_keys,
            composite_uniques,
            composite_indexes,
            many_to_many,
            is_tenant_scoped,
            is_soft_deletes,
            has_timestamps,
            span,
        })
    }

    fn parse_field(&mut self) -> DiagnosticResult<FieldDef> {
        let name_tok = self.peek().cloned().ok_or_else(|| {
            Diagnostic::error("E0001", "Expected field name, found EOF", Span::dummy()).boxed()
        })?;
        let name = self.expect_ident()?;
        let start_pos = name_tok.span.start;

        let is_shorthand_id = if name == "id" {
            if let Some(next_tok) = self.peek() {
                next_tok.span.start.line > start_pos.line || next_tok.kind == TokenKind::RBrace
            } else {
                true
            }
        } else {
            false
        };

        if is_shorthand_id {
            let span = name_tok.span;
            return Ok(FieldDef {
                name,
                field_type: FieldType::Id,
                optional: false,
                attributes: vec![
                    Spanned::new(Attribute::Primary, span),
                    Spanned::new(Attribute::Autoincrement, span),
                ],
                span,
            });
        }

        let field_type = self.parse_field_type()?;

        let mut optional = false;
        if self.match_token(&TokenKind::Question) {
            optional = true;
        }

        let mut attributes = Vec::new();
        while self.check(&TokenKind::At) && !self.is_model_directive() {
            attributes.push(self.parse_attribute()?);
        }

        let end_pos = attributes
            .last()
            .map(|a| a.span.end)
            .unwrap_or_else(|| self.previous_position());

        Ok(FieldDef {
            name,
            field_type,
            optional,
            attributes,
            span: Span::new(start_pos, end_pos),
        })
    }

    fn parse_field_type(&mut self) -> DiagnosticResult<FieldType> {
        let _tok = self.peek().cloned().ok_or_else(|| {
            Diagnostic::error("E0001", "Expected field type, found EOF", Span::dummy()).boxed()
        })?;

        let type_name = self.expect_ident()?;
        match type_name.to_ascii_lowercase().as_str() {
            "id" => Ok(FieldType::Id),
            "string" => {
                let mut len = None;
                if self.match_token(&TokenKind::LParen) {
                    let num_span = self.current_span();
                    let num = self.expect_number()?;
                    if num <= 0 {
                        return Err(Diagnostic::error(
                            "E0002",
                            "String length must be a positive integer",
                            num_span,
                        )
                        .boxed());
                    }
                    let u = usize::try_from(num).map_err(|_| {
                        Diagnostic::error("E0002", "String length out of range", num_span).boxed()
                    })?;
                    self.expect_token(TokenKind::RParen)?;
                    len = Some(u);
                }
                Ok(FieldType::String(len))
            }
            "text" => Ok(FieldType::Text),
            "int" | "integer" => Ok(FieldType::Int),
            "bigint" | "biginteger" => Ok(FieldType::BigInt),
            "decimal" => {
                let mut precision = None;
                if self.match_token(&TokenKind::LParen) {
                    let p_span = self.current_span();
                    let p_raw = self.expect_number()?;
                    let p = u8::try_from(p_raw).ok().filter(|&v| v > 0).ok_or_else(|| {
                        Diagnostic::error(
                            "E0002",
                            "Decimal precision must be between 1 and 255",
                            p_span,
                        )
                        .boxed()
                    })?;
                    self.expect_token(TokenKind::Comma)?;
                    let s_span = self.current_span();
                    let s_raw = self.expect_number()?;
                    let s = u8::try_from(s_raw)
                        .ok()
                        .filter(|&v| v <= p)
                        .ok_or_else(|| {
                            Diagnostic::error(
                                "E0002",
                                "Decimal scale must be between 0 and precision",
                                s_span,
                            )
                            .boxed()
                        })?;
                    self.expect_token(TokenKind::RParen)?;
                    precision = Some((p, s));
                }
                Ok(FieldType::Decimal(precision))
            }
            "float" => {
                if self.match_token(&TokenKind::LParen) {
                    let p_span = self.current_span();
                    let p_raw = self.expect_number()?;
                    let p = u8::try_from(p_raw).ok().filter(|&v| v > 0).ok_or_else(|| {
                        Diagnostic::error(
                            "E0002",
                            "Float precision must be between 1 and 255",
                            p_span,
                        )
                        .boxed()
                    })?;
                    self.expect_token(TokenKind::Comma)?;
                    let s_span = self.current_span();
                    let s_raw = self.expect_number()?;
                    let s = u8::try_from(s_raw)
                        .ok()
                        .filter(|&v| v <= p)
                        .ok_or_else(|| {
                            Diagnostic::error(
                                "E0002",
                                "Float scale must be between 0 and precision",
                                s_span,
                            )
                            .boxed()
                        })?;
                    self.expect_token(TokenKind::RParen)?;
                    Ok(FieldType::Decimal(Some((p, s))))
                } else {
                    Ok(FieldType::Double)
                }
            }
            "double" => Ok(FieldType::Double),
            "bool" | "boolean" => Ok(FieldType::Boolean),
            "datetime" | "timestamp" => Ok(FieldType::DateTime),
            "uuid" => Ok(FieldType::Uuid),
            "json" | "jsonb" => Ok(FieldType::Json),
            "bytes" | "blob" | "binary" => Ok(FieldType::Bytes),
            _ => Ok(FieldType::Custom(type_name)),
        }
    }

    fn parse_attribute(&mut self) -> DiagnosticResult<Spanned<Attribute>> {
        let at_tok = self.expect_token(TokenKind::At)?;
        let attr_ident_tok = self.peek().cloned().ok_or_else(|| {
            Diagnostic::error("E0001", "Expected attribute name after `@`", at_tok.span).boxed()
        })?;
        let attr_name = self.expect_ident()?;
        let attr_name_lower = attr_name.to_ascii_lowercase();

        let (node, end_pos) = match attr_name_lower.as_str() {
            "primary" => (Attribute::Primary, self.previous_position()),
            "autoincrement" => (Attribute::Autoincrement, self.previous_position()),
            "unique" => (Attribute::Unique, self.previous_position()),
            "index" => (Attribute::Index, self.previous_position()),
            "email" => (Attribute::Email, self.previous_position()),
            "scope" => {
                self.expect_token(TokenKind::LParen)?;
                let scope_name = self.expect_ident()?;
                let rparen = self.expect_token(TokenKind::RParen)?;
                (Attribute::Scope(scope_name), rparen.span.end)
            }
            "min" => {
                self.expect_token(TokenKind::LParen)?;
                let val = self.expect_number()?;
                let rparen = self.expect_token(TokenKind::RParen)?;
                (Attribute::Min(val), rparen.span.end)
            }
            "max" => {
                self.expect_token(TokenKind::LParen)?;
                let val_span = self.current_span();
                let val = self.expect_number()?;
                let max_val = usize::try_from(val).map_err(|_| {
                    Diagnostic::error(
                        "E0002",
                        "@max value must be a non-negative integer",
                        val_span,
                    )
                    .boxed()
                })?;
                let rparen = self.expect_token(TokenKind::RParen)?;
                (Attribute::Max(max_val), rparen.span.end)
            }
            "default" => {
                self.expect_token(TokenKind::LParen)?;
                let val = self.parse_default_value()?;
                let rparen = self.expect_token(TokenKind::RParen)?;
                (Attribute::Default(val), rparen.span.end)
            }
            "check" => {
                self.expect_token(TokenKind::LParen)?;
                let is_single_string = matches!(
                    (
                        self.tokens.get(self.cursor).map(|t| &t.kind),
                        self.tokens.get(self.cursor + 1).map(|t| &t.kind),
                    ),
                    (Some(TokenKind::StringLit(_)), Some(TokenKind::RParen))
                );
                if is_single_string {
                    let expr = match self.advance().map(|t| &t.kind) {
                        Some(TokenKind::StringLit(s)) => s.clone(),
                        _ => String::new(),
                    };
                    let rparen = self.expect_token(TokenKind::RParen)?;
                    (Attribute::Check(expr), rparen.span.end)
                } else {
                    let mut depth = 1usize;
                    let mut expr = String::new();
                    let mut prev_end: Option<usize> = None;
                    let mut end_pos = self.previous_position();

                    while !self.is_eof() {
                        let Some(tok) = self.peek().cloned() else {
                            break;
                        };
                        if tok.kind == TokenKind::LParen {
                            depth += 1;
                        } else if tok.kind == TokenKind::RParen {
                            depth -= 1;
                            if depth == 0 {
                                let rparen = self.expect_token(TokenKind::RParen)?;
                                end_pos = rparen.span.end;
                                break;
                            }
                        }

                        self.advance();
                        if let Some(pe) = prev_end {
                            if tok.span.start.offset > pe {
                                expr.push(' ');
                            }
                        }
                        prev_end = Some(tok.span.end.offset);
                        match &tok.kind {
                            TokenKind::Model => expr.push_str("model"),
                            TokenKind::Enum => expr.push_str("enum"),
                            TokenKind::Scope => expr.push_str("scope"),
                            TokenKind::Parent => expr.push_str("parent"),
                            TokenKind::Ident(s) => expr.push_str(s),
                            TokenKind::At => expr.push('@'),
                            TokenKind::LParen => expr.push('('),
                            TokenKind::RParen => expr.push(')'),
                            TokenKind::LBrace => expr.push('{'),
                            TokenKind::RBrace => expr.push('}'),
                            TokenKind::Comma => expr.push(','),
                            TokenKind::Dot => expr.push('.'),
                            TokenKind::Question => expr.push('?'),
                            TokenKind::Colon => expr.push(':'),
                            TokenKind::Eq => expr.push('='),
                            TokenKind::Op(op) => expr.push_str(op),
                            TokenKind::Number(n) => expr.push_str(&n.to_string()),
                            TokenKind::FloatNumber(f) => expr.push_str(&f.to_string()),
                            TokenKind::StringLit(s) => {
                                expr.push('\'');
                                expr.push_str(&s.replace('\'', "''"));
                                expr.push('\'');
                            }
                            TokenKind::Eof => break,
                        }
                    }

                    if depth != 0 {
                        return Err(Diagnostic::error(
                            "E0001",
                            "Unclosed `@check(...)` expression",
                            at_tok.span,
                        )
                        .boxed());
                    }
                    if expr.trim().is_empty() {
                        return Err(Diagnostic::error(
                            "E0001",
                            "Empty `@check(...)` expression",
                            at_tok.span,
                        )
                        .boxed());
                    }
                    (Attribute::Check(expr), end_pos)
                }
            }
            "regex" | "pattern" => {
                self.expect_token(TokenKind::LParen)?;
                let pat = match self.peek().map(|t| &t.kind) {
                    Some(TokenKind::StringLit(s)) => {
                        let s = s.clone();
                        self.advance();
                        s
                    }
                    _ => self.expect_ident()?,
                };
                let rparen = self.expect_token(TokenKind::RParen)?;
                (Attribute::Regex(pat), rparen.span.end)
            }
            "references" | "relation" => {
                self.expect_token(TokenKind::LParen)?;
                let target_model = self.expect_ident()?;
                let target_field = if self.match_token(&TokenKind::Dot) {
                    self.expect_ident()?
                } else {
                    "id".to_string()
                };

                let mut on_delete = None;
                if self.match_token(&TokenKind::Comma) {
                    let opt_key = self.expect_ident()?;
                    if opt_key == "on_delete" {
                        self.expect_token(TokenKind::Eq)?;
                        let action = match self.advance().map(|t| t.kind.clone()) {
                            Some(TokenKind::StringLit(s)) => s,
                            Some(TokenKind::Ident(s)) => s,
                            _ => {
                                return Err(Diagnostic::error(
                                    "E0001",
                                    "Expected string or identifier for `on_delete` value",
                                    self.previous_span(),
                                )
                                .boxed())
                            }
                        };
                        on_delete = Some(action);
                    }
                }
                let rparen = self.expect_token(TokenKind::RParen)?;
                (
                    Attribute::References(ForeignKeyRef {
                        target_model,
                        target_field,
                        on_delete,
                    }),
                    rparen.span.end,
                )
            }
            unknown => {
                return Err(Diagnostic::error(
                    "E0001",
                    format!("Unknown attribute `@{unknown}`"),
                    Span::new(at_tok.span.start, attr_ident_tok.span.end),
                )
                .boxed());
            }
        };

        let span = Span::new(at_tok.span.start, end_pos);
        Ok(Spanned::new(node, span))
    }

    fn parse_default_value(&mut self) -> DiagnosticResult<DefaultValue> {
        let tok = self.peek().cloned().ok_or_else(|| {
            Diagnostic::error(
                "E0001",
                "Expected default value inside `@default(...)`",
                Span::dummy(),
            )
            .boxed()
        })?;

        match tok.kind {
            TokenKind::Number(n) => {
                self.advance();
                Ok(DefaultValue::Integer(n))
            }
            TokenKind::FloatNumber(f) => {
                self.advance();
                Ok(DefaultValue::Float(f))
            }
            TokenKind::StringLit(s) => {
                self.advance();
                Ok(DefaultValue::String(s))
            }
            TokenKind::Ident(s) => {
                self.advance();
                match s.as_str() {
                    "true" => Ok(DefaultValue::Boolean(true)),
                    "false" => Ok(DefaultValue::Boolean(false)),
                    "null" => Ok(DefaultValue::Null),
                    "now" => Ok(DefaultValue::Now),
                    "uuid" => Ok(DefaultValue::Uuid),
                    other => Ok(DefaultValue::String(other.to_string())),
                }
            }
            _ => Err(
                Diagnostic::error("E0001", "Invalid default value expression", tok.span).boxed(),
            ),
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.cursor)
    }

    fn advance(&mut self) -> Option<&Token> {
        if self.cursor < self.tokens.len() {
            let tok = &self.tokens[self.cursor];
            self.cursor += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn check(&self, kind: &TokenKind) -> bool {
        if let Some(tok) = self.peek() {
            match (&tok.kind, kind) {
                (TokenKind::Model, TokenKind::Model) => true,
                (TokenKind::Enum, TokenKind::Enum) => true,
                (TokenKind::Scope, TokenKind::Scope) => true,
                (TokenKind::Parent, TokenKind::Parent) => true,
                (TokenKind::Ident(a), TokenKind::Ident(b)) => a == b,
                (TokenKind::At, TokenKind::At) => true,
                (TokenKind::LParen, TokenKind::LParen) => true,
                (TokenKind::RParen, TokenKind::RParen) => true,
                (TokenKind::LBrace, TokenKind::LBrace) => true,
                (TokenKind::RBrace, TokenKind::RBrace) => true,
                (TokenKind::Comma, TokenKind::Comma) => true,
                (TokenKind::Dot, TokenKind::Dot) => true,
                (TokenKind::Question, TokenKind::Question) => true,
                (TokenKind::Colon, TokenKind::Colon) => true,
                (TokenKind::Eq, TokenKind::Eq) => true,
                (TokenKind::Op(a), TokenKind::Op(b)) => a == b,
                (TokenKind::Number(_), TokenKind::Number(_)) => true,
                (TokenKind::FloatNumber(_), TokenKind::FloatNumber(_)) => true,
                (TokenKind::StringLit(_), TokenKind::StringLit(_)) => true,
                (TokenKind::Eof, TokenKind::Eof) => true,
                _ => false,
            }
        } else {
            false
        }
    }

    fn is_model_directive(&self) -> bool {
        if self.check(&TokenKind::At) {
            if let Some(tok1) = self.tokens.get(self.cursor + 1) {
                if let TokenKind::Ident(ref name) = tok1.kind {
                    if name.eq_ignore_ascii_case("tenant")
                        || name.eq_ignore_ascii_case("timestamps")
                        || name.eq_ignore_ascii_case("soft_deletes")
                        || name.eq_ignore_ascii_case("softdeletes")
                    {
                        return true;
                    }
                    if name.eq_ignore_ascii_case("unique")
                        || name.eq_ignore_ascii_case("index")
                        || name.eq_ignore_ascii_case("primary")
                        || name.eq_ignore_ascii_case("id")
                        || name.eq_ignore_ascii_case("manytomany")
                        || name.eq_ignore_ascii_case("many_to_many")
                        || name.eq_ignore_ascii_case("morph")
                        || name.eq_ignore_ascii_case("morphs")
                        || name.eq_ignore_ascii_case("polymorphic")
                    {
                        if let Some(tok2) = self.tokens.get(self.cursor + 2) {
                            return tok2.kind == TokenKind::LParen;
                        }
                    }
                }
            }
        }
        false
    }

    fn match_token(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn current_span(&self) -> Span {
        self.peek().map(|t| t.span).unwrap_or_else(Span::dummy)
    }

    fn expect_token(&mut self, kind: TokenKind) -> DiagnosticResult<Token> {
        if self.check(&kind) {
            if let Some(advanced) = self.advance() {
                return Ok(advanced.clone());
            }
        }
        if let Some(tok) = self.peek() {
            let tok_kind = tok.kind.clone();
            let tok_span = tok.span;
            Err(Diagnostic::error(
                "E0001",
                format!("Expected `{:?}`, found `{:?}`", kind, tok_kind),
                tok_span,
            )
            .boxed())
        } else {
            Err(Diagnostic::error(
                "E0001",
                format!("Expected `{:?}`, reached end of file", kind),
                Span::dummy(),
            )
            .boxed())
        }
    }

    fn expect_ident(&mut self) -> DiagnosticResult<String> {
        if let Some(tok) = self.peek() {
            match &tok.kind {
                TokenKind::Ident(s) => {
                    let val = s.clone();
                    self.advance();
                    Ok(val)
                }
                TokenKind::Model => {
                    self.advance();
                    Ok("model".to_string())
                }
                TokenKind::Enum => {
                    self.advance();
                    Ok("enum".to_string())
                }
                TokenKind::Scope => {
                    self.advance();
                    Ok("scope".to_string())
                }
                TokenKind::Parent => {
                    self.advance();
                    Ok("parent".to_string())
                }
                _ => Err(Diagnostic::error(
                    "E0001",
                    format!("Expected identifier, found `{:?}`", tok.kind),
                    tok.span,
                )
                .boxed()),
            }
        } else {
            Err(Diagnostic::error(
                "E0001",
                "Expected identifier, reached end of file",
                Span::dummy(),
            )
            .boxed())
        }
    }

    fn expect_number(&mut self) -> DiagnosticResult<i64> {
        if let Some(tok) = self.peek() {
            if let TokenKind::Number(n) = tok.kind {
                self.advance();
                Ok(n)
            } else {
                Err(Diagnostic::error(
                    "E0001",
                    format!("Expected number, found `{:?}`", tok.kind),
                    tok.span,
                )
                .boxed())
            }
        } else {
            Err(Diagnostic::error(
                "E0001",
                "Expected number, reached end of file",
                Span::dummy(),
            )
            .boxed())
        }
    }

    fn is_eof(&self) -> bool {
        if let Some(tok) = self.peek() {
            tok.kind == TokenKind::Eof
        } else {
            true
        }
    }

    fn previous_position(&self) -> Position {
        if self.cursor > 0 && self.cursor <= self.tokens.len() {
            self.tokens[self.cursor - 1].span.end
        } else {
            Position::new(1, 1, 0)
        }
    }

    fn previous_span(&self) -> Span {
        if self.cursor > 0 && self.cursor <= self.tokens.len() {
            self.tokens[self.cursor - 1].span
        } else {
            Span::dummy()
        }
    }
}

pub fn parse_str(source: &str) -> DiagnosticResult<Schema> {
    let mut lexer = Lexer::new(source);
    let tokens = lexer.tokenize()?;
    let parser = Parser::new(tokens);
    parser.parse()
}
