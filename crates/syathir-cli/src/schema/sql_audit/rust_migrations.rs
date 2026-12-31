use std::collections::BTreeSet;

use super::lexers::{
    extract_rust_string_literals, find_matching_paren, strip_cfg_test_blocks,
    strip_rust_comments_keep_lines,
};
use super::MigrationCatalog;

/// Extracts table/column definitions from Laravel-style Rust Blueprint migrations
/// (`Schema::create`, `Schema::table`, `Schema::drop`, `Schema::drop_if_exists`, `Schema::rename`).
/// Only `up` blocks are applied; `down(...) { ... }` blocks are stripped first.
pub(super) fn apply_rust_migration(src: &str, catalog: &mut MigrationCatalog) {
    let prod = strip_cfg_test_blocks(src);
    let clean = strip_rust_comments_keep_lines(&prod);
    let up_only = strip_down_blocks(&clean);

    let bytes = up_only.as_bytes();
    let mut i = 0usize;

    while i < up_only.len() {
        if let Some((_, after)) = scan_rust_string(&up_only, i) {
            i = after;
            continue;
        }

        if up_only[i..].starts_with("Schema::") && (i == 0 || !is_ident_byte(bytes[i - 1])) {
            let method_start = i + "Schema::".len();
            let method_end = scan_ident_end(&up_only, method_start);
            let method = &up_only[method_start..method_end];
            let open_paren = skip_ws(&up_only, method_end);

            if bytes.get(open_paren) == Some(&b'(') {
                if let Some(close_paren) = find_matching_paren(&up_only, open_paren) {
                    let args = &up_only[open_paren + 1..close_paren];
                    match method {
                        "create" | "table" => apply_schema_blueprint(args, catalog),
                        "drop" | "drop_if_exists" => {
                            if let Some(tbl) = extract_rust_string_literals(args).into_iter().next()
                            {
                                let tbl = tbl.trim().to_ascii_lowercase();
                                if !tbl.is_empty() {
                                    catalog.tables.remove(&tbl);
                                }
                            }
                        }
                        "rename" => {
                            let mut lits = extract_rust_string_literals(args).into_iter();
                            if let (Some(from), Some(to)) = (lits.next(), lits.next()) {
                                let from = from.trim().to_ascii_lowercase();
                                let to = to.trim().to_ascii_lowercase();
                                if !from.is_empty() && !to.is_empty() {
                                    let existing = catalog.tables.remove(&from).unwrap_or_default();
                                    catalog.tables.insert(to, existing);
                                }
                            }
                        }
                        _ => {}
                    }
                    i = close_paren + 1;
                    continue;
                }
            }
        }

        i += up_only[i..].chars().next().map_or(1, char::len_utf8);
    }
}

fn apply_schema_blueprint(args: &str, catalog: &mut MigrationCatalog) {
    let Some((raw_table, after_table)) = find_first_string_literal(args) else {
        return;
    };
    let table = raw_table.trim().to_ascii_lowercase();
    if table.is_empty() {
        return;
    }

    let cols = catalog.tables.entry(table).or_default();

    let rest = &args[after_table..];
    let Some(bar1) = find_char_outside_strings(rest, b'|') else {
        return;
    };
    let after_bar1 = &rest[bar1 + 1..];
    let Some(bar2_rel) = find_char_outside_strings(after_bar1, b'|') else {
        return;
    };

    let param_raw = after_bar1[..bar2_rel].trim();
    let param_no_mut = param_raw
        .strip_prefix("mut")
        .filter(|s| s.starts_with(char::is_whitespace))
        .map_or(param_raw, str::trim_start);
    let param_end = scan_ident_end(param_no_mut, 0);
    let param = &param_no_mut[..param_end];
    if param.is_empty() || param == "_" {
        return;
    }

    let body = &after_bar1[bar2_rel + 1..];
    let bytes = body.as_bytes();
    let mut i = 0usize;

    while i < body.len() {
        if let Some((_, after)) = scan_rust_string(body, i) {
            i = after;
            continue;
        }

        if body[i..].starts_with(param) {
            let prev_ok = i == 0
                || (!is_ident_byte(bytes[i - 1]) && bytes[i - 1] != b'.' && bytes[i - 1] != b':');
            let after_param = i + param.len();
            let next_ok = after_param >= bytes.len() || !is_ident_byte(bytes[after_param]);

            if prev_ok && next_ok {
                let dot_pos = skip_ws(body, after_param);
                if bytes.get(dot_pos) == Some(&b'.') {
                    let method_start = skip_ws(body, dot_pos + 1);
                    let method_end = scan_ident_end(body, method_start);
                    let method = &body[method_start..method_end];
                    let open_paren = skip_ws(body, method_end);

                    if bytes.get(open_paren) == Some(&b'(') {
                        if let Some(close_paren) = find_matching_paren(body, open_paren) {
                            let call_args = &body[open_paren + 1..close_paren];
                            apply_blueprint_method(method, call_args, cols);
                            i = close_paren + 1;
                            continue;
                        }
                    }
                }
            }
        }

        i += body[i..].chars().next().map_or(1, char::len_utf8);
    }
}

fn apply_blueprint_method(method: &str, call_args: &str, cols: &mut BTreeSet<String>) {
    match method {
        "id" => {
            cols.insert("id".to_string());
        }
        "timestamps" => {
            cols.insert("created_at".to_string());
            cols.insert("updated_at".to_string());
        }
        "soft_deletes" => {
            cols.insert("deleted_at".to_string());
        }
        "big_increments" | "uuid" | "string" | "string_len" | "text" | "integer"
        | "big_integer" | "foreign_id" | "decimal" | "float" | "boolean" | "date" | "timestamp"
        | "json" | "binary" => {
            if let Some(col) = extract_rust_string_literals(call_args).into_iter().next() {
                let col = col.trim().to_ascii_lowercase();
                if !col.is_empty() {
                    cols.insert(col);
                }
            }
        }
        "drop_column" => {
            if let Some(col) = extract_rust_string_literals(call_args).into_iter().next() {
                cols.remove(&col.trim().to_ascii_lowercase());
            }
        }
        "rename_column" => {
            let mut lits = extract_rust_string_literals(call_args).into_iter();
            if let (Some(from), Some(to)) = (lits.next(), lits.next()) {
                let from = from.trim().to_ascii_lowercase();
                let to = to.trim().to_ascii_lowercase();
                if !from.is_empty() && !to.is_empty() {
                    cols.remove(&from);
                    cols.insert(to);
                }
            }
        }
        _ => {}
    }
}

/// Strips `down(...) { ... }` and `fn down(...) ... { ... }` blocks so rollback
/// statements (`Schema::drop_if_exists`, `t.drop_column`, etc.) do not undo `up`.
fn strip_down_blocks(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;

    while i < src.len() {
        if let Some((_, after)) = scan_rust_string(src, i) {
            out.push_str(&src[i..after]);
            i = after;
            continue;
        }

        if src[i..].starts_with("down") {
            let prev_ok = i == 0
                || (!is_ident_byte(bytes[i - 1]) && bytes[i - 1] != b'.' && bytes[i - 1] != b':');
            let after_kw = i + "down".len();
            let next_ok = after_kw >= bytes.len() || !is_ident_byte(bytes[after_kw]);

            if prev_ok && next_ok && !preceded_by_control_kw(&src[..i]) {
                let open_paren = skip_ws(src, after_kw);
                if bytes.get(open_paren) == Some(&b'(') {
                    if let Some(close_paren) = find_matching_paren(src, open_paren) {
                        if let Some(open_brace) = find_block_brace_before_semi(src, close_paren + 1)
                        {
                            if let Some(close_brace) = find_matching_brace(src, open_brace) {
                                out.push(' ');
                                i = close_brace + 1;
                                continue;
                            }
                        }
                    }
                }
            }
        }

        let ch = src[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn preceded_by_control_kw(prefix: &str) -> bool {
    let trimmed = prefix.trim_end();
    let kw_start = trimmed
        .char_indices()
        .rev()
        .find(|&(_, c)| !(c.is_ascii_alphanumeric() || c == '_'))
        .map_or(0, |(idx, c)| idx + c.len_utf8());
    matches!(
        &trimmed[kw_start..],
        "if" | "while" | "match" | "for" | "return"
    )
}

fn scan_rust_char_literal(src: &str, start: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = start;
    if bytes.get(i) == Some(&b'b') && bytes.get(i + 1) == Some(&b'\'') {
        i += 1;
    }
    if bytes.get(i) != Some(&b'\'') {
        return None;
    }
    let mut j = i + 1;
    if j >= src.len() {
        return None;
    }
    if bytes[j] == b'\\' {
        j += 1;
        if j >= src.len() {
            return None;
        }
        if bytes[j] == b'u' && bytes.get(j + 1) == Some(&b'{') {
            j += 2;
            while j < src.len() && bytes[j] != b'}' {
                j += 1;
            }
            if bytes.get(j) == Some(&b'}') {
                j += 1;
            }
        } else {
            j += src[j..].chars().next().map_or(1, char::len_utf8);
            while j < src.len() && bytes[j] != b'\'' && j - i <= 6 {
                j += 1;
            }
        }
    } else {
        j += src[j..].chars().next().map_or(1, char::len_utf8);
    }
    if bytes.get(j) == Some(&b'\'') {
        Some(j + 1)
    } else {
        None
    }
}

fn find_block_brace_before_semi(src: &str, start: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = start;
    let mut angle_depth = 0usize;
    while i < src.len() {
        if let Some(after) = scan_rust_char_literal(src, i) {
            i = after;
            continue;
        }
        if let Some((_, after)) = scan_rust_string(src, i) {
            i = after;
            continue;
        }
        match bytes[i] {
            b'{' => return Some(i),
            b';' => return None,
            b',' if angle_depth == 0 => return None,
            b'<' => {
                angle_depth += 1;
                i += 1;
            }
            b'>' => {
                let prev = i.checked_sub(1).and_then(|p| bytes.get(p).copied());
                if !matches!(prev, Some(b'-' | b'=')) {
                    angle_depth = angle_depth.saturating_sub(1);
                }
                i += 1;
            }
            b'(' => {
                i = find_matching_paren(src, i)? + 1;
                continue;
            }
            _ => i += src[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    None
}

fn find_matching_brace(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = open_idx;
    let mut depth = 0usize;

    while i < s.len() {
        if let Some(after) = scan_rust_char_literal(s, i) {
            i = after;
            continue;
        }
        if let Some((_, after)) = scan_rust_string(s, i) {
            i = after;
            continue;
        }
        match bytes[i] {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn find_first_string_literal(s: &str) -> Option<(String, usize)> {
    let mut i = 0usize;
    while i < s.len() {
        if let Some((lit, after)) = scan_rust_string(s, i) {
            return Some((lit, after));
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn find_char_outside_strings(s: &str, target: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < s.len() {
        if let Some((_, after)) = scan_rust_string(s, i) {
            i = after;
            continue;
        }
        if bytes[i] == target {
            return Some(i);
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// If `s[i..]` begins a Rust standard string (`"..."`) or raw string (`r#"..."#`),
/// returns `(unquoted_content, after_end)`.
fn scan_rust_string(s: &str, i: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    if i >= bytes.len() {
        return None;
    }

    // Raw string `r"..."`, `r#"..."#`, `br#"..."#`
    if bytes[i] == b'r' {
        let prev_ok = i == 0
            || !is_ident_byte(bytes[i - 1])
            || (bytes[i - 1] == b'b' && (i == 1 || !is_ident_byte(bytes[i - 2])));
        if prev_ok {
            let mut hashes = 0usize;
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if bytes.get(j) == Some(&b'"') {
                let content_start = j + 1;
                j = content_start;
                while j < bytes.len() {
                    if bytes[j] == b'"' {
                        let after_quote = j + 1;
                        if let Some(end) = after_quote.checked_add(hashes) {
                            if end <= bytes.len()
                                && bytes[after_quote..end].iter().all(|&b| b == b'#')
                            {
                                return Some((s[content_start..j].to_string(), end));
                            }
                        }
                    }
                    j += 1;
                }
                return Some((s[content_start..].to_string(), bytes.len()));
            }
        }
    }

    // Standard string `"..."`
    if bytes[i] == b'"' {
        let mut content = String::new();
        let mut j = i + 1;
        while j < s.len() {
            let ch = s[j..].chars().next()?;
            j += ch.len_utf8();
            if ch == '\\' {
                if let Some(esc) = s[j..].chars().next() {
                    j += esc.len_utf8();
                    match esc {
                        'n' => content.push('\n'),
                        'r' => content.push('\r'),
                        't' => content.push('\t'),
                        '\\' => content.push('\\'),
                        '"' => content.push('"'),
                        other => {
                            content.push('\\');
                            content.push(other);
                        }
                    }
                }
            } else if ch == '"' {
                return Some((content, j));
            } else {
                content.push(ch);
            }
        }
        return Some((content, s.len()));
    }

    None
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn scan_ident_end(s: &str, start: usize) -> usize {
    let bytes = s.as_bytes();
    let mut i = start;
    while i < bytes.len() && is_ident_byte(bytes[i]) {
        i += 1;
    }
    i
}

fn skip_ws(s: &str, start: usize) -> usize {
    let mut i = start;
    while let Some(ch) = s[i..].chars().next() {
        if ch.is_whitespace() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    i
}
