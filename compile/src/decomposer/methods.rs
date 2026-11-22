use std::collections::HashSet;
use std::iter::once;

use acord_core::interp::{Expr, Stmt, DISPATCH_BUILTINS, VALUE_BUILTINS};

use super::cut::rebuild;

pub(super) fn as_calls(body: &[Stmt], defined: &HashSet<String>) -> Option<Vec<Stmt>> {
    let mut changed = false;
    let rewritten = block(body, defined, &mut changed);
    changed.then_some(rewritten)
}

fn block(body: &[Stmt], defined: &HashSet<String>, changed: &mut bool) -> Vec<Stmt> {
    body.iter().map(|s| stmt(s, defined, changed)).collect()
}

fn stmt(s: &Stmt, defined: &HashSet<String>, changed: &mut bool) -> Stmt {
    let mut e = |e: &Expr| expr(e, defined, changed);
    match s {
        Stmt::Let(name, ann, v) => Stmt::Let(name.clone(), ann.clone(), e(v)),
        Stmt::Const(name, ann, v) => Stmt::Const(name.clone(), ann.clone(), e(v)),
        Stmt::Assign(name, v) => Stmt::Assign(name.clone(), e(v)),
        Stmt::PathAssign(target, v) => {
            let target = e(target);
            Stmt::PathAssign(target, e(v))
        }
        Stmt::Return(v) => Stmt::Return(e(v)),
        Stmt::ExprStmt(v) => Stmt::ExprStmt(e(v)),
        Stmt::While(c, b) => {
            let c = e(c);
            Stmt::While(c, block(b, defined, changed))
        }
        Stmt::IfElse(c, t, f) => {
            let c = e(c);
            let t = block(t, defined, changed);
            Stmt::IfElse(c, t, f.as_ref().map(|f| block(f, defined, changed)))
        }
        Stmt::ForLoop(var, it, b) => {
            let it = e(it);
            Stmt::ForLoop(var.clone(), it, block(b, defined, changed))
        }
        other => other.clone(),
    }
}

fn expr(e: &Expr, defined: &HashSet<String>, changed: &mut bool) -> Expr {
    match e {
        Expr::MethodCall(recv, name, args) if is_free_builtin(name) && !defined.contains(name) => {
            *changed = true;
            Expr::Call(name.clone(), once(&**recv).chain(args).map(|a| expr(a, defined, changed)).collect())
        }
        _ => rebuild(e, &mut |child| expr(child, defined, changed)),
    }
}

pub(super) fn is_free_builtin(name: &str) -> bool {
    DISPATCH_BUILTINS.contains(&name) || VALUE_BUILTINS.contains(&name)
}
