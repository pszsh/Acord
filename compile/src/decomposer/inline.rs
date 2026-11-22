use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use acord_core::interp::{assigned_root, Expr, Op, Stmt};

pub const INLINED_DEPTH: &str = "inlined$depth";
const RETURNED: &str = "returned$";
const LARGEST: usize = 64;

struct Leaf {
    params: Vec<String>,
    body: Vec<Stmt>,
    returns: Expr,
    locals: HashSet<String>,
    assigned: HashSet<String>,
    written: HashSet<String>,
}

pub struct Inlined {
    pub bodies: HashMap<String, Vec<Stmt>>,
    pub leaves: HashSet<String>,
}

pub fn marked_depth(args: &[Expr]) -> Result<i64, String> {
    match args {
        [Expr::Num(k)] if k.fract() == 0.0 && *k >= 1.0 => Ok(*k as i64),
        _ => Err(format!("{INLINED_DEPTH} takes how many calls deep it stands")),
    }
}

pub fn inline_leaves(fns: &[(&str, &[String], &[Stmt])], user: &HashSet<String>, stated: &HashSet<&str>, depth: bool) -> Inlined {
    let next = Cell::new(0);
    let mut leaves: HashMap<String, Leaf> = HashMap::new();
    let mut inlined: HashMap<String, Vec<Stmt>> = HashMap::new();
    loop {
        let found: Vec<(String, Leaf)> = fns
            .iter()
            .filter(|(name, ..)| !leaves.contains_key(*name) && !stated.contains(name))
            .filter_map(|&(name, params, body)| {
                let once = called_once_in_a_loop(fns, &inlined, name);
                Some((name.to_string(), leaf(params, current(&inlined, name, body), user, once)?))
            })
            .collect();
        if found.is_empty() {
            return Inlined { bodies: inlined, leaves: leaves.into_keys().collect() };
        }
        leaves.extend(found);
        for &(name, params, body) in fns {
            let body = current(&inlined, name, body);
            let inliner = Inliner { leaves: &leaves, depth, next: &next, sets: literal_sets(params, body) };
            if let Some(rewritten) = inliner.body(body) {
                inlined.insert(name.to_string(), rewritten);
            }
        }
    }
}

fn current<'a>(inlined: &'a HashMap<String, Vec<Stmt>>, name: &str, body: &'a [Stmt]) -> &'a [Stmt] {
    inlined.get(name).map_or(body, Vec::as_slice)
}

fn plain_expr(e: &Expr, user: &HashSet<String>) -> bool {
    let all = |items: &[Expr]| items.iter().all(|x| plain_expr(x, user));
    match e {
        Expr::Num(_) | Expr::Str(_) | Expr::Bool(_) | Expr::Ident(_) => true,
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => plain_expr(a, user) && plain_expr(b, user),
        Expr::UnaryOp(_, a) => plain_expr(a, user),
        Expr::Array(items) => all(items),
        Expr::Call(name, args) => !user.contains(name) && name != INLINED_DEPTH && all(args),
        _ => false,
    }
}

fn plain_stmt(s: &Stmt, user: &HashSet<String>) -> bool {
    let block = |b: &[Stmt]| b.iter().all(|s| plain_stmt(s, user));
    match s {
        Stmt::Let(_, None, e) | Stmt::Assign(_, e) => plain_expr(e, user),
        Stmt::PathAssign(target, e) => plain_expr(target, user) && plain_expr(e, user) && assigned_root(target).is_some(),
        Stmt::While(c, b) => plain_expr(c, user) && block(b),
        Stmt::IfElse(c, t, e) => plain_expr(c, user) && block(t) && e.as_deref().is_none_or(block),
        Stmt::ForLoop(_, iter, b) => plain_expr(iter, user) && block(b),
        Stmt::ExprStmt(Expr::Call(name, args)) => name == INLINED_DEPTH && marked_depth(args).is_ok(),
        _ => false,
    }
}

pub(super) fn size(stmts: &[Stmt]) -> usize {
    stmts
        .iter()
        .map(|s| match s {
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => 1 + size(b),
            Stmt::IfElse(_, t, e) => 1 + size(t) + e.as_deref().map_or(0, size),
            _ => 1,
        })
        .sum()
}

fn bindings(stmts: &[Stmt], whole: &mut HashSet<String>, written: &mut HashSet<String>) {
    for s in stmts {
        match s {
            Stmt::Let(name, _, _) | Stmt::Assign(name, _) => {
                whole.insert(name.clone());
            }
            Stmt::PathAssign(target, _) => {
                if let Some(name) = assigned_root(target) {
                    written.insert(name.to_string());
                }
            }
            Stmt::ForLoop(name, _, b) => {
                whole.insert(name.clone());
                bindings(b, whole, written);
            }
            Stmt::While(_, b) => bindings(b, whole, written),
            Stmt::IfElse(_, t, e) => {
                bindings(t, whole, written);
                if let Some(e) = e {
                    bindings(e, whole, written);
                }
            }
            _ => {}
        }
    }
}

fn reads_expr(e: &Expr, known: &HashSet<String>) -> bool {
    let all = |items: &[Expr]| items.iter().all(|x| reads_expr(x, known));
    match e {
        Expr::Ident(name) => known.contains(name),
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => reads_expr(a, known) && reads_expr(b, known),
        Expr::UnaryOp(_, a) => reads_expr(a, known),
        Expr::Array(items) | Expr::Call(_, items) => all(items),
        _ => true,
    }
}

fn reads_stmts(stmts: &[Stmt], known: &HashSet<String>) -> bool {
    stmts.iter().all(|s| match s {
        Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::ExprStmt(e) => reads_expr(e, known),
        Stmt::PathAssign(target, e) => reads_expr(target, known) && reads_expr(e, known),
        Stmt::While(c, b) | Stmt::ForLoop(_, c, b) => reads_expr(c, known) && reads_stmts(b, known),
        Stmt::IfElse(c, t, e) => reads_expr(c, known) && reads_stmts(t, known) && e.as_deref().is_none_or(|e| reads_stmts(e, known)),
        _ => false,
    })
}

fn calls_in_expr(e: &Expr, name: &str) -> usize {
    let mut found = 0;
    let mut names = HashSet::new();
    super::dynlower::names_in_expr(e, &mut names);
    if !names.contains(name) {
        return 0;
    }
    match e {
        Expr::Call(callee, args) => {
            found += usize::from(callee == name);
            found += args.iter().map(|a| calls_in_expr(a, name)).sum::<usize>();
        }
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => found += calls_in_expr(a, name) + calls_in_expr(b, name),
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => found += calls_in_expr(a, name),
        Expr::Array(items) => found += items.iter().map(|a| calls_in_expr(a, name)).sum::<usize>(),
        _ => found += 2,
    }
    found
}

fn calls_in(body: &[Stmt], name: &str, looped: bool) -> (usize, usize) {
    let (mut all, mut inside) = (0, 0);
    for s in body {
        let (here, below) = match s {
            Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) | Stmt::Const(_, _, e) => (calls_in_expr(e, name), (0, 0)),
            Stmt::PathAssign(at, e) => (calls_in_expr(at, name) + calls_in_expr(e, name), (0, 0)),
            Stmt::While(c, inner) | Stmt::ForLoop(_, c, inner) => {
                let (n, m) = calls_in(inner, name, true);
                let found = calls_in_expr(c, name);
                (0, (n + found, m + found))
            }
            Stmt::IfElse(c, then, otherwise) => {
                let (n, m) = calls_in(then, name, looped);
                let (p, q) = otherwise.as_deref().map_or((0, 0), |o| calls_in(o, name, looped));
                (calls_in_expr(c, name), (n + p, m + q))
            }
            _ => (0, (0, 0)),
        };
        all += here + below.0;
        inside += below.1 + if looped { here } else { 0 };
    }
    (all, inside)
}

fn loop_depth(body: &[Stmt]) -> usize {
    body.iter()
        .map(|s| match s {
            Stmt::While(_, inner) | Stmt::ForLoop(_, _, inner) => 1 + loop_depth(inner),
            Stmt::IfElse(_, then, otherwise) => loop_depth(then).max(otherwise.as_deref().map_or(0, loop_depth)),
            _ => 0,
        })
        .max()
        .unwrap_or(0)
}

fn called_once_in_a_loop(fns: &[(&str, &[String], &[Stmt])], inlined: &HashMap<String, Vec<Stmt>>, name: &str) -> bool {
    let (all, inside) = fns.iter().map(|&(caller, _, body)| calls_in(current(inlined, caller, body), name, false)).fold((0, 0), |(a, b), (c, d)| (a + c, b + d));
    all == 1 && inside == 1
}

fn leaf(params: &[String], body: &[Stmt], user: &HashSet<String>, once: bool) -> Option<Leaf> {
    let (rest, returns) = match body.split_last()? {
        (Stmt::Return(e) | Stmt::ExprStmt(e), rest) if !returns_in(rest) => (rest.to_vec(), e.clone()),
        _ => (single_exit(body)?, Expr::Ident(RETURNED.to_string())),
    };
    let once = once && loop_depth(&rest) <= 1;
    if (size(&rest) >= LARGEST && !once) || !plain_expr(&returns, user) || !rest.iter().all(|s| plain_stmt(s, user)) {
        return None;
    }
    let (mut assigned, mut written) = (HashSet::new(), HashSet::new());
    bindings(&rest, &mut assigned, &mut written);
    let mut known: HashSet<String> = params.iter().cloned().collect();
    known.extend(assigned.iter().cloned());
    if !reads_stmts(&rest, &known) || !reads_expr(&returns, &known) || written.iter().any(|w| !known.contains(w)) {
        return None;
    }
    let locals = assigned.iter().filter(|name| !params.contains(name)).cloned().collect();
    Some(Leaf { params: params.to_vec(), body: rest, returns, locals, assigned, written })
}

fn returns_in(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Return(_) => true,
        Stmt::IfElse(_, then, other) => returns_in(then) || other.as_deref().is_some_and(returns_in),
        Stmt::While(_, body) | Stmt::ForLoop(_, _, body) => returns_in(body),
        _ => false,
    })
}

fn single_exit(body: &[Stmt]) -> Option<Vec<Stmt>> {
    let mut out = Vec::new();
    for (at, s) in body.iter().enumerate() {
        let rest = &body[at + 1..];
        match s {
            Stmt::Return(e) => {
                out.push(Stmt::Let(RETURNED.to_string(), None, e.clone()));
                return Some(out);
            }
            Stmt::ExprStmt(e) if rest.is_empty() => {
                out.push(Stmt::Let(RETURNED.to_string(), None, e.clone()));
                return Some(out);
            }
            Stmt::IfElse(c, then, other) if rest.is_empty() || returns_in(std::slice::from_ref(s)) => {
                let then = single_exit(&[then.as_slice(), rest].concat())?;
                let other = single_exit(&[other.as_deref().unwrap_or_default(), rest].concat())?;
                out.push(Stmt::IfElse(c.clone(), then, Some(other)));
                return Some(out);
            }
            Stmt::While(_, inner) | Stmt::ForLoop(_, _, inner) if returns_in(inner) => return None,
            other => out.push(other.clone()),
        }
    }
    None
}

#[derive(Clone, Copy)]
enum Target<'s> {
    Let(&'s str),
    Assign(&'s str),
    Path(&'s Expr),
    Return,
    Discard,
}

struct Renaming {
    names: HashMap<String, String>,
    exprs: HashMap<String, Expr>,
}

impl Renaming {
    fn name(&self, name: &str) -> String {
        self.names.get(name).cloned().unwrap_or_else(|| name.to_string())
    }

    fn expr(&self, e: &Expr) -> Expr {
        let all = |items: &[Expr]| items.iter().map(|x| self.expr(x)).collect();
        match e {
            Expr::Ident(name) => match self.exprs.get(name) {
                Some(by) => by.clone(),
                None => Expr::Ident(self.name(name)),
            },
            Expr::BinOp(op, a, b) => Expr::BinOp(*op, Box::new(self.expr(a)), Box::new(self.expr(b))),
            Expr::Index(a, b) => Expr::Index(Box::new(self.expr(a)), Box::new(self.expr(b))),
            Expr::Range(a, b) => Expr::Range(Box::new(self.expr(a)), Box::new(self.expr(b))),
            Expr::UnaryOp(op, a) => Expr::UnaryOp(*op, Box::new(self.expr(a))),
            Expr::Array(items) => Expr::Array(all(items)),
            Expr::Call(name, args) if name == INLINED_DEPTH && let [Expr::Num(k)] = args.as_slice() => {
                Expr::Call(name.clone(), vec![Expr::Num(k + 1.0)])
            }
            Expr::Call(name, args) => Expr::Call(name.clone(), all(args)),
            other => other.clone(),
        }
    }

    fn stmts(&self, stmts: &[Stmt]) -> Vec<Stmt> {
        stmts
            .iter()
            .map(|s| match s {
                Stmt::Let(name, ann, e) => Stmt::Let(self.name(name), ann.clone(), self.expr(e)),
                Stmt::Assign(name, e) => Stmt::Assign(self.name(name), self.expr(e)),
                Stmt::PathAssign(target, e) => Stmt::PathAssign(self.expr(target), self.expr(e)),
                Stmt::ExprStmt(e) => Stmt::ExprStmt(self.expr(e)),
                Stmt::While(c, b) => Stmt::While(self.expr(c), self.stmts(b)),
                Stmt::IfElse(c, t, e) => Stmt::IfElse(self.expr(c), self.stmts(t), e.as_deref().map(|e| self.stmts(e))),
                Stmt::ForLoop(name, iter, b) => Stmt::ForLoop(self.name(name), self.expr(iter), self.stmts(b)),
                other => other.clone(),
            })
            .collect()
    }
}

struct Inliner<'l> {
    leaves: &'l HashMap<String, Leaf>,
    depth: bool,
    next: &'l Cell<usize>,
    sets: HashMap<String, Vec<i64>>,
}

const SET_SIZE: usize = 4;

fn literal_of(e: &Expr) -> Option<i64> {
    match e {
        Expr::Num(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Some(*n as i64),
        _ => None,
    }
}

fn assignments<'a>(stmts: &'a [Stmt], out: &mut HashMap<&'a str, Vec<Option<i64>>>) {
    for s in stmts {
        match s {
            Stmt::Let(name, _, e) | Stmt::Assign(name, e) => out.entry(name.as_str()).or_default().push(literal_of(e)),
            Stmt::ForLoop(name, _, body) => {
                out.entry(name.as_str()).or_default().push(None);
                assignments(body, out);
            }
            Stmt::While(_, body) => assignments(body, out),
            Stmt::IfElse(_, then, els) => {
                assignments(then, out);
                if let Some(els) = els {
                    assignments(els, out);
                }
            }
            _ => {}
        }
    }
}

fn literal_sets(params: &[String], body: &[Stmt]) -> HashMap<String, Vec<i64>> {
    let mut found = HashMap::new();
    assignments(body, &mut found);
    found
        .into_iter()
        .filter(|(name, _)| !params.iter().any(|p| p == name))
        .filter_map(|(name, values)| {
            let mut values: Vec<i64> = values.into_iter().collect::<Option<Vec<i64>>>()?;
            values.sort_unstable();
            values.dedup();
            (2..=SET_SIZE).contains(&values.len()).then(|| (name.to_string(), values))
        })
        .collect()
}

fn evaluated(e: &Expr, name: &str, value: i64) -> Option<i64> {
    match e {
        Expr::Ident(n) if n == name => Some(value),
        Expr::Num(_) => literal_of(e),
        Expr::BinOp(op, a, b) => {
            let (a, b) = (evaluated(a, name, value)?, evaluated(b, name, value)?);
            match op {
                Op::Add => a.checked_add(b),
                Op::Sub => a.checked_sub(b),
                Op::Mul => a.checked_mul(b),
                Op::Pow => a.checked_pow(u32::try_from(b).ok()?),
                _ => None,
            }
        }
        Expr::UnaryOp(Op::Neg, a) => evaluated(a, name, value)?.checked_neg(),
        _ => None,
    }
}

fn compared_in_expr(e: &Expr, param: &str) -> bool {
    match e {
        Expr::BinOp(Op::Lt | Op::Gt | Op::Lte | Op::Gte | Op::Eq | Op::Neq, a, b)
            if matches!((&**a, &**b), (Expr::Ident(n), other) | (other, Expr::Ident(n)) if n == param && literal_of(other).is_some()) =>
        {
            true
        }
        Expr::BinOp(_, a, b) => compared_in_expr(a, param) || compared_in_expr(b, param),
        Expr::UnaryOp(_, a) => compared_in_expr(a, param),
        _ => false,
    }
}

fn compared(body: &[Stmt], param: &str) -> bool {
    body.iter().any(|s| match s {
        Stmt::IfElse(c, then, els) => compared_in_expr(c, param) || compared(then, param) || els.as_deref().is_some_and(|e| compared(e, param)),
        Stmt::While(c, inner) => compared_in_expr(c, param) || compared(inner, param),
        Stmt::ForLoop(_, _, inner) => compared(inner, param),
        _ => false,
    })
}

impl Inliner<'_> {
    fn body(&self, stmts: &[Stmt]) -> Option<Vec<Stmt>> {
        let mut changed = false;
        let mut out = Vec::with_capacity(stmts.len());
        for s in stmts {
            let site = match s {
                Stmt::Let(name, None, Expr::Call(f, args)) => Some((f, args, Target::Let(name))),
                Stmt::Assign(name, Expr::Call(f, args)) => Some((f, args, Target::Assign(name))),
                Stmt::PathAssign(target, Expr::Call(f, args)) => Some((f, args, Target::Path(target))),
                Stmt::Return(Expr::Call(f, args)) => Some((f, args, Target::Return)),
                Stmt::ExprStmt(Expr::Call(f, args)) => Some((f, args, Target::Discard)),
                _ => None,
            };
            if let Some((f, args, target)) = site
                && let Some(leaf) = self.leaves.get(f.as_str())
                && leaf.params.len() == args.len()
                && args.iter().all(|a| !matches!(a, Expr::Lambda(_)))
            {
                let mut quiet = true;
                let args: Vec<Expr> = args.iter().map(|a| self.lift(a, &mut quiet, &mut out)).collect();
                match self.dispatch(leaf, &args, target) {
                    Some(chain) => out.push(chain),
                    None => out.extend(self.expand(leaf, &args, target)),
                }
                changed = true;
                continue;
            }
            if let Some((lifted, rewritten)) = self.lifted(s) {
                out.extend(lifted);
                out.push(rewritten);
                changed = true;
                continue;
            }
            let rewritten = match s {
                Stmt::While(c, b) => self.body(b).map(|b| Stmt::While(c.clone(), b)),
                Stmt::ForLoop(v, iter, b) => self.body(b).map(|b| Stmt::ForLoop(v.clone(), iter.clone(), b)),
                Stmt::IfElse(c, t, e) => {
                    let then = self.body(t);
                    let els = e.as_deref().map(|e| self.body(e));
                    match (then, els) {
                        (None, None | Some(None)) => None,
                        (then, els) => Some(Stmt::IfElse(
                            c.clone(),
                            then.unwrap_or_else(|| t.clone()),
                            match els {
                                Some(Some(b)) => Some(b),
                                _ => e.clone(),
                            },
                        )),
                    }
                }
                _ => None,
            };
            match rewritten {
                Some(r) => {
                    changed = true;
                    out.push(r);
                }
                None => out.push(s.clone()),
            }
        }
        changed.then_some(out)
    }

    fn lifted(&self, s: &Stmt) -> Option<(Vec<Stmt>, Stmt)> {
        let mut out = Vec::new();
        let mut quiet = true;
        let rewritten = match s {
            Stmt::Let(name, None, e) => Stmt::Let(name.clone(), None, self.lift(e, &mut quiet, &mut out)),
            Stmt::Assign(name, e) => Stmt::Assign(name.clone(), self.lift(e, &mut quiet, &mut out)),
            Stmt::PathAssign(target, e) => Stmt::PathAssign(target.clone(), self.lift(e, &mut quiet, &mut out)),
            Stmt::Return(e) => Stmt::Return(self.lift(e, &mut quiet, &mut out)),
            Stmt::ExprStmt(e) => Stmt::ExprStmt(self.lift(e, &mut quiet, &mut out)),
            Stmt::IfElse(c, t, e) => {
                let c = self.lift(c, &mut quiet, &mut out);
                let then = self.body(t).unwrap_or_else(|| t.clone());
                let els = e.as_deref().map(|e| self.body(e).unwrap_or_else(|| e.to_vec()));
                Stmt::IfElse(c, then, els)
            }
            Stmt::While(c, b) => {
                let c = self.lift(c, &mut quiet, &mut out);
                let mut body = self.body(b).unwrap_or_else(|| b.clone());
                body.extend(out.iter().cloned());
                Stmt::While(c, body)
            }
            Stmt::ForLoop(v, iter, b) => {
                let iter = self.lift(iter, &mut quiet, &mut out);
                Stmt::ForLoop(v.clone(), iter, self.body(b).unwrap_or_else(|| b.clone()))
            }
            _ => return None,
        };
        (!out.is_empty()).then_some((out, rewritten))
    }

    fn lift(&self, e: &Expr, quiet: &mut bool, out: &mut Vec<Stmt>) -> Expr {
        match e {
            Expr::Call(f, args) if let Some(leaf) = self.leaves.get(f.as_str()) && leaf.params.len() == args.len() => {
                let before = *quiet;
                let args: Vec<Expr> = args.iter().map(|a| self.lift(a, quiet, out)).collect();
                match before && args.iter().all(|a| !matches!(a, Expr::Lambda(_))) {
                    true => {
                        let held = format!("#{}", self.next.get());
                        out.extend(self.expand(leaf, &args, Target::Let(&held)));
                        *quiet = before;
                        Expr::Ident(held)
                    }
                    false => {
                        *quiet = false;
                        Expr::Call(f.clone(), args)
                    }
                }
            }
            Expr::Call(name, args) => {
                let args = args.iter().map(|a| self.lift(a, quiet, out)).collect();
                *quiet = false;
                Expr::Call(name.clone(), args)
            }
            Expr::BinOp(op @ (Op::And | Op::Or), a, b) => {
                let a = self.lift(a, quiet, out);
                *quiet = false;
                Expr::BinOp(*op, Box::new(a), b.clone())
            }
            Expr::BinOp(op @ (Op::Add | Op::Sub | Op::Mul | Op::Eq | Op::Neq | Op::Lt | Op::Gt | Op::Lte | Op::Gte), a, b) => {
                let a = self.lift(a, quiet, out);
                let b = self.lift(b, quiet, out);
                Expr::BinOp(*op, Box::new(a), Box::new(b))
            }
            Expr::BinOp(op, a, b) => {
                let a = self.lift(a, quiet, out);
                let b = self.lift(b, quiet, out);
                *quiet = false;
                Expr::BinOp(*op, Box::new(a), Box::new(b))
            }
            Expr::Index(a, b) => {
                let a = self.lift(a, quiet, out);
                let b = self.lift(b, quiet, out);
                *quiet = false;
                Expr::Index(Box::new(a), Box::new(b))
            }
            Expr::UnaryOp(op @ (Op::Neg | Op::Not), a) => Expr::UnaryOp(*op, Box::new(self.lift(a, quiet, out))),
            Expr::UnaryOp(op, a) => {
                let a = self.lift(a, quiet, out);
                *quiet = false;
                Expr::UnaryOp(*op, Box::new(a))
            }
            Expr::Array(items) => Expr::Array(items.iter().map(|x| self.lift(x, quiet, out)).collect()),
            Expr::Num(_) | Expr::Str(_) | Expr::Bool(_) | Expr::Ident(_) => e.clone(),
            other => {
                *quiet = false;
                other.clone()
            }
        }
    }

    fn dispatch(&self, leaf: &Leaf, args: &[Expr], target: Target) -> Option<Stmt> {
        if matches!(target, Target::Let(_)) {
            return None;
        }
        let (at, name, values) = args.iter().enumerate().find_map(|(at, a)| {
            let (name, values) = self.sets.iter().find(|(name, values)| values.iter().all(|&v| evaluated(a, name, v).is_some()) && evaluated(a, name, values[0]) != literal_of(a))?;
            compared(&leaf.body, &leaf.params[at]).then(|| (at, name.clone(), values.clone()))
        })?;
        let pass = |value: i64| {
            let mut given = args.to_vec();
            given[at] = Expr::Num(evaluated(&args[at], &name, value).expect("every value of the set evaluates") as f64);
            self.expand(leaf, &given, target)
        };
        let (last, rest) = values.split_last()?;
        let mut chain = pass(*last);
        for &value in rest.iter().rev() {
            let test = Expr::BinOp(Op::Eq, Box::new(Expr::Ident(name.clone())), Box::new(Expr::Num(value as f64)));
            chain = vec![Stmt::IfElse(test, pass(value), Some(chain))];
        }
        chain.pop()
    }

    fn expand(&self, leaf: &Leaf, args: &[Expr], target: Target) -> Vec<Stmt> {
        let k = self.next.get();
        self.next.set(k + 1);
        let fresh = |name: &str| format!("{name}#{k}");
        let mut renaming = Renaming { names: HashMap::new(), exprs: HashMap::new() };
        for local in &leaf.locals {
            renaming.names.insert(local.clone(), fresh(local));
        }
        let mut lets = Vec::new();
        let mut in_place = false;
        for (p, a) in leaf.params.iter().zip(args) {
            let assigned = leaf.assigned.contains(p);
            let written = leaf.written.contains(p);
            let once = |v: &str| args.iter().filter(|x| matches!(x, Expr::Ident(n) if n == v)).count() == 1;
            match a {
                Expr::Num(_) | Expr::Bool(_) if !assigned && !written => {
                    renaming.exprs.insert(p.clone(), a.clone());
                }
                Expr::Ident(_) if !assigned && !written => {
                    renaming.exprs.insert(p.clone(), a.clone());
                }
                Expr::Ident(v) if !assigned && matches!(target, Target::Return) && once(v) => {
                    renaming.exprs.insert(p.clone(), a.clone());
                }
                Expr::Ident(v)
                    if !assigned
                        && matches!(target, Target::Assign(to) if to == v)
                        && matches!(&leaf.returns, Expr::Ident(r) if r == p)
                        && once(v) =>
                {
                    renaming.exprs.insert(p.clone(), a.clone());
                    in_place = true;
                }
                _ => {
                    renaming.names.insert(p.clone(), fresh(p));
                    lets.push(Stmt::Let(fresh(p), None, a.clone()));
                }
            }
        }
        let mut out = lets;
        if self.depth {
            out.push(Stmt::ExprStmt(Expr::Call(INLINED_DEPTH.to_string(), vec![Expr::Num(1.0)])));
        }
        out.extend(renaming.stmts(&leaf.body));
        let value = renaming.expr(&leaf.returns);
        match target {
            Target::Let(name) => out.push(Stmt::Let(name.to_string(), None, value)),
            Target::Assign(name) if in_place && matches!(&value, Expr::Ident(v) if v == name) => {}
            Target::Assign(name) => out.push(Stmt::Assign(name.to_string(), value)),
            Target::Path(place) => out.push(Stmt::PathAssign(place.clone(), value)),
            Target::Return => out.push(Stmt::Return(value)),
            Target::Discard => out.push(Stmt::ExprStmt(value)),
        }
        out
    }
}

pub fn is_inlined_local(name: &str) -> bool {
    name.contains('#')
}

fn decoder_called(from_driver: &str) -> Result<bool, String> {
    let source = format!(
        "fn decode(xs, at) {{\n    let i = 0\n    while (i < 3) {{\n        xs[at + i] = xs[at + i] + 1\n        i = i + 1\n    }}\n    return xs\n}}\nfn drive(n) {{\n    let xs = map(range(0, 8), |k| 0)\n    let c = 0\n{from_driver}    return xs[0]\n}}\n"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let defined: Vec<(String, Vec<String>, Vec<Stmt>)> = program
        .iter()
        .filter_map(|s| match s {
            Stmt::FnDef { name, params, body, .. } => Some((name.clone(), params.iter().map(|(p, _)| p.clone()).collect(), body.clone())),
            _ => None,
        })
        .collect();
    let fns: Vec<(&str, &[String], &[Stmt])> = defined.iter().map(|(n, p, b)| (n.as_str(), p.as_slice(), b.as_slice())).collect();
    Ok(called_once_in_a_loop(&fns, &HashMap::new(), "decode"))
}

fn decoder_counts_as_once(from_driver: &str, what: &str) -> Result<(), String> {
    let got = decoder_called(from_driver);
    match got == Ok(true) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted Ok(true)")),
    }
}

#[sapling::seed(called_once_in_a_loop)]
fn a_function_called_from_one_place_inside_a_loop_is_inlined_whatever_its_size() -> Result<(), String> {
    decoder_counts_as_once("    while (c < n) {\n        xs = decode(xs, (c % 2) * 4)\n        c = c + 1\n    }\n", "decode called once, inside the driver's loop")
}

#[sapling::breaks(a_function_called_from_one_place_inside_a_loop_is_inlined_whatever_its_size)]
fn a_function_called_once_outside_any_loop_keeps_the_size_limit() -> Result<(), String> {
    decoder_counts_as_once("    xs = decode(xs, 4)\n", "decode called once, before any loop")
}

fn literal_tests_in(stmts: &[Stmt], against: f64) -> usize {
    fn in_expr(e: &Expr, against: f64) -> usize {
        match e {
            Expr::BinOp(Op::Gt, a, b) if matches!((&**a, &**b), (Expr::Num(_), Expr::Num(k)) if *k == against) => 1,
            Expr::BinOp(_, a, b) => in_expr(a, against) + in_expr(b, against),
            _ => 0,
        }
    }
    stmts
        .iter()
        .map(|s| match s {
            Stmt::IfElse(c, then, els) => in_expr(c, against) + literal_tests_in(then, against) + els.as_deref().map_or(0, |e| literal_tests_in(e, against)),
            Stmt::While(c, body) => in_expr(c, against) + literal_tests_in(body, against),
            Stmt::ForLoop(_, _, body) => literal_tests_in(body, against),
            _ => 0,
        })
        .sum()
}

fn widths_inlined(chosen: &str) -> Result<usize, String> {
    let source = format!(
        "fn filt(x, wd) {{\n    let r = x\n    if (wd > 4) {{ r = r + 1 }}\n    if (wd > 8) {{ r = r + 2 }}\n    return r\n}}\nfn drive(n) {{\n    let s = 0\n    let c = 0\n    while (c < n) {{\n{chosen}        s = filt(s, 4 * 2^idx)\n        c = c + 1\n    }}\n    return s\n}}\n"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let defined: Vec<(String, Vec<String>, Vec<Stmt>)> = program
        .iter()
        .filter_map(|s| match s {
            Stmt::FnDef { name, params, body, .. } => Some((name.clone(), params.iter().map(|(p, _)| p.clone()).collect(), body.clone())),
            _ => None,
        })
        .collect();
    let fns: Vec<(&str, &[String], &[Stmt])> = defined.iter().map(|(n, p, b)| (n.as_str(), p.as_slice(), b.as_slice())).collect();
    let user: HashSet<String> = defined.iter().map(|(n, ..)| n.clone()).collect();
    let inlined = inline_leaves(&fns, &user, &HashSet::new(), false);
    let drive = inlined.bodies.get("drive").ok_or("drive takes filt's body")?;
    Ok(literal_tests_in(drive, 4.0))
}

fn inlined_once_for_each_width(chosen: &str, what: &str) -> Result<(), String> {
    let got = widths_inlined(chosen);
    match got == Ok(3) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} copies testing a literal width against 4, wanted Ok(3)")),
    }
}

#[sapling::seed(inline_leaves)]
fn a_call_given_a_local_that_holds_a_few_literals_is_inlined_once_for_each_with_that_literal() -> Result<(), String> {
    inlined_once_for_each_width(
        "        let idx = 0\n        if (c % 3 == 1) { idx = 1 }\n        if (c % 3 == 2) { idx = 2 }\n",
        "filt(s, 4 * 2^idx) with idx only ever 0, 1 or 2",
    )
}

#[sapling::breaks(a_call_given_a_local_that_holds_a_few_literals_is_inlined_once_for_each_with_that_literal)]
fn a_call_given_a_local_that_holds_a_computed_value_is_inlined_once() -> Result<(), String> {
    inlined_once_for_each_width("        let idx = c % 3\n", "filt(s, 4 * 2^idx) with idx computed")
}
