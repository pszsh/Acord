use crate::interp::ast::{Expr, Op};
use crate::interp::spice::{retag_spice, unwrap_spice};
use crate::interp::value::{type_name, Num, Value};
use crate::interp::value_tower::{
    self, num_abs, num_atan2, num_cbrt, num_ceil, num_floor, num_hypot, num_ln, num_round,
    num_sqrt, num_trig, value_to_num,
};
use crate::interp::Interpreter;

/// math builtins.
pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    match name {
        "sin" | "cos" | "tan" | "asin" | "acos" | "atan"
        | "sqrt" | "cbrt" | "abs" | "ln" => Some(call_transcendental(interp, name, args, depth)),
        "atan2" | "hypot" | "pow" | "log" | "copysign" | "fmod"
            => Some(call_binary(interp, name, args, depth)),
        "floor" | "ceil" | "round" => Some(call_rounding(interp, name, args, depth)),
        _ => None,
    }
}

fn call_transcendental(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Result<Value, String> {
    if args.len() != 1 {
        return Err(format!("{}() expects 1 argument", name));
    }
    let v = interp.eval_expr(&args[0], depth)?;
    let (raw, unit) = unwrap_spice(&v);
    if let Value::Big(n) = &raw {
        return match name {
            "sqrt" => Ok(Value::Big(num_sqrt(n))),
            "cbrt" => Ok(Value::Big(num_cbrt(n))),
            "abs" => Ok(retag_spice(num_abs(n)?, unit)),
            "ln" => Ok(Value::Big(num_ln(n)?)),
            "sin" | "cos" | "tan" | "asin" | "acos" | "atan" => Ok(Value::Big(num_trig(name, n)?)),
            _ => Err(format!("{}() does not support {} values yet", name, type_name(&raw))),
        };
    }
    let n = match raw {
        Value::Number(n) => n,
        _ => return Err(format!("{}() expects a number", name)),
    };
    if interp.on(crate::interp::enables::BIGNUM) && n < 0.0 && matches!(name, "sqrt" | "ln") {
        if unit.as_deref().is_some_and(|u| !u.is_empty()) {
            return Err(format!("cannot take {}() of a negative quantity with a unit", name));
        }
        let big = value_to_num(&Value::Number(n))?;
        return Ok(Value::Big(match name {
            "sqrt" => num_sqrt(&big),
            "ln" => num_ln(&big)?,
            _ => unreachable!(),
        }));
    }
    let result = match name {
        "sin" => n.sin(),
        "cos" => n.cos(),
        "tan" => n.tan(),
        "asin" => n.asin(),
        "acos" => n.acos(),
        "atan" => n.atan(),
        "sqrt" => n.sqrt(),
        "cbrt" => n.cbrt(),
        "abs" => n.abs(),
        "ln" => n.ln(),
        _ => unreachable!(),
    };
    Ok(retag_spice(Value::Number(result), unit))
}

fn call_binary(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Result<Value, String> {
    if args.is_empty() || args.len() > 2 {
        return Err(format!("{}() expects 1 or 2 arguments", name));
    }
    let v = interp.eval_expr(&args[0], depth)?;
    let (raw, unit) = unwrap_spice(&v);
    let second = if args.len() == 2 {
        Some(unwrap_spice(&interp.eval_expr(&args[1], depth)?).0)
    } else {
        None
    };
    if matches!(name, "atan2" | "hypot") && second.is_none() {
        let Value::Big(Num::Complex(re, im)) = &raw else {
            return Err(format!("{}() expects 2 arguments (or 1 complex number)", name));
        };
        return match name {
            "atan2" => value_tower::complex_angle(re, im),
            _ => Ok(retag_spice(value_tower::complex_magnitude(re, im)?, unit)),
        };
    }
    if matches!(&raw, Value::Big(_)) || matches!(&second, Some(Value::Big(_))) {
        return match (name, second) {
            ("pow", exp) => {
                let exp = exp.unwrap_or(Value::Number(2.0));
                interp.within_number_limit(Op::Pow, &raw, &exp)?;
                value_tower::eval_binop_tower(Op::Pow, &raw, &exp)
            }
            ("log", base) => {
                let base = base.unwrap_or(Value::Number(10.0));
                let x_ln = Value::Big(num_ln(&value_to_num(&raw)?)?);
                let base_ln = Value::Big(num_ln(&value_to_num(&base)?)?);
                value_tower::eval_binop_tower(Op::Div, &x_ln, &base_ln)
            }
            ("atan2", Some(x)) => Ok(Value::Big(num_atan2(&value_to_num(&raw)?, &value_to_num(&x)?)?)),
            ("hypot", Some(b)) => Ok(retag_spice(
                Value::Big(num_hypot(&value_to_num(&raw)?, &value_to_num(&b)?)?),
                unit,
            )),
            _ => Err(format!("{}() does not support {} values yet", name, type_name(&raw))),
        };
    }
    let a = match raw {
        Value::Number(n) => n,
        _ => return Err(format!("{}() expects a number", name)),
    };
    let b = if let Some(raw2) = second {
        match raw2 {
            Value::Number(n) => n,
            _ => return Err(format!("{}() expects a number", name)),
        }
    } else {
        match name {
            "pow" => 2.0,
            "log" => 10.0,
            "copysign" | "fmod" => 1.0,
            _ => unreachable!(),
        }
    };
    let unsigned = |n: f64| match n == 0.0 && !interp.on(crate::interp::enables::F64) {
        true => 0.0,
        false => n,
    };
    let result = match name {
        "atan2" => unsigned(a).atan2(unsigned(b)),
        "hypot" => a.hypot(b),
        "pow" => crate::interp::powi::pow_f64(unsigned(a), b),
        // log10 keeps full precision for the implicit base.
        "log" => if args.len() == 2 { a.log(b) } else { a.log10() },
        "copysign" => a.copysign(unsigned(b)),
        "fmod" => a % b,
        _ => unreachable!(),
    };
    Ok(retag_spice(Value::Number(result), unit))
}

fn call_rounding(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Result<Value, String> {
    if args.is_empty() || args.len() > 2 {
        return Err(format!("{}() expects 1 or 2 arguments", name));
    }
    let v = interp.eval_expr(&args[0], depth)?;
    let (raw, unit) = unwrap_spice(&v);
    if let Value::Big(nb) = &raw {
        if args.len() == 1 {
            let result = match name {
                "floor" => num_floor(nb)?,
                "ceil" => num_ceil(nb)?,
                "round" => num_round(nb)?,
                _ => unreachable!(),
            };
            return Ok(Value::Big(result));
        }
        return Err(format!(
            "{}() with a digit count is not supported for {} values",
            name,
            type_name(&raw)
        ));
    }
    let n = match raw {
        Value::Number(n) => n,
        _ => return Err(format!("{}() expects a number", name)),
    };
    let digits: i32 = if args.len() == 2 {
        let d_v = interp.eval_expr(&args[1], depth)?;
        let (d_raw, _) = unwrap_spice(&d_v);
        match d_raw {
            Value::Number(d) if d.is_finite() && d == d.trunc() => d as i32,
            _ => return Err(format!("{}() second argument must be an integer", name)),
        }
    } else {
        0
    };
    let factor = 10f64.powi(digits);
    let scaled = n * factor;
    let result = match name {
        "floor" => scaled.floor() / factor,
        "ceil"  => scaled.ceil()  / factor,
        "round" => scaled.round() / factor,
        _ => unreachable!(),
    };
    Ok(retag_spice(Value::Number(result), unit))
}
