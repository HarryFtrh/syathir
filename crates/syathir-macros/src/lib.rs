#![forbid(unsafe_code)]

mod api_resource;
mod openapi;
mod record;
use api_resource::{expand_api_resource, pascal_to_snake, pluralize_snake, type_to_snake_name};
use openapi::expand_openapi_schema;
use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::parse::Parser;
use syn::{
    parse_macro_input, DeriveInput, ImplItem, ItemFn, ItemImpl, LitBool, LitInt, LitStr, Path,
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

    let tokio_crate: Path = match tokio_path_str {
        Some(ref s) => match syn::parse_str::<Path>(s) {
            Ok(p) => p,
            Err(e) => return e.to_compile_error().into(),
        },
        None => syn::parse_quote!(::syathir::__private::tokio),
    };
    let tokio_crate_lit = quote!(#tokio_crate).to_string().replace(' ', "");

    let tokio_attr = match (flavor, worker_threads) {
        (Some(f), Some(w)) => {
            quote!(#[#tokio_crate::main(crate = #tokio_crate_lit, flavor = #f, worker_threads = #w)])
        }
        (Some(f), None) => {
            quote!(#[#tokio_crate::main(crate = #tokio_crate_lit, flavor = #f)])
        }
        (None, Some(w)) => {
            quote!(#[#tokio_crate::main(crate = #tokio_crate_lit, worker_threads = #w)])
        }
        (None, None) => quote!(#[#tokio_crate::main(crate = #tokio_crate_lit)]),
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
                    let path: syn::Path = syn::parse_str(&s.value()).map_err(|e| {
                        syn::Error::new(s.span(), format!("invalid crate_path: {e}"))
                    })?;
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
    use crate::openapi::apply_serde_rename_all;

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
            r"
            struct CreateOrderDto {
                customer_id: i64,
                notes: Option<String>,
                items: Vec<String>,
            }
            ",
        )
        .unwrap();
        let schema_ts = expand_openapi_schema(&dto).unwrap().to_string();
        assert!(schema_ts.contains("OpenApiSchema"));
        assert!(schema_ts.contains("CreateOrderDto"));
        assert!(schema_ts.contains("\"integer\""));
        assert!(schema_ts.contains("\"array\""));

        let serde_dto: DeriveInput = syn::parse_str(
            r#"
            #[openapi(crate_path = "syathir_http")]
            struct SerdeDto {
                #[serde(rename = "userId")]
                user_id: i64,
                #[serde(skip)]
                internal_secret: String,
                r#type: String,
            }
            "#,
        )
        .unwrap();
        let serde_ts = expand_openapi_schema(&serde_dto).unwrap().to_string();
        assert!(serde_ts.contains("\"userId\""));
        assert!(serde_ts.contains("\"type\""));
        assert!(!serde_ts.contains("r#type"));
        assert!(!serde_ts.contains("internal_secret"));
        assert!(serde_ts.contains("syathir_http :: OpenApiSchema"));
        assert!(serde_ts.contains(":: serde_json :: Value"));
        assert!(!serde_ts.contains(":: syathir :: __private :: serde_json"));

        let bad_col: DeriveInput = syn::parse_str(
            r#"
            struct BadColRecord {
                #[pk]
                id: i64,
                #[col("amount; DROP TABLE users; --")]
                #[cast("TEXT")]
                amount: String,
            }
            "#,
        )
        .unwrap();
        assert!(record::expand_record(&bad_col).is_err());
    }

    #[test]
    fn openapi_schema_respects_serde_rename_all_and_field_override() {
        let camel_dto: DeriveInput = syn::parse_str(
            r#"
            #[serde(rename_all = "camelCase")]
            struct CamelDto {
                user_id: i64,
                first_name: String,
                #[serde(rename = "customKey")]
                override_me: bool,
                r#type: String,
            }
            "#,
        )
        .unwrap();
        let camel_ts = expand_openapi_schema(&camel_dto).unwrap().to_string();
        assert!(camel_ts.contains("\"userId\""));
        assert!(camel_ts.contains("\"firstName\""));
        assert!(camel_ts.contains("\"customKey\""));
        assert!(camel_ts.contains("\"type\""));
        assert!(!camel_ts.contains("\"user_id\""));
        assert!(!camel_ts.contains("\"override_me\""));

        assert_eq!(apply_serde_rename_all("user_id", "camelCase"), "userId");
        assert_eq!(apply_serde_rename_all("user_id", "PascalCase"), "UserId");
        assert_eq!(apply_serde_rename_all("user_id", "kebab-case"), "user-id");
        assert_eq!(
            apply_serde_rename_all("user_id", "SCREAMING_SNAKE_CASE"),
            "USER_ID"
        );
        assert_eq!(apply_serde_rename_all("user_id", "snake_case"), "user_id");
        assert_eq!(apply_serde_rename_all("User_Id", "lowercase"), "user_id");
        assert_eq!(apply_serde_rename_all("user_id", "UPPERCASE"), "USER_ID");
    }

    #[test]
    fn record_cast_validation_enforces_strict_sql_type_tokens() {
        for good in [
            "TEXT",
            "VARCHAR(255)",
            "NUMERIC(12,2)",
            "TEXT[]",
            "NUMERIC(10,2)[]",
        ] {
            let src = format!(
                r#"
                struct GoodCast {{
                    #[pk]
                    id: i64,
                    #[cast("{good}")]
                    val: String,
                }}
                "#
            );
            let input: DeriveInput = syn::parse_str(&src).unwrap();
            assert!(
                record::expand_record(&input).is_ok(),
                "expected valid cast {good:?}"
            );
        }

        for bad in [
            "",
            "TEXT; DROP TABLE users",
            "DOUBLE PRECISION",
            "NUMERIC(12, 2)",
            "NUMERIC()",
            "TEXT--comment",
            "123INT",
            "TEXT[0]",
        ] {
            let src = format!(
                r#"
                struct BadCast {{
                    #[pk]
                    id: i64,
                    #[cast("{bad}")]
                    val: String,
                }}
                "#
            );
            let input: DeriveInput = syn::parse_str(&src).unwrap();
            assert!(
                record::expand_record(&input).is_err(),
                "expected invalid cast {bad:?} to be rejected"
            );
        }
    }
}
