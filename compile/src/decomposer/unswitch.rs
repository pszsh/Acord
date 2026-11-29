use std::collections::HashSet;

use acord_core::interp::{Expr, Op, Stmt};

use super::inline::size;
use super::lower::bounds::assigned_names;

const LARGEST: usize = 160;

pub(super) fn split_invariant_tests(stmts: &mut [Stmt]) {
    for s in stmts.iter_mut() {
        match s {
            Stmt::FnDef { body, .. } | Stmt::While(_, body) | Stmt::ForLoop(_, _, body) => split_invariant_tests(body),
            Stmt::IfElse(_, then, other) => {
                split_invariant_tests(then);
                if let Some(other) = other {
                    split_invariant_tests(other);
                }
            }
            Stmt::ImplBlock { methods, .. } => split_invariant_tests(methods),
            _ => {}
        }
        if let Some(split) = split(s) {
            *s = split;
        }
    }
}

fn invariant(e: &Expr, assigned: &HashSet<&str>) -> bool {
    match e {
        Expr::Num(_) | Expr::Bool(_) => true,
        Expr::Ident(name) => !assigned.contains(name.as_str()),
        Expr::BinOp(Op::Eq | Op::Neq | Op::Lt | Op::Gt | Op::Lte | Op::Gte | Op::And | Op::Or | Op::Add | Op::Sub, a, b) => {
            invariant(a, assigned) && invariant(b, assigned)
        }
        Expr::UnaryOp(Op::Not | Op::Neg, a) => invariant(a, assigned),
        _ => false,
    }
}

fn names_a_name(e: &Expr) -> bool {
    match e {
        Expr::Ident(_) => true,
        Expr::BinOp(_, a, b) => names_a_name(a) || names_a_name(b),
        Expr::UnaryOp(_, a) => names_a_name(a),
        _ => false,
    }
}

fn counted(cond: &Expr) -> bool {
    match cond {
        Expr::BinOp(Op::Lt | Op::Lte | Op::Gt | Op::Gte, a, _) => matches!(&**a, Expr::Ident(_)),
        Expr::BinOp(Op::And, a, _) => counted(a),
        _ => false,
    }
}

fn split(s: &Stmt) -> Option<Stmt> {
    let Stmt::While(cond, body) = s else { return None };
    if size(body) > LARGEST || counted(cond) {
        return None;
    }
    let assigned = assigned_names(body);
    let at = body.iter().position(|inner| matches!(inner, Stmt::IfElse(test, ..) if names_a_name(test) && invariant(test, &assigned)))?;
    let Stmt::IfElse(test, then, other) = &body[at] else { return None };
    let decided = |taken: bool| {
        let mut copy = body.clone();
        copy[at] = Stmt::IfElse(Expr::Bool(taken), then.clone(), other.clone());
        vec![Stmt::While(cond.clone(), copy)]
    };
    Some(Stmt::IfElse(test.clone(), decided(true), Some(decided(false))))
}
