use std::collections::BTreeMap;
use std::rc::Rc;

use crate::interp::spice::unwrap_spice;
use crate::interp::value::{type_name, Value, TYPE_TAG};
use crate::interp::{Interpreter, StructFields};

use super::canonical::{canonical_type, is_known_type};
use super::cast::coerce_to;

impl Interpreter {
    pub fn apply_annotation(&self, val: &Value, ann: Option<&str>) -> Result<Value, String> {
        match ann {
            None => Ok(val.clone()),
            Some(a) if canonical_type(a) == "reciprocal" => coerce_to(&reciprocal(val)?, "rational"),
            Some(a) if is_known_type(a) => coerce_to(val, a),
            Some(a) if self.enums.contains_key(a) => match val {
                Value::Enum { kind, .. } if kind.as_ref() == a => Ok(val.clone()),
                other => Err(format!(
                    "cannot coerce {} {} to {}",
                    type_name(other),
                    other.display(),
                    a
                )),
            },
            Some(a) => match self.structs.get(a) {
                Some(fields) => self.build_declared_struct(val, a, fields),
                None if self.units_enabled() => apply_unit_annotation(val, a),
                None => coerce_to(val, a),
            },
        }
    }

    pub fn apply_return_annotation(
        &self,
        ret_ty: &Option<String>,
        val: Value,
        fn_name: &str,
    ) -> Result<Value, String> {
        match ret_ty {
            Some(t) if !matches!(val, Value::Void) => self
                .apply_annotation(&val, Some(t))
                .map_err(|e| format!("{}() return: {}", fn_name, e)),
            _ => Ok(val),
        }
    }

    fn build_declared_struct(
        &self,
        val: &Value,
        name: &str,
        declared: &StructFields,
    ) -> Result<Value, String> {
        let Value::Struct(given) = val else {
            return Err(format!(
                "cannot coerce {} {} to {}",
                type_name(val),
                val.display(),
                name
            ));
        };
        for key in given.keys() {
            if key != TYPE_TAG && !declared.iter().any(|(f, _)| f == key) {
                return Err(format!("{} has no field '{}'", name, key));
            }
        }
        let mut built: BTreeMap<String, Value> = BTreeMap::new();
        for (field, field_ty) in declared {
            let Some(v) = given.get(field) else {
                return Err(format!("{} is missing field '{}'", name, field));
            };
            let v = self
                .apply_annotation(v, field_ty.as_deref())
                .map_err(|e| format!("{}.{}: {}", name, field, e))?;
            built.insert(field.clone(), v);
        }
        built.insert(TYPE_TAG.to_string(), Value::Str(name.to_string()));
        Ok(Value::Struct(Rc::new(built)))
    }
}

fn reciprocal(val: &Value) -> Result<Value, String> {
    let one = Value::Big(crate::interp::value::Num::Int(dashu::integer::IBig::ONE));
    crate::interp::value_tower::eval_binop_tower(crate::interp::ast::Op::Div, &one, val)
}

pub(crate) fn apply_unit_annotation(val: &Value, unit: &str) -> Result<Value, String> {
    let (raw, _existing_unit) = unwrap_spice(val);
    match crate::interp::value::Mag::of(&raw) {
        Some(mag) => Ok(Value::Spice(mag, unit.to_string())),
        None => Err(format!(
            "cannot apply unit '{}' to {} {}",
            unit,
            type_name(val),
            val.display()
        )),
    }
}
