use std::collections::{HashMap, HashSet};

use acord_core::interp::{typed_higher, Expr, LambdaDef, Op, Stmt, TypedHigher};

pub const EXACT_INT_LIMIT: f64 = 9007199254740992.0;
pub const I64_LIMIT: f64 = 9223372036854775808.0;

#[derive(Debug, Default, Clone)]
pub struct FnFacts {
    pub params: Vec<bool>,
    pub locals: HashSet<String>,
    pub returns: bool,
    pub requires_int_args: bool,
    pub bounded: Vec<bool>,
    pub bounded_locals: HashSet<String>,
    pub param_deps: HashMap<String, HashSet<usize>>,
    pub exact_divisions: HashSet<usize>,
}

#[derive(Debug, Default, Clone)]
pub struct Integrality {
    fns: HashMap<String, FnFacts>,
}

impl Integrality {
    #[cfg(test)]
    pub fn facts(&self, name: &str) -> Option<&FnFacts> {
        self.fns.get(name)
    }

    pub fn integral_params(&self, name: &str) -> &[bool] {
        match self.fns.get(name) {
            Some(f) if f.requires_int_args => f.params.as_slice(),
            _ => &[],
        }
    }

    pub fn whole_params(&self, name: &str) -> &[bool] {
        self.fns.get(name).map(|f| f.params.as_slice()).unwrap_or(&[])
    }

    pub fn returns_whole(&self, name: &str) -> bool {
        self.fns.get(name).is_some_and(|f| f.returns)
    }

    pub fn exact_divisions(&self, name: &str) -> HashSet<usize> {
        self.fns.get(name).map(|f| f.exact_divisions.clone()).unwrap_or_default()
    }

    pub fn local_is_whole(&self, name: &str, var: &str) -> bool {
        self.fns.get(name).is_some_and(|f| f.locals.contains(var))
    }

    pub fn bounded_params(&self, name: &str) -> &[bool] {
        self.fns.get(name).map(|f| f.bounded.as_slice()).unwrap_or(&[])
    }

    pub fn param_is_bounded(&self, name: &str, params: &[String], e: &Expr) -> bool {
        let Expr::Ident(v) = e else { return false };
        let Some(facts) = self.fns.get(name) else { return false };
        if let Some(i) = params.iter().position(|p| p == v) {
            return facts.bounded.get(i).copied().unwrap_or(false);
        }
        facts.bounded_locals.contains(v)
            && facts
                .param_deps
                .get(v)
                .map(|d| d.iter().all(|&i| facts.bounded.get(i).copied().unwrap_or(false)))
                .unwrap_or(false)
    }

    pub fn analyze(fns: &[(&str, &[String], &[Stmt])]) -> Self {
        let mut out = Integrality::default();
        for (name, params, body) in fns {
            let mut facts = FnFacts {
                params: vec![true; params.len()],
                returns: true,
                exact_divisions: exact_divisions(body),
                ..Default::default()
            };
            collect_locals(body, &mut facts.locals);
            out.fns.insert((*name).to_string(), facts);
        }

        let mut changed = true;
        while changed {
            changed = false;
            for (name, params, body) in fns {
                let ctx = Ctx { fns: &out, params, facts: &out.fns[*name], bound: &[] };
                let mut retract_locals: Vec<String> = Vec::new();
                let mut retract_params: Vec<(String, usize)> = Vec::new();
                let mut ret_integral = true;
                scan(body, &ctx, &mut retract_locals, &mut retract_params, &mut ret_integral);

                let facts = out.fns.get_mut(*name).expect("declared above");
                for v in retract_locals {
                    changed |= facts.locals.remove(&v);
                    if let Some(i) = params.iter().position(|p| *p == v)
                        && facts.params[i]
                    {
                        facts.params[i] = false;
                        changed = true;
                    }
                }
                if !ret_integral && facts.returns {
                    facts.returns = false;
                    changed = true;
                }
                for (callee, idx) in retract_params {
                    if let Some(c) = out.fns.get_mut(&callee)
                        && c.params.get(idx).copied().unwrap_or(false)
                    {
                        c.params[idx] = false;
                        changed = true;
                    }
                }
            }
        }

        for (name, _, body) in fns {
            out.fns.get_mut(*name).expect("declared above").bounded_locals =
                collect_all_locals(body);
        }

        let mut settling = true;
        while settling {
            settling = false;
            for (name, params, body) in fns {
                let (unbounded, deps) = {
                    let ctx = Ctx { fns: &out, params, facts: &out.fns[*name], bound: &[] };
                    let mut unbounded = Vec::new();
                    let mut deps = out.fns[*name].param_deps.clone();
                    scan_bounds(body, &ctx, &mut unbounded, &mut deps);
                    (unbounded, deps)
                };
                let facts = out.fns.get_mut(*name).expect("declared above");
                for v in unbounded {
                    settling |= facts.bounded_locals.remove(&v);
                }
                if facts.param_deps != deps {
                    facts.param_deps = deps;
                    settling = true;
                }
            }
        }

        for (name, params, body) in fns {
            let (needs, bounded) = {
                let ctx = Ctx { fns: &out, params, facts: &out.fns[*name], bound: &[] };
                let mut found = false;
                let mut bounded = vec![false; params.len()];
                seek_guarded_mod(body, &ctx, &mut found, &mut bounded);
                (found, bounded)
            };
            let facts = out.fns.get_mut(*name).expect("declared above");
            facts.requires_int_args = needs;
            facts.bounded = bounded;
        }
        out
    }

    pub fn uses_params(&self, e: &Expr, name: &str, params: &[String]) -> bool {
        let Some(facts) = self.fns.get(name) else { return true };
        let ctx = Ctx { fns: self, params, facts, bound: &[] };
        let mut used = HashSet::new();
        params_used(e, &ctx, &mut used);
        !used.is_empty()
    }

    pub fn expr_is_integral(&self, e: &Expr, name: &str, params: &[String]) -> bool {
        match self.fns.get(name) {
            Some(facts) => {
                let ctx = Ctx { fns: self, params, facts, bound: &[] };
                expr_integral(e, &ctx)
            }
            None => false,
        }
    }
}

struct Ctx<'a> {
    fns: &'a Integrality,
    params: &'a [String],
    facts: &'a FnFacts,
    bound: &'a [(&'a str, bool)],
}

impl Ctx<'_> {
    fn ident(&self, n: &str) -> bool {
        if let Some(&(_, whole)) = self.bound.iter().find(|(name, _)| *name == n) {
            return whole;
        }
        if let Some(i) = self.params.iter().position(|p| p == n) {
            return self.facts.params.get(i).copied().unwrap_or(false);
        }
        self.facts.locals.contains(n)
    }
}

fn collect_all_locals(body: &[Stmt]) -> HashSet<String> {
    let mut out = HashSet::new();
    collect_locals(body, &mut out);
    out
}

fn collect_locals(body: &[Stmt], out: &mut HashSet<String>) {
    for s in body {
        match s {
            Stmt::Let(n, _, _) | Stmt::Assign(n, _) => {
                out.insert(n.clone());
            }
            Stmt::ForLoop(v, _, b) => {
                out.insert(v.clone());
                collect_locals(b, out);
            }
            Stmt::While(_, b) => collect_locals(b, out),
            Stmt::IfElse(_, t, e) => {
                collect_locals(t, out);
                if let Some(e) = e {
                    collect_locals(e, out);
                }
            }
            _ => {}
        }
    }
}

fn scan(
    body: &[Stmt],
    ctx: &Ctx,
    bad_locals: &mut Vec<String>,
    bad_params: &mut Vec<(String, usize)>,
    ret_integral: &mut bool,
) {
    for s in body {
        match s {
            Stmt::Let(n, _, e) | Stmt::Assign(n, e) => {
                if !expr_integral(e, ctx) {
                    bad_locals.push(n.clone());
                }
                calls(e, ctx, bad_params);
            }
            Stmt::ForLoop(v, iter, b) => {
                if !whole_range(iter, ctx) {
                    bad_locals.push(v.clone());
                }
                calls(iter, ctx, bad_params);
                scan(b, ctx, bad_locals, bad_params, ret_integral);
            }
            Stmt::While(c, b) => {
                calls(c, ctx, bad_params);
                scan(b, ctx, bad_locals, bad_params, ret_integral);
            }
            Stmt::IfElse(c, t, e) => {
                calls(c, ctx, bad_params);
                scan(t, ctx, bad_locals, bad_params, ret_integral);
                if let Some(e) = e {
                    scan(e, ctx, bad_locals, bad_params, ret_integral);
                }
            }
            Stmt::Return(e) | Stmt::ExprStmt(e) => {
                if !expr_integral(e, ctx) {
                    *ret_integral = false;
                }
                calls(e, ctx, bad_params);
            }
            Stmt::PathAssign(target, e) => {
                if let Expr::Index(root, _) = target
                    && let Expr::Ident(n) = &**root
                    && !expr_integral(e, ctx)
                {
                    bad_locals.push(n.clone());
                }
                calls(target, ctx, bad_params);
                calls(e, ctx, bad_params);
            }
            _ => {
                *ret_integral = false;
            }
        }
    }
}

fn whole_range(iter: &Expr, ctx: &Ctx) -> bool {
    match iter {
        Expr::Range(a, z) => expr_integral(a, ctx) && expr_integral(z, ctx),
        Expr::Call(name, args) if name == "range" && args.len() == 2 => {
            expr_integral(&args[0], ctx) && expr_integral(&args[1], ctx)
        }
        whole_array => expr_integral(whole_array, ctx),
    }
}

pub fn closure_is_whole(def: &LambdaDef, items_whole: bool, integral: &Integrality, name: &str, params: &[String]) -> bool {
    let Some(facts) = integral.fns.get(name) else { return false };
    let ctx = Ctx { fns: integral, params, facts, bound: &[] };
    closure_whole(def, items_whole, &ctx)
}

fn closure_whole(def: &LambdaDef, items_whole: bool, ctx: &Ctx) -> bool {
    let [Stmt::Return(e) | Stmt::ExprStmt(e)] = def.body.as_slice() else { return false };
    let [param] = def.params.as_slice() else { return false };
    let bound = [(param.as_str(), items_whole)];
    let inner = Ctx { fns: ctx.fns, params: ctx.params, facts: ctx.facts, bound: &bound };
    expr_integral(e, &inner)
}

fn calls(e: &Expr, ctx: &Ctx, bad_params: &mut Vec<(String, usize)>) {
    match e {
        Expr::Call(name, args) => {
            if ctx.fns.fns.contains_key(name) {
                for (i, a) in args.iter().enumerate() {
                    if !expr_integral(a, ctx) {
                        bad_params.push((name.clone(), i));
                    }
                }
            }
            for a in args {
                calls(a, ctx, bad_params);
            }
        }
        Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::Index(a, b) => {
            calls(a, ctx, bad_params);
            calls(b, ctx, bad_params);
        }
        Expr::UnaryOp(_, a) => calls(a, ctx, bad_params),
        Expr::Array(items) => {
            for i in items {
                calls(i, ctx, bad_params);
            }
        }
        _ => {}
    }
}

fn expr_bounded(e: &Expr, ctx: &Ctx) -> bool {
    match e {
        Expr::Num(n) => n.is_finite() && n.abs() < EXACT_INT_LIMIT,
        Expr::Ident(v) => match ctx.params.iter().position(|p| p == v) {
            Some(_) => true,
            None => ctx.facts.bounded_locals.contains(v),
        },
        Expr::UnaryOp(Op::Neg, a) => expr_bounded(a, ctx),
        Expr::BinOp(Op::Div, a, b) => {
            expr_bounded(a, ctx) && matches!(**b, Expr::Num(d) if d.abs() >= 1.0)
        }
        Expr::BinOp(Op::Mod, a, _) => expr_bounded(a, ctx),
        Expr::Call(name, args) => match name.as_str() {
            "floor" | "ceil" | "round" | "abs" => {
                args.len() == 1 && expr_bounded(&args[0], ctx)
            }
            "min" | "max" => args.iter().all(|a| expr_bounded(a, ctx)),
            _ => false,
        },
        _ => false,
    }
}

fn params_used(e: &Expr, ctx: &Ctx, out: &mut HashSet<usize>) {
    match e {
        Expr::Ident(v) => match ctx.params.iter().position(|p| p == v) {
            Some(i) => {
                out.insert(i);
            }
            None => {
                if let Some(d) = ctx.facts.param_deps.get(v) {
                    out.extend(d.iter().copied());
                }
            }
        },
        Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::Index(a, b) => {
            params_used(a, ctx, out);
            params_used(b, ctx, out);
        }
        Expr::UnaryOp(_, a) => params_used(a, ctx, out),
        Expr::Call(_, args) | Expr::Array(args) => {
            for a in args {
                params_used(a, ctx, out);
            }
        }
        _ => {}
    }
}

fn scan_bounds(
    body: &[Stmt],
    ctx: &Ctx,
    unbounded: &mut Vec<String>,
    deps: &mut HashMap<String, HashSet<usize>>,
) {
    for s in body {
        match s {
            Stmt::Let(n, _, e) | Stmt::Assign(n, e) => {
                if !expr_bounded(e, ctx) {
                    unbounded.push(n.clone());
                }
                let entry = deps.entry(n.clone()).or_default();
                let mut used = HashSet::new();
                params_used(e, ctx, &mut used);
                entry.extend(used);
            }
            Stmt::ForLoop(v, _, b) => {
                unbounded.push(v.clone());
                scan_bounds(b, ctx, unbounded, deps);
            }
            Stmt::While(_, b) => scan_bounds(b, ctx, unbounded, deps),
            Stmt::IfElse(_, t, e) => {
                scan_bounds(t, ctx, unbounded, deps);
                if let Some(e) = e {
                    scan_bounds(e, ctx, unbounded, deps);
                }
            }
            _ => {}
        }
    }
}

fn seek_guarded_mod(body: &[Stmt], ctx: &Ctx, found: &mut bool, bounded: &mut [bool]) {
    for s in body {
        match s {
            Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => {
                expr_has_guarded_mod(e, ctx, found, bounded)
            }
            Stmt::While(c, b) => {
                expr_has_guarded_mod(c, ctx, found, bounded);
                seek_guarded_mod(b, ctx, found, bounded);
            }
            Stmt::ForLoop(_, it, b) => {
                expr_has_guarded_mod(it, ctx, found, bounded);
                seek_guarded_mod(b, ctx, found, bounded);
            }
            Stmt::IfElse(c, t, e) => {
                expr_has_guarded_mod(c, ctx, found, bounded);
                seek_guarded_mod(t, ctx, found, bounded);
                if let Some(e) = e {
                    seek_guarded_mod(e, ctx, found, bounded);
                }
            }
            _ => {}
        }
    }
}

fn expr_has_guarded_mod(e: &Expr, ctx: &Ctx, found: &mut bool, bounded: &mut [bool]) {
    match e {
        Expr::BinOp(Op::Mod, a, b) => {
            let literal_pow2 = matches!(**b, Expr::Num(d)
                if d.is_finite() && d != 0.0 && d.to_bits() & 0x000F_FFFF_FFFF_FFFF == 0);
            if !literal_pow2 && expr_integral(a, ctx) && expr_integral(b, ctx) {
                *found = true;
                if let Expr::Ident(v) = &**a {
                    match ctx.params.iter().position(|p| p == v) {
                        Some(i) => bounded[i] = true,
                        None => {
                            if ctx.facts.bounded_locals.contains(v)
                                && let Some(d) = ctx.facts.param_deps.get(v)
                            {
                                for &i in d {
                                    bounded[i] = true;
                                }
                            }
                        }
                    }
                }
            }
            expr_has_guarded_mod(a, ctx, found, bounded);
            expr_has_guarded_mod(b, ctx, found, bounded);
        }
        Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::Index(a, b) => {
            expr_has_guarded_mod(a, ctx, found, bounded);
            expr_has_guarded_mod(b, ctx, found, bounded);
        }
        Expr::UnaryOp(_, a) => expr_has_guarded_mod(a, ctx, found, bounded),
        Expr::Call(_, args) | Expr::Array(args) => {
            for a in args {
                expr_has_guarded_mod(a, ctx, found, bounded);
            }
        }
        _ => {}
    }
}

pub fn whole_literal(n: f64) -> bool {
    n.is_finite() && n == n.trunc() && n.abs() < I64_LIMIT
}

pub fn nonzero_literal(e: &Expr) -> Option<f64> {
    match e {
        Expr::Num(n) if whole_literal(*n) && *n != 0.0 => Some(*n),
        Expr::UnaryOp(Op::Neg, a) => nonzero_literal(a).map(|n| -n),
        _ => None,
    }
}

fn literal_value(e: &Expr) -> Option<f64> {
    match e {
        Expr::Num(n) => Some(*n),
        Expr::UnaryOp(Op::Neg, a) => literal_value(a).map(|n| -n),
        _ => None,
    }
}

pub fn exponent_literal(e: &Expr) -> Option<u32> {
    match e {
        Expr::Num(n) if whole_literal(*n) && *n >= 0.0 && *n <= u32::MAX as f64 => Some(*n as u32),
        _ => None,
    }
}

fn expr_integral(e: &Expr, ctx: &Ctx) -> bool {
    match e {
        Expr::Array(items) => items.iter().all(|x| expr_integral(x, ctx)),
        Expr::Index(items, _) => expr_integral(items, ctx),
        Expr::Num(n) => whole_literal(*n),
        Expr::Bool(_) => true,
        Expr::Ident(n) => ctx.ident(n),
        Expr::UnaryOp(Op::Neg, a) => expr_integral(a, ctx),
        Expr::UnaryOp(Op::Not, _) => true,
        Expr::BinOp(op, a, b) => match op {
            Op::Add | Op::Sub | Op::Mul => expr_integral(a, ctx) && expr_integral(b, ctx),
            Op::Mod => expr_integral(a, ctx) && expr_integral(b, ctx) && literal_value(b) != Some(0.0),
            Op::Div => {
                ctx.facts.exact_divisions.contains(&address(e))
                    && expr_integral(a, ctx)
                    && expr_integral(b, ctx)
            }
            Op::Pow => expr_integral(a, ctx) && expr_integral(b, ctx) && literal_value(b).is_none_or(|e| e >= 0.0),
            Op::Lt | Op::Gt | Op::Lte | Op::Gte | Op::Eq | Op::Neq | Op::And | Op::Or => true,
            _ => false,
        },
        Expr::Call(name, args) if ctx.fns.fns.contains_key(name) => ctx.fns.fns.get(name).is_some_and(|f| f.returns),
        Expr::Call(name, args) if typed_higher(name, args).is_some() => {
            let (higher, def) = typed_higher(name, args).expect("checked just above");
            let items = expr_integral(&args[0], ctx);
            match higher {
                TypedHigher::Map => closure_whole(def, items, ctx),
                TypedHigher::Filter => items,
                _ => false,
            }
        }
        Expr::Call(name, args) => match name.as_str() {
            "range" => args.len() == 2,
            "sum" | "min" | "max" => args.len() == 1 && expr_integral(&args[0], ctx),
            "push" => args.len() == 2 && args.iter().all(|a| expr_integral(a, ctx)),
            "floor" | "ceil" => args.len() == 1 && (expr_integral(&args[0], ctx) || whole_quotient(&args[0], ctx)),
            "round" | "abs" => args.len() == 1 && expr_integral(&args[0], ctx),
            "len" | "count" => args.len() == 1,
            super::inline::INLINED_DEPTH => super::inline::marked_depth(args).is_ok(),
            _ => ctx.fns.fns.get(name).map(|f| f.returns).unwrap_or(false),
        },
        _ => false,
    }
}

fn whole_quotient(e: &Expr, ctx: &Ctx) -> bool {
    matches!(e, Expr::BinOp(Op::Div, a, b) if expr_integral(a, ctx) && expr_integral(b, ctx))
}

pub fn address(e: &Expr) -> usize {
    e as *const Expr as usize
}

fn exact_divisions(body: &[Stmt]) -> HashSet<usize> {
    let mut out = HashSet::new();
    find_guards(body, &mut out);
    out
}

fn remainder_guard(cond: &Expr) -> Option<(&str, &Expr)> {
    let Expr::BinOp(Op::Eq, lhs, rhs) = cond else { return None };
    if !matches!(**rhs, Expr::Num(z) if z == 0.0) {
        return None;
    }
    let Expr::BinOp(Op::Mod, x, d) = &**lhs else { return None };
    let Expr::Ident(x) = &**x else { return None };
    match &**d {
        Expr::Ident(_) => Some((x.as_str(), &**d)),
        other => nonzero_literal(other).map(|_| (x.as_str(), other)),
    }
}

fn find_guards(body: &[Stmt], out: &mut HashSet<usize>) {
    for s in body {
        match s {
            Stmt::IfElse(c, t, e) => {
                if let Some((x, d)) = remainder_guard(c) {
                    guarded(t, x, d, out);
                }
                find_guards(t, out);
                if let Some(e) = e {
                    find_guards(e, out);
                }
            }
            Stmt::While(c, b) => {
                if let Some((x, d)) = remainder_guard(c) {
                    guarded(b, x, d, out);
                }
                find_guards(b, out);
            }
            Stmt::ForLoop(_, _, b) => find_guards(b, out),
            _ => {}
        }
    }
}

fn guarded(block: &[Stmt], x: &str, d: &Expr, out: &mut HashSet<usize>) {
    let divisor_name = match d {
        Expr::Ident(n) => Some(n.as_str()),
        _ => None,
    };
    let touches = |s: &Stmt| assigns(s, x) || divisor_name.is_some_and(|n| assigns(s, n));
    for s in block {
        match s {
            Stmt::Let(n, _, e) | Stmt::Assign(n, e) => {
                divisions_of(e, x, d, out);
                if n == x || divisor_name == Some(n.as_str()) {
                    return;
                }
            }
            Stmt::Return(e) | Stmt::ExprStmt(e) => divisions_of(e, x, d, out),
            compound => {
                if touches(compound) {
                    return;
                }
                stmt_divisions(compound, x, d, out);
            }
        }
    }
}

fn stmt_divisions(s: &Stmt, x: &str, d: &Expr, out: &mut HashSet<usize>) {
    match s {
        Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => {
            divisions_of(e, x, d, out)
        }
        Stmt::While(c, b) | Stmt::ForLoop(_, c, b) => {
            divisions_of(c, x, d, out);
            b.iter().for_each(|s| stmt_divisions(s, x, d, out));
        }
        Stmt::IfElse(c, t, e) => {
            divisions_of(c, x, d, out);
            t.iter().for_each(|s| stmt_divisions(s, x, d, out));
            e.iter().flatten().for_each(|s| stmt_divisions(s, x, d, out));
        }
        _ => {}
    }
}

fn assigns(s: &Stmt, name: &str) -> bool {
    match s {
        Stmt::Let(n, _, _) | Stmt::Assign(n, _) => n == name,
        Stmt::While(_, b) => b.iter().any(|s| assigns(s, name)),
        Stmt::ForLoop(v, _, b) => v == name || b.iter().any(|s| assigns(s, name)),
        Stmt::IfElse(_, t, e) => {
            t.iter().any(|s| assigns(s, name)) || e.iter().flatten().any(|s| assigns(s, name))
        }
        _ => false,
    }
}

fn same_divisor(a: &Expr, b: &Expr) -> bool {
    match (a, b) {
        (Expr::Ident(p), Expr::Ident(q)) => p == q,
        _ => matches!((nonzero_literal(a), nonzero_literal(b)), (Some(p), Some(q)) if p == q),
    }
}

fn divisions_of(e: &Expr, x: &str, d: &Expr, out: &mut HashSet<usize>) {
    match e {
        Expr::BinOp(op, a, b) => {
            if *op == Op::Div && matches!(&**a, Expr::Ident(n) if n == x) && same_divisor(b, d) {
                out.insert(address(e));
            }
            divisions_of(a, x, d, out);
            divisions_of(b, x, d, out);
        }
        Expr::UnaryOp(_, a) => divisions_of(a, x, d, out),
        Expr::Range(a, b) | Expr::Index(a, b) => {
            divisions_of(a, x, d, out);
            divisions_of(b, x, d, out);
        }
        Expr::Call(_, args) | Expr::Array(args) => args.iter().for_each(|a| divisions_of(a, x, d, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acord_core::interp::parse_program;

    type FnDefs = Vec<(String, Vec<String>, Vec<Stmt>)>;

    fn analyze(src: &str) -> (Integrality, FnDefs) {
        let stmts = parse_program(src).unwrap();
        let defs: FnDefs = stmts
            .iter()
            .filter_map(|s| match s {
                Stmt::FnDef { name, params, body, .. } => Some((
                    name.clone(),
                    params.iter().map(|(p, _)| p.clone()).collect(),
                    body.clone(),
                )),
                _ => None,
            })
            .collect();
        let view: Vec<(&str, &[String], &[Stmt])> =
            defs.iter().map(|(n, p, b)| (n.as_str(), p.as_slice(), b.as_slice())).collect();
        (Integrality::analyze(&view), defs)
    }

    #[test]
    fn integer_counters_are_integral() {
        let (i, _) = analyze("fn f() {\n let x = 0\n while (x < 10) { x = x + 1 }\n return x\n}");
        assert!(i.facts("f").unwrap().locals.contains("x"));
        assert!(i.facts("f").unwrap().returns);
    }

    #[test]
    fn division_breaks_integrality() {
        let (i, _) = analyze("fn f() {\n let x = 7\n x = x / 2\n return x\n}");
        assert!(!i.facts("f").unwrap().locals.contains("x"));
        assert!(!i.facts("f").unwrap().returns);
    }

    #[test]
    fn fractional_literal_breaks_integrality() {
        let (i, _) = analyze("fn f() {\n let x = 1.5\n return x\n}");
        assert!(!i.facts("f").unwrap().locals.contains("x"));
    }

    #[test]
    fn params_take_the_integrality_of_their_call_sites() {
        let src = "fn g(n) {\n return n % 2\n}\nfn f() {\n let i = 3\n return g(i)\n}";
        let (i, _) = analyze(src);
        assert_eq!(i.facts("g").unwrap().params, vec![true]);

        let src2 = "fn g(n) {\n return n % 2\n}\nfn f() {\n let i = 1.5\n return g(i)\n}";
        let (j, _) = analyze(src2);
        assert_eq!(j.facts("g").unwrap().params, vec![false]);
    }

    #[test]
    fn recursion_reaches_a_fixpoint() {
        let src = "fn f(n) {\n if (n < 2) { return n }\n return f(n - 1) + f(n - 2)\n}";
        let (i, _) = analyze(src);
        assert_eq!(i.facts("f").unwrap().params, vec![true]);
        assert!(i.facts("f").unwrap().returns);
    }

    #[test]
    fn a_fractional_call_site_poisons_the_param_everywhere() {
        let src = "fn g(n) {\n return n + 1\n}\nfn a() {\n return g(2)\n}\nfn b() {\n return g(0.5)\n}";
        let (i, _) = analyze(src);
        assert_eq!(i.facts("g").unwrap().params, vec![false]);
        assert!(!i.facts("g").unwrap().returns);
    }

    fn whole(src: &str) -> Vec<String> {
        let (i, _) = analyze(src);
        let mut locals: Vec<String> = i.facts("f").expect("the source defines f").locals.iter().cloned().collect();
        locals.sort();
        locals
    }

    #[test]
    fn a_remainder_by_a_whole_divisor_is_whole_and_by_a_fraction_or_a_literal_zero_is_not() {
        assert_eq!(whole("fn f(n) {\n let r = n % 3\n return r\n}"), vec!["r"]);
        assert_eq!(whole("fn f(n) {\n let d = 3\n let r = n % d\n return r\n}"), vec!["d", "r"]);
        assert_eq!(whole("fn f(n) {\n let d = 1.5\n let r = n % d\n return r\n}"), Vec::<String>::new());
        assert_eq!(whole("fn f(n) {\n let r = n % 0\n return r\n}"), Vec::<String>::new());
    }

    #[test]
    fn a_power_to_a_whole_exponent_is_whole_and_to_a_negative_literal_or_a_fraction_is_not() {
        assert_eq!(whole("fn f(n) {\n let e = n * 2\n let p = 3 ^ e\n return p\n}"), vec!["e", "p"]);
        assert_eq!(whole("fn f(n) {\n let p = 3 ^ -2\n return p\n}"), Vec::<String>::new());
        assert_eq!(whole("fn f(n) {\n let e = n / 2\n let p = 3 ^ e\n return p\n}"), Vec::<String>::new());
    }

    #[test]
    fn a_division_under_its_own_remainder_test_is_whole() {
        let guarded = "fn f(n) {\n let x = n\n if (x % 2 == 0) { x = x / 2 }\n return x\n}";
        assert_eq!(whole(guarded), vec!["x"]);
        let outside = "fn f(n) {\n let x = n\n if (x % 2 == 0) { let y = 1 }\n x = x / 2\n return x\n}";
        assert_eq!(whole(outside), vec!["y"]);
    }

    #[test]
    fn a_division_after_its_numerator_changes_is_not_whole() {
        let first = "fn f(n) {\n let x = n\n if (x % 2 == 0) { x = x / 2\n x = x + 1 }\n return x\n}";
        assert_eq!(whole(first), vec!["x"]);
        let after = "fn f(n) {\n let x = n\n if (x % 2 == 0) { x = x + 1\n x = x / 2 }\n return x\n}";
        assert_eq!(whole(after), Vec::<String>::new());
    }

    #[test]
    fn a_while_remainder_test_guards_its_body() {
        let whole_divisor = "fn f(n) {\n let x = n\n let k = 3\n while (x % k == 0) { x = x / k }\n return x\n}";
        assert_eq!(whole(whole_divisor), vec!["k", "x"]);
        let fractional = "fn f(n) {\n let x = n\n let k = 1.5\n while (x % k == 0) { x = x / k }\n return x\n}";
        assert_eq!(whole(fractional), Vec::<String>::new());
    }

    #[test]
    fn negation_of_a_whole_value_is_whole() {
        assert_eq!(whole("fn f(n) {\n let y = -n\n return y\n}"), vec!["y"]);
        assert_eq!(whole("fn f(n) {\n let y = -(n / 2)\n return y\n}"), Vec::<String>::new());
    }

    #[test]
    fn floor_of_a_whole_quotient_is_whole_and_floor_of_a_root_is_not() {
        assert_eq!(whole("fn f(n) {\n let q = floor(n / 10)\n return q\n}"), vec!["q"]);
        assert_eq!(whole("fn f(n) {\n let q = floor(sqrt(n))\n return q\n}"), Vec::<String>::new());
    }

    #[test]
    fn a_literal_is_whole_only_below_two_to_the_sixty_third() {
        assert_eq!(whole("fn f(n) {\n let big = 1e18\n return big\n}"), vec!["big"]);
        assert_eq!(whole("fn f(n) {\n let big = 1e19\n return big\n}"), Vec::<String>::new());
    }

    #[test]
    fn a_parameter_given_a_fraction_is_not_whole() {
        let (halved, _) = analyze("fn f(n) {\n n = n / 2\n return n\n}");
        assert_eq!(halved.facts("f").expect("f is analysed").params, vec![false]);
        let (doubled, _) = analyze("fn f(n) {\n n = n * 2\n return n\n}");
        assert_eq!(doubled.facts("f").expect("f is analysed").params, vec![true]);
    }

    #[test]
    fn only_a_guarded_modulo_binds_the_seam() {
        let (plain, _) = analyze("fn f(n) {\n return n + 1\n}");
        assert!(plain.integral_params("f").is_empty());

        let (pow2, _) = analyze("fn f(n) {\n return n % 2\n}");
        assert!(pow2.integral_params("f").is_empty());

        let (guarded, _) = analyze("fn f(n) {\n let d = 3\n return n % d\n}");
        assert_eq!(guarded.integral_params("f"), &[true]);
    }
}
