use crate::interp::ast::Expr;
use crate::interp::spice::{retag_spice, unwrap_spice};
use crate::interp::value::Value;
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
        | "sqrt" | "abs" | "ln" | "log" => Some(call_transcendental(interp, name, args, depth)),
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
    let n = match raw {
        Value::Number(n) => n,
        _ => return Err(format!("{}() expects a number", name)),
    };
    let result = match name {
        "sin" => n.sin(),
        "cos" => n.cos(),
        "tan" => n.tan(),
        "asin" => n.asin(),
        "acos" => n.acos(),
        "atan" => n.atan(),
        "sqrt" => n.sqrt(),
        "abs" => n.abs(),
        "ln" => n.ln(),
        "log" => n.log10(),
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
