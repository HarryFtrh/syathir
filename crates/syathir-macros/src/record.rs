use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{Data, DeriveInput, Fields, LitStr, Path};

use crate::{pascal_to_snake, pluralize_snake};

pub(crate) fn expand_record(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let mut orm_crate: Path = syn::parse_quote!(::syathir::orm);
    let mut table_override: Option<String> = None;
    let mut soft_delete_col: Option<String> = None;
    let mut created_at_col: Option<String> = None;
    let mut updated_at_col: Option<String> = None;

    for attr in &input.attrs {
        if attr.path().is_ident("table") {
            let lit: LitStr = attr.parse_args()?;
            table_override = Some(lit.value());
        } else if attr.path().is_ident("soft_delete") {
            if matches!(attr.meta, syn::Meta::Path(_)) {
                soft_delete_col = Some("deleted_at".to_string());
            } else {
                let lit: LitStr = attr.parse_args()?;
                soft_delete_col = Some(lit.value());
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
                        c = if lit.value().is_empty() { None } else { Some(lit.value()) };
                        Ok(())
                    } else if meta.path.is_ident("updated") {
                        let lit: LitStr = meta.value()?.parse()?;
                        u = if lit.value().is_empty() { None } else { Some(lit.value()) };
                        Ok(())
                    } else {
                        Err(meta.error("unsupported #[timestamps(...)] option; expected `created` or `updated`"))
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
        }
    }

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

    struct FieldInfo<'a> {
        ident: &'a syn::Ident,
        col_name: String,
        cast_type: Option<String>,
        is_pk: bool,
        pk_manual: bool,
        is_version: bool,
        skip: bool,
        skip_insert: bool,
        skip_update: bool,
    }

    let mut fields_info = Vec::new();
    let mut explicit_pk_idx: Option<usize> = None;
    let mut id_field_idx: Option<usize> = None;
    let mut version_field_idx: Option<usize> = None;

    for (idx, field) in named_fields.named.iter().enumerate() {
        let Some(ident) = &field.ident else {
            continue;
        };
        let mut col_name = ident.to_string();
        let mut cast_type: Option<String> = None;
        let mut is_pk = false;
        let mut pk_manual = false;
        let mut is_version = false;
        let mut skip = false;
        let mut skip_insert = false;
        let mut skip_update = false;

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
                col_name = lit.value();
            } else if attr.path().is_ident("cast") {
                let lit: LitStr = attr.parse_args()?;
                cast_type = Some(lit.value());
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

        fields_info.push(FieldInfo {
            ident,
            col_name,
            cast_type,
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
    fields_info[pk_idx].is_pk = true;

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

    let has_cast = fields_info.iter().any(|f| !f.skip && f.cast_type.is_some());
    let select_cols_const = if has_cast {
        let exprs: Vec<String> = fields_info
            .iter()
            .filter(|f| !f.skip)
            .map(|f| match &f.cast_type {
                Some(ty) => format!("{}::{} AS {}", f.col_name, ty, f.col_name),
                None => f.col_name.clone(),
            })
            .collect();
        quote! {
            const SELECT_COLS: &'static [&'static str] = &[#(#exprs),*];
        }
    } else {
        quote! {}
    };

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
    for f in &fields_info {
        if f.skip {
            continue;
        }
        let upper = f.ident.to_string().to_ascii_uppercase();
        let const_ident = syn::Ident::new(&format!("COL_{upper}"), f.ident.span());
        let col = &f.col_name;
        col_consts.push(quote! {
            #[allow(dead_code)]
            pub const #const_ident: &'static str = #col;
        });
    }

    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    Ok(quote! {
        impl #impl_generics #struct_ident #ty_generics #where_clause {
            #(#col_consts)*
        }

        impl #impl_generics #orm_crate::FromRow for #struct_ident #ty_generics #where_clause {
            fn from_row(row: &#orm_crate::Row) -> #orm_crate::OrmResult<Self> {
                <Self as #orm_crate::Record>::from_row(row)
            }
        }

        impl #impl_generics #orm_crate::Record for #struct_ident #ty_generics #where_clause {
            const TABLE: &'static str = #table_name;
            const PK: &'static str = #pk_col;
            #select_cols_const
            #soft_delete_const
            #created_at_const
            #updated_at_const
            #version_const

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
        let mut col_name = ident.to_string();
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
                    Err(meta.error("unsupported #[from_query_result(...)] attribute; expected `crate_path`"))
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
        let col = ident.to_string();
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

