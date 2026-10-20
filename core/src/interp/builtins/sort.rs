use crate::interp::ast::Expr;
use crate::interp::value::{scalar_of, values_equal, Value};
use crate::interp::Interpreter;

use super::helpers::fn_arg;

/// sort builtins.
pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    match name {
        "sort" => Some(call_sort(interp, args, depth)),
        "sort_by" => Some(call_sort_by(interp, args, depth)),
        _ => None,
    }
}

fn call_sort(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 1 { return Err("sort() expects 1 argument".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let mut items = match arr_val {
        Value::Array(a) => a,
        _ => return Err("sort() expects an array".into()),
    };
    sort_values(&mut items)?;
    Ok(Value::Array(items))
}

fn call_sort_by(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("sort_by() expects 2 arguments (array, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let f = fn_arg(interp, &args[1], "sort_by", "second", depth)?;
    let items = match arr_val {
        Value::Array(a) => a,
        _ => return Err("sort_by() first argument must be an array".into()),
    };
    let mut keys: Vec<Value> = Vec::with_capacity(items.len());
    for v in &items {
        keys.push(interp.apply_fn(&f, vec![v.clone()], depth)?);
    }
    sorted_by_keys(items, keys).map(Value::Array)
}

pub fn sorted_by_keys(items: Vec<Value>, keys: Vec<Value>) -> Result<Vec<Value>, String> {
    let mut keyed: Vec<(Value, Value)> = keys.into_iter().zip(items).collect();
    let mut keys: Vec<Value> = keyed.iter().map(|(k, _)| k.clone()).collect();
    sort_values(&mut keys)?;
    let mut out: Vec<Value> = Vec::with_capacity(keyed.len());
    for k in keys {
        let pos = keyed.iter().position(|(kk, _)| values_equal(kk, &k));
        if let Some(p) = pos {
            let (_, v) = keyed.remove(p);
            out.push(v);
        }
    }
    Ok(out)
}

pub(crate) fn sort_values(items: &mut [Value]) -> Result<(), String> {
    let all_numeric = items.iter().all(|v| match v {
        Value::Number(_) | Value::Big(_) => true,
        Value::Array(a) if a.len() == 2 => matches!(&a[0], Value::Number(_) | Value::Big(_)),
        _ => false,
    });
    if !all_numeric {
        items.sort_by_key(|a| a.display());
        return Ok(());
    }
    if items.iter().any(|v| matches!(v, Value::Big(_))) {
        for v in items.iter() {
            if matches!(v, Value::Big(crate::interp::value::Num::Complex(_, _))) {
                return Err("cannot sort complex numbers".into());
            }
        }
        items.sort_by(|a, b| {
            crate::interp::value_tower::compare_values(a, b).unwrap_or_else(|| scalar_of(a).is_nan().cmp(&scalar_of(b).is_nan()))
        });
    } else {
        items.sort_by(|a, b| {
            let (x, y) = (scalar_of(a), scalar_of(b));
            x.is_nan().cmp(&y.is_nan()).then(x.total_cmp(&y))
        });
    }
    Ok(())
}
