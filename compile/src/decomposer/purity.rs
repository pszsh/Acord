use std::collections::HashSet;

use acord_core::interp::{Expr, Stmt, DISPATCH_BUILTINS, PURE_BUILTINS, VALUE_BUILTINS};

const PURE_WITH_CLOSURES: &[&str] =
    &["all", "any", "each", "filter", "find", "flat_map", "fold", "map", "reduce", "scan", "skip_while", "sort_by", "take_while"];

pub(super) struct Defined<'a> {
    pub name: String,
    pub method: Option<&'a str>,
    pub params: Vec<String>,
    pub body: &'a [Stmt],
}

pub(super) fn pure_functions(defined: &[Defined]) -> HashSet<String> {
    let mut pure: HashSet<String> = defined.iter().map(|d| d.name.clone()).collect();
    loop {
        let impure: Vec<String> = defined
            .iter()
            .filter(|d| pure.contains(&d.name) && !body_is_pure(d, defined, &pure))
            .map(|d| d.name.clone())
            .collect();
        if impure.is_empty() {
            return pure;
        }
        for name in impure {
            pure.remove(&name);
        }
    }
}

fn body_is_pure(d: &Defined, defined: &[Defined], pure: &HashSet<String>) -> bool {
    let locals = super::resolve::local_names(&d.params, d.body);
    let mut clean = true;
    for s in d.body {
        clean &= stmt_is_pure(s);
        s.visit_exprs(&mut |e| clean &= expr_is_pure(e, &locals, defined, pure));
    }
    clean
}

fn stmt_is_pure(s: &Stmt) -> bool {
    match s {
        Stmt::Let(..) | Stmt::Const(..) | Stmt::Assign(..) | Stmt::PathAssign(..) | Stmt::Return(_) | Stmt::ExprStmt(_) => true,
        Stmt::While(_, body) | Stmt::ForLoop(_, _, body) => body.iter().all(stmt_is_pure),
        Stmt::IfElse(_, then, otherwise) => then.iter().chain(otherwise.iter().flatten()).all(stmt_is_pure),
        _ => false,
    }
}

fn expr_is_pure(e: &Expr, locals: &HashSet<String>, defined: &[Defined], pure: &HashSet<String>) -> bool {
    match e {
        Expr::Call(name, _) => locals.contains(name) || callable_is_pure(name, defined, pure),
        Expr::MethodCall(_, name, _) => {
            defined.iter().filter(|d| d.method == Some(name.as_str())).all(|d| pure.contains(&d.name)) && callable_is_pure(name, defined, pure)
        }
        Expr::StaticCall(of, name, _) => pure.contains(&format!("{of}::{name}")),
        Expr::Path { args: Some(_), .. } | Expr::SolveMacro { .. } => false,
        _ => true,
    }
}

fn callable_is_pure(name: &str, defined: &[Defined], pure: &HashSet<String>) -> bool {
    match defined.iter().any(|d| d.method.is_none() && d.name == name) {
        true => pure.contains(name),
        false => builtin_is_pure(name),
    }
}

fn builtin_is_pure(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    DISPATCH_BUILTINS.contains(&lower.as_str()) || VALUE_BUILTINS.contains(&name) || PURE_BUILTINS.contains(&name) || PURE_WITH_CLOSURES.contains(&name)
}
