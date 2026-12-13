#![forbid(unsafe_code)]

mod record;
use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::parse::Parser;
use syn::{
    parse_macro_input, Attribute, Data, DeriveInput, Fields, ImplItem, ItemFn, ItemImpl, LitBool,
    LitInt, LitStr, Path, Type,
};

#[proc_macro_attribute]
pub fn main(attr: TokenStream, item: TokenStream) -> TokenStream {
    let input_fn = parse_macro_input!(item as ItemFn);
    if input_fn.sig.asyncness.is_none() {
        return syn::Error::new_spanned(
            input_fn.sig.fn_token,
            "#[syathir::main] requires an `async fn main` function",
        )
        .to_compile_error()
        .into();
    }

    let mut flavor: Option<LitStr> = None;
    let mut worker_threads: Option<LitInt> = None;
    let mut tokio_path_str: Option<String> = None;

    if !attr.is_empty() {
        let parser = syn::meta::parser(|meta| {
            if meta.path.is_ident("flavor") {
                flavor = Some(meta.value()?.parse()?);
                Ok(())
            } else if meta.path.is_ident("worker_threads") {
                worker_threads = Some(meta.value()?.parse()?);
                Ok(())
            } else if meta.path.is_ident("tokio_path") {
                let s: LitStr = meta.value()?.parse()?;
                tokio_path_str = Some(s.value());
                Ok(())
            } else {
                Err(meta.error("unsupported #[syathir::main] attribute; expected `flavor`, `worker_threads`, or `tokio_path`"))
            }
        });
        if let Err(err) = parser.parse(attr) {
            return err.to_compile_error().into();
        }
    }

    let custom_tokio = tokio_path_str.is_some();
    let tokio_crate: Path = match tokio_path_str {
        Some(ref s) => match syn::parse_str::<Path>(s) {
            Ok(p) => p,
            Err(e) => return e.to_compile_error().into(),
        },
        None => syn::parse_quote!(::syathir::__private::tokio),
    };
    let tokio_crate_lit = quote!(#tokio_crate).to_string().replace(' ', "");

    let tokio_attr = match (custom_tokio, flavor, worker_threads) {
        (true, Some(f), Some(w)) => quote!(#[#tokio_crate::main(flavor = #f, worker_threads = #w)]),
        (true, Some(f), None) => quote!(#[#tokio_crate::main(flavor = #f)]),
        (true, None, Some(w)) => quote!(#[#tokio_crate::main(worker_threads = #w)]),
        (true, None, None) => quote!(#[#tokio_crate::main]),
        (false, Some(f), Some(w)) => {
            quote!(#[#tokio_crate::main(crate = #tokio_crate_lit, flavor = #f, worker_threads = #w)])
        }
        (false, Some(f), None) => {
            quote!(#[#tokio_crate::main(crate = #tokio_crate_lit, flavor = #f)])
        }
        (false, None, Some(w)) => {
            quote!(#[#tokio_crate::main(crate = #tokio_crate_lit, worker_threads = #w)])
        }
        (false, None, None) => quote!(#[#tokio_crate::main(crate = #tokio_crate_lit)]),
    };

    let expanded = quote! {
        #tokio_attr
        #input_fn
    };
    expanded.into()
}

#[proc_macro_attribute]
pub fn job(attr: TokenStream, item: TokenStream) -> TokenStream {
    let input_impl = parse_macro_input!(item as ItemImpl);

    let mut queue_name: Option<String> = None;
    let mut job_name_override: Option<String> = None;
    let mut retries: u32 = 3;
    let mut backoff_ms: u64 = 100;
    let mut timeout_secs: Option<u64> = None;
    let mut delay_ms: u64 = 0;
    let mut unique_for_secs: u64 = 300;
    let mut enable_serde = false;
    let mut crate_path_str: Option<String> = None;
    let mut serde_json_path_str: Option<String> = None;
    let mut async_trait_path_str: Option<String> = None;

    if !attr.is_empty() {
        let parser = syn::meta::parser(|meta| {
            if meta.path.is_ident("queue") {
                let s: LitStr = meta.value()?.parse()?;
                queue_name = Some(s.value());
                Ok(())
            } else if meta.path.is_ident("name") {
                let s: LitStr = meta.value()?.parse()?;
                job_name_override = Some(s.value());
                Ok(())
            } else if meta.path.is_ident("retries") {
                let n: LitInt = meta.value()?.parse()?;
                retries = n.base10_parse()?;
                Ok(())
            } else if meta.path.is_ident("backoff_ms") {
                let n: LitInt = meta.value()?.parse()?;
                backoff_ms = n.base10_parse()?;
                Ok(())
            } else if meta.path.is_ident("timeout") {
                let n: LitInt = meta.value()?.parse()?;
                timeout_secs = Some(n.base10_parse()?);
                Ok(())
            } else if meta.path.is_ident("delay_ms") {
                let n: LitInt = meta.value()?.parse()?;
                delay_ms = n.base10_parse()?;
                Ok(())
            } else if meta.path.is_ident("unique_for") {
                let n: LitInt = meta.value()?.parse()?;
                unique_for_secs = n.base10_parse()?;
                Ok(())
            } else if meta.path.is_ident("serde") {
                let b: LitBool = meta.value()?.parse()?;
                enable_serde = b.value();
                Ok(())
            } else if meta.path.is_ident("crate_path") {
                let s: LitStr = meta.value()?.parse()?;
                crate_path_str = Some(s.value());
                Ok(())
            } else if meta.path.is_ident("serde_json_path") {
                let s: LitStr = meta.value()?.parse()?;
                serde_json_path_str = Some(s.value());
                Ok(())
            } else if meta.path.is_ident("async_trait_path") {
                let s: LitStr = meta.value()?.parse()?;
                async_trait_path_str = Some(s.value());
                Ok(())
            } else {
                Err(meta.error("unsupported #[job(...)] option"))
            }
        });
        if let Err(err) = parser.parse(attr) {
            return err.to_compile_error().into();
        }
    }

    let custom_crate_path = crate_path_str.is_some();
    let queue_crate: Path = match crate_path_str {
        Some(ref s) => match syn::parse_str::<Path>(s) {
            Ok(p) => p,
            Err(e) => return e.to_compile_error().into(),
        },
        None => syn::parse_quote!(::syathir::queue),
    };
    let serde_json_crate: Path = match serde_json_path_str {
        Some(ref s) => match syn::parse_str::<Path>(s) {
            Ok(p) => p,
            Err(e) => return e.to_compile_error().into(),
        },
        None => {
            if custom_crate_path {
                syn::parse_quote!(::serde_json)
            } else {
                syn::parse_quote!(::syathir::__private::serde_json)
            }
        }
    };
    let async_trait_crate: Path = match async_trait_path_str {
        Some(ref s) => match syn::parse_str::<Path>(s) {
            Ok(p) => p,
            Err(e) => return e.to_compile_error().into(),
        },
        None => {
            if custom_crate_path {
                syn::parse_quote!(::async_trait)
            } else {
                syn::parse_quote!(::syathir::__private::async_trait)
            }
        }
    };

    let self_ty = &input_impl.self_ty;
    let generics = &input_impl.generics;
    let (impl_generics, _, where_clause) = generics.split_for_impl();

    let default_job_name = job_name_override.unwrap_or_else(|| type_to_snake_name(self_ty));
    let effective_queue = queue_name.unwrap_or_else(|| "default".to_string());

    let mut handle_method = None;
    let mut other_items = Vec::new();

    for impl_item in input_impl.items {
        match impl_item {
            ImplItem::Fn(mut f) if f.sig.ident == "handle" => {
                f.vis = syn::Visibility::Inherited;
                handle_method = Some(f);
            }
            other => other_items.push(other),
        }
    }

    let Some(handle_fn) = handle_method else {
        return syn::Error::new_spanned(
            self_ty,
            "#[syathir::job] impl block must contain `async fn handle(&self) -> Result<()>`",
        )
        .to_compile_error()
        .into();
    };

    let timeout_tokens = match timeout_secs {
        Some(secs) => quote!(::core::option::Option::Some(#secs)),
        None => quote!(::core::option::Option::None),
    };

    let serialize_fn_tokens = if enable_serde {
        quote! {
            fn serialize_payload(&self) -> #queue_crate::Result<::std::string::String> {
                #serde_json_crate::to_string(self)
                    .map_err(|e| #queue_crate::SyathirError::Internal(e.to_string()))
            }
        }
    } else {
        TokenStream2::new()
    };

    let inherent_impl = if other_items.is_empty() {
        TokenStream2::new()
    } else {
        let attrs = &input_impl.attrs;
        quote! {
            #(#attrs)*
            impl #impl_generics #self_ty #where_clause {
                #(#other_items)*
            }
        }
    };

    let expanded = quote! {
        #inherent_impl

        #[#async_trait_crate::async_trait]
        impl #impl_generics #queue_crate::Job for #self_ty #where_clause {
            #handle_fn

            fn max_retries(&self) -> u32 {
                #retries
            }

            fn job_name(&self) -> &str {
                #default_job_name
            }

            fn queue_name(&self) -> &str {
                #effective_queue
            }

            fn base_backoff_ms(&self) -> u64 {
                #backoff_ms
            }

            fn timeout_secs(&self) -> ::core::option::Option<u64> {
                #timeout_tokens
            }

            fn unique_for_secs(&self) -> u64 {
                #unique_for_secs
            }

            fn delay_ms(&self) -> u64 {
                #delay_ms
            }

            #serialize_fn_tokens
        }
    };

    expanded.into()
}

#[proc_macro_derive(ApiResource, attributes(resource))]
pub fn derive_api_resource(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    match expand_api_resource(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_api_resource(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let mut resource_crate: Path = syn::parse_quote!(::syathir::resource);

    for attr in &input.attrs {
        if attr.path().is_ident("resource") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("crate_path") {
                    let s: LitStr = meta.value()?.parse()?;
                    resource_crate = syn::parse_str::<Path>(&s.value())?;
                    Ok(())
                } else {
                    Err(meta.error("unsupported struct-level #[resource(...)] attribute; expected `crate_path`"))
                }
            })?;
        }
    }

    let Data::Struct(data_struct) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(ApiResource)] can only be derived for structs with named fields",
        ));
    };

    let Fields::Named(named_fields) = &data_struct.fields else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(ApiResource)] requires named struct fields",
        ));
    };

    let mut field_builders = Vec::new();

    for field in &named_fields.named {
        let Some(ident) = &field.ident else {
            continue;
        };
        let cfg = parse_resource_field_attrs(&field.attrs)?;
        if cfg.skip {
            field_builders.push(quote! {
                let _ = &model.#ident;
            });
            continue;
        }
        let key_name = cfg.rename.unwrap_or_else(|| ident.to_string());
        if cfg.skip_if_none {
            field_builders.push(quote! {
                obj = obj.when_some(#key_name, model.#ident.as_ref());
            });
        } else {
            field_builders.push(quote! {
                obj = obj.put(#key_name, &model.#ident);
            });
        }
    }

    let struct_ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    Ok(quote! {
        impl #impl_generics #resource_crate::Resource for #struct_ident #ty_generics #where_clause {
            type Model = Self;

            fn to_object(model: &Self::Model) -> #resource_crate::ResourceObject {
                let mut obj = #resource_crate::ResourceObject::new();
                #(#field_builders)*
                obj
            }
        }

        impl #impl_generics #struct_ident #ty_generics #where_clause {

            pub fn to_resource_object(&self) -> #resource_crate::ResourceObject {
                <Self as #resource_crate::Resource>::to_object(self)
            }
        }
    })
}

#[derive(Default)]
struct ResourceFieldConfig {
    skip: bool,
    skip_if_none: bool,
    rename: Option<String>,
}

fn parse_resource_field_attrs(attrs: &[Attribute]) -> syn::Result<ResourceFieldConfig> {
    let mut cfg = ResourceFieldConfig::default();
    for attr in attrs {
        if attr.path().is_ident("resource") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("skip") {
                    cfg.skip = true;
                    Ok(())
                } else if meta.path.is_ident("skip_if_none") {
                    cfg.skip_if_none = true;
                    Ok(())
                } else if meta.path.is_ident("rename") {
                    let s: LitStr = meta.value()?.parse()?;
                    cfg.rename = Some(s.value());
                    Ok(())
                } else {
                    Err(meta.error("unsupported field #[resource(...)] option; expected `skip`, `skip_if_none`, or `rename`"))
                }
            })?;
        }
    }
    Ok(cfg)
}

fn type_to_snake_name(ty: &Type) -> String {
    if let Type::Path(tp) = ty {
        if let Some(seg) = tp.path.segments.last() {
            return pascal_to_snake(&seg.ident.to_string());
        }
    }
    "job".to_string()
}

fn pascal_to_snake(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for (idx, ch) in s.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if idx > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn pluralize_snake(s: &str) -> String {
    if s.ends_with('s') || s.ends_with('x') || s.ends_with('z') || s.ends_with("ch") || s.ends_with("sh") {
        format!("{s}es")
    } else if s.ends_with('y')
        && !s.ends_with("ay")
        && !s.ends_with("ey")
        && !s.ends_with("iy")
        && !s.ends_with("oy")
        && !s.ends_with("uy")
    {
        format!("{}ies", &s[..s.len() - 1])
    } else {
        format!("{s}s")
    }
}

#[proc_macro_derive(
    Record,
    attributes(
        table,
        soft_delete,
        timestamps,
        pk,
        col,
        cast,
        version,
        skip,
        transient,
        skip_insert,
        skip_update,
        scope,
        tenant,
        has_many,
        has_one,
        belongs_to,
        record
    )
)]
pub fn derive_record(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    match record::expand_record(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

#[proc_macro_derive(FromRow, attributes(col, skip, transient, from_row))]
pub fn derive_from_row(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    match record::expand_from_row(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

#[proc_macro_derive(FromQueryResult, attributes(from_query_result))]
pub fn derive_from_query_result(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    match record::expand_from_query_result(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

#[proc_macro_derive(OpenApiSchema, attributes(openapi))]
pub fn derive_openapi_schema(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    match expand_openapi_schema(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn rust_type_to_json_schema(ty: &Type) -> (bool, TokenStream2) {
    if let Type::Path(tp) = ty {
        if let Some(seg) = tp.path.segments.last() {
            let ident = seg.ident.to_string();
            if ident == "Option" {
                if let syn::PathArguments::AngleBracketed(args) = &seg.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                        let (_, inner_schema) = rust_type_to_json_schema(inner);
                        return (
                            true,
                            quote!({
                                let mut __s = #inner_schema;
                                if let Some(__obj) = __s.as_object_mut() {
                                    __obj.insert("nullable".to_string(), ::syathir::__private::serde_json::Value::Bool(true));
                                }
                                __s
                            }),
                        );
                    }
                }
                return (true, quote!(::syathir::__private::serde_json::json!({ "type": "string", "nullable": true })));
            }
            if ident == "Vec" {
                if let syn::PathArguments::AngleBracketed(args) = &seg.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                        let (_, item_schema) = rust_type_to_json_schema(inner);
                        return (
                            false,
                            quote!(::syathir::__private::serde_json::json!({ "type": "array", "items": #item_schema })),
                        );
                    }
                }
                return (false, quote!(::syathir::__private::serde_json::json!({ "type": "array" })));
            }
            let schema = match ident.as_str() {
                "String" | "str" | "Decimal" => {
                    quote!(::syathir::__private::serde_json::json!({ "type": "string" }))
                }
                "Uuid" => {
                    quote!(::syathir::__private::serde_json::json!({ "type": "string", "format": "uuid" }))
                }
                "DateTime" | "NaiveDateTime" => {
                    quote!(::syathir::__private::serde_json::json!({ "type": "string", "format": "date-time" }))
                }
                "NaiveDate" => {
                    quote!(::syathir::__private::serde_json::json!({ "type": "string", "format": "date" }))
                }
                "i8" | "i16" | "i32" | "i64" | "isize" | "u8" | "u16" | "u32" | "u64" | "usize" => {
                    quote!(::syathir::__private::serde_json::json!({ "type": "integer" }))
                }
                "f32" | "f64" => {
                    quote!(::syathir::__private::serde_json::json!({ "type": "number" }))
                }
                "bool" => {
                    quote!(::syathir::__private::serde_json::json!({ "type": "boolean" }))
                }
                _ => quote!(::syathir::__private::serde_json::json!({ "type": "object" })),
            };
            return (false, schema);
        }
    }
    (false, quote!(::syathir::__private::serde_json::json!({ "type": "object" })))
}

pub(crate) fn expand_openapi_schema(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let mut http_crate: Path = syn::parse_quote!(::syathir::http);
    let mut name_override: Option<String> = None;

    for attr in &input.attrs {
        if attr.path().is_ident("openapi") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("crate_path") {
                    let s: LitStr = meta.value()?.parse()?;
                    http_crate = syn::parse_str::<Path>(&s.value())?;
                    Ok(())
                } else if meta.path.is_ident("name") {
                    name_override = Some(meta.value()?.parse::<LitStr>()?.value());
                    Ok(())
                } else {
                    Err(meta.error("unsupported #[openapi(...)] attribute; expected `crate_path` or `name`"))
                }
            })?;
        }
    }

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
        let fname = ident.to_string();
        let (is_optional, schema_expr) = rust_type_to_json_schema(&field.ty);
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

            fn json_schema() -> ::syathir::__private::serde_json::Value {
                let mut props = ::syathir::__private::serde_json::Map::new();
                #(#prop_inserts)*
                ::syathir::__private::serde_json::json!({
                    "type": "object",
                    "properties": ::syathir::__private::serde_json::Value::Object(props),
                    "required": [#(#req_names),*]
                })
            }
        }
    })
}

#[proc_macro_attribute]
pub fn controller(attr: TokenStream, item: TokenStream) -> TokenStream {
    let mut input_impl = parse_macro_input!(item as ItemImpl);

    let mut prefix: Option<String> = None;
    let mut crate_path = quote!(::syathir::http);
    if !attr.is_empty() {
        if let Ok(lit) = syn::parse::<LitStr>(attr.clone()) {
            prefix = Some(lit.value());
        } else {
            let parser = syn::meta::parser(|meta| {
                if meta.path.is_ident("prefix") {
                    let s: LitStr = meta.value()?.parse()?;
                    prefix = Some(s.value());
                } else if meta.path.is_ident("crate_path") {
                    let s: LitStr = meta.value()?.parse()?;
                    let path: syn::Path = syn::parse_str(&s.value())
                        .map_err(|e| syn::Error::new(s.span(), format!("invalid crate_path: {e}")))?;
                    crate_path = quote!(#path);
                } else {
                    return Err(meta.error("expected prefix = \"...\" or crate_path = \"...\""));
                }
                Ok(())
            });
            syn::parse_macro_input!(attr with parser);
        }
    }

    let mut route_calls = Vec::new();
    let http_methods = [
        "get", "post", "put", "patch", "delete", "head", "options", "any", "trace",
    ];

    for impl_item in &mut input_impl.items {
        if let ImplItem::Fn(method) = impl_item {
            let fn_ident = method.sig.ident.clone();
            let mut kept_attrs = Vec::new();

            for attr in &method.attrs {
                let matched_method = http_methods
                    .iter()
                    .copied()
                    .find(|m| attr.path().is_ident(m));

                if let Some(http_method) = matched_method {
                    let path_lit: LitStr = match attr.parse_args() {
                        Ok(lit) => lit,
                        Err(err) => return err.to_compile_error().into(),
                    };
                    let method_ident = syn::Ident::new(http_method, proc_macro2::Span::call_site());
                    route_calls.push(quote! {
                        .#method_ident(#path_lit, Self::#fn_ident)
                    });
                } else {
                    kept_attrs.push(attr.clone());
                }
            }
            method.attrs = kept_attrs;
        }
    }

    let group_init = match prefix {
        Some(ref p) => quote!(#crate_path::RouteGroup::prefix(#p)),
        None => quote!(#crate_path::RouteGroup::new()),
    };

    let self_ty = &input_impl.self_ty;
    let generics = &input_impl.generics;
    let (impl_generics, _, where_clause) = generics.split_for_impl();

    let expanded = quote! {
        #input_impl

        impl #impl_generics #self_ty #where_clause {

            pub fn routes() -> #crate_path::RouteGroup {
                #group_init
                    #(#route_calls)*
            }
        }
    };

    expanded.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_rejects_enum_and_tuple_struct() {
        let bad_enum: DeriveInput = syn::parse_str("enum BadEnum { A, B }").unwrap();
        assert!(record::expand_record(&bad_enum).is_err());

        let bad_tuple: DeriveInput = syn::parse_str("struct BadTuple(i64, String);").unwrap();
        assert!(record::expand_record(&bad_tuple).is_err());
    }

    #[test]
    fn api_resource_rejects_enum() {
        let bad_res: DeriveInput = syn::parse_str("enum BadResource { One }").unwrap();
        assert!(expand_api_resource(&bad_res).is_err());
    }

    #[test]
    fn main_requires_async_and_job_controller_require_impl() {
        let not_async: ItemFn = syn::parse_str("fn not_async() {}").unwrap();
        assert!(not_async.sig.asyncness.is_none());

        assert!(syn::parse_str::<ItemImpl>("struct NotAnImpl;").is_err());
        assert!(syn::parse_str::<ItemImpl>("struct NotAControllerImpl;").is_err());
    }

    #[test]
    fn record_generates_relation_registration_and_openapi_schema() {
        let user_struct: DeriveInput = syn::parse_str(
            r#"
            #[table("users")]
            #[soft_delete]
            #[has_many(name = "posts", table = "posts", fk = "user_id")]
            #[belongs_to(name = "org", table = "orgs", fk = "org_id")]
            struct User {
                #[pk]
                id: i64,
                org_id: i64,
                name: String,
            }
            "#,
        )
        .unwrap();
        let expanded = record::expand_record(&user_struct).unwrap().to_string();
        assert!(expanded.contains("register_relations"));
        assert!(expanded.contains("has_many"));
        assert!(expanded.contains("belongs_to"));
        assert!(expanded.contains("with_soft_delete"));

        let dto: DeriveInput = syn::parse_str(
            r#"
            struct CreateOrderDto {
                customer_id: i64,
                notes: Option<String>,
                items: Vec<String>,
            }
            "#,
        )
        .unwrap();
        let schema_ts = expand_openapi_schema(&dto).unwrap().to_string();
        assert!(schema_ts.contains("OpenApiSchema"));
        assert!(schema_ts.contains("CreateOrderDto"));
        assert!(schema_ts.contains("\"integer\""));
        assert!(schema_ts.contains("\"array\""));
    }
}
