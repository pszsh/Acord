use std::rc::Rc;

use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

struct DoubleHook;

impl InterpreterHook for DoubleHook {
    fn name(&self) -> &str { "double_hook" }
    fn try_call(&self, i: &mut Interpreter, name: &str, args: &[Expr], depth: u32)
        -> Option<Result<Value, String>>
    {
        if name != "double" { return None; }
        if args.len() != 1 { return Some(Err("double() expects 1 arg".into())); }
        let v = match i.eval_expr(&args[0], depth) {
            Ok(v) => v,
            Err(e) => return Some(Err(e)),
        };
        match v {
            Value::Number(n) => Some(Ok(Value::Number(n * 2.0))),
            _ => Some(Err("double() expects a number".into())),
        }
    }
}

struct SinOverrideHook;

impl InterpreterHook for SinOverrideHook {
    fn name(&self) -> &str { "sin_override" }
    fn try_call(&self, _i: &mut Interpreter, name: &str, _args: &[Expr], _depth: u32)
        -> Option<Result<Value, String>>
    {
        if name == "sin" { Some(Ok(Value::Str("intercepted".into()))) } else { None }
    }
}

struct DeclinedSinHook;

impl InterpreterHook for DeclinedSinHook {
    fn name(&self) -> &str { "declined_sin" }
    fn try_call(&self, _i: &mut Interpreter, name: &str, _args: &[Expr], _depth: u32)
        -> Option<Result<Value, String>>
    {
        if name == "sin" { Some(Ok(Value::Str("intercepted".into()))) } else { None }
    }
    fn takes_call(&self, name: &str) -> bool { name != "sin" }
}

struct TokenSwapHook;

impl InterpreterHook for TokenSwapHook {
    fn name(&self) -> &str { "token_swap" }
    fn rewrite_tokens(&self, toks: &mut Vec<Token>) {
        for t in toks.iter_mut() {
            if let TokenKind::Ident(s) = &mut t.kind
                && s == "alpha" { *s = "pi".to_string(); }
        }
    }
}

struct OrderedHook { id: &'static str, prio: i32 }

impl InterpreterHook for OrderedHook {
    fn name(&self) -> &str { self.id }
    fn priority(&self) -> i32 { self.prio }
}

#[test]
fn hook_try_call_dispatches_before_undefined() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(DoubleHook)).unwrap();
    let v = i.eval("double(21)").unwrap();
    assert!(matches!(v, Value::Number(n) if n == 42.0));
}

#[test]
fn hook_try_call_overrides_hardcoded_builtin() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(SinOverrideHook)).unwrap();
    let v = i.eval("sin(0)").unwrap();
    assert!(matches!(v, Value::Str(ref s) if s == "intercepted"));
}

#[test]
fn rewrite_tokens_swaps_identifiers_before_parse() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(TokenSwapHook)).unwrap();
    let v = i.eval("alpha").unwrap();
    assert!(matches!(v, Value::Number(n) if (n - std::f64::consts::PI).abs() < 1e-12));
}

#[test]
fn hooks_introspection_lists_registered_hooks() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(DoubleHook)).unwrap();
    i.register_hook(Rc::new(SinOverrideHook)).unwrap();
    let v = i.eval("hooks()").unwrap();
    let arr = match v { Value::Array(a) => a, _ => panic!("expected array") };
    assert_eq!(arr.len(), 2);
}

#[test]
fn register_hook_rejects_duplicate_name() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(DoubleHook)).unwrap();
    let result = i.register_hook(Rc::new(DoubleHook));
    assert!(result.is_err());
}

#[test]
fn priority_resolves_higher_first() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(OrderedHook { id: "low", prio: 0 })).unwrap();
    i.register_hook(Rc::new(OrderedHook { id: "high", prio: 10 })).unwrap();
    i.register_hook(Rc::new(OrderedHook { id: "mid", prio: 5 })).unwrap();
    let names: Vec<String> = i.list_hooks().into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, vec!["high".to_string(), "mid".to_string(), "low".to_string()]);
}

#[test]
fn provide_and_shared_round_trip_typed_state() {
    use std::cell::RefCell;
    let i = Interpreter::new();
    let payload: Rc<RefCell<Vec<i32>>> = Rc::new(RefCell::new(vec![1, 2, 3]));
    i.provide(payload.clone());
    let got: Rc<RefCell<Vec<i32>>> = i.shared().expect("shared state missing");
    assert_eq!(*got.borrow(), vec![1, 2, 3]);
}

#[test]
fn shared_returns_none_for_unprovided_type() {
    let i = Interpreter::new();
    let got: Option<Rc<u64>> = i.shared();
    assert!(got.is_none());
}

fn sin_of_zero(hook: Rc<dyn InterpreterHook>) -> Result<String, String> {
    let mut i = Interpreter::new();
    i.register_hook(hook).unwrap();
    i.eval("sin(0)").map(|v| v.display()).map_err(|e| e.to_string())
}

#[test]
fn a_hook_is_asked_only_for_the_calls_it_takes() {
    assert_eq!(
        (sin_of_zero(Rc::new(SinOverrideHook)), sin_of_zero(Rc::new(DeclinedSinHook))),
        (Ok("intercepted".to_string()), Ok("0".to_string())),
    );
}

#[test]
fn a_name_reaches_the_builtin_only_when_nothing_takes_it_first() {
    let plain = Interpreter::new();
    let mut hooked = Interpreter::new();
    hooked.register_hook(Rc::new(SinOverrideHook)).unwrap();
    let mut declined = Interpreter::new();
    declined.register_hook(Rc::new(DeclinedSinHook)).unwrap();
    let mut custom = Interpreter::new();
    custom.register_builtin("map", |_, _| Ok(Value::Void));
    let mut defined = Interpreter::new();
    defined.exec("fn map(xs, f) {\n    return xs\n}").unwrap();
    let mut solved = Interpreter::new();
    solved.exec("fn square(x) {\n    return x * x\n}\nlet map = solve!(x, square)").unwrap();
    let mut aliased = Interpreter::new();
    aliased.add_crate_alias("map", vec!["crate".to_string(), "lists".to_string(), "map".to_string()]);
    assert_eq!(
        [
            plain.reaches_builtin("map"),
            declined.reaches_builtin("sin"),
            hooked.reaches_builtin("sin"),
            custom.reaches_builtin("map"),
            defined.reaches_builtin("map"),
            solved.reaches_builtin("map"),
            aliased.reaches_builtin("map"),
        ],
        [true, true, false, false, false, false, false],
    );
}

struct FirstOf { id: &'static str, ahead_of: &'static [&'static str] }

impl InterpreterHook for FirstOf {
    fn name(&self) -> &str { self.id }
    fn before(&self) -> &'static [&'static str] { self.ahead_of }
}

#[test]
fn a_hook_whose_order_closes_a_cycle_is_refused_and_left_out_and_one_that_does_not_is_kept() {
    let registered = |ahead_of: &'static [&'static str]| {
        let mut i = Interpreter::new();
        i.register_hook(Rc::new(FirstOf { id: "a", ahead_of: &["b"] })).expect("the first hook registers");
        let second = i.register_hook(Rc::new(FirstOf { id: "b", ahead_of }));
        (second, i.list_hooks().into_iter().map(|(n, _)| n).collect::<Vec<_>>())
    };
    let named = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    assert_eq!(
        [registered(&[]), registered(&["a"])],
        [(Ok(()), named(&["a", "b"])), (Err("hook ordering has a cycle".to_string()), named(&["a"]))],
    );
}

#[test]
fn an_error_that_begins_with_nul_is_raised_and_only_a_return_returns() {
    let ran = |message: &'static str| {
        let mut i = Interpreter::new();
        i.register_builtin("boom", move |_, _| Err(message.to_string()));
        i.exec("fn f(x) {\n    let y = boom(x)\n    return 7\n}").expect("the program runs");
        i.eval("f(1)").map(|v| v.display()).map_err(|e| e.to_string())
    };
    assert_eq!([ran("boom"), ran("\0boom")], [Err("boom".to_string()), Err("\0boom".to_string())]);
}

struct Claims { consumes: bool }

impl InterpreterHook for Claims {
    fn name(&self) -> &str { "claims" }
    fn try_parse_stmt(&self, p: &mut Parser) -> Option<Result<Stmt, String>> {
        if self.consumes {
            p.advance();
        }
        Some(Ok(Stmt::ExprStmt(Expr::Num(7.0))))
    }
}

#[test]
fn a_hook_that_parses_a_statement_from_no_tokens_is_refused_and_one_that_reads_a_token_is_kept() {
    let ran = |consumes: bool| {
        let mut i = Interpreter::new();
        i.register_hook(Rc::new(Claims { consumes })).expect("the hook registers");
        i.exec("1").map(|v| v.map(|v| v.display())).map_err(|e| e.to_string())
    };
    assert_eq!([ran(true), ran(false)], [Ok(Some("7".to_string())), Err("hook 'claims' parsed a statement from no tokens".to_string())]);
}
