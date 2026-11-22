use std::cmp::Ordering;

use crate::interp::ast::Expr;
use crate::interp::value::{scalar_of, Num, Value};
use crate::interp::value_tower::compare_values;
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
    sorted(interp.eval_expr(&args[0], depth)?)
}

pub(crate) fn sorted(arr_val: Value) -> Result<Value, String> {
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
    let order = order_of(&keys, "sort_by")?;
    let mut keyed: Vec<(Value, Value)> = keys.into_iter().zip(items).collect();
    keyed.sort_by(|(a, _), (b, _)| order(a, b));
    Ok(keyed.into_iter().map(|(_, item)| item).collect())
}

pub(crate) fn sort_values(items: &mut [Value]) -> Result<(), String> {
    let order = order_of(items, "sort")?;
    items.sort_by(order);
    Ok(())
}

type Order = fn(&Value, &Value) -> Ordering;

fn order_of(items: &[Value], name: &str) -> Result<Order, String> {
    if let Some(Value::Spice(_, unit)) = items.iter().find(|v| matches!(v, Value::Spice(..))) {
        if !items.iter().all(|v| matches!(v, Value::Spice(_, u) if u == unit)) {
            return Err(format!("{}() needs every value in the same unit", name));
        }
        return Ok(by_magnitude);
    }
    let all_numeric = items.iter().all(|v| match v {
        Value::Number(_) | Value::Big(_) => true,
        Value::Array(a) if a.len() == 2 => matches!(&a[0], Value::Number(_) | Value::Big(_)),
        _ => false,
    });
    if !all_numeric {
        return Ok(by_display);
    }
    if items.iter().any(|v| matches!(v, Value::Big(Num::Complex(_, _)))) {
        return Err("cannot sort complex numbers".into());
    }
    match items.iter().any(|v| matches!(v, Value::Big(_))) {
        true => Ok(by_exact_value),
        false => Ok(by_float),
    }
}

fn by_display(a: &Value, b: &Value) -> Ordering {
    a.display().cmp(&b.display())
}

fn by_float(a: &Value, b: &Value) -> Ordering {
    let (x, y) = (scalar_of(a), scalar_of(b));
    x.is_nan().cmp(&y.is_nan()).then(x.total_cmp(&y))
}

fn by_exact_value(a: &Value, b: &Value) -> Ordering {
    compare_values(a, b).unwrap_or_else(|| scalar_of(a).is_nan().cmp(&scalar_of(b).is_nan()))
}

fn by_magnitude(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Spice(x, _), Value::Spice(y, _)) => by_exact_value(&x.value(), &y.value()),
        _ => unreachable!("order_of chose by_magnitude for quantities only"),
    }
}
