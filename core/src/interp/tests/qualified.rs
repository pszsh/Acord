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
    match &parse_one("a::B") {
        Expr::Qualified(base, seg) => {
            assert_eq!(base, "a");
            assert_eq!(seg, "B");
        }
        other => panic!("expected Qualified, got {:?}", other),
    }
}

#[test]
fn parses_qualified_field() {
    match &parse_one("a::B.c") {
        Expr::Field(inner, field) => {
            assert_eq!(field, "c");
            assert!(matches!(**inner, Expr::Qualified(ref b, ref s) if b == "a" && s == "B"));
        }
        other => panic!("expected Field, got {:?}", other),
    }
}

#[test]
fn parses_qualified_method_call() {
    match &parse_one("a::B.m(1)") {
        Expr::MethodCall(recv, method, args) => {
            assert_eq!(method, "m");
            assert_eq!(args.len(), 1);
            assert!(matches!(**recv, Expr::Qualified(ref b, ref s) if b == "a" && s == "B"));
        }
        other => panic!("expected MethodCall, got {:?}", other),
    }
}

#[test]
fn static_call_still_parses_as_static_call() {
    match &parse_one("T::m(1)") {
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
    match &parse_one("a::b::c") {
        Expr::Path { segments, args, .. } => {
            assert_eq!(*segments, vec!["a".to_string(), "b".to_string(), "c".to_string()]);
            assert!(args.is_none());
        }
        other => panic!("expected Path, got {:?}", other),
    }
}

#[test]
fn parses_four_segment_path() {
    match &parse_one("a::b::c::d") {
        Expr::Path { segments, .. } => assert_eq!(segments.len(), 4),
        other => panic!("expected Path, got {:?}", other),
    }
}

#[test]
fn parses_path_with_call_args() {
    match &parse_one("a::b::c(1, 2)") {
        Expr::Path { segments, args, .. } => {
            assert_eq!(segments.len(), 3);
            assert_eq!(args.as_ref().expect("args").len(), 2);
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
    match &parse_one("a::B") {
        Expr::Qualified(_, _) => {}
        other => panic!("expected Qualified, got {:?}", other),
    }
    match &parse_one("T::m(1)") {
        Expr::StaticCall(_, _, _) => {}
        other => panic!("expected StaticCall, got {:?}", other),
    }
}

#[test]
fn call_on_path_errors_without_a_claiming_hook() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(ResolveHook)).unwrap();
    let e = i.eval("sitter::guitar::formations(1)").unwrap_err().to_string();
    assert!(e.contains("call-on-path"));
}

struct CratePathHook;

impl InterpreterHook for CratePathHook {
    fn name(&self) -> &str { "crate_path_hook" }

    fn call_path(&self, _i: &mut Interpreter, segments: &[&str], args: &[Value], _depth: u32)
        -> Option<Result<Value, String>>
    {
        if segments.first() != Some(&"crate") {
            return None;
        }
        Some(Ok(Value::Str(format!("{}/{}", segments.join("::"), args.len()))))
    }
}

fn crate_interp() -> Interpreter {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(CratePathHook)).unwrap();
    i
}

fn dispatched(i: &mut Interpreter, src: &str) -> String {
    match i.eval(src).unwrap() {
        Value::Str(s) => s,
        other => panic!("expected the hook's Str, got {other:?}"),
    }
}

#[test]
fn crate_path_call_reaches_the_hook() {
    let mut i = crate_interp();
    assert_eq!(dispatched(&mut i, "crate::glam::Vec3::splat(2)"), "crate::glam::Vec3::splat/1");
}

#[test]
fn crate_path_call_works_at_top_level_in_a_let() {
    let mut i = crate_interp();
    i.exec("let v = crate::glam::Vec3::splat(2)").unwrap();
    assert_eq!(dispatched(&mut i, "v"), "crate::glam::Vec3::splat/1");
}

#[test]
fn use_binds_the_type_name_for_static_calls() {
    let mut i = crate_interp();
    i.exec("use crate::glam::Vec3").unwrap();
    assert_eq!(dispatched(&mut i, "Vec3::splat(2)"), "crate::glam::Vec3::splat/1");
}

#[test]
fn use_binds_the_crate_name_for_longer_paths() {
    let mut i = crate_interp();
    i.exec("use crate::glam").unwrap();
    assert_eq!(dispatched(&mut i, "glam::Vec3::splat(2)"), "crate::glam::Vec3::splat/1");
}

#[test]
fn use_binds_a_bare_function_name() {
    let mut i = crate_interp();
    i.exec("use crate::libm::expm1").unwrap();
    assert_eq!(dispatched(&mut i, "expm1(2)"), "crate::libm::expm1/1");
}

#[test]
fn a_use_that_collides_with_a_builtin_is_refused_at_the_use_line() {
    let mut i = crate_interp();
    let e = i.exec("use crate::libm::sin").unwrap_err().to_string();
    assert!(e.contains("already"), "unexpected error: {e}");
    assert!(e.contains("cord::sin"), "the error must name what holds it: {e}");
    let v = i.eval("sin(0)").unwrap();
    assert!(matches!(v, Value::Number(n) if n.abs() < 1e-12), "the builtin is untouched: {v:?}");
}

#[test]
fn a_rename_resolves_the_collision_and_leaves_both_reachable() {
    let mut i = crate_interp();
    i.exec("use crate::libm::sin as lsin").unwrap();
    assert_eq!(dispatched(&mut i, "lsin(0)"), "crate::libm::sin/1");
    let v = i.eval("sin(0)").unwrap();
    assert!(matches!(v, Value::Number(n) if n.abs() < 1e-12), "the builtin still answers: {v:?}");
    assert_eq!(dispatched(&mut i, "crate::libm::sin(0)"), "crate::libm::sin/1");
}

#[test]
fn cord_addresses_a_builtin_explicitly() {
    let mut i = crate_interp();
    let v = i.eval("cord::sqrt(16)").unwrap();
    assert!(matches!(v, Value::Number(n) if (n - 4.0).abs() < 1e-12), "{v:?}");
    let c = i.eval("cord::pi").unwrap();
    assert!(matches!(c, Value::Number(n) if (n - std::f64::consts::PI).abs() < 1e-12), "{c:?}");
    let e = i.eval("cord::nope(1)").unwrap_err().to_string();
    assert!(e.contains("cord::nope"), "unexpected error: {e}");
}

#[test]
fn a_non_colliding_use_needs_no_rename() {
    let mut i = crate_interp();
    i.exec("use crate::libm::expm1").unwrap();
    assert_eq!(dispatched(&mut i, "expm1(1)"), "crate::libm::expm1/1");
}

#[test]
fn a_hook_can_reserve_its_own_names() {
    struct Reserving;
    impl InterpreterHook for Reserving {
        fn name(&self) -> &str { "reserving_hook" }
        fn provides(&self) -> &[&str] { &["plot"] }
    }
    let mut i = crate_interp();
    i.register_hook(Rc::new(Reserving)).unwrap();
    let e = i.exec("use crate::plotters::plot").unwrap_err().to_string();
    assert!(e.contains("reserving_hook"), "the error must name the holder: {e}");
    i.exec("use crate::plotters::plot as cplot").unwrap();
    assert_eq!(dispatched(&mut i, "cplot(1)"), "crate::plotters::plot/1");
}

#[test]
fn a_user_static_method_is_not_shadowed_by_a_use() {
    let mut i = crate_interp();
    i.exec("impl Vec3 {\n    fn splat(n) {\n        return 7\n    }\n}").unwrap();
    i.exec("use crate::glam::Vec3").unwrap();
    let v = i.eval("Vec3::splat(2)").unwrap();
    assert!(matches!(v, Value::Number(n) if n == 7.0), "user impl should win: {v:?}");
}

#[test]
fn an_unbound_static_call_still_errors() {
    let mut i = crate_interp();
    let e = i.eval("Rng::from_entropy()").unwrap_err().to_string();
    assert!(e.contains("no static method"), "unexpected error: {e}");
}

#[test]
fn use_crate_never_touches_the_module_registry() {
    let mut i = crate_interp();
    i.add_module_path("crate", "/tmp/nonexistent-module-root");
    i.exec("use crate::glam").unwrap();
    assert_eq!(dispatched(&mut i, "glam::Vec3::splat(2)"), "crate::glam::Vec3::splat/1");
}
