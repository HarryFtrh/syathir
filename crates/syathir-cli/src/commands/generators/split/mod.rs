mod contract;
mod templates;

use super::*;

use contract::{extract_module_contract, render_proto};
use templates::{
    render_dockerfile, render_grpc_client_rs, render_grpc_main_rs, render_http_client_rs,
    render_http_main_rs,
};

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
    // so existing callers can switch from in-process `contracts.rs` to remote HTTP/gRPC cleanly.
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
            "3. Inspect `proto/{slug}.proto` (generated from `contracts.rs` AST) and wire the RPC handlers in `src/main.rs`.\n"
        )
    } else {
        String::new()
    };

    fs::write(
        svc.join("SPLIT.md"),
        format!(
            r"# Split: `{slug}`

Extracted from the Syathir modular monolith.

## What was generated

- `src/module/` — copied from `{}/{slug}/` with `crate::modules::{slug}` rewritten to `crate::module`.
- `src/main.rs` — boots `App::boot().await?` with `{type_name}` mounted (plus gRPC server & context propagation when `--grpc` is enabled).
- `Dockerfile` — multi-stage lean Rust runtime image.
- `{}/{slug}/client.rs` — typed remote facade with `Authorization`, `X-Tenant-Id`, `X-Request-Id`, and `traceparent` propagation.

## Cut-over

1. Review the extracted module sources in `src/module/` and verify any external crate dependencies in `Cargo.toml`.
2. Run `cargo check` inside `services/{slug}/` and start on its own port (`APP_PORT=8100`).
{grpc_section}4. In the monolith, route `modules::{slug}::contracts` calls through `modules::{slug}::client::{pascal}Client`.
5. Enable mTLS / service-to-service auth between the monolith and this service beyond localhost.

Other modules stay in the monolith — only `{slug}` moves.
",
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
    let fallback = format!(
        r#"syathir = {{ git = "https://github.com/HarryFtrh/syathir.git", tag = "v{}" }}"#,
        env!("CARGO_PKG_VERSION")
    );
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
