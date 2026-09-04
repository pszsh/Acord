use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::interp::ast::{CellRefTarget, Expr, Op};
use crate::interp::tables::parse_cell_address;
use crate::interp::types::value_is_kind;
use crate::interp::value::{builtin_constant, type_name, Value};
use crate::interp::{Interpreter, MAX_ITERATIONS};

fn integer_index(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => Some(*n as i64),
        Value::Big(crate::interp::value::Num::Int(i)) => i64::try_from(i).ok(),
        _ => None,
    }
}

fn counter_value(n: i64, exact: bool) -> Value {
    match exact {
        true => Value::Big(crate::interp::value::Num::Int(dashu::integer::IBig::from(n))),
        false => Value::Number(n as f64),
    }
}

impl Interpreter {
    pub fn eval_expr(&mut self, expr: &Expr, depth: u32) -> Result<Value, String> {
        match expr {
            Expr::Num(n) => Ok(Value::Number(*n)),
            Expr::Lambda(def) => Ok(Value::Fn(std::rc::Rc::new(
                crate::interp::value::FnRef::Lambda { def: def.clone(), captured: self.vars.clone() },
            ))),
            Expr::BigInt(i) => {
                if !self.dashu_enabled {
                    return Err("integer literal exceeds f64 precision — add `use dashu` for exact bignums".into());
                }
                Ok(Value::Big(crate::interp::value::Num::Int(i.clone())))
            }
            Expr::Rational(r) => Ok(Value::Big(crate::interp::value::Num::Ratio(r.clone()))),
            Expr::ComplexPair(l, r) => {
                if !self.dashu_enabled {
                    return Err("`;` builds a complex number — add `use dashu` (or `use complex`) first".into());
                }
                let re = self.eval_expr(l, depth)?;
                let im = self.eval_expr(r, depth)?;
                crate::interp::value_tower::make_complex(re, im)
            }
            Expr::Spice(n, unit) => Ok(Value::Spice(crate::interp::value::Mag::Float(*n), unit.clone())),
            Expr::Str(s) => Ok(Value::Str(s.clone())),
            Expr::Bool(b) => Ok(Value::Bool(*b)),
            Expr::Ident(name) => {
                if let Some(v) = self.vars.get(name) {
                    return Ok(v.clone());
                }
                if let Some(v) = builtin_constant(name) {
                    return Ok(v);
                }
                if self.current_table.is_some() && let Some((col, row)) = parse_cell_address(name) {
                    return self.read_cell(None, None, col, row);
                }
                if self.si_enabled && let Some(v) = crate::interp::spice::si_unit(name) {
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
                    return Ok(Value::Fn(std::rc::Rc::new(
                        crate::interp::value::FnRef::Named(name.clone()),
                    )));
                }
                Err(format!("undefined variable '{}'", name))
            }
            Expr::Qualified(base, segment) => {
                if base == "cord" {
                    return crate::interp::value::builtin_constant(segment)
                        .ok_or_else(|| format!("no builtin 'cord::{}'", segment));
                }
                let hooks_snapshot = self.hooks.hooks.clone();
                for hook in &hooks_snapshot {
                    if let Some(r) = hook.resolve_qualified(self, base, segment) {
                        return r;
                    }
                }
                Err(format!("unresolved path '{}::{}'", base, segment))
            }
            Expr::Path { segments, args } => {
                if let Some(args) = args {
                    return self.call_path(segments, args, depth);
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
            Expr::UnaryOp(Op::Not, inner) => {
                let v = self.eval_expr(inner, depth)?;
                Ok(Value::Bool(!v.truthy()))
            }
            Expr::UnaryOp(Op::Neg, inner) => {
                let v = self.eval_expr(inner, depth)?;
                if let Some(res) = self.try_unop_overload(Op::Neg, &v, depth) {
                    return res;
                }
                match v {
                    Value::Number(n) => Ok(Value::Number(-n)),
                    Value::Big(n) => Ok(Value::Big(crate::interp::value_tower::num_neg(n))),
                    _ => Err("cannot negate non-number".into()),
                }
            }
            Expr::UnaryOp(Op::Strip, inner) => {
                let v = self.eval_expr(inner, depth)?;
                Ok(match v {
                    Value::Bool(b) => Value::Number(if b { 1.0 } else { 0.0 }),
                    Value::Array(ref a) if a.len() == 2 => {
                        if let (Value::Number(n), Value::Str(_)) = (&a[0], &a[1]) {
                            Value::Number(*n)
                        } else {
                            v
                        }
                    }
                    other => other,
                })
            }
            Expr::UnaryOp(op, _) => Err(format!("invalid unary op: {:?}", op)),
            Expr::BinOp(op, lhs, rhs) => self.eval_binop(op, lhs, rhs, depth),
            Expr::Call(name, args) => self.eval_call(name, args, depth),
            Expr::Index(target, index) => {
                let target_val = self.eval_expr(target, depth)?;
                let index_val = self.eval_expr(index, depth)?;
                match (&target_val, integer_index(&index_val)) {
                    (Value::Array(arr), Some(i)) => {
                        let idx = if i < 0 { (arr.len() as i64 + i) as usize } else { i as usize };
                        arr.get(idx).cloned().ok_or_else(|| format!("index {} out of bounds (len {})", i, arr.len()))
                    }
                    (Value::Str(s), Some(i)) => {
                        let chars: Vec<char> = s.chars().collect();
                        let idx = if i < 0 { (chars.len() as i64 + i) as usize } else { i as usize };
                        chars.get(idx).map(|c| Value::Str(c.to_string()))
                            .ok_or_else(|| format!("index {} out of bounds (len {})", i, chars.len()))
                    }
                    (Value::Big(crate::interp::value::Num::Complex(re, im)), Some(i)) => {
                        match (&**re, &**im) {
                            (Value::Array(rs), Value::Array(is)) => {
                                let idx = if i < 0 { (rs.len() as i64 + i) as usize } else { i as usize };
                                match (rs.get(idx), is.get(idx)) {
                                    (Some(r), Some(m)) => crate::interp::value_tower::make_complex(r.clone(), m.clone()),
                                    _ => Err(format!("index {} out of bounds (len {})", i, rs.len())),
                                }
                            }
                            _ => Err("cannot index a scalar complex number".into()),
                        }
                    }
                    _ => Err(format!("cannot index {} with {}", type_name(&target_val), type_name(&index_val))),
                }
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
                Ok(Value::Struct(Rc::new(RefCell::new(map))))
            }
            Expr::Field(target, name) => {
                let target_val = self.eval_expr(target, depth)?;
                let (target_val, unit) = crate::interp::spice::unwrap_spice(&target_val);
                match target_val {
                    Value::Big(crate::interp::value::Num::Complex(re, im)) => match name.as_str() {
                        "re" | "real" => Ok(crate::interp::spice::retag_spice(*re, unit)),
                        "im" | "imag" | "imaginary" => Ok(crate::interp::spice::retag_spice(*im, unit)),
                        _ => Err(format!("a complex number has no field '{}'", name)),
                    },
                    Value::Struct(s) => s.borrow().get(name).cloned().ok_or_else(||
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
                let fndef = self.methods.get(&(type_name_str.clone(), method.clone())).cloned();
                let Some(fndef) = fndef else {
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
                self.call_fndef(&fndef, &eval_args, depth)
            }
            Expr::Range(start, end) => {
                let sv = self.eval_expr(start, depth)?;
                let ev = self.eval_expr(end, depth)?;
                match (integer_index(&sv), integer_index(&ev)) {
                    (Some(a), Some(b)) => {
                        let exact = self.dashu_enabled;
                        let items: Vec<Value> = (a..b).map(|n| counter_value(n, exact)).collect();
                        if items.len() > MAX_ITERATIONS {
                            return Err(format!("range too large ({} elements)", items.len()));
                        }
                        Ok(Value::Array(items))
                    }
                    _ => Err("range requires two numbers".into()),
                }
            }
        }
    }
}
