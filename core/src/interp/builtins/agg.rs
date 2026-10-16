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
    if args.len() != 1 {
        return Err(format!("{}() expects 1 argument", name));
    }
    let v = interp.eval_expr(&args[0], depth)?;
    if contains_big(&v) && matches!(name, "sum" | "avg" | "min" | "max") {
        return aggregate_tower(name, &v);
    }
    let nums = flatten_numbers(&v);
    if matches!(name, "sum" | "avg")
        && !interp.on(crate::interp::enables::F64)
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

fn contains_big(v: &Value) -> bool {
    match v {
        Value::Big(_) => true,
        Value::Array(items) => items.iter().any(contains_big),
        _ => false,
    }
}

fn collect_numeric(v: &Value, out: &mut Vec<Value>) {
    match v {
        Value::Number(_) | Value::Big(_) => out.push(v.clone()),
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

fn aggregate_tower(name: &str, v: &Value) -> Result<Value, String> {
    let vals = {
        let mut out = Vec::new();
        collect_numeric(v, &mut out);
        out
    };
    if vals.is_empty() {
        return Err(crate::interp::errors::empty_range(name));
    }
    match name {
        "sum" | "avg" => {
            let mut acc = vals[0].clone();
            for x in &vals[1..] {
                acc = value_tower::eval_binop_tower(Op::Add, &acc, x)?;
            }
            if name == "sum" {
                Ok(acc)
            } else {
                let count = Value::Number(vals.len() as f64);
                value_tower::eval_binop_tower(Op::Div, &acc, &count)
            }
        }
        "min" | "max" => {
            let op = if name == "min" { Op::Lt } else { Op::Gt };
            let mut best = vals[0].clone();
            for x in &vals[1..] {
                if let Value::Bool(true) = value_tower::eval_binop_tower(op, x, &best)? {
                    best = x.clone();
                }
            }
            Ok(best)
        }
        _ => unreachable!(),
    }
}

pub(crate) fn flatten_numbers(v: &Value) -> Vec<f64> {
    let mut out = Vec::new();
    walk(v, &mut out);
    return out;

    fn walk(v: &Value, out: &mut Vec<f64>) {
        match v {
            Value::Number(n) => out.push(*n),
            Value::Big(n) => out.push(n.to_f64()),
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
