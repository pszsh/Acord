use crate::interp::*;

#[test]
fn token_carries_byte_span() {
    let toks = tokenize("foo + 1", Lexicon::default()).unwrap();
    assert_eq!(toks[0].kind, TokenKind::Ident("foo".to_string()));
    assert_eq!(toks[0].span, Span::new(0, 3));
    assert_eq!(toks[1].kind, TokenKind::Plus);
    assert_eq!(toks[1].span, Span::new(4, 5));
    assert_eq!(toks[2].kind, TokenKind::Number(1.0));
    assert_eq!(toks[2].span, Span::new(6, 7));
}

#[test]
fn token_spans_are_byte_offsets_past_multibyte() {
    let toks = tokenize("\u{4e2d} + 1", Lexicon::default()).unwrap();
    assert_eq!(toks[0].kind, TokenKind::Ident("\u{4e2d}".to_string()));
    assert_eq!(toks[0].span, Span::new(0, 3));
    assert_eq!(toks[1].kind, TokenKind::Plus);
    assert_eq!(toks[1].span, Span::new(4, 5));
}

#[test]
fn lexer_error_span_points_at_offending_char() {
    let err = tokenize("1 & 2", Lexicon::default()).unwrap_err();
    assert_eq!(err.span, Some(Span::new(2, 3)));
    assert!(err.message.contains("&&"));
}

#[test]
fn unexpected_char_span() {
    let err = tokenize("a ` b", Lexicon::default()).unwrap_err();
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
fn runtime_error_from_eval_carries_expr_span() {
    let mut i = Interpreter::new();
    let err = i.eval("undefined_xyz").unwrap_err();
    assert_eq!(err.span, Some(Span::new(0, 13)));
    assert!(err.message.contains("undefined"));
}

#[test]
fn runtime_error_from_exec_carries_statement_span() {
    let mut i = Interpreter::new();
    let err = i.exec("let q = undefined_xyz").unwrap_err();
    assert_eq!(err.span, Some(Span::new(0, 21)));
}

#[test]
fn runtime_error_attributes_to_the_failing_statement() {
    let mut i = Interpreter::new();
    let err = i.exec("let a = 1\nlet b = undefined_xyz").unwrap_err();
    let span = err.span.expect("runtime error must carry a statement span");
    assert_eq!(span.start, 10);
    assert_eq!(span.end, 31);
}

struct ErrHook;
impl InterpreterHook for ErrHook {
    fn name(&self) -> &str { "err_hook" }
    fn try_call(&self, _i: &mut Interpreter, name: &str, _args: &[Expr], _depth: u32)
        -> Option<Result<Value, String>>
    {
        if name == "kaboom" { Some(Err("hook boom".into())) } else { None }
    }
}

#[test]
fn hook_error_carries_span() {
    let mut i = Interpreter::new();
    i.register_hook(std::rc::Rc::new(ErrHook)).unwrap();
    let err = i.eval("kaboom()").unwrap_err();
    assert_eq!(err.span, Some(Span::new(0, 8)));
    assert!(err.message.contains("boom"));
}

#[test]
fn multiline_block_runtime_error_span_stays_on_one_line() {
    let lines: Vec<(usize, &str, bool)> = vec![
        (0, "for i in [1] {", false),
        (1, "undefined_in_body", false),
        (2, "}", false),
    ];
    let results = interpret_document(&lines);
    let err = results.iter()
        .find(|r| matches!(&r.value, Some(Value::Error(_))))
        .expect("expected an error result");
    let span = err.span.expect("runtime error should carry a clamped span");
    assert_eq!(err.line, 0);
    assert!(span.start <= span.end);
    assert!(span.end <= "for i in [1] {".len(), "span must not cross into later lines: {:?}", span);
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

struct ContainerHook {
    stamped: bool,
}

impl ContainerHook {
    fn head_and_close(toks: &[Token]) -> Option<(String, usize)> {
        let TokenKind::Ident(path) = &toks.first()?.kind else { return None; };
        if toks.get(1).map(|t| &t.kind) != Some(&TokenKind::LBrace) {
            return None;
        }
        let close = toks.iter().rposition(|t| t.kind == TokenKind::RBrace)?;
        Some((path.clone(), close))
    }
}

impl InterpreterHook for ContainerHook {
    fn name(&self) -> &str { "container_hook" }

    fn rewrite_tokens(&self, toks: &mut Vec<Token>) {
        let Some((path, close)) = Self::head_and_close(toks) else { return; };
        let leaving = [
            TokenKind::Newline,
            TokenKind::Ident("leave".into()),
            TokenKind::LParen,
            TokenKind::RParen,
        ];
        let entering = [
            TokenKind::Ident("enter".into()),
            TokenKind::LParen,
            TokenKind::Str(path),
            TokenKind::RParen,
            TokenKind::Newline,
        ];
        match self.stamped {
            true => {
                Token::splice(toks, close..close + 1, leaving);
                Token::splice(toks, 0..2, entering);
            }
            false => {
                toks.splice(close..close + 1, leaving.into_iter().map(Token::synthetic));
                toks.splice(0..2, entering.into_iter().map(Token::synthetic));
            }
        }
    }

    fn try_call(&self, i: &mut Interpreter, name: &str, args: &[Expr], depth: u32)
        -> Option<Result<Value, String>>
    {
        match name {
            "enter" => match i.eval_expr(&args[0], depth) {
                Ok(Value::Str(path)) if path == "Nowhere" => Some(Err("no such layer".into())),
                Ok(_) => Some(Ok(Value::Void)),
                Err(e) => Some(Err(e)),
            },
            "leave" => Some(Ok(Value::Void)),
            _ => None,
        }
    }
}

fn exec_with_container_hook(stamped: bool, src: &str) -> Diagnostic {
    let mut i = Interpreter::new();
    i.register_hook(std::rc::Rc::new(ContainerHook { stamped })).unwrap();
    i.exec(src).unwrap_err()
}

#[test]
fn hook_error_in_a_rewritten_statement_lands_on_the_replaced_source() {
    let err = exec_with_container_hook(true, "Nowhere {\n    let t = 1\n}");
    assert_eq!(err.span, Some(Span::new(0, 9)));
    assert_eq!(err.message, "no such layer");
}

#[test]
fn a_statement_of_unspanned_tokens_reports_no_position() {
    let err = exec_with_container_hook(false, "Nowhere {\n    let t = 1\n}");
    assert_eq!(err.span, None);
    assert_eq!(err.message, "no such layer");
}

#[test]
fn a_rewrite_leaves_neighbouring_statement_spans_alone() {
    let err = exec_with_container_hook(false, "Somewhere {\n    let t = undefined_xyz\n}");
    assert_eq!(err.span, Some(Span::new(16, 37)));
}

#[test]
fn splice_stamps_inserted_tokens_with_the_span_they_replace() {
    let mut toks = tokenize("alpha + 1", Lexicon::default()).unwrap();
    Token::splice(&mut toks, 0..1, [TokenKind::Ident("beta".into())]);
    assert_eq!(toks[0].kind, TokenKind::Ident("beta".to_string()));
    assert_eq!(toks[0].span, Span::new(0, 5));
}

#[test]
fn splice_gives_an_insertion_the_span_of_the_token_it_follows() {
    let mut toks = tokenize("alpha + 1", Lexicon::default()).unwrap();
    Token::splice(&mut toks, 1..1, [TokenKind::RParen]);
    assert_eq!(toks[1].kind, TokenKind::RParen);
    assert_eq!(toks[1].span, Span::new(0, 5));
}
