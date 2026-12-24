use super::ast::{Position, Span};
use super::error::{Diagnostic, DiagnosticResult};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Model,
    Enum,
    Scope,
    Parent,
    Ident(String),
    At,
    LParen,
    RParen,
    LBrace,
    RBrace,
    Comma,
    Dot,
    Question,
    Colon,
    Eq,
    Op(String),
    Number(i64),
    FloatNumber(f64),
    StringLit(String),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl Token {
    pub fn new(kind: TokenKind, span: Span) -> Self {
        Self { kind, span }
    }
}

pub struct Lexer<'a> {
    source: &'a str,
    chars: Vec<(usize, char)>,
    cursor: usize,
    line: usize,
    column: usize,
}

impl<'a> Lexer<'a> {
    pub fn new(source: &'a str) -> Self {
        let chars: Vec<(usize, char)> = source.char_indices().collect();
        Self {
            source,
            chars,
            cursor: 0,
            line: 1,
            column: 1,
        }
    }

    pub fn tokenize(&mut self) -> DiagnosticResult<Vec<Token>> {
        let mut tokens = Vec::new();

        while !self.is_eof() {
            self.skip_whitespace_and_comments();

            if self.is_eof() {
                break;
            }

            let start_pos = self.current_position();
            let Some(ch) = self.peek() else {
                break;
            };

            let kind = match ch {
                '@' => {
                    self.bump();
                    TokenKind::At
                }
                '(' => {
                    self.bump();
                    TokenKind::LParen
                }
                ')' => {
                    self.bump();
                    TokenKind::RParen
                }
                '{' => {
                    self.bump();
                    TokenKind::LBrace
                }
                '}' => {
                    self.bump();
                    TokenKind::RBrace
                }
                ',' => {
                    self.bump();
                    TokenKind::Comma
                }
                '?' => {
                    self.bump();
                    TokenKind::Question
                }
                ':' => {
                    self.bump();
                    TokenKind::Colon
                }
                '.' => {
                    self.bump();
                    TokenKind::Dot
                }
                '=' => {
                    self.bump();
                    TokenKind::Eq
                }
                '"' | '\'' => self.lex_string(ch, start_pos)?,
                c if c.is_ascii_digit() || (c == '-' && self.peek_next_digit()) => {
                    self.lex_number(start_pos)?
                }
                '>' | '<' | '!' | '+' | '-' | '*' | '&' | '|' => {
                    self.bump();
                    TokenKind::Op(ch.to_string())
                }
                c if is_ident_start(c) => self.lex_ident(),
                unexpected => {
                    let end_pos = self.bump_position();
                    return Err(Diagnostic::error(
                        "E0003",
                        format!("Unexpected character `{unexpected}`"),
                        Span::new(start_pos, end_pos),
                    )
                    .with_help("ensure only valid Syathir schema tokens and characters are used")
                    .boxed());
                }
            };

            let end_pos = self.current_position();
            tokens.push(Token::new(kind, Span::new(start_pos, end_pos)));
        }

        let eof_pos = self.current_position();
        tokens.push(Token::new(TokenKind::Eof, Span::new(eof_pos, eof_pos)));
        Ok(tokens)
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.cursor).map(|&(_, c)| c)
    }

    fn peek_next_digit(&self) -> bool {
        if let Some(&(_, next_ch)) = self.chars.get(self.cursor + 1) {
            next_ch.is_ascii_digit()
        } else {
            false
        }
    }

    fn bump(&mut self) -> Option<char> {
        if let Some(&(_, c)) = self.chars.get(self.cursor) {
            self.cursor += 1;
            if c == '\n' {
                self.line += 1;
                self.column = 1;
            } else {
                self.column += 1;
            }
            Some(c)
        } else {
            None
        }
    }

    fn current_position(&self) -> Position {
        let offset = self
            .chars
            .get(self.cursor)
            .map(|&(idx, _)| idx)
            .unwrap_or_else(|| self.source.len());
        Position::new(self.line, self.column, offset)
    }

    fn bump_position(&mut self) -> Position {
        self.bump();
        self.current_position()
    }

    fn skip_whitespace_and_comments(&mut self) {
        loop {
            match self.peek() {
                Some(' ' | '\t' | '\r' | '\n') => {
                    self.bump();
                }
                Some('/') => {
                    if let Some(&(_, '/')) = self.chars.get(self.cursor + 1) {
                        self.bump();
                        self.bump();
                        while let Some(c) = self.peek() {
                            self.bump();
                            if c == '\n' {
                                break;
                            }
                        }
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
    }

    fn is_eof(&self) -> bool {
        self.cursor >= self.chars.len()
    }

    fn lex_ident(&mut self) -> TokenKind {
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if is_ident_continue(c) {
                s.push(c);
                self.bump();
            } else {
                break;
            }
        }

        match s.as_str() {
            "model" => TokenKind::Model,
            "enum" => TokenKind::Enum,
            "scope" => TokenKind::Scope,
            "parent" => TokenKind::Parent,
            _ => TokenKind::Ident(s),
        }
    }

    fn lex_string(&mut self, quote: char, start_pos: Position) -> DiagnosticResult<TokenKind> {
        self.bump();
        let mut text = String::new();
        let mut escaped = false;

        while let Some(c) = self.peek() {
            if escaped {
                match c {
                    'n' => text.push('\n'),
                    'r' => text.push('\r'),
                    't' => text.push('\t'),
                    '\\' => text.push('\\'),
                    '\'' => text.push('\''),
                    '"' => text.push('"'),
                    other => {
                        text.push('\\');
                        text.push(other);
                    }
                }
                escaped = false;
                self.bump();
            } else if c == '\\' {
                escaped = true;
                self.bump();
            } else if c == quote {
                self.bump();
                return Ok(TokenKind::StringLit(text));
            } else {
                text.push(c);
                self.bump();
            }
        }

        let end_pos = self.current_position();
        Err(Diagnostic::error(
            "E0002",
            "Unterminated string literal",
            Span::new(start_pos, end_pos),
        )
        .with_help("close the string literal with matching quote")
        .boxed())
    }

    fn lex_number(&mut self, start_pos: Position) -> DiagnosticResult<TokenKind> {
        let mut s = String::new();
        if self.peek() == Some('-') {
            s.push('-');
            self.bump();
        }

        let mut has_dot = false;

        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                s.push(c);
                self.bump();
            } else if c == '.' && !has_dot {
                if self.peek_next_digit() {
                    has_dot = true;
                    s.push('.');
                    self.bump();
                } else {
                    break;
                }
            } else {
                break;
            }
        }

        let end_pos = self.current_position();
        if has_dot {
            let val: f64 = s.parse().map_err(|_| {
                Diagnostic::error(
                    "E0002",
                    format!("Invalid or overflowing float literal `{s}`"),
                    Span::new(start_pos, end_pos),
                )
                .boxed()
            })?;
            if !val.is_finite() {
                return Err(Diagnostic::error(
                    "E0002",
                    format!("Float literal `{s}` overflows finite f64 range"),
                    Span::new(start_pos, end_pos),
                )
                .boxed());
            }
            Ok(TokenKind::FloatNumber(val))
        } else {
            let val: i64 = s.parse().map_err(|_| {
                Diagnostic::error(
                    "E0002",
                    format!("Integer literal `{s}` overflows i64 range"),
                    Span::new(start_pos, end_pos),
                )
                .boxed()
            })?;
            Ok(TokenKind::Number(val))
        }
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
