use std::collections::{BTreeSet, HashMap};

use acord_core::interp::{is_pure_numeric_body, Expr, Op, Stmt};

use super::dynlower::{local_names, mentioned_names};

#[derive(Clone, Debug)]
pub struct Region {
    pub name: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub returns: bool,
    pub body: Vec<Stmt>,
}

const RETURNED: &str = "region$returned";
const VALUE: &str = "region$value";

pub fn loop_key(s: &Stmt) -> String {
    format!("{s:?}")
}

pub fn regions_of(owner: &str, params: &[String], stated_params: &[String], body: &[Stmt], is_user_fn: &dyn Fn(&str) -> bool) -> HashMap<String, Region> {
    let locals = local_names(params, body);
    let plain = plain_bindings(params, body);
    let mut stated = stated_params.to_vec();
    stated_lets(body, &mut stated);
    let mut found = HashMap::new();
    let mut loops = Vec::new();
    collect_loops(body, &mut loops);
    for s in loops {
        let key = loop_key(s);
        if found.contains_key(&key) {
            continue;
        }
        let name = format!("{owner}$loop{}", found.len());
        if let Some(region) = region_for(name, s, body, &locals, &plain, owner, is_user_fn).filter(|r| !r.outputs.iter().any(|o| stated.contains(o))) {
            found.insert(key, region);
        }
    }
    found
}

fn collect_loops<'s>(body: &'s [Stmt], out: &mut Vec<&'s Stmt>) {
    for s in body {
        match s {
            Stmt::While(_, inner) | Stmt::ForLoop(_, _, inner) => {
                out.push(s);
                collect_loops(inner, out);
            }
            Stmt::IfElse(_, then, els) => {
                collect_loops(then, out);
                if let Some(els) = els {
                    collect_loops(els, out);
                }
            }
            _ => {}
        }
    }
}

fn region_for(
    name: String,
    s: &Stmt,
    owner_body: &[Stmt],
    locals: &[String],
    plain: &[String],
    owner: &str,
    is_user_fn: &dyn Fn(&str) -> bool,
) -> Option<Region> {
    let looped = std::slice::from_ref(s);
    if !is_pure_numeric_body(looped, owner, is_user_fn) {
        return None;
    }
    let scoped = loop_variables(looped);
    if scoped.iter().any(|v| plain.contains(v)) {
        return None;
    }
    let mentioned = mentioned_names(looped);
    let fresh = fresh_each_pass(s);
    if fresh.iter().any(|n| read_outside(owner_body, s, n)) {
        return None;
    }
    let kept = |n: &String| locals.contains(n) && !fresh.contains(n) && !scoped.contains(n);
    let inputs: BTreeSet<String> = mentioned.into_iter().filter(kept).collect();
    let outputs: Vec<String> = local_names(&[], looped).into_iter().filter(kept).collect();
    let returns = returns(looped);
    if outputs.is_empty() && !returns {
        return None;
    }
    let written = outputs.iter().map(|n| Expr::Ident(n.clone()));
    let body = match returns {
        false => vec![s.clone(), Stmt::Return(Expr::Array(written.collect()))],
        true => {
            let flagged = [Expr::Ident(RETURNED.to_string()), Expr::Ident(VALUE.to_string())].into_iter().chain(written);
            vec![
                Stmt::Let(RETURNED.to_string(), None, Expr::Num(0.0)),
                Stmt::Let(VALUE.to_string(), None, Expr::Num(0.0)),
                guarded_loop(s),
                Stmt::Return(Expr::Array(flagged.collect())),
            ]
        }
    };
    Some(Region { name, inputs: inputs.into_iter().collect(), outputs, returns, body })
}

fn not_returned() -> Expr {
    Expr::BinOp(Op::Eq, Box::new(Expr::Ident(RETURNED.to_string())), Box::new(Expr::Num(0.0)))
}

fn guarded_loop(s: &Stmt) -> Stmt {
    match s {
        Stmt::While(c, body) => Stmt::While(Expr::BinOp(Op::And, Box::new(not_returned()), Box::new(c.clone())), guarded(body)),
        Stmt::ForLoop(var, iter, body) => Stmt::ForLoop(var.clone(), iter.clone(), vec![Stmt::IfElse(not_returned(), guarded(body), None)]),
        other => other.clone(),
    }
}

fn guarded(body: &[Stmt]) -> Vec<Stmt> {
    let mut out = Vec::new();
    for (at, s) in body.iter().enumerate() {
        match s {
            Stmt::Return(e) => {
                out.push(Stmt::Assign(VALUE.to_string(), e.clone()));
                out.push(Stmt::Assign(RETURNED.to_string(), Expr::Num(1.0)));
                return out;
            }
            Stmt::IfElse(c, t, e) => out.push(Stmt::IfElse(c.clone(), guarded(t), e.as_deref().map(guarded))),
            Stmt::While(..) | Stmt::ForLoop(..) => out.push(guarded_loop(s)),
            other => out.push(other.clone()),
        }
        let rest = &body[at + 1..];
        if returns(std::slice::from_ref(s)) && !rest.is_empty() {
            out.push(Stmt::IfElse(not_returned(), guarded(rest), None));
            return out;
        }
    }
    out
}

fn stated_lets(body: &[Stmt], out: &mut Vec<String>) {
    for s in body {
        match s {
            Stmt::Let(n, Some(_), _) | Stmt::Const(n, Some(_), _) => out.push(n.clone()),
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => stated_lets(b, out),
            Stmt::IfElse(_, t, e) => {
                stated_lets(t, out);
                if let Some(e) = e {
                    stated_lets(e, out);
                }
            }
            _ => {}
        }
    }
}

fn loop_variables(body: &[Stmt]) -> Vec<String> {
    let mut out = Vec::new();
    for s in body {
        match s {
            Stmt::ForLoop(var, _, inner) => {
                out.push(var.clone());
                out.extend(loop_variables(inner));
            }
            Stmt::While(_, inner) => out.extend(loop_variables(inner)),
            Stmt::IfElse(_, t, e) => {
                out.extend(loop_variables(t));
                out.extend(e.as_deref().map(loop_variables).unwrap_or_default());
            }
            _ => {}
        }
    }
    out
}

fn plain_bindings(params: &[String], body: &[Stmt]) -> Vec<String> {
    let scoped = loop_variables(body);
    let mut out: Vec<String> = params.to_vec();
    for name in local_names(&[], body) {
        if !scoped.contains(&name) || bound_plainly(body, &name) {
            out.push(name);
        }
    }
    out
}

fn bound_plainly(body: &[Stmt], name: &str) -> bool {
    body.iter().any(|s| match s {
        Stmt::Let(n, _, _) | Stmt::Const(n, _, _) | Stmt::Assign(n, _) => n == name,
        Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => bound_plainly(b, name),
        Stmt::IfElse(_, t, e) => bound_plainly(t, name) || e.as_deref().is_some_and(|e| bound_plainly(e, name)),
        _ => false,
    })
}

fn returns(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::Return(_) => true,
        Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => returns(b),
        Stmt::IfElse(_, t, e) => returns(t) || e.as_deref().is_some_and(returns),
        _ => false,
    })
}

fn fresh_each_pass(s: &Stmt) -> Vec<String> {
    let (Stmt::While(_, body) | Stmt::ForLoop(_, _, body)) = s else { return Vec::new() };
    let header = match s {
        Stmt::While(c, _) => mentioned_names(&[Stmt::ExprStmt(c.clone())]),
        Stmt::ForLoop(var, iter, _) => {
            let mut names = mentioned_names(&[Stmt::ExprStmt(iter.clone())]);
            names.insert(var.clone());
            names
        }
        _ => unreachable!("only loops reach here"),
    };
    let mut fresh = Vec::new();
    let mut seen: BTreeSet<String> = header.into_iter().collect();
    for stmt in body {
        if let Stmt::Let(n, _, e) = stmt
            && !seen.contains(n)
            && !mentioned_names(&[Stmt::ExprStmt(e.clone())]).contains(n)
        {
            fresh.push(n.clone());
        }
        seen.extend(mentioned_names(std::slice::from_ref(stmt)));
    }
    fresh
}

fn read_outside(body: &[Stmt], looped: &Stmt, name: &str) -> bool {
    body.iter().any(|s| {
        if std::ptr::eq(s, looped) {
            return false;
        }
        match s {
            Stmt::While(c, inner) => mentioned_names(&[Stmt::ExprStmt(c.clone())]).contains(name) || read_outside(inner, looped, name),
            Stmt::ForLoop(var, iter, inner) => {
                var == name || mentioned_names(&[Stmt::ExprStmt(iter.clone())]).contains(name) || read_outside(inner, looped, name)
            }
            Stmt::IfElse(c, t, e) => {
                mentioned_names(&[Stmt::ExprStmt(c.clone())]).contains(name)
                    || read_outside(t, looped, name)
                    || e.as_deref().is_some_and(|e| read_outside(e, looped, name))
            }
            other => mentioned_names(std::slice::from_ref(other)).contains(name),
        }
    })
}
