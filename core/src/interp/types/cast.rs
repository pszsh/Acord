use std::str::FromStr;

use dashu::integer::IBig;
use dashu::rational::RBig;

use crate::interp::value::{format_number, type_name, values_equal, Num, Value};
use crate::interp::value_tower::f64_to_dbig;

use super::canonical::{canonical_type, is_known_type};

pub fn value_is_kind(v: &Value, kind: &str) -> bool {
    match (canonical_type(kind), v) {
        ("int", Value::Number(n)) => *n == n.trunc() && n.is_finite(),
        ("int", Value::Big(Num::Int(_))) => true,
        ("float", Value::Number(_)) => true,
        ("number", Value::Number(_)) => true,
        ("number", Value::Big(_)) => true,
        ("bigint", Value::Big(Num::Int(_))) => true,
        ("rational", Value::Big(Num::Ratio(_))) => true,
        ("real", Value::Big(Num::Real(_))) => true,
        ("complex", Value::Big(Num::Complex(_, _))) => true,
        ("bool", Value::Bool(_)) => true,
        ("str", Value::Str(_)) => true,
        ("array", Value::Array(_)) => true,
        ("struct", Value::Struct(_)) => true,
        ("ring", Value::Ring(_)) => true,
        ("void", Value::Void) => true,
        (_, Value::Enum { kind: owner, .. }) if owner.as_ref() == kind => true,
        _ => false,
    }
}

pub(crate) fn try_cast(v: &Value, target: &str) -> Option<Value> {
    match (canonical_type(target), v) {
        ("int", Value::Number(n)) if *n == n.trunc() && n.is_finite() => {
            Some(Value::Number(*n))
        }
        ("float", Value::Number(_)) => Some(v.clone()),
        ("number", Value::Number(_)) => Some(v.clone()),
        ("bool", Value::Bool(_)) => Some(v.clone()),
        ("str", Value::Str(_)) => Some(v.clone()),
        ("array", Value::Array(_)) => Some(v.clone()),
        ("struct", Value::Struct(_)) => Some(v.clone()),
        ("ring", Value::Ring(_)) => Some(v.clone()),
        ("void", Value::Void) => Some(Value::Void),

        ("bool", Value::Number(n)) => {
            if *n == 0.0 {
                Some(Value::Bool(false))
            } else if *n == 1.0 {
                Some(Value::Bool(true))
            } else {
                None
            }
        }
        ("int", Value::Bool(b)) => Some(Value::Number(if *b { 1.0 } else { 0.0 })),
        ("float", Value::Bool(b)) => Some(Value::Number(if *b { 1.0 } else { 0.0 })),

        ("str", Value::Bool(b)) => Some(Value::Str(b.to_string())),
        ("bool", Value::Str(s)) => match s.as_str() {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            _ => None,
        },

        ("str", Value::Number(n)) => Some(Value::Str(format_number(*n))),
        ("int", Value::Str(s)) => s
            .parse::<f64>()
            .ok()
            .filter(|n| *n == n.trunc() && n.is_finite())
            .map(Value::Number),
        ("float", Value::Str(s)) => s.parse::<f64>().ok().map(Value::Number),
        ("str", Value::Array(_)) => Some(Value::Str(v.display())),

        ("bigint", Value::Number(n)) if *n == n.trunc() && n.is_finite() => {
            IBig::try_from(*n).ok().map(|i| Value::Big(Num::Int(i)))
        }
        ("bigint", Value::Str(s)) => {
            IBig::from_str(s.trim()).ok().map(|i| Value::Big(Num::Int(i)))
        }
        ("rational", Value::Number(n)) => {
            RBig::simplest_from_f64(*n).map(|r| Value::Big(Num::Ratio(r)))
        }
        ("real", Value::Number(n)) => f64_to_dbig(*n).ok().map(|d| Value::Big(Num::Real(d))),
        ("complex", Value::Number(n)) => {
            crate::interp::value_tower::make_complex(Value::Number(*n), Value::Number(0.0)).ok()
        }
        ("complex", Value::Array(items)) => {
            let zeros = Value::Array(vec![Value::Number(0.0); items.len()]);
            crate::interp::value_tower::make_complex(v.clone(), zeros).ok()
        }
        ("float", Value::Big(n)) => Some(Value::Number(n.to_f64())),
        ("str", Value::Big(n)) => Some(Value::Str(n.display())),

        ("rational", Value::Big(Num::Int(i))) => Some(Value::Big(Num::Ratio(RBig::from(i.clone())))),
        ("real", Value::Big(Num::Int(_) | Num::Ratio(_))) => {
            crate::interp::value_tower::value_to_dbig(v).ok().map(|d| Value::Big(Num::Real(d)))
        }
        ("complex", Value::Big(Num::Int(_) | Num::Ratio(_) | Num::Real(_))) => {
            crate::interp::value_tower::make_complex(v.clone(), Value::Number(0.0)).ok()
        }

        _ => None,
    }
}

pub(crate) fn coerce_to(val: &Value, target: &str) -> Result<Value, String> {
    if !is_known_type(target) {
        return Err(format!("unknown type annotation: {}", target));
    }

    let canon = canonical_type(target);

    if value_is_kind(val, canon) {
        return Ok(val.clone());
    }

    let t1 = match try_cast(val, canon) {
        Some(v) => v,
        None => {
            return Err(format!(
                "cannot coerce {} {} to {}",
                type_name(val),
                val.display(),
                target
            ));
        }
    };

    if matches!(canon, "array" | "struct" | "ring" | "void") {
        return Ok(t1);
    }

    if canon == "complex" && matches!(val, Value::Array(_)) {
        return Ok(t1);
    }

    if values_equal(&t1, val) {
        return Ok(t1);
    }

    let back_target = match val {
        Value::Number(_) => "float",
        Value::Bool(_) => "bool",
        Value::Str(_) => "str",
        Value::Big(Num::Int(_)) => "bigint",
        Value::Big(Num::Ratio(_)) => "rational",
        Value::Big(Num::Real(_)) => "real",
        _ => {
            return Err(format!(
                "cannot coerce {} to {}",
                type_name(val),
                target
            ));
        }
    };

    let lossy = |_| {
        format!(
            "cannot coerce {} {} to {}: lossy round-trip",
            type_name(val),
            val.display(),
            target
        )
    };

    let back = try_cast(&t1, back_target).ok_or_else(|| lossy(()))?;
    if !values_equal(val, &back) {
        return Err(lossy(()));
    }
    let t2 = try_cast(&back, target).ok_or_else(|| lossy(()))?;
    if !values_equal(&t1, &t2) {
        return Err(lossy(()));
    }
    Ok(t1)
}
