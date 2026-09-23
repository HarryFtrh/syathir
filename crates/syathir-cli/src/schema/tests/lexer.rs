use super::super::lexer::{Lexer, TokenKind};

#[test]
fn test_lexer_basic_tokens() {
    let source = r#"
        // A simple test model
        model User {
            id id @primary @autoincrement
            email string(100) @unique @email
            is_active bool @default(true)
            balance decimal(10, 2) @default(0.0)
        }
    "#;

    let mut lexer = Lexer::new(source);
    let tokens = lexer.tokenize().expect("tokenization should succeed");

    assert!(tokens.iter().any(|t| t.kind == TokenKind::Model));
    assert!(tokens
        .iter()
        .any(|t| t.kind == TokenKind::Ident("User".to_string())));
    assert!(tokens.iter().any(|t| t.kind == TokenKind::At));
    assert!(tokens
        .iter()
        .any(|t| t.kind == TokenKind::Ident("primary".to_string())));
    assert!(tokens.iter().any(|t| t.kind == TokenKind::Number(100)));
    assert!(tokens.iter().any(|t| t.kind == TokenKind::FloatNumber(0.0)));
}

#[test]
fn test_lexer_unterminated_string_error() {
    let source = r#"model Product { name string @default("unterminated } "#;
    let mut lexer = Lexer::new(source);
    let err = lexer.tokenize().unwrap_err();
    assert!(err.message.contains("Unterminated string literal"));
    assert_eq!(err.primary_span.unwrap().start.line, 1);
}
