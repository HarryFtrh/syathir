use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
use anyhow::Result;
use serde_json::{json, Value};

use super::schema::{parser, validate};

pub fn run_lsp_server() -> Result<()> {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let stdout = io::stdout();
    let mut writer = stdout.lock();

    let mut open_docs: HashMap<String, String> = HashMap::new();

    loop {
        let mut line = String::new();
        let bytes_read = reader.read_line(&mut line)?;
        if bytes_read == 0 {
            break;
        }

        let line_trimmed = line.trim();
        if let Some(rest) = line_trimmed.strip_prefix("Content-Length:") {
            const MAX_LSP_CONTENT_LEN: usize = 4 * 1024 * 1024;
            let len_str = rest.trim();
            let content_len: usize = len_str.parse().unwrap_or(0);
            if content_len == 0 || content_len > MAX_LSP_CONTENT_LEN {
                anyhow::bail!("invalid or oversized LSP Content-Length: {content_len}");
            }

            loop {
                let mut hdr = String::new();
                let n = reader.read_line(&mut hdr)?;
                if n == 0 || hdr == "\r\n" || hdr == "\n" {
                    break;
                }
            }

            let mut payload_buf = vec![0u8; content_len];
            reader.read_exact(&mut payload_buf)?;

            let msg_str = String::from_utf8_lossy(&payload_buf);
            if let Ok(req) = serde_json::from_str::<Value>(&msg_str) {
                let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let id = req.get("id");

                match method {
                    "initialize" => {
                        let response = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "capabilities": {
                                    "textDocumentSync": 1,
                                    "hoverProvider": true,
                                    "documentSymbolProvider": true,
                                },
                                "serverInfo": {
                                    "name": "syathir-lsp",
                                    "version": env!("CARGO_PKG_VERSION"),
                                }
                            }
                        });
                        send_response(&mut writer, &response)?;
                    }
                    "shutdown" => {
                        let response = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": Value::Null,
                        });
                        send_response(&mut writer, &response)?;
                    }
                    "exit" => {
                        break;
                    }
                    "textDocument/didOpen" => {
                        if let Some(params) = req.get("params") {
                            if let (Some(uri), Some(text)) = (
                                params.get("textDocument").and_then(|td| td.get("uri")).and_then(|u| u.as_str()),
                                params.get("textDocument").and_then(|td| td.get("text")).and_then(|t| t.as_str()),
                            ) {
                                open_docs.insert(uri.to_string(), text.to_string());
                                publish_diagnostics(&mut writer, uri, text)?;
                            }
                        }
                    }
                    "textDocument/didChange" => {
                        if let Some(params) = req.get("params") {
                            if let (Some(uri), Some(changes)) = (
                                params.get("textDocument").and_then(|td| td.get("uri")).and_then(|u| u.as_str()),
                                params.get("contentChanges").and_then(|c| c.as_array()),
                            ) {
                                if let Some(last_change) = changes.last() {
                                    if let Some(text) = last_change.get("text").and_then(|t| t.as_str()) {
                                        open_docs.insert(uri.to_string(), text.to_string());
                                        publish_diagnostics(&mut writer, uri, text)?;
                                    }
                                }
                            }
                        }
                    }
                    "textDocument/hover" => {
                        if let Some(id) = id {
                            let mut hover_contents = "Syathir Schema DSL".to_string();
                            if let Some(params) = req.get("params") {
                                if let (Some(uri), Some(pos)) = (
                                    params.get("textDocument").and_then(|td| td.get("uri")).and_then(|u| u.as_str()),
                                    params.get("position"),
                                ) {
                                    let line = pos.get("line").and_then(|l| l.as_u64()).unwrap_or(0) as usize;
                                    let col = pos.get("character").and_then(|c| c.as_u64()).unwrap_or(0) as usize;

                                    if let Some(doc_text) = open_docs.get(uri) {
                                        hover_contents = compute_hover_info(doc_text, line, col);
                                    }
                                }
                            }

                            let response = json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "contents": {
                                        "kind": "markdown",
                                        "value": hover_contents,
                                    }
                                }
                            });
                            send_response(&mut writer, &response)?;
                        }
                    }
                    "textDocument/documentSymbol" => {
                        if let Some(id) = id {
                            let mut symbols = Vec::new();
                            if let Some(params) = req.get("params") {
                                if let Some(uri) = params.get("textDocument").and_then(|td| td.get("uri")).and_then(|u| u.as_str()) {
                                    if let Some(doc_text) = open_docs.get(uri) {
                                        symbols = compute_document_symbols(doc_text);
                                    }
                                }
                            }
                            let response = json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": symbols,
                            });
                            send_response(&mut writer, &response)?;
                        }
                    }
                    "textDocument/didClose" => {
                        if let Some(uri) = req
                            .get("params")
                            .and_then(|p| p.get("textDocument"))
                            .and_then(|td| td.get("uri"))
                            .and_then(|u| u.as_str())
                        {
                            open_docs.remove(uri);
                        }
                    }
                    other => {
                        if let Some(id) = id {
                            let response = json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": {
                                    "code": -32601,
                                    "message": format!("Method not found: {other}"),
                                }
                            });
                            send_response(&mut writer, &response)?;
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

fn send_response<W: Write>(writer: &mut W, response: &Value) -> Result<()> {
    let body = serde_json::to_string(response)?;
    let msg = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
    writer.write_all(msg.as_bytes())?;
    writer.flush()?;
    Ok(())
}

fn diag_to_lsp(diag: &super::schema::error::Diagnostic) -> Value {
    let span = diag.primary_span.unwrap_or_else(super::schema::ast::Span::dummy);
    let start_line = span.start.line.saturating_sub(1);
    let start_col = span.start.column.saturating_sub(1);
    let end_line = if span.end.line > 0 {
        span.end.line - 1
    } else {
        start_line
    };
    let end_col = if span.end.column > start_col {
        span.end.column.saturating_sub(1)
    } else {
        start_col + 1
    };

    json!({
        "range": {
            "start": { "line": start_line, "character": start_col },
            "end": { "line": end_line, "character": end_col },
        },
        "severity": 1,
        "code": diag.code,
        "source": "syathir",
        "message": diag.message,
    })
}

pub fn compute_diagnostics_for_text(text: &str) -> Vec<Value> {
    let mut diagnostics = Vec::new();

    match parser::parse_str(text) {
        Err(parse_err) => {
            diagnostics.push(diag_to_lsp(&parse_err));
        }
        Ok(ast) => {
            if let Err(val_errors) = validate::validate_schema(&ast) {
                for err in val_errors {
                    diagnostics.push(diag_to_lsp(&err));
                }
            }
        }
    }

    diagnostics
}

fn publish_diagnostics<W: Write>(writer: &mut W, uri: &str, text: &str) -> Result<()> {
    let diagnostics = compute_diagnostics_for_text(text);
    let notification = json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {
            "uri": uri,
            "diagnostics": diagnostics,
        }
    });
    send_response(writer, &notification)
}

pub fn compute_hover_info(text: &str, line_idx: usize, col_idx: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if line_idx >= lines.len() {
        return "Syathir Schema DSL".to_string();
    }
    let line = lines[line_idx];
    let word = extract_word_at_col(line, col_idx);

    if word.is_empty() {
        return "Syathir Schema DSL".to_string();
    }

    match word.as_str() {
        "model" => "**model**: Declares a new domain entity and database table.".to_string(),
        "enum" => "**enum**: Declares a closed set of string variants for type-safe validation.".to_string(),
        "Id" => "**Id**: Auto-incrementing primary key identifier (BIGINT in SQL, `int` in Dart/Rust).".to_string(),
        "String" => "**String(length)**: Variable-length character string (VARCHAR in SQL).".to_string(),
        "Text" => "**Text**: Long text or unstructured content (TEXT in SQL).".to_string(),
        "Int" => "**Int**: 32-bit signed integer (INTEGER in SQL).".to_string(),
        "BigInt" => "**BigInt**: 64-bit signed integer (BIGINT in SQL).".to_string(),
        "Double" => "**Double**: Double-precision floating point number (FLOAT8 in SQL).".to_string(),
        "Decimal" => "**Decimal(precision, scale)**: Exact fixed-point numeric type for currencies and financial calculations.".to_string(),
        "Boolean" => "**Boolean**: True or false boolean flag.".to_string(),
        "DateTime" => "**DateTime**: UTC timestamp with timezone support.".to_string(),
        "Json" => "**Json**: Structured JSON/JSONB document data.".to_string(),
        "@primary" => "**@primary**: Marks this field as the model's primary key.".to_string(),
        "@unique" => "**@unique**: Enforces a unique index constraint on this column in the database.".to_string(),
        "@default" => "**@default(val)**: Assigns a default fallback value when field is omitted.".to_string(),
        _ => format!("**`{word}`**: Syathir Schema symbol"),
    }
}

fn extract_word_at_col(line: &str, col: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    if col >= chars.len() {
        return String::new();
    }

    let mut start = col;
    while start > 0 && is_ident_char(chars[start - 1]) {
        start -= 1;
    }

    let mut end = col;
    while end < chars.len() && is_ident_char(chars[end]) {
        end += 1;
    }

    chars[start..end].iter().collect()
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '@'
}

pub fn compute_document_symbols(text: &str) -> Vec<Value> {
    let mut symbols = Vec::new();
    if let Ok(ast) = parser::parse_str(text) {
        for m in &ast.models {
            let mut field_symbols = Vec::new();
            for f in &m.fields {
                let f_start_line = f.span.start.line.saturating_sub(1);
                let f_start_col = f.span.start.column.saturating_sub(1);
                let f_end_line = f.span.end.line.saturating_sub(1);
                let f_end_col = f.span.end.column.saturating_sub(1);

                field_symbols.push(json!({
                    "name": f.name,
                    "kind": 8,
                    "range": {
                        "start": { "line": f_start_line, "character": f_start_col },
                        "end": { "line": f_end_line, "character": f_end_col },
                    },
                    "selectionRange": {
                        "start": { "line": f_start_line, "character": f_start_col },
                        "end": { "line": f_end_line, "character": f_end_col },
                    }
                }));
            }

            let m_start_line = m.span.start.line.saturating_sub(1);
            let m_start_col = m.span.start.column.saturating_sub(1);
            let m_end_line = m.span.end.line.saturating_sub(1);
            let m_end_col = m.span.end.column.saturating_sub(1);

            symbols.push(json!({
                "name": m.name,
                "kind": 5,
                "range": {
                    "start": { "line": m_start_line, "character": m_start_col },
                    "end": { "line": m_end_line, "character": m_end_col },
                },
                "selectionRange": {
                    "start": { "line": m_start_line, "character": m_start_col },
                    "end": { "line": m_end_line, "character": m_end_col },
                },
                "children": field_symbols,
            }));
        }
    }
    symbols
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lsp_diagnostics_computation_valid_schema() {
        let src = r#"
            model User {
                id Id @primary
                email String(255) @unique
            }
        "#;
        let diags = compute_diagnostics_for_text(src);
        assert!(diags.is_empty(), "valid schema should have 0 diagnostics: {:?}", diags);
    }

    #[test]
    fn test_lsp_diagnostics_computation_invalid_syntax() {
        let src = r#"
            model User {
                id Id @primary
                email String(invalid
            }
        "#;
        let diags = compute_diagnostics_for_text(src);
        assert_eq!(diags.len(), 1);
        let msg = diags[0].get("message").unwrap().as_str().unwrap();
        assert!(!msg.is_empty());
        assert_eq!(diags[0].get("severity").unwrap(), 1);
    }

    #[test]
    fn test_lsp_hover_keywords() {
        let hover = compute_hover_info("model Order {", 0, 2);
        assert!(hover.contains("Declares a new domain entity"));

        let hover_primary = compute_hover_info("    id Id @primary", 0, 12);
        assert!(hover_primary.contains("primary key"));
    }

    #[test]
    fn test_lsp_document_symbols() {
        let src = r#"
            model Order {
                id Id @primary
                total Double
            }
        "#;
        let symbols = compute_document_symbols(src);
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].get("name").unwrap().as_str().unwrap(), "Order");
        let children = symbols[0].get("children").unwrap().as_array().unwrap();
        assert_eq!(children.len(), 2);
    }
}
