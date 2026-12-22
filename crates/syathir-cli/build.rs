use std::env;
use std::fs;
use std::path::PathBuf;

const DOC_FILES: &[&str] = &[
    "GETTING_STARTED.md",
    "HTTP_AND_INERTIA.md",
    "DATABASE.md",
    "AUTH_AND_RBAC.md",
    "SERVICES.md",
    "CLI_AND_CODEGEN.md",
    "TESTING.md",
    "ARCHITECTURE.md",
    "CONVENTIONS.md",
    "SCHEMA_SPEC.md",
];

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let workspace_docs = manifest_dir.join("../../docs");
    let local_docs = manifest_dir.join("docs");

    for file in DOC_FILES {
        let src = if workspace_docs.join(file).is_file() {
            println!(
                "cargo:rerun-if-changed={}",
                workspace_docs.join(file).display()
            );
            Some(workspace_docs.join(file))
        } else if local_docs.join(file).is_file() {
            println!("cargo:rerun-if-changed={}", local_docs.join(file).display());
            Some(local_docs.join(file))
        } else {
            None
        };

        let dst = out_dir.join(file);
        if let Some(src_path) = src {
            let content = fs::read_to_string(&src_path).expect("failed to read doc file");
            fs::write(&dst, content).expect("failed to copy doc into OUT_DIR");
        } else {
            let fallback = format!(
                "# {file}\n\nOffline copy not bundled in this package build. See https://github.com/HarryFtrh/syathir/tree/master/docs/{file}\n"
            );
            fs::write(&dst, fallback).expect("failed to write doc fallback into OUT_DIR");
        }
    }
}
