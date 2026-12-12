use std::collections::HashSet;
use std::rc::Rc;

use crate::interp::ast::{path_links, path_root, Expr, PathLink, Stmt};
use crate::interp::hooks::InterpreterHook;
use crate::interp::builtins::collection::pushed;
use crate::interp::value::{type_name, Mag, Num, Value};
use crate::interp::value_tower::{check_complex, complex_at, complex_len, complex_set};
use crate::interp::{FnDef, Interpreter, TableWrite};

pub fn iteration_items(iterable: &Value) -> Result<&[Value], String> {
    match iterable {
        Value::Array(items) => Ok(items),
        _ => Err(crate::interp::errors::not_iterable()),
    }
}

#[derive(Clone)]
pub struct Frame {
    vars: crate::interp::Vars,
    var_types: crate::interp::VarTypes,
}

pub fn is_complex_annotation(type_ann: Option<&str>) -> bool {
    matches!(type_ann, Some("complex") | Some("cplx"))
}

pub fn index_slot(v: &Value) -> Result<i64, String> {
    super::expr::integer_index(v)
        .ok_or_else(|| super::expr::fractional_index(v).unwrap_or_else(|| format!("index must be a number, got {}", type_name(v))))
}

pub enum Step {
    Field(String),
    Index(i64),
}

pub fn write_path(target: &mut Value, steps: &[Step], value: Value, hooks: &[Rc<dyn InterpreterHook>]) -> Result<(), String> {
    let Some((step, rest)) = steps.split_first() else {
        *target = value;
        return Ok(());
    };
    match (step, target) {
        (Step::Index(i), Value::Array(items)) => {
            let at = super::expr::element_at(*i, items.len()).ok_or_else(|| crate::interp::errors::index_out_of_bounds(*i, items.len()))?;
            write_path(&mut items[at], rest, value, hooks)
        }
        (Step::Index(i), Value::Big(Num::Complex(re, im))) => write_complex(re, im, *i, rest, value, hooks),
        (Step::Index(i), Value::Spice(Mag::Exact(Num::Complex(re, im)), unit)) => write_complex(re, im, *i, rest, in_unit(value, unit)?, hooks),
        (Step::Index(_), other) => Err(format!("cannot index into {}", type_name(other))),
        (Step::Field(name), Value::Struct(fields)) => {
            let fields = Rc::make_mut(fields);
            if rest.is_empty() {
                fields.insert(name.clone(), value);
                return Ok(());
            }
            let held = fields.get_mut(name).ok_or_else(|| format!("struct has no field '{}'", name))?;
            write_path(held, rest, value, hooks)
        }
        (Step::Field(name), Value::Extern(h)) => {
            let set = match rest.is_empty() {
                true => value,
                false => {
                    let mut inner = hooks
                        .iter()
                        .find_map(|hook| hook.extern_field_get(h, name))
                        .ok_or_else(|| format!("no field '{}' on extern '{}'", name, h.kind))?;
                    write_path(&mut inner, rest, value, hooks)?;
                    if let Value::Extern(_) = inner {
                        return Ok(());
                    }
                    inner
                }
            };
            hooks
                .iter()
                .find_map(|hook| hook.extern_field_set(h, name, set.clone()))
                .unwrap_or_else(|| Err(format!("no field '{}' on extern '{}'", name, h.kind)))
        }
        (Step::Field(name), other) => Err(format!("cannot assign field '{}' on {}", name, type_name(other))),
    }
}

fn write_complex(re: &mut Value, im: &mut Value, i: i64, rest: &[Step], value: Value, hooks: &[Rc<dyn InterpreterHook>]) -> Result<(), String> {
    match complex_len(re, im) {
        Some(len) => {
            let at = super::expr::element_at(i, len).ok_or_else(|| crate::interp::errors::index_out_of_bounds(i, len))?;
            let mut element = complex_at(re, im, at);
            write_path(&mut element, rest, value, hooks)?;
            complex_set(re, im, len, at, &element)
        }
        None => {
            super::expr::element_at(i, 1).ok_or_else(|| crate::interp::errors::index_out_of_bounds(i, 1))?;
            let mut pair = Value::Array(vec![re.clone(), im.clone()]);
            write_path(&mut pair, rest, value, hooks)?;
            let (new_re, new_im) = complex_pair(pair)?;
            check_complex(&new_re, &new_im)?;
            *re = new_re;
            *im = new_im;
            Ok(())
        }
    }
}

fn in_unit(value: Value, unit: &str) -> Result<Value, String> {
    match value {
        Value::Spice(n, written) if written == unit => Ok(n.value()),
        Value::Spice(_, written) => Err(format!("cannot write a part in {written} into a complex number in {unit}")),
        Value::Array(items) => Ok(Value::Array(items.into_iter().map(|item| in_unit(item, unit)).collect::<Result<_, _>>()?)),
        plain => Ok(plain),
    }
}

fn complex_pair(pair: Value) -> Result<(Value, Value), String> {
    match pair {
        Value::Array(parts) => <[Value; 2]>::try_from(parts).map(|[re, im]| (re, im)).map_err(|_| complex_pair_error()),
        _ => Err(complex_pair_error()),
    }
}

fn complex_pair_error() -> String {
    "a complex number is a 2-element array [re, im]".into()
}

pub fn reference(target: Value) -> Result<Value, String> {
    match target {
        handle @ Value::Extern(_) => Ok(handle),
        _ => Err("assignment must start at a variable".into()),
    }
}

fn bound_in(stmts: &[Stmt], out: &mut HashSet<String>) {
    for s in stmts {
        match s {
            Stmt::Let(n, _, _) | Stmt::Const(n, _, _) | Stmt::Assign(n, _) => {
                out.insert(n.clone());
            }
            Stmt::ForLoop(var, _, inner) => {
                out.insert(var.clone());
                bound_in(inner, out);
            }
            Stmt::While(_, inner) => bound_in(inner, out),
            Stmt::IfElse(_, then, els) => {
                bound_in(then, out);
                bound_in(els.as_deref().unwrap_or_default(), out);
            }
            _ => {}
        }
        s.visit_exprs(&mut |e| {
            if let Expr::Lambda(def) = e {
                out.extend(def.params.iter().cloned());
            }
        });
    }
}

pub fn write_through(target: Value, steps: &[Step], value: Value, hooks: &[Rc<dyn InterpreterHook>]) -> Result<(), String> {
    write_path(&mut reference(target)?, steps, value, hooks)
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

    fn maker_variable_read(&self, params: &[(String, Option<String>)], body: &[Stmt]) -> Option<String> {
        let globals = self.globals.as_ref()?;
        let mut bound: HashSet<String> = params.iter().map(|(p, _)| p.clone()).collect();
        bound_in(body, &mut bound);
        let mut read = None;
        for s in body {
            s.visit_exprs(&mut |e| {
                if read.is_none()
                    && let Expr::Ident(n) = e
                    && !bound.contains(n)
                    && self.vars.contains_key(n)
                    && !globals.vars.contains_key(n)
                {
                    read = Some(n.clone());
                }
            });
        }
        read
    }

    pub(crate) fn in_function<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let caller = self.save_frame();
        let outermost = match &self.globals {
            None => {
                self.globals = Some(caller.clone());
                true
            }
            Some(globals) => {
                let globals = globals.clone();
                self.restore_frame(globals);
                false
            }
        };
        let made = self.nested_fns.len();
        let out = run(self);
        while self.nested_fns.len() > made {
            let (name, shadowed) = self.nested_fns.pop().expect("the loop runs while one is left");
            match shadowed {
                Some(def) => self.fns.insert(name, def),
                None => self.fns.remove(&name),
            };
        }
        self.restore_frame(caller);
        if outermost {
            self.globals = None;
        }
        out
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

    pub fn assignable_variable(&mut self, name: &str) -> Result<Value, String> {
        match self.vars.get(name) {
            Some(held) => Ok(held.clone()),
            None => reference(self.ident_value(name)?),
        }
    }

    pub fn imaginary_unit(&self) -> Option<Result<Value, String>> {
        self.on(crate::interp::enables::BIGNUM)
            .then(|| crate::interp::value_tower::make_complex(Value::Number(0.0), Value::Number(1.0)))
    }

    pub fn pushes_into(&self, name: &str, f: &str, args: &[Expr]) -> bool {
        f == "push"
            && matches!(args, [Expr::Ident(target), _] if target == name)
            && !self.var_types.contains_key(name)
            && matches!(self.vars.get(name), Some(Value::Array(_)))
            && self.reaches_builtin("push")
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

    pub(crate) fn exec_branch(&mut self, body: &[Stmt], depth: u32) -> Result<Value, String> {
        let mut last = Value::Void;
        for s in body {
            last = self.exec_stmt(s, depth)?;
        }
        Ok(last)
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
            Stmt::Assign(name, Expr::Call(f, args)) if self.pushes_into(name, f, args) => {
                let val = self.eval_expr(&args[1], depth)?;
                if let Some(Value::Array(items)) = self.vars.get_mut(name) {
                    items.push(val);
                    return Ok(Value::Void);
                }
                let target = self.eval_expr(&args[0], depth)?;
                let grown = self.assigned_value(name, pushed(target, val)?)?;
                self.vars.insert(name.clone(), grown);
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
                self.exec_branch(body, depth)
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
                if let Some(var) = self.maker_variable_read(params, body) {
                    return Err(format!("fn '{name}' cannot read '{var}' from the function around it; use a closure, which captures it"));
                }
                self.solved_fns.remove(name);
                let shadowed = self.fns.insert(name.clone(), FnDef::new(params.clone(), return_type.clone(), body.clone()));
                if self.globals.is_some() {
                    self.nested_fns.push((name.clone(), shadowed));
                }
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
            Stmt::EnumDef { name, variants, doc, public } => {
                self.enums.insert(name.clone(), variants.clone());
                self.record_doc(name.clone(), doc);
                self.record_visibility(name.clone(), *public);
                Ok(Value::Void)
            }
        }
    }

    pub(crate) fn assign_path(&mut self, lhs: &Expr, value: Value, depth: u32) -> Result<(), String> {
        let mut steps = Vec::new();
        for link in path_links(lhs) {
            steps.push(match link {
                PathLink::Field(name) => Step::Field(name.to_string()),
                PathLink::Index(index) => Step::Index(index_slot(&self.eval_expr(index, depth)?)?),
            });
        }
        let hooks = self.hooks.hooks.clone();
        match path_root(lhs) {
            Expr::Ident(name) if steps.is_empty() => {
                self.vars.insert(name.clone(), value);
                Ok(())
            }
            Expr::Ident(name) => match self.vars.get_mut(name) {
                Some(held) => write_path(held, &steps, value, &hooks),
                None => write_through(self.ident_value(name)?, &steps, value, &hooks),
            },
            _ if steps.is_empty() => Err("invalid assignment target".into()),
            temporary => write_through(self.eval_expr(temporary, depth)?, &steps, value, &hooks),
        }
    }
}
