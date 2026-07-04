use crate::interp::*;

#[test]
fn token_carries_byte_span() {
    let toks = tokenize("foo + 1", false).unwrap();
    assert_eq!(toks[0].kind, TokenKind::Ident("foo".to_string()));
    assert_eq!(toks[0].span, Span::new(0, 3));
    assert_eq!(toks[1].kind, TokenKind::Plus);
    assert_eq!(toks[1].span, Span::new(4, 5));
    assert_eq!(toks[2].kind, TokenKind::Number(1.0));
    assert_eq!(toks[2].span, Span::new(6, 7));
}

#[test]
fn token_spans_are_byte_offsets_past_multibyte() {
    let toks = tokenize("\u{4e2d} + 1", false).unwrap();
    assert_eq!(toks[0].kind, TokenKind::Ident("\u{4e2d}".to_string()));
    assert_eq!(toks[0].span, Span::new(0, 3));
    assert_eq!(toks[1].kind, TokenKind::Plus);
    assert_eq!(toks[1].span, Span::new(4, 5));
}

#[test]
fn lexer_error_span_points_at_offending_char() {
    let err = tokenize("1 & 2", false).unwrap_err();
    assert_eq!(err.span, Some(Span::new(2, 3)));
    assert!(err.message.contains("&&"));
}

#[test]
fn unexpected_char_span() {
    let err = tokenize("a ` b", false).unwrap_err();
    assert_eq!(err.span, Some(Span::new(2, 3)));
}

#[test]
fn parse_error_carries_span() {
    let mut i = Interpreter::new();
    let err = i.eval("(1 + 2").unwrap_err();
    let span = err.span.expect("syntax error must carry a span");
    assert_eq!(span.start, 6);
}

#[test]
fn syntax_error_from_exec_is_spanned() {
    let mut i = Interpreter::new();
    let err = i.exec("let = 3").unwrap_err();
    assert_eq!(err.span, Some(Span::new(4, 5)));
}

#[test]
fn runtime_error_has_no_span() {
    let mut i = Interpreter::new();
    let err = i.eval("undefined_xyz").unwrap_err();
    assert_eq!(err.span, None);
    assert!(err.message.contains("undefined"));
}

#[test]
fn diagnostic_display_is_message_only() {
    let d = Diagnostic::spanned("boom", Span::new(1, 2)).with_label("here");
    assert_eq!(d.to_string(), "boom");
    assert_eq!(d.label.as_deref(), Some("here"));
}

#[test]
fn diagnostic_from_string_has_no_span() {
    let d: Diagnostic = "oops".to_string().into();
    assert_eq!(d.span, None);
    assert_eq!(d.message, "oops");
}
