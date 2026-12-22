use super::*;

#[cfg(test)]
mod view_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_view_render_default_app_template() {
        let data = json!({
            "title": "Welcome to Syathir",
            "content": "Modular monolith with precision in motion."
        });

        let rendered = render("app", &data).unwrap();
        assert!(rendered.contains("<title>Welcome to Syathir</title>"));
        assert!(rendered.contains("Modular monolith with precision in motion."));
    }

    #[test]
    fn test_view_engine_custom_registration() {
        let engine = ViewEngine::new();
        engine.register(
            "alert",
            r#"<div class="alert alert-{{ type }}">{{ message }}</div>"#,
        );

        let data = json!({
            "type": "success",
            "message": "Deployment completed without error."
        });

        let rendered = engine.render("alert", &data).unwrap();
        assert_eq!(
            rendered,
            r#"<div class="alert alert-success">Deployment completed without error.</div>"#
        );
    }

    #[test]
    fn test_view_not_found_error() {
        let res = render("non_existent", &json!({}));
        assert!(res.is_err());
    }

    #[test]
    fn test_view_if_else_unless_and_foreach_directives() {
        let tpl = concat!(
            "@if(user.role == 'admin')<span>Admin: {{ user.name }}</span>@else<span>Member: {{ user.name }}</span>@endif|",
            "@unless(user.suspended)ACTIVE@endunless|",
            "<ul>@foreach(items as item)<li data-i=\"{{ loop.iteration }}\">@if(item.featured)*@endif{{ item.title }}</li>@empty<li>Empty</li>@endforeach</ul>|",
            "@foreach(empty_list as x){{ x }}@empty<span>NONE</span>@endforeach"
        );

        let data = json!({
            "user": { "name": "<Alice>", "role": "admin", "suspended": false },
            "items": [
                { "title": "Rust & Axum", "featured": true },
                { "title": "Syathir", "featured": false }
            ],
            "empty_list": []
        });

        let rendered = render_template(tpl, &data);
        assert_eq!(
            rendered,
            "<span>Admin: &lt;Alice&gt;</span>|ACTIVE|<ul><li data-i=\"1\">*Rust &amp; Axum</li><li data-i=\"2\">Syathir</li></ul>|<span>NONE</span>"
        );

        let ssti_data = json!({
            "user": { "name": "@if(true){{ secret }}@endif", "role": "member", "suspended": true },
            "secret": "LEAKED",
            "items": [],
            "empty_list": []
        });
        let safe_rendered = render_template(tpl, &ssti_data);
        assert!(!safe_rendered.contains("LEAKED"));
        assert!(safe_rendered.contains("Member: @if(true){{ secret }}@endif"));
    }

    #[test]
    fn test_view_xss_escaping_and_raw_rendering() {
        let data = json!({
            "bio": "<script>alert('xss')</script>",
            "raw_html": "<strong>safe badge</strong>"
        });

        let template = "Escaped: {{ bio }} | Raw: {{{ raw_html }}} | Bang: {!! raw_html !!}";
        let rendered = render_template(template, &data);

        assert!(rendered.contains("&lt;script&gt;alert(&#x27;xss&#x27;)&lt;/script&gt;"));
        assert!(!rendered.contains("<script>"));

        assert!(rendered.contains("Raw: <strong>safe badge</strong>"));
        assert!(rendered.contains("Bang: <strong>safe badge</strong>"));
    }

    #[test]
    fn test_view_secondary_template_injection_prevented() {
        let data = json!({
            "user_comment": "Malicious payload: {{ secret_token }} and {{{ admin_secret }}}",
            "secret_token": "EXPOSED_SUPER_SECRET_123",
            "admin_secret": "EXPOSED_ADMIN_456"
        });

        let template = "User says: {{ user_comment }}";
        let rendered = render_template(template, &data);

        assert!(!rendered.contains("EXPOSED_SUPER_SECRET_123"));
        assert!(!rendered.contains("EXPOSED_ADMIN_456"));
        assert!(rendered
            .contains("User says: Malicious payload: {{ secret_token }} and {{{ admin_secret }}}"));
    }

    #[test]
    fn test_view_nested_dot_notation_and_arrays() {
        let data = json!({
            "user": {
                "profile": {
                    "email": "user@example.com"
                }
            },
            "items": [
                { "name": "First Item" },
                { "name": "Second Item" }
            ]
        });

        let template = "Email: {{ user.profile.email }} | Item: {{ items.0.name }}";
        let rendered = render_template(template, &data);
        assert_eq!(rendered, "Email: user@example.com | Item: First Item");
    }

    #[test]
    fn test_view_includes_and_recursion_limit() {
        let engine = ViewEngine::new();
        engine.register("nav", "<nav>Brand: {{ brand }}</nav>");
        engine.register("footer", "<footer>Copyright 2026</footer>");
        engine.register(
            "page",
            "<div>@include('nav')<main>Welcome</main>@include(\"footer\")</div>",
        );

        let res = engine
            .render("page", &json!({ "brand": "Syathir Enterprise" }))
            .unwrap();
        assert_eq!(res, "<div><nav>Brand: Syathir Enterprise</nav><main>Welcome</main><footer>Copyright 2026</footer></div>");

        let circular_engine = ViewEngine::new();
        circular_engine.register("a", "@include('b')");
        circular_engine.register("b", "@include('a')");
        let err = circular_engine.render("a", &json!({})).unwrap_err();
        assert!(
            matches!(err, SyathirError::Internal(msg) if msg.contains("recursion depth exceeded"))
        );
    }

    #[test]
    fn test_view_template_layout_inheritance() {
        let engine = ViewEngine::new();
        engine.register(
            "layouts.master",
            r#"<!DOCTYPE html><html><head><title>@yield('title', 'Default Title')</title></head><body><header>Global Nav</header><main>@yield('content')</main><footer>@yield('footer', 'Default Footer')</footer></body></html>"#,
        );

        engine.register(
            "pages.home",
            r#"@extends('layouts.master')
@section('title', 'Home Page')
@section('content')
<h1>Welcome, {{ user.name }}!</h1>
<p>Your role is {{ user.role }}.</p>
@endsection
"#,
        );

        let data = json!({
            "user": {
                "name": "Sarah Connor",
                "role": "Admin"
            }
        });

        let rendered = engine.render("pages.home", &data).unwrap();
        assert!(rendered.contains("<title>Home Page</title>"));
        assert!(rendered.contains("<header>Global Nav</header>"));
        assert!(rendered.contains("<h1>Welcome, Sarah Connor!</h1>"));
        assert!(rendered.contains("<p>Your role is Admin.</p>"));
        assert!(rendered.contains("<footer>Default Footer</footer>"));
    }

    #[test]
    fn test_view_fluent_builder_and_data_binding() {
        #[derive(Serialize)]
        struct PageMeta {
            title: &'static str,
            version: u32,
        }

        let v = View::make("welcome")
            .with("name", "Alice")
            .with("count", 42)
            .with_data(&PageMeta {
                title: "Home",
                version: 2,
            })
            .with_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))
            .status(StatusCode::CREATED);

        assert_eq!(v.name, "welcome");
        assert_eq!(v.status, StatusCode::CREATED);
        assert_eq!(v.data.get("name").unwrap(), "Alice");
        assert_eq!(v.data.get("count").unwrap(), 42);
        assert_eq!(v.data.get("title").unwrap(), "Home");
        assert_eq!(v.data.get("version").unwrap(), 2);
        assert_eq!(v.headers.len(), 1);
    }

    #[test]
    fn test_view_missing_template_returns_500_plain_text() {
        let res = View::make("__nonexistent_template_xyz__").into_response();
        assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/plain; charset=utf-8"
        );
    }

    #[test]
    fn test_view_nested_unless_balanced() {
        let tpl = "@unless(a)outer-@unless(b)inner@endunless-after@endunless|done";
        assert_eq!(
            render_template(tpl, &json!({"a": false, "b": false})),
            "outer-inner-after|done"
        );
        assert_eq!(
            render_template(tpl, &json!({"a": true, "b": false})),
            "|done"
        );
    }

    #[test]
    fn test_view_compound_conditions_and_key_value_foreach() {
        let tpl =
            "@if(role == 'admin' && level >= 5)OK@else\nNO@endif|@if(a || count < 3)YES@endif";
        assert_eq!(
            render_template(
                tpl,
                &json!({"role": "admin", "level": 5, "a": false, "count": 2})
            ),
            "OK|YES"
        );
        assert_eq!(
            render_template(
                tpl,
                &json!({"role": "user", "level": 5, "a": false, "count": 9})
            ),
            "\nNO|"
        );

        let arr_tpl = "@foreach(items as idx => val){{idx}}:{{val}};@endforeach";
        assert_eq!(
            render_template(arr_tpl, &json!({"items": ["x", "y"]})),
            "0:x;1:y;"
        );

        let obj_tpl = "@foreach(meta as k => v){{k}}={{v}};@endforeach";
        let rendered = render_template(obj_tpl, &json!({"meta": {"env": "prod"}}));
        assert_eq!(rendered, "env=prod;");
    }
}

#[test]
fn test_apply_yields_unclosed_paren_does_not_corrupt_output() {
    let sections = HashMap::new();
    let malformed = "<h1>@yield('title', 'Default'</h1>";
    assert_eq!(apply_yields(malformed, &sections), malformed);
}

#[test]
fn test_view_quote_aware_directive_parens() {
    let engine = ViewEngine::new();
    engine.register("card(1)", "<span>Card One</span>");
    engine.register(
        "layout",
        "<title>@yield('title', 'Default (v1)')</title><main>@yield('body')</main><footer>@yield('note', 'OK ) end')</footer>",
    );
    engine.register(
        "page",
        "@extends('layout')\n@section('title', 'Report (2026)')\n@section('body')@include('card(1)')@endsection",
    );
    let rendered = engine.render("page", &serde_json::json!({})).unwrap();
    assert!(rendered.contains("<title>Report (2026)</title>"));
    assert!(rendered.contains("<main><span>Card One</span></main>"));
    assert!(rendered.contains("<footer>OK ) end</footer>"));
}

#[test]
fn test_view_scan_and_register_depth_and_symlink_protection() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let secret_file = outside.path().join("secret.html");
    std::fs::write(&secret_file, "<p>LEAKED</p>").unwrap();

    let safe_dir = root.path().join("pages");
    std::fs::create_dir_all(&safe_dir).unwrap();
    std::fs::write(safe_dir.join("ok.html"), "<p>SAFE</p>").unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&secret_file, root.path().join("escape.html")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("escape_dir")).unwrap();
    }

    let mut deep = root.path().to_path_buf();
    for i in 0..=MAX_VIEW_SCAN_DEPTH + 1 {
        deep = deep.join(format!("d{i}"));
    }
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("too_deep.html"), "<p>DEEP</p>").unwrap();

    let engine = ViewEngine::new();
    engine.load_directory(root.path());

    assert!(engine.has("pages/ok"));
    assert!(engine.has("pages.ok"));
    #[cfg(unix)]
    {
        assert!(!engine.has("escape"));
        assert!(!engine.has("escape_dir/secret"));
    }
    let deep_name = (0..=MAX_VIEW_SCAN_DEPTH + 1)
        .map(|i| format!("d{i}"))
        .chain(std::iter::once("too_deep".to_string()))
        .collect::<Vec<_>>()
        .join("/");
    assert!(!engine.has(&deep_name));
}
