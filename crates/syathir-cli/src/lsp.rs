use anyhow::Result;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};

use super::schema::{parser, validate};

const MAX_LSP_HEADER_LINE_LEN: usize = 8 * 1024;
const MAX_LSP_CONTENT_LEN: usize = 16 * 1024 * 1024;
const MAX_LSP_OPEN_DOCS: usize = 1000;

enum ReadMessage {
    Eof,
    Message(Option<Value>),
}

fn read_header_line<R: BufRead>(reader: &mut R) -> Result<Option<String>> {
    let mut buf = Vec::new();
    let bytes_read = reader
        .by_ref()
        .take((MAX_LSP_HEADER_LINE_LEN + 1) as u64)
        .read_until(b'\n', &mut buf)?;
    if bytes_read == 0 {
        return Ok(None);
    }
    if buf.len() > MAX_LSP_HEADER_LINE_LEN {
        anyhow::bail!("LSP header line exceeds {MAX_LSP_HEADER_LINE_LEN} bytes");
    }
    let line = String::from_utf8(buf)
        .map_err(|e| anyhow::anyhow!("invalid UTF-8 in LSP header line: {e}"))?;
    Ok(Some(line))
}

fn parse_content_length_header(line: &str) -> Option<&str> {
    let (name, value) = line.split_once(':')?;
    if name.trim().eq_ignore_ascii_case("content-length") {
        Some(value.trim())
    } else {
        None
    }
}

fn read_lsp_message<R: BufRead>(reader: &mut R) -> Result<ReadMessage> {
    loop {
        let mut content_len: Option<usize> = None;
        let mut saw_any_header = false;
        loop {
            let Some(line) = read_header_line(reader)? else {
                return Ok(ReadMessage::Eof);
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            saw_any_header = true;
            if let Some(len_str) = parse_content_length_header(trimmed) {
                let parsed: usize = len_str
                    .parse()
                    .map_err(|_| anyhow::anyhow!("invalid LSP Content-Length: {len_str}"))?;
                if parsed == 0 || parsed > MAX_LSP_CONTENT_LEN {
                    anyhow::bail!("invalid or oversized LSP Content-Length: {parsed}");
                }
                content_len = Some(parsed);
            }
        }
        if !saw_any_header {
            continue;
        }
        let Some(content_len) = content_len else {
            anyhow::bail!("LSP message missing Content-Length header");
        };
        let mut payload_buf = vec![0u8; content_len];
        reader.read_exact(&mut payload_buf)?;
        let msg_str = String::from_utf8_lossy(&payload_buf);
        return Ok(ReadMessage::Message(
            serde_json::from_str::<Value>(&msg_str).ok(),
        ));
    }
}

fn insert_open_doc(open_docs: &mut HashMap<String, String>, uri: &str, text: &str) -> bool {
    const MAX_LSP_TOTAL_OPEN_BYTES: usize = 64 * 1024 * 1024;
    if !open_docs.contains_key(uri) && open_docs.len() >= MAX_LSP_OPEN_DOCS {
        return false;
    }
    let existing_len = open_docs.get(uri).map_or(0, String::len);
    let current_total: usize = open_docs.values().map(String::len).sum();
    let new_total = current_total
        .saturating_sub(existing_len)
        .saturating_add(text.len());
    if new_total > MAX_LSP_TOTAL_OPEN_BYTES {
        return false;
    }
    open_docs.insert(uri.to_string(), text.to_string());
    true
}

pub fn run_lsp_server() -> Result<()> {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let stdout = io::stdout();
    let mut writer = stdout.lock();

    let mut open_docs: HashMap<String, String> = HashMap::new();

    loop {
        let req = match read_lsp_message(&mut reader)? {
            ReadMessage::Eof => break,
            ReadMessage::Message(Some(v)) => v,
            ReadMessage::Message(None) => continue,
        };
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
                        params
                            .get("textDocument")
                            .and_then(|td| td.get("uri"))
                            .and_then(|u| u.as_str()),
                        params
                            .get("textDocument")
                            .and_then(|td| td.get("text"))
                            .and_then(|t| t.as_str()),
                    ) {
                        if insert_open_doc(&mut open_docs, uri, text) {
                            publish_diagnostics(&mut writer, uri, text)?;
                        }
                    }
                }
            }
            "textDocument/didChange" => {
                if let Some(params) = req.get("params") {
                    if let (Some(uri), Some(changes)) = (
                        params
                            .get("textDocument")
                            .and_then(|td| td.get("uri"))
                            .and_then(|u| u.as_str()),
                        params.get("contentChanges").and_then(|c| c.as_array()),
                    ) {
                        if let Some(last_change) = changes.last() {
                            if let Some(text) = last_change.get("text").and_then(|t| t.as_str()) {
                                if insert_open_doc(&mut open_docs, uri, text) {
                                    publish_diagnostics(&mut writer, uri, text)?;
                                }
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
                            params
                                .get("textDocument")
                                .and_then(|td| td.get("uri"))
                                .and_then(|u| u.as_str()),
                            params.get("position"),
                        ) {
                            let line = pos
                                .get("line")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(0) as usize;
                            let col = pos
                                .get("character")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(0) as usize;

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
                        if let Some(uri) = params
                            .get("textDocument")
                            .and_then(|td| td.get("uri"))
                            .and_then(|u| u.as_str())
                        {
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

    Ok(())
}

fn send_response<W: Write>(writer: &mut W, response: &Value) -> Result<()> {
    let body = serde_json::to_string(response)?;
    let msg = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
    writer.write_all(msg.as_bytes())?;
    writer.flush()?;
    Ok(())
}

fn char_col_to_utf16(line: &str, col_1based: usize) -> usize {
    let char_idx = col_1based.saturating_sub(1);
    line.chars().take(char_idx).map(char::len_utf16).sum()
}

fn utf16_col_to_char_idx(line: &str, utf16_col: usize) -> Option<usize> {
    let mut seen_utf16 = 0usize;
    for (char_idx, ch) in line.chars().enumerate() {
        let next = seen_utf16 + ch.len_utf16();
        if utf16_col < next {
            return Some(char_idx);
        }
        seen_utf16 = next;
    }
    None
}

fn diag_to_lsp(text: &str, diag: &super::schema::error::Diagnostic) -> Value {
    let lines: Vec<&str> = text.lines().collect();
    let span = diag
        .primary_span
        .unwrap_or_else(super::schema::ast::Span::dummy);
    let start_line = span.start.line.saturating_sub(1);
    let start_col = lines.get(start_line).map_or_else(
        || span.start.column.saturating_sub(1),
        |l| char_col_to_utf16(l, span.start.column),
    );
    let end_line = if span.end.line > 0 {
        span.end.line - 1
    } else {
        start_line
    };
    let end_col_raw = lines.get(end_line).map_or_else(
        || span.end.column.saturating_sub(1),
        |l| char_col_to_utf16(l, span.end.column),
    );
    let end_col = if end_line == start_line && end_col_raw <= start_col {
        start_col + 1
    } else {
        end_col_raw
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
            diagnostics.push(diag_to_lsp(text, &parse_err));
        }
        Ok(ast) => {
            if let Err(val_errors) = validate::validate_schema(&ast) {
                for err in val_errors {
                    diagnostics.push(diag_to_lsp(text, &err));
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

fn extract_word_at_col(line: &str, col_utf16: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    let Some(col) = utf16_col_to_char_idx(line, col_utf16) else {
        return String::new();
    };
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
    let lines: Vec<&str> = text.lines().collect();
    let col_utf16 = |line_idx: usize, col_1based: usize| -> usize {
        lines.get(line_idx).map_or_else(
            || col_1based.saturating_sub(1),
            |l| char_col_to_utf16(l, col_1based),
        )
    };
    let mut symbols = Vec::new();
    if let Ok(ast) = parser::parse_str(text) {
        for m in &ast.models {
            let mut field_symbols = Vec::new();
            for f in &m.fields {
                let f_start_line = f.span.start.line.saturating_sub(1);
                let f_start_col = col_utf16(f_start_line, f.span.start.column);
                let f_end_line = f.span.end.line.saturating_sub(1);
                let f_end_col = col_utf16(f_end_line, f.span.end.column);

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
            let m_start_col = col_utf16(m_start_line, m.span.start.column);
            let m_end_line = m.span.end.line.saturating_sub(1);
            let m_end_col = col_utf16(m_end_line, m.span.end.column);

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
        let src = r"
            model User {
                id Id @primary
                email String(255) @unique
            }
        ";
        let diags = compute_diagnostics_for_text(src);
        assert!(
            diags.is_empty(),
            "valid schema should have 0 diagnostics: {diags:?}"
        );
    }

    #[test]
    fn test_lsp_diagnostics_computation_invalid_syntax() {
        let src = r"
            model User {
                id Id @primary
                email String(invalid
            }
        ";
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
        let src = r"
            model Order {
                id Id @primary
                total Double
            }
        ";
        let symbols = compute_document_symbols(src);
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].get("name").unwrap().as_str().unwrap(), "Order");
        let children = symbols[0].get("children").unwrap().as_array().unwrap();
        assert_eq!(children.len(), 2);
    }

    #[test]
    fn test_lsp_header_limits_case_insensitivity_doc_cap_and_utf16() {
        // Case-insensitive Content-Length after another header
        let body = r#"{"jsonrpc":"2.0","method":"exit"}"#;
        let msg = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut cur = io::Cursor::new(msg.into_bytes());
        match read_lsp_message(&mut cur).unwrap() {
            ReadMessage::Message(Some(val)) => assert_eq!(val["method"], "exit"),
            _ => panic!("expected parsed LSP message"),
        }

        // Oversized header line (> 8 KiB) rejected
        let big_hdr = "X-Pad: ".to_string() + &"a".repeat(MAX_LSP_HEADER_LINE_LEN + 10) + "\r\n";
        let mut cur = io::Cursor::new(big_hdr.into_bytes());
        assert!(read_lsp_message(&mut cur).is_err());

        // Oversized Content-Length (> 16 MiB) rejected
        let oversized = format!("Content-Length: {}\r\n\r\n", MAX_LSP_CONTENT_LEN + 1);
        let mut cur = io::Cursor::new(oversized.into_bytes());
        assert!(read_lsp_message(&mut cur).is_err());

        // Open documents capped at 1000 while existing URI updates remain allowed
        let mut docs = HashMap::new();
        for i in 0..MAX_LSP_OPEN_DOCS {
            assert!(insert_open_doc(
                &mut docs,
                &format!("file:///{i}.syathir"),
                "model A {}"
            ));
        }
        assert!(!insert_open_doc(
            &mut docs,
            "file:///overflow.syathir",
            "model B {}"
        ));
        assert!(insert_open_doc(
            &mut docs,
            "file:///0.syathir",
            "model Updated {}"
        ));
        assert_eq!(docs.len(), MAX_LSP_OPEN_DOCS);

        // UTF-16 positions with non-BMP emoji (2 UTF-16 code units)
        // "// 🚀 model Order" -> '/'=0, '/'=1, ' '=2, '🚀'=3..5, ' '=5, 'm'=6
        let hover = compute_hover_info("// 🚀 model Order", 0, 6);
        assert!(
            hover.contains("Declares a new domain entity"),
            "got: {hover}"
        );
        let diag_utf16 = compute_diagnostics_for_text("model \"🚀\" $");
        assert_eq!(diag_utf16.len(), 1);
        assert_eq!(diag_utf16[0]["range"]["start"]["character"], 11);
        assert_eq!(char_col_to_utf16("🚀x", 2), 2);
        assert_eq!(utf16_col_to_char_idx("🚀x", 2), Some(1));
    }
}
