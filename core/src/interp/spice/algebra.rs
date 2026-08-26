use crate::interp::value::{Mag, Value};

/// extracts (scalar, unit) from a spice-shaped value.
pub(crate) fn unwrap_spice(v: &Value) -> (Value, Option<String>) {
    if let Value::Spice(n, u) = v {
        return (n.value(), Some(u.clone()));
    }
    (v.clone(), None)
}

/// re-tags a numeric result with a carried unit.
pub(crate) fn retag_spice(v: Value, unit: Option<String>) -> Value {
    match unit {
        Some(u) => match Mag::of(&v) {
            Some(mag) => Value::Spice(mag, u),
            None => v,
        },
        None => v,
    }
}

pub(crate) fn combine_unit_mul(a: &str, b: &str) -> Option<String> {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => None,
        (true, false) => Some(b.to_string()),
        (false, true) => Some(a.to_string()),
        (false, false) if a == b => Some(format!("{}²", a)),
        (false, false) => Some(format!("{}·{}", a, b)),
    }
}

pub(crate) fn combine_unit_div(a: &str, b: &str) -> Option<String> {
    if a == b { return None; }
    if b.is_empty() {
        return if a.is_empty() { None } else { Some(a.to_string()) };
    }
    if a.is_empty() { return Some(format!("1/{}", b)); }
    Some(format!("{}/{}", a, b))
}

pub(crate) fn combine_unit_pow(a: &str, exp: f64) -> Option<String> {
    if a.is_empty() { return None; }
    if exp == 1.0 { return Some(a.to_string()); }
    if exp == 2.0 { return Some(format!("{}²", a)); }
    if exp == 3.0 { return Some(format!("{}³", a)); }
    if exp == 0.5 { return Some(format!("√{}", a)); }
    if exp == exp.trunc() && exp.abs() < 1e9 {
        return Some(format!("{}^{}", a, exp as i64));
    }
    Some(format!("{}^{}", a, exp))
}

pub(crate) fn combine_unit_additive(a: &str, b: &str) -> Option<String> {
    if a == b {
        if a.is_empty() { None } else { Some(a.to_string()) }
    } else if a.is_empty() {
        Some(b.to_string())
    } else if b.is_empty() {
        Some(a.to_string())
    } else {
        None
    }
}
