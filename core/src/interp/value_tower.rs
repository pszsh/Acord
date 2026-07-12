use std::str::FromStr;

use dashu::float::round::mode::HalfAway;
use dashu::float::DBig;
use dashu::integer::{IBig, UBig};
use dashu::rational::RBig;

use crate::interp::ast::Op;
use crate::interp::value::type_name;

use super::value::{Cplx, Num, Value};

pub(crate) const PREC: usize = 128;

pub(crate) fn source_enables_dashu(src: &str) -> bool {
    src.lines().any(|l| matches!(l.trim(), "use dashu" | "use bignum" | "use complex"))
}

pub(crate) fn at_prec(d: DBig) -> DBig {
    d.with_precision(PREC).value()
}

pub(crate) fn f64_to_dbig(n: f64) -> Result<DBig, String> {
    DBig::from_str(&n.to_string())
        .map(at_prec)
        .map_err(|_| format!("cannot represent {} as a real number", n))
}

pub(crate) fn is_tower(v: &Value) -> bool {
    matches!(v, Value::Big(_))
}

pub(crate) fn value_to_num(v: &Value) -> Num {
    match v {
        Value::Number(n) => {
            if n.fract() == 0.0 && n.is_finite() {
                Num::Int(IBig::try_from(*n).unwrap_or(IBig::ZERO))
            } else {
                Num::Ratio(RBig::simplest_from_f64(*n).unwrap_or(RBig::ZERO))
            }
        }
        Value::Big(n) => n.clone(),
        _ => Num::Int(IBig::ZERO),
    }
}

fn rank(n: &Num) -> u8 {
    match n {
        Num::Int(_) => 1,
        Num::Ratio(_) => 2,
        Num::Real(_) => 3,
        Num::Complex(_) => 4,
    }
}

fn ratio_to_real(r: &RBig) -> DBig {
    r.to_float::<HalfAway, 10>(PREC).value()
}

fn to_complex(re: DBig) -> Cplx {
    Cplx::from_parts(re, DBig::ZERO)
}

fn lift(n: Num, target: u8) -> Num {
    if rank(&n) >= target {
        return n;
    }
    match n {
        Num::Int(i) => match target {
            2 => Num::Ratio(RBig::from(i)),
            3 => Num::Real(at_prec(DBig::from(i))),
            _ => Num::Complex(to_complex(at_prec(DBig::from(i)))),
        },
        Num::Ratio(r) => match target {
            3 => Num::Real(ratio_to_real(&r)),
            _ => Num::Complex(to_complex(ratio_to_real(&r))),
        },
        Num::Real(f) => Num::Complex(to_complex(f)),
        other => other,
    }
}

pub(crate) fn promote_pair(a: Num, b: Num) -> (Num, Num) {
    let target = rank(&a).max(rank(&b));
    (lift(a, target), lift(b, target))
}

pub(crate) fn num_eq(a: &Value, b: &Value) -> bool {
    let (x, y) = promote_pair(value_to_num(a), value_to_num(b));
    match (x, y) {
        (Num::Int(p), Num::Int(q)) => p == q,
        (Num::Ratio(p), Num::Ratio(q)) => p == q,
        (Num::Real(p), Num::Real(q)) => p == q,
        (Num::Complex(p), Num::Complex(q)) => p == q,
        _ => false,
    }
}

pub(crate) fn num_neg(n: Num) -> Num {
    match n {
        Num::Int(a) => Num::Int(-a),
        Num::Ratio(a) => Num::Ratio(-a),
        Num::Real(a) => Num::Real(-a),
        Num::Complex(a) => Num::Complex(-a),
    }
}

pub(crate) fn eval_binop_tower(op: Op, l: &Value, r: &Value) -> Result<Value, String> {
    let a = value_to_num(l);
    let b = value_to_num(r);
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
    match (x, y) {
        (Num::Int(a), Num::Int(b)) => Num::Int(a + b),
        (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a + b),
        (Num::Real(a), Num::Real(b)) => Num::Real(a + b),
        (Num::Complex(a), Num::Complex(b)) => Num::Complex(a + b),
        _ => unreachable!("promote_pair keeps variants equal"),
    }
}

fn num_sub(x: Num, y: Num) -> Num {
    match (x, y) {
        (Num::Int(a), Num::Int(b)) => Num::Int(a - b),
        (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a - b),
        (Num::Real(a), Num::Real(b)) => Num::Real(a - b),
        (Num::Complex(a), Num::Complex(b)) => Num::Complex(a - b),
        _ => unreachable!("promote_pair keeps variants equal"),
    }
}

fn num_mul(x: Num, y: Num) -> Num {
    match (x, y) {
        (Num::Int(a), Num::Int(b)) => Num::Int(a * b),
        (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a * b),
        (Num::Real(a), Num::Real(b)) => Num::Real(a * b),
        (Num::Complex(a), Num::Complex(b)) => Num::Complex(a * b),
        _ => unreachable!("promote_pair keeps variants equal"),
    }
}

fn num_div(x: Num, y: Num) -> Result<Num, String> {
    if y.is_zero() {
        return Err("division by zero".into());
    }
    Ok(match (x, y) {
        (Num::Int(a), Num::Int(b)) => Num::Ratio(RBig::from(a) / RBig::from(b)),
        (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a / b),
        (Num::Real(a), Num::Real(b)) => {
            Num::Real(a.with_precision(PREC).value() / b.with_precision(PREC).value())
        }
        (Num::Complex(a), Num::Complex(b)) => Num::Complex(a / b),
        _ => unreachable!("promote_pair keeps variants equal"),
    })
}

fn num_mod(x: Num, y: Num) -> Result<Num, String> {
    if y.is_zero() {
        return Err("modulo by zero".into());
    }
    match (x, y) {
        (Num::Int(a), Num::Int(b)) => Ok(Num::Int(a % b)),
        _ => Err("modulo is only defined for integers".into()),
    }
}

pub(crate) fn compare_values(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    let (x, y) = promote_pair(value_to_num(a), value_to_num(b));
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
    if let Some(e) = num_as_i32(&exp) {
        return integer_pow(base, e);
    }
    if matches!(base, Num::Complex(_)) || matches!(exp, Num::Complex(_)) {
        return Ok(Num::Complex(num_to_cbig(&base).powf(&num_to_cbig(&exp))));
    }
    if num_is_negative(&base) {
        return Ok(Num::Complex(num_to_cbig(&base).powf(&num_to_cbig(&exp))));
    }
    let base_real = num_to_dbig(&base);
    if let Num::Ratio(r) = &exp {
        if let Ok(q) = usize::try_from(r.denominator().clone()) {
            if (2..=MAX_EXACT_ROOT).contains(&q) {
                let root = base_real.nth_root(q);
                return Ok(Num::Real(root.powi(r.numerator().clone())));
            }
        }
    }
    Ok(Num::Real(base_real.powf(&num_to_dbig(&exp))))
}

fn integer_pow(base: Num, e: i32) -> Result<Num, String> {
    if e == 0 {
        return Ok(Num::Int(IBig::ONE));
    }
    let negative = e < 0;
    let mut n = e.unsigned_abs();
    let mut result = Num::Int(IBig::ONE);
    let mut b = base;
    while n > 0 {
        if n & 1 == 1 {
            result = num_mul_promote(result, b.clone());
        }
        n >>= 1;
        if n > 0 {
            b = num_mul_promote(b.clone(), b);
        }
    }
    if negative {
        let (x, y) = promote_pair(Num::Int(IBig::ONE), result);
        num_div(x, y)
    } else {
        Ok(result)
    }
}

fn num_is_negative(n: &Num) -> bool {
    match n {
        Num::Int(i) => i < &IBig::ZERO,
        Num::Ratio(r) => r < &RBig::ZERO,
        Num::Real(f) => f < &DBig::ZERO,
        Num::Complex(_) => false,
    }
}

fn num_to_dbig(n: &Num) -> DBig {
    match n {
        Num::Int(i) => at_prec(DBig::from(i.clone())),
        Num::Ratio(r) => ratio_to_real(r),
        Num::Real(f) => f.clone(),
        Num::Complex(_) => DBig::ZERO,
    }
}

fn num_to_cbig(n: &Num) -> Cplx {
    match n {
        Num::Complex(c) => c.clone(),
        other => Cplx::from(num_to_dbig(other)),
    }
}

pub(crate) fn num_sqrt(n: &Num) -> Num {
    match n {
        Num::Complex(c) => Num::Complex(c.sqrt()),
        real if num_is_negative(real) => Num::Complex(Cplx::from(num_to_dbig(real)).sqrt()),
        real => Num::Real(num_to_dbig(real).sqrt()),
    }
}

pub(crate) fn num_ln(n: &Num) -> Result<Num, String> {
    match n {
        Num::Complex(c) => Ok(Num::Complex(c.ln())),
        real => {
            let d = num_to_dbig(real);
            if d == DBig::ZERO {
                Err("ln(0) is undefined".into())
            } else if d < DBig::ZERO {
                Ok(Num::Complex(Cplx::from(d).ln()))
            } else {
                Ok(Num::Real(d.ln()))
            }
        }
    }
}

pub(crate) fn num_trig(name: &str, n: &Num) -> Result<Num, String> {
    if let Num::Complex(c) = n {
        let r = match name {
            "sin" => c.sin(),
            "cos" => c.cos(),
            "tan" => c.tan(),
            "asin" => c.asin(),
            "acos" => c.acos(),
            "atan" => c.atan(),
            _ => return Err(format!("{}() is not a supported function", name)),
        };
        return Ok(Num::Complex(r));
    }
    let d = num_to_dbig(n);
    if matches!(name, "asin" | "acos") && (d > DBig::ONE || d < -DBig::ONE) {
        let c = Cplx::from(d);
        let r = if name == "asin" { c.asin() } else { c.acos() };
        return Ok(Num::Complex(r));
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
        Num::Complex(_) => return Err("abs() of a complex number is not supported yet".into()),
    })
}

pub(crate) fn num_floor(n: &Num) -> Result<Num, String> {
    Ok(match n {
        Num::Int(i) => Num::Int(i.clone()),
        Num::Ratio(r) => Num::Int(r.floor()),
        Num::Real(f) => Num::Real(f.floor()),
        Num::Complex(_) => return Err("floor() of a complex number is undefined".into()),
    })
}

pub(crate) fn num_ceil(n: &Num) -> Result<Num, String> {
    Ok(match n {
        Num::Int(i) => Num::Int(i.clone()),
        Num::Ratio(r) => Num::Int(r.ceil()),
        Num::Real(f) => Num::Real(f.ceil()),
        Num::Complex(_) => return Err("ceil() of a complex number is undefined".into()),
    })
}

pub(crate) fn num_round(n: &Num) -> Result<Num, String> {
    Ok(match n {
        Num::Int(i) => Num::Int(i.clone()),
        Num::Ratio(r) => Num::Int(r.round()),
        Num::Real(f) => Num::Real(f.round()),
        Num::Complex(_) => return Err("round() of a complex number is undefined".into()),
    })
}

pub(crate) fn num_cbrt(n: &Num) -> Num {
    match n {
        Num::Complex(c) => {
            let third = ratio_to_real(&(RBig::from(IBig::ONE) / RBig::from(IBig::from(3))));
            Num::Complex(c.powf(&Cplx::from(third)))
        }
        real => Num::Real(num_to_dbig(real).nth_root(3)),
    }
}

fn num_as_i32(n: &Num) -> Option<i32> {
    match n {
        Num::Int(i) => i32::try_from(i).ok(),
        Num::Ratio(r) => {
            if r.denominator() == &UBig::ONE {
                i32::try_from(r.numerator()).ok()
            } else {
                None
            }
        }
        _ => None,
    }
}
