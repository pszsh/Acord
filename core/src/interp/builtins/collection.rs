use crate::interp::ast::Expr;
use crate::interp::value::Value;
use crate::interp::Interpreter;

const MAX_RANGE: usize = 1_000_000;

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
    let v = interp.eval_expr(&args[0], depth)?;
    match v {
        Value::Str(s) => Ok(Value::Number(s.len() as f64)),
        Value::Array(a) => Ok(Value::Number(a.len() as f64)),
        _ => Err("len() expects a string or array".into()),
    }
}

fn call_range(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 {
        return Err("range() expects 2 arguments".into());
    }
    let start = match interp.eval_expr(&args[0], depth)? {
        Value::Number(n) => n as i64,
        _ => return Err("range() expects numbers".into()),
    };
    let end = match interp.eval_expr(&args[1], depth)? {
        Value::Number(n) => n as i64,
        _ => return Err("range() expects numbers".into()),
    };
    let items: Vec<Value> = (start..end).map(|n| Value::Number(n as f64)).collect();
    if items.len() > MAX_RANGE {
        return Err(format!("range too large ({} elements)", items.len()));
    }
    Ok(Value::Array(items))
}

fn call_push(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 {
        return Err("push() expects 2 arguments (array, value)".into());
    }
    let target = interp.eval_expr(&args[0], depth)?;
    let val = interp.eval_expr(&args[1], depth)?;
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
