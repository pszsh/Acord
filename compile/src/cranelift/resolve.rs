use std::collections::HashMap;

use acord_core::interp::{Expr, Op, Stmt};

use super::lower::is_numeric_builtin;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Num,
    Bool,
    Str,
}

pub struct Resolved {
    pub var_kinds: HashMap<String, Kind>,
    pub ret_kind: Kind,
}

pub fn resolve(
    params: &[String],
    body: &[Stmt],
    fn_ret: &HashMap<String, Kind>,
) -> Option<Resolved> {
    let mut vars: HashMap<String, Kind> =
        params.iter().map(|p| (p.clone(), Kind::Num)).collect();

    let cap = 1 + count_assigns(body);
    for _ in 0..cap {
        let mut changed = false;
        let mut conflict = false;
        learn_stmts(body, &mut vars, fn_ret, &mut changed, &mut conflict);
        if conflict {
            return None;
        }
        if !changed {
            break;
        }
    }

    let ret_kind = validate_ret(body, &vars, fn_ret)?;
    validate_stmts(body, &vars, fn_ret)?;
    Some(Resolved { var_kinds: vars, ret_kind })
}

fn expr_kind(e: &Expr, vars: &HashMap<String, Kind>, fn_ret: &HashMap<String, Kind>) -> Option<Kind> {
    match e {
        Expr::Num(_) => Some(Kind::Num),
        Expr::Bool(_) => Some(Kind::Bool),
        Expr::Str(_) => Some(Kind::Str),
        Expr::Ident(x) => vars.get(x).copied(),
        Expr::UnaryOp(Op::Neg, a) => (expr_kind(a, vars, fn_ret)? == Kind::Num).then_some(Kind::Num),
        Expr::UnaryOp(Op::Not, a) => {
            matches!(expr_kind(a, vars, fn_ret)?, Kind::Num | Kind::Bool).then_some(Kind::Bool)
        }
        Expr::BinOp(op, a, b) => {
            let ka = expr_kind(a, vars, fn_ret)?;
            let kb = expr_kind(b, vars, fn_ret)?;
            binop_kind(*op, ka, kb)
        }
        Expr::Call(name, args) => {
            for a in args {
                expr_kind(a, vars, fn_ret)?;
            }
            if is_numeric_builtin(name) {
                Some(Kind::Num)
            } else {
                fn_ret.get(name).copied()
            }
        }
        Expr::Path { segments, args: Some(args) }
            if segments.first().map(|s| s.as_str()) == Some("crate") =>
        {
            for a in args {
                expr_kind(a, vars, fn_ret)?;
            }
            Some(Kind::Num)
        }
        _ => None,
    }
}

fn binop_kind(op: Op, a: Kind, b: Kind) -> Option<Kind> {
    match op {
        Op::And | Op::Or => Some(Kind::Bool),
        Op::Eq | Op::Neq => (a == b).then_some(Kind::Bool),
        Op::Lt | Op::Gt | Op::Lte | Op::Gte => {
            (a == Kind::Num && b == Kind::Num).then_some(Kind::Bool)
        }
        Op::Add => match (a, b) {
            (Kind::Num, Kind::Num) => Some(Kind::Num),
            (Kind::Str, _) | (_, Kind::Str) => Some(Kind::Str),
            _ => None,
        },
        Op::Sub | Op::Mul | Op::Div | Op::Mod | Op::Pow => {
            (a == Kind::Num && b == Kind::Num).then_some(Kind::Num)
        }
        _ => None,
    }
}

fn learn_stmts(
    stmts: &[Stmt],
    vars: &mut HashMap<String, Kind>,
    fn_ret: &HashMap<String, Kind>,
    changed: &mut bool,
    conflict: &mut bool,
) {
    for s in stmts {
        match s {
            Stmt::Let(x, ann, e) => {
                if ann.is_some() {
                    *conflict = true;
                    return;
                }
                learn_var(x, e, vars, fn_ret, changed, conflict);
            }
            Stmt::Assign(x, e) => learn_var(x, e, vars, fn_ret, changed, conflict),
            Stmt::While(_, b) => learn_stmts(b, vars, fn_ret, changed, conflict),
            Stmt::IfElse(_, t, e) => {
                learn_stmts(t, vars, fn_ret, changed, conflict);
                if let Some(e) = e {
                    learn_stmts(e, vars, fn_ret, changed, conflict);
                }
            }
            Stmt::ForLoop(v, _, b) => {
                if vars.get(v) != Some(&Kind::Num) {
                    if vars.insert(v.clone(), Kind::Num).is_some() {
                    }
                    *changed = true;
                }
                learn_stmts(b, vars, fn_ret, changed, conflict);
            }
            _ => {}
        }
        if *conflict {
            return;
        }
    }
}

fn learn_var(
    x: &str,
    e: &Expr,
    vars: &mut HashMap<String, Kind>,
    fn_ret: &HashMap<String, Kind>,
    changed: &mut bool,
    conflict: &mut bool,
) {
    if let Some(k) = expr_kind(e, vars, fn_ret) {
        match vars.get(x) {
            Some(&prev) if prev != k => *conflict = true,
            Some(_) => {}
            None => {
                vars.insert(x.to_string(), k);
                *changed = true;
            }
        }
    }
}

fn validate_ret(
    stmts: &[Stmt],
    vars: &HashMap<String, Kind>,
    fn_ret: &HashMap<String, Kind>,
) -> Option<Kind> {
    let mut ret: Option<Kind> = None;
    collect_ret(stmts, vars, fn_ret, &mut ret)?;
    let tail = tail_kind(stmts, vars, fn_ret)?;
    match ret {
        Some(k) if k != tail => None,
        _ => Some(tail),
    }
}

fn collect_ret(
    stmts: &[Stmt],
    vars: &HashMap<String, Kind>,
    fn_ret: &HashMap<String, Kind>,
    ret: &mut Option<Kind>,
) -> Option<()> {
    for s in stmts {
        match s {
            Stmt::Return(e) => {
                let k = expr_kind(e, vars, fn_ret)?;
                match ret {
                    Some(prev) if *prev != k => return None,
                    _ => *ret = Some(k),
                }
            }
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => collect_ret(b, vars, fn_ret, ret)?,
            Stmt::IfElse(_, t, e) => {
                collect_ret(t, vars, fn_ret, ret)?;
                if let Some(e) = e {
                    collect_ret(e, vars, fn_ret, ret)?;
                }
            }
            _ => {}
        }
    }
    Some(())
}

fn tail_kind(
    stmts: &[Stmt],
    vars: &HashMap<String, Kind>,
    fn_ret: &HashMap<String, Kind>,
) -> Option<Kind> {
    match stmts.last()? {
        Stmt::Return(e) | Stmt::ExprStmt(e) => expr_kind(e, vars, fn_ret),
        Stmt::IfElse(_, t, Some(e)) => {
            let kt = tail_kind(t, vars, fn_ret)?;
            let ke = tail_kind(e, vars, fn_ret)?;
            (kt == ke).then_some(kt)
        }
        _ => None,
    }
}

fn validate_stmts(
    stmts: &[Stmt],
    vars: &HashMap<String, Kind>,
    fn_ret: &HashMap<String, Kind>,
) -> Option<()> {
    for s in stmts {
        match s {
            Stmt::Let(_, ann, e) => {
                if ann.is_some() {
                    return None;
                }
                expr_kind(e, vars, fn_ret)?;
            }
            Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => {
                expr_kind(e, vars, fn_ret)?;
            }
            Stmt::While(c, b) => {
                cond_ok(c, vars, fn_ret)?;
                validate_stmts(b, vars, fn_ret)?;
            }
            Stmt::IfElse(c, t, e) => {
                cond_ok(c, vars, fn_ret)?;
                validate_stmts(t, vars, fn_ret)?;
                if let Some(e) = e {
                    validate_stmts(e, vars, fn_ret)?;
                }
            }
            Stmt::ForLoop(_, it, b) => {
                range_ok(it, vars, fn_ret)?;
                validate_stmts(b, vars, fn_ret)?;
            }
            _ => return None,
        }
    }
    Some(())
}

fn cond_ok(c: &Expr, vars: &HashMap<String, Kind>, fn_ret: &HashMap<String, Kind>) -> Option<()> {
    matches!(expr_kind(c, vars, fn_ret)?, Kind::Num | Kind::Bool).then_some(())
}

fn range_ok(it: &Expr, vars: &HashMap<String, Kind>, fn_ret: &HashMap<String, Kind>) -> Option<()> {
    match it {
        Expr::Range(a, b) => {
            (expr_kind(a, vars, fn_ret)? == Kind::Num && expr_kind(b, vars, fn_ret)? == Kind::Num)
                .then_some(())
        }
        Expr::Call(name, args) if name == "range" && args.len() == 2 => {
            (expr_kind(&args[0], vars, fn_ret)? == Kind::Num
                && expr_kind(&args[1], vars, fn_ret)? == Kind::Num)
                .then_some(())
        }
        _ => None,
    }
}

fn count_assigns(stmts: &[Stmt]) -> usize {
    let mut n = 0;
    for s in stmts {
        match s {
            Stmt::Let(..) | Stmt::Assign(..) => n += 1,
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => n += count_assigns(b),
            Stmt::IfElse(_, t, e) => {
                n += count_assigns(t);
                if let Some(e) = e {
                    n += count_assigns(e);
                }
            }
            _ => {}
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use acord_core::interp::parse_program;

    fn body_of(src: &str) -> (Vec<String>, Vec<Stmt>) {
        let stmts = parse_program(src).unwrap();
        match &stmts[0] {
            Stmt::FnDef { params, body, .. } => {
                (params.iter().map(|(p, _)| p.clone()).collect(), body.clone())
            }
            _ => panic!("not a fn"),
        }
    }

    fn ret_kind(src: &str) -> Option<Kind> {
        let (params, body) = body_of(src);
        resolve(&params, &body, &HashMap::new()).map(|r| r.ret_kind)
    }

    #[test]
    fn numeric_fn_resolves_num() {
        assert_eq!(ret_kind("fn f(x) {\n    return x * x + 1\n}"), Some(Kind::Num));
    }

    #[test]
    fn comparison_fn_resolves_bool() {
        assert_eq!(ret_kind("fn f(x) {\n    return x > 0\n}"), Some(Kind::Bool));
    }

    #[test]
    fn string_literal_return_resolves_str() {
        assert_eq!(ret_kind("fn f(x) {\n    return \"hi\"\n}"), Some(Kind::Str));
    }

    #[test]
    fn concat_with_number_resolves_str() {
        assert_eq!(ret_kind("fn label(n) {\n    return \"row \" + n\n}"), Some(Kind::Str));
    }

    #[test]
    fn number_plus_string_resolves_str() {
        assert_eq!(ret_kind("fn label(n) {\n    return n + \" items\"\n}"), Some(Kind::Str));
    }

    #[test]
    fn string_var_reassigned_resolves_str() {
        assert_eq!(
            ret_kind("fn f(n) {\n    let s = \"a\"\n    s = s + n\n    return s\n}"),
            Some(Kind::Str)
        );
    }

    #[test]
    fn mixed_kind_var_declines() {
        assert_eq!(ret_kind("fn f(x) {\n    let s = \"a\"\n    s = 5\n    return s\n}"), None);
    }

    #[test]
    fn mixed_return_kinds_decline() {
        assert_eq!(
            ret_kind("fn f(x) {\n    if (x > 100) { return 1 }\n    return x > 0\n}"),
            None
        );
    }

    #[test]
    fn array_return_declines() {
        assert_eq!(ret_kind("fn f(x) {\n    return [x]\n}"), None);
    }

    #[test]
    fn str_lt_declines() {
        assert_eq!(ret_kind("fn f(x) {\n    return \"a\" < \"b\"\n}"), None);
    }

    #[test]
    fn str_equality_resolves_bool() {
        assert_eq!(ret_kind("fn f(x) {\n    let s = \"a\" + x\n    return s == \"a5\"\n}"), Some(Kind::Bool));
    }

    #[test]
    fn cross_fn_return_kind_flows() {
        let mut fn_ret = HashMap::new();
        fn_ret.insert("label".to_string(), Kind::Str);
        let (params, body) = body_of("fn g(n) {\n    return label(n)\n}");
        assert_eq!(resolve(&params, &body, &fn_ret).map(|r| r.ret_kind), Some(Kind::Str));
    }
}
