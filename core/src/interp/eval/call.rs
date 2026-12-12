use std::rc::Rc;

use crate::interp::ast::{Expr, LambdaDef};
use crate::interp::spice::unwrap_spice;
use crate::interp::value::{FnRef, Value, Vars};
use crate::interp::{FnDef, Interpreter, SolvedFnDef};

impl Interpreter {
    pub fn apply_fn(&mut self, f: &Value, args: Vec<Value>, depth: u32) -> Result<Value, String> {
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

    pub fn call_named_with_values(&mut self, name: &str, args: Vec<Value>, depth: u32) -> Result<Value, String> {
        let slots: Vec<String> = (0..args.len())
            .map(|i| format!("fn arg {} {}", depth, i))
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

    pub fn bound_parameter(&self, owner: Option<&str>, param: &str, declared: &str, val: Value) -> Result<Value, String> {
        self.apply_annotation(&val, Some(declared)).map_err(|e| match owner {
            Some(fn_name) => format!("{}(): parameter '{}': {}", fn_name, param, e),
            None => format!("parameter '{}': {}", param, e),
        })
    }

    pub fn closure_value(&self, def: Rc<LambdaDef>, locals: Vec<(String, Value)>) -> Value {
        let mut captured = self.vars.clone();
        captured.extend(locals);
        Value::Fn(Rc::new(FnRef::Lambda { def, captured }))
    }

    fn call_lambda(
        &mut self,
        def: &Rc<LambdaDef>,
        captured: &Vars,
        args: Vec<Value>,
        depth: u32,
    ) -> Result<Value, String> {
        if self.limits.call_depth.is_some_and(|max| depth >= max) {
            return Err(crate::interp::errors::call_depth_exceeded());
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
        self.in_function(|interp| {
            interp.vars = captured.clone();
            if let Some(dispatch) = interp.compiled.clone()
                && let Some(ran) = dispatch.call_closure(interp, depth, def, &args)
            {
                return ran;
            }
            for (pname, val) in def.params.iter().zip(args) {
                interp.var_types.remove(pname);
                interp.vars.insert(pname.clone(), val);
            }
            let mut result = Value::Void;
            for stmt in &def.body {
                match interp.exec_stmt(stmt, depth + 1) {
                    Ok(v) => result = v,
                    Err(e) if e == super::RETURNED => {
                        result = interp.return_slot.take().unwrap_or(Value::Void);
                        break;
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(result)
        })
    }

    pub(crate) fn call_user_fn(&mut self, name: &str, args: &[Expr], depth: u32) -> Result<Value, String> {
        let fdef = self.fns.get(name).cloned()
            .ok_or_else(|| format!("undefined function '{}'", name))?;
        takes(name, &fdef, args.len(), 0)?;

        let mut arg_vals = Vec::new();
        for arg in args {
            arg_vals.push(self.eval_expr(arg, depth)?);
        }

        self.in_function(|interp| {
            if let Some(dispatch) = interp.compiled.clone()
                && let Some(ran) = dispatch.call(interp, depth, name, &arg_vals)
            {
                return ran;
            }
            interp.call_fndef(name, &fdef, arg_vals, depth)
        })
    }

    pub(crate) fn call_method(
        &mut self,
        type_name: &str,
        method: &str,
        fndef: &FnDef,
        arg_vals: &[Value],
        implicit: usize,
        depth: u32,
    ) -> Result<Value, String> {
        let name = format!("{type_name}::{method}");
        takes(&name, fndef, arg_vals.len(), implicit)?;
        self.in_function(|interp| {
            if let Some(dispatch) = interp.compiled.clone()
                && let Some(ran) = dispatch.call(interp, depth, &name, arg_vals)
            {
                return ran;
            }
            interp.call_fndef(&name, fndef, arg_vals.to_vec(), depth)
        })
    }

    fn call_fndef(&mut self, name: &str, fndef: &FnDef, arg_vals: Vec<Value>, depth: u32) -> Result<Value, String> {
        if self.limits.call_depth.is_some_and(|max| depth >= max) {
            return Err(crate::interp::errors::call_depth_exceeded());
        }
        for ((pname, pty), val) in fndef.params.iter().zip(arg_vals) {
            let bound = match pty {
                Some(t) => self.bound_parameter(Some(name), pname, t, val)?,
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
        for stmt in &fndef.body {
            match self.exec_stmt(stmt, depth + 1) {
                Ok(v) => result = v,
                Err(e) if e == super::RETURNED => {
                    result = self.return_slot.take().unwrap_or(Value::Void);
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        self.apply_return_annotation(&fndef.return_type, result, name)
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
        let target = target_val.as_f64().ok_or_else(|| format!(
            "{}() target must be a number, got {}",
            name, target_val.display()
        ))?;
        let fixed: Vec<f64> = arg_vals.iter().skip(1)
            .map(|v| {
                let (raw, _) = unwrap_spice(v);
                raw.as_f64().ok_or_else(|| format!(
                    "{}() fixed arguments must be numbers, got {}",
                    name, raw.display()
                ))
            })
            .collect::<Result<_, _>>()?;
        let result = self.numerical_solve(&Inversion { def: &def, target, fixed: &fixed, depth })?;
        Ok(Value::Number(result))
    }

    fn numerical_solve(&mut self, inv: &Inversion) -> Result<f64, String> {
        const MAX_ITERS: u32 = 10_000;
        let close = |r: f64| r.abs() <= 8.0 * f64::EPSILON * inv.target.abs();
        let settled = |dx: f64, x: f64| dx.abs() <= 8.0 * f64::EPSILON * x.abs();

        let (mut bracket, (mut x, mut r)) = match self.probe_outward(inv, close) {
            Probed::Root(x) => return Ok(x),
            Probed::Bracketed(b) => (Some(b), b.best()),
            Probed::Unbracketed(Some(best)) => (None, best),
            Probed::Unbracketed(None) => (None, (1.0, self.residual_at(inv, 1.0, 0)?)),
        };

        for iter in 1..=MAX_ITERS {
            if close(r) {
                return Ok(x);
            }
            if let Some(b) = &mut bracket {
                b.narrow(x, r);
                if settled(b.width(), x) {
                    return b.closed(&inv.def.source_fn);
                }
            }
            let step = self.newton_step(inv, x, r);
            if let Some(step) = step && settled(step, x) {
                return Ok(x - step);
            }
            let next = step.and_then(|step| self.damped_step(inv, x, step, bracket));
            (x, r) = match (next, bracket) {
                (Some(found), _) => found,
                (None, Some(b)) => (b.mid(), self.residual_at(inv, b.mid(), iter)?),
                (None, None) if step.is_none() => {
                    return Err(format!(
                        "solve: '{}' has a flat derivative near x={} — nothing to invert",
                        inv.def.source_fn, x
                    ));
                }
                (None, None) => {
                    return Err(format!(
                        "solve: '{}' — cannot find a finite step from x={}",
                        inv.def.source_fn, x
                    ));
                }
            };
        }
        Err(format!(
            "solve: did not converge in {} iterations (source '{}')",
            MAX_ITERS, inv.def.source_fn
        ))
    }

    fn residual(&mut self, inv: &Inversion, x: f64) -> Result<f64, String> {
        self.probe_finite(inv.def, x, inv.fixed, inv.depth).map(|v| v - inv.target)
    }

    fn residual_at(&mut self, inv: &Inversion, x: f64, iter: u32) -> Result<f64, String> {
        match self.eval_source_at(inv.def, x, inv.fixed, inv.depth) {
            Ok(v) if v.is_finite() => Ok(v - inv.target),
            Ok(_) => Err(format!(
                "solve: '{}' produced a non-finite value at iteration {}",
                inv.def.source_fn, iter
            )),
            Err(e) => Err(format!("solve: '{}' at iteration {}: {}", inv.def.source_fn, iter, e)),
        }
    }

    fn probe_outward(&mut self, inv: &Inversion, close: impl Fn(f64) -> bool) -> Probed {
        let mut xs: Vec<f64> = (-15..=15)
            .flat_map(|k| {
                let magnitude = 10f64.powi(k);
                [-magnitude, magnitude]
            })
            .collect();
        xs.push(0.0);
        xs.sort_by(|a, b| (a - 1.0).abs().total_cmp(&(b - 1.0).abs()));
        let mut ends: Option<(Probe, Probe)> = None;
        let mut best: Option<(f64, f64)> = None;
        for x in xs {
            let r = self
                .eval_source_at(inv.def, x, inv.fixed, inv.depth)
                .ok()
                .filter(|v| !v.is_nan())
                .map(|v| v - inv.target);
            if let Some(r) = r {
                if close(r) {
                    return Probed::Root(x);
                }
                if r.is_finite() && best.is_none_or(|(_, held)| r.abs() < held.abs()) {
                    best = Some((x, r));
                }
            }
            let probe = (x, r);
            let (pair, widened) = match ends {
                None => (None, (probe, probe)),
                Some((low, high)) if x < low.0 => (Some((probe, low)), (probe, high)),
                Some((low, high)) => (Some((high, probe)), (low, probe)),
            };
            ends = Some(widened);
            if let Some(bracket) = pair.and_then(|(lo, hi)| Bracket::between(lo, hi)) {
                return Probed::Bracketed(bracket);
            }
        }
        Probed::Unbracketed(best)
    }

    fn newton_step(&mut self, inv: &Inversion, x: f64, r: f64) -> Option<f64> {
        let h = (x.abs() * 1e-6).max(1e-18);
        let slope = self
            .residual(inv, x + h)
            .map(|ahead| (ahead - r) / h)
            .or_else(|_| self.residual(inv, x - h).map(|behind| (r - behind) / h))
            .ok()?;
        let step = r / slope;
        step.is_finite().then_some(step)
    }

    fn damped_step(&mut self, inv: &Inversion, x: f64, step: f64, bracket: Option<Bracket>) -> Option<(f64, f64)> {
        const MIN_DAMP: f64 = 1e-12;
        let mut alpha: f64 = 1.0;
        while alpha >= MIN_DAMP {
            let candidate = x - alpha * step;
            if bracket.is_none_or(|b| b.holds(candidate))
                && let Ok(r) = self.residual(inv, candidate)
            {
                return Some((candidate, r));
            }
            alpha *= 0.5;
        }
        None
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
        raw.as_f64().ok_or_else(|| format!(
            "solve: '{}' must return a number, got {}",
            def.source_fn, raw.display()
        ))
    }
}

struct Inversion<'a> {
    def: &'a SolvedFnDef,
    target: f64,
    fixed: &'a [f64],
    depth: u32,
}

type Probe = (f64, Option<f64>);

enum Probed {
    Root(f64),
    Bracketed(Bracket),
    Unbracketed(Option<(f64, f64)>),
}

#[derive(Clone, Copy)]
struct Bracket {
    lo: f64,
    r_lo: f64,
    hi: f64,
    r_hi: f64,
    entry: f64,
}

impl Bracket {
    fn between((lo, r_lo): Probe, (hi, r_hi): Probe) -> Option<Bracket> {
        let (r_lo, r_hi) = (r_lo?, r_hi?);
        let entry = r_lo.abs().min(r_hi.abs());
        ((r_lo < 0.0) != (r_hi < 0.0) && entry.is_finite()).then_some(Bracket { lo, r_lo, hi, r_hi, entry })
    }

    fn best(&self) -> (f64, f64) {
        match self.r_lo.abs() < self.r_hi.abs() {
            true => (self.lo, self.r_lo),
            false => (self.hi, self.r_hi),
        }
    }

    fn narrow(&mut self, x: f64, r: f64) {
        match (r < 0.0) == (self.r_lo < 0.0) {
            true => (self.lo, self.r_lo) = (x, r),
            false => (self.hi, self.r_hi) = (x, r),
        }
    }

    fn holds(&self, x: f64) -> bool {
        x > self.lo && x < self.hi
    }

    fn width(&self) -> f64 {
        self.hi - self.lo
    }

    fn mid(&self) -> f64 {
        0.5 * (self.lo + self.hi)
    }

    fn closed(&self, source_fn: &str) -> Result<f64, String> {
        let (x, r) = self.best();
        match r.abs() <= self.entry {
            true => Ok(x),
            false => Err(format!("solve: '{source_fn}' jumps past the target near x={x} without reaching it")),
        }
    }
}

fn takes(name: &str, fndef: &FnDef, given: usize, implicit: usize) -> Result<(), String> {
    match given == fndef.params.len() {
        true => Ok(()),
        false => Err(format!("{}() expects {} arguments, got {}", name, fndef.params.len() - implicit.min(fndef.params.len()), given - implicit)),
    }
}
