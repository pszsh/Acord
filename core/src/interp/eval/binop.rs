
use crate::interp::ast::{Expr, Op};
use crate::interp::spice::{
    combine_unit_additive, combine_unit_div, combine_unit_mul, combine_unit_pow,
    retag_spice, temperature_to_kelvin, unwrap_spice,
};
use crate::interp::enables;
use crate::interp::value::{format_number, type_name, Value};
use crate::interp::value_tower::{exact_whole, EXACT_IN_F64};
use crate::interp::Interpreter;

impl Interpreter {
    pub(crate) fn eval_binop(&mut self, op: &Op, lhs: &Expr, rhs: &Expr, depth: u32) -> Result<Value, String> {
        if matches!(op, Op::And) {
            let l = self.eval_expr(lhs, depth)?;
            if !l.truthy() { return Ok(Value::Bool(false)); }
            let r = self.eval_expr(rhs, depth)?;
            return Ok(Value::Bool(r.truthy()));
        }
        if matches!(op, Op::Or) {
            let l = self.eval_expr(lhs, depth)?;
            if l.truthy() { return Ok(Value::Bool(true)); }
            let r = self.eval_expr(rhs, depth)?;
            return Ok(Value::Bool(r.truthy()));
        }

        let l_raw = self.eval_expr(lhs, depth)?;
        let r_raw = self.eval_expr(rhs, depth)?;
        self.binop_values(op, l_raw, r_raw, depth)
    }

    pub fn binop_values(&mut self, op: &Op, l_raw: Value, r_raw: Value, depth: u32) -> Result<Value, String> {
        if *op == Op::RustDiv {
            return match crate::interp::value_tower::rust_quotient(&l_raw, &r_raw) {
                Some(quotient) => quotient,
                None => self.binop_values(&Op::Div, l_raw, r_raw, depth),
            };
        }
        self.within_number_limit(*op, &l_raw, &r_raw)?;
        if let (Value::Number(a), Value::Number(b)) = (&l_raw, &r_raw)
            && let Some(done) = self.numbers(*op, *a, *b)
        {
            return done;
        }
        if let Some(res) = self.try_binop_overload(*op, &l_raw, &r_raw, depth) {
            return res;
        }
        let aggregates = matches!(
            (&l_raw, &r_raw),
            (Value::Array(_), Value::Array(_))
                | (Value::Struct(_), Value::Struct(_))
                | (Value::Enum { .. }, Value::Enum { .. })
        );
        if matches!(op, Op::Eq | Op::Neq) && aggregates {
            let equal = self.equal(&l_raw, &r_raw, depth)?;
            return Ok(Value::Bool(equal == matches!(op, Op::Eq)));
        }
        if let (Op::Eq | Op::Neq, Value::Object(a), Value::Object(b)) = (op, &l_raw, &r_raw) {
            return Ok(Value::Bool(a.equal(b) == matches!(op, Op::Eq)));
        }

        let (l, l_unit) = unwrap_spice(&l_raw);
        let (r, r_unit) = unwrap_spice(&r_raw);
        let had_unit = l_unit.is_some() || r_unit.is_some();
        if op.is_bitwise() {
            if had_unit {
                return Err(crate::interp::errors::bitwise_on_units(crate::interp::unparse::op_glyph(*op)));
            }
            return crate::interp::value_tower::bitwise(*op, &l, &r);
        }
        let la = l_unit.unwrap_or_default();
        let ra = r_unit.unwrap_or_default();
        if !la.is_empty() && !ra.is_empty() && la != ra {
            match op {
                Op::Add | Op::Sub | Op::Mod | Op::Lt | Op::Gt | Op::Lte | Op::Gte => {
                    return Err(crate::interp::errors::different_units(&la, &ra));
                }
                Op::Eq | Op::Neq => return Ok(Value::Bool(*op == Op::Neq)),
                _ => {}
            }
        }

        if matches!(op, Op::Mul) {
            let affine = if la.is_empty() {
                temperature_to_kelvin(&ra).map(|aff| (&l, aff))
            } else if ra.is_empty() {
                temperature_to_kelvin(&la).map(|aff| (&r, aff))
            } else {
                None
            };
            if let Some((Value::Number(reading), (scale, offset))) = affine {
                return Ok(Value::Spice(
                    crate::interp::value::Mag::Float(reading * scale + offset),
                    "K".to_string(),
                ));
            }
        }
        let unit_after: Option<String> = if !had_unit {
            None
        } else {
            match op {
                Op::Add | Op::Sub | Op::Mod => combine_unit_additive(&la, &ra),
                Op::Mul => combine_unit_mul(&la, &ra),
                Op::Div => combine_unit_div(&la, &ra),
                Op::Pow => {
                    if let Value::Number(e) = r {
                        combine_unit_pow(&la, e)
                    } else if la.is_empty() {
                        None
                    } else {
                        Some(la.clone())
                    }
                }
                _ => None,
            }
        };

        let tower_op = (crate::interp::value_tower::is_tower(&l)
            || crate::interp::value_tower::is_tower(&r))
            && crate::interp::value_tower::is_numeric(&l)
            && crate::interp::value_tower::is_numeric(&r);
        if tower_op {
            let out = crate::interp::value_tower::eval_binop_tower(*op, &l, &r)?;
            return Ok(retag_spice(out, unit_after.filter(|u| !u.is_empty())));
        }

        let result = match (op, &l, &r) {
            (_, Value::Number(a), Value::Number(b)) if let Some(done) = self.numbers(*op, *a, *b) => done,

            (Op::Add, Value::Str(a), Value::Str(b)) => Ok(Value::Str(format!("{}{}", a, b))),
            (Op::Add, Value::Str(a), Value::Number(b)) => Ok(Value::Str(format!("{}{}", a, format_number(*b)))),
            (Op::Add, Value::Number(a), Value::Str(b)) => Ok(Value::Str(format!("{}{}", format_number(*a), b))),
            (Op::Add, Value::Str(a), Value::Bool(b)) => Ok(Value::Str(format!("{}{}", a, b))),
            (Op::Add, Value::Bool(a), Value::Str(b)) => Ok(Value::Str(format!("{}{}", a, b))),
            (Op::Add, Value::Str(s), other) => Ok(Value::Str(format!("{}{}", s, other.display()))),
            (Op::Add, other, Value::Str(s)) => Ok(Value::Str(format!("{}{}", other.display(), s))),
            (Op::Add, Value::Array(a), Value::Array(b)) => {
                let mut out = a.clone();
                out.extend(b.iter().cloned());
                Ok(Value::Array(out))
            }
            (Op::Add, Value::Array(a), other) => {
                let mut out = a.clone();
                out.push(other.clone());
                Ok(Value::Array(out))
            }
            (Op::Add, other, Value::Array(a)) => {
                let mut out = vec![other.clone()];
                out.extend(a.iter().cloned());
                Ok(Value::Array(out))
            }

            (Op::Eq, Value::Str(a), Value::Str(b)) => Ok(Value::Bool(a == b)),
            (Op::Eq, Value::Bool(a), Value::Bool(b)) => Ok(Value::Bool(a == b)),
            (Op::Eq, _, _) => Ok(Value::Bool(false)),

            (Op::Neq, Value::Str(a), Value::Str(b)) => Ok(Value::Bool(a != b)),
            (Op::Neq, Value::Bool(a), Value::Bool(b)) => Ok(Value::Bool(a != b)),
            (Op::Neq, _, _) => Ok(Value::Bool(true)),

            _ => Err(format!("type error: cannot apply {:?} to {:?} and {:?}", op, type_name(&l), type_name(&r))),
        };
        Ok(retag_spice(result?, unit_after))
    }

    pub(crate) fn within_number_limit(&self, op: Op, l: &Value, r: &Value) -> Result<(), String> {
        let Some(most) = self.limits.number_digits else { return Ok(()) };
        match crate::interp::value_tower::digits_of_result(op, l, r) {
            Some(digits) if digits > most => Err(crate::interp::errors::number_too_long(digits, most)),
            _ => Ok(()),
        }
    }

    pub fn same(&mut self, a: &Value, b: &Value) -> Result<bool, String> {
        self.equal(a, b, 0)
    }

    fn equal(&mut self, a: &Value, b: &Value, depth: u32) -> Result<bool, String> {
        match (a, b) {
            (Value::Array(xs), Value::Array(ys)) => {
                if xs.len() != ys.len() {
                    return Ok(false);
                }
                for (x, y) in xs.iter().zip(ys) {
                    if !self.equal(x, y, depth)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (Value::Struct(x), Value::Struct(y)) => {
                if let Some(decided) = self.try_binop_overload(Op::Eq, a, b, depth) {
                    return decided.map(|v| v.truthy());
                }
                if !x.keys().eq(y.keys()) {
                    return Ok(false);
                }
                for (x, y) in x.values().zip(y.values()) {
                    if !self.equal(x, y, depth)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (
                Value::Enum { kind: ak, variant: av },
                Value::Enum { kind: bk, variant: bv },
            ) => Ok(ak == bk && av == bv),
            _ => self.binop_values(&Op::Eq, a.clone(), b.clone(), depth).map(|v| v.truthy()),
        }
    }

    fn numbers(&self, op: Op, a: f64, b: f64) -> Option<Result<Value, String>> {
        Some(match op {
            Op::Add => Ok(self.number_result(op, a, b, a + b)),
            Op::Sub => Ok(self.number_result(op, a, b, a - b)),
            Op::Mul => Ok(self.number_result(op, a, b, a * b)),
            Op::Div if b == 0.0 => Err(crate::interp::errors::division_by_zero()),
            Op::Div => Ok(Value::Number(a / b)),
            Op::Mod if b == 0.0 => Err(crate::interp::errors::modulo_by_zero()),
            Op::Mod => Ok(Value::Number(a % b)),
            Op::Pow => {
                let base = match a == 0.0 && !self.on(enables::F64) {
                    true => 0.0,
                    false => a,
                };
                Ok(self.number_result(op, base, b, crate::interp::powi::pow_f64(base, b)))
            }
            Op::Lt => Ok(Value::Bool(a < b)),
            Op::Gt => Ok(Value::Bool(a > b)),
            Op::Lte => Ok(Value::Bool(a <= b)),
            Op::Gte => Ok(Value::Bool(a >= b)),
            Op::Eq => Ok(Value::Bool(a == b)),
            Op::Neq => Ok(Value::Bool(a != b)),
            _ => return None,
        })
    }

    fn number_result(&self, op: Op, a: f64, b: f64, rounded: f64) -> Value {
        let past_exact = rounded.abs() >= EXACT_IN_F64 as f64 && !self.on(enables::F64);
        past_exact.then(|| exact_whole(op, a, b)).flatten().unwrap_or(Value::Number(rounded))
    }

    /// dispatches a binary operator to a struct's impl method or an object kind's operator.
    fn try_binop_overload(&mut self, op: Op, left: &Value, right: &Value, depth: u32)
        -> Option<Result<Value, String>>
    {
        if let Value::Struct(s) = left {
            let tag = s.get(crate::interp::value::TYPE_TAG).and_then(|v| match v {
                Value::Str(s) => Some(s.clone()),
                _ => None,
            });
            if let (Some(tag), Some(method)) = (tag, op.overload_method())
                && let Some(fndef) = self.methods.get(&(tag.clone(), method.to_string())).cloned()
            {
                return Some(self.call_method(&tag, method, &fndef, &[left.clone(), right.clone()], 0, depth));
            }
        }
        let operators = [left, right].into_iter().filter_map(|side| match side {
            Value::Object(object) => object.operator(),
            _ => None,
        });
        for operator in operators.collect::<Vec<_>>() {
            if let Some(result) = operator(self, op, left, right, depth) {
                return Some(result);
            }
        }
        None
    }

    /// dispatches a unary operator to a struct's impl method or an object kind's operator.
    pub(crate) fn try_unop_overload(&mut self, op: Op, operand: &Value, depth: u32)
        -> Option<Result<Value, String>>
    {
        if let Value::Struct(s) = operand {
            let tag = s.get(crate::interp::value::TYPE_TAG).and_then(|v| match v {
                Value::Str(s) => Some(s.clone()),
                _ => None,
            });
            if let (Some(tag), Some(method)) = (tag, op.overload_method())
                && let Some(fndef) = self.methods.get(&(tag.clone(), method.to_string())).cloned()
            {
                return Some(self.call_method(&tag, method, &fndef, std::slice::from_ref(operand), 0, depth));
            }
        }
        match operand {
            Value::Object(object) => object.clone().unary(self, op, depth),
            _ => None,
        }
    }
}
