use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{Attribute, Data, DeriveInput, Fields, LitStr, Path, Type};

pub(crate) fn rust_type_to_json_schema(ty: &Type, serde_json_crate: &Path) -> (bool, TokenStream2) {
    if let Type::Path(tp) = ty {
        if let Some(seg) = tp.path.segments.last() {
            let ident = seg.ident.to_string();
            if ident == "Option" {
                if let syn::PathArguments::AngleBracketed(args) = &seg.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                        let (_, inner_schema) = rust_type_to_json_schema(inner, serde_json_crate);
                        return (
                            true,
                            quote!({
                                let mut __s = #inner_schema;
                                let __needs_any_of = if let ::core::option::Option::Some(__obj) = __s.as_object_mut() {
                                    if let ::core::option::Option::Some(#serde_json_crate::Value::String(__t)) =
                                        __obj.get("type").cloned()
                                    {
                                        __obj.insert(
                                            "type".to_string(),
                                            #serde_json_crate::json!([__t, "null"]),
                                        );
                                        false
                                    } else {
                                        true
                                    }
                                } else {
                                    false
                                };
                                if __needs_any_of {
                                    #serde_json_crate::json!({
                                        "anyOf": [__s, { "type": "null" }]
                                    })
                                } else {
                                    __s
                                }
                            }),
                        );
                    }
                }
                return (
                    true,
                    quote!(#serde_json_crate::json!({ "type": ["string", "null"] })),
                );
            }
            if ident == "Vec" {
                if let syn::PathArguments::AngleBracketed(args) = &seg.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                        let (_, item_schema) = rust_type_to_json_schema(inner, serde_json_crate);
                        return (
                            false,
                            quote!(
                                #serde_json_crate::json!({ "type": "array", "items": #item_schema })
                            ),
                        );
                    }
                }
                return (false, quote!(#serde_json_crate::json!({ "type": "array" })));
            }
            let schema = match ident.as_str() {
                "String" | "str" | "Decimal" => {
                    quote!(#serde_json_crate::json!({ "type": "string" }))
                }
                "Uuid" => {
                    quote!(
                        #serde_json_crate::json!({ "type": "string", "format": "uuid" })
                    )
                }
                "DateTime" | "NaiveDateTime" => {
                    quote!(
                        #serde_json_crate::json!({ "type": "string", "format": "date-time" })
                    )
                }
                "NaiveDate" => {
                    quote!(
                        #serde_json_crate::json!({ "type": "string", "format": "date" })
                    )
                }
                "i8" | "i16" | "i32" | "i64" | "isize" | "u8" | "u16" | "u32" | "u64" | "usize" => {
                    quote!(#serde_json_crate::json!({ "type": "integer" }))
                }
                "f32" | "f64" => {
                    quote!(#serde_json_crate::json!({ "type": "number" }))
                }
                "bool" => {
                    quote!(#serde_json_crate::json!({ "type": "boolean" }))
                }
                _ => quote!(#serde_json_crate::json!({ "type": "object" })),
            };
            return (false, schema);
        }
    }
    (
        false,
        quote!(#serde_json_crate::json!({ "type": "object" })),
    )
}

fn parse_serde_field_attrs(attrs: &[Attribute]) -> (bool, Option<String>) {
    let mut skip = false;
    let mut rename: Option<String> = None;

    for attr in attrs {
        if !attr.path().is_ident("serde") {
            continue;
        }
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip") {
                skip = true;
            } else if meta.path.is_ident("rename") {
                if meta.input.peek(syn::Token![=]) {
                    if let Ok(lit) = meta
                        .value()
                        .and_then(syn::parse::ParseBuffer::parse::<LitStr>)
                    {
                        rename = Some(lit.value());
                    }
                } else if meta.input.peek(syn::token::Paren) {
                    let _ = meta.parse_nested_meta(|nested| {
                        if nested.path.is_ident("serialize") {
                            if let Ok(lit) = nested
                                .value()
                                .and_then(syn::parse::ParseBuffer::parse::<LitStr>)
                            {
                                rename = Some(lit.value());
                            }
                        } else if nested.input.peek(syn::Token![=]) {
                            let _ = nested
                                .value()
                                .and_then(syn::parse::ParseBuffer::parse::<syn::Expr>);
                        }
                        Ok(())
                    });
                }
            } else if meta.input.peek(syn::Token![=]) {
                let _ = meta
                    .value()
                    .and_then(syn::parse::ParseBuffer::parse::<syn::Expr>);
            } else if meta.input.peek(syn::token::Paren) {
                let _content;
                syn::parenthesized!(_content in meta.input);
            }
            Ok(())
        });
    }

    (skip, rename)
}

fn parse_serde_rename_all(attrs: &[Attribute]) -> Option<String> {
    let mut rename_all: Option<String> = None;

    for attr in attrs {
        if !attr.path().is_ident("serde") {
            continue;
        }
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename_all") {
                if meta.input.peek(syn::Token![=]) {
                    if let Ok(lit) = meta
                        .value()
                        .and_then(syn::parse::ParseBuffer::parse::<LitStr>)
                    {
                        rename_all = Some(lit.value());
                    }
                } else if meta.input.peek(syn::token::Paren) {
                    let _ = meta.parse_nested_meta(|nested| {
                        if nested.path.is_ident("serialize") {
                            if let Ok(lit) = nested
                                .value()
                                .and_then(syn::parse::ParseBuffer::parse::<LitStr>)
                            {
                                rename_all = Some(lit.value());
                            }
                        } else if nested.input.peek(syn::Token![=]) {
                            let _ = nested
                                .value()
                                .and_then(syn::parse::ParseBuffer::parse::<syn::Expr>);
                        }
                        Ok(())
                    });
                }
            } else if meta.input.peek(syn::Token![=]) {
                let _ = meta
                    .value()
                    .and_then(syn::parse::ParseBuffer::parse::<syn::Expr>);
            } else if meta.input.peek(syn::token::Paren) {
                let _content;
                syn::parenthesized!(_content in meta.input);
            }
            Ok(())
        });
    }

    rename_all
}

pub(crate) fn apply_serde_rename_all(name: &str, rule: &str) -> String {
    match rule {
        "lowercase" => name.to_ascii_lowercase(),
        "UPPERCASE" | "SCREAMING_SNAKE_CASE" => name.to_ascii_uppercase(),
        "kebab-case" => name.replace('_', "-"),
        "SCREAMING-KEBAB-CASE" => name.replace('_', "-").to_ascii_uppercase(),
        "PascalCase" => {
            let mut out = String::with_capacity(name.len());
            for part in name.split('_').filter(|p| !p.is_empty()) {
                let mut chars = part.chars();
                if let Some(first) = chars.next() {
                    out.push(first.to_ascii_uppercase());
                    out.push_str(&chars.as_str().to_ascii_lowercase());
                }
            }
            if out.is_empty() {
                name.to_string()
            } else {
                out
            }
        }
        "camelCase" => {
            let mut out = String::with_capacity(name.len());
            for (idx, part) in name.split('_').filter(|p| !p.is_empty()).enumerate() {
                if idx == 0 {
                    out.push_str(&part.to_ascii_lowercase());
                } else {
                    let mut chars = part.chars();
                    if let Some(first) = chars.next() {
                        out.push(first.to_ascii_uppercase());
                        out.push_str(&chars.as_str().to_ascii_lowercase());
                    }
                }
            }
            if out.is_empty() {
                name.to_string()
            } else {
                out
            }
        }
        _ => name.to_string(),
    }
}

pub(crate) fn expand_openapi_schema(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let mut http_crate: Path = syn::parse_quote!(::syathir::http);
    let mut custom_crate_path = false;
    let mut name_override: Option<String> = None;
    let container_rename_all = parse_serde_rename_all(&input.attrs);

    for attr in &input.attrs {
        if attr.path().is_ident("openapi") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("crate_path") {
                    let s: LitStr = meta.value()?.parse()?;
                    http_crate = syn::parse_str::<Path>(&s.value())?;
                    custom_crate_path = true;
                    Ok(())
                } else if meta.path.is_ident("name") {
                    name_override = Some(meta.value()?.parse::<LitStr>()?.value());
                    Ok(())
                } else {
                    Err(meta.error(
                        "unsupported #[openapi(...)] attribute; expected `crate_path` or `name`",
                    ))
                }
            })?;
        }
    }

    let serde_json_crate: Path = if custom_crate_path {
        syn::parse_quote!(::serde_json)
    } else {
        syn::parse_quote!(::syathir::__private::serde_json)
    };

    let Data::Struct(data_struct) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(OpenApiSchema)] can only be derived for structs with named fields",
        ));
    };
    let Fields::Named(named_fields) = &data_struct.fields else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(OpenApiSchema)] requires named struct fields",
        ));
    };

    let struct_ident = &input.ident;
    let schema_name = name_override.unwrap_or_else(|| struct_ident.to_string());
    let mut prop_inserts = Vec::new();
    let mut req_names = Vec::new();

    for field in &named_fields.named {
        let Some(ident) = &field.ident else {
            continue;
        };
        let (serde_skip, serde_rename) = parse_serde_field_attrs(&field.attrs);
        if serde_skip {
            continue;
        }
        let fname = serde_rename.unwrap_or_else(|| {
            let raw = ident.to_string();
            let clean = raw.strip_prefix("r#").unwrap_or(&raw);
            match container_rename_all.as_deref() {
                Some(rule) => apply_serde_rename_all(clean, rule),
                None => clean.to_string(),
            }
        });
        let (is_optional, schema_expr) = rust_type_to_json_schema(&field.ty, &serde_json_crate);
        prop_inserts.push(quote! {
            props.insert(#fname.to_string(), #schema_expr);
        });
        if !is_optional {
            req_names.push(fname);
        }
    }

    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics #http_crate::OpenApiSchema for #struct_ident #ty_generics #where_clause {
            fn schema_name() -> &'static str {
                #schema_name
            }

            fn json_schema() -> #serde_json_crate::Value {
                let mut props = #serde_json_crate::Map::new();
                #(#prop_inserts)*
                #serde_json_crate::json!({
                    "type": "object",
                    "properties": #serde_json_crate::Value::Object(props),
                    "required": [#(#req_names),*]
                })
            }
        }
    })
}
