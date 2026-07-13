use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use dashu::complex::CBig;
use dashu::float::round::mode::HalfAway;
use dashu::float::DBig;
use dashu::integer::IBig;
use dashu::rational::RBig;

use super::ring::RingBuf;
use super::spice::format_spice;

pub(crate) type Cplx = CBig<HalfAway, 10>;

#[derive(Clone, Debug)]
pub enum Num {
    Int(IBig),
    Ratio(RBig),
    Real(DBig),
    Complex(Box<Value>, Box<Value>),
}

#[derive(Clone, Debug)]
pub enum Value {
    Number(f64),
    Big(Num),
    Bool(bool),
    Str(String),
    Array(Vec<Value>),
    Struct(Rc<RefCell<BTreeMap<String, Value>>>),
    Ring(Rc<RefCell<RingBuf>>),
    Extern(ExternHandle),
    /// scalar paired with a unit label, produced by SPICE literals like `1nF`.
    Spice(f64, String),
    Void,
    Error(String),
}

/// opaque handle for an embedder-owned object, addressed by kind and id.
#[derive(Clone, Debug)]
pub struct ExternHandle {
    pub kind: String,
    pub id: u64,
}

impl Value {
    pub fn display(&self) -> String {
        match self {
            Value::Number(n) => format_number(*n),
            Value::Big(n) => n.display(),
            Value::Bool(b) => b.to_string(),
            Value::Str(s) => s.clone(),
            Value::Array(items) => {
                let inner: Vec<String> = items.iter().map(|v| match v {
                    Value::Str(s) => format!("\"{}\"", s),
                    Value::Void => "null".to_string(),
                    other => other.display(),
                }).collect();
                format!("[{}]", inner.join(", "))
            }
            Value::Spice(n, unit) => format_spice(*n, unit),
            Value::Ring(r) => r.borrow().display(),
            Value::Extern(h) => format!("<{} #{}>", h.kind, h.id),
            Value::Struct(s) => {
                let map = s.borrow();
                let parts: Vec<String> = map.iter().map(|(k, v)| {
                    let rendered = match v {
                        Value::Str(s) => format!("\"{}\"", s),
                        Value::Void => "null".to_string(),
                        other => other.display(),
                    };
                    format!("{}: {}", k, rendered)
                }).collect();
                format!("{{{}}}", parts.join(", "))
            }
            Value::Void => String::new(),
            Value::Error(e) => format!("error: {}", e),
        }
    }

    pub fn is_error(&self) -> bool {
        matches!(self, Value::Error(_))
    }

    pub(crate) fn truthy(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.0,
            Value::Big(n) => !n.is_zero(),
            Value::Spice(n, _) => *n != 0.0,
            Value::Str(s) => !s.is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Ring(r) => r.borrow().len > 0,
            Value::Struct(s) => !s.borrow().is_empty(),
            Value::Extern(_) => true,
            Value::Void => false,
            Value::Error(_) => false,
        }
    }
}

impl Num {
    pub(crate) fn to_f64(&self) -> f64 {
        match self {
            Num::Int(i) => i.to_f64().value(),
            Num::Ratio(r) => r.to_f64().value(),
            Num::Real(f) => f.to_f64().value(),
            Num::Complex(re, _) => scalar_of(re),
        }
    }

    pub(crate) fn is_zero(&self) -> bool {
        match self {
            Num::Int(i) => i == &IBig::ZERO,
            Num::Ratio(r) => r == &RBig::ZERO,
            Num::Real(f) => f == &DBig::ZERO,
            Num::Complex(re, im) => super::value_tower::complex_is_zero(re, im),
        }
    }

    pub(crate) fn kind_name(&self) -> &'static str {
        match self {
            Num::Int(_) => "bigint",
            Num::Ratio(_) => "rational",
            Num::Real(_) => "real",
            Num::Complex(_, _) => "complex",
        }
    }

    pub(crate) fn display(&self) -> String {
        match self {
            Num::Int(i) => i.to_string(),
            Num::Ratio(r) => r.to_string(),
            Num::Real(f) => f.to_string(),
            Num::Complex(re, im) => super::value_tower::complex_display(re, im),
        }
    }
}

pub(crate) fn format_number(n: f64) -> String {
    if n == n.trunc() && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        let s = format!("{:.10}", n);
        let s = s.trim_end_matches('0');
        let s = s.trim_end_matches('.');
        s.to_string()
    }
}

/// names the kind of a Value for error messages and dispatch.
pub(crate) fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Number(_) => "number",
        Value::Big(n) => n.kind_name(),
        Value::Spice(_, _) => "spice",
        Value::Bool(_) => "bool",
        Value::Str(_) => "str",
        Value::Array(_) => "array",
        Value::Ring(_) => "ring",
        Value::Struct(_) => "struct",
        Value::Extern(_) => "extern",
        Value::Void => "void",
        Value::Error(_) => "error",
    }
}

pub(crate) fn builtin_constant(name: &str) -> Option<Value> {
    match name {
        "pi" => Some(Value::Number(std::f64::consts::PI)),
        "e" => Some(Value::Number(std::f64::consts::E)),
        _ => None,
    }
}

pub(crate) fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => x == y,
        _ if is_numeric(a) && is_numeric(b) => super::value_tower::num_eq(a, b),
        _ => false,
    }
}

pub(crate) fn is_numeric(v: &Value) -> bool {
    matches!(v, Value::Number(_) | Value::Big(_))
}

/// extracts the numeric scalar from a plain Number or spice-tagged 2-tuple.
pub(crate) fn scalar_of(v: &Value) -> f64 {
    match v {
        Value::Number(n) => *n,
        Value::Big(n) => n.to_f64(),
        Value::Array(a) if a.len() == 2 => match &a[0] {
            Value::Number(n) => *n,
            _ => 0.0,
        },
        _ => 0.0,
    }
}

/// Value rendering with int-annotation override.
pub fn display_value_with_type(val: &Value, type_ann: Option<&str>) -> String {
    match (val, type_ann) {
        (Value::Number(n), Some("int")) => format!("{}", *n as i64),
        _ => val.display(),
    }
}
