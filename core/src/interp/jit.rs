use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use super::ast::{Expr, Stmt};
use super::value::Value;

pub fn definition_hash(stmt: &Stmt) -> u64 {
    let mut h = DefaultHasher::new();
    format!("{:?}", stmt).hash(&mut h);
    h.finish()
}

pub fn definition_name(stmt: &Stmt) -> Option<String> {
    match stmt {
        Stmt::FnDef { name, .. } => Some(name.clone()),
        Stmt::SolveDef { name, .. } => Some(name.clone()),
        Stmt::StructDef { name, .. } => Some(name.clone()),
        Stmt::TraitDef { name, .. } => Some(name.clone()),
        Stmt::ImplBlock { type_name, trait_name, methods } => {
            let mut names: Vec<&str> = methods
                .iter()
                .filter_map(|m| match m {
                    Stmt::FnDef { name, .. } => Some(name.as_str()),
                    _ => None,
                })
                .collect();
            names.sort_unstable();
            Some(format!(
                "impl\u{0}{type_name}\u{0}{}\u{0}{}",
                trait_name.as_deref().unwrap_or(""),
                names.join(",")
            ))
        }
        _ => None,
    }
}

pub fn definition_fingerprints(stmts: &[Stmt]) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    for s in stmts {
        if let Some(name) = definition_name(s) {
            out.insert(name, definition_hash(s));
        }
    }
    out
}

pub fn dirty_definitions(prev: &HashMap<String, u64>, stmts: &[Stmt]) -> Vec<String> {
    let mut dirty = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for s in stmts {
        if let Some(name) = definition_name(s) {
            if prev.get(&name) != Some(&definition_hash(s)) {
                dirty.push(name.clone());
            }
            seen.insert(name);
        }
    }
    for name in prev.keys() {
        if !seen.contains(name) {
            dirty.push(name.clone());
        }
    }
    dirty
}

pub trait CompiledDispatch {
    fn call(&self, name: &str, args: &[Value]) -> Option<Value>;
}

const DISPATCH_BUILTINS: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "hypot", "pow", "copysign", "fmod",
    "sqrt", "cbrt", "abs", "ln", "log", "floor", "ceil", "round",
    "min", "max", "sum", "avg", "count", "len", "range",
];

pub fn is_pure_numeric_body(body: &[Stmt], self_name: &str, is_user_fn: &dyn Fn(&str) -> bool) -> bool {
    body.iter().all(|s| stmt_is_pure(s, self_name, is_user_fn))
}

fn stmt_is_pure(s: &Stmt, me: &str, is_user_fn: &dyn Fn(&str) -> bool) -> bool {
    match s {
        Stmt::Let(_, ann, e) => ann.is_none() && expr_is_pure(e, me, is_user_fn),
        Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => expr_is_pure(e, me, is_user_fn),
        Stmt::While(c, b) => {
            expr_is_pure(c, me, is_user_fn) && b.iter().all(|s| stmt_is_pure(s, me, is_user_fn))
        }
        Stmt::IfElse(c, t, e) => {
            expr_is_pure(c, me, is_user_fn)
                && t.iter().all(|s| stmt_is_pure(s, me, is_user_fn))
                && e.as_ref().map_or(true, |b| b.iter().all(|s| stmt_is_pure(s, me, is_user_fn)))
        }
        Stmt::ForLoop(_, it, b) => {
            expr_is_pure(it, me, is_user_fn) && b.iter().all(|s| stmt_is_pure(s, me, is_user_fn))
        }
        _ => false,
    }
}

fn expr_is_pure(e: &Expr, me: &str, is_user_fn: &dyn Fn(&str) -> bool) -> bool {
    match e {
        Expr::Num(_) | Expr::Str(_) | Expr::Bool(_) | Expr::Ident(_) | Expr::BigInt(_)
        | Expr::Spice(_, _) => true,
        Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
            expr_is_pure(a, me, is_user_fn) && expr_is_pure(b, me, is_user_fn)
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => expr_is_pure(a, me, is_user_fn),
        Expr::Array(xs) => xs.iter().all(|x| expr_is_pure(x, me, is_user_fn)),
        Expr::Struct(fs) => fs.iter().all(|(_, v)| expr_is_pure(v, me, is_user_fn)),
        Expr::Call(name, args) => {
            (name == me
                || is_user_fn(name)
                || DISPATCH_BUILTINS.contains(&name.to_ascii_lowercase().as_str()))
                && args.iter().all(|a| expr_is_pure(a, me, is_user_fn))
        }
        Expr::Path { segments, args: Some(args) } => {
            segments.first().map(|s| s.as_str()) == Some("crate")
                && args.iter().all(|a| expr_is_pure(a, me, is_user_fn))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::parse_program;

    fn hashes(src: &str) -> HashMap<String, u64> {
        definition_fingerprints(&parse_program(src).expect("parse"))
    }

    #[test]
    fn reformatting_leaves_the_fingerprint_unchanged() {
        let tight = "fn add(a,b){return a+b}";
        let loose = "fn add( a , b ) {\n    return a + b\n}";
        assert_eq!(hashes(tight)["add"], hashes(loose)["add"]);
    }

    #[test]
    fn comments_and_blank_lines_do_not_dirty_a_definition() {
        let plain = "fn area(r) {\n    return 3 * r * r\n}";
        let noisy = "fn area(r) {\n\n    // the area, roughly\n    return 3 * r * r\n\n}";
        let prev = hashes(plain);
        assert!(dirty_definitions(&prev, &parse_program(noisy).unwrap()).is_empty());
    }

    #[test]
    fn a_changed_body_is_dirty() {
        let before = "fn f(x) {\n    return x + 1\n}";
        let after = "fn f(x) {\n    return x + 2\n}";
        let prev = hashes(before);
        assert_eq!(dirty_definitions(&prev, &parse_program(after).unwrap()), vec!["f".to_string()]);
    }

    #[test]
    fn a_rename_reads_as_a_new_definition_and_a_deletion() {
        let before = "fn f(x) {\n    return x\n}";
        let after = "fn g(x) {\n    return x\n}";
        let prev = hashes(before);
        let mut dirty = dirty_definitions(&prev, &parse_program(after).unwrap());
        dirty.sort();
        assert_eq!(dirty, vec!["f".to_string(), "g".to_string()]);
    }

    #[test]
    fn two_impl_blocks_on_one_type_do_not_collide() {
        let src = "impl Foo {\n    fn a(self) {\n        return 1\n    }\n}\nimpl Foo {\n    fn b(self) {\n        return 2\n    }\n}";
        let fps = hashes(src);
        assert_eq!(fps.len(), 2, "distinct impl blocks need distinct fingerprints: {fps:?}");
    }

    #[test]
    fn an_untouched_neighbour_stays_clean_when_a_sibling_changes() {
        let before = "fn a(x) {\n    return x + 1\n}\nfn b(x) {\n    return x * 2\n}";
        let after = "fn a(x) {\n    return x + 1\n}\nfn b(x) {\n    return x * 3\n}";
        let prev = hashes(before);
        assert_eq!(dirty_definitions(&prev, &parse_program(after).unwrap()), vec!["b".to_string()]);
    }

    #[test]
    fn pure_bodies_are_dispatch_candidates_and_impure_ones_are_not() {
        let none = |_: &str| false;

        let pure = parse_program("fn f(x) {\n    let y = x * x\n    return sqrt(y) + 1\n}").unwrap();
        let Stmt::FnDef { body, .. } = &pure[0] else { panic!() };
        assert!(is_pure_numeric_body(body, "f", &none));

        let impure = parse_program("fn g(x) {\n    return x + rand()\n}").unwrap();
        let Stmt::FnDef { body, .. } = &impure[0] else { panic!() };
        assert!(!is_pure_numeric_body(body, "g", &none));

        let via_helper = parse_program("fn h(x) {\n    return other(x)\n}").unwrap();
        let Stmt::FnDef { body, .. } = &via_helper[0] else { panic!() };
        assert!(!is_pure_numeric_body(body, "h", &none));
        assert!(is_pure_numeric_body(body, "h", &|n| n == "other"));

        let recursive = parse_program("fn rec(x) {\n    if (x < 2) { return x }\n    return rec(x - 1) + rec(x - 2)\n}").unwrap();
        let Stmt::FnDef { body, .. } = &recursive[0] else { panic!() };
        assert!(is_pure_numeric_body(body, "rec", &none));
        assert!(!is_pure_numeric_body(body, "notrec", &none));
    }

    #[test]
    fn routes_pure_numeric_calls_and_interprets_the_rest() {
        use crate::interp::Interpreter;
        use std::rc::Rc;

        struct Mock;
        impl CompiledDispatch for Mock {
            fn call(&self, name: &str, args: &[Value]) -> Option<Value> {
                let a0 = match args.first() {
                    Some(Value::Number(n)) => *n,
                    _ => return None,
                };
                match name {
                    "sq" | "ptyped" => Some(Value::Number(a0 * a0 + 1000.0)),
                    _ => None,
                }
            }
        }

        let mut i = Interpreter::new();
        i.exec("fn sq(x) {\n    return x * x\n}\nfn cube(x) {\n    return x * x * x\n}\nfn ptyped(x: number) {\n    return x * x\n}").unwrap();

        assert_eq!(i.eval("sq(3)").unwrap().display(), "9");

        i.set_compiled_dispatch(Rc::new(Mock));

        assert_eq!(i.eval("sq(3)").unwrap().display(), "1009");
        assert_eq!(i.eval("cube(3)").unwrap().display(), "27");
        assert_eq!(i.eval("ptyped(3)").unwrap().display(), "9");

        i.clear_compiled_dispatch();
        assert_eq!(i.eval("sq(3)").unwrap().display(), "9");
    }

    #[test]
    fn redefining_a_function_reclears_dispatch_safe() {
        use crate::interp::Interpreter;
        use std::rc::Rc;

        struct Sentinel;
        impl CompiledDispatch for Sentinel {
            fn call(&self, name: &str, _args: &[Value]) -> Option<Value> {
                if name == "f" { Some(Value::Number(777.0)) } else { None }
            }
        }

        let mut i = Interpreter::new();
        i.set_compiled_dispatch(Rc::new(Sentinel));
        i.exec("fn f(x) {\n    return g(x)\n}").unwrap();
        assert!(i.eval("f(1)").is_err());
        i.exec("fn g(x) {\n    return x + 1\n}").unwrap();
        assert_eq!(i.eval("f(1)").unwrap().display(), "777");
    }
}
