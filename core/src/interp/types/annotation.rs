use crate::interp::spice::unwrap_spice;
use crate::interp::value::{type_name, Value};

use super::canonical::{canonical_type, is_known_type};
use super::cast::coerce_to;

pub(crate) fn apply_type_annotation(val: &Value, ann: Option<&str>) -> Result<Value, String> {
    match ann {
        Some(a) if canonical_type(a) == "reciprocal" => coerce_to(&reciprocal(val)?, "rational"),
        Some(a) if is_known_type(a) => coerce_to(val, a),
        Some(a) => apply_unit_annotation(val, a),
        None => Ok(val.clone()),
    }
}

fn reciprocal(val: &Value) -> Result<Value, String> {
    let one = Value::Big(crate::interp::value::Num::Int(dashu::integer::IBig::ONE));
    crate::interp::value_tower::eval_binop_tower(crate::interp::ast::Op::Div, &one, val)
}

pub(crate) fn apply_unit_annotation(val: &Value, unit: &str) -> Result<Value, String> {
    let (raw, _existing_unit) = unwrap_spice(val);
    match raw {
        Value::Number(n) => Ok(Value::Spice(n, unit.to_string())),
        _ => Err(format!(
            "cannot apply unit '{}' to {} {}",
            unit,
            type_name(val),
            val.display()
        )),
    }
}

pub(crate) fn apply_fn_return_type(ret_ty: &Option<String>, val: Value, fn_name: &str) -> Result<Value, String> {
    match ret_ty {
        Some(t) if !matches!(val, Value::Void) => apply_type_annotation(&val, Some(t))
            .map_err(|e| format!("{}() return: {}", fn_name, e)),
        _ => Ok(val),
    }
}
