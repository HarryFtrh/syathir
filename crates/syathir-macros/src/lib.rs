//! Procedural macros for ergonomic Syathir application development.
//!
//! Provides:
//! - `#[syathir::main]` — async runtime entrypoint wrapper
//! - `#[syathir::job(...)]` — boilerplate-free background `Job` trait implementation
//! - `#[derive(ApiResource)]` — declarative `Resource` & `ResourceObject` derivation
//! - `#[derive(Record)]` — ActiveRecord-style native ORM model derivation

#![forbid(unsafe_code)]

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
/// - `#[table("products")]` — SQL table name (defaults to pluralized snake_case of struct name)
/// - `#[record(crate_path = "syathir_orm")]` — override path to ORM crate (default `::syathir::orm`)
///
/// Field attributes:
/// - `#[pk]` — primary key column (auto-increment; omitted on `INSERT`). Defaults to field named `id`.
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
    match expand_record(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_record(input: &DeriveInput) -> syn::Result<TokenStream2> {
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
    match expand_from_row(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_from_row(input: &DeriveInput) -> syn::Result<TokenStream2> {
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

/// Derive [`FromQueryResult`] to deserialize a SQL row into a plain struct.
///
/// Struct attributes:
/// - `#[from_query_result(crate_path = "crate")]` — override path to ORM crate (default `::syathir::orm`)
#[proc_macro_derive(FromQueryResult, attributes(from_query_result))]
pub fn derive_from_query_result(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    match expand_from_query_result(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_from_query_result(input: &DeriveInput) -> syn::Result<TokenStream2> {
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
