use syathir_core::{Result, SyathirError};

use super::Message;

#[derive(Debug, Clone)]
enum MailBlock {
    Greeting(String),
    Line(String),
    Action { label: String, url: String },
    KvTable(Vec<(String, String)>),
    CodeBox(String),
    Divider,
    Outro(String),
}

/// Zero-dependency, XSS-safe responsive HTML & plain-text email builder.
#[derive(Debug, Clone)]
pub struct MailTemplate {
    subject: String,
    brand: String,
    accent_color: String,
    footer: Option<String>,
    blocks: Vec<MailBlock>,
}

impl MailTemplate {
    pub fn new(subject: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
            brand: "Syathir".to_string(),
            accent_color: "#4f46e5".to_string(),
            footer: None,
            blocks: Vec::new(),
        }
    }

    pub fn brand(mut self, brand: impl Into<String>) -> Self {
        self.brand = brand.into();
        self
    }

    /// Set primary CTA button/header accent hex color (defaults to `#4f46e5`).
    /// Non-hex values are ignored to prevent CSS injection.
    pub fn accent_color(mut self, hex_color: impl Into<String>) -> Self {
        let candidate = hex_color.into();
        let trimmed = candidate.trim();
        if is_safe_hex_color(trimmed) {
            self.accent_color = trimmed.to_string();
        }
        self
    }

    pub fn greeting(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(MailBlock::Greeting(text.into()));
        self
    }

    pub fn line(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(MailBlock::Line(text.into()));
        self
    }

    /// Add a primary CTA button. Only `https://` and `http://` URLs are accepted
    /// when rendering to prevent `javascript:` / `data:` phishing links.
    pub fn action(mut self, label: impl Into<String>, url: impl Into<String>) -> Self {
        self.blocks.push(MailBlock::Action {
            label: label.into(),
            url: url.into(),
        });
        self
    }

    pub fn kv_table<I, K, V>(mut self, rows: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let pairs = rows
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        self.blocks.push(MailBlock::KvTable(pairs));
        self
    }

    /// Highlighted monospace code box (ideal for OTP / 2FA / verification codes).
    pub fn code_box(mut self, code: impl Into<String>) -> Self {
        self.blocks.push(MailBlock::CodeBox(code.into()));
        self
    }

    pub fn divider(mut self) -> Self {
        self.blocks.push(MailBlock::Divider);
        self
    }

    pub fn outro(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(MailBlock::Outro(text.into()));
        self
    }

    pub fn footer(mut self, text: impl Into<String>) -> Self {
        self.footer = Some(text.into());
        self
    }

    /// Validate all embedded CTA URLs and render a responsive inline-CSS HTML email body.
    pub fn render_html(&self) -> Result<String> {
        let brand = html_escape(&self.brand);
        let subject = html_escape(&self.subject);
        let accent = &self.accent_color;

        let mut body_html = String::new();
        for block in &self.blocks {
            match block {
                MailBlock::Greeting(t) => {
                    body_html.push_str(&format!(
                        "<h2 style=\"margin:0 0 16px;font-size:18px;font-weight:700;color:#111827;\">{}</h2>",
                        html_escape(t)
                    ));
                }
                MailBlock::Line(t) => {
                    body_html.push_str(&format!(
                        "<p style=\"margin:0 0 14px;font-size:14px;line-height:1.6;color:#374151;\">{}</p>",
                        html_escape(t)
                    ));
                }
                MailBlock::Action { label, url } => {
                    validate_action_url(url)?;
                    let safe_url = html_escape(url.trim());
                    let safe_label = html_escape(label);
                    body_html.push_str(&format!(
                        "<div style=\"margin:24px 0;text-align:center;\"><a href=\"{safe_url}\" style=\"display:inline-block;padding:12px 24px;background:{accent};color:#ffffff;text-decoration:none;border-radius:8px;font-weight:600;font-size:14px;\">{safe_label}</a></div>"
                    ));
                }
                MailBlock::KvTable(pairs) => {
                    body_html.push_str("<table role=\"presentation\" style=\"width:100%;border-collapse:collapse;margin:16px 0;background:#f9fafb;border:1px solid #e5e7eb;border-radius:8px;\">");
                    for (k, v) in pairs {
                        body_html.push_str(&format!(
                            "<tr><td style=\"padding:8px 12px;font-size:13px;font-weight:600;color:#4b5563;border-bottom:1px solid #e5e7eb;width:40%;\">{}</td><td style=\"padding:8px 12px;font-size:13px;color:#111827;border-bottom:1px solid #e5e7eb;\">{}</td></tr>",
                            html_escape(k),
                            html_escape(v)
                        ));
                    }
                    body_html.push_str("</table>");
                }
                MailBlock::CodeBox(code) => {
                    body_html.push_str(&format!(
                        "<div style=\"margin:20px 0;padding:14px 18px;background:#f3f4f6;border:1px dashed #9ca3af;border-radius:8px;text-align:center;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:22px;font-weight:700;letter-spacing:4px;color:#111827;\">{}</div>",
                        html_escape(code)
                    ));
                }
                MailBlock::Divider => {
                    body_html.push_str(
                        "<hr style=\"border:none;border-top:1px solid #e5e7eb;margin:20px 0;\">",
                    );
                }
                MailBlock::Outro(t) => {
                    body_html.push_str(&format!(
                        "<p style=\"margin:16px 0 0;font-size:13px;line-height:1.6;color:#6b7280;\">{}</p>",
                        html_escape(t)
                    ));
                }
            }
        }

        let footer_text = self.footer.as_deref().map_or_else(
            || format!("&copy; {brand}. All rights reserved."),
            html_escape,
        );

        Ok(format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{subject}</title></head><body style=\"margin:0;padding:24px 12px;background:#f3f4f6;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;\"><div style=\"max-width:580px;margin:0 auto;background:#ffffff;border-radius:12px;overflow:hidden;border:1px solid #e5e7eb;\"><div style=\"background:{accent};padding:20px 24px;\"><span style=\"color:#ffffff;font-size:18px;font-weight:700;letter-spacing:0.3px;\">{brand}</span></div><div style=\"padding:28px 24px;\">{body_html}</div><div style=\"padding:16px 24px;background:#f9fafb;border-top:1px solid #e5e7eb;text-align:center;font-size:12px;color:#6b7280;\">{footer_text}</div></div></body></html>"
        ))
    }

    /// Render a clean plain-text representation of this email.
    pub fn render_text(&self) -> Result<String> {
        let mut lines = vec![
            self.brand.clone(),
            "=".repeat(self.brand.len().max(4)),
            String::new(),
        ];
        for block in &self.blocks {
            match block {
                MailBlock::Greeting(t) | MailBlock::Line(t) | MailBlock::Outro(t) => {
                    lines.push(t.clone());
                    lines.push(String::new());
                }
                MailBlock::Action { label, url } => {
                    validate_action_url(url)?;
                    lines.push(format!("{label}: {}", url.trim()));
                    lines.push(String::new());
                }
                MailBlock::KvTable(pairs) => {
                    for (k, v) in pairs {
                        lines.push(format!("- {k}: {v}"));
                    }
                    lines.push(String::new());
                }
                MailBlock::CodeBox(code) => {
                    lines.push(format!("[ {code} ]"));
                    lines.push(String::new());
                }
                MailBlock::Divider => {
                    lines.push("---".to_string());
                    lines.push(String::new());
                }
            }
        }
        if let Some(ref f) = self.footer {
            lines.push(f.clone());
        }
        Ok(lines.join("\n").trim().to_string())
    }

    /// Build a ready-to-send HTML [`Message`] addressed to `to`.
    pub fn into_message(&self, to: impl Into<String>) -> Result<Message> {
        let html = self.render_html()?;
        Ok(Message::to(to).subject(&self.subject).html(html))
    }

    /// Build a plain-text [`Message`] addressed to `to`.
    pub fn into_text_message(&self, to: impl Into<String>) -> Result<Message> {
        let text = self.render_text()?;
        Ok(Message::to(to).subject(&self.subject).body(text))
    }
}

fn validate_action_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(SyathirError::Validation(
            "MailTemplate action URL must start with http:// or https:// without whitespace".into(),
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    let after_scheme = if lower.starts_with("https://") {
        &trimmed[8..]
    } else if lower.starts_with("http://") {
        &trimmed[7..]
    } else {
        return Err(SyathirError::Validation(
            "MailTemplate action URL must start with http:// or https:// without whitespace".into(),
        ));
    };
    let host = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() {
        return Err(SyathirError::Validation(
            "MailTemplate action URL must include a non-empty host".into(),
        ));
    }
    Ok(())
}

fn is_safe_hex_color(s: &str) -> bool {
    let Some(hex_part) = s.strip_prefix('#') else {
        return false;
    };
    (hex_part.len() == 3 || hex_part.len() == 6) && hex_part.bytes().all(|b| b.is_ascii_hexdigit())
}

fn html_escape(input: &str) -> String {
    syathir_core::escape_html(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_template_renders_escaped_html_and_plain_text() {
        let tpl = MailTemplate::new("Invoice #101")
            .brand("Acme <ERP>")
            .accent_color("#7367F0")
            .greeting("Halo, <script>alert(1)</script>")
            .line("Tagihan Anda telah terbit.")
            .kv_table([("Total", "Rp 150.000"), ("Status", "Lunas")])
            .code_box("849201")
            .action("Lihat Faktur", "https://example.com/invoices/101")
            .outro("Terima kasih.");

        let html = tpl.render_html().unwrap();
        assert!(html.contains("#7367F0"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("Rp 150.000"));
        assert!(html.contains("849201"));

        let text = tpl.render_text().unwrap();
        assert!(text.contains("Lihat Faktur: https://example.com/invoices/101"));
        assert!(text.contains("- Total: Rp 150.000"));

        let msg = tpl.into_message("customer@example.com").unwrap();
        assert!(msg.html);
        assert_eq!(msg.subject, "Invoice #101");
    }

    #[test]
    fn mail_template_rejects_javascript_action_url() {
        let tpl = MailTemplate::new("Alert").action("Click", "javascript:alert(1)");
        assert!(tpl.render_html().is_err());
        assert!(tpl.render_text().is_err());
    }
}
