use std::collections::BTreeMap;

use syathir_core::{Result, SyathirError};

/// Security and parsing limits for RFC 4180 CSV imports.
#[derive(Debug, Clone)]
pub struct CsvImportOptions {
    pub delimiter: u8,
    pub has_headers: bool,
    pub trim_cells: bool,
    pub skip_empty_rows: bool,
    pub max_bytes: usize,
    pub max_rows: usize,
    pub max_columns: usize,
    pub max_cell_bytes: usize,
}

impl Default for CsvImportOptions {
    fn default() -> Self {
        Self {
            delimiter: b',',
            has_headers: true,
            trim_cells: false,
            skip_empty_rows: true,
            max_bytes: 20 * 1024 * 1024,
            max_rows: 100_000,
            max_columns: 256,
            max_cell_bytes: 64 * 1024,
        }
    }
}

impl CsvImportOptions {
    pub fn delimiter(mut self, delimiter: u8) -> Self {
        self.delimiter = delimiter;
        self
    }

    pub fn has_headers(mut self, has_headers: bool) -> Self {
        self.has_headers = has_headers;
        self
    }

    pub fn trim_cells(mut self, trim: bool) -> Self {
        self.trim_cells = trim;
        self
    }

    pub fn max_rows(mut self, max_rows: usize) -> Self {
        self.max_rows = max_rows.max(1);
        self
    }

    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes.max(1);
        self
    }
}

/// `CsvSheet` type for csv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvSheet {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl CsvSheet {
    /// Convert all data rows into header-keyed maps (`column_name -> cell_value`).
    pub fn records(&self) -> Vec<BTreeMap<String, String>> {
        self.rows
            .iter()
            .map(|row| {
                let mut map = BTreeMap::new();
                for (idx, h) in self.headers.iter().enumerate() {
                    let val = row.get(idx).cloned().unwrap_or_default();
                    map.insert(h.clone(), val);
                }
                map
            })
            .collect()
    }
}

/// Parse UTF-8 CSV bytes (stripping optional UTF-8 BOM) with RFC 4180 quoting and DoS bounds.
pub fn parse_csv_bytes(bytes: &[u8], opts: &CsvImportOptions) -> Result<CsvSheet> {
    if bytes.len() > opts.max_bytes {
        return Err(SyathirError::Validation(format!(
            "CSV payload exceeds maximum allowed size of {} bytes",
            opts.max_bytes
        )));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| SyathirError::Validation("CSV file must be valid UTF-8".into()))?;
    parse_csv(text, opts)
}

/// Parse a UTF-8 CSV string with RFC 4180 quoting, custom delimiter, and DoS bounds.
pub fn parse_csv(input: &str, opts: &CsvImportOptions) -> Result<CsvSheet> {
    if input.len() > opts.max_bytes {
        return Err(SyathirError::Validation(format!(
            "CSV payload exceeds maximum allowed size of {} bytes",
            opts.max_bytes
        )));
    }
    let content = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let delim = opts.delimiter as char;
    if matches!(delim, '"' | '\r' | '\n') {
        return Err(SyathirError::Validation(
            "Invalid CSV delimiter (cannot be quote or newline)".into(),
        ));
    }

    let mut all_rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut in_quotes = false;
    let mut after_closing_quote = false;
    let mut field_started = false;
    let mut chars = content.chars().peekable();

    let push_cell = |row: &mut Vec<String>, c: &mut String| -> Result<()> {
        if row.len() >= opts.max_columns {
            return Err(SyathirError::Validation(format!(
                "CSV row exceeds maximum allowed column count ({})",
                opts.max_columns
            )));
        }
        let val = if opts.trim_cells {
            c.trim().to_string()
        } else {
            std::mem::take(c)
        };
        c.clear();
        row.push(val);
        Ok(())
    };

    let push_row = |rows: &mut Vec<Vec<String>>, row: &mut Vec<String>| -> Result<()> {
        let is_empty = row.iter().all(|v| v.trim().is_empty());
        if !(opts.skip_empty_rows && is_empty) {
            if rows.len() >= opts.max_rows.saturating_add(usize::from(opts.has_headers)) {
                return Err(SyathirError::Validation(format!(
                    "CSV exceeds maximum allowed row count ({})",
                    opts.max_rows
                )));
            }
            rows.push(std::mem::take(row));
        } else {
            row.clear();
        }
        Ok(())
    };

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    in_quotes = false;
                    after_closing_quote = true;
                }
            } else {
                cell.push(ch);
            }
            if cell.len() > opts.max_cell_bytes {
                return Err(SyathirError::Validation(format!(
                    "CSV cell exceeds maximum size of {} bytes",
                    opts.max_cell_bytes
                )));
            }
        } else if ch == delim {
            push_cell(&mut current_row, &mut cell)?;
            field_started = false;
            after_closing_quote = false;
        } else if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            push_cell(&mut current_row, &mut cell)?;
            push_row(&mut all_rows, &mut current_row)?;
            field_started = false;
            after_closing_quote = false;
        } else if after_closing_quote {
            return Err(SyathirError::Validation(
                "Malformed CSV: unexpected character after closing quote".into(),
            ));
        } else if ch == '"' && !field_started {
            in_quotes = true;
            field_started = true;
        } else {
            field_started = true;
            cell.push(ch);
            if cell.len() > opts.max_cell_bytes {
                return Err(SyathirError::Validation(format!(
                    "CSV cell exceeds maximum size of {} bytes",
                    opts.max_cell_bytes
                )));
            }
        }
    }

    if in_quotes {
        return Err(SyathirError::Validation(
            "Malformed CSV: unclosed quoted field".into(),
        ));
    }

    if field_started || !current_row.is_empty() {
        push_cell(&mut current_row, &mut cell)?;
        push_row(&mut all_rows, &mut current_row)?;
    }

    if opts.has_headers {
        let headers = if all_rows.is_empty() {
            Vec::new()
        } else {
            all_rows.remove(0)
        };
        Ok(CsvSheet {
            headers,
            rows: all_rows,
        })
    } else {
        Ok(CsvSheet {
            headers: Vec::new(),
            rows: all_rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_import_handles_bom_quotes_multiline_and_semicolon_locale() {
        let input = "\u{FEFF}sku;name;price\r\n\"SKU-01\";\"Item \"\"Special\"\"\nBatch A\";15000\r\nSKU-02;Widget B;8500\r\n\r\n";
        let sheet = parse_csv(input, &CsvImportOptions::default().delimiter(b';')).unwrap();
        assert_eq!(sheet.headers, vec!["sku", "name", "price"]);
        assert_eq!(sheet.rows.len(), 2);
        assert_eq!(sheet.rows[0][1], "Item \"Special\"\nBatch A");
        let records = sheet.records();
        assert_eq!(records[1].get("sku").map(String::as_str), Some("SKU-02"));
        assert_eq!(records[1].get("price").map(String::as_str), Some("8500"));
    }

    #[test]
    fn csv_import_rejects_unclosed_quote_and_row_limit_overflow() {
        assert!(parse_csv("a,b\n\"unclosed,1", &CsvImportOptions::default()).is_err());

        let many = "col\n1\n2\n3\n";
        let err = parse_csv(many, &CsvImportOptions::default().max_rows(2)).unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));
    }

    #[test]
    fn csv_import_validates_utf8_limits_delimiters_and_header_trim_options() {
        // Invalid UTF-8 bytes
        let err = parse_csv_bytes(&[0xFF, 0xFE, 0x80], &CsvImportOptions::default()).unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));

        // max_bytes enforcement (both bytes and str entrypoints)
        let err =
            parse_csv_bytes(b"a,b,c,d", &CsvImportOptions::default().max_bytes(4)).unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));
        let err = parse_csv("a,b,c,d", &CsvImportOptions::default().max_bytes(4)).unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));

        // max_columns enforcement
        let col_opts = CsvImportOptions {
            max_columns: 2,
            ..Default::default()
        };
        let err = parse_csv("a,b,c\n1,2,3", &col_opts).unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));

        // max_cell_bytes enforcement (unquoted and quoted)
        let cell_opts = CsvImportOptions {
            max_cell_bytes: 4,
            ..Default::default()
        };
        assert!(matches!(
            parse_csv("h\nabcde", &cell_opts),
            Err(SyathirError::Validation(_))
        ));
        assert!(matches!(
            parse_csv("h\n\"abcde\"", &cell_opts),
            Err(SyathirError::Validation(_))
        ));

        // Invalid delimiters: quote and newline
        for bad_delim in *b"\"\n\r" {
            let err = parse_csv(
                "a,b\n1,2",
                &CsvImportOptions::default().delimiter(bad_delim),
            )
            .unwrap_err();
            assert!(matches!(err, SyathirError::Validation(_)));
        }

        // has_headers(false) and trim_cells(true)
        let sheet = parse_csv(
            "  alpha ,  beta  \n  10 ,  20  ",
            &CsvImportOptions::default()
                .has_headers(false)
                .trim_cells(true),
        )
        .unwrap();
        assert!(sheet.headers.is_empty());
        assert_eq!(
            sheet.rows,
            vec![
                vec!["alpha".to_string(), "beta".to_string()],
                vec!["10".to_string(), "20".to_string()],
            ]
        );
    }
}
