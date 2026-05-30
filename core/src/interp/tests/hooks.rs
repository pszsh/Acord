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

struct TokenSwapHook;

impl InterpreterHook for TokenSwapHook {
    fn name(&self) -> &str { "token_swap" }
    fn rewrite_tokens(&self, toks: &mut Vec<Token>) {
        for t in toks.iter_mut() {
            if let Token::Ident(s) = t {
                if s == "alpha" { *s = "pi".to_string(); }
            }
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
    let v = i.eval_expr_str("double(21)").unwrap();
    assert!(matches!(v, Value::Number(n) if n == 42.0));
}

#[test]
fn hook_try_call_overrides_hardcoded_builtin() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(SinOverrideHook)).unwrap();
    let v = i.eval_expr_str("sin(0)").unwrap();
    assert!(matches!(v, Value::Str(ref s) if s == "intercepted"));
}

#[test]
fn rewrite_tokens_swaps_identifiers_before_parse() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(TokenSwapHook)).unwrap();
    let v = i.eval_expr_str("alpha").unwrap();
    assert!(matches!(v, Value::Number(n) if (n - std::f64::consts::PI).abs() < 1e-12));
}

#[test]
fn hooks_introspection_lists_registered_hooks() {
    let mut i = Interpreter::new();
    i.register_hook(Rc::new(DoubleHook)).unwrap();
    i.register_hook(Rc::new(SinOverrideHook)).unwrap();
    let v = i.eval_expr_str("hooks()").unwrap();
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
