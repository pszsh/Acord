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

fn tests_in_the_loop(test: &str) -> Result<usize, String> {
    let source = format!(
        "fn walk(n, flag) {{\n    let s = 0\n    let i = 0\n    let going = 1\n    while (going == 1) {{\n        if ({test}) {{ s = s + i }}\n        i = i + 1\n        if (i >= n) {{ going = 0 }}\n    }}\n    return s\n}}\n"
    );
    let mut program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    split_invariant_tests(&mut program);
    let Some(Stmt::FnDef { body, .. }) = program.first() else { return Err("walk is defined first".to_string()) };
    let wanted = acord_core::interp::parse_program(&format!("fn probe(flag, i) {{\n    if ({test}) {{ return 1 }}\n    return 0\n}}\n")).map_err(|d| d.message)?;
    let Some(Stmt::FnDef { body: probe, .. }) = wanted.first() else { return Err("the probe is defined".to_string()) };
    let Some(Stmt::IfElse(wanted, ..)) = probe.first() else { return Err("the probe tests first".to_string()) };
    let wanted = format!("{wanted:?}");
    fn tests(stmts: &[Stmt], inside: bool, wanted: &str) -> usize {
        stmts
            .iter()
            .map(|s| match s {
                Stmt::While(_, body) => tests(body, true, wanted),
                Stmt::IfElse(c, then, other) => {
                    usize::from(inside && format!("{c:?}") == wanted) + tests(then, inside, wanted) + other.as_deref().map_or(0, |o| tests(o, inside, wanted))
                }
                _ => 0,
            })
            .sum()
    }
    Ok(tests(body, false, &wanted))
}

fn tested_once_before_the_loop(test: &str, what: &str) -> Result<(), String> {
    let got = tests_in_the_loop(test);
    match got == Ok(0) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} tests left inside a loop, wanted Ok(0)")),
    }
}

#[sapling::seed(split_invariant_tests)]
fn a_test_the_loop_never_changes_is_made_once_before_two_copies_of_the_loop() -> Result<(), String> {
    tested_once_before_the_loop("flag == 1", "if (flag == 1) inside a flag loop that never assigns flag")
}

#[sapling::breaks(a_test_the_loop_never_changes_is_made_once_before_two_copies_of_the_loop)]
fn a_test_on_a_name_the_loop_assigns_is_made_at_every_pass() -> Result<(), String> {
    tested_once_before_the_loop("i == 1", "if (i == 1) inside the flag loop that counts i")
}
