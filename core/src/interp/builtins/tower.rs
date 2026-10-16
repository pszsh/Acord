use std::str::FromStr;

use dashu::float::DBig;
use dashu::integer::IBig;
use dashu::rational::RBig;

use crate::interp::ast::Expr;
use crate::interp::value::{type_name, Num, Value};
use crate::interp::Interpreter;

pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    if !matches!(name, "big" | "rational" | "real" | "complex") {
        return None;
    }
    if !interp.on(crate::interp::enables::BIGNUM) {
        return Some(Err(format!(
            "{}() needs the number tower — add `enable bignum` (or `enable complex`) first",
            name
        )));
    }
    match name {
        "big" => Some(call_big(interp, args, depth)),
        "rational" => Some(call_rational(interp, args, depth)),
        "real" => Some(call_real(interp, args, depth)),
        "complex" => Some(call_complex(interp, args, depth)),
        _ => None,
    }
}

fn as_ibig(v: Value, who: &str) -> Result<IBig, String> {
    match v {
        Value::Number(n) if n.fract() == 0.0 && n.is_finite() => {
            IBig::try_from(n).map_err(|_| format!("{}(): {} is not an integer", who, n))
        }
        Value::Str(s) => {
            IBig::from_str(s.trim()).map_err(|_| format!("{}(): '{}' is not an integer", who, s))
        }
        Value::Big(Num::Int(i)) => Ok(i),
        other => Err(format!("{}() expects an integer, got {}", who, type_name(&other))),
    }
}

fn as_dbig(v: Value, who: &str) -> Result<DBig, String> {
    match v {
        Value::Number(n) => crate::interp::value_tower::f64_to_dbig(n),
        Value::Str(s) => DBig::from_str(s.trim())
            .map(crate::interp::value_tower::at_prec)
            .map_err(|_| format!("{}(): '{}' is not a number", who, s)),
        Value::Big(Num::Int(i)) => Ok(crate::interp::value_tower::at_prec(DBig::from(i))),
        Value::Big(Num::Ratio(_)) | Value::Big(Num::Real(_)) => {
            crate::interp::value_tower::value_to_dbig(&v)
        }
        other => Err(format!("{}() expects a real number, got {}", who, type_name(&other))),
    }
}

fn call_big(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 1 {
        return Err("big() expects 1 argument".into());
    }
    let v = interp.eval_expr(&args[0], depth)?;
    Ok(Value::Big(Num::Int(as_ibig(v, "big")?)))
}

fn call_rational(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 {
        return Err("rational() expects 2 arguments (numerator, denominator)".into());
    }
    let n = as_ibig(interp.eval_expr(&args[0], depth)?, "rational")?;
    let d = as_ibig(interp.eval_expr(&args[1], depth)?, "rational")?;
    if d == IBig::ZERO {
        return Err("rational(): denominator is zero".into());
    }
    Ok(Value::Big(Num::Ratio(RBig::from(n) / RBig::from(d))))
}

fn call_real(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 1 {
        return Err("real() expects 1 argument".into());
    }
    let v = interp.eval_expr(&args[0], depth)?;
    Ok(Value::Big(Num::Real(as_dbig(v, "real")?)))
}

fn call_complex(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 {
        return Err("complex() expects 2 arguments (real, imaginary)".into());
    }
    let re = interp.eval_expr(&args[0], depth)?;
    let im = interp.eval_expr(&args[1], depth)?;
    crate::interp::value_tower::make_complex(re, im)
}
