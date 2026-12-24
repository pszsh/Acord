use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use serde_json::json;

use dashu::complex::CBig;
use dashu::float::round::mode::HalfAway;
use dashu::float::DBig;
use dashu::integer::IBig;
use dashu::rational::RBig;

use super::ast::LambdaDef;
use super::ring::RingBuf;
use super::spice::format_spice;

pub(crate) type Cplx = CBig<HalfAway, 10>;

pub const TYPE_TAG: &str = "__type";

#[derive(Clone, Debug)]
pub enum Mag {
    Float(f64),
    Exact(Num),
}

impl Mag {
    pub fn of(v: &Value) -> Option<Mag> {
        match v {
            Value::Number(n) => Some(Mag::Float(*n)),
            Value::Big(n) => Some(Mag::Exact(n.clone())),
            _ => None,
        }
    }

    pub fn value(&self) -> Value {
        match self {
            Mag::Float(n) => Value::Number(*n),
            Mag::Exact(n) => Value::Big(n.clone()),
        }
    }

    pub fn is_zero(&self) -> bool {
        match self {
            Mag::Float(n) => *n == 0.0,
            Mag::Exact(n) => n.is_zero(),
        }
    }

    pub fn to_f64(&self) -> f64 {
        match self {
            Mag::Float(n) => *n,
            Mag::Exact(n) => n.to_f64(),
        }
    }

    pub fn display_with(&self, unit: &str, notation: Notation) -> String {
        let shown = crate::interp::spice::shown_unit(unit);
        match self {
            Mag::Float(n) if notation == Notation::Scientific => {
                format!("{}{}{}", format_scientific(*n), crate::interp::spice::unit_separator(&shown), shown)
            }
            Mag::Float(n) => format_spice(*n, unit),
            Mag::Exact(n) => {
                let body = n.display();
                let glue = matches!(n, Num::Int(_))
                    && crate::interp::spice::unit_separator(&shown).is_empty();
                let sep = if glue { "" } else { " " };
                format!("{}{}{}", body, sep, shown)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum Num {
    Int(IBig),
    Ratio(RBig),
    Real(DBig),
    Complex(Box<Value>, Box<Value>),
}

pub type Shared<V> = imbl::GenericHashMap<String, V, std::hash::RandomState, imbl::shared_ptr::RcK>;

#[derive(Clone, Debug, Default)]
pub struct Vars(Shared<Rc<Value>>);

type Entry<'a> = (&'a String, &'a Rc<Value>);

fn entry<'a>((name, value): Entry<'a>) -> (&'a String, &'a Value) {
    (name, value)
}

fn unshared(value: Rc<Value>) -> Value {
    Rc::try_unwrap(value).unwrap_or_else(|shared| (*shared).clone())
}

impl Vars {
    pub fn new() -> Self {
        Vars(Shared::new())
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name).map(|value| &**value)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Value> {
        self.0.get_mut(name).map(Rc::make_mut)
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    pub fn insert(&mut self, name: String, value: Value) -> Option<Value> {
        self.0.insert(name, Rc::new(value)).map(unshared)
    }

    pub fn remove(&mut self, name: &str) -> Option<Value> {
        self.0.remove(name).map(unshared)
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.0.iter().map(entry)
    }
}

impl Extend<(String, Value)> for Vars {
    fn extend<I: IntoIterator<Item = (String, Value)>>(&mut self, items: I) {
        for (name, value) in items {
            self.insert(name, value);
        }
    }
}

impl<'a> IntoIterator for &'a Vars {
    type Item = (&'a String, &'a Value);
    type IntoIter = std::iter::Map<imbl::hashmap::Iter<'a, String, Rc<Value>, imbl::shared_ptr::RcK>, fn(Entry<'a>) -> (&'a String, &'a Value)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(entry)
    }
}

#[derive(Clone, Debug)]
pub enum FnRef {
    Named(String),
    Lambda { def: Rc<LambdaDef>, captured: Vars },
}

impl FnRef {
    pub fn label(&self) -> String {
        match self {
            FnRef::Named(n) => format!("fn {}", n),
            FnRef::Lambda { def, .. } => format!("|{}|", def.params.join(", ")),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Value {
    Number(f64),
    Big(Num),
    Bool(bool),
    Str(String),
    Array(Vec<Value>),
    Struct(Rc<BTreeMap<String, Value>>),
    Enum { kind: Rc<str>, variant: Rc<str> },
    Ring(Rc<RefCell<RingBuf>>),
    Fn(Rc<FnRef>),
    Object(super::extension::Object),
    /// scalar paired with a unit label, produced by SPICE literals like `1nF`.
    Spice(Mag, String),
    Void,
    Error(String),
}

impl Value {
    pub fn display(&self) -> String {
        self.shown(Notation::Plain)
    }

    pub fn shown(&self, notation: Notation) -> String {
        self.shown_on(notation, &mut Vec::new())
    }

    pub(crate) fn element_on(&self, notation: Notation, path: &mut Vec<*const ()>) -> String {
        match self {
            Value::Str(s) => format!("\"{}\"", s),
            Value::Void => "null".to_string(),
            other => other.shown_on(notation, path),
        }
    }

    fn shown_on(&self, notation: Notation, path: &mut Vec<*const ()>) -> String {
        match self {
            Value::Number(n) => notation.number(*n),
            Value::Big(n) => n.display(),
            Value::Bool(b) => b.to_string(),
            Value::Str(s) => s.clone(),
            Value::Array(items) => {
                let inner: Vec<String> = items.iter().map(|v| v.element_on(notation, path)).collect();
                format!("[{}]", inner.join(", "))
            }
            Value::Spice(n, unit) => n.display_with(unit, notation),
            Value::Ring(r) => {
                let at = Rc::as_ptr(r) as *const ();
                if path.contains(&at) {
                    return "ring(...)".to_string();
                }
                path.push(at);
                let shown = r.borrow().display_on(path);
                path.pop();
                shown
            }
            Value::Fn(f) => f.label(),
            Value::Object(object) => match object.displayed(super::DisplayFormat::Inline) {
                Some(shown) => shown.shown_on(notation, path),
                None => format!("<{}>", object.name()),
            },
            Value::Struct(map) => {
                let parts: Vec<String> = map.iter()
                    .filter(|(k, _)| k.as_str() != TYPE_TAG)
                    .map(|(k, v)| format!("{}: {}", k, v.element_on(notation, path)))
                    .collect();
                let body = format!("{{{}}}", parts.join(", "));
                match map.get(TYPE_TAG) {
                    Some(Value::Str(name)) => format!("{} {}", name, body),
                    _ => body,
                }
            }
            Value::Enum { kind, variant } => format!("{}::{}", kind, variant),
            Value::Void => String::new(),
            Value::Error(e) => format!("error: {}", e),
        }
    }

    pub fn is_error(&self) -> bool {
        matches!(self, Value::Error(_))
    }

    pub fn truthy(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.0,
            Value::Big(n) => !n.is_zero(),
            Value::Spice(n, _) => !n.is_zero(),
            Value::Str(s) => !s.is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Ring(r) => r.borrow().len > 0,
            Value::Fn(_) => true,
            Value::Struct(s) => !s.is_empty(),
            Value::Enum { .. } => true,
            Value::Object(_) => true,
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
            Num::Real(f) => super::value_tower::real_to_f64(f),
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

const SHOWN_DECIMALS: i32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notation {
    Plain,
    Metric,
    Scientific,
}

impl Notation {
    fn number(self, n: f64) -> String {
        match self {
            Notation::Plain => format_number(n),
            Notation::Metric => format_spice(n, ""),
            Notation::Scientific => format_scientific(n),
        }
    }
}

pub fn format_scientific(n: f64) -> String {
    if n == 0.0 || !n.is_finite() {
        return format_number(n);
    }
    let shown = format!("{:.*e}", SHOWN_DECIMALS as usize, n);
    let (mantissa, exponent) = shown.split_once('e').expect("an e-formatted number has an exponent");
    format!("{}e{}", mantissa.trim_end_matches('0').trim_end_matches('.'), exponent)
}

pub fn format_number(n: f64) -> String {
    if n == n.trunc() && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    let leading_zeros = -1 - n.abs().log10().floor() as i32;
    let decimals = SHOWN_DECIMALS.max(SHOWN_DECIMALS + leading_zeros);
    let s = format!("{:.*}", decimals as usize, n);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// names the kind of a Value for error messages and dispatch.
pub fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Number(_) => "number",
        Value::Big(n) => n.kind_name(),
        Value::Spice(_, _) => "spice",
        Value::Bool(_) => "bool",
        Value::Str(_) => "str",
        Value::Array(_) => "array",
        Value::Ring(_) => "ring",
        Value::Fn(_) => "fn",
        Value::Struct(_) => "struct",
        Value::Enum { .. } => "enum",
        Value::Object(_) => "object",
        Value::Void => "void",
        Value::Error(_) => "error",
    }
}

pub fn builtin_constant(name: &str) -> Option<Value> {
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
        (Value::Object(x), Value::Object(y)) => x.equal(y),
        (
            Value::Enum { kind: ak, variant: av },
            Value::Enum { kind: bk, variant: bv },
        ) => ak == bk && av == bv,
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

pub fn display_value_with_type(val: &Value, type_ann: Option<&str>) -> String {
    match (val, type_ann) {
        (Value::Number(n), Some("int")) => format!("{}", *n as i64),
        _ => val.display(),
    }
}

impl Value {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            Value::Big(Num::Complex(_, _)) => None,
            Value::Big(n) => Some(n.to_f64()),
            _ => None,
        }
    }

    pub fn tower_encode(&self) -> Option<String> {
        match self {
            Value::Big(_) => Some(tower_to_json(self)?.to_string()),
            _ => None,
        }
    }

    pub fn tower_decode(s: &str) -> Option<Value> {
        let parsed: serde_json::Value = serde_json::from_str(s).ok()?;
        match json_to_tower(&parsed)? {
            v @ Value::Big(_) => Some(v),
            _ => None,
        }
    }

    pub fn complex(re: Value, im: Value) -> Result<Value, String> {
        super::value_tower::make_complex(re, im)
    }

    pub fn complex_parts(&self) -> Option<(Value, Value)> {
        match self {
            Value::Big(Num::Complex(re, im)) => Some(((**re).clone(), (**im).clone())),
            _ => None,
        }
    }
}

fn tower_to_json(v: &Value) -> Option<serde_json::Value> {
    match v {
        Value::Number(n) => Some(json!({"t": "f64", "v": n.to_string()})),
        Value::Array(items) => {
            let parts: Option<Vec<serde_json::Value>> = items.iter().map(tower_to_json).collect();
            Some(json!({"t": "array", "v": parts?}))
        }
        Value::Big(Num::Int(i)) => Some(json!({"t": "int", "v": i.to_string()})),
        Value::Big(Num::Ratio(r)) => Some(json!({"t": "ratio", "v": r.to_string()})),
        Value::Big(Num::Real(f)) => Some(json!({"t": "real", "v": f.to_string()})),
        Value::Big(Num::Complex(re, im)) => {
            Some(json!({"t": "complex", "re": tower_to_json(re)?, "im": tower_to_json(im)?}))
        }
        _ => None,
    }
}

fn json_to_tower(j: &serde_json::Value) -> Option<Value> {
    match j.get("t")?.as_str()? {
        "f64" => j.get("v")?.as_str()?.parse::<f64>().ok().map(Value::Number),
        "array" => {
            let items: Option<Vec<Value>> = j.get("v")?.as_array()?.iter().map(json_to_tower).collect();
            Some(Value::Array(items?))
        }
        "int" => Some(Value::Big(Num::Int(j.get("v")?.as_str()?.parse::<IBig>().ok()?))),
        "ratio" => Some(Value::Big(Num::Ratio(parse_ratio(j.get("v")?.as_str()?)?))),
        "real" => {
            let f = j.get("v")?.as_str()?.parse::<DBig>().ok()?;
            Some(Value::Big(Num::Real(super::value_tower::at_prec(f))))
        }
        "complex" => {
            let re = json_to_tower(j.get("re")?)?;
            let im = json_to_tower(j.get("im")?)?;
            super::value_tower::make_complex(re, im).ok()
        }
        _ => None,
    }
}

fn parse_ratio(s: &str) -> Option<RBig> {
    match s.split_once('/') {
        Some((n, d)) => {
            let n = n.trim().parse::<IBig>().ok()?;
            let d = d.trim().parse::<IBig>().ok()?;
            if d == IBig::ZERO {
                return None;
            }
            Some(RBig::from(n) / RBig::from(d))
        }
        None => Some(RBig::from(s.trim().parse::<IBig>().ok()?)),
    }
}

#[cfg(test)]
mod vars_tests {
    use super::*;

    fn numbers(n: usize) -> Value {
        Value::Array((0..n).map(|i| Value::Number(i as f64)).collect())
    }

    #[test]
    fn a_copy_of_the_variables_shares_them_until_one_is_written() {
        let mut original = Vars::new();
        original.insert("xs".to_string(), numbers(3));
        original.insert("k".to_string(), Value::Number(1.0));
        let mut copy = original.clone();
        copy.insert("k".to_string(), Value::Number(2.0));
        let shared = std::ptr::eq(original.get("xs").unwrap(), copy.get("xs").unwrap());
        if let Some(Value::Array(items)) = copy.get_mut("xs") {
            items.push(Value::Number(9.0));
        }
        let parted = std::ptr::eq(original.get("xs").unwrap(), copy.get("xs").unwrap());
        let shown = |vars: &Vars| (vars.get("xs").unwrap().display(), vars.get("k").unwrap().display());
        assert_eq!(
            (shared, parted, shown(&original), shown(&copy)),
            (true, false, ("[0, 1, 2]".to_string(), "1".to_string()), ("[0, 1, 2, 9]".to_string(), "2".to_string())),
        );
    }
}

#[cfg(test)]
mod tower_surface_tests {
    use super::*;
    use crate::interp::Interpreter;

    fn eval_big(src: &str) -> Value {
        let mut i = Interpreter::new();
        i.switch(crate::interp::enables::BIGNUM, true);
        i.eval(src).unwrap()
    }

    #[test]
    fn as_f64_reads_reals_rejects_complex_and_nonnumbers() {
        assert_eq!(Value::Number(3.5).as_f64(), Some(3.5));
        assert_eq!(eval_big("big(5)").as_f64(), Some(5.0));
        assert_eq!(eval_big("rational(1,2)").as_f64(), Some(0.5));
        assert_eq!(eval_big("3;;4").as_f64(), None);
        assert_eq!(Value::Str("x".into()).as_f64(), None);
    }

    fn real_of(src: &str) -> DBig {
        match eval_big(src) {
            Value::Big(Num::Real(real)) => real,
            other => panic!("{src} is a {}, not a real", type_name(&other)),
        }
    }

    #[test]
    fn a_real_reads_back_as_the_nearest_f64_and_a_tie_rounds_away_from_zero() {
        let short_subnormal = Value::Big(Num::Real(DBig::from_parts(IBig::from(169529320632287u64), -322)));
        let read = [
            eval_big("real(1) / 3"),
            eval_big("-real(1) / 3"),
            eval_big("real(1) / 3 / 10^200"),
            eval_big("real(1) / 3 / 10^315"),
            short_subnormal,
            eval_big("real(9007199254740993) - real(1) / 10^20"),
            eval_big("real(9007199254740993)"),
        ]
        .map(|real| real.as_f64());
        assert_eq!(
            read,
            [
                Some(0.3333333333333333),
                Some(-0.3333333333333333),
                Some(3.3333333333333335e-201),
                Some(3.33333334e-316),
                Some(1.69529320632287e-308),
                Some(9007199254740992.0),
                Some(9007199254740994.0),
            ]
        );
    }

    #[test]
    fn a_long_real_in_the_normal_range_is_read_from_its_leading_bits_and_a_tie_or_a_subnormal_is_not() {
        let read = ["real(1) / 3", "real(9007199254740993)", "real(1) / 3 / 10^315"]
            .map(|src| crate::interp::value_tower::nearest_f64(&real_of(src)));
        assert_eq!(read, [Some(0.3333333333333333), None, None]);
    }

    #[test]
    fn tower_codec_round_trips_every_rung() {
        for src in [
            "big(2)^100",
            "rational(1,3)+rational(1,6)",
            "real(0.1)+real(0.2)",
            "3;;4",
            "[9,7,6];;[5,4,3]",
        ] {
            let v = eval_big(src);
            let s = v.tower_encode().expect("encode");
            let back = Value::tower_decode(&s).expect("decode");
            assert_eq!(v.display(), back.display(), "round-trip of {src}");
        }
    }

    #[test]
    fn tower_encode_is_none_for_plain_and_decode_rejects_junk() {
        assert_eq!(Value::Number(1.0).tower_encode(), None);
        assert_eq!(Value::Str("x".into()).tower_encode(), None);
        assert!(Value::tower_decode("not json").is_none());
        assert!(Value::tower_decode("{\"t\":\"f64\",\"v\":\"1\"}").is_none());
    }

    #[test]
    fn complex_construct_and_inspect() {
        let c = Value::complex(Value::Number(3.0), Value::Number(4.0)).unwrap();
        assert_eq!(c.display(), "3+4i");
        let (re, im) = c.complex_parts().unwrap();
        assert_eq!(re.as_f64(), Some(3.0));
        assert_eq!(im.as_f64(), Some(4.0));
        assert!(Value::Number(1.0).complex_parts().is_none());
    }
}
