use std::collections::BTreeMap;
use std::rc::Rc;

use crate::interp::ast::{CellRefTarget, Expr, Op};
use crate::interp::tables::parse_cell_address;
use crate::interp::types::value_is_kind;
use crate::interp::value::{builtin_constant, type_name, Value};
use crate::interp::Interpreter;

fn is_fraction_field(name: &str) -> bool {
    matches!(name, "n" | "m")
}

fn fraction_part(name: &str, numerator: Value, denominator: dashu::integer::IBig, unit: Option<String>) -> Result<Value, String> {
    match name {
        "n" => Ok(crate::interp::spice::retag_spice(numerator, unit)),
        "m" => Ok(crate::interp::value_tower::whole_big(denominator)),
        _ => Err(format!("a fraction has no field '{}'", name)),
    }
}

pub(crate) fn integer_index(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) if n.fract() == 0.0 => Some(*n as i64),
        Value::Big(crate::interp::value::Num::Int(i)) => i64::try_from(i).ok(),
        _ => None,
    }
}

pub(crate) fn fractional_index(v: &Value) -> Option<String> {
    matches!(v, Value::Number(_)).then(|| crate::interp::errors::index_not_whole(&v.display()))
}

pub(crate) fn element_at(index: i64, len: usize) -> Option<usize> {
    let at = if index < 0 { len as i64 + index } else { index };
    (0..len as i64).contains(&at).then_some(at as usize)
}

fn counter_value(n: i64, exact: bool) -> Value {
    match exact {
        true => Value::Big(crate::interp::value::Num::Int(dashu::integer::IBig::from(n))),
        false => Value::Number(n as f64),
    }
}

impl Interpreter {
    pub fn eval_expr(&mut self, expr: &Expr, depth: u32) -> Result<Value, String> {
        crate::interp::stack::grown(|| self.eval_expr_inner(expr, depth))
    }

    fn eval_expr_inner(&mut self, expr: &Expr, depth: u32) -> Result<Value, String> {
        match expr {
            Expr::Num(n) => Ok(Value::Number(*n)),
            Expr::If(cond, then_body, else_body) => {
                let taken = match self.eval_expr(cond, depth)?.truthy() {
                    true => then_body,
                    false => else_body,
                };
                self.exec_branch(taken, depth)
            }
            Expr::Lambda(def) => Ok(Value::Fn(std::rc::Rc::new(
                crate::interp::value::FnRef::Lambda { def: def.clone(), captured: self.vars.clone() },
            ))),
            Expr::BigInt(i) => {
                if self.on(crate::interp::enables::F64) && !self.on(crate::interp::enables::BIGNUM) {
                    return Err("integer literal exceeds f64 precision — add `enable bignum` for exact bignums".into());
                }
                Ok(Value::Big(crate::interp::value::Num::Int(i.clone())))
            }
            Expr::Rational(r) => Ok(Value::Big(crate::interp::value::Num::Ratio(r.clone()))),
            Expr::ComplexPair(l, r) => {
                let re = self.eval_expr(l, depth)?;
                let im = self.eval_expr(r, depth)?;
                crate::interp::value_tower::make_complex(re, im)
            }
            Expr::Spice(n, unit) => Ok(Value::Spice(crate::interp::value::Mag::Float(*n), unit.clone())),
            Expr::Str(s) => Ok(Value::Str(s.clone())),
            Expr::Bool(b) => Ok(Value::Bool(*b)),
            Expr::Ident(name) => self.ident_value(name),
            Expr::Qualified(base, segment) => {
                if base == "cord" {
                    return crate::interp::value::builtin_constant(segment)
                        .ok_or_else(|| format!("no builtin 'cord::{}'", segment));
                }
                if let Some(variants) = self.enums.get(base) {
                    if !variants.contains(segment) {
                        return Err(format!("`{}` has no variant `{}`", base, segment));
                    }
                    return Ok(Value::Enum {
                        kind: Rc::from(base.as_str()),
                        variant: Rc::from(segment.as_str()),
                    });
                }
                let hooks_snapshot = self.hooks.hooks.clone();
                for hook in &hooks_snapshot {
                    if let Some(r) = hook.resolve_qualified(self, base, segment) {
                        return r;
                    }
                }
                Err(format!("unresolved path '{}::{}'", base, segment))
            }
            Expr::Path { segments, args, type_args } => {
                if let Some(args) = args {
                    return match type_args.is_empty() {
                        true => self.call_path(segments, args, depth),
                        false => self.call_path(&with_type_args(segments, type_args), args, depth),
                    };
                }
                let seg_refs: Vec<&str> = segments.iter().map(|s| s.as_str()).collect();
                let hooks_snapshot = self.hooks.hooks.clone();
                for hook in &hooks_snapshot {
                    if let Some(r) = hook.resolve_path(self, &seg_refs) {
                        return r;
                    }
                }
                Err(format!("unresolved path {}", segments.join("::")))
            }
            Expr::SolveMacro { .. } => {
                Err("solve!(…) can only appear on the right-hand side of a 'let' binding".into())
            }
            Expr::CellRef { block, table, target } => {
                match target {
                    CellRefTarget::Cell(col, row) => {
                        self.read_cell(block.as_deref(), table.as_deref(), *col, *row)
                    }
                    CellRefTarget::Whole => {
                        self.read_whole(block.as_deref(), table.as_deref())
                    }
                    CellRefTarget::Range(c0, r0, c1, r1) => {
                        self.read_range(block.as_deref(), table.as_deref(), *c0, *r0, *c1, *r1)
                    }
                }
            }
            Expr::Array(items) => {
                let mut vals = Vec::new();
                for item in items {
                    vals.push(self.eval_expr(item, depth)?);
                }
                Ok(Value::Array(vals))
            }
            Expr::UnaryOp(op, inner) => {
                let v = self.eval_expr(inner, depth)?;
                self.unop_value(op, v, depth)
            }
            Expr::BinOp(op, lhs, rhs) => self.eval_binop(op, lhs, rhs, depth),
            Expr::Call(name, args) => self.eval_call(name, args, depth),
            Expr::Index(target, index) => {
                if let Expr::Ident(name) = &**target
                    && self.vars.contains_key(name)
                    && self.is_number_arithmetic(index)
                {
                    let index_val = self.eval_expr(index, depth)?;
                    let target_val = self.vars.get(name).expect("checked just above");
                    return self.index_values(target_val, &index_val);
                }
                let target_val = self.eval_expr(target, depth)?;
                let index_val = self.eval_expr(index, depth)?;
                self.index_values(&target_val, &index_val)
            }
            Expr::IsCheck(inner, target) => {
                let v = self.eval_expr(inner, depth)?;
                Ok(Value::Bool(value_is_kind(&v, target)))
            }
            Expr::Struct(fields) => {
                let mut map: BTreeMap<String, Value> = BTreeMap::new();
                for (k, expr) in fields {
                    let v = self.eval_expr(expr, depth)?;
                    map.insert(k.clone(), v);
                }
                Ok(Value::Struct(Rc::new(map)))
            }
            Expr::Field(target, name) => {
                let target_val = self.eval_expr(target, depth)?;
                self.field_value(target_val, name)
            }
            Expr::MethodCall(receiver, method, args) => {
                self.eval_method_call(receiver, method, args, depth)
            }
            Expr::StaticCall(type_name_str, method, args) => {
                if type_name_str == "cord" {
                    let canon = method.to_ascii_lowercase();
                    return match crate::interp::builtins::dispatch(self, &canon, args, depth) {
                        Some(r) => r,
                        None => Err(format!("no builtin 'cord::{}'", method)),
                    };
                }
                if let Some(r) = crate::interp::builtins::bits::try_call(self, type_name_str, method, args, depth) {
                    return r;
                }
                let fndef = self.methods.get(&(type_name_str.clone(), method.clone())).cloned();
                let Some(fndef) = fndef else {
                    if let Some(handler) = self.custom_builtins.get(&format!("{type_name_str}::{method}")).cloned() {
                        let mut eval_args = Vec::with_capacity(args.len());
                        for a in args {
                            eval_args.push(self.eval_expr(a, depth)?);
                        }
                        return handler(self, &eval_args);
                    }
                    if self.crate_aliases.contains_key(type_name_str) {
                        let segments = vec![type_name_str.clone(), method.clone()];
                        return self.call_path(&segments, args, depth);
                    }
                    return Err(format!("no static method '{}::{}' ", type_name_str, method));
                };
                let mut eval_args = Vec::new();
                for a in args {
                    eval_args.push(self.eval_expr(a, depth)?);
                }
                self.call_method(type_name_str, method, &fndef, &eval_args, 0, depth)
            }
            Expr::Range(start, end) => {
                let sv = self.eval_expr(start, depth)?;
                let ev = self.eval_expr(end, depth)?;
                self.range_values(&sv, &ev)
            }
        }
    }

    pub fn eval_with_locals(&mut self, expr: &Expr, locals: Vec<(String, Value)>, depth: u32) -> Result<Value, String> {
        self.eval_with_lent(expr, locals, depth).0
    }

    pub fn eval_with_lent(&mut self, expr: &Expr, locals: Vec<(String, Value)>, depth: u32) -> (Result<Value, String>, Vec<Value>) {
        let shadowed: Vec<(String, Option<Value>)> = locals
            .into_iter()
            .map(|(name, v)| {
                let previous = self.vars.insert(name.clone(), v);
                (name, previous)
            })
            .collect();
        let result = self.eval_expr(expr, depth);
        let mut returned: Vec<Value> = shadowed
            .into_iter()
            .rev()
            .map(|(name, previous)| {
                let lent = match previous {
                    Some(v) => self.vars.insert(name, v),
                    None => self.vars.remove(&name),
                };
                lent.unwrap_or(Value::Void)
            })
            .collect();
        returned.reverse();
        (result, returned)
    }

    pub(crate) fn evaluated(&mut self, e: &Expr, depth: u32) -> Result<std::borrow::Cow<'_, Value>, String> {
        if let Expr::Ident(name) = e
            && self.vars.contains_key(name)
        {
            return Ok(std::borrow::Cow::Borrowed(self.vars.get(name).expect("checked above")));
        }
        self.eval_expr(e, depth).map(std::borrow::Cow::Owned)
    }

    fn is_number_arithmetic(&self, e: &Expr) -> bool {
        match e {
            Expr::Num(_) => true,
            Expr::Ident(name) => matches!(self.vars.get(name), Some(Value::Number(_))),
            Expr::UnaryOp(Op::Neg, inner) => self.is_number_arithmetic(inner),
            Expr::BinOp(Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod, a, b) => {
                self.is_number_arithmetic(a) && self.is_number_arithmetic(b)
            }
            _ => false,
        }
    }

    pub fn ident_value(&mut self, name: &str) -> Result<Value, String> {
        if let Some(v) = self.vars.get(name) {
            return Ok(v.clone());
        }
        if let Some(v) = builtin_constant(name) {
            return Ok(v);
        }
        if self.current_table.is_some() && let Some((col, row)) = parse_cell_address(name) {
            return self.read_cell(None, None, col, row);
        }
        if self.on(crate::interp::enables::SI) && let Some(v) = crate::interp::spice::si_unit(name) {
            return Ok(v);
        }
        let hooks_snapshot = self.hooks.hooks.clone();
        for hook in &hooks_snapshot {
            if let Some(r) = hook.resolve_ident(self, name) {
                return r;
            }
        }
        if self.fns.contains_key(name)
            || self.solved_fns.contains_key(name)
            || self.custom_builtins.contains_key(name)
            || crate::interp::builtins::is_builtin(name)
        {
            return Ok(Value::Fn(std::rc::Rc::new(crate::interp::value::FnRef::Named(name.to_string()))));
        }
        Err(format!("undefined variable '{}'", name))
    }

    pub fn unop_value(&mut self, op: &Op, v: Value, depth: u32) -> Result<Value, String> {
        match op {
            Op::Not => Ok(Value::Bool(!v.truthy())),
            Op::BitNot => match self.try_unop_overload(Op::BitNot, &v, depth) {
                Some(res) => res,
                None => crate::interp::value_tower::rust_not(&v),
            },
            Op::Neg => {
                if let Some(res) = self.try_unop_overload(Op::Neg, &v, depth) {
                    return res;
                }
                match v {
                    Value::Number(n) => Ok(Value::Number(-n)),
                    Value::Big(n) => Ok(Value::Big(crate::interp::value_tower::num_neg(n))),
                    _ => Err("cannot negate non-number".into()),
                }
            }
            Op::Strip => Ok(match v {
                Value::Bool(b) => Value::Number(if b { 1.0 } else { 0.0 }),
                Value::Array(ref a) if a.len() == 2 => {
                    if let (Value::Number(n), Value::Str(_)) = (&a[0], &a[1]) {
                        Value::Number(*n)
                    } else {
                        v
                    }
                }
                other => other,
            }),
            other => Err(format!("invalid unary op: {:?}", other)),
        }
    }

    pub fn range_values(&self, start: &Value, end: &Value) -> Result<Value, String> {
        match (integer_index(start), integer_index(end)) {
            (Some(a), Some(b)) => {
                self.check_range(a, b)?;
                let exact = self.on(crate::interp::enables::BIGNUM);
                Ok(Value::Array((a..b).map(|n| counter_value(n, exact)).collect()))
            }
            _ => Err([start, end]
                .into_iter()
                .find(|bound| matches!(bound, Value::Number(_)) && integer_index(bound).is_none())
                .map(|bound| crate::interp::errors::range_bound_not_whole(&bound.display()))
                .unwrap_or_else(crate::interp::errors::range_requires_two_numbers)),
        }
    }

    pub fn index_values(&self, target_val: &Value, index_val: &Value) -> Result<Value, String> {
        match (target_val, integer_index(index_val)) {
            (Value::Array(arr), Some(i)) => element_at(i, arr.len())
                .map(|at| arr[at].clone())
                .ok_or_else(|| crate::interp::errors::index_out_of_bounds(i, arr.len())),
            (Value::Str(s), Some(i)) => {
                let chars: Vec<char> = s.chars().collect();
                element_at(i, chars.len())
                    .map(|at| Value::Str(chars[at].to_string()))
                    .ok_or_else(|| crate::interp::errors::index_out_of_bounds(i, chars.len()))
            }
            (Value::Big(crate::interp::value::Num::Complex(re, im)), Some(i)) => {
                match (&**re, &**im) {
                    (Value::Array(rs), Value::Array(is)) => {
                        match element_at(i, rs.len()).and_then(|at| Some((rs.get(at)?, is.get(at)?))) {
                            Some((r, m)) => crate::interp::value_tower::make_complex(r.clone(), m.clone()),
                            None => Err(crate::interp::errors::index_out_of_bounds(i, rs.len())),
                        }
                    }
                    _ => Err("cannot index a scalar complex number".into()),
                }
            }
            _ => Err(fractional_index(index_val)
                .unwrap_or_else(|| crate::interp::errors::cannot_index(type_name(target_val), type_name(index_val)))),
        }
    }

    pub fn field_value(&mut self, target_val: Value, name: &str) -> Result<Value, String> {
        let (target_val, unit) = crate::interp::spice::unwrap_spice(&target_val);
        match target_val {
            Value::Big(crate::interp::value::Num::Complex(re, im)) => match name {
                "re" | "real" => Ok(crate::interp::spice::retag_spice(*re, unit)),
                "im" | "imag" | "imaginary" => Ok(crate::interp::spice::retag_spice(*im, unit)),
                _ => Err(format!("a complex number has no field '{}'", name)),
            },
            Value::Big(crate::interp::value::Num::Ratio(r)) => {
                let (numerator, denominator) = r.into_parts();
                fraction_part(name, crate::interp::value_tower::whole_big(numerator), denominator.into(), unit)
            }
            Value::Big(crate::interp::value::Num::Int(i)) if is_fraction_field(name) => {
                fraction_part(name, crate::interp::value_tower::whole_big(i), dashu::integer::IBig::ONE, unit)
            }
            Value::Number(n) if is_fraction_field(name) && n.is_finite() && n == n.trunc() => {
                fraction_part(name, Value::Number(n), dashu::integer::IBig::ONE, unit)
            }
            Value::Struct(s) => s.get(name).cloned().ok_or_else(||
                format!("struct has no field '{}'", name)
            ),
            Value::Extern(h) => {
                let hooks_snapshot = self.hooks.hooks.clone();
                for hook in &hooks_snapshot {
                    if let Some(v) = hook.extern_field_get(&h, name) {
                        return Ok(v);
                    }
                }
                Err(format!("no field '{}' on extern '{}'", name, h.kind))
            }
            other => Err(format!("cannot read field '{}' on {}", name, type_name(&other))),
        }
    }
}

pub fn with_type_args(segments: &[String], type_args: &[String]) -> Vec<String> {
    let mut out = segments.to_vec();
    if let Some(last) = out.last_mut() {
        last.push_str(&format!("::<{}>", type_args.join(", ")));
    }
    out
}
