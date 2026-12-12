use crate::interp::ast::Expr;
use crate::interp::value::{Mag, Num, Value};
use crate::interp::value_tower::complex_len;
use crate::interp::Interpreter;

/// container builtins.
pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    match name {
        "len" => Some(call_len(interp, args, depth)),
        "range" => Some(call_range(interp, args, depth)),
        "push" => Some(call_push(interp, args, depth)),
        _ => None,
    }
}

fn call_len(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 1 {
        return Err("len() expects 1 argument".into());
    }
    match interp.evaluated(&args[0], depth)?.as_ref() {
        Value::Str(s) => Ok(Value::Number(s.chars().count() as f64)),
        Value::Array(a) => Ok(Value::Number(a.len() as f64)),
        Value::Big(Num::Complex(re, im)) | Value::Spice(Mag::Exact(Num::Complex(re, im)), _) => {
            Ok(Value::Number(complex_len(re, im).unwrap_or(1) as f64))
        }
        _ => Err("len() expects a string, array, or complex number".into()),
    }
}

fn call_range(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 {
        return Err("range() expects 2 arguments".into());
    }
    let start = range_bound(interp.eval_expr(&args[0], depth)?)?;
    let end = range_bound(interp.eval_expr(&args[1], depth)?)?;
    interp.check_range(start, end)?;
    Ok(Value::Array((start..end).map(|n| Value::Number(n as f64)).collect()))
}

fn range_bound(v: Value) -> Result<i64, String> {
    match v {
        Value::Number(n) if n.fract() == 0.0 => Ok(n as i64),
        Value::Number(_) => Err(crate::interp::errors::range_bound_not_whole(&v.display())),
        _ => Err(crate::interp::errors::range_expects_numbers()),
    }
}

fn call_push(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 {
        return Err("push() expects 2 arguments (array, value)".into());
    }
    let target = interp.eval_expr(&args[0], depth)?;
    let val = interp.eval_expr(&args[1], depth)?;
    pushed(target, val)
}

pub(crate) fn pushed(target: Value, val: Value) -> Result<Value, String> {
    match target {
        Value::Array(mut a) => { a.push(val); Ok(Value::Array(a)) }
        Value::Ring(r) => {
            let run = match val {
                Value::Array(items) => items,
                Value::Void => Vec::new(),
                other => vec![other],
            };
            r.borrow_mut().push_run(&run)?;
            Ok(Value::Ring(r))
        }
        _ => Err("push() expects an array or a ring as first argument".into()),
    }
}
