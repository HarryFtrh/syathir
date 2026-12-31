use std::path::Path;

pub(in crate::schema::sql_audit) fn extract_sql_call_sites(src: &str) -> Vec<(usize, String)> {
    const PREFIXES: &[&str] = &[
        ".query_one(",
        ".query_all(",
        ".query_opt(",
        ".query_scalar(",
        ".execute_raw(",
        ".exec(",
        "Statement::from_sql_and_values(",
        "sqlx::query(",
        "sqlx::query_as(",
        "sqlx::query_scalar(",
    ];

    let mut sites = Vec::new();
    let mut i = 0usize;
    while i < src.len() {
        let rest = &src[i..];
        let matched = PREFIXES
            .iter()
            .find_map(|p| rest.starts_with(p).then_some(*p));
        if let Some(prefix) = matched {
            let line_no = src[..i].bytes().filter(|&b| b == b'\n').count() + 1;
            let open_abs = i + prefix.len() - 1;
            if let Some(close_abs) = find_matching_paren(src, open_abs) {
                let args = &src[open_abs + 1..close_abs];
                for lit in extract_rust_string_literals(args) {
                    if looks_like_sql(&lit) {
                        sites.push((line_no, lit));
                    }
                }
                i = close_abs + 1;
                continue;
            }
        }
        let step = src[i..].chars().next().map_or(1, char::len_utf8);
        i += step;
    }
    sites
}

pub(in crate::schema::sql_audit) fn looks_like_sql(s: &str) -> bool {
    let u = s.trim_start().to_ascii_uppercase();
    u.starts_with("SELECT ")
        || u.starts_with("INSERT ")
        || u.starts_with("UPDATE ")
        || u.starts_with("DELETE ")
        || u.starts_with("WITH ")
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_raw_string_start(bytes: &[u8], i: usize) -> bool {
    if bytes.get(i) != Some(&b'r') {
        return false;
    }
    if i == 0 {
        return true;
    }
    let prev = bytes[i - 1];
    if !is_ident_byte(prev) {
        return true;
    }
    prev == b'b' && (i == 1 || !is_ident_byte(bytes[i - 2]))
}

/// If `src[i..]` begins a Rust raw string (`r"..."`, `r#"..."#`, `br"..."`, ...),
/// returns `(content_start, content_end, after_end, terminated)`.
/// Unterminated raw strings terminate cleanly at EOF (`content_end == after_end == src.len()`).
fn scan_raw_string(src: &str, i: usize) -> Option<(usize, usize, usize, bool)> {
    let bytes = src.as_bytes();
    if !is_raw_string_start(bytes, i) {
        return None;
    }
    let mut hashes = 0usize;
    let mut j = i + 1;
    while j < bytes.len() && bytes[j] == b'#' {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    let content_start = j + 1;
    j = content_start;
    while j < bytes.len() {
        if bytes[j] == b'"' {
            let after_quote = j + 1;
            if let Some(end) = after_quote.checked_add(hashes) {
                if end <= bytes.len() && bytes[after_quote..end].iter().all(|&b| b == b'#') {
                    return Some((content_start, j, end, true));
                }
            }
        }
        j += 1;
    }
    Some((content_start, bytes.len(), bytes.len(), false))
}

pub(in crate::schema::sql_audit) fn extract_rust_string_literals(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // Check raw string `r"..."` or `r#"..."#`
        if let Some((content_start, content_end, after_end, terminated)) = scan_raw_string(s, i) {
            if terminated {
                if let Some(lit) = s.get(content_start..content_end) {
                    out.push(lit.to_string());
                }
                i = after_end;
                continue;
            }
            break;
        }
        // Standard string `"..."`
        if bytes[i] == b'"' {
            let start = i + 1;
            let mut j = start;
            let mut closed = false;
            while j < bytes.len() {
                let Some(ch) = s.get(j..).and_then(|rest| rest.chars().next()) else {
                    break;
                };
                if ch == '\\' {
                    j += ch.len_utf8();
                    if let Some(esc) = s.get(j..).and_then(|rest| rest.chars().next()) {
                        j += esc.len_utf8();
                    }
                    continue;
                }
                if ch == '"' {
                    if let Some(lit) = s.get(start..j) {
                        out.push(lit.to_string());
                    }
                    i = j + ch.len_utf8();
                    closed = true;
                    break;
                }
                j += ch.len_utf8();
            }
            if !closed {
                break;
            }
            continue;
        }
        i += s
            .get(i..)
            .and_then(|rest| rest.chars().next())
            .map_or(1, char::len_utf8);
    }
    out
}

pub(in crate::schema::sql_audit) fn strip_rust_comments_keep_lines(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < bytes.len() {
        // Preserve strings intact
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                let Some(ch) = src.get(i..).and_then(|rest| rest.chars().next()) else {
                    i = bytes.len();
                    break;
                };
                if ch == '\\' {
                    i += ch.len_utf8();
                    if let Some(esc) = src.get(i..).and_then(|rest| rest.chars().next()) {
                        i += esc.len_utf8();
                    }
                    continue;
                }
                i += ch.len_utf8();
                if ch == '"' {
                    break;
                }
            }
            if let Some(seg) = src.get(start..i.min(bytes.len())) {
                out.push_str(seg);
            }
            continue;
        }
        if let Some((_, _, after_end, _)) = scan_raw_string(src, i) {
            if let Some(seg) = src.get(i..after_end) {
                out.push_str(seg);
            }
            i = after_end;
            continue;
        }
        // Line comment `// ...`
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += src
                    .get(i..)
                    .and_then(|rest| rest.chars().next())
                    .map_or(1, char::len_utf8);
            }
            continue;
        }
        // Block comment `/* ... */` preserving newlines
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                let Some(ch) = src.get(i..).and_then(|rest| rest.chars().next()) else {
                    i = bytes.len();
                    break;
                };
                if ch == '\n' {
                    out.push('\n');
                }
                i += ch.len_utf8();
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let Some(ch) = src.get(i..).and_then(|s| s.chars().next()) else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub(in crate::schema::sql_audit) fn strip_cfg_test_blocks(src: &str) -> String {
    let bytes = src.as_bytes();
    let needle = b"#[cfg(test)]";
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    let mut in_str = false;
    let mut in_line_comment = false;
    let mut block_comment_depth = 0usize;

    while i < bytes.len() {
        if in_line_comment {
            let Some(ch) = src.get(i..).and_then(|s| s.chars().next()) else {
                break;
            };
            out.push(ch);
            if ch == '\n' {
                in_line_comment = false;
            }
            i += ch.len_utf8();
            continue;
        }
        if block_comment_depth > 0 {
            if bytes[i..].starts_with(b"/*") {
                block_comment_depth += 1;
                out.push_str("/*");
                i += 2;
                continue;
            }
            if bytes[i..].starts_with(b"*/") {
                block_comment_depth -= 1;
                out.push_str("*/");
                i += 2;
                continue;
            }
            let Some(ch) = src.get(i..).and_then(|s| s.chars().next()) else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if in_str {
            let Some(ch) = src.get(i..).and_then(|s| s.chars().next()) else {
                break;
            };
            out.push(ch);
            if ch == '\\' && i + 1 < bytes.len() {
                let Some(next_ch) = src.get(i + 1..).and_then(|s| s.chars().next()) else {
                    break;
                };
                out.push(next_ch);
                i += 1 + next_ch.len_utf8();
                continue;
            }
            if ch == '"' {
                in_str = false;
            }
            i += ch.len_utf8();
            continue;
        }
        if bytes[i..].starts_with(b"//") {
            in_line_comment = true;
            out.push_str("//");
            i += 2;
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            block_comment_depth = 1;
            out.push_str("/*");
            i += 2;
            continue;
        }
        if let Some((_, _, after_end, _)) = scan_raw_string(src, i) {
            if let Some(seg) = src.get(i..after_end) {
                out.push_str(seg);
            }
            i = after_end;
            continue;
        }
        if bytes[i] == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(needle) {
            let mut j = i + needle.len();
            let mut depth = 0usize;
            let mut seen_brace = false;
            let mut s_str = false;
            let mut s_lcmt = false;
            let mut s_bcmt = 0usize;
            while j < bytes.len() {
                if s_lcmt {
                    let Some(ch) = src.get(j..).and_then(|s| s.chars().next()) else {
                        break;
                    };
                    if ch == '\n' {
                        out.push('\n');
                        s_lcmt = false;
                    }
                    j += ch.len_utf8();
                    continue;
                }
                if s_bcmt > 0 {
                    if bytes[j..].starts_with(b"/*") {
                        s_bcmt += 1;
                        j += 2;
                        continue;
                    }
                    if bytes[j..].starts_with(b"*/") {
                        s_bcmt -= 1;
                        j += 2;
                        continue;
                    }
                    let Some(ch) = src.get(j..).and_then(|s| s.chars().next()) else {
                        break;
                    };
                    if ch == '\n' {
                        out.push('\n');
                    }
                    j += ch.len_utf8();
                    continue;
                }
                if s_str {
                    let Some(ch) = src.get(j..).and_then(|s| s.chars().next()) else {
                        break;
                    };
                    if ch == '\\' && j + 1 < bytes.len() {
                        let Some(nch) = src.get(j + 1..).and_then(|s| s.chars().next()) else {
                            break;
                        };
                        if nch == '\n' {
                            out.push('\n');
                        }
                        j += 1 + nch.len_utf8();
                        continue;
                    }
                    if ch == '"' {
                        s_str = false;
                    } else if ch == '\n' {
                        out.push('\n');
                    }
                    j += ch.len_utf8();
                    continue;
                }
                if bytes[j..].starts_with(b"//") {
                    s_lcmt = true;
                    j += 2;
                    continue;
                }
                if bytes[j..].starts_with(b"/*") {
                    s_bcmt = 1;
                    j += 2;
                    continue;
                }
                if let Some((_, _, after_end, _)) = scan_raw_string(src, j) {
                    if let Some(seg) = src.get(j..after_end) {
                        for _ in seg.bytes().filter(|&b| b == b'\n') {
                            out.push('\n');
                        }
                    }
                    j = after_end;
                    continue;
                }
                if bytes[j] == b'"' {
                    s_str = true;
                    j += 1;
                    continue;
                }
                if bytes[j] == b'{' {
                    seen_brace = true;
                    depth += 1;
                } else if bytes[j] == b'}' && seen_brace {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        j += 1;
                        break;
                    }
                } else if bytes[j] == b';' && !seen_brace {
                    j += 1;
                    break;
                } else if bytes[j] == b'\n' {
                    out.push('\n');
                }
                j += src
                    .get(j..)
                    .and_then(|s| s.chars().next())
                    .map_or(1, char::len_utf8);
            }
            i = j;
            continue;
        }
        let Some(ch) = src.get(i..).and_then(|s| s.chars().next()) else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub(in crate::schema::sql_audit) fn has_allow_annotation(
    raw_src: &str,
    line_no: usize,
    marker: &str,
) -> bool {
    let lines: Vec<&str> = raw_src.lines().collect();
    has_allow_annotation_lines(&lines, line_no, marker)
}

pub(in crate::schema::sql_audit) fn has_allow_annotation_lines(
    lines: &[&str],
    line_no: usize,
    marker: &str,
) -> bool {
    has_allow_annotation_range(lines, line_no, line_no, marker)
}

pub(in crate::schema::sql_audit) fn has_allow_annotation_range(
    lines: &[&str],
    start_line_no: usize,
    end_line_no: usize,
    marker: &str,
) -> bool {
    let start_idx = start_line_no.saturating_sub(2);
    let end_idx = end_line_no.min(lines.len());
    let needle = format!("syathir:{marker}");
    lines
        .get(start_idx..end_idx)
        .is_some_and(|slice| slice.iter().any(|l| l.contains(&needle)))
}

pub(in crate::schema::sql_audit) fn is_controller_or_handler_path(rel: &str) -> bool {
    rel.ends_with("/controllers.rs")
        || rel.contains("/controllers/")
        || rel.ends_with("/handlers.rs")
        || rel.contains("/handlers/")
        || rel.ends_with("controllers.rs")
}

pub(in crate::schema::sql_audit) fn should_audit_handlers(rel: &str) -> bool {
    is_controller_or_handler_path(rel)
        || rel.starts_with("src/modules/")
        || rel.starts_with("src/http/")
        || rel.starts_with("src/routes/")
}

pub(in crate::schema::sql_audit) fn module_name_for_path(
    app_root: &Path,
    path: &Path,
) -> Option<String> {
    let rel = path.strip_prefix(app_root.join("src/modules")).ok()?;
    rel.components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .map(str::to_string)
}

pub(in crate::schema::sql_audit) fn split_top_level_angles_parens_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut paren = 0usize;
    let mut angle = 0usize;
    let mut bracket = 0usize;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            '<' => angle += 1,
            '>' => {
                // Skip `->` or `=>`? Params rarely have `=>`; handle safely
                if !s[..i].ends_with('-') && !s[..i].ends_with('=') {
                    angle = angle.saturating_sub(1);
                }
            }
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            ',' if paren == 0 && angle == 0 && bracket == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

pub(in crate::schema::sql_audit) fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = open_idx;
    let mut depth = 0usize;
    let mut in_quote = false;
    let mut prev_escape = false;
    let mut raw_hashes: Option<usize> = None;

    while i < bytes.len() {
        let b = bytes[i];

        if let Some(hashes) = raw_hashes {
            if b == b'"' {
                let mut h = 0usize;
                while h < hashes && i + 1 + h < bytes.len() && bytes[i + 1 + h] == b'#' {
                    h += 1;
                }
                if h == hashes {
                    raw_hashes = None;
                    i += 1 + hashes;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        if in_quote {
            if prev_escape {
                prev_escape = false;
            } else if b == b'\\' {
                prev_escape = true;
            } else if b == b'"' {
                in_quote = false;
            }
            i += 1;
            continue;
        }

        if b == b'r' {
            let prev_is_ident =
                i > open_idx && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if !prev_is_ident {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] == b'#' {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    raw_hashes = Some(j - (i + 1));
                    i = j + 1;
                    continue;
                }
            }
        }

        match b {
            b'"' => in_quote = true,
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}
