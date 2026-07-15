use std::collections::HashSet;

use acord_core::interp::{Expr, Op, Stmt};

use super::lower::is_numeric_builtin;

pub fn numeric_returning(params: &[String], body: &[Stmt], num_fns: &HashSet<String>) -> bool {
    let bool_vars = compute_bool_vars(params, body, num_fns);
    all_returns_numeric(body, &bool_vars, num_fns) && tail_is_numeric(body, &bool_vars, num_fns)
}

pub fn bool_returning(body: &[Stmt], bool_fns: &HashSet<String>) -> bool {
    all_returns_bool(body, bool_fns) && tail_is_bool(body, bool_fns)
}

fn bool_expr(e: &Expr, bool_fns: &HashSet<String>) -> bool {
    match e {
        Expr::Bool(_) => true,
        Expr::BinOp(op, _, _) => matches!(
            op,
            Op::Lt | Op::Gt | Op::Lte | Op::Gte | Op::Eq | Op::Neq | Op::And | Op::Or
        ),
        Expr::UnaryOp(Op::Not, _) => true,
        Expr::Call(name, _) => bool_fns.contains(name),
        _ => false,
    }
}

fn all_returns_bool(stmts: &[Stmt], bool_fns: &HashSet<String>) -> bool {
    stmts.iter().all(|s| match s {
        Stmt::Return(e) => bool_expr(e, bool_fns),
        Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => all_returns_bool(b, bool_fns),
        Stmt::IfElse(_, t, e) => {
            all_returns_bool(t, bool_fns)
                && e.as_ref().map_or(true, |e| all_returns_bool(e, bool_fns))
        }
        _ => true,
    })
}

fn tail_is_bool(stmts: &[Stmt], bool_fns: &HashSet<String>) -> bool {
    match stmts.last() {
        Some(Stmt::Return(e)) | Some(Stmt::ExprStmt(e)) => bool_expr(e, bool_fns),
        Some(Stmt::IfElse(_, t, Some(e))) => {
            tail_is_bool(t, bool_fns) && tail_is_bool(e, bool_fns)
        }
        _ => false,
    }
}

fn numeric_expr(e: &Expr, bool_vars: &HashSet<String>, num_fns: &HashSet<String>) -> bool {
    match e {
        Expr::Num(_) => true,
        Expr::Ident(x) => !bool_vars.contains(x),
        Expr::BinOp(op, a, b) => {
            matches!(op, Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod | Op::Pow)
                && numeric_expr(a, bool_vars, num_fns)
                && numeric_expr(b, bool_vars, num_fns)
        }
        Expr::UnaryOp(Op::Neg, a) => numeric_expr(a, bool_vars, num_fns),
        Expr::Call(name, _) => is_numeric_builtin(name) || num_fns.contains(name),
        Expr::Path { segments, args: Some(_) } => {
            segments.first().map(|s| s.as_str()) == Some("crate")
        }
        _ => false,
    }
}

fn compute_bool_vars(
    params: &[String],
    body: &[Stmt],
    num_fns: &HashSet<String>,
) -> HashSet<String> {
    let params: HashSet<&str> = params.iter().map(|s| s.as_str()).collect();
    let mut assigns: Vec<(String, &Expr)> = Vec::new();
    collect_assigns(body, &mut assigns);

    let mut bool_vars: HashSet<String> = HashSet::new();
    loop {
        let before = bool_vars.len();
        for (x, e) in &assigns {
            if !params.contains(x.as_str())
                && !bool_vars.contains(x)
                && !numeric_expr(e, &bool_vars, num_fns)
            {
                bool_vars.insert(x.clone());
            }
        }
        if bool_vars.len() == before {
            break;
        }
    }
    bool_vars
}

fn collect_assigns<'a>(stmts: &'a [Stmt], out: &mut Vec<(String, &'a Expr)>) {
    for s in stmts {
        match s {
            Stmt::Let(x, _, e) | Stmt::Assign(x, e) => out.push((x.clone(), e)),
            Stmt::While(_, b) => collect_assigns(b, out),
            Stmt::IfElse(_, t, e) => {
                collect_assigns(t, out);
                if let Some(e) = e {
                    collect_assigns(e, out);
                }
            }
            Stmt::ForLoop(_, _, b) => collect_assigns(b, out),
            _ => {}
        }
    }
}

fn all_returns_numeric(stmts: &[Stmt], bool_vars: &HashSet<String>, num_fns: &HashSet<String>) -> bool {
    stmts.iter().all(|s| match s {
        Stmt::Return(e) => numeric_expr(e, bool_vars, num_fns),
        Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => all_returns_numeric(b, bool_vars, num_fns),
        Stmt::IfElse(_, t, e) => {
            all_returns_numeric(t, bool_vars, num_fns)
                && e.as_ref().map_or(true, |e| all_returns_numeric(e, bool_vars, num_fns))
        }
        _ => true,
    })
}

fn tail_is_numeric(stmts: &[Stmt], bool_vars: &HashSet<String>, num_fns: &HashSet<String>) -> bool {
    match stmts.last() {
        Some(Stmt::Return(e)) | Some(Stmt::ExprStmt(e)) => numeric_expr(e, bool_vars, num_fns),
        Some(Stmt::IfElse(_, t, Some(e))) => {
            tail_is_numeric(t, bool_vars, num_fns) && tail_is_numeric(e, bool_vars, num_fns)
        }
        _ => false,
    }
}
