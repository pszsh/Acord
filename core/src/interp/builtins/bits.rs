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

#[sapling::seed(to_bits)]
fn f32_to_bits_of_one_and_a_half_is_its_single_precision_pattern() -> Result<(), String> {
    crate::interp::is(crate::interp::shown_after("", "f32::to_bits(1.5)"), Ok("1069547520".to_string()), "f32::to_bits(1.5)")
}

#[sapling::breaks(f32_to_bits_of_one_and_a_half_is_its_single_precision_pattern)]
fn f64_to_bits_of_one_and_a_half_is_not_the_single_precision_pattern() -> Result<(), String> {
    crate::interp::is(crate::interp::shown_after("", "f64::to_bits(1.5)"), Ok("1069547520".to_string()), "f64::to_bits(1.5)")
}

#[sapling::seed(from_bits)]
fn f32_from_bits_reads_a_single_precision_pattern() -> Result<(), String> {
    crate::interp::is(crate::interp::shown_after("", "f32::from_bits(1069547520)"), Ok("1.5".to_string()), "f32::from_bits(1069547520)")
}

#[sapling::breaks(f32_from_bits_reads_a_single_precision_pattern)]
fn f32_from_bits_refuses_a_pattern_wider_than_32_bits() -> Result<(), String> {
    crate::interp::is(crate::interp::shown_after("", "f32::from_bits(4294967296)"), Ok("1.5".to_string()), "f32::from_bits(4294967296)")
}

const FLOAT_FROM_ITS_FIELDS: &str = "fn ffl32(value) {
    let bits = f32::to_bits(value)
    let sign = bits >> 31
    let exponent = (bits >> 23) & 255
    let fraction = bits & 8388607
    return (-1)^sign * (1 + fraction / 2^23) * 2^(exponent - 127)
}";

fn rebuilt_from_its_fields(x: &str) -> Result<String, String> {
    crate::interp::shown_after(FLOAT_FROM_ITS_FIELDS, &format!("ffl32({x}) == f32::from_bits(f32::to_bits({x}))"))
}

#[sapling::seed(f32_to_bits_of_one_and_a_half_is_its_single_precision_pattern)]
fn a_normal_float_is_rebuilt_from_its_sign_exponent_and_fraction() -> Result<(), String> {
    crate::interp::is(rebuilt_from_its_fields("-6.25"), Ok("true".to_string()), "-6.25 rebuilt from its fields")
}

#[sapling::breaks(a_normal_float_is_rebuilt_from_its_sign_exponent_and_fraction)]
fn a_subnormal_float_has_no_implicit_leading_one() -> Result<(), String> {
    crate::interp::is(rebuilt_from_its_fields("1e-40"), Ok("true".to_string()), "1e-40 rebuilt from its fields")
}
