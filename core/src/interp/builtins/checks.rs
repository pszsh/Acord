use crate::interp::ast::{Expr, Op};
use crate::interp::unparse;
use crate::interp::value::Value;
use crate::interp::Interpreter;

pub(crate) fn try_call(interp: &mut Interpreter, name: &str, args: &[Expr], depth: u32) -> Option<Result<Value, String>> {
    match name {
        "panic" => Some(call_panic(interp, args, depth)),
        "assert" => Some(call_assert(interp, args, depth)),
        "assert_eq" => Some(call_assert_eq(interp, args, depth)),
        _ => None,
    }
}

fn message(interp: &mut Interpreter, e: &Expr, depth: u32) -> Result<String, String> {
    Ok(interp.eval_expr(e, depth)?.display())
}

fn call_panic(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    match args {
        [] => Err("explicit panic".to_string()),
        [said] => Err(message(interp, said, depth)?),
        _ => Err("panic!() takes one message".to_string()),
    }
}

fn call_assert(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    let (cond, said) = match args {
        [cond] => (cond, None),
        [cond, said] => (cond, Some(said)),
        _ => return Err("assert!() takes a condition and an optional message".to_string()),
    };
    if interp.eval_expr(cond, depth)?.truthy() {
        return Ok(Value::Void);
    }
    match said {
        Some(said) => Err(message(interp, said, depth)?),
        None => Err(format!("assertion failed: {}", unparse::expr(cond)?)),
    }
}

fn call_assert_eq(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    let (left, right, said) = match args {
        [left, right] => (left, right, None),
        [left, right, said] => (left, right, Some(said)),
        _ => return Err("assert_eq!() takes two values and an optional message".to_string()),
    };
    let left = interp.eval_expr(left, depth)?;
    let right = interp.eval_expr(right, depth)?;
    if interp.binop_values(&Op::Eq, left.clone(), right.clone(), depth)?.truthy() {
        return Ok(Value::Void);
    }
    let head = match said {
        Some(said) => message(interp, said, depth)?,
        None => "assertion `left == right` failed".to_string(),
    };
    Err(format!("{head} (left: {}, right: {})", shown(&left), shown(&right)))
}

fn shown(v: &Value) -> String {
    match v {
        Value::Str(s) => format!("{s:?}"),
        other => other.display(),
    }
}
