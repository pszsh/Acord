use crate::interp::ast::Expr;
use crate::interp::value::{values_equal, Value};
use crate::interp::Interpreter;

use super::helpers::expect_usize;

/// iterator builtins.
pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    match name {
        "iter" => Some(call_iter(interp, args, depth)),
        "take" => Some(call_take(interp, args, depth)),
        "skip" | "drop" => Some(call_skip(interp, name, args, depth)),
        "chunk" => Some(call_chunk(interp, args, depth)),
        "window" => Some(call_window(interp, args, depth)),
        "zip" => Some(call_zip(interp, args, depth)),
        "flatten" => Some(call_flatten(interp, args, depth)),
        "distinct" | "unique" => Some(call_distinct(interp, name, args, depth)),
        "delta" => Some(call_delta(interp, args, depth)),
        _ => None,
    }
}

fn call_iter(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 1 { return Err("iter() expects 1 argument (array or ring)".into()); }
    match interp.eval_expr(&args[0], depth)? {
        Value::Array(a) => Ok(Value::Array(a)),
        Value::Ring(r) => Ok(Value::Array(r.borrow().snapshot())),
        other => Err(format!(
            "iter() expects an array or a ring, got {}",
            crate::interp::value::type_name(&other)
        )),
    }
}

fn call_take(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("take() expects 2 arguments (array, n)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let n_val = interp.eval_expr(&args[1], depth)?;
    let n = expect_usize(&n_val, "take(): n")?;
    let items = match arr_val {
        Value::Array(a) => a,
        _ => return Err("take() first argument must be an array".into()),
    };
    Ok(Value::Array(items.into_iter().take(n).collect()))
}

fn call_skip(interp: &mut Interpreter, name: &str, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err(format!("{}() expects 2 arguments (array, n)", name)); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let n_val = interp.eval_expr(&args[1], depth)?;
    let n = expect_usize(&n_val, &format!("{}(): n", name))?;
    let items = match arr_val {
        Value::Array(a) => a,
        _ => return Err(format!("{}() first argument must be an array", name)),
    };
    Ok(Value::Array(items.into_iter().skip(n).collect()))
}

fn call_chunk(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("chunk() expects 2 arguments (array, n)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let n_val = interp.eval_expr(&args[1], depth)?;
    let n = expect_usize(&n_val, "chunk(): n")?;
    if n == 0 { return Err("chunk(): n must be > 0".into()); }
    let items = match arr_val {
        Value::Array(a) => a,
        _ => return Err("chunk() first argument must be an array".into()),
    };
    let chunks: Vec<Value> = items.chunks(n).map(|c| Value::Array(c.to_vec())).collect();
    Ok(Value::Array(chunks))
}

fn call_window(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("window() expects 2 arguments (array, n)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let n_val = interp.eval_expr(&args[1], depth)?;
    let n = expect_usize(&n_val, "window(): n")?;
    if n == 0 { return Err("window(): n must be > 0".into()); }
    let items = match arr_val {
        Value::Array(a) => a,
        _ => return Err("window() first argument must be an array".into()),
    };
    if items.len() < n {
        return Ok(Value::Array(Vec::new()));
    }
    let windows: Vec<Value> = (0..=items.len() - n)
        .map(|i| Value::Array(items[i..i + n].to_vec()))
        .collect();
    Ok(Value::Array(windows))
}

fn call_zip(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("zip() expects 2 arguments (array, array)".into()); }
    let a = interp.eval_expr(&args[0], depth)?;
    let b = interp.eval_expr(&args[1], depth)?;
    let (left, right) = match (a, b) {
        (Value::Array(l), Value::Array(r)) => (l, r),
        _ => return Err("zip() expects two arrays".into()),
    };
    let pairs: Vec<Value> = left.into_iter().enumerate()
        .map(|(i, l)| {
            let r = right.get(i).cloned().unwrap_or(Value::Void);
            Value::Array(vec![l, r])
        })
        .collect();
    Ok(Value::Array(pairs))
}

fn call_flatten(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 1 { return Err("flatten() expects 1 argument".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let items = match arr_val {
        Value::Array(a) => a,
        _ => return Err("flatten() expects an array".into()),
    };
    let mut out = Vec::new();
    for v in items {
        match v {
            Value::Array(inner) => out.extend(inner),
            other => out.push(other),
        }
    }
    Ok(Value::Array(out))
}

fn call_distinct(interp: &mut Interpreter, name: &str, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 1 { return Err(format!("{}() expects 1 argument", name)); }
    distinct_of(name, interp.eval_expr(&args[0], depth)?)
}

pub(crate) fn distinct_of(name: &str, arr_val: Value) -> Result<Value, String> {
    let items = match arr_val {
        Value::Array(a) => a,
        _ => return Err(format!("{}() expects an array", name)),
    };
    let mut out: Vec<Value> = Vec::new();
    for v in items {
        if !out.iter().any(|seen| values_equal(seen, &v)) {
            out.push(v);
        }
    }
    Ok(Value::Array(out))
}

fn call_delta(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 1 { return Err("delta() expects 1 argument".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let items = match arr_val {
        Value::Array(a) => a,
        _ => return Err("delta() expects an array".into()),
    };
    let nums: Vec<f64> = items.iter().map(|v| match v {
        Value::Number(n) => Ok(*n),
        Value::Array(a) if a.len() == 2 => match &a[0] {
            Value::Number(n) => Ok(*n),
            _ => Err("delta(): non-numeric element"),
        },
        _ => Err("delta(): non-numeric element"),
    }).collect::<Result<_, _>>()?;
    let diffs: Vec<Value> = nums.windows(2)
        .map(|w| Value::Number(w[1] - w[0]))
        .collect();
    Ok(Value::Array(diffs))
}
