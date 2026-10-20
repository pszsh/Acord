use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use acord_core::interp::{Expr, Op, Stmt};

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

pub fn inline_leaves(fns: &[(&str, &[String], &[Stmt])], user: &HashSet<String>, depth: bool) -> Inlined {
    let next = Cell::new(0);
    let mut leaves: HashMap<String, Leaf> = HashMap::new();
    let mut inlined: HashMap<String, Vec<Stmt>> = HashMap::new();
    loop {
        let found: Vec<(String, Leaf)> = fns
            .iter()
            .filter(|(name, ..)| !leaves.contains_key(*name))
            .filter_map(|&(name, params, body)| Some((name.to_string(), leaf(params, current(&inlined, name, body), user)?)))
            .collect();
        if found.is_empty() {
            return Inlined { bodies: inlined, leaves: leaves.into_keys().collect() };
        }
        leaves.extend(found);
        let inliner = Inliner { leaves: &leaves, depth, next: &next };
        for &(name, _, body) in fns {
            if let Some(rewritten) = inliner.body(current(&inlined, name, body)) {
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
        Stmt::PathAssign(target, e) => plain_expr(target, user) && plain_expr(e, user) && root(target).is_some(),
        Stmt::While(c, b) => plain_expr(c, user) && block(b),
        Stmt::IfElse(c, t, e) => plain_expr(c, user) && block(t) && e.as_deref().is_none_or(block),
        Stmt::ForLoop(_, iter, b) => plain_expr(iter, user) && block(b),
        Stmt::ExprStmt(Expr::Call(name, args)) => name == INLINED_DEPTH && marked_depth(args).is_ok(),
        _ => false,
    }
}

fn root(target: &Expr) -> Option<&str> {
    match target {
        Expr::Ident(name) => Some(name),
        Expr::Index(inner, _) => root(inner),
        _ => None,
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
                if let Some(name) = root(target) {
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

fn leaf(params: &[String], body: &[Stmt], user: &HashSet<String>) -> Option<Leaf> {
    let (rest, returns) = match body.split_last()? {
        (Stmt::Return(e) | Stmt::ExprStmt(e), rest) if !returns_in(rest) => (rest.to_vec(), e.clone()),
        _ => (single_exit(body)?, Expr::Ident(RETURNED.to_string())),
    };
    if size(&rest) >= LARGEST || !plain_expr(&returns, user) || !rest.iter().all(|s| plain_stmt(s, user)) {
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
                out.extend(self.expand(leaf, &args, target));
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
