use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::commands::runtime::to_pascal;

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProtoType {
    Scalar(&'static str),
    Message(String),
    Repeated(Box<Self>),
    Optional(Box<Self>),
}

impl ProtoType {
    fn resolve_base(&self, defined: &BTreeSet<String>) -> String {
        match self {
            Self::Scalar(s) => (*s).to_string(),
            Self::Message(name) => {
                if defined.contains(name) {
                    name.clone()
                } else {
                    "string".to_string()
                }
            }
            Self::Repeated(inner) | Self::Optional(inner) => inner.resolve_base(defined),
        }
    }

    fn format_field(&self, field_name: &str, tag: usize, defined: &BTreeSet<String>) -> String {
        match self {
            Self::Repeated(inner) => {
                format!(
                    "  repeated {} {} = {};",
                    inner.resolve_base(defined),
                    field_name,
                    tag
                )
            }
            Self::Optional(inner) => {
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
            Self::Scalar(_) => {}
            Self::Message(name) => {
                out.insert(name.clone());
            }
            Self::Repeated(inner) | Self::Optional(inner) => {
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
pub(super) struct ExtractedStruct {
    pub(super) name: String,
    fields: Vec<ExtractedField>,
}

#[derive(Debug, Clone)]
pub(super) struct ExtractedMethod {
    pub(super) name: String,
    params: Vec<ExtractedField>,
    return_type: Option<ProtoType>,
}

#[derive(Debug, Default, Clone)]
pub(super) struct ExtractedContract {
    pub(super) methods: Vec<ExtractedMethod>,
    pub(super) structs: Vec<ExtractedStruct>,
}

pub(super) fn extract_module_contract(mod_src: &Path) -> ExtractedContract {
    let mut contract = ExtractedContract::default();
    let mut seen_methods = BTreeSet::new();
    let mut seen_structs = BTreeSet::new();

    for candidate in ["contracts.rs", "contract.rs", "api.rs"] {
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
        syn::Type::Group(g) => is_infra_param_type(&g.elem),
        syn::Type::Paren(p) => is_infra_param_type(&p.elem),
        syn::Type::ImplTrait(_) => true,
        syn::Type::Path(tp) => {
            let Some(seg) = tp.path.segments.last() else {
                return false;
            };
            let ident = seg.ident.to_string();
            if matches!(ident.as_str(), "Arc" | "Box" | "Rc") {
                if let syn::PathArguments::AngleBracketed(args) = &seg.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                        return is_infra_param_type(inner);
                    }
                }
            }
            matches!(
                ident.as_str(),
                "Db" | "Tx"
                    | "ScopedDb"
                    | "ScopedTx"
                    | "AppState"
                    | "ServiceContainer"
                    | "DbExec"
                    | "CallContext"
                    | "DistributedLock"
                    | "DatabaseOutbox"
                    | "Cache"
                    | "Queue"
                    | "EventBus"
                    | "Limiter"
                    | "ServiceCircuitBreaker"
                    | "EntitlementManager"
                    | "Mail"
                    | "Storage"
                    | "Search"
                    | "Feature"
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

pub(super) fn resolve_rpc_message_names(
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

pub(super) fn render_proto(slug: &str, pascal: &str, contract: &ExtractedContract) -> String {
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
