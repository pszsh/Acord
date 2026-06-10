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
        | "sqrt" | "abs" | "ln" => Some(call_transcendental(interp, name, args, depth)),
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
        _ => unreachable!(),
    };
    Ok(retag_spice(Value::Number(result), unit))
}

/// two-argument math builtins. atan2/hypot require both arguments; pow/log/copysign/fmod
/// take an optional second argument that falls back to a per-function default.
fn call_binary(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Result<Value, String> {
    let two_required = matches!(name, "atan2" | "hypot");
    if two_required && args.len() != 2 {
        return Err(format!("{}() expects 2 arguments", name));
    }
    if !two_required && (args.is_empty() || args.len() > 2) {
        return Err(format!("{}() expects 1 or 2 arguments", name));
    }
    let v = interp.eval_expr(&args[0], depth)?;
    let (raw, unit) = unwrap_spice(&v);
    let a = match raw {
        Value::Number(n) => n,
        _ => return Err(format!("{}() expects a number", name)),
    };
    // second argument, defaulting per-function when omitted.
    let b = if args.len() == 2 {
        let v2 = interp.eval_expr(&args[1], depth)?;
        let (raw2, _) = unwrap_spice(&v2);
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
    let result = match name {
        "atan2" => a.atan2(b),
        "hypot" => a.hypot(b),
        "pow" => a.powf(b),
        // log10 keeps full precision for the implicit base.
        "log" => if args.len() == 2 { a.log(b) } else { a.log10() },
        "copysign" => a.copysign(b),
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
