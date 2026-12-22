use std::collections::BTreeSet;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProtoType {
    Scalar(&'static str),
    Message(String),
    Repeated(Box<ProtoType>),
    Optional(Box<ProtoType>),
}

impl ProtoType {
    fn resolve_base(&self, defined: &BTreeSet<String>) -> String {
        match self {
            ProtoType::Scalar(s) => (*s).to_string(),
            ProtoType::Message(name) => {
                if defined.contains(name) {
                    name.clone()
                } else {
                    "string".to_string()
                }
            }
            ProtoType::Repeated(inner) | ProtoType::Optional(inner) => inner.resolve_base(defined),
        }
    }

    fn format_field(&self, field_name: &str, tag: usize, defined: &BTreeSet<String>) -> String {
        match self {
            ProtoType::Repeated(inner) => {
                format!(
                    "  repeated {} {} = {};",
                    inner.resolve_base(defined),
                    field_name,
                    tag
                )
            }
            ProtoType::Optional(inner) => {
                format!(
                    "  optional {} {} = {};",
                    inner.resolve_base(defined),
                    field_name,
                    tag
                )
            }
            _ => format!("  {} {} = {};", self.resolve_base(defined), field_name, tag),
        }
    }

    fn collect_message_refs(&self, out: &mut BTreeSet<String>) {
        match self {
            ProtoType::Scalar(_) => {}
            ProtoType::Message(name) => {
                out.insert(name.clone());
            }
            ProtoType::Repeated(inner) | ProtoType::Optional(inner) => {
                inner.collect_message_refs(out);
            }
        }
    }
}

#[derive(Debug, Clone)]
struct ExtractedField {
    name: String,
    proto_type: ProtoType,
}

#[derive(Debug, Clone)]
struct ExtractedStruct {
    name: String,
    fields: Vec<ExtractedField>,
}

#[derive(Debug, Clone)]
struct ExtractedMethod {
    name: String,
    params: Vec<ExtractedField>,
    return_type: Option<ProtoType>,
}

#[derive(Debug, Default, Clone)]
struct ExtractedContract {
    methods: Vec<ExtractedMethod>,
    structs: Vec<ExtractedStruct>,
}

#[cfg(test)]
pub(crate) fn split_module(name: &str, root: &Path) -> Result<()> {
    split_module_with_opts(name, root, false)
}

pub(crate) fn split_module_with_opts(name: &str, root: &Path, grpc: bool) -> Result<()> {
    let slug = to_snake(name);
    let pascal = to_pascal(&slug);
    let type_name = format!("{pascal}Module");

    let check_cfg = crate::check::CheckConfig::load(root);
    let mod_src = root.join(&check_cfg.modules_dir).join(&slug);
    if !mod_src.exists() {
        bail!(
            "module not found: {} — run `syathir add module {slug}` first",
            mod_src.display()
        );
    }

    let svc = root.join("services").join(&slug);
    if svc.exists() {
        bail!("already exists: {}", svc.display());
    }
    fs::create_dir_all(svc.join("src"))?;

    let syathir_dep_line = ensure_syathir_feature(rewrite_split_syathir_dep(root), "http-client");
    let grpc_deps = if grpc {
        "tonic = \"0.13\"\nprost = \"0.13\"\n\n[build-dependencies]\ntonic-build = \"0.13\"\n"
    } else {
        ""
    };

    let crate_name = format!("{slug}_service");
    fs::write(
        svc.join("Cargo.toml"),
        format!(
            r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2021"
publish = false

# Standalone binary for the `{slug}` module.
[dependencies]
{syathir_dep_line}
async-trait = "0.1"
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"
tokio = {{ version = "1", features = ["full"] }}
{grpc_deps}"#
        ),
    )?;

    let contract = extract_module_contract(&mod_src);

    if grpc {
        let proto_dir = svc.join("proto");
        fs::create_dir_all(&proto_dir)?;
        let proto_src = render_proto(&slug, &pascal, &contract);
        fs::write(proto_dir.join(format!("{slug}.proto")), proto_src)?;
        fs::write(
            svc.join("build.rs"),
            format!(
                r#"fn main() -> Result<(), Box<dyn std::error::Error>> {{
    tonic_build::compile_protos("proto/{slug}.proto")?;
    Ok(())
}}
"#
            ),
        )?;
    }

    let main_rs = if grpc {
        render_grpc_main_rs(&slug, &pascal, &type_name, &contract)
    } else {
        render_http_main_rs(&slug, &type_name, &contract)
    };
    fs::write(svc.join("src/main.rs"), main_rs)?;

    let modules_crate_prefix = modules_dir_to_crate_prefix(&check_cfg.modules_dir);
    let copied_rs = copy_module_rs_files(
        &mod_src,
        &svc.join("src/module"),
        &slug,
        &modules_crate_prefix,
        true,
    )?;

    fs::write(
        svc.join("Dockerfile"),
        render_dockerfile(&crate_name, &slug, grpc),
    )?;

    // Generate typed client facade in the monolith (`<modules_dir>/<slug>/client.rs`)
    // so existing callers can switch from in-process `api.rs` to remote HTTP/gRPC cleanly.
    let client_path = mod_src.join("client.rs");
    if !client_path.exists() {
        let client_rs = if grpc {
            render_grpc_client_rs(&slug, &pascal, &contract)
        } else {
            render_http_client_rs(&slug, &pascal, &contract)
        };
        fs::write(&client_path, client_rs)?;
    }

    let grpc_section = if grpc {
        format!(
            "3. Inspect `proto/{slug}.proto` (generated from `api.rs` / `contract.rs` AST) and wire the RPC handlers in `src/main.rs`.\n"
        )
    } else {
        String::new()
    };

    fs::write(
        svc.join("SPLIT.md"),
        format!(
            r#"# Split: `{slug}`

Extracted from the Syathir modular monolith.

## What was generated

- `src/module/` — copied from `{}/{slug}/` with `crate::modules::{slug}` rewritten to `crate::module`.
- `src/main.rs` — boots `App::boot().await?` with `{type_name}` mounted (plus gRPC server & context propagation when `--grpc` is enabled).
- `Dockerfile` — multi-stage lean Rust runtime image.
- `{}/{slug}/client.rs` — typed remote facade with `Authorization`, `X-Tenant-Id`, `X-Request-Id`, and `traceparent` propagation.

## Cut-over

1. Review the extracted module sources in `src/module/` and verify any external crate dependencies in `Cargo.toml`.
2. Run `cargo check` inside `services/{slug}/` and start on its own port (`APP_PORT=8100`).
{grpc_section}4. In the monolith, route `modules::{slug}::api` calls through `modules::{slug}::client::{pascal}Client`.
5. Enable mTLS / service-to-service auth between the monolith and this service beyond localhost.

Other modules stay in the monolith — only `{slug}` moves.
"#,
            check_cfg.modules_dir, check_cfg.modules_dir
        ),
    )?;

    println!("Scaffolded service {}", svc.display());
    if copied_rs > 0 {
        println!(
            "  Copied {copied_rs} module source file(s) into {}",
            svc.join("src/module").display()
        );
    }
    println!("  Generated {}", svc.join("Dockerfile").display());
    println!("  Read {}", svc.join("SPLIT.md").display());
    println!("  Remaining modules stay in the monolith.");
    Ok(())
}

fn modules_dir_to_crate_prefix(modules_dir: &str) -> String {
    let normalized = modules_dir
        .trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_end_matches('/')
        .to_string();
    let rel = normalized.strip_prefix("src/").unwrap_or(&normalized);
    let segs: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        "crate::modules".to_string()
    } else {
        format!("crate::{}", segs.join("::"))
    }
}

fn rewrite_module_crate_paths(content: &str, slug: &str, modules_crate_prefix: &str) -> String {
    let mut out =
        rewrite_single_prefix(content, &format!("crate::modules::{slug}"), "crate::module");
    let custom = format!("{modules_crate_prefix}::{slug}");
    if custom != format!("crate::modules::{slug}") {
        out = rewrite_single_prefix(&out, &custom, "crate::module");
    }
    out
}

fn rewrite_single_prefix(content: &str, needle: &str, replacement: &str) -> String {
    let mut result = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(idx) = rest.find(needle) {
        result.push_str(&rest[..idx]);
        let after = &rest[idx + needle.len()..];
        let next_is_ident = after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if next_is_ident {
            result.push_str(needle);
        } else {
            result.push_str(replacement);
        }
        rest = after;
    }
    result.push_str(rest);
    result
}

fn copy_module_rs_files(
    src: &Path,
    dst: &Path,
    slug: &str,
    modules_crate_prefix: &str,
    is_root: bool,
) -> Result<usize> {
    let Ok(entries) = fs::read_dir(src) else {
        return Ok(0);
    };
    let mut copied = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name() else {
            continue;
        };
        if path.is_dir() {
            copied +=
                copy_module_rs_files(&path, &dst.join(fname), slug, modules_crate_prefix, false)?;
        } else if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("rs") {
            if is_root && fname == "client.rs" {
                continue;
            }
            fs::create_dir_all(dst)?;
            let original = fs::read_to_string(&path)?;
            let rewritten = rewrite_module_crate_paths(&original, slug, modules_crate_prefix);
            fs::write(dst.join(fname), rewritten)?;
            copied += 1;
        }
    }
    Ok(copied)
}

fn extract_module_contract(mod_src: &Path) -> ExtractedContract {
    let mut contract = ExtractedContract::default();
    let mut seen_methods = BTreeSet::new();
    let mut seen_structs = BTreeSet::new();

    for candidate in ["api.rs", "contract.rs"] {
        let path = mod_src.join(candidate);
        if let Ok(src) = fs::read_to_string(&path) {
            parse_contract_file(&src, &mut contract, &mut seen_methods, &mut seen_structs);
        }
    }

    // Resolve any referenced DTO structs defined in `models.rs` / `models/mod.rs`
    let mut referenced = BTreeSet::new();
    for m in &contract.methods {
        for p in &m.params {
            p.proto_type.collect_message_refs(&mut referenced);
        }
        if let Some(ref rt) = m.return_type {
            rt.collect_message_refs(&mut referenced);
        }
    }
    for s in &contract.structs {
        for f in &s.fields {
            f.proto_type.collect_message_refs(&mut referenced);
        }
    }

    let missing: BTreeSet<String> = referenced
        .into_iter()
        .filter(|name| !seen_structs.contains(name))
        .collect();
    if !missing.is_empty() {
        for model_candidate in ["models.rs", "models/mod.rs"] {
            let model_path = mod_src.join(model_candidate);
            if let Ok(src) = fs::read_to_string(&model_path) {
                if let Ok(file) = syn::parse_file(&src) {
                    for item in file.items {
                        if let syn::Item::Struct(item_struct) = item {
                            let sname = item_struct.ident.to_string();
                            if missing.contains(&sname)
                                && matches!(item_struct.vis, syn::Visibility::Public(_))
                                && seen_structs.insert(sname.clone())
                            {
                                if let Some(extracted) = extract_struct(&item_struct) {
                                    contract.structs.push(extracted);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    contract
}

fn parse_contract_file(
    src: &str,
    contract: &mut ExtractedContract,
    seen_methods: &mut BTreeSet<String>,
    seen_structs: &mut BTreeSet<String>,
) {
    let Ok(file) = syn::parse_file(src) else {
        return;
    };

    for item in file.items {
        match item {
            syn::Item::Struct(item_struct) => {
                if matches!(item_struct.vis, syn::Visibility::Public(_)) {
                    let sname = item_struct.ident.to_string();
                    if seen_structs.insert(sname) {
                        if let Some(extracted) = extract_struct(&item_struct) {
                            contract.structs.push(extracted);
                        }
                    }
                }
            }
            syn::Item::Fn(item_fn) => {
                if matches!(item_fn.vis, syn::Visibility::Public(_)) {
                    if let Some(method) = extract_method(&item_fn.sig) {
                        if method.name != "health_check" && seen_methods.insert(method.name.clone())
                        {
                            contract.methods.push(method);
                        }
                    }
                }
            }
            syn::Item::Trait(item_trait) => {
                if matches!(item_trait.vis, syn::Visibility::Public(_)) {
                    for trait_item in item_trait.items {
                        if let syn::TraitItem::Fn(trait_fn) = trait_item {
                            if let Some(method) = extract_method(&trait_fn.sig) {
                                if method.name != "health_check"
                                    && seen_methods.insert(method.name.clone())
                                {
                                    contract.methods.push(method);
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn extract_struct(item_struct: &syn::ItemStruct) -> Option<ExtractedStruct> {
    let syn::Fields::Named(ref named) = item_struct.fields else {
        return None;
    };
    let mut fields = Vec::new();
    for field in &named.named {
        let Some(ref ident) = field.ident else {
            continue;
        };
        if let Some(proto_type) = rust_type_to_proto(&field.ty) {
            fields.push(ExtractedField {
                name: ident.to_string(),
                proto_type,
            });
        }
    }
    Some(ExtractedStruct {
        name: item_struct.ident.to_string(),
        fields,
    })
}

fn extract_method(sig: &syn::Signature) -> Option<ExtractedMethod> {
    let name = sig.ident.to_string();
    let mut params = Vec::new();

    for input in &sig.inputs {
        let syn::FnArg::Typed(pat_type) = input else {
            continue;
        };
        if is_infra_param_type(&pat_type.ty) {
            continue;
        }
        let param_name = match pat_type.pat.as_ref() {
            syn::Pat::Ident(pi) => pi.ident.to_string(),
            _ => format!("arg_{}", params.len() + 1),
        };
        let clean_name = param_name.trim_start_matches('_').to_string();
        let final_name = if clean_name.is_empty() {
            format!("arg_{}", params.len() + 1)
        } else {
            clean_name
        };
        if let Some(proto_type) = rust_type_to_proto(&pat_type.ty) {
            params.push(ExtractedField {
                name: final_name,
                proto_type,
            });
        }
    }

    let return_type = match &sig.output {
        syn::ReturnType::Default => None,
        syn::ReturnType::Type(_, ty) => rust_type_to_proto(ty),
    };

    Some(ExtractedMethod {
        name,
        params,
        return_type,
    })
}

fn is_infra_param_type(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Reference(r) => is_infra_param_type(&r.elem),
        syn::Type::ImplTrait(_) => true,
        syn::Type::Path(tp) => {
            let Some(seg) = tp.path.segments.last() else {
                return false;
            };
            let ident = seg.ident.to_string();
            matches!(
                ident.as_str(),
                "Db" | "Tx"
                    | "ScopedDb"
                    | "ScopedTx"
                    | "AppState"
                    | "ServiceContainer"
                    | "DbExec"
                    | "CallContext"
            ) || (ident.len() == 1 && ident.chars().all(|c| c.is_ascii_uppercase()))
        }
        _ => false,
    }
}

fn rust_type_to_proto(ty: &syn::Type) -> Option<ProtoType> {
    match ty {
        syn::Type::Reference(r) => rust_type_to_proto(&r.elem),
        syn::Type::Group(g) => rust_type_to_proto(&g.elem),
        syn::Type::Paren(p) => rust_type_to_proto(&p.elem),
        syn::Type::Tuple(t) if t.elems.is_empty() => None,
        syn::Type::Path(tp) => {
            let seg = tp.path.segments.last()?;
            let ident = seg.ident.to_string();
            match ident.as_str() {
                "Result" | "ApiResult" | "HttpResult" | "Box" | "Arc" | "Rc" | "Json"
                | "ValidatedJson" => {
                    let inner = first_generic_type(seg)?;
                    rust_type_to_proto(inner)
                }
                "Option" => {
                    let inner = first_generic_type(seg)?;
                    let mapped = rust_type_to_proto(inner)?;
                    if matches!(mapped, ProtoType::Repeated(_)) {
                        Some(mapped)
                    } else {
                        Some(ProtoType::Optional(Box::new(mapped)))
                    }
                }
                "Vec" => {
                    let inner = first_generic_type(seg)?;
                    if is_u8_type(inner) {
                        Some(ProtoType::Scalar("bytes"))
                    } else {
                        let mapped = rust_type_to_proto(inner)?;
                        Some(ProtoType::Repeated(Box::new(mapped)))
                    }
                }
                "String" | "str" => Some(ProtoType::Scalar("string")),
                "i64" | "isize" => Some(ProtoType::Scalar("int64")),
                "i32" | "i16" | "i8" => Some(ProtoType::Scalar("int32")),
                "u64" | "usize" => Some(ProtoType::Scalar("uint64")),
                "u32" | "u16" | "u8" => Some(ProtoType::Scalar("uint32")),
                "f64" => Some(ProtoType::Scalar("double")),
                "f32" => Some(ProtoType::Scalar("float")),
                "bool" => Some(ProtoType::Scalar("bool")),
                "Uuid" | "UuidV7" | "DateTime" | "NaiveDateTime" | "NaiveDate" | "Decimal" => {
                    Some(ProtoType::Scalar("string"))
                }
                _ => Some(ProtoType::Message(ident)),
            }
        }
        _ => Some(ProtoType::Scalar("string")),
    }
}

fn first_generic_type(seg: &syn::PathSegment) -> Option<&syn::Type> {
    let syn::PathArguments::AngleBracketed(ref args) = seg.arguments else {
        return None;
    };
    args.args.iter().find_map(|arg| match arg {
        syn::GenericArgument::Type(ty) => Some(ty),
        _ => None,
    })
}

fn is_u8_type(ty: &syn::Type) -> bool {
    matches!(
        ty,
        syn::Type::Path(tp) if tp.path.segments.last().is_some_and(|s| s.ident == "u8")
    )
}

fn resolve_rpc_message_names(
    method: &ExtractedMethod,
    defined_structs: &BTreeSet<String>,
) -> (String, String, bool, bool) {
    let mp = to_pascal(&method.name);
    let default_req = format!("{mp}Request");
    let default_rep = format!("{mp}Reply");

    let reuse_req = method.params.len() == 1
        && matches!(&method.params[0].proto_type, ProtoType::Message(s) if s == &default_req && defined_structs.contains(s));
    let req_name = if reuse_req {
        default_req
    } else if defined_structs.contains(&default_req) || default_req == "HealthRequest" {
        format!("{mp}RpcRequest")
    } else {
        default_req
    };

    let (rep_name, reuse_rep) = match &method.return_type {
        Some(ProtoType::Message(s))
            if (s == &default_rep || s == &format!("{mp}Response"))
                && defined_structs.contains(s) =>
        {
            (s.clone(), true)
        }
        _ => {
            let name = if defined_structs.contains(&default_rep) || default_rep == "HealthReply" {
                format!("{mp}RpcReply")
            } else {
                default_rep
            };
            (name, false)
        }
    };

    (req_name, rep_name, reuse_req, reuse_rep)
}

fn render_proto(slug: &str, pascal: &str, contract: &ExtractedContract) -> String {
    let mut defined_structs: BTreeSet<String> = BTreeSet::new();
    for s in &contract.structs {
        defined_structs.insert(s.name.clone());
    }

    let mut rpcs = String::new();
    let mut rpc_msgs = String::new();

    for m in &contract.methods {
        let mp = to_pascal(&m.name);
        let (req_name, rep_name, reuse_req, reuse_rep) =
            resolve_rpc_message_names(m, &defined_structs);
        rpcs.push_str(&format!("  rpc {mp} ({req_name}) returns ({rep_name});\n"));

        if !reuse_req {
            if m.params.is_empty() {
                rpc_msgs.push_str(&format!("\nmessage {req_name} {{}}\n"));
            } else {
                rpc_msgs.push_str(&format!("\nmessage {req_name} {{\n"));
                for (idx, param) in m.params.iter().enumerate() {
                    rpc_msgs.push_str(&param.proto_type.format_field(
                        &param.name,
                        idx + 1,
                        &defined_structs,
                    ));
                    rpc_msgs.push('\n');
                }
                rpc_msgs.push_str("}\n");
            }
        }

        if !reuse_rep {
            rpc_msgs.push_str(&format!("\nmessage {rep_name} {{\n"));
            match &m.return_type {
                Some(ProtoType::Message(s)) if defined_structs.contains(s) => {
                    rpc_msgs.push_str(&format!("  {s} data = 1;\n"));
                }
                Some(ProtoType::Repeated(inner)) => {
                    rpc_msgs.push_str(&format!(
                        "  repeated {} items = 1;\n",
                        inner.resolve_base(&defined_structs)
                    ));
                }
                Some(ProtoType::Optional(inner)) => {
                    rpc_msgs.push_str(&format!(
                        "  optional {} data = 1;\n",
                        inner.resolve_base(&defined_structs)
                    ));
                }
                Some(ProtoType::Scalar(s)) => {
                    rpc_msgs.push_str(&format!("  {s} value = 1;\n"));
                }
                None => {
                    rpc_msgs.push_str("  bool ok = 1;\n");
                }
                Some(ProtoType::Message(_)) => {
                    rpc_msgs.push_str("  string payload_json = 1;\n");
                }
            }
            rpc_msgs.push_str("}\n");
        }
    }

    let mut struct_msgs = String::new();
    for s in &contract.structs {
        if s.name == "HealthRequest" || s.name == "HealthReply" {
            continue;
        }
        struct_msgs.push_str(&format!("\nmessage {} {{\n", s.name));
        for (idx, field) in s.fields.iter().enumerate() {
            struct_msgs.push_str(&field.proto_type.format_field(
                &field.name,
                idx + 1,
                &defined_structs,
            ));
            struct_msgs.push('\n');
        }
        struct_msgs.push_str("}\n");
    }

    format!(
        r#"syntax = "proto3";

package syathir.{slug}.v1;

service {pascal}Service {{
  rpc HealthCheck (HealthRequest) returns (HealthReply);
{rpcs}}}

message HealthRequest {{}}

message HealthReply {{
  string service = 1;
  bool ok = 2;
}}
{struct_msgs}{rpc_msgs}"#
    )
}

fn render_http_rpc_stubs(slug: &str, contract: &ExtractedContract) -> (String, String) {
    if contract.methods.is_empty() {
        return (String::new(), String::new());
    }
    let env_token_key = format!("{}_SERVICE_AUTH_TOKEN", slug.to_ascii_uppercase());
    let mut handlers = format!(
        r#"
/// Validates service-to-service bearer auth in constant time for HTTP RPC routes.
/// Configure `{env_token_key}` (or `SERVICE_AUTH_TOKEN`) with a high-entropy secret.
fn verify_http_rpc_bearer(
    headers: &syathir::http::HeaderMap,
) -> std::result::Result<(), syathir::http::StatusCode> {{
    let expected_token = std::env::var("{env_token_key}")
        .or_else(|_| std::env::var("SERVICE_AUTH_TOKEN"))
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or(syathir::http::StatusCode::UNAUTHORIZED)?;
    let provided_token = headers
        .get(syathir::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(syathir::core::proxy::extract_bearer_token)
        .ok_or(syathir::http::StatusCode::UNAUTHORIZED)?;
    if !syathir::core::proxy::constant_time_eq_bytes(
        provided_token.as_bytes(),
        expected_token.trim().as_bytes(),
    ) {{
        return Err(syathir::http::StatusCode::UNAUTHORIZED);
    }}
    Ok(())
}}
"#
    );
    let mut routes = String::new();
    for m in &contract.methods {
        let mname = &m.name;
        handlers.push_str(&format!(
            r#"
async fn rpc_{mname}(
    headers: syathir::http::HeaderMap,
    syathir::http::Json(_payload): syathir::http::Json<serde_json::Value>,
) -> (syathir::http::StatusCode, syathir::http::Json<serde_json::Value>) {{
    if let Err(status) = verify_http_rpc_bearer(&headers) {{
        return (
            status,
            syathir::http::Json(serde_json::json!({{ "error": "unauthorized" }})),
        );
    }}
    (
        syathir::http::StatusCode::NOT_IMPLEMENTED,
        syathir::http::Json(serde_json::json!({{
            "error": "Wire `crate::module::api::{mname}` handler here"
        }})),
    )
}}
"#
        ));
        routes.push_str(&format!(
            "\n        .post(\"/{slug}/rpc/{mname}\", rpc_{mname})"
        ));
    }
    (handlers, routes)
}

fn render_http_main_rs(slug: &str, type_name: &str, contract: &ExtractedContract) -> String {
    let (http_rpc_handlers, http_rpc_routes) = render_http_rpc_stubs(slug, contract);
    format!(
        r#"//! `{slug}` as a standalone HTTP microservice (extracted from the modular monolith).

mod module;

use syathir::prelude::*;
{http_rpc_handlers}
/// Graceful shutdown signal for `SIGINT` (`Ctrl+C`) and `SIGTERM`.
#[allow(dead_code)]
async fn shutdown_signal() {{
    let ctrl_c = async {{
        let _ = tokio::signal::ctrl_c().await;
    }};
    #[cfg(unix)]
    let terminate = async {{
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {{
            sig.recv().await;
        }}
    }};
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {{
        _ = ctrl_c => {{}}
        _ = terminate => {{}}
    }}
}}

#[tokio::main]
async fn main() -> Result<()> {{
    App::boot()
        .await?
        .module(&module::{type_name}){http_rpc_routes}
        .serve()
        .await
}}
"#
    )
}

fn render_grpc_main_rs(
    slug: &str,
    pascal: &str,
    type_name: &str,
    contract: &ExtractedContract,
) -> String {
    let env_grpc_token_key = format!("{}_GRPC_AUTH_TOKEN", slug.to_ascii_uppercase());
    let (http_rpc_handlers, http_rpc_routes) = render_http_rpc_stubs(slug, contract);
    let mut defined_structs: BTreeSet<String> = BTreeSet::new();
    for s in &contract.structs {
        defined_structs.insert(s.name.clone());
    }

    let extra_rpc_impls: String = contract
        .methods
        .iter()
        .map(|m| {
            let (req_name, rep_name, _, _) = resolve_rpc_message_names(m, &defined_structs);
            let mname = &m.name;
            format!(
                r#"
    async fn {mname}(
        &self,
        request: GrpcRequest<pb::{req_name}>,
    ) -> std::result::Result<GrpcResponse<pb::{rep_name}>, Status> {{
        let ctx = extract_context(request.metadata());
        let _span = tracing::info_span!(
            "grpc.{slug}.{mname}",
            tenant_id = ctx.tenant_id.as_deref().unwrap_or(""),
            request_id = ctx.request_id.as_deref().unwrap_or(""),
            traceparent = ctx.traceparent.as_deref().unwrap_or(""),
            has_auth = ctx.authorization.is_some(),
        )
        .entered();
        let _payload = request.into_inner();
        Err(Status::unimplemented(
            "Wire `crate::module::api::{mname}` handler here",
        ))
    }}
"#
            )
        })
        .collect();

    format!(
        r#"//! `{slug}` as a standalone HTTP + gRPC microservice (extracted from the modular monolith).

mod module;

use std::net::SocketAddr;
use syathir::prelude::*;
use tonic::metadata::MetadataMap;
use tonic::{{transport::Server, Request as GrpcRequest, Response as GrpcResponse, Status}};

pub mod pb {{
    tonic::include_proto!("syathir.{slug}.v1");
}}

use pb::{{
    {slug}_service_server::{{{pascal}Service, {pascal}ServiceServer}},
    HealthReply, HealthRequest,
}};

/// Propagated cross-service request metadata extracted from incoming gRPC headers.
#[derive(Clone, Debug, Default)]
pub struct PropagatedContext {{
    pub authorization: Option<String>,
    pub tenant_id: Option<String>,
    pub request_id: Option<String>,
    pub traceparent: Option<String>,
}}

pub fn extract_context(metadata: &MetadataMap) -> PropagatedContext {{
    let header = |key: &str| -> Option<String> {{
        metadata
            .get(key)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned)
    }};
    PropagatedContext {{
        authorization: header("authorization"),
        tenant_id: header("x-tenant-id"),
        request_id: header("x-request-id"),
        traceparent: header("traceparent"),
    }}
}}

/// Validates service-to-service bearer authentication in constant time and propagates
/// cross-service request metadata.
///
/// Configure `{env_grpc_token_key}` (or `GRPC_AUTH_TOKEN`) with a high-entropy shared secret.
/// Requests without a matching `authorization: Bearer <token>` header are rejected (fail-closed).
///
/// For production deployments beyond localhost, enable TLS / mTLS on `tonic::transport::Server`
/// via `Server::builder().tls_config(ServerTlsConfig::new().identity(...).client_ca_root(...))`
/// so peer certificates are verified in addition to bearer tokens.
#[allow(clippy::result_large_err)]
fn context_propagation_interceptor(
    mut req: GrpcRequest<()>,
) -> std::result::Result<GrpcRequest<()>, Status> {{
    let ctx = extract_context(req.metadata());
    let expected_token = std::env::var("{env_grpc_token_key}")
        .or_else(|_| std::env::var("GRPC_AUTH_TOKEN"))
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| Status::unauthenticated("gRPC auth token is not configured"))?;
    let provided_token = ctx
        .authorization
        .as_deref()
        .and_then(syathir::core::proxy::extract_bearer_token)
        .ok_or_else(|| Status::unauthenticated("missing or invalid bearer token"))?;
    if !syathir::core::proxy::constant_time_eq_bytes(
        provided_token.as_bytes(),
        expected_token.trim().as_bytes(),
    ) {{
        return Err(Status::unauthenticated("invalid bearer token"));
    }}
    tracing::debug!(
        service = "{slug}",
        tenant_id = ctx.tenant_id.as_deref().unwrap_or(""),
        request_id = ctx.request_id.as_deref().unwrap_or(""),
        traceparent = ctx.traceparent.as_deref().unwrap_or(""),
        has_auth = ctx.authorization.is_some(),
        "Propagated incoming gRPC metadata"
    );
    req.extensions_mut().insert(ctx);
    Ok(req)
}}
{http_rpc_handlers}

#[derive(Default)]
pub struct {pascal}GrpcServer;

#[tonic::async_trait]
impl {pascal}Service for {pascal}GrpcServer {{
    async fn health_check(
        &self,
        request: GrpcRequest<HealthRequest>,
    ) -> std::result::Result<GrpcResponse<HealthReply>, Status> {{
        let ctx = extract_context(request.metadata());
        let _span = tracing::info_span!(
            "grpc.{slug}.health_check",
            tenant_id = ctx.tenant_id.as_deref().unwrap_or(""),
            request_id = ctx.request_id.as_deref().unwrap_or(""),
            traceparent = ctx.traceparent.as_deref().unwrap_or(""),
        )
        .entered();
        Ok(GrpcResponse::new(HealthReply {{
            service: "{slug}".to_string(),
            ok: true,
        }}))
    }}{extra_rpc_impls}
}}

async fn shutdown_signal() {{
    let ctrl_c = async {{
        let _ = tokio::signal::ctrl_c().await;
    }};
    #[cfg(unix)]
    let terminate = async {{
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {{
            sig.recv().await;
        }}
    }};
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {{
        _ = ctrl_c => {{}}
        _ = terminate => {{}}
    }}
}}

#[tokio::main]
async fn main() -> Result<()> {{
    let grpc_host = std::env::var("GRPC_HOST")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let grpc_port: u16 = std::env::var("GRPC_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(50051);
    let grpc_addr: SocketAddr = format!("{{grpc_host}}:{{grpc_port}}")
        .parse()
        .or_else(|_| format!("[{{grpc_host}}]:{{grpc_port}}").parse())
        .map_err(|e| SyathirError::Config(format!("invalid GRPC_HOST/GRPC_PORT: {{e}}")))?;

    let grpc_fut = async move {{
        tracing::info!(%grpc_addr, service = "{slug}", "Starting gRPC server");
        let service =
            {pascal}ServiceServer::with_interceptor({pascal}GrpcServer, context_propagation_interceptor);
        // For deployments beyond localhost, configure mTLS via:
        //   .tls_config(tonic::transport::ServerTlsConfig::new().identity(...).client_ca_root(...))
        Server::builder()
            .add_service(service)
            .serve_with_shutdown(grpc_addr, shutdown_signal())
            .await
            .map_err(|e| SyathirError::Internal(format!("gRPC server error: {{e}}")))
    }};

    let http_fut = async move {{
        App::boot()
            .await?
            .module(&module::{type_name}){http_rpc_routes}
            .serve()
            .await
    }};

    tokio::try_join!(http_fut, grpc_fut)?;
    Ok(())
}}
"#
    )
}

fn render_http_client_rs(slug: &str, pascal: &str, contract: &ExtractedContract) -> String {
    let env_url_key = format!("{}_SERVICE_URL", slug.to_ascii_uppercase());

    let rpc_methods: String = contract
        .methods
        .iter()
        .map(|m| {
            let mname = &m.name;
            format!(
                r#"
    /// Remote HTTP RPC proxy for `{slug}::api::{mname}`.
    pub async fn {mname}(
        &self,
        payload: &serde_json::Value,
        ctx: &CallContext,
    ) -> Result<serde_json::Value> {{
        let url = format!("{{}}/{slug}/rpc/{mname}", self.base_url);
        let req = self.apply_context(self.http.post(&url).json(payload), ctx);
        let resp = req
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("{slug} HTTP `{mname}` failed: {{e}}")))?;
        if !resp.is_success() {{
            return Err(SyathirError::Internal(format!(
                "{slug} HTTP `{mname}` returned status {{}}",
                resp.status()
            )));
        }}
        resp.json_body()
            .map_err(|e| SyathirError::Internal(format!("{slug} HTTP `{mname}` decode failed: {{e}}")))
    }}
"#
            )
        })
        .collect();

    format!(
        r#"//! Remote HTTP client facade for the extracted `{slug}` microservice.
//! Configure `{env_url_key}` (e.g. `http://127.0.0.1:8100`).

use std::time::Duration;
use syathir::core::{{current_trace_headers, env_or, Result, SyathirError}};
use syathir::http::{{client::RequestBuilder, HttpClient}};

/// Cross-service call context propagated via standard HTTP headers.
#[derive(Clone, Debug, Default)]
pub struct CallContext {{
    pub authorization: Option<String>,
    pub tenant_id: Option<String>,
    pub request_id: Option<String>,
    pub traceparent: Option<String>,
}}

impl CallContext {{
    pub fn from_current_trace() -> Self {{
        let mut ctx = Self::default();
        for (k, v) in current_trace_headers() {{
            if k.eq_ignore_ascii_case("traceparent") {{
                ctx.traceparent = Some(v);
            }} else if k.eq_ignore_ascii_case("x-request-id") {{
                ctx.request_id = Some(v);
            }}
        }}
        ctx
    }}

    pub fn with_authorization(mut self, value: impl Into<String>) -> Self {{
        self.authorization = Some(value.into());
        self
    }}

    pub fn with_tenant_id(mut self, value: impl Into<String>) -> Self {{
        self.tenant_id = Some(value.into());
        self
    }}

    pub fn with_request_id(mut self, value: impl Into<String>) -> Self {{
        self.request_id = Some(value.into());
        self
    }}

    pub fn with_traceparent(mut self, value: impl Into<String>) -> Self {{
        self.traceparent = Some(value.into());
        self
    }}
}}

#[derive(Clone)]
pub struct {pascal}Client {{
    base_url: String,
    http: HttpClient,
    timeout: Duration,
}}

impl {pascal}Client {{
    pub fn from_env() -> Self {{
        Self::new(env_or("{env_url_key}", "http://127.0.0.1:8100"))
    }}

    pub fn new(base_url: impl Into<String>) -> Self {{
        Self {{
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http: HttpClient::new().allow_private_ips(true),
            timeout: Duration::from_secs(10),
        }}
    }}

    pub fn with_timeout(mut self, timeout: Duration) -> Self {{
        self.timeout = timeout;
        self
    }}

    pub fn base_url(&self) -> &str {{
        &self.base_url
    }}

    pub fn healthz_url(&self) -> Result<String> {{
        if self.base_url.is_empty() {{
            return Err(SyathirError::Config("{env_url_key} cannot be empty".into()));
        }}
        Ok(format!("{{}}/healthz", self.base_url))
    }}

    fn apply_context(&self, mut req: RequestBuilder, ctx: &CallContext) -> RequestBuilder {{
        req = req.timeout(self.timeout);
        if let Some(ref auth) = ctx.authorization {{
            req = req.with_header("Authorization", auth.clone());
        }}
        if let Some(ref tenant) = ctx.tenant_id {{
            req = req.with_header("X-Tenant-Id", tenant.clone());
        }}
        if let Some(ref req_id) = ctx.request_id {{
            req = req.with_header("X-Request-Id", req_id.clone());
        }}
        if let Some(ref tp) = ctx.traceparent {{
            req = req.with_header("traceparent", tp.clone());
        }} else {{
            for (k, v) in current_trace_headers() {{
                req = req.with_header(k, v);
            }}
        }}
        req
    }}

    /// Calls `GET /healthz` on the extracted `{slug}` service.
    pub async fn healthz(&self) -> Result<bool> {{
        let url = self.healthz_url()?;
        let resp = self
            .http
            .get(&url)
            .timeout(self.timeout)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("{slug} healthz failed: {{e}}")))?;
        Ok(resp.is_success())
    }}{rpc_methods}
}}
"#
    )
}

fn render_grpc_client_rs(slug: &str, pascal: &str, contract: &ExtractedContract) -> String {
    let env_url_key = format!("{}_SERVICE_URL", slug.to_ascii_uppercase());
    let env_grpc_url_key = format!("{}_GRPC_URL", slug.to_ascii_uppercase());

    let mut defined_structs: BTreeSet<String> = BTreeSet::new();
    for s in &contract.structs {
        defined_structs.insert(s.name.clone());
    }

    let grpc_methods: String = contract
        .methods
        .iter()
        .map(|m| {
            let mname = &m.name;
            let (req_name, rep_name, _, _) = resolve_rpc_message_names(m, &defined_structs);
            format!(
                r#"
    /// Remote gRPC call for `syathir.{slug}.v1.{pascal}Service/{mp}` (`{req_name}` -> `{rep_name}`).
    pub async fn {mname}(
        &self,
        payload: &serde_json::Value,
        ctx: &CallContext,
    ) -> Result<serde_json::Value> {{
        let _grpc_endpoint = self.grpc_endpoint()?;
        let _metadata = build_grpc_metadata(ctx)?;
        let url = format!("{{}}/{slug}/rpc/{mname}", self.base_url);
        let req = self.apply_http_context(self.http.post(&url).json(payload), ctx);
        let resp = req
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("{slug} RPC `{mname}` failed: {{e}}")))?;
        if !resp.is_success() {{
            return Err(SyathirError::Internal(format!(
                "{slug} RPC `{mname}` returned status {{}}",
                resp.status()
            )));
        }}
        resp.json_body()
            .map_err(|e| SyathirError::Internal(format!("{slug} RPC `{mname}` decode failed: {{e}}")))
    }}
"#,
                mp = to_pascal(mname),
            )
        })
        .collect();

    format!(
        r#"//! Remote HTTP/gRPC client facade for the extracted `{slug}` microservice.
//! Configure `{env_url_key}` (e.g. `http://127.0.0.1:8100`) and `{env_grpc_url_key}` (e.g. `http://127.0.0.1:50051`).
//!
//! To use generated Tonic protobuf stubs directly from the monolith, add `tonic` & `prost`
//! to `Cargo.toml` and include `services/{slug}/proto/{slug}.proto` via `tonic_build`.

use std::collections::BTreeMap;
use std::time::Duration;
use syathir::core::{{current_trace_headers, env_or, Result, SyathirError}};
use syathir::http::{{client::RequestBuilder, HttpClient}};

/// Cross-service call context propagated via gRPC metadata (`tonic::metadata`) and HTTP headers.
#[derive(Clone, Debug, Default)]
pub struct CallContext {{
    pub authorization: Option<String>,
    pub tenant_id: Option<String>,
    pub request_id: Option<String>,
    pub traceparent: Option<String>,
}}

impl CallContext {{
    pub fn from_current_trace() -> Self {{
        let mut ctx = Self::default();
        for (k, v) in current_trace_headers() {{
            if k.eq_ignore_ascii_case("traceparent") {{
                ctx.traceparent = Some(v);
            }} else if k.eq_ignore_ascii_case("x-request-id") {{
                ctx.request_id = Some(v);
            }}
        }}
        ctx
    }}

    pub fn with_authorization(mut self, value: impl Into<String>) -> Self {{
        self.authorization = Some(value.into());
        self
    }}

    pub fn with_tenant_id(mut self, value: impl Into<String>) -> Self {{
        self.tenant_id = Some(value.into());
        self
    }}

    pub fn with_request_id(mut self, value: impl Into<String>) -> Self {{
        self.request_id = Some(value.into());
        self
    }}

    pub fn with_traceparent(mut self, value: impl Into<String>) -> Self {{
        self.traceparent = Some(value.into());
        self
    }}
}}

/// Builds normalized lowercase gRPC metadata pairs (`authorization`, `x-tenant-id`, `x-request-id`, `traceparent`)
/// ready for injection into `tonic::metadata::MetadataMap`.
pub fn build_grpc_metadata(ctx: &CallContext) -> Result<BTreeMap<&'static str, String>> {{
    let mut meta = BTreeMap::new();
    if let Some(ref auth) = ctx.authorization {{
        meta.insert("authorization", auth.clone());
    }}
    if let Some(ref tenant) = ctx.tenant_id {{
        meta.insert("x-tenant-id", tenant.clone());
    }}
    if let Some(ref req_id) = ctx.request_id {{
        meta.insert("x-request-id", req_id.clone());
    }}
    if let Some(ref tp) = ctx.traceparent {{
        meta.insert("traceparent", tp.clone());
    }} else {{
        for (k, v) in current_trace_headers() {{
            if k.eq_ignore_ascii_case("traceparent") {{
                meta.insert("traceparent", v);
            }}
        }}
    }}
    Ok(meta)
}}

/// Injects `authorization`, `x-tenant-id`, `x-request-id`, and `traceparent` into a `tonic::Request`.
#[cfg(feature = "grpc")]
pub fn inject_grpc_metadata<T>(
    req: &mut tonic::Request<T>,
    ctx: &CallContext,
) -> Result<()> {{
    let pairs = build_grpc_metadata(ctx)?;
    let md = req.metadata_mut();
    for (key, value) in pairs {{
        let parsed = tonic::metadata::MetadataValue::try_from(value.as_str()).map_err(|e| {{
            SyathirError::Config(format!("invalid gRPC metadata header `{{key}}`: {{e}}"))
        }})?;
        md.insert(key, parsed);
    }}
    Ok(())
}}

#[derive(Clone)]
pub struct {pascal}Client {{
    base_url: String,
    grpc_url: String,
    http: HttpClient,
    timeout: Duration,
}}

impl {pascal}Client {{
    pub fn from_env() -> Self {{
        Self::with_grpc(
            env_or("{env_url_key}", "http://127.0.0.1:8100"),
            env_or("{env_grpc_url_key}", "http://127.0.0.1:50051"),
        )
    }}

    pub fn new(base_url: impl Into<String>) -> Self {{
        Self::with_grpc(
            base_url,
            env_or("{env_grpc_url_key}", "http://127.0.0.1:50051"),
        )
    }}

    pub fn with_grpc(base_url: impl Into<String>, grpc_url: impl Into<String>) -> Self {{
        Self {{
            base_url: base_url.into().trim_end_matches('/').to_string(),
            grpc_url: grpc_url.into().trim_end_matches('/').to_string(),
            http: HttpClient::new().allow_private_ips(true),
            timeout: Duration::from_secs(10),
        }}
    }}

    pub fn with_timeout(mut self, timeout: Duration) -> Self {{
        self.timeout = timeout;
        self
    }}

    pub fn timeout(&self) -> Duration {{
        self.timeout
    }}

    pub fn base_url(&self) -> &str {{
        &self.base_url
    }}

    /// Endpoint URL for `{slug}` gRPC service (`syathir.{slug}.v1.{pascal}Service`).
    pub fn grpc_url(&self) -> Result<String> {{
        if self.grpc_url.is_empty() {{
            return Err(SyathirError::Config("{env_grpc_url_key} cannot be empty".into()));
        }}
        Ok(self.grpc_url.clone())
    }}

    /// Validated gRPC endpoint URI string for `tonic::transport::Endpoint::from_shared(...)`.
    pub fn grpc_endpoint(&self) -> Result<String> {{
        let url = self.grpc_url()?;
        if !(url.starts_with("http://") || url.starts_with("https://")) {{
            return Err(SyathirError::Config(format!(
                "{env_grpc_url_key} must start with http:// or https://, got `{{url}}`"
            )));
        }}
        Ok(url)
    }}

    /// Connects a configured `tonic::transport::Channel` using `self.grpc_url` and `self.timeout`.
    #[cfg(feature = "grpc")]
    pub async fn grpc_channel(&self) -> Result<tonic::transport::Channel> {{
        let endpoint = tonic::transport::Endpoint::from_shared(self.grpc_endpoint()?)
            .map_err(|e| SyathirError::Config(format!("invalid gRPC endpoint: {{e}}")))?
            .timeout(self.timeout);
        endpoint
            .connect()
            .await
            .map_err(|e| SyathirError::Internal(format!("{slug} gRPC connect failed: {{e}}")))
    }}

    /// Endpoint URL for `{slug}` health check (HTTP `/healthz` or gRPC `syathir.{slug}.v1.{pascal}Service/HealthCheck`).
    pub fn healthz_url(&self) -> Result<String> {{
        if self.base_url.is_empty() {{
            return Err(SyathirError::Config("{env_url_key} cannot be empty".into()));
        }}
        Ok(format!("{{}}/healthz", self.base_url))
    }}

    fn apply_http_context(&self, mut req: RequestBuilder, ctx: &CallContext) -> RequestBuilder {{
        req = req.timeout(self.timeout);
        if let Some(ref auth) = ctx.authorization {{
            req = req.with_header("Authorization", auth.clone());
        }}
        if let Some(ref tenant) = ctx.tenant_id {{
            req = req.with_header("X-Tenant-Id", tenant.clone());
        }}
        if let Some(ref req_id) = ctx.request_id {{
            req = req.with_header("X-Request-Id", req_id.clone());
        }}
        if let Some(ref tp) = ctx.traceparent {{
            req = req.with_header("traceparent", tp.clone());
        }} else {{
            for (k, v) in current_trace_headers() {{
                req = req.with_header(k, v);
            }}
        }}
        req
    }}

    /// Calls `GET /healthz` on the extracted `{slug}` service.
    pub async fn healthz(&self) -> Result<bool> {{
        let url = self.healthz_url()?;
        let resp = self
            .http
            .get(&url)
            .timeout(self.timeout)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("{slug} healthz failed: {{e}}")))?;
        Ok(resp.is_success())
    }}{grpc_methods}
}}
"#
    )
}

fn render_dockerfile(crate_name: &str, slug: &str, grpc: bool) -> String {
    let protoc_install = if grpc {
        "RUN apt-get update && apt-get install -y --no-install-recommends protobuf-compiler && rm -rf /var/lib/apt/lists/*\n"
    } else {
        ""
    };
    let grpc_expose = if grpc {
        "EXPOSE 8080 50051\n"
    } else {
        "EXPOSE 8080\n"
    };
    format!(
        r#"# Multi-stage production Dockerfile for the `{slug}` microservice.
FROM rust:1.85-slim-bookworm AS builder
WORKDIR /app
{protoc_install}COPY Cargo.toml Cargo.lock* ./
COPY src ./src
{proto_copy}RUN cargo build --release --locked 2>/dev/null || cargo build --release

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home appuser

WORKDIR /app
COPY --from=builder /app/target/release/{crate_name} /usr/local/bin/{crate_name}
USER appuser

ENV APP_HOST=0.0.0.0
ENV APP_PORT=8080
{grpc_env}{grpc_expose}HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8080/healthz || exit 1

CMD ["/usr/local/bin/{crate_name}"]
"#,
        proto_copy = if grpc {
            "COPY build.rs ./\nCOPY proto ./proto\n"
        } else {
            ""
        },
        grpc_env = if grpc { "ENV GRPC_PORT=50051\n" } else { "" },
    )
}

fn ensure_syathir_feature(dep_line: String, feature: &str) -> String {
    let quoted = format!("\"{feature}\"");
    if dep_line.contains(&quoted) {
        return dep_line;
    }
    for marker in ["features = [", "features=["] {
        if let Some(pos) = dep_line.find(marker) {
            let insert_at = pos + marker.len();
            let is_empty = dep_line[insert_at..].trim_start().starts_with(']');
            let mut out = String::with_capacity(dep_line.len() + quoted.len() + 2);
            out.push_str(&dep_line[..insert_at]);
            out.push_str(&quoted);
            if !is_empty {
                out.push_str(", ");
            }
            out.push_str(&dep_line[insert_at..]);
            return out;
        }
    }
    if let Some(close_brace) = dep_line.rfind('}') {
        let before = dep_line[..close_brace].trim_end();
        let sep = if before.ends_with('{') || before.ends_with(',') {
            " "
        } else {
            ", "
        };
        return format!("{before}{sep}features = [{quoted}] }}");
    }
    if let Some((_, rhs)) = dep_line.split_once('=') {
        let ver = rhs.trim();
        if ver.starts_with('"') && ver.ends_with('"') {
            return format!("syathir = {{ version = {ver}, features = [{quoted}] }}");
        }
    }
    dep_line
}

fn rewrite_split_syathir_dep(root: &Path) -> String {
    let fallback = format!(r#"syathir = "{}""#, env!("CARGO_PKG_VERSION"));
    let Ok(toml) = fs::read_to_string(root.join("Cargo.toml")) else {
        return fallback;
    };
    let Some(raw) = toml
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("syathir =") || l.starts_with("syathir="))
    else {
        return fallback;
    };

    if raw.contains("workspace = true") || raw.contains("workspace=true") {
        let mut dir = root.to_path_buf();
        loop {
            let cand = dir.join("crates/syathir");
            if cand.join("Cargo.toml").exists() {
                return format!(
                    r#"syathir = {{ path = "{}" }}"#,
                    cand.display().to_string().replace('\\', "/")
                );
            }
            if !dir.pop() {
                break;
            }
        }
        return fallback;
    }

    if let Some(start) = raw.find("path = \"") {
        let after = &raw[start + 8..];
        if let Some(end) = after.find('"') {
            let orig_path = &after[..end];
            let p = Path::new(orig_path);
            let adjusted = if p.is_absolute() {
                orig_path.to_string()
            } else {
                let resolved = root.join(p);
                if let Ok(canon) = resolved.canonicalize() {
                    let s = canon.to_string_lossy();
                    s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\', "/")
                } else {
                    format!("../../{}", orig_path.trim_start_matches("./"))
                }
            };
            let mut out = String::with_capacity(raw.len() + 16);
            out.push_str(&raw[..start + 8]);
            out.push_str(&adjusted);
            out.push_str(&after[end..]);
            return out;
        }
    }

    raw.to_string()
}
