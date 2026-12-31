use syathir_core::{Result, SyathirError};

/// Enumeration of `SfItem` variants for structured fields.
#[derive(Debug, Clone, PartialEq)]
pub enum SfItem {
    Integer(i64),
    Decimal(f64),
    String(String),
    Token(String),
    ByteSequence(Vec<u8>),
    Boolean(bool),
}

impl SfItem {
    pub fn serialize(&self) -> String {
        match self {
            Self::Integer(i) => i.to_string(),
            Self::Decimal(d) => {
                let finite = if d.is_finite() { *d } else { 0.0 };
                let s = format!("{finite:.3}");

                let s = s.trim_end_matches('0');
                if s.ends_with('.') {
                    format!("{s}0")
                } else {
                    s.to_string()
                }
            }
            Self::String(s) => {
                let mut escaped = String::with_capacity(s.len());
                for ch in s.chars() {
                    if !ch.is_ascii() || (ch as u8) < 0x20 || (ch as u8) >= 0x7f {
                        continue;
                    }
                    match ch {
                        '\\' => escaped.push_str("\\\\"),
                        '"' => escaped.push_str("\\\""),
                        c => escaped.push(c),
                    }
                }
                format!("\"{escaped}\"")
            }
            Self::Token(t) => t.clone(),
            Self::ByteSequence(b) => {
                use base64::engine::general_purpose::STANDARD;
                use base64::Engine;
                let b64 = STANDARD.encode(b);
                format!(":{b64}:")
            }
            Self::Boolean(true) => "?1".to_string(),
            Self::Boolean(false) => "?0".to_string(),
        }
    }
}

/// `SfValue` type for structured fields.
#[derive(Debug, Clone, PartialEq)]
pub struct SfValue {
    pub item: SfItem,
    pub parameters: Vec<(String, SfItem)>,
}

impl SfValue {
    pub fn new(item: SfItem) -> Self {
        Self {
            item,
            parameters: Vec::new(),
        }
    }

    pub fn with_param(mut self, key: impl Into<String>, val: SfItem) -> Self {
        self.parameters.push((key.into(), val));
        self
    }

    pub fn with_flag(mut self, key: impl Into<String>) -> Self {
        self.parameters.push((key.into(), SfItem::Boolean(true)));
        self
    }

    fn serialize_parameters(&self) -> String {
        let mut out = String::new();
        for (k, v) in &self.parameters {
            if matches!(v, SfItem::Boolean(true)) {
                out.push(';');
                out.push_str(k);
            } else {
                out.push(';');
                out.push_str(k);
                out.push('=');
                out.push_str(&v.serialize());
            }
        }
        out
    }

    pub fn serialize(&self) -> String {
        let mut out = self.item.serialize();
        out.push_str(&self.serialize_parameters());
        out
    }
}

/// `SfDictionary` type for structured fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SfDictionary {
    pub entries: Vec<(String, SfValue)>,
}

impl SfDictionary {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn insert(&mut self, key: impl Into<String>, value: SfValue) {
        const MAX_SF_DICT_ENTRIES: usize = 512;
        let key = key.into();
        if let Some(existing) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            existing.1 = value;
        } else if self.entries.len() < MAX_SF_DICT_ENTRIES {
            self.entries.push((key, value));
        }
    }

    pub fn get(&self, key: &str) -> Option<&SfValue> {
        self.entries
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    pub fn serialize(&self) -> String {
        self.entries
            .iter()
            .map(|(k, v)| {
                if v.item == SfItem::Boolean(true) {
                    format!("{k}{}", v.serialize_parameters())
                } else {
                    format!("{k}={}", v.serialize())
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// `SfList` type for structured fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SfList {
    pub items: Vec<SfValue>,
}

impl SfList {
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub fn push(&mut self, value: SfValue) {
        self.items.push(value);
    }

    pub fn serialize(&self) -> String {
        self.items
            .iter()
            .map(SfValue::serialize)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// `SfParser` type for structured fields.
pub struct SfParser<'a> {
    input: &'a str,
    pos: usize,
}

impl<'a> SfParser<'a> {
    pub fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }

    fn peek(&self) -> Option<char> {
        self.input[self.pos..].chars().next()
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_whitespace(&mut self) {
        while let Some(ch) = self.peek() {
            if ch == ' ' || ch == '\t' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_item_inner(&mut self) -> Result<SfValue> {
        self.skip_whitespace();
        let item = self.parse_bare_item()?;
        let parameters = self.parse_parameters()?;
        Ok(SfValue { item, parameters })
    }

    pub fn parse_item(&mut self) -> Result<SfValue> {
        let val = self.parse_item_inner()?;
        self.skip_whitespace();
        if self.pos < self.input.len() {
            return Err(SyathirError::Validation(
                "Unexpected trailing characters in structured field item".into(),
            ));
        }
        Ok(val)
    }

    fn parse_bare_item(&mut self) -> Result<SfItem> {
        match self.peek() {
            Some('?') => self.parse_boolean(),
            Some('"') => self.parse_string(),
            Some(':') => self.parse_byte_sequence(),
            Some(ch) if ch == '-' || ch.is_ascii_digit() => self.parse_number(),
            Some(ch) if ch.is_ascii_alphabetic() || ch == '*' => self.parse_token(),
            _ => Err(SyathirError::Validation(
                "Invalid structured field bare item".into(),
            )),
        }
    }

    fn parse_boolean(&mut self) -> Result<SfItem> {
        self.next_char();
        match self.next_char() {
            Some('1') => Ok(SfItem::Boolean(true)),
            Some('0') => Ok(SfItem::Boolean(false)),
            _ => Err(SyathirError::Validation(
                "Invalid structured field boolean (expected 0 or 1)".into(),
            )),
        }
    }

    fn parse_string(&mut self) -> Result<SfItem> {
        self.next_char();
        let mut out = String::new();
        while let Some(ch) = self.next_char() {
            match ch {
                '\\' => {
                    let next = self.next_char().ok_or_else(|| {
                        SyathirError::Validation(
                            "Unterminated string escape in structured field".into(),
                        )
                    })?;
                    out.push(next);
                }
                '"' => return Ok(SfItem::String(out)),
                c => out.push(c),
            }
        }
        Err(SyathirError::Validation(
            "Unterminated string in structured field".into(),
        ))
    }

    fn parse_byte_sequence(&mut self) -> Result<SfItem> {
        self.next_char();
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch == ':' {
                let b64_str = &self.input[start..self.pos];
                self.pos += 1;
                use base64::engine::general_purpose::STANDARD;
                use base64::Engine;
                let bytes = STANDARD.decode(b64_str).map_err(|e| {
                    SyathirError::Validation(format!("Invalid base64 byte sequence: {e}"))
                })?;
                return Ok(SfItem::ByteSequence(bytes));
            }
            self.pos += ch.len_utf8();
        }
        Err(SyathirError::Validation(
            "Unterminated byte sequence in structured field".into(),
        ))
    }

    fn parse_number(&mut self) -> Result<SfItem> {
        let start = self.pos;
        let mut is_decimal = false;
        if self.peek() == Some('-') {
            self.pos += 1;
        }
        while let Some(ch) = self.peek() {
            if ch.is_ascii_digit() {
                self.pos += 1;
            } else if ch == '.' && !is_decimal {
                is_decimal = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        let slice = &self.input[start..self.pos];
        if is_decimal {
            if let Some((_, frac)) = slice.split_once('.') {
                if frac.is_empty() || frac.len() > 3 {
                    return Err(SyathirError::Validation(
                        "Invalid decimal fractional digits in structured field (expected 1-3 digits)"
                            .into(),
                    ));
                }
            }
            let val: f64 = slice.parse().map_err(|e| {
                SyathirError::Validation(format!("Invalid decimal in structured field: {e}"))
            })?;
            if !val.is_finite() {
                return Err(SyathirError::Validation(
                    "Non-finite decimal in structured field".into(),
                ));
            }
            Ok(SfItem::Decimal(val))
        } else {
            let val: i64 = slice.parse().map_err(|e| {
                SyathirError::Validation(format!("Invalid integer in structured field: {e}"))
            })?;
            Ok(SfItem::Integer(val))
        }
    }

    fn parse_token(&mut self) -> Result<SfItem> {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_alphanumeric()
                || ch == '!'
                || ch == '#'
                || ch == '$'
                || ch == '%'
                || ch == '&'
                || ch == '\''
                || ch == '*'
                || ch == '+'
                || ch == '-'
                || ch == '.'
                || ch == '^'
                || ch == '_'
                || ch == '`'
                || ch == '|'
                || ch == '~'
                || ch == ':'
                || ch == '/'
            {
                self.pos += 1;
            } else {
                break;
            }
        }
        let token = self.input[start..self.pos].to_string();
        Ok(SfItem::Token(token))
    }

    fn parse_parameters(&mut self) -> Result<Vec<(String, SfItem)>> {
        let mut params = Vec::new();
        while self.peek() == Some(';') {
            self.pos += 1;
            self.skip_whitespace();
            let key = self.parse_key()?;
            let val = if self.peek() == Some('=') {
                self.pos += 1;
                self.parse_bare_item()?
            } else {
                SfItem::Boolean(true)
            };
            params.push((key, val));
        }
        Ok(params)
    }

    fn parse_key(&mut self) -> Result<String> {
        let start = self.pos;
        match self.peek() {
            Some(ch) if ch.is_ascii_lowercase() || ch == '*' => {
                self.pos += 1;
            }
            _ => {
                return Err(SyathirError::Validation(
                    "Invalid key start in structured field (expected lowercase letter or '*')"
                        .into(),
                ));
            }
        }
        while let Some(ch) = self.peek() {
            if ch.is_ascii_lowercase()
                || ch.is_ascii_digit()
                || ch == '_'
                || ch == '-'
                || ch == '.'
                || ch == '*'
            {
                self.pos += 1;
            } else {
                break;
            }
        }
        Ok(self.input[start..self.pos].to_string())
    }

    pub fn parse_dictionary(&mut self) -> Result<SfDictionary> {
        let mut dict = SfDictionary::new();
        loop {
            self.skip_whitespace();
            if self.pos >= self.input.len() {
                break;
            }
            let key = self.parse_key()?;
            let val = if self.peek() == Some('=') {
                self.pos += 1;
                let item = self.parse_bare_item()?;
                let params = self.parse_parameters()?;
                SfValue {
                    item,
                    parameters: params,
                }
            } else {
                let params = self.parse_parameters()?;
                SfValue {
                    item: SfItem::Boolean(true),
                    parameters: params,
                }
            };
            dict.insert(key, val);

            self.skip_whitespace();
            if self.peek() == Some(',') {
                self.pos += 1;
                self.skip_whitespace();
                if self.pos >= self.input.len() {
                    return Err(SyathirError::Validation(
                        "Trailing comma in structured field dictionary".into(),
                    ));
                }
            } else {
                break;
            }
        }
        self.skip_whitespace();
        if self.pos < self.input.len() {
            return Err(SyathirError::Validation(
                "Unexpected trailing characters in structured field dictionary".into(),
            ));
        }
        Ok(dict)
    }

    pub fn parse_list(&mut self) -> Result<SfList> {
        let mut list = SfList::new();
        loop {
            self.skip_whitespace();
            if self.pos >= self.input.len() {
                break;
            }
            let item = self.parse_item_inner()?;
            list.push(item);

            self.skip_whitespace();
            if self.peek() == Some(',') {
                self.pos += 1;
                self.skip_whitespace();
                if self.pos >= self.input.len() {
                    return Err(SyathirError::Validation(
                        "Trailing comma in structured field list".into(),
                    ));
                }
            } else {
                break;
            }
        }
        self.skip_whitespace();
        if self.pos < self.input.len() {
            return Err(SyathirError::Validation(
                "Unexpected trailing characters in structured field list".into(),
            ));
        }
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sf_item_serialization_roundtrip() {
        let int_val = SfValue::new(SfItem::Integer(42)).with_flag("active");
        assert_eq!(int_val.serialize(), "42;active");

        let bool_val = SfValue::new(SfItem::Boolean(true));
        assert_eq!(bool_val.serialize(), "?1");

        let str_val = SfValue::new(SfItem::String("hello \"world\"".into()));
        assert_eq!(str_val.serialize(), "\"hello \\\"world\\\"\"");

        let bytes_val = SfValue::new(SfItem::ByteSequence(b"syathir".to_vec()));
        assert_eq!(bytes_val.serialize(), ":c3lhdGhpcg==:");
    }

    #[test]
    fn test_sf_dictionary_roundtrip() {
        let mut dict = SfDictionary::new();
        dict.insert("hit", SfValue::new(SfItem::Boolean(true)));
        dict.insert("ttl", SfValue::new(SfItem::Integer(3600)));
        dict.insert("server", SfValue::new(SfItem::Token("syathir-edge".into())));

        let serialized = dict.serialize();
        assert_eq!(serialized, "hit, ttl=3600, server=syathir-edge");

        let mut parser = SfParser::new(&serialized);
        let parsed = parser.parse_dictionary().unwrap();
        assert_eq!(parsed.get("hit").unwrap().item, SfItem::Boolean(true));
        assert_eq!(parsed.get("ttl").unwrap().item, SfItem::Integer(3600));
        assert_eq!(
            parsed.get("server").unwrap().item,
            SfItem::Token("syathir-edge".into())
        );
    }

    #[test]
    fn test_sf_list_parsing() {
        let input = "\"apple\", \"banana\";taste=sweet, 100, ?1";
        let mut parser = SfParser::new(input);
        let list = parser.parse_list().unwrap();
        assert_eq!(list.items.len(), 4);
        assert_eq!(list.items[0].item, SfItem::String("apple".into()));
        assert_eq!(list.items[1].item, SfItem::String("banana".into()));
        assert_eq!(list.items[1].parameters[0].0, "taste");
        assert_eq!(list.items[2].item, SfItem::Integer(100));
        assert_eq!(list.items[3].item, SfItem::Boolean(true));
    }

    #[test]
    fn test_rfc8941_edge_cases() {
        assert_eq!(SfItem::Decimal(f64::NAN).serialize(), "0.0");
        assert_eq!(SfItem::Decimal(f64::INFINITY).serialize(), "0.0");
        assert_eq!(SfItem::String("a\r\nb\x7fc".into()).serialize(), "\"abc\"");

        assert!(SfParser::new("1.").parse_item().is_err());
        assert!(SfParser::new("1.1234").parse_item().is_err());
        assert_eq!(
            SfParser::new("1.25").parse_item().unwrap().item,
            SfItem::Decimal(1.25)
        );

        assert!(SfParser::new("1foo=1").parse_dictionary().is_err());
        assert!(SfParser::new("-foo=1").parse_dictionary().is_err());
        assert!(SfParser::new("*foo=1").parse_dictionary().is_ok());

        let mut dict = SfDictionary::new();
        dict.insert(
            "hit",
            SfValue::new(SfItem::Boolean(true)).with_param("ttl", SfItem::Integer(60)),
        );
        assert_eq!(dict.serialize(), "hit;ttl=60");
        let parsed = SfParser::new(&dict.serialize()).parse_dictionary().unwrap();
        assert_eq!(parsed.get("hit").unwrap().item, SfItem::Boolean(true));
        assert_eq!(
            parsed.get("hit").unwrap().parameters,
            vec![("ttl".into(), SfItem::Integer(60))]
        );
    }
}
