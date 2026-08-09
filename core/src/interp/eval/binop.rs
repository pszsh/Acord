use crate::interp::ast::{Expr, Op};
use crate::interp::spice::{
    combine_unit_additive, combine_unit_div, combine_unit_mul, combine_unit_pow,
    retag_spice, temperature_to_kelvin, unwrap_spice,
};
use crate::interp::value::{format_number, type_name, Value};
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

        if let Some(res) = self.try_binop_overload(*op, &l_raw, &r_raw, depth) {
            return res;
        }

        let (l, l_unit) = unwrap_spice(&l_raw);
        let (r, r_unit) = unwrap_spice(&r_raw);
        let had_unit = l_unit.is_some() || r_unit.is_some();
        let la = l_unit.unwrap_or_default();
        let ra = r_unit.unwrap_or_default();

        if matches!(op, Op::Mul) {
            let affine = if la.is_empty() {
                temperature_to_kelvin(&ra).map(|aff| (&l, aff))
            } else if ra.is_empty() {
                temperature_to_kelvin(&la).map(|aff| (&r, aff))
            } else {
                None
            };
            if let Some((Value::Number(reading), (scale, offset))) = affine {
                return Ok(Value::Spice(reading * scale + offset, "K".to_string()));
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
            if let (Some(u), Value::Big(_)) = (&unit_after, &out) {
                if !u.is_empty() {
                    return Err(format!("cannot attach unit '{}' to a {} result", u, type_name(&out)));
                }
            }
            return Ok(out);
        }

        let result = match (op, &l, &r) {
            (Op::Add, Value::Number(a), Value::Number(b)) => Ok(Value::Number(a + b)),
            (Op::Sub, Value::Number(a), Value::Number(b)) => Ok(Value::Number(a - b)),
            (Op::Mul, Value::Number(a), Value::Number(b)) => Ok(Value::Number(a * b)),
            (Op::Div, Value::Number(_), Value::Number(b)) if *b == 0.0 => Err("division by zero".into()),
            (Op::Div, Value::Number(a), Value::Number(b)) => Ok(Value::Number(a / b)),
            (Op::Mod, Value::Number(a), Value::Number(b)) => Ok(Value::Number(a % b)),
            (Op::Pow, Value::Number(a), Value::Number(b)) => {
                Ok(Value::Number(crate::interp::powi::pow_f64(*a, *b)))
            }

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

            (Op::Lt, Value::Number(a), Value::Number(b)) => Ok(Value::Bool(a < b)),
            (Op::Gt, Value::Number(a), Value::Number(b)) => Ok(Value::Bool(a > b)),
            (Op::Lte, Value::Number(a), Value::Number(b)) => Ok(Value::Bool(a <= b)),
            (Op::Gte, Value::Number(a), Value::Number(b)) => Ok(Value::Bool(a >= b)),

            (Op::Eq, Value::Number(a), Value::Number(b)) => Ok(Value::Bool(a == b)),
            (Op::Eq, Value::Str(a), Value::Str(b)) => Ok(Value::Bool(a == b)),
            (Op::Eq, Value::Bool(a), Value::Bool(b)) => Ok(Value::Bool(a == b)),
            (Op::Eq, _, _) => Ok(Value::Bool(false)),

            (Op::Neq, Value::Number(a), Value::Number(b)) => Ok(Value::Bool(a != b)),
            (Op::Neq, Value::Str(a), Value::Str(b)) => Ok(Value::Bool(a != b)),
            (Op::Neq, Value::Bool(a), Value::Bool(b)) => Ok(Value::Bool(a != b)),
            (Op::Neq, _, _) => Ok(Value::Bool(true)),

            _ => Err(format!("type error: cannot apply {:?} to {:?} and {:?}", op, type_name(&l), type_name(&r))),
        };
        Ok(retag_spice(result?, unit_after))
    }

    /// dispatches a binary operator to a typed operand's impl method or an extern hook.
    fn try_binop_overload(&mut self, op: Op, left: &Value, right: &Value, depth: u32)
        -> Option<Result<Value, String>>
    {
        if let Value::Struct(s) = left {
            let tag = s.borrow().get("__type").and_then(|v| match v {
                Value::Str(s) => Some(s.clone()),
                _ => None,
            });
            if let (Some(tag), Some(method)) = (tag, op.overload_method()) {
                if let Some(fndef) = self.methods.get(&(tag, method.to_string())).cloned() {
                    return Some(self.call_fndef(&fndef, &[left.clone(), right.clone()], depth));
                }
            }
        }
        if matches!(left, Value::Extern(_)) || matches!(right, Value::Extern(_)) {
            let hooks = self.hooks.hooks.clone();
            for h in &hooks {
                if let Some(res) = h.extern_binop(self, op, left, right, depth) {
                    return Some(res);
                }
            }
        }
        None
    }

    /// dispatches a unary operator to a typed operand's impl method or an extern hook.
    pub(crate) fn try_unop_overload(&mut self, op: Op, operand: &Value, depth: u32)
        -> Option<Result<Value, String>>
    {
        if let Value::Struct(s) = operand {
            let tag = s.borrow().get("__type").and_then(|v| match v {
                Value::Str(s) => Some(s.clone()),
                _ => None,
            });
            if let (Some(tag), Some(method)) = (tag, op.overload_method()) {
                if let Some(fndef) = self.methods.get(&(tag, method.to_string())).cloned() {
                    return Some(self.call_fndef(&fndef, &[operand.clone()], depth));
                }
            }
        }
        if matches!(operand, Value::Extern(_)) {
            let hooks = self.hooks.hooks.clone();
            for h in &hooks {
                if let Some(res) = h.extern_unop(self, op, operand, depth) {
                    return Some(res);
                }
            }
        }
        None
    }
}
