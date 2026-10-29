use anyhow::Result;
use axum::{
    extract::Path as AxumPath,
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
    Json, Router,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;

pub const DOC_GUIDE: &str = include_str!("../../../docs/GUIDE.md");
pub const DOC_ARCH: &str = include_str!("../../../docs/ARCHITECTURE.md");
pub const DOC_SCHEMA: &str = include_str!("../../../docs/SCHEMA_SPEC.md");
pub const DOC_ZERO_DOWNTIME: &str = include_str!("../../../docs/ZERO_DOWNTIME.md");
pub const DOC_CONVENTIONS: &str = include_str!("../../../docs/CONVENTIONS.md");
pub const DOC_DATABASE: &str = include_str!("../../../docs/DATABASE.md");

#[derive(Clone, Serialize)]
pub struct DocItem {
    pub slug: String,
    pub title: String,
    pub category: String,
    pub content: String,
}

pub fn get_default_docs() -> Vec<DocItem> {
    vec![
        DocItem {
            slug: "guide".to_string(),
            title: "Syathir Developer Guide".to_string(),
            category: "Getting Started".to_string(),
            content: DOC_GUIDE.to_string(),
        },
        DocItem {
            slug: "architecture".to_string(),
            title: "Architecture & Philosophy".to_string(),
            category: "Core Concepts".to_string(),
            content: DOC_ARCH.to_string(),
        },
        DocItem {
            slug: "schema".to_string(),
            title: "Schema DSL Specification".to_string(),
            category: "Database & Modeling".to_string(),
            content: DOC_SCHEMA.to_string(),
        },
        DocItem {
            slug: "database".to_string(),
            title: "Database & Migration Strategies".to_string(),
            category: "Database & Modeling".to_string(),
            content: DOC_DATABASE.to_string(),
        },
        DocItem {
            slug: "zero-downtime".to_string(),
            title: "Zero-Downtime Deployments".to_string(),
            category: "Operations & Production".to_string(),
            content: DOC_ZERO_DOWNTIME.to_string(),
        },
        DocItem {
            slug: "conventions".to_string(),
            title: "Code & Workspace Conventions".to_string(),
            category: "Operations & Production".to_string(),
            content: DOC_CONVENTIONS.to_string(),
        },
    ]
}

pub fn collect_all_docs(project_root: &Path) -> Vec<DocItem> {
    let mut docs = get_default_docs();

    // Check if local docs directory exists and read additional files
    let local_docs_dir = project_root.join("docs");
    if local_docs_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&local_docs_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() && p.extension().map(|e| e == "md").unwrap_or(false) {
                    let file_stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
                    // If not already in default docs, add it under Project Docs
                    if !docs.iter().any(|d| d.slug == file_stem) {
                        if let Ok(content) = std::fs::read_to_string(&p) {
                            let title = content
                                .lines()
                                .find(|l| l.starts_with("# "))
                                .map(|l| l.trim_start_matches("# ").trim().to_string())
                                .unwrap_or_else(|| file_stem.replace(['_', '-'], " "));
                            docs.push(DocItem {
                                slug: file_stem,
                                title,
                                category: "Project Docs".to_string(),
                                content,
                            });
                        }
                    }
                }
            }
        }
    }

    docs
}

pub fn render_docs_shell(docs: &[DocItem], active_slug: &str) -> String {
    let active_doc = docs.iter().find(|d| d.slug == active_slug).unwrap_or(&docs[0]);

    // Group docs by category
    let mut categorized: BTreeMap<&str, Vec<&DocItem>> = BTreeMap::new();
    for doc in docs {
        categorized.entry(&doc.category).or_default().push(doc);
    }

    let mut sidebar_html = String::new();
    for (category, items) in categorized {
        sidebar_html.push_str(&format!(
            r#"<div class="mb-6">
                <h3 class="text-xs font-semibold uppercase tracking-wider text-slate-400 mb-2 px-3">{}</h3>
                <ul class="space-y-1">"#,
            category
        ));
        for item in items {
            let is_active = item.slug == active_slug;
            let active_class = if is_active {
                "bg-sky-600/20 text-sky-400 border-l-2 border-sky-400 font-medium"
            } else {
                "text-slate-300 hover:bg-slate-800 hover:text-white border-l-2 border-transparent"
            };
            sidebar_html.push_str(&format!(
                r#"<li>
                    <a href="/docs/{}" class="flex items-center px-3 py-2 text-sm rounded-r-md transition-colors {}">
                        {}
                    </a>
                </li>"#,
                item.slug, active_class, item.title
            ));
        }
        sidebar_html.push_str("</ul></div>");
    }

    let safe_content = serde_json::to_string(&active_doc.content).unwrap_or_else(|_| "\"\"".to_string());

    format!(
        r#"<!DOCTYPE html>
<html lang="en" class="h-full bg-slate-950 text-slate-100">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>{} - Syathir Documentation</title>
    <script src="https://cdn.tailwindcss.com"></script>
    <script src="https://cdn.jsdelivr.net/npm/marked/marked.min.js"></script>
    <link rel="stylesheet" href="https://cdnjs.cloudflare.com/ajax/libs/highlight.js/11.9.0/styles/github-dark.min.css">
    <script src="https://cdnjs.cloudflare.com/ajax/libs/highlight.js/11.9.0/highlight.min.js"></script>
    <script src="https://cdnjs.cloudflare.com/ajax/libs/highlight.js/11.9.0/languages/rust.min.js"></script>
    <script src="https://cdnjs.cloudflare.com/ajax/libs/highlight.js/11.9.0/languages/dart.min.js"></script>
    <script src="https://cdnjs.cloudflare.com/ajax/libs/highlight.js/11.9.0/languages/sql.min.js"></script>
    <style>
        .markdown-body pre {{ background-color: #0f172a !important; padding: 1rem; border-radius: 0.5rem; border: 1px solid #1e293b; overflow-x: auto; }}
        .markdown-body code {{ font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace; font-size: 0.875rem; }}
        .markdown-body h1 {{ font-size: 2rem; font-weight: 700; border-bottom: 1px solid #334155; padding-bottom: 0.5rem; margin-top: 1.5rem; margin-bottom: 1rem; color: #f8fafc; }}
        .markdown-body h2 {{ font-size: 1.5rem; font-weight: 600; border-bottom: 1px solid #1e293b; padding-bottom: 0.4rem; margin-top: 1.5rem; margin-bottom: 0.75rem; color: #f1f5f9; }}
        .markdown-body h3 {{ font-size: 1.25rem; font-weight: 600; margin-top: 1.25rem; margin-bottom: 0.5rem; color: #e2e8f0; }}
        .markdown-body p {{ margin-bottom: 1rem; line-height: 1.7; color: #cbd5e1; }}
        .markdown-body ul {{ list-style-type: disc; padding-left: 1.5rem; margin-bottom: 1rem; color: #cbd5e1; }}
        .markdown-body ol {{ list-style-type: decimal; padding-left: 1.5rem; margin-bottom: 1rem; color: #cbd5e1; }}
        .markdown-body blockquote {{ border-left: 4px solid #38bdf8; padding-left: 1rem; color: #94a3b8; margin-bottom: 1rem; background: rgba(56, 189, 248, 0.05); padding: 0.75rem 1rem; border-radius: 0 0.375rem 0.375rem 0; }}
        .markdown-body table {{ width: 100%; border-collapse: collapse; margin-bottom: 1.5rem; }}
        .markdown-body th, .markdown-body td {{ border: 1px solid #334155; padding: 0.625rem 0.875rem; text-align: left; }}
        .markdown-body th {{ background: #1e293b; color: #f8fafc; font-weight: 600; }}
        .markdown-body tr:nth-child(even) {{ background: #0b1120; }}
    </style>
</head>
<body class="h-full flex flex-col antialiased">
    <!-- Header -->
    <header class="bg-slate-900 border-b border-slate-800 px-6 py-3 flex items-center justify-between sticky top-0 z-20">
        <div class="flex items-center space-x-3">
            <div class="w-8 h-8 rounded-lg bg-sky-500/20 border border-sky-500/40 flex items-center justify-center font-bold text-sky-400">
                S
            </div>
            <div>
                <a href="/" class="font-bold text-lg text-white hover:text-sky-400 transition-colors">Syathir</a>
                <span class="text-xs px-2 py-0.5 ml-2 bg-sky-950 text-sky-400 border border-sky-800 rounded-full font-mono">Documentation</span>
            </div>
        </div>
        <div class="flex items-center space-x-4">
            <input type="text" id="docSearch" placeholder="Filter in page..." class="px-3 py-1.5 bg-slate-950 border border-slate-800 rounded-md text-sm text-slate-200 placeholder-slate-500 focus:outline-none focus:border-sky-500" onkeyup="filterContent()">
            <a href="https://github.com/HarryFtrh/syathir" target="_blank" class="text-xs text-slate-400 hover:text-white transition-colors">GitHub &rarr;</a>
        </div>
    </header>

    <div class="flex flex-1 overflow-hidden">
        <!-- Sidebar Navigation -->
        <aside class="w-72 bg-slate-900/50 border-r border-slate-800 p-6 overflow-y-auto shrink-0">
            {}
        </aside>

        <!-- Main Document Area -->
        <main class="flex-1 overflow-y-auto px-10 py-8 bg-slate-950">
            <div class="max-w-4xl mx-auto">
                <div class="flex items-center justify-between pb-4 mb-6 border-b border-slate-800">
                    <span class="text-xs font-mono text-sky-400 bg-sky-950/60 border border-sky-800/50 px-2.5 py-1 rounded">{}</span>
                    <a href="/api/docs/{}" target="_blank" class="text-xs text-slate-400 hover:text-sky-400">View Raw Markdown</a>
                </div>
                <div id="content" class="markdown-body"></div>
            </div>
        </main>
    </div>

    <script>
        const rawMarkdown = {};
        document.getElementById('content').innerHTML = marked.parse(rawMarkdown);
        hljs.highlightAll();

        function filterContent() {{
            const query = document.getElementById('docSearch').value.toLowerCase();
            const headings = document.querySelectorAll('.markdown-body h1, .markdown-body h2, .markdown-body h3');
            headings.forEach(h => {{
                if (!query || h.innerText.toLowerCase().includes(query)) {{
                    h.style.color = query ? '#38bdf8' : '';
                }} else {{
                    h.style.color = '';
                }}
            }});
        }}
    </script>
</body>
</html>"#,
        active_doc.title,
        sidebar_html,
        active_doc.category,
        active_doc.slug,
        safe_content
    )
}

pub async fn start_docs_server(host: &str, port: u16, project_root: &Path) -> Result<()> {
    let docs = collect_all_docs(project_root);
    let docs_state = std::sync::Arc::new(docs);

    let state_slug = docs_state.clone();
    let state_api_list = docs_state.clone();
    let state_api_raw = docs_state.clone();

    let app = Router::new()
        .route(
            "/",
            get(|| async {
                Redirect::temporary("/docs/guide")
            }),
        )
        .route(
            "/docs/{slug}",
            get(move |AxumPath(slug): AxumPath<String>| {
                let state = state_slug.clone();
                async move {
                    if state.iter().any(|d| d.slug == slug) {
                        Html(render_docs_shell(&state, &slug)).into_response()
                    } else {
                        Redirect::temporary("/docs/guide").into_response()
                    }
                }
            }),
        )
        .route(
            "/api/docs",
            get(move || {
                let state = state_api_list.clone();
                async move {
                    Json(state.as_ref().clone())
                }
            }),
        )
        .route(
            "/api/docs/{slug}",
            get(move |AxumPath(slug): AxumPath<String>| {
                let state = state_api_raw.clone();
                async move {
                    if let Some(doc) = state.iter().find(|d| d.slug == slug) {
                        Response::builder()
                            .header("content-type", "text/markdown; charset=utf-8")
                            .body(doc.content.clone())
                            .unwrap()
                            .into_response()
                    } else {
                        Response::builder()
                            .status(404)
                            .body("Document not found".to_string())
                            .unwrap()
                            .into_response()
                    }
                }
            }),
        );

    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    println!("\x1b[1;32mSyathir Documentation Server listening on http://{}\x1b[0m", addr);
    println!("\x1b[90mPress Ctrl+C to stop the server\x1b[0m\n");

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_docs_are_loaded_and_valid() {
        let docs = get_default_docs();
        assert!(!docs.is_empty());
        assert!(docs.iter().any(|d| d.slug == "guide"));
        assert!(docs.iter().any(|d| d.slug == "architecture"));
        assert!(docs.iter().any(|d| d.slug == "schema"));
        assert!(docs.iter().any(|d| d.slug == "database"));
        assert!(docs.iter().any(|d| d.slug == "zero-downtime"));
        assert!(docs.iter().any(|d| d.slug == "conventions"));
    }

    #[test]
    fn test_render_docs_shell_contains_sidebar_and_content() {
        let docs = get_default_docs();
        let html = render_docs_shell(&docs, "guide");
        assert!(html.contains("Syathir Documentation"));
        assert!(html.contains("Syathir Developer Guide"));
        assert!(html.contains("/docs/guide"));
        assert!(html.contains("/docs/architecture"));
        assert!(html.contains("marked.parse"));
    }
}
