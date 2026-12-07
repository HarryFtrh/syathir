//! Procedural macros for ergonomic Syathir application development.
//!
//! Provides:
//! - `#[syathir::main]` — async runtime entrypoint wrapper
//! - `#[syathir::job(...)]` — boilerplate-free background `Job` trait implementation
//! - `#[derive(ApiResource)]` — declarative `Resource` & `ResourceObject` derivation
//! - `#[derive(Record)]` — ActiveRecord-style native ORM model derivation
//!
//! # Compile-Fail Safety Contracts
//!
//! `#[derive(Record)]` rejects enums:
//! ```compile_fail
//! #[derive(syathir_macros::Record)]
//! enum BadEnum { A, B }
//! ```
//!
//! `#[derive(Record)]` rejects tuple structs:
//! ```compile_fail
//! #[derive(syathir_macros::Record)]
//! struct BadTuple(i64, String);
//! ```
//!
//! `#[derive(ApiResource)]` rejects enums:
//! ```compile_fail
//! #[derive(syathir_macros::ApiResource)]
//! enum BadResource { One }
//! ```
//!
//! `#[syathir_macros::main]` rejects non-async functions:
//! ```compile_fail
//! #[syathir_macros::main]
//! fn not_async() {}
//! ```
//!
//! `#[syathir_macros::job]` rejects structs instead of `impl` blocks:
//! ```compile_fail
//! #[syathir_macros::job]
//! struct NotAnImpl;
//! ```
//!
//! `#[syathir_macros::controller]` rejects non-`impl` items:
//! ```compile_fail
//! #[syathir_macros::controller("/bad")]
//! struct NotAControllerImpl;
//! ```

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

/// Async entrypoint attribute macro for Syathir applications and binaries.
///
/// # Example
/// ```ignore
/// #[syathir::main]
/// async fn main() -> syathir::core::Result<()> {
///     let app = syathir::boot().await?;
///     app.serve().await
/// }
/// ```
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

    if !attr.is_empty() {
        let parser = syn::meta::parser(|meta| {
            if meta.path.is_ident("flavor") {
                flavor = Some(meta.value()?.parse()?);
                Ok(())
            } else if meta.path.is_ident("worker_threads") {
                worker_threads = Some(meta.value()?.parse()?);
                Ok(())
            } else {
                Err(meta.error("unsupported #[syathir::main] attribute; expected `flavor` or `worker_threads`"))
            }
        });
        if let Err(err) = parser.parse(attr) {
            return err.to_compile_error().into();
        }
    }

    let tokio_attr = match (flavor, worker_threads) {
        (Some(f), Some(w)) => quote!(#[::tokio::main(flavor = #f, worker_threads = #w)]),
        (Some(f), None) => quote!(#[::tokio::main(flavor = #f)]),
        (None, Some(w)) => quote!(#[::tokio::main(worker_threads = #w)]),
        (None, None) => quote!(#[::tokio::main]),
    };

    let expanded = quote! {
        #tokio_attr
        #input_fn
    };
    expanded.into()
}

/// Boilerplate-free `Job` implementation attribute macro on an `impl MyJob` block.
///
/// Expects an `async fn handle(&self) -> Result<()>` method inside the `impl` block and
/// automatically generates the `#[async_trait] impl Job for MyJob` implementation.
///
/// Supported options:
/// - `queue = "emails"` (default: `"default"`)
/// - `name = "send_welcome"` (default: snake_case of type name)
/// - `retries = 5` (default: `1`)
/// - `backoff_ms = 500` (default: `100`)
/// - `timeout = 60` (per-job timeout in seconds)
/// - `delay_ms = 1000` (initial delay in milliseconds)
/// - `unique_for = 300` (unique lock TTL in seconds)
/// - `serde = true` (implement `serialize_payload` via `serde_json::to_string(self)`)
/// - `crate_path = "syathir_queue"` (override path to queue crate; default `::syathir::queue`)
#[proc_macro_attribute]
pub fn job(attr: TokenStream, item: TokenStream) -> TokenStream {
    let input_impl = parse_macro_input!(item as ItemImpl);

    let mut queue_name: Option<String> = None;
    let mut job_name_override: Option<String> = None;
    let mut retries: u32 = 1;
    let mut backoff_ms: u64 = 100;
    let mut timeout_secs: Option<u64> = None;
    let mut delay_ms: u64 = 0;
    let mut unique_for_secs: u64 = 300;
    let mut enable_serde = false;
    let mut crate_path_str: Option<String> = None;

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
            } else {
                Err(meta.error("unsupported #[job(...)] option"))
            }
        });
        if let Err(err) = parser.parse(attr) {
            return err.to_compile_error().into();
        }
    }

    let queue_crate: Path = match crate_path_str {
        Some(ref s) => match syn::parse_str::<Path>(s) {
            Ok(p) => p,
            Err(e) => return e.to_compile_error().into(),
        },
        None => syn::parse_quote!(::syathir::queue),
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
                ::serde_json::to_string(self)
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

        #[::async_trait::async_trait]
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

/// Derive `Resource` for a struct to transform models into API JSON responses cleanly.
///
/// Struct attributes:
/// - `#[resource(crate_path = "syathir_http::resource")]` (default: `::syathir::resource`)
///
/// Field attributes:
/// - `#[resource(skip)]` — exclude sensitive fields (e.g. `password_hash`)
/// - `#[resource(rename = "camelCase")]` — customize JSON key name
/// - `#[resource(skip_if_none)]` — omit `Option<T>` field when `None`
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
            /// Convert this model into a [`ResourceObject`].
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

/// Derive Syathir's native ActiveRecord [`Record`] trait for a struct.
///
/// Struct attributes:
/// - `#[table("products")]` — explicit SQL table name (defaults to pluralized snake_case).
/// - `#[soft_delete]` or `#[soft_delete("deleted_at")]` — auto-filter `WHERE deleted_at IS NULL` on `query()` and soft-delete on `delete()`.
/// - `#[timestamps]` or `#[timestamps(created = "created_at", updated = "updated_at")]` — auto-populate timestamps on `create`/`update`/`save`.
/// - `#[record(crate_path = "crate")]` — override path to ORM crate (default `::syathir::orm`).
///
/// Field attributes:
/// - `#[pk]` — primary key column (defaults to field named `id`).
/// - `#[pk(manual)]` — primary key column included on `INSERT` (e.g. UUID / custom string PK).
/// - `#[col("column_name")]` — override SQL column name.
/// - `#[cast("text")]` — cast column in `SELECT` (e.g. Postgres `uuid::text AS uuid` or `price::text AS price`).
/// - `#[skip]` / `#[transient]` — ignore field in SQL (defaults via `Default::default()`).
/// - `#[skip_insert]` — omit field from `INSERT` (e.g. `created_at` with DB default).
/// - `#[skip_update]` — omit field from `UPDATE`.
/// - `#[version]` — optimistic locking integer column (`WHERE version = old` + `SET version = old + 1` on `update`, returns `409 Conflict` if stale).
///
/// Also generates compile-time column constants (`MyModel::COL_<FIELD>`) and `impl FromRow for MyModel`.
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

/// Lightweight row-decoding derive for custom DTOs, `JOIN` results, `GROUP BY` summaries,
/// and `with_count` projections — no `#[table]` or `#[pk]` required.
///
/// Uses `FromRowValue` so PostgreSQL `UUID`, `NUMERIC`, `TIMESTAMPTZ`, `DATE`, `JSONB`,
/// and `Option<T>` auto-decode seamlessly.
///
/// Struct attributes:
/// - `#[from_row(crate_path = "crate")]` — override path to ORM crate (default `::syathir::orm`).
///
/// Field attributes:
/// - `#[col("column_alias")]` — map field to a specific SQL column or alias.
/// - `#[skip]` / `#[transient]` — populate with `Default::default()` instead of reading from SQL.
#[proc_macro_derive(FromRow, attributes(col, skip, transient, from_row))]
pub fn derive_from_row(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    match record::expand_from_row(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

/// Derive [`FromQueryResult`] to deserialize a SQL row into a plain struct.
///
/// Struct attributes:
/// - `#[from_query_result(crate_path = "crate")]` — override path to ORM crate (default `::syathir::orm`)
#[proc_macro_derive(FromQueryResult, attributes(from_query_result))]
pub fn derive_from_query_result(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    match record::expand_from_query_result(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

/// Declarative HTTP controller attribute macro.
///
/// Annotate an `impl MyController` block with `#[syathir::controller("/products")]` (or
/// `#[syathir::controller]` for root) and tag handler methods with `#[get("/")]`, `#[post("/")]`,
/// `#[put("/{id}")]`, `#[patch("/{id}")]`, or `#[delete("/{id}")]`.
///
/// Automatically generates `pub fn routes() -> ::syathir::http::RouteGroup`.
#[proc_macro_attribute]
pub fn controller(attr: TokenStream, item: TokenStream) -> TokenStream {
    let mut input_impl = parse_macro_input!(item as ItemImpl);

    let prefix: Option<String> = if attr.is_empty() {
        None
    } else {
        match syn::parse::<LitStr>(attr) {
            Ok(lit) => Some(lit.value()),
            Err(err) => return err.to_compile_error().into(),
        }
    };

    let mut route_calls = Vec::new();
    let http_methods = ["get", "post", "put", "patch", "delete"];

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
        Some(ref p) => quote!(::syathir::http::RouteGroup::prefix(#p)),
        None => quote!(::syathir::http::RouteGroup::new()),
    };

    let self_ty = &input_impl.self_ty;
    let generics = &input_impl.generics;
    let (impl_generics, _, where_clause) = generics.split_for_impl();

    let expanded = quote! {
        #input_impl

        impl #impl_generics #self_ty #where_clause {
            /// Build a [`::syathir::http::RouteGroup`] containing all routes declared on this controller.
            pub fn routes() -> ::syathir::http::RouteGroup {
                #group_init
                    #(#route_calls)*
            }
        }
    };

    expanded.into()
}
