
use acord_core::interp::{Expr, Stmt};

pub(super) fn as_statements(stmts: &mut [Stmt]) {
    for s in stmts.iter_mut() {
        match s {
            Stmt::FnDef { body, .. } | Stmt::While(_, body) | Stmt::ForLoop(_, _, body) => as_statements(body),
            Stmt::IfElse(_, then, other) => {
                as_statements(then);
                if let Some(other) = other {
                    as_statements(other);
                }
            }
            Stmt::ImplBlock { methods, .. } => as_statements(methods),
            _ => {}
        }
        if let Some(branched) = lifted(s) {
            *s = branched;
        }
    }
}

fn lifted(s: &Stmt) -> Option<Stmt> {
    let (value, sink): (&Expr, Box<dyn Fn(Expr) -> Stmt + '_>) = match s {
        Stmt::Let(name, ann, e) => (e, Box::new(move |v| Stmt::Let(name.clone(), ann.clone(), v))),
        Stmt::Assign(name, e) => (e, Box::new(move |v| Stmt::Assign(name.clone(), v))),
        Stmt::Return(e) => (e, Box::new(Stmt::Return)),
        Stmt::ExprStmt(e) => (e, Box::new(Stmt::ExprStmt)),
        _ => return None,
    };
    let Expr::If(cond, then, other) = value else { return None };
    Some(Stmt::IfElse((**cond).clone(), sunk(then, &*sink)?, Some(sunk(other, &*sink)?)))
}

fn sunk(body: &[Stmt], sink: &dyn Fn(Expr) -> Stmt) -> Option<Vec<Stmt>> {
    let (last, rest) = body.split_last()?;
    let tail = match last {
        Stmt::ExprStmt(value) => {
            let carried = sink(value.clone());
            lifted(&carried).unwrap_or(carried)
        }
        Stmt::IfElse(cond, then, Some(other)) => Stmt::IfElse(cond.clone(), sunk(then, sink)?, Some(sunk(other, sink)?)),
        Stmt::Return(_) => last.clone(),
        _ => return None,
    };
    let mut out = rest.to_vec();
    as_statements(&mut out);
    out.push(tail);
    Some(out)
}

