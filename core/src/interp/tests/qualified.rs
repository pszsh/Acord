use std::rc::Rc;

use crate::interp::*;

fn parse_one(src: &str) -> Expr {
    let stmts = parse_program(src).expect("parse failed");
    match stmts.into_iter().next().expect("no statement parsed") {
        Stmt::ExprStmt(e) => e,
        other => panic!("expected ExprStmt, got {:?}", other),
    }
}

#[test]
fn parses_qualified_path() {
    match parse_one("a::B") {
        Expr::Qualified(base, seg) => {
            assert_eq!(base, "a");
            assert_eq!(seg, "B");
        }
        other => panic!("expected Qualified, got {:?}", other),
    }
}

#[test]
fn parses_qualified_field() {
    match parse_one("a::B.c") {
        Expr::Field(inner, field) => {
            assert_eq!(field, "c");
            assert!(matches!(*inner, Expr::Qualified(ref b, ref s) if b == "a" && s == "B"));
        }
        other => panic!("expected Field, got {:?}", other),
    }
}

#[test]
fn parses_qualified_method_call() {
    match parse_one("a::B.m(1)") {
        Expr::MethodCall(recv, method, args) => {
            assert_eq!(method, "m");
            assert_eq!(args.len(), 1);
            assert!(matches!(*recv, Expr::Qualified(ref b, ref s) if b == "a" && s == "B"));
        }
        other => panic!("expected MethodCall, got {:?}", other),
    }
}

#[test]
fn static_call_still_parses_as_static_call() {
    match parse_one("T::m(1)") {
        Expr::StaticCall(ty, method, args) => {
            assert_eq!(ty, "T");
            assert_eq!(method, "m");
            assert_eq!(args.len(), 1);
        }
        other => panic!("expected StaticCall, got {:?}", other),
    }
}

struct ResolveHook;

impl InterpreterHook for ResolveHook {
    fn name(&self) -> &str { "resolve_hook" }

    fn resolve_ident(&self, _i: &Interpreter, name: &str) -> Option<Result<Value, String>> {
        match name {
            "u0" => Some(Ok(Value::Number(7.0))),
            "amb" => Some(Err("`amb` is ambiguous: use amb::Kind".into())),
            _ => None,
        }
    }

    fn resolve_qualified(&self, _i: &Interpreter, base: &str, segment: &str)
        -> Option<Result<Value, String>>
    {
        if base == "u0" && segment == "SinSensor" {
            Some(Ok(Value::Str("sin-sensor".into())))
        } else {
            Some(Err(format!("no {} under {}", segment, base)))
        }
    }

    fn resolve_path(&self, _i: &Interpreter, segments: &[&str]) -> Option<Result<Value, String>> {
        match segments {
            ["sitter", module, item] => Some(Ok(Value::Str(format!("{}/{}", module, item)))),
            _ => None,
        }
    }
}

#[test]
fn resolve_ident_hook_is_honored() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(ResolveHook)).unwrap();
    let v = i.eval("u0").unwrap();
    assert!(matches!(v, Value::Number(n) if n == 7.0));
}

#[test]
fn resolve_qualified_hook_is_honored() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(ResolveHook)).unwrap();
    let v = i.eval("u0::SinSensor").unwrap();
    assert!(matches!(v, Value::Str(ref s) if s == "sin-sensor"));
}

#[test]
fn resolve_ident_hook_err_surfaces() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(ResolveHook)).unwrap();
    let e = i.eval("amb").unwrap_err().to_string();
    assert!(e.contains("ambiguous"));
}

#[test]
fn resolve_qualified_hook_err_surfaces() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(ResolveHook)).unwrap();
    let e = i.eval("u0::Missing").unwrap_err().to_string();
    assert!(e.contains("no Missing under u0"));
}

#[test]
fn vars_win_over_resolve_ident_hook() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(ResolveHook)).unwrap();
    i.exec("let u0 = 99").unwrap();
    let v = i.eval("u0").unwrap();
    assert!(matches!(v, Value::Number(n) if n == 99.0));
}

#[test]
fn undefined_ident_without_hook_unchanged() {
    let mut i = Interpreter::new();
    let e = i.eval("nope").unwrap_err().to_string();
    assert!(e.contains("undefined variable"));
}

#[test]
fn qualified_without_hook_errors_unresolved() {
    let mut i = Interpreter::new();
    let e = i.eval("a::B").unwrap_err().to_string();
    assert!(e.contains("unresolved path"));
}

#[test]
fn parses_three_segment_path() {
    match parse_one("a::b::c") {
        Expr::Path { segments, args } => {
            assert_eq!(segments, vec!["a".to_string(), "b".to_string(), "c".to_string()]);
            assert!(args.is_none());
        }
        other => panic!("expected Path, got {:?}", other),
    }
}

#[test]
fn parses_four_segment_path() {
    match parse_one("a::b::c::d") {
        Expr::Path { segments, .. } => assert_eq!(segments.len(), 4),
        other => panic!("expected Path, got {:?}", other),
    }
}

#[test]
fn parses_path_with_call_args() {
    match parse_one("a::b::c(1, 2)") {
        Expr::Path { segments, args } => {
            assert_eq!(segments.len(), 3);
            assert_eq!(args.expect("args").len(), 2);
        }
        other => panic!("expected Path, got {:?}", other),
    }
}

#[test]
fn resolve_path_routes_by_segments() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(ResolveHook)).unwrap();
    let v = i.eval("sitter::guitar::formations").unwrap();
    assert!(matches!(v, Value::Str(ref s) if s == "guitar/formations"));
}

#[test]
fn path_without_hook_errors_unresolved() {
    let mut i = Interpreter::new();
    let e = i.eval("a::b::c").unwrap_err().to_string();
    assert!(e.contains("unresolved path a::b::c"));
}

#[test]
fn two_segment_stays_qualified_and_static() {
    match parse_one("a::B") {
        Expr::Qualified(_, _) => {}
        other => panic!("expected Qualified, got {:?}", other),
    }
    match parse_one("T::m(1)") {
        Expr::StaticCall(_, _, _) => {}
        other => panic!("expected StaticCall, got {:?}", other),
    }
}

#[test]
fn call_on_path_errors_for_now() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(ResolveHook)).unwrap();
    let e = i.eval("sitter::guitar::formations(1)").unwrap_err().to_string();
    assert!(e.contains("call-on-path"));
}
