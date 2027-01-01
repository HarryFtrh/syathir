use super::*;

/// Optional HTML-to-PDF adapter using a Gotenberg sidecar (`/forms/chromium/convert/html`).
///
/// Use this when you need pixel-exact HTML+CSS `@page` rendering via headless Chromium.
#[cfg(feature = "client")]
#[derive(Clone)]
pub struct GotenbergPdfRenderer {
    base_url: String,
    timeout: std::time::Duration,
    max_pdf_bytes: usize,
    bearer_token: Option<String>,
    client: std::result::Result<reqwest::Client, String>,
}

#[cfg(feature = "client")]
impl std::fmt::Debug for GotenbergPdfRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GotenbergPdfRenderer")
            .field("base_url", &self.base_url)
            .field("timeout", &self.timeout)
            .field("max_pdf_bytes", &self.max_pdf_bytes)
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

#[cfg(feature = "client")]
impl GotenbergPdfRenderer {
    pub fn new(base_url: impl Into<String>) -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(std::sync::Arc::new(
                crate::client::MetadataBlockingDnsResolver,
            ))
            .build()
            .map_err(|e| format!("Failed to initialize Gotenberg HTTP client: {e}"));
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            timeout: std::time::Duration::from_secs(30),
            max_pdf_bytes: 25 * 1024 * 1024,
            bearer_token: None,
            client,
        }
    }

    pub fn timeout(mut self, timeout: std::time::Duration) -> Self {
        self.timeout = timeout.max(std::time::Duration::from_secs(1));
        self
    }

    pub fn max_pdf_bytes(mut self, max_bytes: usize) -> Self {
        self.max_pdf_bytes = max_bytes.max(1024);
        self
    }

    pub fn bearer_token(mut self, token: impl Into<String>) -> Self {
        let trimmed = token.into().trim().to_string();
        self.bearer_token = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
        self
    }

    /// Render a [`crate::export::document::PrintDocument`] to binary PDF via Gotenberg.
    pub async fn render_print_document(
        &self,
        doc: &crate::export::document::PrintDocument,
    ) -> syathir_core::Result<Vec<u8>> {
        self.render_html(&doc.render_html()).await
    }

    /// Render raw HTML+CSS to binary `application/pdf` via Gotenberg Chromium endpoint.
    pub async fn render_html(&self, html: &str) -> syathir_core::Result<Vec<u8>> {
        use syathir_core::SyathirError;

        if self.base_url.is_empty()
            || (!self.base_url.starts_with("http://") && !self.base_url.starts_with("https://"))
        {
            return Err(SyathirError::Config(
                "Gotenberg base_url must start with http:// or https://".into(),
            ));
        }
        crate::client::validate_not_cloud_metadata_url(&self.base_url)
            .map_err(SyathirError::Config)?;

        let boundary = format!("----syathir-pdf-{}", uuid::Uuid::new_v4().simple());
        let mut body = Vec::with_capacity(html.len() + 256);
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"index.html\"\r\nContent-Type: text/html; charset=utf-8\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(html.as_bytes());
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let client = self
            .client
            .as_ref()
            .map_err(|e| SyathirError::Config(e.clone()))?;
        let url = format!("{}/forms/chromium/convert/html", self.base_url);
        let mut req = client
            .post(url)
            .timeout(self.timeout)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body);
        if let Some(ref tok) = self.bearer_token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {tok}"));
        }

        let resp = req.send().await.map_err(|e| {
            SyathirError::Internal(format!("Gotenberg request failed: {}", e.without_url()))
        })?;

        if !resp.status().is_success() {
            return Err(SyathirError::Internal(format!(
                "Gotenberg PDF render returned HTTP {}",
                resp.status().as_u16()
            )));
        }

        let mut pdf_bytes = Vec::new();
        let mut stream = resp.bytes_stream();
        use futures_util::StreamExt;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| {
                SyathirError::Internal(format!("Failed reading Gotenberg PDF stream: {e}"))
            })?;
            if pdf_bytes.len().saturating_add(chunk.len()) > self.max_pdf_bytes {
                return Err(SyathirError::Validation(format!(
                    "Rendered PDF exceeds maximum allowed size of {} bytes",
                    self.max_pdf_bytes
                )));
            }
            pdf_bytes.extend_from_slice(&chunk);
        }

        if !pdf_bytes.starts_with(b"%PDF-") {
            return Err(SyathirError::Internal(
                "Gotenberg response did not contain a valid %PDF- binary header".into(),
            ));
        }
        Ok(pdf_bytes)
    }
}
