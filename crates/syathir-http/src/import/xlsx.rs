use std::collections::{BTreeMap, HashMap};
use std::io::Read;

use flate2::read::DeflateDecoder;
use syathir_core::{Result, SyathirError};

/// Security and parsing limits for OOXML `.xlsx` imports (includes zip-bomb protection).
#[derive(Debug, Clone)]
pub struct XlsxImportOptions {
    pub max_compressed_bytes: usize,
    pub max_uncompressed_bytes: usize,
    pub max_entries: usize,
    pub max_rows: usize,
    pub max_columns: usize,
}

impl Default for XlsxImportOptions {
    fn default() -> Self {
        Self {
            max_compressed_bytes: 20 * 1024 * 1024,
            max_uncompressed_bytes: 50 * 1024 * 1024,
            max_entries: 128,
            max_rows: 100_000,
            max_columns: 256,
        }
    }
}

impl XlsxImportOptions {
    pub fn max_uncompressed_bytes(mut self, max_bytes: usize) -> Self {
        self.max_uncompressed_bytes = max_bytes.max(1024);
        self
    }

    pub fn max_rows(mut self, max_rows: usize) -> Self {
        self.max_rows = max_rows.max(1);
        self
    }
}

/// `XlsxSheet` type for xlsx.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XlsxSheet {
    pub name: String,
    pub rows: Vec<Vec<String>>,
}

impl XlsxSheet {
    /// Treat the first row as column headers and return all subsequent rows as maps.
    pub fn records(&self) -> Vec<BTreeMap<String, String>> {
        let Some((headers, data_rows)) = self.rows.split_first() else {
            return Vec::new();
        };
        data_rows
            .iter()
            .map(|row| {
                let mut map = BTreeMap::new();
                for (idx, h) in headers.iter().enumerate() {
                    let val = row.get(idx).cloned().unwrap_or_default();
                    map.insert(h.clone(), val);
                }
                map
            })
            .collect()
    }
}

/// `XlsxWorkbook` type for xlsx.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XlsxWorkbook {
    pub sheets: Vec<XlsxSheet>,
}

impl XlsxWorkbook {
    pub fn first_sheet(&self) -> Option<&XlsxSheet> {
        self.sheets.first()
    }

    pub fn sheet(&self, name: &str) -> Option<&XlsxSheet> {
        self.sheets.iter().find(|s| s.name == name)
    }
}

/// Async variant of [`parse_xlsx`] that offloads ZIP inflation and XML parsing to `spawn_blocking`.
pub async fn parse_xlsx_async(bytes: Vec<u8>, opts: XlsxImportOptions) -> Result<XlsxWorkbook> {
    tokio::task::spawn_blocking(move || parse_xlsx(&bytes, &opts))
        .await
        .map_err(|e| SyathirError::Internal(format!("XLSX parse task failed: {e}")))?
}

/// Parse an `.xlsx` (OOXML) workbook from bytes with strict zip-bomb and XML bounds.
///
/// Supports both Stored (method 0) and Deflate (method 8) ZIP entries, shared string tables
/// (`xl/sharedStrings.xml`), inline strings (`inlineStr`), booleans, numbers, and sparse cells.
pub fn parse_xlsx(bytes: &[u8], opts: &XlsxImportOptions) -> Result<XlsxWorkbook> {
    if bytes.len() > opts.max_compressed_bytes {
        return Err(SyathirError::Validation(format!(
            "XLSX file exceeds maximum allowed size of {} bytes",
            opts.max_compressed_bytes
        )));
    }
    if bytes.len() < 22 || !bytes.starts_with(b"PK\x03\x04") {
        return Err(SyathirError::Validation(
            "Invalid XLSX file (missing ZIP signature)".into(),
        ));
    }

    let entries = extract_zip_entries_bounded(bytes, opts)?;

    let shared_strings = entries
        .get("xl/sharedStrings.xml")
        .map(|raw| parse_shared_strings(&String::from_utf8_lossy(raw)))
        .unwrap_or_default();

    let rel_targets = entries
        .get("xl/_rels/workbook.xml.rels")
        .map(|raw| parse_relationships(&String::from_utf8_lossy(raw)))
        .unwrap_or_default();

    let sheet_specs = entries
        .get("xl/workbook.xml")
        .map(|raw| parse_workbook_sheets(&String::from_utf8_lossy(raw), &rel_targets))
        .unwrap_or_default();

    let mut sheets = Vec::new();
    let mut total_cell_bytes = 0usize;
    let mut total_rows = 0usize;
    let max_total_cell_bytes = opts.max_uncompressed_bytes;
    if sheet_specs.is_empty() {
        // Fallback: load xl/worksheets/sheet1.xml if workbook.xml was minimal.
        if let Some(raw) = entries.get("xl/worksheets/sheet1.xml") {
            let rows = parse_worksheet_xml(
                &String::from_utf8_lossy(raw),
                &shared_strings,
                opts.max_rows,
                opts.max_columns,
                max_total_cell_bytes,
                &mut total_cell_bytes,
                &mut total_rows,
            )?;
            sheets.push(XlsxSheet {
                name: "Sheet1".to_string(),
                rows,
            });
        }
    } else {
        if sheet_specs.len() > opts.max_entries {
            return Err(SyathirError::Validation(format!(
                "XLSX workbook exceeds maximum allowed sheet count ({})",
                opts.max_entries
            )));
        }
        let mut seen_paths = std::collections::HashSet::with_capacity(sheet_specs.len());
        for (name, path) in sheet_specs {
            if !seen_paths.insert(path.clone()) {
                return Err(SyathirError::Validation(format!(
                    "XLSX workbook contains duplicate worksheet reference '{path}'"
                )));
            }
            let Some(raw) = entries.get(&path) else {
                continue;
            };
            let rows = parse_worksheet_xml(
                &String::from_utf8_lossy(raw),
                &shared_strings,
                opts.max_rows,
                opts.max_columns,
                max_total_cell_bytes,
                &mut total_cell_bytes,
                &mut total_rows,
            )?;
            sheets.push(XlsxSheet { name, rows });
        }
    }

    if sheets.is_empty() {
        return Err(SyathirError::Validation(
            "XLSX workbook contains no readable worksheets".into(),
        ));
    }

    Ok(XlsxWorkbook { sheets })
}

fn extract_zip_entries_bounded(
    bytes: &[u8],
    opts: &XlsxImportOptions,
) -> Result<HashMap<String, Vec<u8>>> {
    // Locate End of Central Directory (EOCD) signature 0x06054b50 from the tail,
    // verifying exact comment length to match `validate_zip_ooxml_structure` and prevent
    // comment-smuggled fake EOCD parser differentials.
    let min_eocd_pos = bytes.len().saturating_sub(65_557);
    let eocd_pos = (min_eocd_pos..=bytes.len() - 22)
        .rev()
        .find(|&i| {
            if &bytes[i..i + 4] != b"PK\x05\x06" {
                return false;
            }
            let comment_len = u16::from_le_bytes([bytes[i + 20], bytes[i + 21]]) as usize;
            i.checked_add(22).and_then(|v| v.checked_add(comment_len)) == Some(bytes.len())
        })
        .ok_or_else(|| {
            SyathirError::Validation("Invalid XLSX archive (missing ZIP EOCD record)".into())
        })?;

    let disk_no = u16::from_le_bytes([bytes[eocd_pos + 4], bytes[eocd_pos + 5]]);
    let cd_disk = u16::from_le_bytes([bytes[eocd_pos + 6], bytes[eocd_pos + 7]]);
    if disk_no != 0 || cd_disk != 0 {
        return Err(SyathirError::Validation(
            "Multi-disk XLSX ZIP archives are not supported".into(),
        ));
    }

    let entry_count = u16::from_le_bytes([bytes[eocd_pos + 10], bytes[eocd_pos + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        bytes[eocd_pos + 12],
        bytes[eocd_pos + 13],
        bytes[eocd_pos + 14],
        bytes[eocd_pos + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        bytes[eocd_pos + 16],
        bytes[eocd_pos + 17],
        bytes[eocd_pos + 18],
        bytes[eocd_pos + 19],
    ]) as usize;

    if entry_count > opts.max_entries {
        return Err(SyathirError::Validation(format!(
            "XLSX archive exceeds maximum entry count ({})",
            opts.max_entries
        )));
    }
    let cd_end = cd_offset.checked_add(cd_size).ok_or_else(|| {
        SyathirError::Validation("Corrupted XLSX central directory offset".into())
    })?;
    if cd_end > eocd_pos {
        return Err(SyathirError::Validation(
            "Corrupted XLSX central directory bounds".into(),
        ));
    }

    let mut out = HashMap::new();
    let mut total_uncompressed: usize = 0;
    let mut pos = cd_offset;

    for _ in 0..entry_count {
        if pos + 46 > cd_end || &bytes[pos..pos + 4] != b"PK\x01\x02" {
            return Err(SyathirError::Validation(
                "Corrupted XLSX central directory header".into(),
            ));
        }
        let method = u16::from_le_bytes([bytes[pos + 10], bytes[pos + 11]]);
        let comp_size = u32::from_le_bytes([
            bytes[pos + 20],
            bytes[pos + 21],
            bytes[pos + 22],
            bytes[pos + 23],
        ]) as usize;
        let name_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 30], bytes[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[pos + 32], bytes[pos + 33]]) as usize;
        let local_offset = u32::from_le_bytes([
            bytes[pos + 42],
            bytes[pos + 43],
            bytes[pos + 44],
            bytes[pos + 45],
        ]) as usize;

        let name_end = pos
            .checked_add(46)
            .and_then(|v| v.checked_add(name_len))
            .ok_or_else(|| SyathirError::Validation("Corrupted XLSX entry name offset".into()))?;
        if name_end > cd_end {
            return Err(SyathirError::Validation("Truncated XLSX entry name".into()));
        }
        let name = std::str::from_utf8(&bytes[pos + 46..name_end])
            .map_err(|_| SyathirError::Validation("Non-UTF8 entry name in XLSX archive".into()))?
            .to_string();

        pos = name_end
            .checked_add(extra_len)
            .and_then(|v| v.checked_add(comment_len))
            .ok_or_else(|| SyathirError::Validation("Corrupted XLSX entry header length".into()))?;

        if name.starts_with('/') || name.contains("..") || name.contains('\\') {
            return Err(SyathirError::Validation(
                "Unsafe path traversal entry in XLSX archive".into(),
            ));
        }
        if name.ends_with('/') {
            continue;
        }
        // Only decompress XML/rels parts we actually need for spreadsheet reading.
        if !(name.starts_with("xl/") && (name.ends_with(".xml") || name.ends_with(".rels"))) {
            continue;
        }

        if local_offset
            .checked_add(30)
            .is_none_or(|end| end > bytes.len())
            || &bytes[local_offset..local_offset + 4] != b"PK\x03\x04"
        {
            return Err(SyathirError::Validation(
                "Corrupted XLSX local file header".into(),
            ));
        }
        let local_name_len =
            u16::from_le_bytes([bytes[local_offset + 26], bytes[local_offset + 27]]) as usize;
        let local_extra_len =
            u16::from_le_bytes([bytes[local_offset + 28], bytes[local_offset + 29]]) as usize;
        let data_start = local_offset
            .checked_add(30)
            .and_then(|v| v.checked_add(local_name_len))
            .and_then(|v| v.checked_add(local_extra_len))
            .ok_or_else(|| SyathirError::Validation("Corrupted XLSX local header offset".into()))?;
        let data_end = data_start.checked_add(comp_size).ok_or_else(|| {
            SyathirError::Validation("Corrupted XLSX entry compressed size".into())
        })?;
        if data_end > bytes.len() {
            return Err(SyathirError::Validation(
                "Truncated XLSX entry payload".into(),
            ));
        }
        let compressed_slice = &bytes[data_start..data_end];
        let remaining_budget = opts
            .max_uncompressed_bytes
            .saturating_sub(total_uncompressed);

        let decompressed = match method {
            0 => {
                if compressed_slice.len() > remaining_budget {
                    return Err(SyathirError::Validation(format!(
                        "XLSX decompressed content exceeds limit of {} bytes (possible zip bomb)",
                        opts.max_uncompressed_bytes
                    )));
                }
                compressed_slice.to_vec()
            }
            8 => {
                let mut decoder = DeflateDecoder::new(compressed_slice)
                    .take((remaining_budget as u64).saturating_add(1));
                let mut buf = Vec::new();
                decoder.read_to_end(&mut buf).map_err(|e| {
                    SyathirError::Validation(format!("Failed to inflate XLSX entry `{name}`: {e}"))
                })?;
                if buf.len() > remaining_budget {
                    return Err(SyathirError::Validation(format!(
                        "XLSX decompressed content exceeds limit of {} bytes (possible zip bomb)",
                        opts.max_uncompressed_bytes
                    )));
                }
                buf
            }
            other => {
                return Err(SyathirError::Validation(format!(
                    "Unsupported ZIP compression method ({other}) in XLSX archive"
                )));
            }
        };

        total_uncompressed = total_uncompressed.saturating_add(decompressed.len());
        out.insert(name, decompressed);
    }

    Ok(out)
}

fn normalize_xl_path(target: &str) -> String {
    let mut normalized = target.trim();
    loop {
        if let Some(s) = normalized.strip_prefix('/') {
            normalized = s;
        } else if let Some(s) = normalized.strip_prefix("./") {
            normalized = s;
        } else {
            break;
        }
    }
    if normalized.starts_with("xl/") {
        normalized.to_string()
    } else {
        format!("xl/{normalized}")
    }
}

fn parse_relationships(xml: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut rest = xml;
    while let Some(idx) = rest.find("<Relationship") {
        let after = &rest[idx..];
        let Some(end) = after.find('>') else { break };
        let tag = &after[..=end];
        if let (Some(id), Some(target)) = (extract_attr(tag, "Id"), extract_attr(tag, "Target")) {
            map.insert(id, normalize_xl_path(&target));
        }
        rest = &after[end + 1..];
    }
    map
}

fn find_next_sheet_tag(xml: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(rel) = xml[offset..].find("sheet") {
        let pos = offset + rel;
        let after_sheet = xml.as_bytes().get(pos + 5).copied();
        if after_sheet.is_some_and(|b| b.is_ascii_whitespace()) {
            let before = &xml[..pos];
            if before.ends_with('<') {
                return Some(pos - 1);
            }
            if let Some(colon_pos) = before.strip_suffix(':').and_then(|b| b.rfind('<')) {
                let prefix = &xml[colon_pos + 1..pos - 1];
                if !prefix.is_empty()
                    && prefix
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                {
                    return Some(colon_pos);
                }
            }
        }
        offset = pos + 5;
    }
    None
}

fn parse_workbook_sheets(xml: &str, rels: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut sheets = Vec::new();
    let mut rest = xml;
    while let Some(idx) = find_next_sheet_tag(rest) {
        let after = &rest[idx..];
        let Some(end) = after.find('>') else { break };
        let tag = &after[..=end];
        if let Some(name) = extract_attr(tag, "name") {
            let target = extract_attr(tag, "r:id")
                .and_then(|rid| rels.get(&rid).cloned())
                .map_or_else(
                    || format!("xl/worksheets/sheet{}.xml", sheets.len() + 1),
                    |t| normalize_xl_path(&t),
                );
            sheets.push((xml_unescape(&name), target));
        }
        rest = &after[end + 1..];
    }
    sheets
}

fn parse_shared_strings(xml: &str) -> Vec<String> {
    let mut strings = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<si") {
        let after = &rest[start..];
        let next_byte = after.as_bytes().get(3).copied();
        if !matches!(next_byte, Some(b'>' | b'/'))
            && !next_byte.is_some_and(|b| b.is_ascii_whitespace())
        {
            rest = &after[3..];
            continue;
        }
        let Some(open_end) = after.find('>') else {
            break;
        };
        let open_tag = &after[..=open_end];
        let body_start = &after[open_end + 1..];
        if open_tag.ends_with("/>") {
            strings.push(String::new());
            rest = body_start;
            continue;
        }
        let Some(close) = body_start.find("</si>") else {
            break;
        };
        let si_inner = &body_start[..close];
        strings.push(collect_t_tags(si_inner));
        rest = &body_start[close + 5..];
    }
    strings
}

fn parse_worksheet_xml(
    xml: &str,
    shared_strings: &[String],
    max_rows: usize,
    max_columns: usize,
    max_total_cell_bytes: usize,
    total_cell_bytes: &mut usize,
    total_rows: &mut usize,
) -> Result<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    let mut rest = xml;
    while let Some(row_start) = rest.find("<row") {
        let after_row = &rest[row_start..];
        let valid_delim = after_row
            .as_bytes()
            .get(4)
            .copied()
            .is_some_and(|b| b == b'>' || b == b'/' || b.is_ascii_whitespace());
        if !valid_delim {
            rest = &after_row[4..];
            continue;
        }
        let Some(open_end) = after_row.find('>') else {
            break;
        };
        let open_tag = &after_row[..=open_end];
        if open_tag.ends_with("/>") {
            rest = &after_row[open_end + 1..];
            continue;
        }
        let body = &after_row[open_end + 1..];
        let Some(row_close) = body.find("</row>") else {
            break;
        };
        let row_inner = &body[..row_close];
        rest = &body[row_close + 6..];

        if *total_rows >= max_rows {
            return Err(SyathirError::Validation(format!(
                "XLSX workbook exceeds maximum allowed row count ({max_rows})"
            )));
        }
        *total_rows = total_rows.saturating_add(1);

        let mut row_cells: Vec<String> = Vec::new();
        let mut cell_rest = row_inner;
        while let Some(c_start) = cell_rest.find("<c") {
            let after_c = &cell_rest[c_start..];
            // Ensure `<c ` or `<c>` (not `<col`).
            let next_ch = after_c.as_bytes().get(2).copied().unwrap_or(b' ');
            if next_ch != b' ' && next_ch != b'>' && next_ch != b'/' {
                cell_rest = &after_c[2..];
                continue;
            }
            let Some(c_open_end) = after_c.find('>') else {
                break;
            };
            let c_open_tag = &after_c[..=c_open_end];
            let col_idx = extract_attr(c_open_tag, "r")
                .and_then(|r| cell_ref_to_col_index(&r))
                .unwrap_or(row_cells.len());

            if col_idx >= max_columns {
                return Err(SyathirError::Validation(format!(
                    "XLSX worksheet exceeds maximum allowed column count ({max_columns})"
                )));
            }

            let cell_val = if c_open_tag.ends_with("/>") {
                cell_rest = &after_c[c_open_end + 1..];
                String::new()
            } else {
                let c_body = &after_c[c_open_end + 1..];
                let Some(c_close) = c_body.find("</c>") else {
                    break;
                };
                let inner = &c_body[..c_close];
                cell_rest = &c_body[c_close + 4..];

                let cell_type = extract_attr(c_open_tag, "t").unwrap_or_default();
                match cell_type.as_str() {
                    "s" => {
                        let raw_idx = extract_tag_text(inner, "v").unwrap_or_default();
                        raw_idx
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|idx| shared_strings.get(idx).cloned())
                            .unwrap_or_default()
                    }
                    "inlineStr" => collect_t_tags(inner),
                    "b" => match extract_tag_text(inner, "v").as_deref().map(str::trim) {
                        Some("1") => "true".to_string(),
                        Some("0") => "false".to_string(),
                        other => other.unwrap_or_default().to_string(),
                    },
                    _ => extract_tag_text(inner, "v")
                        .map(|s| xml_unescape(&s))
                        .unwrap_or_default(),
                }
            };

            let added_slots = (col_idx + 1).saturating_sub(row_cells.len());
            let slot_overhead = added_slots.saturating_mul(std::mem::size_of::<String>());
            *total_cell_bytes = total_cell_bytes
                .saturating_add(cell_val.len())
                .saturating_add(slot_overhead);
            if *total_cell_bytes > max_total_cell_bytes {
                return Err(SyathirError::Validation(format!(
                    "XLSX workbook decoded cell memory exceeds maximum allowed size ({max_total_cell_bytes} bytes)"
                )));
            }

            if row_cells.len() <= col_idx {
                row_cells.resize(col_idx + 1, String::new());
            }
            row_cells[col_idx] = cell_val;
        }

        if !row_cells.is_empty() {
            rows.push(row_cells);
        }
    }
    Ok(rows)
}

fn cell_ref_to_col_index(cell_ref: &str) -> Option<usize> {
    let mut col: usize = 0;
    let mut saw_letter = false;
    for b in cell_ref.bytes() {
        if b.is_ascii_alphabetic() {
            saw_letter = true;
            let v = (b.to_ascii_uppercase() - b'A') as usize + 1;
            col = col.checked_mul(26)?.checked_add(v)?;
        } else {
            break;
        }
    }
    if saw_letter && col > 0 {
        Some(col - 1)
    } else {
        None
    }
}

fn extract_attr(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!("{name}={quote}");
        let mut search_from = 0;
        while let Some(rel_pos) = tag[search_from..].find(&pat) {
            let pos = search_from + rel_pos;
            let preceded_by_ws = pos > 0 && tag.as_bytes()[pos - 1].is_ascii_whitespace();
            if preceded_by_ws {
                let after = &tag[pos + pat.len()..];
                let end = after.find(quote)?;
                return Some(after[..end].to_string());
            }
            search_from = pos + 1;
        }
    }
    None
}

fn extract_tag_text(xml: &str, tag_name: &str) -> Option<String> {
    let open = format!("<{tag_name}");
    let close = format!("</{tag_name}>");
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let next = after.as_bytes().first().copied();
        let valid_delim =
            matches!(next, Some(b'>' | b'/')) || next.is_some_and(|b| b.is_ascii_whitespace());
        if !valid_delim {
            rest = after;
            continue;
        }
        let gt = after.find('>')?;
        if after[..=gt].ends_with("/>") {
            return Some(String::new());
        }
        let inner = &after[gt + 1..];
        let end = inner.find(&close)?;
        return Some(inner[..end].to_string());
    }
    None
}

fn collect_t_tags(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(pos) = rest.find("<t") {
        let after = &rest[pos + 2..];
        let next = after.as_bytes().first().copied().unwrap_or(b' ');
        if next != b'>' && next != b' ' && next != b'/' {
            rest = after;
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        if after[..=gt].ends_with("/>") {
            rest = &after[gt + 1..];
            continue;
        }
        let body = &after[gt + 1..];
        let Some(end) = body.find("</t>") else { break };
        out.push_str(&xml_unescape(&body[..end]));
        rest = &body[end + 4..];
    }
    out
}

fn xml_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let entity = &after[..semi];
            match entity {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                num if num.starts_with("#x") || num.starts_with("#X") => {
                    if let Ok(cp) = u32::from_str_radix(&num[2..], 16) {
                        if let Some(ch) = char::from_u32(cp) {
                            out.push(ch);
                        }
                    }
                }
                num if num.starts_with('#') => {
                    if let Ok(cp) = num[1..].parse::<u32>() {
                        if let Some(ch) = char::from_u32(cp) {
                            out.push(ch);
                        }
                    }
                }
                _ => {
                    out.push('&');
                    out.push_str(entity);
                    out.push(';');
                }
            }
            rest = &after[semi + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::document::{XlsxBuilder, XlsxCell};
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use std::io::Write;

    #[test]
    fn xlsx_import_round_trips_syathir_xlsx_builder() {
        let mut xb = XlsxBuilder::new("Product").headers(["SKU", "Name & Variant", "Price"]);
        xb.typed_row([
            XlsxCell::from("ITEM-001"),
            XlsxCell::from("Widget Pro <Box>"),
            XlsxCell::from(12500i64),
        ]);
        xb.typed_row([
            XlsxCell::from("ITEM-002"),
            XlsxCell::from("Gadget Lite"),
            XlsxCell::from(24000.5f64),
        ]);
        let bytes = xb.finish();

        let wb = parse_xlsx(&bytes, &XlsxImportOptions::default()).unwrap();
        let sheet = wb.sheet("Product").expect("sheet Product");
        assert_eq!(sheet.rows.len(), 3);
        assert_eq!(sheet.rows[0], vec!["SKU", "Name & Variant", "Price"]);
        assert_eq!(sheet.rows[1][0], "ITEM-001");
        assert_eq!(sheet.rows[1][1], "Widget Pro <Box>");
        assert_eq!(sheet.rows[1][2], "12500");

        let recs = sheet.records();
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[1].get("SKU").map(String::as_str), Some("ITEM-002"));
        assert_eq!(recs[1].get("Price").map(String::as_str), Some("24000.5"));
    }

    fn build_deflate_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, data) in entries {
            let offset = out.len() as u32;
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(data).unwrap();
            let comp = enc.finish().unwrap();
            let uncomp_len = data.len() as u32;
            let comp_len = comp.len() as u32;
            let name_bytes = name.as_bytes();
            let name_len = name_bytes.len() as u16;

            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&8u16.to_le_bytes()); // Deflate
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&comp_len.to_le_bytes());
            out.extend_from_slice(&uncomp_len.to_le_bytes());
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&comp);

            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&8u16.to_le_bytes()); // Deflate
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&comp_len.to_le_bytes());
            cd.extend_from_slice(&uncomp_len.to_le_bytes());
            cd.extend_from_slice(&name_len.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&offset.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn xlsx_import_reads_deflated_shared_strings_sparse_cells_and_blocks_zip_bomb() {
        let workbook =
            br#"<workbook><sheets><sheet name="Stock" r:id="rId1"/></sheets></workbook>"#;
        let rels = br#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#;
        let sst = br"<sst><si><t>SKU</t></si><si><t>Notes</t></si><si><r><t>Active </t></r><r><t>Items</t></r></si></sst>";
        let sheet = br#"<worksheet><sheetData>
            <row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row>
            <row r="2"><c r="A2" t="s"><v>2</v></c><c r="C2" t="b"><v>1</v></c></row>
        </sheetData></worksheet>"#;

        let zip_bytes = build_deflate_zip(&[
            ("xl/workbook.xml", workbook),
            ("xl/_rels/workbook.xml.rels", rels),
            ("xl/sharedStrings.xml", sst),
            ("xl/worksheets/sheet1.xml", sheet),
        ]);

        let wb = parse_xlsx(&zip_bytes, &XlsxImportOptions::default()).unwrap();
        let s = wb.sheet("Stock").unwrap();
        // Sparse B1/B2 gap must be preserved as empty string.
        assert_eq!(s.rows[0], vec!["SKU", "", "Notes"]);
        assert_eq!(s.rows[1], vec!["Active Items", "", "true"]);

        // Zip-bomb guard: a tiny compressed file expanding beyond max_uncompressed_bytes must fail.
        let huge = vec![b'A'; 100_000];
        let bomb = build_deflate_zip(&[("xl/worksheets/sheet1.xml", &huge)]);
        let err = parse_xlsx(
            &bomb,
            &XlsxImportOptions::default().max_uncompressed_bytes(4096),
        )
        .unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));
    }

    #[test]
    fn xlsx_import_supports_multi_sheet_and_xml_entities() {
        let workbook = br#"<workbook><sheets><sheet name="A" r:id="rId1"/><sheet name="B" r:id="rId2"/></sheets></workbook>"#;
        let rels = br#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="worksheets/sheet2.xml"/></Relationships>"#;
        let sst = br"<sst><si><t>Tom &amp; Jerry &lt;1&gt; &#65; &#x41;</t></si></sst>";
        let sheet_a = br#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row></sheetData></worksheet>"#;
        let sheet_b = br#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>&quot;Quote&quot; &amp; &apos;Apos&apos; &#65;&#x41;</t></is></c></row></sheetData></worksheet>"#;

        let zip_bytes = build_deflate_zip(&[
            ("xl/workbook.xml", workbook),
            ("xl/_rels/workbook.xml.rels", rels),
            ("xl/sharedStrings.xml", sst),
            ("xl/worksheets/sheet1.xml", sheet_a),
            ("xl/worksheets/sheet2.xml", sheet_b),
        ]);

        let wb = parse_xlsx(&zip_bytes, &XlsxImportOptions::default()).unwrap();
        assert_eq!(wb.sheets.len(), 2);

        let a = wb.sheet("A").expect("sheet A");
        assert_eq!(a.rows, vec![vec!["Tom & Jerry <1> A A"]]);

        let b = wb.sheet("B").expect("sheet B");
        assert_eq!(b.rows, vec![vec!["\"Quote\" & 'Apos' AA"]]);
        assert!(wb.sheet("Missing").is_none());
    }

    #[test]
    fn xlsx_import_enforces_security_and_structural_limits() {
        // Path traversal entry
        let traversal = build_deflate_zip(&[
            ("../evil.xml", b"<x/>"),
            (
                "xl/worksheets/sheet1.xml",
                b"<worksheet><sheetData><row r=\"1\"><c r=\"A1\"><v>1</v></c></row></sheetData></worksheet>",
            ),
        ]);
        assert!(matches!(
            parse_xlsx(&traversal, &XlsxImportOptions::default()),
            Err(SyathirError::Validation(_))
        ));

        // max_entries limit
        let multi_entry = build_deflate_zip(&[
            ("xl/workbook.xml", b"<workbook/>"),
            (
                "xl/worksheets/sheet1.xml",
                b"<worksheet><sheetData><row r=\"1\"><c r=\"A1\"><v>1</v></c></row></sheetData></worksheet>",
            ),
        ]);
        let entry_opts = XlsxImportOptions {
            max_entries: 1,
            ..Default::default()
        };
        assert!(matches!(
            parse_xlsx(&multi_entry, &entry_opts),
            Err(SyathirError::Validation(_))
        ));

        // max_rows limit
        let many_rows = build_deflate_zip(&[(
            "xl/worksheets/sheet1.xml",
            b"<worksheet><sheetData><row r=\"1\"><c r=\"A1\"><v>1</v></c></row><row r=\"2\"><c r=\"A2\"><v>2</v></c></row><row r=\"3\"><c r=\"A3\"><v>3</v></c></row></sheetData></worksheet>",
        )]);
        assert!(matches!(
            parse_xlsx(&many_rows, &XlsxImportOptions::default().max_rows(2)),
            Err(SyathirError::Validation(_))
        ));

        // max_columns limit via sparse XFD1 (column index 16383)
        let sparse_col = build_deflate_zip(&[(
            "xl/worksheets/sheet1.xml",
            b"<worksheet><sheetData><row r=\"1\"><c r=\"XFD1\"><v>1</v></c></row></sheetData></worksheet>",
        )]);
        assert!(matches!(
            parse_xlsx(&sparse_col, &XlsxImportOptions::default()),
            Err(SyathirError::Validation(_))
        ));

        // Truncated / invalid ZIP without EOCD signature
        let mut no_eocd = b"PK\x03\x04".to_vec();
        no_eocd.extend_from_slice(&[0u8; 64]);
        assert!(matches!(
            parse_xlsx(&no_eocd, &XlsxImportOptions::default()),
            Err(SyathirError::Validation(_))
        ));
    }

    #[test]
    fn parse_shared_strings_handles_self_closing_si_and_similar_tag_prefixes() {
        let xml = r#"<sst><si><t>First</t></si><si/><si><t>Third</t></si><signature><t>Ignore</t></signature><si xml:space="preserve"><t>Fourth</t></si></sst>"#;
        let parsed = parse_shared_strings(xml);
        assert_eq!(parsed, vec!["First", "", "Third", "Fourth"]);
    }

    #[test]
    fn parse_xlsx_rejects_shared_string_amplification_and_duplicate_sheet_refs() {
        let big_str = "A".repeat(4096);
        let ss_xml = format!("<sst><si><t>{big_str}</t></si></sst>");
        let mut cells = String::new();
        for r in 1..=20 {
            cells.push_str(&format!(
                "<row r=\"{r}\"><c r=\"A{r}\" t=\"s\"><v>0</v></c></row>"
            ));
        }
        let sheet_xml = format!("<worksheet><sheetData>{cells}</sheetData></worksheet>");
        let amp_xlsx = build_deflate_zip(&[
            ("xl/sharedStrings.xml", ss_xml.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet_xml.as_bytes()),
        ]);
        let opts = XlsxImportOptions {
            max_uncompressed_bytes: 16 * 1024,
            ..Default::default()
        };
        assert!(matches!(
            parse_xlsx(&amp_xlsx, &opts),
            Err(SyathirError::Validation(_))
        ));

        let dup_wb = r#"<workbook><sheets><sheet name="S1" r:id="rId1"/><sheet name="S2" r:id="rId1"/></sheets></workbook>"#;
        let rels = r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#;
        let small_sheet = r#"<worksheet><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData></worksheet>"#;
        let dup_xlsx = build_deflate_zip(&[
            ("xl/workbook.xml", dup_wb.as_bytes()),
            ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
            ("xl/worksheets/sheet1.xml", small_sheet.as_bytes()),
        ]);
        assert!(matches!(
            parse_xlsx(&dup_xlsx, &XlsxImportOptions::default()),
            Err(SyathirError::Validation(_))
        ));
    }
}
