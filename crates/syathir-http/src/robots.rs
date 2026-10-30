//! RFC 9309 — Robots Exclusion Protocol (`/robots.txt`) and Sitemaps.
//!
//! Provides automated rendering of `/robots.txt` complying with the official
//! IETF RFC 9309 specification, alongside XML Sitemaps (sitemaps.org).

use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;

/// Directives for a specific crawler or User-Agent group in RFC 9309.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RobotsGroup {
    pub user_agent: String,
    pub allow: Vec<String>,
    pub disallow: Vec<String>,
    pub crawl_delay: Option<u32>,
}

impl RobotsGroup {
    /// Create a new rule group for a specific user-agent (e.g. `Googlebot`, `*`).
    pub fn new(user_agent: impl Into<String>) -> Self {
        Self {
            user_agent: user_agent.into(),
            allow: Vec::new(),
            disallow: Vec::new(),
            crawl_delay: None,
        }
    }

    /// Default group for all crawlers (`User-agent: *`).
    pub fn all() -> Self {
        Self::new("*")
    }

    /// Add an `Allow:` pattern.
    pub fn allow(mut self, path: impl Into<String>) -> Self {
        self.allow.push(path.into());
        self
    }

    /// Add a `Disallow:` pattern.
    pub fn disallow(mut self, path: impl Into<String>) -> Self {
        self.disallow.push(path.into());
        self
    }

    /// Set an optional `Crawl-delay:` in seconds.
    pub fn crawl_delay(mut self, delay_seconds: u32) -> Self {
        self.crawl_delay = Some(delay_seconds);
        self
    }
}

/// Configuration descriptor for RFC 9309 `/robots.txt`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RobotsConfig {
    pub groups: Vec<RobotsGroup>,
    pub sitemaps: Vec<String>,
    pub host: Option<String>,
}

impl RobotsConfig {
    /// Create an empty robots configuration.
    pub fn new() -> Self {
        Self::default()
    }

    /// Helper to allow all crawlers access to entire site.
    pub fn allow_all() -> Self {
        Self::new().with_group(RobotsGroup::all().allow("/"))
    }

    /// Helper to disallow all crawlers from entire site.
    pub fn disallow_all() -> Self {
        Self::new().with_group(RobotsGroup::all().disallow("/"))
    }

    /// Add a robot group.
    pub fn with_group(mut self, group: RobotsGroup) -> Self {
        self.groups.push(group);
        self
    }

    /// Add an XML sitemap URL directive (`Sitemap: ...`).
    pub fn with_sitemap(mut self, sitemap_url: impl Into<String>) -> Self {
        self.sitemaps.push(sitemap_url.into());
        self
    }

    /// Set default Host header.
    pub fn with_host(mut self, host: impl Into<String>) -> Self {
        self.host = Some(host.into());
        self
    }

    /// Render standard RFC 9309 text formatted payload.
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(512);

        for group in &self.groups {
            out.push_str(&format!("User-agent: {}\n", group.user_agent));
            for d in &group.disallow {
                out.push_str(&format!("Disallow: {}\n", d));
            }
            for a in &group.allow {
                out.push_str(&format!("Allow: {}\n", a));
            }
            if let Some(delay) = group.crawl_delay {
                out.push_str(&format!("Crawl-delay: {}\n", delay));
            }
            out.push('\n');
        }

        for s in &self.sitemaps {
            out.push_str(&format!("Sitemap: {}\n", s));
        }

        if let Some(ref h) = self.host {
            out.push_str(&format!("Host: {}\n", h));
        }

        out
    }
}

/// Router mounting `GET /robots.txt`.
pub fn robots_txt_router(config: RobotsConfig) -> Router {
    Router::new().route(
        "/robots.txt",
        get(move || {
            let body = config.render();
            async move {
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                    body,
                )
                    .into_response()
            }
        }),
    )
}

/// A single URL entry in an XML sitemap complying with the sitemaps.org protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SitemapUrl {
    pub loc: String,
    pub lastmod: Option<String>,
    pub changefreq: Option<String>,
    pub priority: Option<String>,
}

impl SitemapUrl {
    /// Create a new sitemap URL entry.
    pub fn new(loc: impl Into<String>) -> Self {
        Self {
            loc: loc.into(),
            lastmod: None,
            changefreq: None,
            priority: None,
        }
    }

    /// Set last modification date in ISO-8601 / W3C format (e.g. `2026-10-30`).
    pub fn lastmod(mut self, date_iso8601: impl Into<String>) -> Self {
        self.lastmod = Some(date_iso8601.into());
        self
    }

    /// Set change frequency (`always`, `hourly`, `daily`, `weekly`, `monthly`, `yearly`, `never`).
    pub fn changefreq(mut self, freq: impl Into<String>) -> Self {
        self.changefreq = Some(freq.into());
        self
    }

    /// Set crawl priority from `0.0` to `1.0`.
    pub fn priority(mut self, priority: impl Into<String>) -> Self {
        self.priority = Some(priority.into());
        self
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Render a collection of [`SitemapUrl`] as XML compliant with sitemaps.org standard.
pub fn render_sitemap_xml(urls: &[SitemapUrl]) -> String {
    let mut xml = String::with_capacity(1024);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n");

    for u in urls {
        xml.push_str("  <url>\n");
        xml.push_str(&format!("    <loc>{}</loc>\n", xml_escape(&u.loc)));
        if let Some(ref lm) = u.lastmod {
            xml.push_str(&format!("    <lastmod>{}</lastmod>\n", xml_escape(lm)));
        }
        if let Some(ref cf) = u.changefreq {
            xml.push_str(&format!("    <changefreq>{}</changefreq>\n", xml_escape(cf)));
        }
        if let Some(ref p) = u.priority {
            xml.push_str(&format!("    <priority>{}</priority>\n", xml_escape(p)));
        }
        xml.push_str("  </url>\n");
    }

    xml.push_str("</urlset>");
    xml
}

/// Router mounting `GET /sitemap.xml`.
pub fn sitemap_xml_router(urls: Vec<SitemapUrl>) -> Router {
    Router::new().route(
        "/sitemap.xml",
        get(move || {
            let body = render_sitemap_xml(&urls);
            async move {
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                    body,
                )
                    .into_response()
            }
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::extract::Request;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_robots_txt_rfc9309_rendering_and_router() {
        let config = RobotsConfig::new()
            .with_group(
                RobotsGroup::all()
                    .allow("/")
                    .disallow("/admin")
                    .disallow("/api/internal")
                    .crawl_delay(2),
            )
            .with_group(RobotsGroup::new("BadBot").disallow("/"))
            .with_sitemap("https://example.com/sitemap.xml")
            .with_host("example.com");

        let app = robots_txt_router(config);
        let req = Request::builder()
            .uri("/robots.txt")
            .body(Body::empty())
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get("content-type").unwrap().to_str().unwrap(),
            "text/plain; charset=utf-8"
        );

        let body_bytes = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        let body = String::from_utf8(body_bytes.to_vec()).unwrap();
        assert!(body.contains("User-agent: *"));
        assert!(body.contains("Disallow: /admin"));
        assert!(body.contains("Allow: /"));
        assert!(body.contains("Crawl-delay: 2"));
        assert!(body.contains("User-agent: BadBot"));
        assert!(body.contains("Sitemap: https://example.com/sitemap.xml"));
        assert!(body.contains("Host: example.com"));
    }

    #[tokio::test]
    async fn test_sitemap_xml_rendering_and_router() {
        let urls = vec![
            SitemapUrl::new("https://example.com/")
                .lastmod("2026-10-30")
                .changefreq("daily")
                .priority("1.0"),
            SitemapUrl::new("https://example.com/about")
                .changefreq("monthly")
                .priority("0.8"),
        ];

        let app = sitemap_xml_router(urls);
        let req = Request::builder()
            .uri("/sitemap.xml")
            .body(Body::empty())
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get("content-type").unwrap().to_str().unwrap(),
            "application/xml; charset=utf-8"
        );

        let body_bytes = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        let body = String::from_utf8(body_bytes.to_vec()).unwrap();
        assert!(body.contains("<loc>https://example.com/</loc>"));
        assert!(body.contains("<lastmod>2026-10-30</lastmod>"));
        assert!(body.contains("<changefreq>daily</changefreq>"));
        assert!(body.contains("<priority>1.0</priority>"));
        assert!(body.contains("<loc>https://example.com/about</loc>"));
    }
}
