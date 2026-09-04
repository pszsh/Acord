use std::collections::HashMap;
use std::rc::Rc;

use crate::interp::ast::{Expr, LambdaDef};
use crate::interp::spice::unwrap_spice;
use crate::interp::value::{FnRef, Value};
use crate::interp::{FnDef, Interpreter, SolvedFnDef, MAX_CALL_DEPTH};

impl Interpreter {
    pub(crate) fn apply_fn(&mut self, f: &Value, args: Vec<Value>, depth: u32) -> Result<Value, String> {
        let fref = match f {
            Value::Fn(r) => r.clone(),
            other => {
                return Err(format!(
                    "expected a function, got {}",
                    crate::interp::value::type_name(other)
                ))
            }
        };
        match fref.as_ref() {
            FnRef::Named(name) => self.call_named_with_values(name, args, depth),
            FnRef::Lambda { def, captured } => self.call_lambda(def, captured, args, depth),
        }
    }

    fn call_named_with_values(&mut self, name: &str, args: Vec<Value>, depth: u32) -> Result<Value, String> {
        let slots: Vec<String> = (0..args.len())
            .map(|i| format!("__fn_arg_{}_{}", depth, i))
            .collect();
        let saved: Vec<Option<Value>> = slots
            .iter()
            .cloned()
            .zip(args)
            .map(|(slot, v)| self.vars.insert(slot, v))
            .collect();
        let call_args: Vec<Expr> = slots.iter().map(|s| Expr::Ident(s.clone())).collect();
        let result = self.eval_call(name, &call_args, depth + 1);
        for (slot, prev) in slots.iter().zip(saved) {
            match prev {
                Some(v) => { self.vars.insert(slot.clone(), v); }
                None => { self.vars.remove(slot); }
            }
        }
        result
    }

    fn call_lambda(
        &mut self,
        def: &Rc<LambdaDef>,
        captured: &HashMap<String, Value>,
        args: Vec<Value>,
        depth: u32,
    ) -> Result<Value, String> {
        if depth >= MAX_CALL_DEPTH {
            return Err("maximum call depth exceeded".into());
        }
        if args.len() != def.params.len() {
            return Err(format!(
                "closure |{}| expects {} argument{}, got {}",
                def.params.join(", "),
                def.params.len(),
                if def.params.len() == 1 { "" } else { "s" },
                args.len()
            ));
        }
        let saved_vars = std::mem::replace(&mut self.vars, captured.clone());
        let saved_types = self.var_types.clone();
        for (pname, val) in def.params.iter().zip(args) {
            self.var_types.remove(pname);
            self.vars.insert(pname.clone(), val);
        }
        let mut result = Value::Void;
        let mut failure = None;
        for stmt in &def.body {
            match self.exec_stmt(stmt, depth + 1) {
                Ok(v) => result = v,
                Err(e) if e.starts_with('\x00') => {
                    result = self.return_slot.take().unwrap_or(Value::Void);
                    break;
                }
                Err(e) => { failure = Some(e); break; }
            }
        }
        self.vars = saved_vars;
        self.var_types = saved_types;
        match failure {
            Some(e) => Err(e),
            None => Ok(result),
        }
    }

    pub(crate) fn call_user_fn(&mut self, name: &str, args: &[Expr], depth: u32) -> Result<Value, String> {
        let fdef = self.fns.get(name).cloned()
            .ok_or_else(|| format!("undefined function '{}'", name))?;

        if args.len() != fdef.params.len() {
            return Err(format!("{}() expects {} arguments, got {}", name, fdef.params.len(), args.len()));
        }

        let mut arg_vals = Vec::new();
        for arg in args {
            arg_vals.push(self.eval_expr(arg, depth)?);
        }

        if self.compiled.is_some() {
            let safe = match self.dispatch_safe.get(name) {
                Some(&s) => s,
                None => {
                    let s = fdef.return_type.is_none()
                        && fdef.params.iter().all(|(_, t)| t.is_none())
                        && crate::interp::jit::is_pure_numeric_body(
                            &fdef.body,
                            name,
                            &|n| self.fns.contains_key(n),
                        );
                    self.dispatch_safe.insert(name.to_string(), s);
                    s
                }
            };
            if safe
                && let Some(dispatch) = &self.compiled
                && let Some(r) = dispatch.call(name, &arg_vals)
            {
                return Ok(r);
            }
        }

        let saved_vars = self.vars.clone();
        let saved_types = self.var_types.clone();
        for ((pname, pty), val) in fdef.params.iter().zip(arg_vals) {
            let bound = match pty {
                Some(t) => self.apply_annotation(&val, Some(t))
                    .map_err(|e| format!("{}(): parameter '{}': {}", name, pname, e))?,
                None => val,
            };
            if let Some(t) = pty {
                self.var_types.insert(pname.clone(), t.clone());
            } else {
                self.var_types.remove(pname);
            }
            self.vars.insert(pname.clone(), bound);
        }

        let mut result = Value::Void;
        for stmt in &fdef.body {
            match self.exec_stmt(stmt, depth + 1) {
                Ok(v) => result = v,
                Err(e) if e.starts_with('\x00') => {
                    self.vars = saved_vars;
                    self.var_types = saved_types;
                    let raw = self.return_slot.take().unwrap_or(Value::Void);
                    return self.apply_return_annotation(&fdef.return_type, raw, name);
                }
                Err(e) => {
                    self.vars = saved_vars;
                    self.var_types = saved_types;
                    return Err(e);
                }
            }
        }

        self.vars = saved_vars;
        self.var_types = saved_types;
        self.apply_return_annotation(&fdef.return_type, result, name)
    }

    pub(crate) fn call_fndef(&mut self, fndef: &FnDef, arg_vals: &[Value], depth: u32) -> Result<Value, String> {
        if depth >= MAX_CALL_DEPTH {
            return Err("maximum call depth exceeded".into());
        }
        let saved_vars = self.vars.clone();
        let saved_types = self.var_types.clone();
        for ((pname, pty), val) in fndef.params.iter().zip(arg_vals.iter()) {
            let bound = match pty {
                Some(t) => self.apply_annotation(val, Some(t))
                    .map_err(|e| format!("parameter '{}': {}", pname, e))?,
                None => val.clone(),
            };
            if let Some(t) = pty {
                self.var_types.insert(pname.clone(), t.clone());
            } else {
                self.var_types.remove(pname);
            }
            self.vars.insert(pname.clone(), bound);
        }
        let mut result = Value::Void;
        for stmt in &fndef.body {
            match self.exec_stmt(stmt, depth + 1) {
                Ok(v) => result = v,
                Err(e) if e.starts_with('\x00') => {
                    self.vars = saved_vars;
                    self.var_types = saved_types;
                    return Ok(self.return_slot.take().unwrap_or(Value::Void));
                }
                Err(e) => {
                    self.vars = saved_vars;
                    self.var_types = saved_types;
                    return Err(e);
                }
            }
        }
        self.vars = saved_vars;
        self.var_types = saved_types;
        Ok(result)
    }

    pub(crate) fn build_solved_fn_def(
        &self,
        source_fn: &str,
        target_var: &str,
        math_form: Option<(&[String], &[String])>,
    ) -> Result<SolvedFnDef, String> {
        let fdef = self.fns.get(source_fn)
            .ok_or_else(|| format!(
                "solve: source function '{}' is not defined", source_fn
            ))?;

        let (solve_idx, new_params) = match math_form {
            None => {
                let idx = fdef.params.iter()
                    .position(|(p, _)| p == target_var)
                    .ok_or_else(|| format!(
                        "solve: '{}' is not a parameter of '{}'",
                        target_var, source_fn
                    ))?;
                let mut np = Vec::with_capacity(fdef.params.len());
                np.push("target".to_string());
                for (i, (p, _)) in fdef.params.iter().enumerate() {
                    if i != idx { np.push(p.clone()); }
                }
                (idx, np)
            }
            Some((new_params, source_args)) => {
                if source_args.len() != fdef.params.len() {
                    return Err(format!(
                        "solve: '{}' takes {} argument(s), got {} in where clause",
                        source_fn, fdef.params.len(), source_args.len()
                    ));
                }
                let idx = source_args.iter()
                    .position(|a| a == target_var)
                    .ok_or_else(|| format!(
                        "solve: target '{}' does not appear in where-clause arguments",
                        target_var
                    ))?;
                if source_args.iter().filter(|a| *a == target_var).count() > 1 {
                    return Err(format!(
                        "solve: target '{}' appears more than once in where-clause arguments",
                        target_var
                    ));
                }
                let expected_rest: Vec<&String> = source_args.iter()
                    .filter(|a| *a != target_var).collect();
                let got_rest: Vec<&String> = new_params.iter().skip(1).collect();
                if expected_rest != got_rest {
                    let expected: Vec<String> = expected_rest.iter().map(|s| (*s).clone()).collect();
                    return Err(format!(
                        "solve: function parameters after the result must be [{}] to match the where clause",
                        expected.join(", ")
                    ));
                }
                (idx, new_params.to_vec())
            }
        };

        Ok(SolvedFnDef {
            source_fn: source_fn.to_string(),
            solve_param_idx: solve_idx,
            new_params,
        })
    }

    pub(crate) fn call_solved_fn(&mut self, name: &str, args: &[Expr], depth: u32) -> Result<Value, String> {
        let def = self.solved_fns.get(name).cloned()
            .ok_or_else(|| format!("undefined function '{}'", name))?;
        if args.len() != def.new_params.len() {
            return Err(format!(
                "{}() expects {} arguments, got {}",
                name, def.new_params.len(), args.len()
            ));
        }
        let mut arg_vals = Vec::with_capacity(args.len());
        for a in args {
            arg_vals.push(self.eval_expr(a, depth)?);
        }
        let (target_val, _) = unwrap_spice(&arg_vals[0]);
        let target = match target_val {
            Value::Number(n) => n,
            other => return Err(format!(
                "{}() target must be a number, got {}",
                name, other.display()
            )),
        };
        let fixed: Vec<f64> = arg_vals.iter().skip(1)
            .map(|v| {
                let (raw, _) = unwrap_spice(v);
                match raw {
                    Value::Number(n) => Ok(n),
                    other => Err(format!(
                        "{}() fixed arguments must be numbers, got {}",
                        name, other.display()
                    )),
                }
            })
            .collect::<Result<_, _>>()?;
        let result = self.numerical_solve(&def, target, &fixed, depth)?;
        Ok(Value::Number(result))
    }

    /// damped Newton's method with secant-approximated derivative.
    fn numerical_solve(
        &mut self,
        def: &SolvedFnDef,
        target: f64,
        fixed: &[f64],
        depth: u32,
    ) -> Result<f64, String> {
        const MAX_ITERS: u32 = 10_000;
        const EPSILON: f64 = 1e-10;
        const DERIV_EPSILON: f64 = 1e-14;
        const MIN_DAMP: f64 = 1e-10;

        let mut x: f64 = 1.0;
        for iter in 0..MAX_ITERS {
            let fx = match self.eval_source_at(def, x, fixed, depth) {
                Ok(v) if v.is_finite() => v - target,
                Ok(_) => {
                    return Err(format!(
                        "solve: '{}' produced a non-finite value at iteration {}",
                        def.source_fn, iter
                    ));
                }
                Err(e) => {
                    return Err(format!(
                        "solve: '{}' at iteration {}: {}",
                        def.source_fn, iter, e
                    ));
                }
            };
            if fx.abs() < EPSILON {
                return Ok(x);
            }
            let h = (x.abs() * 1e-6).max(1e-9);
            let fx_h = self.probe_finite(def, x + h, fixed, depth)
                .or_else(|_| self.probe_finite(def, x - h, fixed, depth).map(|v| {
                    2.0 * fx - v
                }))
                .map_err(|_| format!(
                    "solve: could not probe derivative of '{}' near x={}",
                    def.source_fn, x
                ))? - target;
            let dfx = (fx_h - fx) / h;
            if dfx.abs() < DERIV_EPSILON {
                return Err(format!(
                    "solve: '{}' has a flat derivative near x={} — nothing to invert",
                    def.source_fn, x
                ));
            }
            let step = fx / dfx;
            let mut alpha: f64 = 1.0;
            loop {
                let candidate = x - alpha * step;
                match self.eval_source_at(def, candidate, fixed, depth) {
                    Ok(v) if v.is_finite() => {
                        x = candidate;
                        break;
                    }
                    _ => {
                        alpha *= 0.5;
                        if alpha < MIN_DAMP {
                            return Err(format!(
                                "solve: '{}' — cannot find a finite step from x={}",
                                def.source_fn, x
                            ));
                        }
                    }
                }
            }
        }
        Err(format!(
            "solve: did not converge in {} iterations (source '{}')",
            MAX_ITERS, def.source_fn
        ))
    }

    fn probe_finite(
        &mut self,
        def: &SolvedFnDef,
        x: f64,
        fixed: &[f64],
        depth: u32,
    ) -> Result<f64, String> {
        let v = self.eval_source_at(def, x, fixed, depth)?;
        if v.is_finite() { Ok(v) } else { Err("non-finite".into()) }
    }

    fn eval_source_at(
        &mut self,
        def: &SolvedFnDef,
        x: f64,
        fixed: &[f64],
        depth: u32,
    ) -> Result<f64, String> {
        let arity = fixed.len() + 1;
        let mut call_args: Vec<Expr> = Vec::with_capacity(arity);
        let mut fixed_iter = fixed.iter();
        for i in 0..arity {
            if i == def.solve_param_idx {
                call_args.push(Expr::Num(x));
            } else {
                let v = fixed_iter.next()
                    .ok_or_else(|| "solve: arity mismatch between solved fn and fixed args".to_string())?;
                call_args.push(Expr::Num(*v));
            }
        }
        let v = self.call_user_fn(&def.source_fn, &call_args, depth)?;
        let (raw, _unit) = unwrap_spice(&v);
        match raw {
            Value::Number(n) => Ok(n),
            other => Err(format!(
                "solve: '{}' must return a number, got {}",
                def.source_fn, other.display()
            )),
        }
    }
}
