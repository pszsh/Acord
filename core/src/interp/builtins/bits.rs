use crate::interp::ast::Expr;
use crate::interp::value::Value;
use crate::interp::value_tower::{integer_of, real_to_f64, value_to_dbig, whole_number};
use crate::interp::Interpreter;

pub(crate) fn try_call(
    interp: &mut Interpreter,
    width: &str,
    method: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    let wide = match width {
        "f32" => false,
        "f64" => true,
        _ => return None,
    };
    let convert: fn(bool, &Value) -> Result<Value, String> = match method {
        "to_bits" => to_bits,
        "from_bits" => from_bits,
        _ => return None,
    };
    Some(match args {
        [arg] => interp.eval_expr(arg, depth).and_then(|v| convert(wide, &v)),
        _ => Err(format!("{width}::{method} takes one argument")),
    })
}

fn to_bits(wide: bool, v: &Value) -> Result<Value, String> {
    let x = match v {
        Value::Number(n) => *n,
        Value::Big(_) => real_to_f64(&value_to_dbig(v)?),
        _ => return Err(format!("{}::to_bits needs a number, not {}", width_name(wide), v.display())),
    };
    Ok(whole_number(match wide {
        true => x.to_bits() as i128,
        false => (x as f32).to_bits() as i128,
    }))
}

fn from_bits(wide: bool, v: &Value) -> Result<Value, String> {
    let most: i128 = if wide { u64::MAX as i128 } else { u32::MAX as i128 };
    let bits = integer_of(v).filter(|n| (0..=most).contains(n)).ok_or_else(|| {
        format!("{}::from_bits needs a whole number from 0 to {most}, not {}", width_name(wide), v.display())
    })?;
    Ok(Value::Number(match wide {
        true => f64::from_bits(bits as u64),
        false => f32::from_bits(bits as u32) as f64,
    }))
}

fn width_name(wide: bool) -> &'static str {
    if wide { "f64" } else { "f32" }
}
