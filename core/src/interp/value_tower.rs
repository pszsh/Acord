use std::str::FromStr;

use dashu::base::{BitTest, Sign, SquareRootRem, UnsignedAbs};
use dashu::float::round::mode::HalfAway;
use dashu::float::DBig;
use dashu::integer::{IBig, UBig};
use dashu::rational::RBig;

use crate::interp::ast::Op;
use crate::interp::unparse::op_glyph;
use crate::interp::value::type_name;

use super::value::{Cplx, Num, Value};

pub(crate) const PREC: usize = 128;

pub(crate) fn at_prec(d: DBig) -> DBig {
    d.with_precision(PREC).value()
}

pub(crate) fn f64_to_dbig(n: f64) -> Result<DBig, String> {
    DBig::from_str(&n.to_string())
        .map(at_prec)
        .map_err(|_| format!("cannot represent {} as a real number", n))
}

pub(crate) fn real_to_f64(real: &DBig) -> f64 {
    nearest_f64(real).unwrap_or_else(|| real.to_f64().value())
}

pub(crate) fn nearest_f64(real: &DBig) -> Option<f64> {
    let (sign, magnitude) = real.repr().significand().clone().into_parts();
    let shift = magnitude.bit_len() as isize - 63;
    let top = match shift >= 0 {
        true => magnitude >> shift as usize,
        false => magnitude << shift.unsigned_abs(),
    };
    let top = u64::try_from(top).ok()?;
    let exponent = real.repr().exponent();
    let low = scaled_f64(top, exponent, shift)?;
    let high = scaled_f64(top + 1, exponent, shift)?;
    (low == high).then_some(match sign {
        Sign::Negative => -low,
        Sign::Positive => low,
    })
}

fn scaled_f64(digits: u64, exponent: isize, shift: isize) -> Option<f64> {
    let near = f64::from_str(&format!("{digits}e{exponent}")).ok()?;
    let product = near * power_of_two(shift)?;
    (near.is_normal() && product.is_normal()).then_some(product)
}

fn power_of_two(shift: isize) -> Option<f64> {
    (-1022..=1023).contains(&shift).then(|| f64::from_bits(((1023 + shift) as u64) << 52))
}

pub(crate) fn value_to_dbig(v: &Value) -> Result<DBig, String> {
    match v {
        Value::Number(n) => f64_to_dbig(*n),
        Value::Big(Num::Int(i)) => Ok(at_prec(DBig::from(i.clone()))),
        Value::Big(Num::Ratio(r)) => Ok(ratio_to_real(r)),
        Value::Big(Num::Real(f)) => Ok(f.clone()),
        other => Err(format!("cannot use a {} as part of a complex number", type_name(other))),
    }
}

fn validate_complex_part(v: &Value) -> Result<(), String> {
    match v {
        Value::Number(_)
        | Value::Big(Num::Int(_))
        | Value::Big(Num::Ratio(_))
        | Value::Big(Num::Real(_)) => Ok(()),
        Value::Array(items) => {
            for it in items {
                validate_complex_part(it)?;
            }
            Ok(())
        }
        other => Err(format!("cannot use a {} as part of a complex number", type_name(other))),
    }
}

pub fn make_complex(re: Value, im: Value) -> Result<Value, String> {
    validate_complex_part(&re)?;
    validate_complex_part(&im)?;
    if let (Value::Array(rs), Value::Array(is)) = (&re, &im) && rs.len() != is.len() {
        return Err(format!(
            "complex needs equal-length real and imaginary arrays (got {} and {})",
            rs.len(),
            is.len()
        ));
    }
    Ok(Value::Big(Num::Complex(Box::new(re), Box::new(im))))
}

fn value_is_zero(v: &Value) -> bool {
    match v {
        Value::Number(n) => *n == 0.0,
        Value::Big(n) => n.is_zero(),
        Value::Array(items) => items.iter().all(value_is_zero),
        _ => false,
    }
}

pub(crate) fn complex_is_zero(re: &Value, im: &Value) -> bool {
    value_is_zero(re) && value_is_zero(im)
}

fn scalar_complex_display(re: &Value, im: &Value) -> String {
    match (value_to_dbig(re), value_to_dbig(im)) {
        (Ok(r), Ok(i)) => Cplx::from_parts(r, i).to_string(),
        _ => format!("{} ;; {}", re.display(), im.display()),
    }
}

pub(crate) fn complex_display(re: &Value, im: &Value) -> String {
    if let (Value::Array(rs), Value::Array(is)) = (re, im) {
        let parts: Vec<String> = rs
            .iter()
            .zip(is.iter())
            .map(|(r, i)| scalar_complex_display(r, i))
            .collect();
        format!("[{}]", parts.join(", "))
    } else {
        scalar_complex_display(re, im)
    }
}

pub fn big_integer(n: i128) -> Value {
    Value::Big(Num::Int(IBig::from(n)))
}

pub(crate) const EXACT_IN_F64: u128 = 1 << 53;

pub fn whole_number(n: i128) -> Value {
    match n.unsigned_abs() <= EXACT_IN_F64 {
        true => Value::Number(n as f64),
        false => big_integer(n),
    }
}

pub(crate) fn whole_big(n: IBig) -> Value {
    match i128::try_from(&n) {
        Ok(small) => whole_number(small),
        Err(_) => Value::Big(Num::Int(n)),
    }
}

pub(crate) fn exact_integer(n: f64) -> Option<i128> {
    (n == n.trunc() && n.abs() <= EXACT_IN_F64 as f64).then_some(n as i128)
}

pub(crate) fn exact_whole(op: Op, a: f64, b: f64) -> Option<Value> {
    let (x, y) = (exact_integer(a)?, exact_integer(b)?);
    match op {
        Op::Add => Some(whole_number(x + y)),
        Op::Sub => Some(whole_number(x - y)),
        Op::Mul => Some(whole_number(x * y)),
        Op::Pow if y >= 0 => {
            let Num::Int(n) = integer_pow(Num::Int(IBig::from(x)), IBig::from(y)).ok()? else { return None };
            Some(whole_big(n))
        }
        _ => None,
    }
}

pub fn integer_of(v: &Value) -> Option<i128> {
    match v {
        Value::Big(Num::Int(i)) => i128::try_from(i).ok(),
        Value::Number(n) if n.is_finite() && *n == n.trunc() && n.abs() < 2f64.powi(127) => Some(*n as i128),
        _ => None,
    }
}

pub(crate) fn is_tower(v: &Value) -> bool {
    matches!(v, Value::Big(_))
}

pub(crate) fn is_numeric(v: &Value) -> bool {
    matches!(v, Value::Number(_) | Value::Big(_))
}

pub(crate) fn value_to_num(v: &Value) -> Result<Num, String> {
    match v {
        Value::Number(n) if !n.is_finite() => Err(format!("{} has no exact value and cannot enter the number tower", n)),
        Value::Number(n) if n.fract() == 0.0 => {
            IBig::try_from(*n).map(Num::Int).map_err(|_| format!("cannot represent {} as an integer", n))
        }
        Value::Number(n) => f64_to_dbig(*n).map(Num::Real),
        Value::Big(n) => Ok(n.clone()),
        other => Err(format!("{} cannot enter the number tower", type_name(other))),
    }
}

pub(crate) fn normalize(n: Num) -> Num {
    match n {
        Num::Ratio(r) if r.denominator() == &UBig::ONE => Num::Int(r.numerator().clone()),
        other => other,
    }
}

fn exact_usqrt(u: &UBig) -> Option<UBig> {
    let (root, rem) = u.sqrt_rem();
    (rem == UBig::ZERO).then_some(root)
}

fn exact_isqrt(i: &IBig) -> Option<IBig> {
    exact_usqrt(&UBig::try_from(i.clone()).ok()?).map(IBig::from)
}

fn rank(n: &Num) -> u8 {
    match n {
        Num::Int(_) => 1,
        Num::Ratio(_) => 2,
        Num::Real(_) => 3,
        Num::Complex(_, _) => 4,
    }
}

fn ratio_to_real(r: &RBig) -> DBig {
    r.to_float::<HalfAway, 10>(PREC).value()
}

fn lift(n: Num, target: u8) -> Num {
    if rank(&n) >= target {
        return n;
    }
    match n {
        Num::Int(i) => match target {
            2 => Num::Ratio(RBig::from(i)),
            _ => Num::Real(at_prec(DBig::from(i))),
        },
        Num::Ratio(r) => Num::Real(ratio_to_real(&r)),
        other => other,
    }
}

pub(crate) fn promote_pair(a: Num, b: Num) -> (Num, Num) {
    let target = rank(&a).max(rank(&b));
    (lift(a, target), lift(b, target))
}

pub(crate) fn num_eq(a: &Value, b: &Value) -> bool {
    if is_complex(a) || is_complex(b) {
        let (ar, ai) = complex_parts(a);
        let (br, bi) = complex_parts(b);
        return part_eq(&ar, &br) && part_eq(&ai, &bi);
    }
    let (Ok(a), Ok(b)) = (value_to_num(a), value_to_num(b)) else {
        return false;
    };
    match promote_pair(a, b) {
        (Num::Int(p), Num::Int(q)) => p == q,
        (Num::Ratio(p), Num::Ratio(q)) => p == q,
        (Num::Real(p), Num::Real(q)) => p == q,
        _ => false,
    }
}

fn value_neg(v: &Value) -> Value {
    match v {
        Value::Number(n) => Value::Number(-n),
        Value::Big(n) => Value::Big(num_neg(n.clone())),
        Value::Array(items) => Value::Array(items.iter().map(value_neg).collect()),
        other => other.clone(),
    }
}

pub(crate) fn num_neg(n: Num) -> Num {
    match n {
        Num::Int(a) => Num::Int(-a),
        Num::Ratio(a) => Num::Ratio(-a),
        Num::Real(a) => Num::Real(-a),
        Num::Complex(re, im) => Num::Complex(Box::new(value_neg(&re)), Box::new(value_neg(&im))),
    }
}

fn is_complex(v: &Value) -> bool {
    matches!(v, Value::Big(Num::Complex(_, _)))
}

fn complex_parts(v: &Value) -> (Value, Value) {
    match v {
        Value::Big(Num::Complex(re, im)) => ((**re).clone(), (**im).clone()),
        other => (other.clone(), Value::Number(0.0)),
    }
}

fn part_binop(op: Op, a: &Value, b: &Value) -> Result<Value, String> {
    match (a, b) {
        (Value::Array(xs), Value::Array(ys)) => {
            if xs.len() != ys.len() {
                return Err("complex arrays have mismatched lengths".into());
            }
            let out: Result<Vec<Value>, String> =
                xs.iter().zip(ys.iter()).map(|(x, y)| part_binop(op, x, y)).collect();
            Ok(Value::Array(out?))
        }
        (Value::Array(xs), scalar) => {
            let out: Result<Vec<Value>, String> =
                xs.iter().map(|x| part_binop(op, x, scalar)).collect();
            Ok(Value::Array(out?))
        }
        (scalar, Value::Array(ys)) => {
            let out: Result<Vec<Value>, String> =
                ys.iter().map(|y| part_binop(op, scalar, y)).collect();
            Ok(Value::Array(out?))
        }
        (Value::Number(x), Value::Number(y)) => Ok(Value::Number(match op {
            Op::Add => x + y,
            Op::Sub => x - y,
            Op::Mul => x * y,
            Op::Div => x / y,
            _ => return Err("unsupported operation on complex parts".into()),
        })),
        _ => eval_binop_tower(op, a, b),
    }
}

fn complex_binop(op: Op, l: &Value, r: &Value) -> Result<Value, String> {
    let (a, b) = complex_parts(l);
    let (c, d) = complex_parts(r);
    match op {
        Op::Add => make_complex(part_binop(Op::Add, &a, &c)?, part_binop(Op::Add, &b, &d)?),
        Op::Sub => make_complex(part_binop(Op::Sub, &a, &c)?, part_binop(Op::Sub, &b, &d)?),
        Op::Mul => {
            let ac = part_binop(Op::Mul, &a, &c)?;
            let bd = part_binop(Op::Mul, &b, &d)?;
            let ad = part_binop(Op::Mul, &a, &d)?;
            let bc = part_binop(Op::Mul, &b, &c)?;
            make_complex(part_binop(Op::Sub, &ac, &bd)?, part_binop(Op::Add, &ad, &bc)?)
        }
        Op::Div => {
            let denom =
                part_binop(Op::Add, &part_binop(Op::Mul, &c, &c)?, &part_binop(Op::Mul, &d, &d)?)?;
            let re_num =
                part_binop(Op::Add, &part_binop(Op::Mul, &a, &c)?, &part_binop(Op::Mul, &b, &d)?)?;
            let im_num =
                part_binop(Op::Sub, &part_binop(Op::Mul, &b, &c)?, &part_binop(Op::Mul, &a, &d)?)?;
            make_complex(part_binop(Op::Div, &re_num, &denom)?, part_binop(Op::Div, &im_num, &denom)?)
        }
        Op::Eq => Ok(Value::Bool(part_eq(&a, &c) && part_eq(&b, &d))),
        Op::Neq => Ok(Value::Bool(!(part_eq(&a, &c) && part_eq(&b, &d)))),
        Op::Pow => num_pow(value_to_num(l)?, value_to_num(r)?).map(Value::Big),
        Op::Lt | Op::Gt | Op::Lte | Op::Gte => Err("complex numbers cannot be ordered".into()),
        Op::Mod => Err("modulo is not defined for complex numbers".into()),
        _ => Err("operator cannot apply to complex values".into()),
    }
}

fn part_eq(a: &Value, b: &Value) -> bool {
    crate::interp::value::values_equal(a, b)
}

pub(crate) fn digits_of_result(op: Op, l: &Value, r: &Value) -> Option<u64> {
    let bits = match op {
        Op::Pow => {
            let base = bits_of(l).filter(|&b| b > 0.0)?;
            let exponent = whole_of(r)?.unsigned_abs() as f64;
            base * exponent
        }
        Op::Shl => bits_of(l)? + whole_of(r).filter(|&k| k > 0)? as f64,
        Op::Mul => bits_of(l)? + bits_of(r)?,
        _ => return None,
    };
    Some((bits * std::f64::consts::LOG10_2).ceil().min(u64::MAX as f64) as u64)
}

fn bits_of(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) if n.is_finite() && n.fract() == 0.0 && *n != 0.0 => Some(n.abs().log2()),
        Value::Big(Num::Int(i)) => Some(i.bit_len() as f64),
        Value::Big(Num::Ratio(r)) => Some(r.numerator().bit_len().max(r.denominator().bit_len()) as f64),
        _ => None,
    }
}

fn whole_of(v: &Value) -> Option<i128> {
    match v {
        Value::Number(n) if n.is_finite() && n.fract() == 0.0 => Some(n.clamp(i128::MIN as f64, i128::MAX as f64) as i128),
        Value::Big(Num::Int(i)) => Some(i128::try_from(i).unwrap_or(if i.sign() == Sign::Negative { i128::MIN } else { i128::MAX })),
        _ => None,
    }
}

pub(crate) fn bitwise(op: Op, l: &Value, r: &Value) -> Result<Value, String> {
    if let (Value::Bool(a), Value::Bool(b)) = (l, r) {
        return match op {
            Op::BitAnd => Ok(Value::Bool(a & b)),
            Op::BitOr => Ok(Value::Bool(a | b)),
            Op::Xor => Ok(Value::Bool(a ^ b)),
            _ => Err(crate::interp::errors::bitwise_needs_whole(op_glyph(op), &l.display())),
        };
    }
    let a = whole_operand(op, l)?;
    let b = whole_operand(op, r)?;
    Ok(whole_big(match op {
        Op::BitAnd => a & b,
        Op::BitOr => a | b,
        Op::Xor => a ^ b,
        Op::Shl => a << shift_amount(&b)?,
        Op::Shr => a >> shift_amount(&b)?,
        _ => unreachable!("bitwise takes only the bitwise operators"),
    }))
}

pub(crate) fn rust_not(v: &Value) -> Result<Value, String> {
    match v {
        Value::Bool(b) => Ok(Value::Bool(!b)),
        _ => {
            let n = whole_operand(Op::BitNot, v).map_err(|_| crate::interp::errors::rust_not_needs(&v.display()))?;
            Ok(whole_big(-n - IBig::ONE))
        }
    }
}

fn whole_operand(op: Op, v: &Value) -> Result<IBig, String> {
    let refused = || crate::interp::errors::bitwise_needs_whole(op_glyph(op), &v.display());
    match v {
        Value::Number(n) if n.is_finite() && n.fract() == 0.0 => IBig::try_from(*n).map_err(|_| refused()),
        Value::Big(Num::Int(i)) => Ok(i.clone()),
        _ => Err(refused()),
    }
}

fn shift_amount(by: &IBig) -> Result<usize, String> {
    usize::try_from(by).map_err(|_| crate::interp::errors::shift_out_of_range(&by.to_string()))
}

pub(crate) fn eval_binop_tower(op: Op, l: &Value, r: &Value) -> Result<Value, String> {
    let a = value_to_num(l)?;
    let b = value_to_num(r)?;
    if is_complex(l) || is_complex(r) {
        return complex_binop(op, l, r);
    }
    match op {
        Op::Eq => Ok(Value::Bool(num_eq(l, r))),
        Op::Neq => Ok(Value::Bool(!num_eq(l, r))),
        Op::Lt | Op::Gt | Op::Lte | Op::Gte => num_compare(op, a, b),
        Op::Add => {
            let (x, y) = promote_pair(a, b);
            Ok(Value::Big(num_add(x, y)))
        }
        Op::Sub => {
            let (x, y) = promote_pair(a, b);
            Ok(Value::Big(num_sub(x, y)))
        }
        Op::Mul => {
            let (x, y) = promote_pair(a, b);
            Ok(Value::Big(num_mul(x, y)))
        }
        Op::Div => {
            let (x, y) = promote_pair(a, b);
            num_div(x, y).map(Value::Big)
        }
        Op::Mod => {
            let (x, y) = promote_pair(a, b);
            num_mod(x, y).map(Value::Big)
        }
        Op::Pow => num_pow(a, b).map(Value::Big),
        _ => Err(format!("operator cannot apply to {} values", type_name(l))),
    }
}

fn num_add(x: Num, y: Num) -> Num {
    normalize(match (x, y) {
        (Num::Int(a), Num::Int(b)) => Num::Int(a + b),
        (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a + b),
        (Num::Real(a), Num::Real(b)) => Num::Real(a + b),
        _ => unreachable!("promote_pair keeps variants equal"),
    })
}

fn num_sub(x: Num, y: Num) -> Num {
    normalize(match (x, y) {
        (Num::Int(a), Num::Int(b)) => Num::Int(a - b),
        (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a - b),
        (Num::Real(a), Num::Real(b)) => Num::Real(a - b),
        _ => unreachable!("promote_pair keeps variants equal"),
    })
}

fn num_mul(x: Num, y: Num) -> Num {
    normalize(match (x, y) {
        (Num::Int(a), Num::Int(b)) => Num::Int(a * b),
        (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a * b),
        (Num::Real(a), Num::Real(b)) => Num::Real(a * b),
        _ => unreachable!("promote_pair keeps variants equal"),
    })
}

fn num_div(x: Num, y: Num) -> Result<Num, String> {
    if y.is_zero() {
        return Err(crate::interp::errors::division_by_zero());
    }
    Ok(normalize(match (x, y) {
        (Num::Int(a), Num::Int(b)) => Num::Ratio(RBig::from(a) / RBig::from(b)),
        (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a / b),
        (Num::Real(a), Num::Real(b)) => {
            Num::Real(a.with_precision(PREC).value() / b.with_precision(PREC).value())
        }
        _ => unreachable!("promote_pair keeps variants equal"),
    }))
}

fn num_mod(x: Num, y: Num) -> Result<Num, String> {
    if y.is_zero() {
        return Err(crate::interp::errors::modulo_by_zero());
    }
    Ok(normalize(match (x, y) {
        (Num::Int(a), Num::Int(b)) => Num::Int(a % b),
        (Num::Ratio(a), Num::Ratio(b)) => {
            let whole = RBig::from((&a / &b).trunc());
            Num::Ratio(a - b * whole)
        }
        (Num::Real(a), Num::Real(b)) => {
            let whole = (a.clone() / b.clone()).trunc();
            Num::Real(a - b * whole)
        }
        _ => unreachable!("promote_pair keeps variants equal"),
    }))
}

fn unbounded(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) if !n.is_finite() => Some(*n),
        _ => None,
    }
}

pub(crate) fn compare_values(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    match (unbounded(a), unbounded(b)) {
        (Some(x), Some(y)) => return x.partial_cmp(&y),
        (Some(x), None) => return x.partial_cmp(&0.0),
        (None, Some(y)) => return 0.0.partial_cmp(&y),
        (None, None) => {}
    }
    let (x, y) = promote_pair(value_to_num(a).ok()?, value_to_num(b).ok()?);
    match (&x, &y) {
        (Num::Int(p), Num::Int(q)) => p.partial_cmp(q),
        (Num::Ratio(p), Num::Ratio(q)) => p.partial_cmp(q),
        (Num::Real(p), Num::Real(q)) => p.partial_cmp(q),
        _ => None,
    }
}

fn num_compare(op: Op, a: Num, b: Num) -> Result<Value, String> {
    let (x, y) = promote_pair(a, b);
    let ord = match (&x, &y) {
        (Num::Int(p), Num::Int(q)) => p.partial_cmp(q),
        (Num::Ratio(p), Num::Ratio(q)) => p.partial_cmp(q),
        (Num::Real(p), Num::Real(q)) => p.partial_cmp(q),
        _ => return Err("complex numbers cannot be ordered".into()),
    };
    let ord = ord.ok_or_else(|| "numbers are not comparable".to_string())?;
    let res = match op {
        Op::Lt => ord == std::cmp::Ordering::Less,
        Op::Gt => ord == std::cmp::Ordering::Greater,
        Op::Lte => ord != std::cmp::Ordering::Greater,
        Op::Gte => ord != std::cmp::Ordering::Less,
        _ => unreachable!("num_compare only called for ordering ops"),
    };
    Ok(Value::Bool(res))
}

fn num_mul_promote(x: Num, y: Num) -> Num {
    let (a, b) = promote_pair(x, y);
    num_mul(a, b)
}

const MAX_EXACT_ROOT: usize = 64;

fn num_pow(base: Num, exp: Num) -> Result<Num, String> {
    if matches!(base, Num::Complex(_, _)) || matches!(exp, Num::Complex(_, _)) {
        let b = num_to_cbig(&base);
        return Ok(match num_as_integer(&exp) {
            Some(e) => cbig_to_num(&b.powi(e)),
            None => cbig_to_num(&b.powf(&num_to_cbig(&exp))),
        });
    }
    if let Some(e) = num_as_integer(&exp) {
        return integer_pow(base, e);
    }
    if num_is_negative(&base) {
        return Ok(cbig_to_num(&num_to_cbig(&base).powf(&num_to_cbig(&exp))));
    }
    let base_real = num_to_dbig(&base);
    if let Num::Ratio(r) = &exp
        && let Ok(q) = usize::try_from(r.denominator().clone())
        && (2..=MAX_EXACT_ROOT).contains(&q)
    {
        let root = base_real.nth_root(q);
        return Ok(Num::Real(root.powi(r.numerator().clone())));
    }
    Ok(Num::Real(base_real.powf(&num_to_dbig(&exp))))
}

fn integer_pow(base: Num, e: IBig) -> Result<Num, String> {
    let negative = e < IBig::ZERO;
    let n = e.unsigned_abs();
    let bits = n.bit_len();
    let mut result = Num::Int(IBig::ONE);
    let mut b = base;
    for i in 0..bits {
        if n.bit(i) {
            result = num_mul_promote(result, b.clone());
        }
        if i + 1 < bits {
            b = num_mul_promote(b.clone(), b);
        }
    }
    if negative {
        let (x, y) = promote_pair(Num::Int(IBig::ONE), result);
        num_div(x, y)
    } else {
        Ok(normalize(result))
    }
}

fn num_is_negative(n: &Num) -> bool {
    match n {
        Num::Int(i) => i < &IBig::ZERO,
        Num::Ratio(r) => r < &RBig::ZERO,
        Num::Real(f) => f < &DBig::ZERO,
        Num::Complex(_, _) => false,
    }
}

fn num_to_dbig(n: &Num) -> DBig {
    match n {
        Num::Int(i) => at_prec(DBig::from(i.clone())),
        Num::Ratio(r) => ratio_to_real(r),
        Num::Real(f) => f.clone(),
        Num::Complex(re, _) => value_to_dbig(re).unwrap_or(DBig::ZERO),
    }
}

fn pair_to_cbig(re: &Value, im: &Value) -> Cplx {
    let r = value_to_dbig(re).unwrap_or(DBig::ZERO);
    let i = value_to_dbig(im).unwrap_or(DBig::ZERO);
    Cplx::from_parts(r, i)
}

fn cbig_to_num(c: &Cplx) -> Num {
    let (re, im) = c.clone().into_parts();
    Num::Complex(Box::new(Value::Big(Num::Real(re))), Box::new(Value::Big(Num::Real(im))))
}

fn complex_transcend(re: &Value, im: &Value, f: impl Fn(&Cplx) -> Cplx) -> Num {
    if let (Value::Array(rs), Value::Array(is)) = (re, im) {
        let mut out_re = Vec::with_capacity(rs.len());
        let mut out_im = Vec::with_capacity(rs.len());
        for (r, i) in rs.iter().zip(is.iter()) {
            let (cr, ci) = f(&pair_to_cbig(r, i)).into_parts();
            out_re.push(Value::Big(Num::Real(cr)));
            out_im.push(Value::Big(Num::Real(ci)));
        }
        Num::Complex(Box::new(Value::Array(out_re)), Box::new(Value::Array(out_im)))
    } else {
        cbig_to_num(&f(&pair_to_cbig(re, im)))
    }
}

fn num_to_cbig(n: &Num) -> Cplx {
    match n {
        Num::Complex(re, im) => pair_to_cbig(re, im),
        other => Cplx::from(num_to_dbig(other)),
    }
}

pub(crate) fn num_sqrt(n: &Num) -> Num {
    match n {
        Num::Complex(re, im) => complex_transcend(re, im, |c| c.sqrt()),
        real if num_is_negative(real) => cbig_to_num(&Cplx::from(num_to_dbig(real)).sqrt()),
        Num::Int(i) => match exact_isqrt(i) {
            Some(root) => Num::Int(root),
            None => Num::Real(at_prec(DBig::from(i.clone())).sqrt()),
        },
        Num::Ratio(r) => match (exact_isqrt(r.numerator()), exact_usqrt(r.denominator())) {
            (Some(num), Some(den)) => normalize(Num::Ratio(RBig::from_parts(num, den))),
            _ => Num::Real(ratio_to_real(r).sqrt()),
        },
        real => Num::Real(num_to_dbig(real).sqrt()),
    }
}

pub(crate) fn num_ln(n: &Num) -> Result<Num, String> {
    match n {
        Num::Complex(re, im) => Ok(complex_transcend(re, im, |c| c.ln())),
        real => {
            let d = num_to_dbig(real);
            if d == DBig::ZERO {
                Err("ln(0) is undefined".into())
            } else if d < DBig::ZERO {
                Ok(cbig_to_num(&Cplx::from(d).ln()))
            } else {
                Ok(Num::Real(d.ln()))
            }
        }
    }
}

pub(crate) fn num_trig(name: &str, n: &Num) -> Result<Num, String> {
    if let Num::Complex(re, im) = n {
        return Ok(match name {
            "sin" => complex_transcend(re, im, |c| c.sin()),
            "cos" => complex_transcend(re, im, |c| c.cos()),
            "tan" => complex_transcend(re, im, |c| c.tan()),
            "asin" => complex_transcend(re, im, |c| c.asin()),
            "acos" => complex_transcend(re, im, |c| c.acos()),
            "atan" => complex_transcend(re, im, |c| c.atan()),
            _ => return Err(format!("{}() is not a supported function", name)),
        });
    }
    let d = num_to_dbig(n);
    if matches!(name, "asin" | "acos") && (d > DBig::ONE || d < -DBig::ONE) {
        let c = Cplx::from(d);
        return Ok(cbig_to_num(&if name == "asin" { c.asin() } else { c.acos() }));
    }
    let r = match name {
        "sin" => d.sin(),
        "cos" => d.cos(),
        "tan" => d.tan(),
        "asin" => d.asin(),
        "acos" => d.acos(),
        "atan" => d.atan(),
        _ => return Err(format!("{}() is not a supported function", name)),
    };
    Ok(Num::Real(r))
}

pub(crate) fn num_abs(n: &Num) -> Result<Num, String> {
    Ok(match n {
        Num::Int(i) => Num::Int(if i < &IBig::ZERO { -i.clone() } else { i.clone() }),
        Num::Ratio(r) => Num::Ratio(if r < &RBig::ZERO { -r.clone() } else { r.clone() }),
        Num::Real(f) => Num::Real(if f < &DBig::ZERO { -f.clone() } else { f.clone() }),
        Num::Complex(_, _) => return Err("abs() of a complex number is not supported yet".into()),
    })
}

pub(crate) fn num_floor(n: &Num) -> Result<Num, String> {
    Ok(match n {
        Num::Int(i) => Num::Int(i.clone()),
        Num::Ratio(r) => Num::Int(r.floor()),
        Num::Real(f) => Num::Real(f.floor()),
        Num::Complex(_, _) => return Err("floor() of a complex number is undefined".into()),
    })
}

pub(crate) fn num_ceil(n: &Num) -> Result<Num, String> {
    Ok(match n {
        Num::Int(i) => Num::Int(i.clone()),
        Num::Ratio(r) => Num::Int(r.ceil()),
        Num::Real(f) => Num::Real(f.ceil()),
        Num::Complex(_, _) => return Err("ceil() of a complex number is undefined".into()),
    })
}

pub(crate) fn num_round(n: &Num) -> Result<Num, String> {
    Ok(match n {
        Num::Int(i) => Num::Int(i.clone()),
        Num::Ratio(r) => Num::Int(r.round()),
        Num::Real(f) => Num::Real(f.round()),
        Num::Complex(_, _) => return Err("round() of a complex number is undefined".into()),
    })
}

pub(crate) fn num_cbrt(n: &Num) -> Num {
    match n {
        Num::Complex(re, im) => {
            let third =
                Cplx::from(ratio_to_real(&(RBig::from(IBig::ONE) / RBig::from(IBig::from(3)))));
            complex_transcend(re, im, |c| c.powf(&third))
        }
        real => Num::Real(num_to_dbig(real).nth_root(3)),
    }
}

fn num_as_integer(n: &Num) -> Option<IBig> {
    match n {
        Num::Int(i) => Some(i.clone()),
        Num::Ratio(r) if r.denominator() == &UBig::ONE => Some(r.numerator().clone()),
        _ => None,
    }
}

fn bitwise_shown(op: Op, a: Value, b: Value) -> Result<String, String> {
    bitwise(op, &a, &b).map(|v| v.display())
}

#[sapling::seed(bitwise)]
fn a_right_shift_rounds_a_negative_toward_negative_infinity() -> Result<(), String> {
    crate::interp::is(bitwise_shown(Op::Shr, Value::Number(-7.0), Value::Number(1.0)), Ok("-4".to_string()), "-7 >> 1")
}

#[sapling::breaks(a_right_shift_rounds_a_negative_toward_negative_infinity)]
fn a_right_shift_does_not_round_toward_zero() -> Result<(), String> {
    crate::interp::is(bitwise_shown(Op::Shr, Value::Number(-7.0), Value::Number(1.0)), Ok("-3".to_string()), "-7 >> 1")
}

#[sapling::seed(bitwise)]
fn a_left_shift_past_two_to_the_53_keeps_every_bit() -> Result<(), String> {
    let shifted = bitwise(Op::Shl, &Value::Number(1.0), &Value::Number(60.0))?;
    crate::interp::is(bitwise_shown(Op::BitOr, shifted, Value::Number(1.0)), Ok("1152921504606846977".to_string()), "(1 << 60) | 1")
}

#[sapling::breaks(a_left_shift_past_two_to_the_53_keeps_every_bit)]
fn a_left_shift_past_two_to_the_53_is_not_the_nearest_float() -> Result<(), String> {
    let shifted = bitwise(Op::Shl, &Value::Number(1.0), &Value::Number(60.0))?;
    crate::interp::is(bitwise_shown(Op::BitOr, shifted, Value::Number(1.0)), Ok("1152921504606846976".to_string()), "(1 << 60) | 1")
}

#[sapling::seed(bitwise)]
fn and_reads_a_negative_as_twos_complement() -> Result<(), String> {
    crate::interp::is(bitwise_shown(Op::BitAnd, Value::Number(-8.0), Value::Number(255.0)), Ok("248".to_string()), "-8 & 255")
}

#[sapling::breaks(and_reads_a_negative_as_twos_complement)]
fn and_does_not_read_a_negative_as_its_magnitude() -> Result<(), String> {
    crate::interp::is(bitwise_shown(Op::BitAnd, Value::Number(-8.0), Value::Number(255.0)), Ok("8".to_string()), "-8 & 255")
}

#[sapling::seed(bitwise)]
fn a_fraction_is_refused() -> Result<(), String> {
    crate::interp::is(
        bitwise_shown(Op::BitAnd, Value::Number(1.5), Value::Number(1.0)),
        Err("`&` needs whole numbers, not 1.5".to_string()),
        "1.5 & 1",
    )
}

#[sapling::breaks(a_fraction_is_refused)]
fn a_whole_number_is_not_refused() -> Result<(), String> {
    crate::interp::is(
        bitwise_shown(Op::BitAnd, Value::Number(2.0), Value::Number(1.0)),
        Err("`&` needs whole numbers, not 2".to_string()),
        "2 & 1",
    )
}

#[sapling::seed(bitwise)]
fn a_negative_shift_is_refused() -> Result<(), String> {
    crate::interp::is(
        bitwise_shown(Op::Shl, Value::Number(1.0), Value::Number(-1.0)),
        Err("cannot shift by -1: a shift is a whole number from 0 up".to_string()),
        "1 << -1",
    )
}

#[sapling::breaks(a_negative_shift_is_refused)]
fn a_shift_by_zero_is_not_refused() -> Result<(), String> {
    crate::interp::is(
        bitwise_shown(Op::Shl, Value::Number(1.0), Value::Number(0.0)),
        Err("cannot shift by 0: a shift is a whole number from 0 up".to_string()),
        "1 << 0",
    )
}

#[sapling::seed(rust_not)]
fn rusts_bang_flips_every_bit_of_a_whole_number() -> Result<(), String> {
    crate::interp::is(crate::interp::shown_after("let m = !5;", "m"), Ok("-6".to_string()), "let m = !5;")
}

#[sapling::breaks(rusts_bang_flips_every_bit_of_a_whole_number)]
fn cordials_bang_answers_whether_it_is_untrue() -> Result<(), String> {
    crate::interp::is(crate::interp::shown_after("let m = !5", "m"), Ok("-6".to_string()), "let m = !5")
}

#[sapling::seed(rust_not)]
fn rusts_bang_refuses_a_fraction() -> Result<(), String> {
    crate::interp::is(
        crate::interp::shown_after("let m = !1.5;", "m"),
        Err("`!` on a line ending in `;` needs a bool or a whole number, not 1.5".to_string()),
        "let m = !1.5;",
    )
}

#[sapling::breaks(rusts_bang_refuses_a_fraction)]
fn rusts_bang_takes_a_bool() -> Result<(), String> {
    crate::interp::is(
        crate::interp::shown_after("let m = !true;", "m"),
        Err("`!` on a line ending in `;` needs a bool or a whole number, not true".to_string()),
        "let m = !true;",
    )
}
