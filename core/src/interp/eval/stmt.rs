use crate::interp::ast::{Expr, Stmt};
use crate::interp::types::apply_type_annotation;
use crate::interp::value::{type_name, Value};
use crate::interp::{FnDef, Interpreter, TableWrite, MAX_ITERATIONS};

impl Interpreter {
    pub(crate) fn exec_stmt(&mut self, stmt: &Stmt, depth: u32) -> Result<Value, String> {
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
            Stmt::Let(name, type_ann, expr) => {
                let val = if self.dashu_enabled
                    && matches!(type_ann.as_deref(), Some("complex") | Some("cplx"))
                {
                    let unit = crate::interp::value_tower::make_complex(
                        Value::Number(0.0),
                        Value::Number(1.0),
                    )?;
                    let saved = self.vars.insert("i".to_string(), unit);
                    let result = self.eval_expr(expr, depth);
                    match saved {
                        Some(v) => { self.vars.insert("i".to_string(), v); }
                        None => { self.vars.remove("i"); }
                    }
                    result?
                } else {
                    self.eval_expr(expr, depth)?
                };
                let val = match apply_type_annotation(&val, type_ann.as_deref()) {
                    Ok(v) => v,
                    Err(_) => {
                        let t = type_ann.as_deref().unwrap_or("?");
                        return Err(format!(
                            "cannot bind {} to '{}' as {}: not a clean conversion",
                            val.display(),
                            name,
                            t
                        ));
                    }
                };
                if let Some(t) = type_ann {
                    self.var_types.insert(name.clone(), t.clone());
                } else {
                    self.var_types.remove(name);
                }
                self.vars.insert(name.clone(), val);
                Ok(Value::Void)
            }
            Stmt::Assign(name, expr) => {
                let val = self.eval_expr(expr, depth)?;
                if let Some(t) = self.var_types.get(name).cloned() {
                    match apply_type_annotation(&val, Some(&t)) {
                        Ok(v) => {
                            self.vars.insert(name.clone(), v);
                        }
                        Err(_) => {
                            return Err(format!(
                                "cannot assign {} to '{}' (declared {}); value left unchanged",
                                val.display(),
                                name,
                                t
                            ));
                        }
                    }
                } else {
                    self.vars.insert(name.clone(), val);
                }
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
                    if iterations > MAX_ITERATIONS {
                        return Err(format!("loop exceeded {} iterations", MAX_ITERATIONS));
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
                let items = match iterable {
                    Value::Array(a) => a,
                    _ => return Err("for loop requires an array or range".into()),
                };
                let prev = self.vars.remove(var);
                let prev_type = self.var_types.remove(var);
                let mut iterations = 0;
                let mut last = Value::Void;
                let mut loop_err: Option<String> = None;
                for item in &items {
                    iterations += 1;
                    if iterations > MAX_ITERATIONS {
                        loop_err = Some(format!("loop exceeded {} iterations", MAX_ITERATIONS));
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
            Stmt::FnDef { name, params, return_type, body } => {
                self.solved_fns.remove(name);
                self.fns.insert(name.clone(), FnDef {
                    params: params.clone(),
                    return_type: return_type.clone(),
                    body: body.clone(),
                });
                self.dispatch_safe.clear();
                Ok(Value::Void)
            }
            Stmt::Return(expr) => {
                let val = self.eval_expr(expr, depth)?;
                self.return_slot = Some(val);
                Err("\x00return".to_string())
            }
            Stmt::Use(segments, wildcard, alias) => {
                if segments.is_empty() {
                    return Ok(Value::Void);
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
                let text = v.display();
                let key = self.resolve_table_key_lenient(block.as_deref(), Some(table))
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
                    cell: *cell,
                    value: text,
                });
                Ok(Value::Void)
            }
            Stmt::ExprStmt(expr) => {
                self.eval_expr(expr, depth)
            }
            Stmt::TraitDef { name, methods } => {
                self.traits.insert(name.clone(), methods.clone());
                Ok(Value::Void)
            }
            Stmt::ImplBlock { type_name: tname, trait_name, methods } => {
                for m in methods {
                    if let Stmt::FnDef { name, params, return_type, body } = m {
                        let fndef = FnDef {
                            params: params.clone(),
                            return_type: return_type.clone(),
                            body: body.clone(),
                        };
                        self.methods.insert((tname.clone(), name.clone()), fndef);
                    }
                }
                if let Some(trait_name) = trait_name {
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
                }
                Ok(Value::Void)
            }
            Stmt::StructDef { name, fields } => {
                let mut map: std::collections::BTreeMap<String, Value> =
                    std::collections::BTreeMap::new();
                for (fname, _fty) in fields {
                    map.insert(fname.clone(), Value::Void);
                }
                self.vars.insert(
                    name.clone(),
                    Value::Struct(std::rc::Rc::new(std::cell::RefCell::new(map))),
                );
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
                match target {
                    Value::Struct(s) => {
                        s.borrow_mut().insert(field.clone(), value);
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
            Expr::Index(inner, idx_expr) => {
                let idx_val = self.eval_expr(idx_expr, depth)?;
                let idx = match idx_val {
                    Value::Number(n) => n as usize,
                    other => return Err(format!(
                        "index must be a number, got {}",
                        type_name(&other)
                    )),
                };
                self.assign_index_slot(inner, idx, value, depth)
            }
            _ => Err("invalid assignment target".into()),
        }
    }

    /// indexed lvalue chain assignment.
    fn assign_index_slot(&mut self, inner: &Expr, idx: usize, value: Value, depth: u32) -> Result<(), String> {
        let mut indices: Vec<usize> = vec![idx];
        let mut cur = inner;
        loop {
            match cur {
                Expr::Index(parent, parent_idx) => {
                    let v = self.eval_expr(parent_idx, depth)?;
                    let i = match v {
                        Value::Number(n) => n as usize,
                        other => return Err(format!(
                            "index must be a number, got {}",
                            type_name(&other)
                        )),
                    };
                    indices.push(i);
                    cur = parent;
                }
                _ => break,
            }
        }
        let root_name = match cur {
            Expr::Ident(name) => name.clone(),
            _ => return Err("indexed assignment must root at a variable".into()),
        };
        indices.reverse();
        let root = self.vars.get_mut(&root_name)
            .ok_or_else(|| format!("variable '{}' not defined", root_name))?;
        let mut target: &mut Value = root;
        for (step, i) in indices.iter().enumerate() {
            let last = step == indices.len() - 1;
            match target {
                Value::Array(vec) => {
                    if *i >= vec.len() {
                        return Err(format!("index {} out of bounds (len {})", i, vec.len()));
                    }
                    if last {
                        vec[*i] = value;
                        return Ok(());
                    }
                    target = &mut vec[*i];
                }
                other => return Err(format!("cannot index into {}", type_name(other))),
            }
        }
        Err("empty index chain".into())
    }
}
