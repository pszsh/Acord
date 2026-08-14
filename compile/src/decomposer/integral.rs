use std::collections::{HashMap, HashSet};

use acord_core::interp::{Expr, Op, Stmt};

pub const EXACT_INT_LIMIT: f64 = 9007199254740992.0;

#[derive(Debug, Default, Clone)]
pub struct FnFacts {
    pub params: Vec<bool>,
    pub locals: HashSet<String>,
    pub returns: bool,
    pub requires_int_args: bool,
    pub bounded: Vec<bool>,
    pub bounded_locals: HashSet<String>,
    pub param_deps: HashMap<String, HashSet<usize>>,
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
            let mut facts = FnFacts { params: vec![true; params.len()], returns: true, ..Default::default() };
            collect_locals(body, &mut facts.locals);
            out.fns.insert((*name).to_string(), facts);
        }

        let mut changed = true;
        while changed {
            changed = false;
            for (name, params, body) in fns {
                let ctx = Ctx { fns: &out, params, facts: &out.fns[*name] };
                let mut retract_locals: Vec<String> = Vec::new();
                let mut retract_params: Vec<(String, usize)> = Vec::new();
                let mut ret_integral = true;
                scan(body, &ctx, &mut retract_locals, &mut retract_params, &mut ret_integral);

                let facts = out.fns.get_mut(*name).expect("declared above");
                for v in retract_locals {
                    changed |= facts.locals.remove(&v);
                }
                if !ret_integral && facts.returns {
                    facts.returns = false;
                    changed = true;
                }
                for (callee, idx) in retract_params {
                    if let Some(c) = out.fns.get_mut(&callee) {
                        if c.params.get(idx).copied().unwrap_or(false) {
                            c.params[idx] = false;
                            changed = true;
                        }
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
                    let ctx = Ctx { fns: &out, params, facts: &out.fns[*name] };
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
                let ctx = Ctx { fns: &out, params, facts: &out.fns[*name] };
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

    pub fn expr_is_integral(&self, e: &Expr, name: &str, params: &[String]) -> bool {
        match self.fns.get(name) {
            Some(facts) => {
                let ctx = Ctx { fns: self, params, facts };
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
}

impl Ctx<'_> {
    fn ident(&self, n: &str) -> bool {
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
                if !matches!(iter, Expr::Range(a, z) if expr_integral(a, ctx) && expr_integral(z, ctx))
                {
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
            _ => {
                *ret_integral = false;
            }
        }
    }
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
        Expr::UnaryOp(Op::Sub, a) => expr_bounded(a, ctx),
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
                            if ctx.facts.bounded_locals.contains(v) {
                                if let Some(d) = ctx.facts.param_deps.get(v) {
                                    for &i in d {
                                        bounded[i] = true;
                                    }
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

fn expr_integral(e: &Expr, ctx: &Ctx) -> bool {
    match e {
        Expr::Num(n) => n.is_finite() && *n == n.trunc(),
        Expr::Bool(_) => true,
        Expr::Ident(n) => ctx.ident(n),
        Expr::UnaryOp(Op::Sub, a) => expr_integral(a, ctx),
        Expr::UnaryOp(Op::Not, _) => true,
        Expr::BinOp(op, a, b) => match op {
            Op::Add | Op::Sub | Op::Mul | Op::Mod => {
                expr_integral(a, ctx) && expr_integral(b, ctx)
            }
            Op::Lt | Op::Gt | Op::Lte | Op::Gte | Op::Eq | Op::Neq | Op::And | Op::Or => true,
            _ => false,
        },
        Expr::Call(name, args) => match name.as_str() {
            "floor" | "ceil" | "round" | "len" | "count" => args.len() == 1,
            "abs" | "min" | "max" | "sum" => args.iter().all(|a| expr_integral(a, ctx)),
            _ => ctx.fns.fns.get(name).map(|f| f.returns).unwrap_or(false),
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acord_core::interp::parse_program;

    fn analyze(src: &str) -> (Integrality, Vec<(String, Vec<String>, Vec<Stmt>)>) {
        let stmts = parse_program(src).unwrap();
        let defs: Vec<(String, Vec<String>, Vec<Stmt>)> = stmts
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
