use crate::interp::ast::{Expr, Op};
use crate::interp::value::Value;
use crate::interp::value_tower;
use crate::interp::Interpreter;

/// aggregate builtins.
pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    match name {
        "sum" | "avg" | "min" | "max" | "count" | "std_devp" | "std_devs" => {
            Some(call_aggregate(interp, name, args, depth))
        }
        _ => None,
    }
}

fn call_aggregate(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Result<Value, String> {
    let listed = match (name, args) {
        ("min" | "max", [_, _, ..]) => Some(Value::Array(args.iter().map(|a| interp.eval_expr(a, depth)).collect::<Result<_, _>>()?)),
        (_, [_]) => None,
        _ => return Err(format!("{}() expects 1 argument", name)),
    };
    let rounds = interp.on(crate::interp::enables::F64);
    let v = match listed {
        Some(listed) => std::borrow::Cow::Owned(listed),
        None => interp.evaluated(&args[0], depth)?,
    };
    if holds(&v, &|v| matches!(v, Value::Big(_) | Value::Spice(..))) && matches!(name, "sum" | "avg" | "min" | "max") {
        let vals = numeric_values(name, &v)?;
        return aggregate_values(interp, name, vals, depth);
    }
    if holds(&v, &|v| matches!(v, Value::Spice(..))) && matches!(name, "std_devp" | "std_devs") {
        return spread_in_one_unit(name, &v);
    }
    let nums = flatten_numbers(&v);
    if matches!(name, "sum" | "avg")
        && !rounds
        && let Some(total) = whole_total(&nums)
    {
        return match (name, nums.len()) {
            ("sum", _) => Ok(value_tower::whole_number(total)),
            (_, 0) => Err(crate::interp::errors::empty_range("avg")),
            (_, count) => Ok(Value::Number(total as f64 / count as f64)),
        };
    }
    aggregate(name, &nums)
}

fn whole_total(nums: &[f64]) -> Option<i128> {
    nums.iter().try_fold(0i128, |total, n| Some(total + value_tower::exact_integer(*n)?))
}

fn holds(v: &Value, wanted: &dyn Fn(&Value) -> bool) -> bool {
    match v {
        Value::Array(items) => items.iter().any(|item| holds(item, wanted)),
        other => wanted(other),
    }
}

fn collect_numeric(v: &Value, out: &mut Vec<Value>) {
    match v {
        Value::Number(_) | Value::Big(_) | Value::Spice(..) => out.push(v.clone()),
        Value::Array(items) => {
            for item in items {
                collect_numeric(item, out);
            }
        }
        Value::Str(s) => {
            if let Ok(n) = s.trim().parse::<f64>() {
                out.push(Value::Number(n));
            }
        }
        _ => {}
    }
}

fn numeric_values(name: &str, v: &Value) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    collect_numeric(v, &mut out);
    match out.is_empty() {
        true => Err(crate::interp::errors::empty_range(name)),
        false => Ok(out),
    }
}

fn aggregate_values(interp: &mut Interpreter, name: &str, vals: Vec<Value>, depth: u32) -> Result<Value, String> {
    match name {
        "sum" | "avg" => {
            let mut acc = vals[0].clone();
            for x in &vals[1..] {
                acc = interp.binop_values(&Op::Add, acc, x.clone(), depth)?;
            }
            if name == "sum" {
                Ok(acc)
            } else {
                let count = Value::Number(vals.len() as f64);
                interp.binop_values(&Op::Div, acc, count, depth)
            }
        }
        "min" | "max" => {
            let op = if name == "min" { Op::Lt } else { Op::Gt };
            let mut best = vals[0].clone();
            for x in &vals[1..] {
                if let Value::Bool(true) = interp.binop_values(&op, x.clone(), best.clone(), depth)? {
                    best = x.clone();
                }
            }
            Ok(best)
        }
        _ => unreachable!(),
    }
}

fn spread_in_one_unit(name: &str, v: &Value) -> Result<Value, String> {
    let vals = numeric_values(name, v)?;
    let mut unit = None;
    let mut magnitudes = Vec::with_capacity(vals.len());
    for x in &vals {
        let Value::Spice(mag, u) = x else {
            return Err(format!("{}() needs every value in the same unit", name));
        };
        if unit.get_or_insert(u) != &u {
            return Err(format!("{}() needs every value in the same unit", name));
        }
        magnitudes.push(mag.to_f64());
    }
    let spread = aggregate(name, &magnitudes)?;
    Ok(crate::interp::spice::retag_spice(spread, unit.cloned()))
}

pub(crate) fn flatten_numbers(v: &Value) -> Vec<f64> {
    let mut out = Vec::new();
    walk(v, &mut out);
    return out;

    fn walk(v: &Value, out: &mut Vec<f64>) {
        match v {
            Value::Number(n) => out.push(*n),
            Value::Big(n) => out.push(n.to_f64()),
            Value::Spice(mag, _) => out.push(mag.to_f64()),
            Value::Array(items) => {
                for item in items {
                    walk(item, out);
                }
            }
            Value::Str(s) => {
                if let Ok(n) = s.trim().parse::<f64>() {
                    out.push(n);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn aggregate(name: &str, nums: &[f64]) -> Result<Value, String> {
    match name {
        "sum" => Ok(Value::Number(nums.iter().sum())),
        "count" => Ok(Value::Number(nums.len() as f64)),
        "avg" => {
            if nums.is_empty() {
                return Err(crate::interp::errors::empty_range("avg"));
            }
            Ok(Value::Number(nums.iter().sum::<f64>() / nums.len() as f64))
        }
        "min" => nums.iter().copied().fold(None::<f64>, |acc, n| {
            Some(match acc { Some(a) => a.min(n), None => n })
        }).map(Value::Number).ok_or_else(|| crate::interp::errors::empty_range("min")),
        "max" => nums.iter().copied().fold(None::<f64>, |acc, n| {
            Some(match acc { Some(a) => a.max(n), None => n })
        }).map(Value::Number).ok_or_else(|| crate::interp::errors::empty_range("max")),
        "std_devp" | "std_devs" => {
            let n = nums.len();
            if n == 0 {
                return Err(crate::interp::errors::empty_range(name));
            }
            if name == "std_devs" && n < 2 {
                return Err("std_devs() needs at least 2 values".into());
            }
            let mean = nums.iter().sum::<f64>() / n as f64;
            let ss: f64 = nums.iter().map(|v| (v - mean).powi(2)).sum();
            let divisor = if name == "std_devp" { n as f64 } else { (n - 1) as f64 };
            Ok(Value::Number((ss / divisor).sqrt()))
        }
        _ => Err(format!("unknown aggregate '{}'", name)),
    }
}
