use std::cell::RefCell;
use std::collections::HashMap;

use acord_core::interp::{Expr, Op, Stmt};

use super::lower::is_numeric_builtin;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Num,
    Bool,
    Str,
    NumArray,
    StrArray,
    BoolArray,
    Handle,
    Struct(u32),
    Unit,
}

impl Kind {
    pub fn array_elem(self) -> Option<Kind> {
        match self {
            Kind::NumArray => Some(Kind::Num),
            Kind::StrArray => Some(Kind::Str),
            Kind::BoolArray => Some(Kind::Bool),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct LayoutRegistry {
    ids: HashMap<Vec<(String, Kind)>, u32>,
    layouts: Vec<Vec<(String, Kind)>>,
}

impl LayoutRegistry {
    pub fn intern(&mut self, mut fields: Vec<(String, Kind)>) -> u32 {
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some(&id) = self.ids.get(&fields) {
            return id;
        }
        let id = self.layouts.len() as u32;
        self.ids.insert(fields.clone(), id);
        self.layouts.push(fields);
        id
    }

    pub fn fields(&self, id: u32) -> &[(String, Kind)] {
        &self.layouts[id as usize]
    }

    pub fn field(&self, id: u32, name: &str) -> Option<(usize, Kind)> {
        self.layouts[id as usize]
            .iter()
            .enumerate()
            .find(|(_, (n, _))| n == name)
            .map(|(i, (_, k))| (i, *k))
    }
}

pub struct Ctx<'a> {
    pub fn_ret: &'a HashMap<String, Kind>,
    pub layouts: &'a RefCell<LayoutRegistry>,
}

pub struct Resolved {
    pub var_kinds: HashMap<String, Kind>,
    pub ret_kind: Kind,
}

pub fn resolve(
    params: &[String],
    body: &[Stmt],
    fn_ret: &HashMap<String, Kind>,
    layouts: &RefCell<LayoutRegistry>,
) -> Option<Resolved> {
    let all_num = vec![Kind::Num; params.len()];
    resolve_with(params, &all_num, body, fn_ret, layouts)
}

pub fn resolve_with(
    params: &[String],
    param_kinds: &[Kind],
    body: &[Stmt],
    fn_ret: &HashMap<String, Kind>,
    layouts: &RefCell<LayoutRegistry>,
) -> Option<Resolved> {
    let ctx = Ctx { fn_ret, layouts };
    let mut vars: HashMap<String, Kind> =
        params.iter().zip(param_kinds).map(|(p, &k)| (p.clone(), k)).collect();

    let cap = 1 + count_assigns(body);
    for _ in 0..cap {
        let mut changed = false;
        let mut conflict = false;
        learn_stmts(body, &mut vars, &ctx, &mut changed, &mut conflict);
        if conflict {
            return None;
        }
        if !changed {
            break;
        }
    }

    let ret_kind = validate_ret(body, &vars, &ctx)?;
    validate_stmts(body, &vars, &ctx)?;
    Some(Resolved { var_kinds: vars, ret_kind })
}

fn expr_kind(e: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    match e {
        Expr::Num(_) => Some(Kind::Num),
        Expr::Bool(_) => Some(Kind::Bool),
        Expr::Str(_) => Some(Kind::Str),
        Expr::Ident(x) => vars.get(x).copied(),
        Expr::UnaryOp(Op::Neg, a) => (expr_kind(a, vars, ctx)? == Kind::Num).then_some(Kind::Num),
        Expr::UnaryOp(Op::Not, a) => {
            matches!(expr_kind(a, vars, ctx)?, Kind::Num | Kind::Bool).then_some(Kind::Bool)
        }
        Expr::BinOp(op, a, b) => {
            let ka = expr_kind(a, vars, ctx)?;
            let kb = expr_kind(b, vars, ctx)?;
            binop_kind(*op, ka, kb)
        }
        Expr::Array(xs) => {
            let mut elem: Option<Kind> = None;
            for x in xs {
                let k = expr_kind(x, vars, ctx)?;
                match elem {
                    None => elem = Some(k),
                    Some(e) if e == k => {}
                    Some(_) => return None,
                }
            }
            match elem {
                None | Some(Kind::Num) => Some(Kind::NumArray),
                Some(Kind::Str) => Some(Kind::StrArray),
                Some(Kind::Bool) => Some(Kind::BoolArray),
                Some(_) => None,
            }
        }
        Expr::Index(a, i) => {
            let ka = expr_kind(a, vars, ctx)?;
            let ki = expr_kind(i, vars, ctx)?;
            if ki != Kind::Num {
                return None;
            }
            if ka == Kind::Str {
                return Some(Kind::Str);
            }
            ka.array_elem()
        }
        Expr::Struct(fields) => {
            let mut layout = Vec::with_capacity(fields.len());
            for (name, fe) in fields {
                if layout.iter().any(|(n, _)| n == name) {
                    return None;
                }
                let k = expr_kind(fe, vars, ctx)?;
                match k {
                    Kind::Num | Kind::Bool | Kind::Str | Kind::Struct(_) => {}
                    _ => return None,
                }
                layout.push((name.clone(), k));
            }
            Some(Kind::Struct(ctx.layouts.borrow_mut().intern(layout)))
        }
        Expr::Field(target, name) => {
            let lid = match expr_kind(target, vars, ctx)? {
                Kind::Struct(lid) => lid,
                _ => return None,
            };
            ctx.layouts.borrow().field(lid, name).map(|(_, k)| k)
        }
        Expr::Call(name, args) => {
            for a in args {
                expr_kind(a, vars, ctx)?;
            }
            if is_numeric_builtin(name) {
                Some(Kind::Num)
            } else {
                ctx.fn_ret.get(name).copied()
            }
        }
        Expr::Path { segments, args: Some(args) }
            if segments.first().map(|s| s.as_str()) == Some("crate") =>
        {
            for a in args {
                expr_kind(a, vars, ctx)?;
            }
            let m = super::crate_shim::mangle(&segments[1..]);
            Some(ctx.fn_ret.get(&m).copied().unwrap_or(Kind::Num))
        }
        _ => None,
    }
}

fn binop_kind(op: Op, a: Kind, b: Kind) -> Option<Kind> {
    match op {
        Op::And | Op::Or => Some(Kind::Bool),
        Op::Eq | Op::Neq => matches!(
            (a, b),
            (Kind::Num, Kind::Num) | (Kind::Bool, Kind::Bool) | (Kind::Str, Kind::Str)
        )
        .then_some(Kind::Bool),
        Op::Lt | Op::Gt | Op::Lte | Op::Gte => {
            (a == Kind::Num && b == Kind::Num).then_some(Kind::Bool)
        }
        Op::Add => match (a, b) {
            (Kind::Num, Kind::Num) => Some(Kind::Num),
            (Kind::Str, Kind::Str)
            | (Kind::Str, Kind::Num)
            | (Kind::Num, Kind::Str)
            | (Kind::Str, Kind::Bool)
            | (Kind::Bool, Kind::Str) => Some(Kind::Str),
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
    ctx: &Ctx,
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
                learn_var(x, e, vars, ctx, changed, conflict);
            }
            Stmt::Assign(x, e) => learn_var(x, e, vars, ctx, changed, conflict),
            Stmt::While(_, b) => learn_stmts(b, vars, ctx, changed, conflict),
            Stmt::IfElse(_, t, e) => {
                learn_stmts(t, vars, ctx, changed, conflict);
                if let Some(e) = e {
                    learn_stmts(e, vars, ctx, changed, conflict);
                }
            }
            Stmt::ForLoop(v, iter, b) => {
                if let Some(ek) = for_elem_kind(iter, vars, ctx) {
                    match vars.get(v) {
                        Some(&prev) if prev != ek => {
                            *conflict = true;
                            return;
                        }
                        Some(_) => {}
                        None => {
                            vars.insert(v.clone(), ek);
                            *changed = true;
                        }
                    }
                }
                learn_stmts(b, vars, ctx, changed, conflict);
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
    ctx: &Ctx,
    changed: &mut bool,
    conflict: &mut bool,
) {
    if let Some(k) = expr_kind(e, vars, ctx) {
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

fn validate_ret(stmts: &[Stmt], vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    let mut ret: Option<Kind> = None;
    collect_ret(stmts, vars, ctx, &mut ret)?;
    let tail = tail_kind(stmts, vars, ctx)?;
    match ret {
        Some(k) if k != tail => None,
        _ => Some(tail),
    }
}

fn collect_ret(
    stmts: &[Stmt],
    vars: &HashMap<String, Kind>,
    ctx: &Ctx,
    ret: &mut Option<Kind>,
) -> Option<()> {
    for s in stmts {
        match s {
            Stmt::Return(e) => {
                let k = expr_kind(e, vars, ctx)?;
                match ret {
                    Some(prev) if *prev != k => return None,
                    _ => *ret = Some(k),
                }
            }
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => collect_ret(b, vars, ctx, ret)?,
            Stmt::IfElse(_, t, e) => {
                collect_ret(t, vars, ctx, ret)?;
                if let Some(e) = e {
                    collect_ret(e, vars, ctx, ret)?;
                }
            }
            _ => {}
        }
    }
    Some(())
}

fn tail_kind(stmts: &[Stmt], vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    match stmts.last()? {
        Stmt::Return(e) | Stmt::ExprStmt(e) => expr_kind(e, vars, ctx),
        Stmt::IfElse(_, t, Some(e)) => {
            let kt = tail_kind(t, vars, ctx)?;
            let ke = tail_kind(e, vars, ctx)?;
            (kt == ke).then_some(kt)
        }
        _ => None,
    }
}

fn validate_stmts(stmts: &[Stmt], vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<()> {
    for s in stmts {
        match s {
            Stmt::Let(_, ann, e) => {
                if ann.is_some() {
                    return None;
                }
                expr_kind(e, vars, ctx)?;
            }
            Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => {
                expr_kind(e, vars, ctx)?;
            }
            Stmt::While(c, b) => {
                cond_ok(c, vars, ctx)?;
                validate_stmts(b, vars, ctx)?;
            }
            Stmt::IfElse(c, t, e) => {
                cond_ok(c, vars, ctx)?;
                validate_stmts(t, vars, ctx)?;
                if let Some(e) = e {
                    validate_stmts(e, vars, ctx)?;
                }
            }
            Stmt::ForLoop(_, it, b) => {
                range_ok(it, vars, ctx)?;
                validate_stmts(b, vars, ctx)?;
            }
            _ => return None,
        }
    }
    Some(())
}

fn cond_ok(c: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<()> {
    matches!(expr_kind(c, vars, ctx)?, Kind::Num | Kind::Bool).then_some(())
}

fn range_ok(it: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<()> {
    match it {
        Expr::Range(a, b) => {
            (expr_kind(a, vars, ctx)? == Kind::Num && expr_kind(b, vars, ctx)? == Kind::Num)
                .then_some(())
        }
        Expr::Call(name, args) if name == "range" && args.len() == 2 => {
            (expr_kind(&args[0], vars, ctx)? == Kind::Num
                && expr_kind(&args[1], vars, ctx)? == Kind::Num)
                .then_some(())
        }
        _ => expr_kind(it, vars, ctx)?.array_elem().map(|_| ()),
    }
}

fn for_elem_kind(iter: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    match iter {
        Expr::Range(_, _) => Some(Kind::Num),
        Expr::Call(name, args) if name == "range" && args.len() == 2 => Some(Kind::Num),
        _ => expr_kind(iter, vars, ctx)?.array_elem(),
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
        let layouts = RefCell::new(LayoutRegistry::default());
        resolve(&params, &body, &HashMap::new(), &layouts).map(|r| r.ret_kind)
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
    fn array_return_resolves_numarray() {
        assert_eq!(ret_kind("fn f(x) {\n    return [x]\n}"), Some(Kind::NumArray));
    }

    #[test]
    fn heterogeneous_array_declines() {
        assert_eq!(ret_kind("fn f(x) {\n    return [x, \"s\"]\n}"), None);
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
        let layouts = RefCell::new(LayoutRegistry::default());
        assert_eq!(
            resolve(&params, &body, &fn_ret, &layouts).map(|r| r.ret_kind),
            Some(Kind::Str)
        );
    }

    #[test]
    fn struct_literal_resolves_to_a_struct_kind() {
        assert!(matches!(
            ret_kind("fn f(x) {\n    return {a: x, b: x > 0}\n}"),
            Some(Kind::Struct(_))
        ));
    }

    #[test]
    fn struct_field_read_resolves_to_field_kind() {
        assert_eq!(
            ret_kind("fn f(x) {\n    let p = {a: x, b: \"hi\"}\n    return p.b\n}"),
            Some(Kind::Str)
        );
        assert_eq!(
            ret_kind("fn f(x) {\n    let p = {a: x, b: \"hi\"}\n    return p.a\n}"),
            Some(Kind::Num)
        );
    }

    #[test]
    fn field_order_is_layout_stable_regardless_of_source_order() {
        let layouts = RefCell::new(LayoutRegistry::default());
        let (p1, b1) = body_of("fn f(x) {\n    return {a: x, b: x}\n}");
        let (p2, b2) = body_of("fn g(x) {\n    return {b: x, a: x}\n}");
        let k1 = resolve(&p1, &b1, &HashMap::new(), &layouts).unwrap().ret_kind;
        let k2 = resolve(&p2, &b2, &HashMap::new(), &layouts).unwrap().ret_kind;
        assert_eq!(k1, k2);
    }

    #[test]
    fn unknown_field_read_declines() {
        assert_eq!(ret_kind("fn f(x) {\n    let p = {a: x}\n    return p.missing\n}"), None);
    }
}
