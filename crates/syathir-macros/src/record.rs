use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{Data, DeriveInput, Fields, LitStr, Path};

use crate::{pascal_to_snake, pluralize_snake};

fn is_valid_sql_ident(raw: &str) -> bool {
    let mut chars = raw.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_valid_sql_cast_type(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return false;
    }
    let mut i = 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'(' {
        i += 1;
        let d1_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == d1_start {
            return false;
        }
        if i < bytes.len() && bytes[i] == b',' {
            i += 1;
            let d2_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i == d2_start {
                return false;
            }
        }
        if i >= bytes.len() || bytes[i] != b')' {
            return false;
        }
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'[' {
        if i + 1 >= bytes.len() || bytes[i + 1] != b']' {
            return false;
        }
        i += 2;
    }
    i == bytes.len()
}

enum DerivedRelation {
    HasMany {
        name: String,
        table: String,
        fk: String,
        owner_col: Option<String>,
    },
    HasOne {
        name: String,
        table: String,
        fk: String,
        owner_col: Option<String>,
    },
    BelongsTo {
        name: String,
        table: String,
        fk: String,
        target_pk: String,
    },
}

struct RecordStructAttrs {
    orm_crate: Path,
    table_override: Option<String>,
    soft_delete_col: Option<String>,
    created_at_col: Option<String>,
    updated_at_col: Option<String>,
    relations: Vec<DerivedRelation>,
}

struct FieldInfo<'a> {
    ident: &'a syn::Ident,
    ty: &'a syn::Type,
    col_name: String,
    cast_type: Option<String>,
    scope_name: Option<String>,
    is_pk: bool,
    pk_manual: bool,
    is_version: bool,
    skip: bool,
    skip_insert: bool,
    skip_update: bool,
}

struct ParsedRecordFields<'a> {
    fields: Vec<FieldInfo<'a>>,
    pk_idx: usize,
    version_field_idx: Option<usize>,
}

fn parse_has_relation_attr(attr: &syn::Attribute, is_many: bool) -> syn::Result<DerivedRelation> {
    let mut rel_name: Option<String> = None;
    let mut target_table: Option<String> = None;
    let mut fk: Option<String> = None;
    let mut owner_col: Option<String> = None;
    attr.parse_nested_meta(|meta| {
        if meta.path.is_ident("name") {
            rel_name = Some(meta.value()?.parse::<LitStr>()?.value());
            Ok(())
        } else if meta.path.is_ident("table") {
            target_table = Some(meta.value()?.parse::<LitStr>()?.value());
            Ok(())
        } else if meta.path.is_ident("fk") {
            fk = Some(meta.value()?.parse::<LitStr>()?.value());
            Ok(())
        } else if meta.path.is_ident("owner_col") {
            owner_col = Some(meta.value()?.parse::<LitStr>()?.value());
            Ok(())
        } else {
            Err(meta.error("expected `name`, `table`, `fk`, or `owner_col`"))
        }
    })?;
    let name = rel_name.ok_or_else(|| {
        syn::Error::new_spanned(attr, "relation attribute requires `name = \"...\"`")
    })?;
    let table = target_table.unwrap_or_else(|| name.clone());
    let fk = fk.ok_or_else(|| {
        syn::Error::new_spanned(attr, "relation attribute requires `fk = \"...\"`")
    })?;
    if !is_valid_sql_ident(&table) {
        return Err(syn::Error::new_spanned(
            attr,
            format!("relation attribute `table` `{table}` must be a valid SQL identifier"),
        ));
    }
    if !is_valid_sql_ident(&fk) {
        return Err(syn::Error::new_spanned(
            attr,
            format!("relation attribute `fk` `{fk}` must be a valid SQL identifier"),
        ));
    }
    if let Some(ref col) = owner_col {
        if !is_valid_sql_ident(col) {
            return Err(syn::Error::new_spanned(
                attr,
                format!("relation attribute `owner_col` `{col}` must be a valid SQL identifier"),
            ));
        }
    }
    Ok(if is_many {
        DerivedRelation::HasMany {
            name,
            table,
            fk,
            owner_col,
        }
    } else {
        DerivedRelation::HasOne {
            name,
            table,
            fk,
            owner_col,
        }
    })
}

fn parse_belongs_to_attr(attr: &syn::Attribute) -> syn::Result<DerivedRelation> {
    let mut rel_name: Option<String> = None;
    let mut target_table: Option<String> = None;
    let mut fk: Option<String> = None;
    let mut target_pk = "id".to_string();
    attr.parse_nested_meta(|meta| {
        if meta.path.is_ident("name") {
            rel_name = Some(meta.value()?.parse::<LitStr>()?.value());
            Ok(())
        } else if meta.path.is_ident("table") {
            target_table = Some(meta.value()?.parse::<LitStr>()?.value());
            Ok(())
        } else if meta.path.is_ident("fk") {
            fk = Some(meta.value()?.parse::<LitStr>()?.value());
            Ok(())
        } else if meta.path.is_ident("target_pk") {
            target_pk = meta.value()?.parse::<LitStr>()?.value();
            Ok(())
        } else {
            Err(meta.error("expected `name`, `table`, `fk`, or `target_pk`"))
        }
    })?;
    let name = rel_name.ok_or_else(|| {
        syn::Error::new_spanned(attr, "#[belongs_to(...)] requires `name = \"...\"`")
    })?;
    let table = target_table.ok_or_else(|| {
        syn::Error::new_spanned(attr, "#[belongs_to(...)] requires `table = \"...\"`")
    })?;
    let fk = fk.ok_or_else(|| {
        syn::Error::new_spanned(attr, "#[belongs_to(...)] requires `fk = \"...\"`")
    })?;
    if !is_valid_sql_ident(&table) {
        return Err(syn::Error::new_spanned(
            attr,
            format!("#[belongs_to(...)] `table` `{table}` must be a valid SQL identifier"),
        ));
    }
    if !is_valid_sql_ident(&fk) {
        return Err(syn::Error::new_spanned(
            attr,
            format!("#[belongs_to(...)] `fk` `{fk}` must be a valid SQL identifier"),
        ));
    }
    if !is_valid_sql_ident(&target_pk) {
        return Err(syn::Error::new_spanned(
            attr,
            format!("#[belongs_to(...)] `target_pk` `{target_pk}` must be a valid SQL identifier"),
        ));
    }
    Ok(DerivedRelation::BelongsTo {
        name,
        table,
        fk,
        target_pk,
    })
}

fn parse_record_struct_attrs(attrs: &[syn::Attribute]) -> syn::Result<RecordStructAttrs> {
    let mut orm_crate: Path = syn::parse_quote!(::syathir::orm);
    let mut table_override: Option<String> = None;
    let mut soft_delete_col: Option<String> = None;
    let mut created_at_col: Option<String> = None;
    let mut updated_at_col: Option<String> = None;
    let mut relations: Vec<DerivedRelation> = Vec::new();

    for attr in attrs {
        if attr.path().is_ident("table") {
            let lit: LitStr = attr.parse_args()?;
            let raw_table = lit.value();
            if !is_valid_sql_ident(&raw_table) {
                return Err(syn::Error::new_spanned(
                    &lit,
                    "#[table(...)] must contain a valid SQL identifier (ASCII letters, digits, and `_`, not starting with a digit)",
                ));
            }
            table_override = Some(raw_table);
        } else if attr.path().is_ident("soft_delete") {
            if matches!(attr.meta, syn::Meta::Path(_)) {
                soft_delete_col = Some("deleted_at".to_string());
            } else {
                let lit: LitStr = attr.parse_args()?;
                let raw_col = lit.value();
                if !is_valid_sql_ident(&raw_col) {
                    return Err(syn::Error::new_spanned(
                        &lit,
                        "#[soft_delete(...)] must contain a valid SQL column identifier (ASCII letters, digits, and `_`, not starting with a digit)",
                    ));
                }
                soft_delete_col = Some(raw_col);
            }
        } else if attr.path().is_ident("timestamps") {
            if matches!(attr.meta, syn::Meta::Path(_)) {
                created_at_col = Some("created_at".to_string());
                updated_at_col = Some("updated_at".to_string());
            } else {
                let mut c = Some("created_at".to_string());
                let mut u = Some("updated_at".to_string());
                attr.parse_nested_meta(|meta| {
                    if meta.path.is_ident("created") {
                        let lit: LitStr = meta.value()?.parse()?;
                        let raw_col = lit.value();
                        if raw_col.is_empty() {
                            c = None;
                        } else if !is_valid_sql_ident(&raw_col) {
                            return Err(syn::Error::new_spanned(
                                &lit,
                                "#[timestamps(created = ...)] must contain a valid SQL column identifier or empty string",
                            ));
                        } else {
                            c = Some(raw_col);
                        }
                        Ok(())
                    } else if meta.path.is_ident("updated") {
                        let lit: LitStr = meta.value()?.parse()?;
                        let raw_col = lit.value();
                        if raw_col.is_empty() {
                            u = None;
                        } else if !is_valid_sql_ident(&raw_col) {
                            return Err(syn::Error::new_spanned(
                                &lit,
                                "#[timestamps(updated = ...)] must contain a valid SQL column identifier or empty string",
                            ));
                        } else {
                            u = Some(raw_col);
                        }
                        Ok(())
                    } else {
                        Err(meta.error(
                            "unsupported #[timestamps(...)] option; expected `created` or `updated`",
                        ))
                    }
                })?;
                created_at_col = c;
                updated_at_col = u;
            }
        } else if attr.path().is_ident("record") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("crate_path") {
                    let s: LitStr = meta.value()?.parse()?;
                    orm_crate = syn::parse_str::<Path>(&s.value())?;
                    Ok(())
                } else {
                    Err(meta.error("unsupported #[record(...)] attribute; expected `crate_path`"))
                }
            })?;
        } else if attr.path().is_ident("has_many") || attr.path().is_ident("has_one") {
            relations.push(parse_has_relation_attr(
                attr,
                attr.path().is_ident("has_many"),
            )?);
        } else if attr.path().is_ident("belongs_to") {
            relations.push(parse_belongs_to_attr(attr)?);
        }
    }

    Ok(RecordStructAttrs {
        orm_crate,
        table_override,
        soft_delete_col,
        created_at_col,
        updated_at_col,
        relations,
    })
}

fn parse_record_fields<'a>(
    named_fields: &'a syn::FieldsNamed,
    struct_ident: &syn::Ident,
) -> syn::Result<ParsedRecordFields<'a>> {
    let mut fields = Vec::new();
    let mut explicit_pk_idx: Option<usize> = None;
    let mut id_field_idx: Option<usize> = None;
    let mut version_field_idx: Option<usize> = None;

    for (idx, field) in named_fields.named.iter().enumerate() {
        let Some(ident) = &field.ident else {
            continue;
        };
        let raw_ident = ident.to_string();
        let mut col_name = raw_ident
            .strip_prefix("r#")
            .unwrap_or(&raw_ident)
            .to_string();
        let mut cast_type: Option<String> = None;
        let mut scope_name: Option<String> = None;
        let mut is_pk = false;
        let mut pk_manual = false;
        let mut is_version = false;
        let mut skip = false;
        let mut skip_insert = false;
        let mut skip_update = false;
        let mut infer_scope = false;

        for attr in &field.attrs {
            if attr.path().is_ident("pk") {
                is_pk = true;
                if !matches!(attr.meta, syn::Meta::Path(_)) {
                    attr.parse_nested_meta(|meta| {
                        if meta.path.is_ident("manual") {
                            pk_manual = true;
                            Ok(())
                        } else {
                            Err(meta.error("unsupported #[pk(...)] option; expected `manual`"))
                        }
                    })?;
                }
            } else if attr.path().is_ident("col") {
                let lit: LitStr = attr.parse_args()?;
                let raw_col = lit.value();
                if !is_valid_sql_ident(&raw_col) {
                    return Err(syn::Error::new_spanned(
                        &lit,
                        "#[col(...)] must contain a valid SQL column identifier (ASCII letters, digits, and `_`, not starting with a digit)",
                    ));
                }
                col_name = raw_col;
            } else if attr.path().is_ident("cast") {
                let lit: LitStr = attr.parse_args()?;
                let raw_cast = lit.value();
                if !is_valid_sql_cast_type(&raw_cast) {
                    return Err(syn::Error::new_spanned(
                        &lit,
                        "#[cast(...)] must match ^[A-Za-z_][A-Za-z0-9_]*(\\([0-9]+(,[0-9]+)?\\))?(\\[\\])?$",
                    ));
                }
                cast_type = Some(raw_cast);
            } else if attr.path().is_ident("tenant") {
                scope_name = Some("tenant".to_string());
                infer_scope = false;
            } else if attr.path().is_ident("scope") {
                if matches!(attr.meta, syn::Meta::Path(_)) {
                    infer_scope = true;
                } else {
                    let lit: LitStr = attr.parse_args()?;
                    scope_name = Some(lit.value());
                    infer_scope = false;
                }
            } else if attr.path().is_ident("version") {
                is_version = true;
            } else if attr.path().is_ident("skip") || attr.path().is_ident("transient") {
                skip = true;
            } else if attr.path().is_ident("skip_insert") {
                skip_insert = true;
            } else if attr.path().is_ident("skip_update") {
                skip_update = true;
            }
        }
        if infer_scope && scope_name.is_none() {
            let inferred = col_name
                .strip_suffix("_id")
                .unwrap_or(col_name.as_str())
                .to_string();
            scope_name = Some(inferred);
        }

        if is_version {
            if version_field_idx.is_some() {
                return Err(syn::Error::new_spanned(
                    ident,
                    "#[derive(Record)] supports only one #[version] field per struct",
                ));
            }
            version_field_idx = Some(idx);
        }

        if is_pk {
            if explicit_pk_idx.is_some() {
                return Err(syn::Error::new_spanned(
                    ident,
                    "#[derive(Record)] supports only one #[pk] field per struct",
                ));
            }
            explicit_pk_idx = Some(idx);
        }
        if ident == "id" && !skip {
            id_field_idx = Some(idx);
        }

        fields.push(FieldInfo {
            ident,
            ty: &field.ty,
            col_name,
            cast_type,
            scope_name,
            is_pk,
            pk_manual,
            is_version,
            skip,
            skip_insert,
            skip_update,
        });
    }

    let pk_idx = explicit_pk_idx.or(id_field_idx).ok_or_else(|| {
        syn::Error::new_spanned(
            struct_ident,
            "#[derive(Record)] requires a field marked #[pk] or a field named `id`",
        )
    })?;
    fields[pk_idx].is_pk = true;

    Ok(ParsedRecordFields {
        fields,
        pk_idx,
        version_field_idx,
    })
}

fn build_cast_select_tokens(
    fields_info: &[FieldInfo<'_>],
    orm_crate: &Path,
) -> (TokenStream2, TokenStream2) {
    if !fields_info.iter().any(|f| !f.skip && f.cast_type.is_some()) {
        return (quote! {}, quote! {});
    }

    let exprs: Vec<String> = fields_info
        .iter()
        .filter(|f| !f.skip)
        .map(|f| match &f.cast_type {
            Some(ty) => format!("{}::{} AS {}", f.col_name, ty, f.col_name),
            None => f.col_name.clone(),
        })
        .collect();
    let select_cols_const = quote! {
        const SELECT_COLS: &'static [&'static str] = &[#(#exprs),*];
    };

    let arms: Vec<proc_macro2::TokenStream> = fields_info
        .iter()
        .filter(|f| !f.skip)
        .map(|f| {
            let col = &f.col_name;
            match &f.cast_type {
                Some(ty) => {
                    let pg_expr = format!("{col}::{ty} AS {col}");
                    let ansi_ty: std::borrow::Cow<'_, str> =
                        if ty.eq_ignore_ascii_case("text") || ty.eq_ignore_ascii_case("varchar") {
                            std::borrow::Cow::Borrowed("CHAR")
                        } else if ty
                            .get(..8)
                            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("varchar("))
                        {
                            std::borrow::Cow::Owned(format!("CHAR{}", &ty[7..]))
                        } else {
                            std::borrow::Cow::Borrowed(ty.as_str())
                        };
                    let sqlite_expr = format!("CAST({col} AS {ty}) AS {col}");
                    let mysql_expr = format!("CAST({col} AS {ansi_ty}) AS {col}");
                    quote! {
                        match backend {
                            #orm_crate::Backend::Postgres => #pg_expr,
                            #orm_crate::Backend::MySql => #mysql_expr,
                            #orm_crate::Backend::Sqlite => #sqlite_expr,
                        }
                    }
                }
                None => quote! { #col },
            }
        })
        .collect();
    let select_cols_for_backend_fn = quote! {
        fn select_cols_for_backend(backend: #orm_crate::Backend) -> ::std::vec::Vec<&'static str> {
            ::std::vec![#(#arms),*]
        }
    };

    (select_cols_const, select_cols_for_backend_fn)
}

fn build_relation_calls(
    relations: &[DerivedRelation],
    table_name: &str,
    pk_col: &str,
    soft_delete_col: Option<&str>,
    scope_pairs: &[(&str, &str)],
) -> Vec<TokenStream2> {
    let mut rel_calls = Vec::new();
    for rel in relations {
        match rel {
            DerivedRelation::HasMany {
                name,
                table,
                fk,
                owner_col,
            } => {
                let owner = owner_col.as_deref().unwrap_or(pk_col);
                rel_calls.push(quote! {
                    schema = schema.has_many(#table_name, #name, #table, #fk, #owner);
                });
            }
            DerivedRelation::HasOne {
                name,
                table,
                fk,
                owner_col,
            } => {
                let owner = owner_col.as_deref().unwrap_or(pk_col);
                rel_calls.push(quote! {
                    schema = schema.has_one(#table_name, #name, #table, #fk, #owner);
                });
            }
            DerivedRelation::BelongsTo {
                name,
                table,
                fk,
                target_pk,
            } => {
                rel_calls.push(quote! {
                    schema = schema.belongs_to(#table_name, #name, #table, #fk, #target_pk);
                });
            }
        }
    }
    if let Some(del_col) = soft_delete_col {
        rel_calls.push(quote! {
            schema = schema.with_soft_delete(#table_name, #del_col);
        });
    }
    for (sname, scol) in scope_pairs {
        rel_calls.push(quote! {
            schema = schema.with_dynamic_scope(#table_name, #sname, #scol);
        });
    }
    rel_calls
}

pub(crate) fn expand_record(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let RecordStructAttrs {
        orm_crate,
        table_override,
        soft_delete_col,
        created_at_col,
        updated_at_col,
        relations,
    } = parse_record_struct_attrs(&input.attrs)?;

    let Data::Struct(data_struct) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(Record)] can only be derived for structs with named fields",
        ));
    };

    let Fields::Named(named_fields) = &data_struct.fields else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(Record)] requires named struct fields",
        ));
    };

    let struct_ident = &input.ident;
    let table_name = table_override
        .unwrap_or_else(|| pluralize_snake(&pascal_to_snake(&struct_ident.to_string())));

    let ParsedRecordFields {
        fields: fields_info,
        pk_idx,
        version_field_idx,
    } = parse_record_fields(named_fields, struct_ident)?;

    let pk_ident = fields_info[pk_idx].ident;
    let pk_col = &fields_info[pk_idx].col_name;

    let mut from_row_assigns = Vec::new();
    let mut insert_pairs = Vec::new();
    let mut update_pairs = Vec::new();

    for f in &fields_info {
        let ident = f.ident;
        let col = &f.col_name;
        if f.skip {
            from_row_assigns.push(quote! {
                #ident: ::core::default::Default::default()
            });
            continue;
        }
        from_row_assigns.push(quote! {
            #ident: #orm_crate::FromRowValue::from_row_col(row, #col)?
        });

        let include_in_insert = if f.skip_insert {
            false
        } else if f.is_pk {
            f.pk_manual
        } else {
            true
        };
        if include_in_insert {
            insert_pairs.push(quote! {
                (#col, #orm_crate::IntoParam::into_param(::core::clone::Clone::clone(&self.#ident)))
            });
        }

        if !f.is_pk && !f.skip_update && !f.is_version {
            update_pairs.push(quote! {
                (#col, #orm_crate::IntoParam::into_param(::core::clone::Clone::clone(&self.#ident)))
            });
        }
    }

    let (select_cols_const, select_cols_for_backend_fn) =
        build_cast_select_tokens(&fields_info, &orm_crate);

    let soft_delete_const = match &soft_delete_col {
        Some(col) => quote! {
            const SOFT_DELETE_COL: ::core::option::Option<&'static str> = ::core::option::Option::Some(#col);
        },
        None => quote! {},
    };
    let created_at_const = match &created_at_col {
        Some(col) => quote! {
            const CREATED_AT_COL: ::core::option::Option<&'static str> = ::core::option::Option::Some(#col);
        },
        None => quote! {},
    };
    let updated_at_const = match &updated_at_col {
        Some(col) => quote! {
            const UPDATED_AT_COL: ::core::option::Option<&'static str> = ::core::option::Option::Some(#col);
        },
        None => quote! {},
    };
    let (version_const, version_method) = match version_field_idx {
        Some(vidx) => {
            let vident = fields_info[vidx].ident;
            let vcol = &fields_info[vidx].col_name;
            (
                quote! {
                    const VERSION_COL: ::core::option::Option<&'static str> = ::core::option::Option::Some(#vcol);
                },
                quote! {
                    fn version_value(&self) -> ::core::option::Option<i64> {
                        ::core::option::Option::Some(self.#vident as i64)
                    }
                },
            )
        }
        None => (quote! {}, quote! {}),
    };

    let mut col_consts = Vec::new();
    let mut col_names_list = Vec::new();
    let mut scope_pairs = Vec::new();
    for f in &fields_info {
        if f.skip {
            continue;
        }
        let raw_ident = f.ident.to_string();
        let upper = raw_ident
            .strip_prefix("r#")
            .unwrap_or(&raw_ident)
            .to_ascii_uppercase();
        let const_ident = syn::Ident::new(&format!("COL_{upper}"), f.ident.span());
        let typed_ident = syn::Ident::new(&format!("C_{upper}"), f.ident.span());
        let col = &f.col_name;
        let ty = f.ty;
        col_names_list.push(col.as_str());
        col_consts.push(quote! {
            #[allow(dead_code)]
            pub const #const_ident: &'static str = #col;
            #[allow(dead_code)]
            pub const #typed_ident: #orm_crate::Column<Self, #ty> = #orm_crate::Column::new(#col);
        });
        if let Some(ref sname) = f.scope_name {
            scope_pairs.push((sname.as_str(), col.as_str()));
        }
    }
    col_consts.push(quote! {
        #[allow(dead_code)]
        pub const COLUMNS: &'static [&'static str] = &[#(#col_names_list),*];
    });

    let scope_cols_const = if scope_pairs.is_empty() {
        quote! {}
    } else {
        let entries = scope_pairs.iter().map(|(s, c)| quote! { (#s, #c) });
        quote! {
            const SCOPE_COLS: &'static [(&'static str, &'static str)] = &[#(#entries),*];
        }
    };

    let rel_calls = build_relation_calls(
        &relations,
        &table_name,
        pk_col,
        soft_delete_col.as_deref(),
        &scope_pairs,
    );

    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    Ok(quote! {
        impl #impl_generics #struct_ident #ty_generics #where_clause {
            #(#col_consts)*

            #[allow(dead_code)]
            pub fn register_relations(
                #[allow(unused_mut)] mut schema: #orm_crate::EagerSchema,
            ) -> #orm_crate::EagerSchema {
                #(#rel_calls)*
                schema
            }

            #[allow(dead_code)]
            pub fn eager_schema() -> #orm_crate::EagerSchema {
                Self::register_relations(#orm_crate::EagerSchema::new())
            }
        }

        impl #impl_generics #orm_crate::FromRow for #struct_ident #ty_generics #where_clause {
            fn from_row(row: &#orm_crate::Row) -> #orm_crate::OrmResult<Self> {
                <Self as #orm_crate::Record>::from_row(row)
            }
        }

        impl #impl_generics #orm_crate::Record for #struct_ident #ty_generics #where_clause {
            const TABLE: &'static str = #table_name;
            const PK: &'static str = #pk_col;
            const COLUMNS: &'static [&'static str] = &[#(#col_names_list),*];
            #select_cols_const
            #select_cols_for_backend_fn
            #soft_delete_const
            #created_at_const
            #updated_at_const
            #version_const
            #scope_cols_const

            fn from_row(row: &#orm_crate::Row) -> #orm_crate::OrmResult<Self> {
                ::core::result::Result::Ok(Self {
                    #(#from_row_assigns,)*
                })
            }

            fn pk_value(&self) -> #orm_crate::ParamValue {
                #orm_crate::IntoParam::into_param(::core::clone::Clone::clone(&self.#pk_ident))
            }

            #version_method

            fn insert_fields(&self) -> ::std::vec::Vec<(&'static str, #orm_crate::ParamValue)> {
                ::std::vec![
                    #(#insert_pairs,)*
                ]
            }

            fn update_fields(&self) -> ::std::vec::Vec<(&'static str, #orm_crate::ParamValue)> {
                ::std::vec![
                    #(#update_pairs,)*
                ]
            }
        }
    })
}

pub(crate) fn expand_from_row(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let mut orm_crate: Path = syn::parse_quote!(::syathir::orm);

    for attr in &input.attrs {
        if attr.path().is_ident("from_row") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("crate_path") {
                    let s: LitStr = meta.value()?.parse()?;
                    orm_crate = syn::parse_str::<Path>(&s.value())?;
                    Ok(())
                } else {
                    Err(meta.error("unsupported #[from_row(...)] attribute; expected `crate_path`"))
                }
            })?;
        }
    }

    let Data::Struct(data_struct) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(FromRow)] can only be derived for structs with named fields",
        ));
    };

    let Fields::Named(named_fields) = &data_struct.fields else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(FromRow)] requires named struct fields",
        ));
    };

    let mut assigns = Vec::new();
    for field in &named_fields.named {
        let Some(ident) = &field.ident else {
            continue;
        };
        let raw_ident = ident.to_string();
        let mut col_name = raw_ident
            .strip_prefix("r#")
            .unwrap_or(&raw_ident)
            .to_string();
        let mut skip = false;
        for attr in &field.attrs {
            if attr.path().is_ident("col") {
                let lit: LitStr = attr.parse_args()?;
                col_name = lit.value();
            } else if attr.path().is_ident("skip") || attr.path().is_ident("transient") {
                skip = true;
            }
        }
        if skip {
            assigns.push(quote! {
                #ident: ::core::default::Default::default()
            });
        } else {
            assigns.push(quote! {
                #ident: #orm_crate::FromRowValue::from_row_col(row, #col_name)?
            });
        }
    }

    let struct_ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    Ok(quote! {
        impl #impl_generics #orm_crate::FromRow for #struct_ident #ty_generics #where_clause {
            fn from_row(row: &#orm_crate::Row) -> #orm_crate::OrmResult<Self> {
                ::core::result::Result::Ok(Self {
                    #(#assigns,)*
                })
            }
        }
    })
}

pub(crate) fn expand_from_query_result(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let mut orm_crate: Path = syn::parse_quote!(::syathir::orm);

    for attr in &input.attrs {
        if attr.path().is_ident("from_query_result") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("crate_path") {
                    let s: LitStr = meta.value()?.parse()?;
                    orm_crate = syn::parse_str::<Path>(&s.value())?;
                    Ok(())
                } else {
                    Err(meta.error(
                        "unsupported #[from_query_result(...)] attribute; expected `crate_path`",
                    ))
                }
            })?;
        }
    }

    let Data::Struct(data_struct) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(FromQueryResult)] can only be derived for structs with named fields",
        ));
    };

    let Fields::Named(named_fields) = &data_struct.fields else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(FromQueryResult)] requires named struct fields",
        ));
    };

    let mut assigns = Vec::new();
    for field in &named_fields.named {
        let Some(ident) = &field.ident else {
            continue;
        };
        let raw_ident = ident.to_string();
        let col = raw_ident
            .strip_prefix("r#")
            .unwrap_or(&raw_ident)
            .to_string();
        assigns.push(quote! {
            #ident: res.try_get(pre, #col)?
        });
    }

    let struct_ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    Ok(quote! {
        impl #impl_generics #orm_crate::FromQueryResult for #struct_ident #ty_generics #where_clause {
            fn from_query_result(
                res: &#orm_crate::QueryResult,
                pre: &str,
            ) -> ::core::result::Result<Self, #orm_crate::DbErr> {
                ::core::result::Result::Ok(Self {
                    #(#assigns,)*
                })
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_record_rejects_invalid_sql_identifiers_on_table_soft_delete_and_timestamps() {
        let bad_table: DeriveInput = syn::parse_quote! {
            #[table("users; DROP TABLE users;--")]
            struct User {
                id: i64,
            }
        };
        assert!(expand_record(&bad_table).is_err());

        let bad_soft_delete: DeriveInput = syn::parse_quote! {
            #[table("users")]
            #[soft_delete("deleted_at OR 1=1")]
            struct User {
                id: i64,
            }
        };
        assert!(expand_record(&bad_soft_delete).is_err());

        let bad_ts_created: DeriveInput = syn::parse_quote! {
            #[table("users")]
            #[timestamps(created = "created_at; --")]
            struct User {
                id: i64,
            }
        };
        assert!(expand_record(&bad_ts_created).is_err());

        let bad_ts_updated: DeriveInput = syn::parse_quote! {
            #[table("users")]
            #[timestamps(updated = "1bad_col")]
            struct User {
                id: i64,
            }
        };
        assert!(expand_record(&bad_ts_updated).is_err());

        let valid_empty_ts: DeriveInput = syn::parse_quote! {
            #[table("audit_logs")]
            #[soft_delete("archived_at")]
            #[timestamps(created = "created_at", updated = "")]
            struct AuditLog {
                id: i64,
            }
        };
        assert!(expand_record(&valid_empty_ts).is_ok());
    }
}
