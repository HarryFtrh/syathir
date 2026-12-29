use anyhow::Result;
use axum::{
    extract::Path as AxumPath,
    response::{Html, IntoResponse, Redirect},
    routing::get,
    Json, Router,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;

pub const DOC_GETTING_STARTED: &str = include_str!(concat!(env!("OUT_DIR"), "/GETTING_STARTED.md"));
pub const DOC_HTTP_INERTIA: &str = include_str!(concat!(env!("OUT_DIR"), "/HTTP_AND_INERTIA.md"));
pub const DOC_DATABASE: &str = include_str!(concat!(env!("OUT_DIR"), "/DATABASE.md"));
pub const DOC_AUTH_RBAC: &str = include_str!(concat!(env!("OUT_DIR"), "/AUTH_AND_RBAC.md"));
pub const DOC_SERVICES: &str = include_str!(concat!(env!("OUT_DIR"), "/SERVICES.md"));
pub const DOC_CLI_CODEGEN: &str = include_str!(concat!(env!("OUT_DIR"), "/CLI_AND_CODEGEN.md"));
pub const DOC_TESTING: &str = include_str!(concat!(env!("OUT_DIR"), "/TESTING.md"));
pub const DOC_ARCH: &str = include_str!(concat!(env!("OUT_DIR"), "/ARCHITECTURE.md"));
pub const DOC_CONVENTIONS: &str = include_str!(concat!(env!("OUT_DIR"), "/CONVENTIONS.md"));
pub const DOC_SCHEMA: &str = include_str!(concat!(env!("OUT_DIR"), "/SCHEMA_SPEC.md"));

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
            slug: "getting-started".to_string(),
            title: "Getting Started".to_string(),
            category: "Getting Started".to_string(),
            content: DOC_GETTING_STARTED.to_string(),
        },
        DocItem {
            slug: "http-and-inertia".to_string(),
            title: "HTTP, Inertia, Views & Ops".to_string(),
            category: "Core Framework".to_string(),
            content: DOC_HTTP_INERTIA.to_string(),
        },
        DocItem {
            slug: "database".to_string(),
            title: "Database, ORM & Analytics".to_string(),
            category: "Database & Modeling".to_string(),
            content: DOC_DATABASE.to_string(),
        },
        DocItem {
            slug: "auth-and-rbac".to_string(),
            title: "Authentication, OAuth & RBAC".to_string(),
            category: "Core Framework".to_string(),
            content: DOC_AUTH_RBAC.to_string(),
        },
        DocItem {
            slug: "services".to_string(),
            title: "Services, Jobs, Search & Telemetry".to_string(),
            category: "Core Framework".to_string(),
            content: DOC_SERVICES.to_string(),
        },
        DocItem {
            slug: "cli-and-codegen".to_string(),
            title: "CLI & Code Generation".to_string(),
            category: "Tooling & Testing".to_string(),
            content: DOC_CLI_CODEGEN.to_string(),
        },
        DocItem {
            slug: "testing".to_string(),
            title: "Testing Guide".to_string(),
            category: "Tooling & Testing".to_string(),
            content: DOC_TESTING.to_string(),
        },
        DocItem {
            slug: "architecture".to_string(),
            title: "Architecture & Philosophy".to_string(),
            category: "Architecture".to_string(),
            content: DOC_ARCH.to_string(),
        },
        DocItem {
            slug: "conventions".to_string(),
            title: "Code & Workspace Conventions".to_string(),
            category: "Architecture".to_string(),
            content: DOC_CONVENTIONS.to_string(),
        },
        DocItem {
            slug: "schema".to_string(),
            title: "Schema DSL Specification".to_string(),
            category: "Database & Modeling".to_string(),
            content: DOC_SCHEMA.to_string(),
        },
    ]
}

const MAX_LOCAL_DOC_BYTES: u64 = 5 * 1024 * 1024;

fn percent_encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

pub fn collect_all_docs(project_root: &Path) -> Vec<DocItem> {
    let mut docs = get_default_docs();

    let local_docs_dir = project_root.join("docs");
    if local_docs_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&local_docs_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() && p.extension().map(|e| e == "md").unwrap_or(false) {
                    let Ok(meta) = std::fs::metadata(&p) else {
                        continue;
                    };
                    if meta.len() > MAX_LOCAL_DOC_BYTES {
                        continue;
                    }
                    let file_stem = p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_lowercase();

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
    let Some(first_doc) = docs.first() else {
        return "<!DOCTYPE html><html><body><h1>Syathir Documentation</h1><p>No documentation files found.</p></body></html>".to_string();
    };
    let active_doc = docs
        .iter()
        .find(|d| d.slug == active_slug)
        .unwrap_or(first_doc);

    let mut categorized: BTreeMap<&str, Vec<&DocItem>> = BTreeMap::new();
    for doc in docs {
        categorized.entry(&doc.category).or_default().push(doc);
    }

    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#39;")
    };

    let mut sidebar_html = String::new();
    for (category, items) in categorized {
        sidebar_html.push_str(&format!(
            r#"<div class="mb-6">
                <h3 class="text-xs font-semibold uppercase tracking-wider text-slate-400 mb-2 px-3">{}</h3>
                <ul class="space-y-1">"#,
            esc(category)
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
                percent_encode_path_segment(&item.slug),
                active_class,
                esc(&item.title)
            ));
        }
        sidebar_html.push_str("</ul></div>");
    }

    let safe_content = serde_json::to_string(&active_doc.content)
        .unwrap_or_else(|_| "\"\"".to_string())
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let safe_title = esc(&active_doc.title);

    format!(
        r#"<!DOCTYPE html>
<html lang="en" class="h-full bg-slate-950 text-slate-100">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>{} - Syathir Documentation</title>
    <style>
        *, *::before, *::after {{ box-sizing: border-box; }}
        html, body {{ height: 100%; margin: 0; background: #020617; color: #f1f5f9; font-family: system-ui, -apple-system, sans-serif; }}
        body {{ display: flex; flex-direction: column; -webkit-font-smoothing: antialiased; }}
        header {{ background: #0f172a; border-bottom: 1px solid #1e293b; padding: 0.75rem 1.5rem; display: flex; align-items: center; justify-content: space-between; position: sticky; top: 0; z-index: 20; }}
        .brand {{ display: flex; align-items: center; gap: 0.75rem; }}
        .logo {{ width: 2rem; height: 2rem; border-radius: 0.5rem; background: rgba(14,165,233,0.18); border: 1px solid rgba(56,189,248,0.4); display: flex; align-items: center; justify-content: center; font-weight: 700; color: #38bdf8; }}
        .brand a {{ font-weight: 700; font-size: 1.1rem; color: #fff; text-decoration: none; }}
        .badge {{ font-size: 0.75rem; padding: 0.15rem 0.5rem; margin-left: 0.5rem; background: #082f49; color: #38bdf8; border: 1px solid #075985; border-radius: 999px; font-family: ui-monospace, monospace; }}
        .header-actions {{ display: flex; align-items: center; gap: 1rem; }}
        #docSearch {{ padding: 0.4rem 0.75rem; background: #020617; border: 1px solid #1e293b; border-radius: 0.375rem; font-size: 0.875rem; color: #e2e8f0; outline: none; }}
        #docSearch:focus {{ border-color: #38bdf8; }}
        .layout {{ display: flex; flex: 1; overflow: hidden; }}
        aside {{ width: 18rem; background: rgba(15,23,42,0.5); border-right: 1px solid #1e293b; padding: 1.5rem; overflow-y: auto; flex-shrink: 0; }}
        aside a {{ display: block; padding: 0.4rem 0.65rem; border-radius: 0.375rem; color: #cbd5e1; text-decoration: none; font-size: 0.875rem; margin-bottom: 0.25rem; }}
        aside a:hover {{ background: #1e293b; color: #fff; }}
        main {{ flex: 1; overflow-y: auto; padding: 2rem 2.5rem; background: #020617; }}
        .doc-container {{ max-width: 56rem; margin: 0 auto; }}
        .doc-topbar {{ display: flex; align-items: center; justify-content: space-between; padding-bottom: 1rem; margin-bottom: 1.5rem; border-bottom: 1px solid #1e293b; }}
        .doc-slug {{ font-size: 0.75rem; font-family: ui-monospace, monospace; color: #38bdf8; background: rgba(8,47,73,0.6); border: 1px solid rgba(7,89,133,0.5); padding: 0.25rem 0.6rem; border-radius: 0.25rem; }}
        .raw-link {{ font-size: 0.75rem; color: #94a3b8; text-decoration: none; }}
        .raw-link:hover {{ color: #38bdf8; }}
        .markdown-body pre {{ background-color: #0f172a; padding: 1rem; border-radius: 0.5rem; border: 1px solid #1e293b; overflow-x: auto; }}
        .markdown-body code {{ font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace; font-size: 0.875rem; }}
        .markdown-body h1 {{ font-size: 2rem; font-weight: 700; border-bottom: 1px solid #334155; padding-bottom: 0.5rem; margin-top: 1.5rem; margin-bottom: 1rem; color: #f8fafc; }}
        .markdown-body h2 {{ font-size: 1.5rem; font-weight: 600; border-bottom: 1px solid #1e293b; padding-bottom: 0.4rem; margin-top: 1.5rem; margin-bottom: 0.75rem; color: #f1f5f9; }}
        .markdown-body h3 {{ font-size: 1.25rem; font-weight: 600; margin-top: 1.25rem; margin-bottom: 0.5rem; color: #e2e8f0; }}
        .markdown-body p {{ margin-bottom: 1rem; line-height: 1.7; color: #cbd5e1; }}
        .markdown-body ul {{ list-style-type: disc; padding-left: 1.5rem; margin-bottom: 1rem; color: #cbd5e1; }}
        .markdown-body ol {{ list-style-type: decimal; padding-left: 1.5rem; margin-bottom: 1rem; color: #cbd5e1; }}
        .markdown-body blockquote {{ border-left: 4px solid #38bdf8; color: #94a3b8; margin-bottom: 1rem; background: rgba(56, 189, 248, 0.05); padding: 0.75rem 1rem; border-radius: 0 0.375rem 0.375rem 0; }}
        .markdown-body table {{ width: 100%; border-collapse: collapse; margin-bottom: 1.5rem; }}
        .markdown-body th, .markdown-body td {{ border: 1px solid #334155; padding: 0.625rem 0.875rem; text-align: left; }}
        .markdown-body th {{ background: #1e293b; color: #f8fafc; font-weight: 600; }}
        .markdown-body tr:nth-child(even) {{ background: #0b1120; }}
    </style>
</head>
<body>
    <!-- Header -->
    <header>
        <div class="brand">
            <div class="logo">S</div>
            <div>
                <a href="/">Syathir</a>
                <span class="badge">Offline Docs</span>
            </div>
        </div>
        <div class="header-actions">
            <input type="text" id="docSearch" placeholder="Filter in page..." onkeyup="filterContent()">
            <a href="https://github.com/HarryFtrh/syathir" target="_blank" rel="noopener noreferrer" class="raw-link">GitHub &rarr;</a>
        </div>
    </header>

    <div class="layout">
        <!-- Sidebar Navigation -->
        <aside>
            {}
        </aside>

        <!-- Main Document Area -->
        <main>
            <div class="doc-container">
                <div class="doc-topbar">
                    <span class="doc-slug">{}</span>
                    <a href="/api/docs/{}" target="_blank" rel="noopener noreferrer" class="raw-link">View Raw Markdown</a>
                </div>
                <div id="content" class="markdown-body"></div>
            </div>
        </main>
    </div>

    <script>
        const rawMarkdown = {};
        function escHtml(s) {{ return s.replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;'); }}
        function renderInline(s) {{
            return escHtml(s)
                .replace(/`([^`]+)`/g, '<code>$1</code>')
                .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
                .replace(/\*([^*]+)\*/g, '<em>$1</em>');
        }}
        function renderMarkdownOffline(md) {{
            const lines = md.split(/\r?\n/);
            let html = '', inCode = false, codeBuf = [], inList = false;
            const closeList = () => {{ if (inList) {{ html += '</ul>'; inList = false; }} }};
            for (const line of lines) {{
                if (line.startsWith('```')) {{
                    closeList();
                    if (inCode) {{ html += '<pre><code>' + escHtml(codeBuf.join('\n')) + '</code></pre>'; codeBuf = []; inCode = false; }}
                    else {{ inCode = true; }}
                    continue;
                }}
                if (inCode) {{ codeBuf.push(line); continue; }}
                if (/^###\s+/.test(line)) {{ closeList(); html += '<h3>' + renderInline(line.slice(4)) + '</h3>'; }}
                else if (/^##\s+/.test(line)) {{ closeList(); html += '<h2>' + renderInline(line.slice(3)) + '</h2>'; }}
                else if (/^#\s+/.test(line)) {{ closeList(); html += '<h1>' + renderInline(line.slice(2)) + '</h1>'; }}
                else if (/^[-*]\s+/.test(line)) {{ if (!inList) {{ html += '<ul>'; inList = true; }} html += '<li>' + renderInline(line.slice(2)) + '</li>'; }}
                else if (/^>\s?/.test(line)) {{ closeList(); html += '<blockquote>' + renderInline(line.replace(/^>\s?/, '')) + '</blockquote>'; }}
                else if (line.trim() === '') {{ closeList(); }}
                else {{ closeList(); html += '<p>' + renderInline(line) + '</p>'; }}
            }}
            if (inCode) {{ html += '<pre><code>' + escHtml(codeBuf.join('\n')) + '</code></pre>'; }}
            closeList();
            return html;
        }}
        document.getElementById('content').innerHTML = renderMarkdownOffline(rawMarkdown);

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
        safe_title,
        sidebar_html,
        esc(&active_doc.category),
        percent_encode_path_segment(&active_doc.slug),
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
            get(|| async { Redirect::temporary("/docs/getting-started") }),
        )
        .route(
            "/docs/{slug}",
            get(move |AxumPath(slug): AxumPath<String>| {
                let state = state_slug.clone();
                async move {
                    if state.iter().any(|d| d.slug == slug) {
                        Html(render_docs_shell(&state, &slug)).into_response()
                    } else {
                        Redirect::temporary("/docs/getting-started").into_response()
                    }
                }
            }),
        )
        .route(
            "/api/docs",
            get(move || {
                let state = state_api_list.clone();
                async move { Json(state.as_ref().clone()) }
            }),
        )
        .route(
            "/api/docs/{slug}",
            get(move |AxumPath(slug): AxumPath<String>| {
                let state = state_api_raw.clone();
                async move {
                    if let Some(doc) = state.iter().find(|d| d.slug == slug) {
                        (
                            axum::http::StatusCode::OK,
                            [("content-type", "text/markdown; charset=utf-8")],
                            doc.content.clone(),
                        )
                            .into_response()
                    } else {
                        (axum::http::StatusCode::NOT_FOUND, "Document not found").into_response()
                    }
                }
            }),
        );

    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    println!(
        "\x1b[1;32mSyathir Documentation Server listening on http://{}\x1b[0m",
        addr
    );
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
        assert_eq!(docs.len(), 10);
        assert!(docs.iter().any(|d| d.slug == "getting-started"));
        assert!(docs.iter().any(|d| d.slug == "http-and-inertia"));
        assert!(docs.iter().any(|d| d.slug == "database"));
        assert!(docs.iter().any(|d| d.slug == "auth-and-rbac"));
        assert!(docs.iter().any(|d| d.slug == "services"));
        assert!(docs.iter().any(|d| d.slug == "cli-and-codegen"));
        assert!(docs.iter().any(|d| d.slug == "testing"));
        assert!(docs.iter().any(|d| d.slug == "architecture"));
        assert!(docs.iter().any(|d| d.slug == "conventions"));
        assert!(docs.iter().any(|d| d.slug == "schema"));
    }

    #[test]
    fn test_render_docs_shell_contains_sidebar_and_content() {
        let docs = get_default_docs();
        let html = render_docs_shell(&docs, "getting-started");
        assert!(html.contains("Syathir Documentation"));
        assert!(html.contains("Getting Started"));
        assert!(html.contains("/docs/getting-started"));
        assert!(html.contains("/docs/architecture"));
        assert!(html.contains("renderMarkdownOffline"));
        assert!(!html.contains("cdn.tailwindcss.com"));
        assert!(!html.contains("cdn.jsdelivr.net"));
        assert!(html.contains(r#"rel="noopener noreferrer""#));
    }

    #[test]
    fn test_render_docs_shell_escapes_inline_script_json() {
        let docs = vec![DocItem {
            slug: "xss".to_string(),
            title: "XSS Test".to_string(),
            category: "Security".to_string(),
            content: "</script><img src=x>&\u{2028}\u{2029}<!--".to_string(),
        }];
        let html = render_docs_shell(&docs, "xss");
        assert!(!html.contains("</script><img"));
        assert!(html.contains(r#"\u003c/script\u003e\u003cimg src=x\u003e\u0026\u2028\u2029\u003c!--"#));
    }
}
