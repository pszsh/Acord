use crate::interp::ast::{Expr, Stmt};
use crate::interp::value::{type_name, Value};
use crate::interp::{FnDef, Interpreter, TableWrite};

pub fn iteration_items(iterable: &Value) -> Result<&[Value], String> {
    match iterable {
        Value::Array(items) => Ok(items),
        _ => Err(crate::interp::errors::not_iterable()),
    }
}

pub struct Frame {
    vars: crate::interp::Vars,
    var_types: crate::interp::VarTypes,
}

pub fn is_complex_annotation(type_ann: Option<&str>) -> bool {
    matches!(type_ann, Some("complex") | Some("cplx"))
}

pub fn index_slot(v: &Value) -> Result<i64, String> {
    super::expr::integer_index(v).ok_or_else(|| format!("index must be a number, got {}", type_name(v)))
}

pub fn assign_at(root: &mut Value, indices: &[i64], value: Value) -> Result<(), String> {
    let mut target = root;
    for (step, &i) in indices.iter().enumerate() {
        let last = step == indices.len() - 1;
        match target {
            Value::Array(vec) => {
                let at = super::expr::element_at(i, vec.len())
                    .ok_or_else(|| crate::interp::errors::index_out_of_bounds(i, vec.len()))?;
                if last {
                    vec[at] = value;
                    return Ok(());
                }
                target = &mut vec[at];
            }
            other => return Err(format!("cannot index into {}", type_name(other))),
        }
    }
    Err("empty index chain".into())
}

impl Interpreter {
    pub fn bound_value(&self, name: &str, type_ann: Option<&str>, val: Value) -> Result<Value, String> {
        self.apply_annotation(&val, type_ann)
            .map_err(|e| format!("cannot bind {} to '{}': {}", val.display(), name, e))
    }

    pub fn reassigned_value(&self, name: &str, declared: &str, val: Value) -> Result<Value, String> {
        self.apply_annotation(&val, Some(declared)).map_err(|_| {
            format!("cannot assign {} to '{}' (declared {}); value left unchanged", val.display(), name, declared)
        })
    }

    pub fn save_frame(&self) -> Frame {
        Frame { vars: self.vars.clone(), var_types: self.var_types.clone() }
    }

    pub fn restore_frame(&mut self, frame: Frame) {
        self.vars = frame.vars;
        self.var_types = frame.var_types;
    }

    pub fn write_cell(&mut self, block: Option<&str>, table: &str, cell: (u32, u32), v: Value) -> Result<(), String> {
        let text = v.display();
        let key = self.resolve_table_key_lenient(block, Some(table))
            .ok_or_else(|| format!("cannot assign: no table '{}'", table))?;
        if let Some(rows) = self.tables.get_mut(&key) {
            let r = cell.1 as usize;
            let c = cell.0 as usize;
            while rows.len() <= r { rows.push(Vec::new()); }
            while rows[r].len() <= c { rows[r].push(String::new()); }
            rows[r][c] = text.clone();
        }
        self.table_writes.push(TableWrite {
            table_key: key,
            cell,
            value: text,
        });
        Ok(())
    }

    pub fn set_field(&mut self, target: Value, field: &str, value: Value) -> Result<(), String> {
        match target {
            Value::Struct(s) => {
                s.borrow_mut().insert(field.to_string(), value);
                Ok(())
            }
            Value::Extern(h) => {
                let hooks_snapshot = self.hooks.hooks.clone();
                for hook in &hooks_snapshot {
                    if let Some(result) = hook.extern_field_set(&h, field, value.clone()) {
                        return result;
                    }
                }
                Err(format!("no field '{}' on extern '{}'", field, h.kind))
            }
            other => Err(format!(
                "cannot assign field '{}' on {}",
                field, type_name(&other)
            )),
        }
    }

    pub fn assignable_variable(&self, name: &str) -> Result<Value, String> {
        self.vars.get(name).cloned().ok_or_else(|| crate::interp::errors::variable_not_defined(name))
    }

    pub fn imaginary_unit(&self) -> Option<Result<Value, String>> {
        self.on(crate::interp::enables::BIGNUM)
            .then(|| crate::interp::value_tower::make_complex(Value::Number(0.0), Value::Number(1.0)))
    }

    pub fn assigned_value(&self, name: &str, val: Value) -> Result<Value, String> {
        match self.var_types.get(name) {
            Some(declared) => self.reassigned_value(name, declared, val),
            None => Ok(val),
        }
    }

    fn bind(&mut self, name: &str, type_ann: Option<&String>, expr: &Expr, depth: u32) -> Result<Value, String> {
        let unit = match is_complex_annotation(type_ann.map(String::as_str)) {
            true => self.imaginary_unit(),
            false => None,
        };
        let val = if let Some(unit) = unit {
            let saved = self.vars.insert("i".to_string(), unit?);
            let result = self.eval_expr(expr, depth);
            match saved {
                Some(v) => { self.vars.insert("i".to_string(), v); }
                None => { self.vars.remove("i"); }
            }
            result?
        } else {
            self.eval_expr(expr, depth)?
        };
        let val = self.bound_value(name, type_ann.map(String::as_str), val)?;
        if let Some(t) = type_ann {
            self.var_types.insert(name.to_string(), t.clone());
        } else {
            self.var_types.remove(name);
        }
        self.vars.insert(name.to_string(), val);
        Ok(Value::Void)
    }

    pub fn exec_stmt(&mut self, stmt: &Stmt, depth: u32) -> Result<Value, String> {
        match stmt {
            Stmt::Let(name, _type_ann, Expr::SolveMacro { var, source_fn }) => {
                let def = self.build_solved_fn_def(source_fn, var, None)?;
                self.fns.remove(name);
                self.var_types.remove(name);
                self.vars.remove(name);
                self.solved_fns.insert(name.clone(), def);
                Ok(Value::Void)
            }
            Stmt::SolveDef { name, params, target_var, source_fn, source_args, result_var } => {
                if params.first().map(|s| s.as_str()) != Some(result_var.as_str()) {
                    return Err(format!(
                        "inversion: result variable '{}' must be the first parameter of '{}'",
                        result_var, name
                    ));
                }
                let def = self.build_solved_fn_def(
                    source_fn,
                    target_var,
                    Some((params.as_slice(), source_args.as_slice())),
                )?;
                self.fns.remove(name);
                self.var_types.remove(name);
                self.vars.remove(name);
                self.solved_fns.insert(name.clone(), def);
                Ok(Value::Void)
            }
            Stmt::Let(name, type_ann, expr) => self.bind(name, type_ann.as_ref(), expr, depth),
            Stmt::Const(name, type_ann, expr) => {
                self.bind(name, type_ann.as_ref(), expr, depth)?;
                if depth == 0 {
                    self.consts.insert(name.clone());
                }
                Ok(Value::Void)
            }
            Stmt::Assign(name, expr) => {
                let val = self.eval_expr(expr, depth)?;
                let val = self.assigned_value(name, val)?;
                self.vars.insert(name.clone(), val);
                Ok(Value::Void)
            }
            Stmt::PathAssign(lhs, expr) => {
                let val = self.eval_expr(expr, depth)?;
                self.assign_path(lhs, val, depth)?;
                Ok(Value::Void)
            }
            Stmt::While(cond, body) => {
                let mut iterations = 0;
                loop {
                    let cv = self.eval_expr(cond, depth)?;
                    if !cv.truthy() { break; }
                    iterations += 1;
                    if let Some(max) = self.limits.iterations && iterations > max {
                        return Err(crate::interp::errors::loop_exceeded(max));
                    }
                    let mut last = Value::Void;
                    for s in body {
                        last = self.exec_stmt(s, depth)?;
                    }
                    drop(last);
                }
                Ok(Value::Void)
            }
            Stmt::IfElse(cond, then_body, else_body) => {
                let cv = self.eval_expr(cond, depth)?;
                let body = if cv.truthy() { then_body } else {
                    match else_body { Some(b) => b, None => return Ok(Value::Void) }
                };
                let mut last = Value::Void;
                for s in body {
                    last = self.exec_stmt(s, depth)?;
                }
                Ok(last)
            }
            Stmt::ForLoop(var, iter_expr, body) => {
                let iterable = self.eval_expr(iter_expr, depth)?;
                let items = iteration_items(&iterable)?;
                let prev = self.vars.remove(var);
                let prev_type = self.var_types.remove(var);
                let mut iterations = 0;
                let mut last = Value::Void;
                let mut loop_err: Option<String> = None;
                for item in items {
                    iterations += 1;
                    if let Some(max) = self.limits.iterations && iterations > max {
                        loop_err = Some(crate::interp::errors::loop_exceeded(max));
                        break;
                    }
                    self.vars.insert(var.clone(), item.clone());
                    for s in body {
                        match self.exec_stmt(s, depth) {
                            Ok(v) => last = v,
                            Err(e) => { loop_err = Some(e); break; }
                        }
                    }
                    if loop_err.is_some() { break; }
                }
                self.vars.remove(var);
                if let Some(v) = prev { self.vars.insert(var.clone(), v); }
                if let Some(t) = prev_type { self.var_types.insert(var.clone(), t); }
                if let Some(e) = loop_err { return Err(e); }
                Ok(last)
            }
            Stmt::FnDef { name, params, return_type, body, doc, public } => {
                self.solved_fns.remove(name);
                self.fns.insert(name.clone(), FnDef::new(params.clone(), return_type.clone(), body.clone()));
                self.record_doc(name.clone(), doc);
                self.record_visibility(name.clone(), *public);
                Ok(Value::Void)
            }
            Stmt::Return(expr) => {
                let val = self.eval_expr(expr, depth)?;
                self.return_slot = Some(val);
                Err(super::RETURNED.to_string())
            }
            Stmt::Enable(name, on) => {
                self.set_enabled(name, *on)?;
                Ok(Value::Void)
            }
            Stmt::Use(segments, wildcard, alias) => {
                if segments.is_empty() {
                    return Ok(Value::Void);
                }
                if crate::interp::enables::index_of(&segments[0]).is_some() {
                    return Err(crate::interp::errors::enabled_not_used(&segments[0]));
                }
                if segments[0] == "crate" {
                    if segments.len() >= 2 && !*wildcard {
                        let bound = match alias {
                            Some(name) => name.clone(),
                            None => segments[segments.len() - 1].clone(),
                        };
                        if let Some(owner) = self.name_already_taken(&bound) {
                            return Err(format!(
                                "'{}' is already {}: rename it with 'as'",
                                bound, owner
                            ));
                        }
                        self.crate_aliases.insert(bound, segments.clone());
                    }
                    return Ok(Value::Void);
                }
                let segs: Vec<&str> = segments.iter().map(|s| s.as_str()).collect();
                if *wildcard {
                    if self.resolve_module_path(&segs).is_some() {
                        self.load_module(&segs, None)?;
                    }
                    return Ok(Value::Void);
                }
                if segments.len() >= 2 {
                    let (parent, last) = segs.split_at(segs.len() - 1);
                    let last = last[0];
                    let has_sub = parent.len() == 1
                        && self.module_paths.borrow().has_sub(parent[0], last);
                    if has_sub {
                        self.load_module(&segs, None)?;
                        return Ok(Value::Void);
                    }
                    if self.try_load_submodule(&segs)? {
                        return Ok(Value::Void);
                    }
                    if self.resolve_module_path(parent).is_some() {
                        self.load_module(parent, Some(last))?;
                    }
                    return Ok(Value::Void);
                }
                if self.resolve_module_path(&segs).is_some() {
                    self.load_module(&segs, None)?;
                }
                Ok(Value::Void)
            }
            Stmt::CellAssign { block, table, cell, value } => {
                let v = self.eval_expr(value, depth)?;
                self.write_cell(block.as_deref(), table, *cell, v)?;
                Ok(Value::Void)
            }
            Stmt::ExprStmt(expr) => {
                self.eval_expr(expr, depth)
            }
            Stmt::TraitDef { name, methods, doc, public } => {
                self.traits.insert(name.clone(), methods.clone());
                self.record_doc(name.clone(), doc);
                self.record_visibility(name.clone(), *public);
                Ok(Value::Void)
            }
            Stmt::ImplBlock { type_name: tname, trait_name, methods } => {
                let trait_doc = trait_name.as_ref().and_then(|t| self.docs.get(t)).cloned();
                for m in methods {
                    if let Stmt::FnDef { name, params, return_type, body, doc, public } = m {
                        let fndef = FnDef::new(params.clone(), return_type.clone(), body.clone());
                        self.methods.insert((tname.clone(), name.clone()), fndef);
                        self.record_doc(format!("{}::{}", tname, name), &doc.inheriting(trait_doc.as_ref(), name));
                        self.record_visibility(format!("{}::{}", tname, name), *public);
                    }
                }
                let Some(trait_name) = trait_name else { return Ok(Value::Void) };
                if let Some(required) = self.traits.get(trait_name) {
                    for req in required {
                        if !self.methods.contains_key(&(tname.clone(), req.clone())) {
                            return Err(format!(
                                "impl {} for {}: missing required method '{}'",
                                trait_name, tname, req
                            ));
                        }
                    }
                }
                self.record_impl(trait_name, tname);
                Ok(Value::Void)
            }
            Stmt::StructDef { name, fields, doc, public } => {
                self.structs.insert(name.clone(), fields.clone());
                self.record_doc(name.clone(), doc);
                self.record_visibility(name.clone(), *public);
                Ok(Value::Void)
            }
        }
    }

    pub(crate) fn assign_path(&mut self, lhs: &Expr, value: Value, depth: u32) -> Result<(), String> {
        match lhs {
            Expr::Ident(name) => {
                self.vars.insert(name.clone(), value);
                Ok(())
            }
            Expr::Field(inner, field) => {
                let target = self.eval_expr(inner, depth)?;
                self.set_field(target, field, value)
            }
            Expr::Index(inner, idx_expr) => {
                let idx = index_slot(&self.eval_expr(idx_expr, depth)?)?;
                self.assign_index_slot(inner, idx, value, depth)
            }
            _ => Err("invalid assignment target".into()),
        }
    }

    /// indexed lvalue chain assignment.
    fn assign_index_slot(&mut self, inner: &Expr, idx: i64, value: Value, depth: u32) -> Result<(), String> {
        let mut indices: Vec<i64> = vec![idx];
        let mut cur = inner;
        while let Expr::Index(parent, parent_idx) = cur {
            indices.push(index_slot(&self.eval_expr(parent_idx, depth)?)?);
            cur = parent;
        }
        let root_name = match cur {
            Expr::Ident(name) => name.clone(),
            _ => return Err("indexed assignment must root at a variable".into()),
        };
        indices.reverse();
        let root = self.vars.get_mut(&root_name)
            .ok_or_else(|| crate::interp::errors::variable_not_defined(&root_name))?;
        assign_at(root, &indices, value)
    }
}
